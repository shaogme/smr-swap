//! Single-thread backend probes. Use a fresh container for every held-pin batch.
//! Initialization, registration, held-pin release and final teardown are not timed.
use smr_swap::{Accelerated, Backend, Portable, SmrSwap};
use std::{hint::black_box, time::Instant};

const READS: u64 = 262_144;
const WRITES: u64 = 4_096;
const SAMPLES: usize = 15;

fn sample<B: Backend + Copy>(backend: B) -> [f64; 3] {
    let source = SmrSwap::with_backend(42_u64, backend);
    let reader = source.local_reader();
    let start = Instant::now();
    for _ in 0..READS {
        black_box(*reader.load());
    }
    let reads = start.elapsed().as_nanos() as f64 / READS as f64;

    let writes = |pinned: bool| {
        let mut swap = SmrSwap::with_backend(0_u64, backend);
        let local = swap.local_reader();
        let old = pinned.then(|| local.load());
        let start = Instant::now();
        for i in 1..=WRITES {
            swap.try_store(i).expect("automatic collection failed");
        }
        let elapsed = start.elapsed().as_nanos() as f64 / WRITES as f64;
        assert_eq!(*swap.get(), WRITES);
        if let Some(old) = old {
            assert_eq!(*old, 0);
            assert_eq!(swap.garbage_count(), WRITES as usize);
        } else {
            assert!(swap.garbage_count() <= 4);
        }
        elapsed
    };
    [reads, writes(false), writes(true)]
}

fn report<B: Backend + Copy>(name: &str, backend: B) {
    black_box(sample(backend)); // warm up
    let runs: [_; SAMPLES] = std::array::from_fn(|_| sample(backend));
    for (i, workload) in ["reused read", "write", "write (held pin)"]
        .iter()
        .enumerate()
    {
        let mut times = runs.map(|run| run[i]);
        times.sort_by(f64::total_cmp);
        println!(
            "{name} {workload}: {:.2} ns/op [min {:.2}, max {:.2}]",
            times[SAMPLES / 2],
            times[0],
            times[SAMPLES - 1]
        );
    }
}

fn main() {
    println!("median of {SAMPLES} samples; {READS} reads / {WRITES} writes per batch");
    report("Portable", Portable);
    match Accelerated::try_init() {
        Ok(backend) => report("Accelerated", backend),
        Err(err) => eprintln!("skipping Accelerated: {err}"),
    }
}
