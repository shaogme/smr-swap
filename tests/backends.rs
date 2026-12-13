//! Downstream API, auto traits and native backend checks.
#![cfg(not(swmr_loom))]

use smr_swap::{Accelerated, Backend, LocalReader, Portable, ReadGuard, ReaderFactory, SmrSwap};
use std::{any::type_name, cell::Cell, env, sync::mpsc, thread};

#[derive(Debug)]
struct Payload(u32);

// Neither Payload nor the generic B has to implement Clone.
fn typed_handles<B: Backend>(swap: &SmrSwap<Payload, B>) {
    fn send<T: Send>() {}
    fn shared<T: Send + Sync>() {}
    send::<SmrSwap<Payload, B>>();
    send::<LocalReader<Payload, B>>();
    shared::<ReaderFactory<Payload, B>>();

    let factory: ReaderFactory<Payload, B> = swap.reader_factory();
    let local: LocalReader<Payload, B> = factory.clone().local_reader();
    let first: ReaderFactory<Payload, B> = local.reader_factory();
    let second: ReaderFactory<Payload, B> = local.clone().into_swmr();
    let guard: ReadGuard<'_, Payload, B> = local.load();
    let copy: ReadGuard<'_, Payload, B> = guard.clone();
    let other: LocalReader<Payload, B> = first.local_reader();
    let _: LocalReader<Payload, B> = second.local_reader();
    assert!(!other.is_pinned());
    assert_eq!(other.filter(|_| true).unwrap().0, copy.0);
    for debug in [
        format!("{swap:?}"),
        format!("{local:?}"),
        format!("{factory:?}"),
        format!("{guard:?}"),
    ] {
        assert!(debug.contains(type_name::<B>()));
    }
}

fn operations<B: Backend>(mut swap: SmrSwap<Payload, B>) {
    typed_handles(&swap);
    for i in 1..=4 {
        swap.try_store(Payload(i)).unwrap();
    }
    assert_eq!(swap.garbage_count(), 4);
    swap.try_update(|v| Payload(v.0 + 1)).unwrap();
    assert_eq!(swap.garbage_count(), 2);
    assert_eq!(swap.previous().unwrap().0, 4);

    let calls = Cell::new(0);
    let increment = |v: &Payload| {
        calls.set(calls.get() + 1);
        Payload(v.0 + 1)
    };
    let version = swap.version();
    assert_eq!(swap.try_fetch_and_update(increment).unwrap().0, 5);
    assert_eq!(swap.version(), version + 1);
    assert_eq!(swap.try_update_and_fetch(increment).unwrap().0, 7);
    assert_eq!(swap.version(), version + 2);
    assert_eq!(calls.get(), 2);

    let factory = swap.reader_factory();
    // Channels disconnect on worker failure, unlike a two-party barrier.
    thread::scope(|scope| {
        let (ready_tx, ready_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = scope.spawn(move || {
            let reader = factory.local_reader();
            let old = reader.load();
            ready_tx.send(()).unwrap();
            done_rx.recv().unwrap();
            assert_eq!(old.0, 7);
            assert_eq!(reader.load().0, 64);
        });
        ready_rx.recv().unwrap();
        for i in 8..=64 {
            swap.try_store(Payload(i)).unwrap();
        }
        assert!(swap.garbage_count() > 4);
        done_tx.send(()).unwrap();
        worker.join().unwrap();
    });
    swap.try_collect().unwrap();
    assert_eq!(swap.garbage_count(), 2);
}

#[test]
fn portable() {
    let swap: SmrSwap<Payload> = SmrSwap::with_backend(Payload(0), Portable);
    operations(swap);
}

#[test]
fn native_accelerated() {
    match SmrSwap::try_new_accelerated(Payload(0)) {
        Ok(swap) => {
            operations(swap);
            let backend = Accelerated::try_init().unwrap();
            let mut swap = SmrSwap::with_backend(0, backend);
            assert_eq!(swap.try_swap(1).unwrap(), 0);
        }
        Err(err) if env::var_os("SWMR_REQUIRE_ACCELERATED").is_none() => {
            eprintln!("skipping native acceleration: {err}");
        }
        Err(err) => panic!("required native backend failed to initialize: {err}"),
    }
}
