//! Run under Miri as well. Failure injection models the wrapper contract,
//! not a failed kernel call. The underlying cell is real, with auto-GC off.
extern crate std;

use crate::{BarrierError, CommittedError, LocalReader, SmrSwap, SwmrCell};
use core::{cell::Cell, error::Error, ptr};
use std::{
    format,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    string::ToString,
};

const FAULT: BarrierError = BarrierError::HeavyBarrierFailed(12);

fn manual<T: 'static>(value: T) -> SmrSwap<T> {
    let cell = SwmrCell::builder()
        .auto_reclaim_threshold(None)
        .build(value);
    let local = LocalReader {
        inner: cell.local_reader(),
    };
    SmrSwap { cell, local }
}

fn recover<T>(err: CommittedError<T>) -> T {
    assert_eq!(*err.error(), FAULT);
    assert_eq!(err.source().unwrap().to_string(), FAULT.to_string());
    assert!(err.to_string().contains("committed"));
    assert!(format!("{err:?}").contains("CommittedError"));
    let (error, output) = err.into_parts();
    assert_eq!(error, FAULT);
    output
}

// Neither the wrapper nor the error may require payload Debug.
struct Counted(u32, Rc<Cell<usize>>);

impl Clone for Counted {
    fn clone(&self) -> Self {
        self.1.set(self.1.get() + 1);
        Self(self.0, self.1.clone())
    }
}

#[test]
fn swap_preserves_one_copy_even_on_error() {
    let clones = Rc::new(Cell::new(0));
    let mut swap = manual(Counted(0, clones.clone()));
    let v = swap.version();
    let old = swap.try_swap(Counted(1, clones.clone())).unwrap();
    assert_eq!((old.0, clones.get(), swap.version()), (0, 1, v + 1));
    let Err(err) = swap.swap_with(|cell| {
        cell.try_store(Counted(2, clones.clone()))?;
        Err(FAULT)
    }) else {
        panic!("automatic collection failure was hidden")
    };
    let old = recover(err);
    assert_eq!((old.0, clones.get(), swap.version()), (1, 2, v + 2));
    assert_eq!(swap.get().0, 2);
    assert_eq!(swap.garbage_count(), 2);
    swap.try_collect().unwrap();
    assert_eq!(swap.version(), v + 2);
}

#[test]
fn failed_collection_still_returns_the_original_or_new_guard() {
    // Exercise the same private publication steps as the public try methods.
    struct Value(u32);
    for before in [true, false] {
        let mut swap = manual(Value(0));
        for n in 1..=4 {
            swap.try_store(Value(n)).unwrap();
        }
        let version = swap.version();
        let old_ptr = ptr::from_ref(swap.get());
        let calls = Cell::new(0);
        let write = |cell: &mut SwmrCell<Value>| {
            cell.try_update(|v| {
                calls.set(calls.get() + 1);
                Value(v.0 + 1)
            })?;
            Err(FAULT)
        };
        let result = if before {
            swap.fetch_and_update_with(write)
        } else {
            swap.update_and_fetch_with(write)
        };
        let error = result.err().expect("missing committed result");
        let guard = recover(error);
        assert_eq!(guard.0, if before { 4 } else { 5 });
        assert_eq!(ptr::eq(old_ptr, &*guard), before);
        assert_eq!(calls.get(), 1);
        drop(guard);
        assert_eq!((swap.get().0, swap.version()), (5, version + 1));
        assert_eq!(swap.garbage_count(), 5);
        swap.try_collect().unwrap();
        assert_eq!((swap.garbage_count(), swap.version()), (2, version + 1));
    }
}

#[test]
fn nested_guards_and_factory_outlive_the_writer() {
    struct Tracked(usize, Rc<[Cell<u32>; 9]>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            let count = &self.1[self.0];
            count.set(count.get() + 1);
        }
    }

    let drops = Rc::<[Cell<u32>; 9]>::default();
    let mut swap = SmrSwap::new(Tracked(0, drops.clone()));
    let factory = swap.reader_factory();
    let reader = factory.local_reader();
    let old = reader.load();
    let copy = old.clone();
    for n in 1..=8 {
        swap.try_store(Tracked(n, drops.clone())).unwrap();
    }
    let nested = reader.load();
    assert_eq!((old.0, copy.0, nested.0), (0, 0, 8));
    assert!(ptr::eq(&*old, &*copy));
    assert_eq!(old.version(), nested.version());
    drop(old);
    drop(nested);
    swap.try_collect().unwrap();
    assert_eq!(drops[0].get(), 0);
    drop(swap);
    assert_eq!(copy.0, 0);
    drop(copy);
    drop(reader);
    assert_eq!(factory.local_reader().load().0, 8);
    drop(factory);
    assert!(drops.iter().all(|n| n.get() == 1));
}

#[test]
fn closure_or_clone_panic_precedes_publication() {
    struct PanicOnClone(u32);
    impl Clone for PanicOnClone {
        fn clone(&self) -> Self {
            panic!("clone")
        }
    }

    let mut swap = SmrSwap::new(PanicOnClone(3));
    let v = swap.version();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = swap.try_fetch_and_update(|_| panic!("closure"));
    }));
    assert!(result.is_err());
    assert!(!swap.local.is_pinned());

    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = swap.try_swap(PanicOnClone(4));
    }));
    assert!(result.is_err());
    assert_eq!(
        (swap.version(), swap.get().0, swap.garbage_count()),
        (v, 3, 0)
    );
}
