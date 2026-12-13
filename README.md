# SMR-Swap: Version-Based Single-Writer Multiple-Reader Swap Container

[![Crates.io](https://img.shields.io/crates/v/smr-swap)](https://crates.io/crates/smr-swap)
[![Documentation](https://docs.rs/smr-swap/badge.svg)](https://docs.rs/smr-swap)
[![License](https://img.shields.io/crates/l/smr-swap)](LICENSE-MIT)
![no_std compatible](https://img.shields.io/badge/no_std-compatible-success.svg)

A high-performance Rust library for safely sharing mutable data between a single writer and multiple readers using version-based memory reclamation.

[中文文档](README_CN.md) | [English](README.md)

## Features

- **Version-Based Reads**: Readers pin a version while accessing a snapshot; reader registration and reclamation may synchronize
- **High Performance**: Optimized for both read and write operations
- **Simple API**: Only three core types: `SmrSwap`, `LocalReader`, `ReadGuard`
- **Memory Safe**: Uses version-based reclamation (via `swmr-cell`) to prevent use-after-free
- **Zero-Copy Reads**: Readers get direct references to the current value via RAII guards
- **no_std Compatible**: Supports `no_std` targets with pointer atomics and an allocator; enable `spin` for the no-std lock implementation

## Quick Start

### Installation

Add to your `Cargo.toml`:

```toml
[dependencies]
smr-swap = "0.11"
```

### no_std Usage

For a `no_std` target, disable default features and enable `spin`. The target must support pointer atomics and provide an allocator:

```toml
[dependencies]
smr-swap = { version = "0.11", default-features = false, features = ["spin"] }
```

### Basic Usage

```rust
use smr_swap::SmrSwap;
use std::thread;

fn main() {
    // Create a new SMR container
    let mut swap = SmrSwap::new(0);

    // Get a thread-local reader
    let local = swap.local_reader();

    // Writer stores a new value
    swap.store(1);

    // Read in another thread
    let local2 = swap.local_reader();
    let handle = thread::spawn(move || {
        let guard = local2.load();
        assert_eq!(*guard, 1);
    });

    handle.join().unwrap();
}
```

### Multi-Thread Reading

```rust
use smr_swap::SmrSwap;
use std::thread;

fn main() {
    let mut swap = SmrSwap::new(vec![1, 2, 3]);
    
    // Create independent LocalReader for each thread
    let readers: Vec<_> = (0..4).map(|_| swap.local_reader()).collect();
    
    let handles: Vec<_> = readers
        .into_iter()
        .enumerate()
        .map(|(i, local)| {
            thread::spawn(move || {
                let guard = local.load();
                println!("Thread {} sees: {:?}", i, *guard);
            })
        })
        .collect();

    // Writer stores a new value
    swap.store(vec![4, 5, 6]);

    for handle in handles {
        handle.join().unwrap();
    }
}
```

### Using Closures

```rust
use smr_swap::SmrSwap;

fn main() {
    let mut swap = SmrSwap::new(vec![1, 2, 3]);
    let local = swap.local_reader();

    // Use map to transform value
    let sum: i32 = local.map(|v| v.iter().sum());
    println!("Sum: {}", sum);

    // Use filter to conditionally get guard
    if let Some(guard) = local.filter(|v| v.len() > 2) {
        println!("Vector has more than 2 elements: {:?}", *guard);
    }

    // Use update_and_fetch to update and get new value
    let new_guard = swap.update_and_fetch(|v| {
        let mut new_vec = v.clone();
        new_vec.push(4);
        new_vec
    });
    println!("New value: {:?}", *new_guard);
}
```

### Shared Reader Creation with `ReaderFactory`

If you need to distribute the ability to create readers to multiple threads (e.g., in a dynamic thread pool), use `ReaderFactory`. It is cloneable, and is `Send + Sync` when `T: Send + Sync`; unlike `LocalReader`, it does not register a reader slot until `local_reader()` is called.

```rust
use smr_swap::SmrSwap;
use std::thread;

let mut swap = SmrSwap::new(0);

// Create a shareable ReaderFactory factory
let reader_factory = swap.reader_factory();

for i in 0..3 {
    // Clone the factory for each thread
    let factory = reader_factory.clone();
    
    thread::spawn(move || {
        // Use factory to create a LocalReader on the thread
        let local = factory.local_reader();
        
        // ... use local reader ...
    });
}
```

### Choosing a Backend

`SmrSwap<T>` uses the `Portable` backend by default. It needs no OS probe and has infallible write methods. To use OS-accelerated barriers, initialize `Accelerated` before creating readers. The accelerated backend can be unavailable, and a later barrier call can still fail.

```rust
use smr_swap::{Accelerated, BarrierError, SmrSwap};

fn start() -> Result<SmrSwap<u64, Accelerated>, BarrierError> {
    SmrSwap::try_new_accelerated(42)
}
```

`try_new_accelerated` consumes the initial value even if probing fails. To retain it for a fallback, probe first and pass the selected backend into `with_backend`:

```rust,no_run
use smr_swap::{Accelerated, Backend, SmrSwap};

fn serve<B: Backend>(swap: SmrSwap<String, B>) -> usize {
    let local = swap.local_reader();
    local.map(String::len)
}

let initial = String::from("ready");
let len = match Accelerated::try_init() {
    Ok(backend) => serve(SmrSwap::with_backend(initial, backend)),
    Err(error) => {
        eprintln!("Using Portable: {error}");
        serve(SmrSwap::new(initial))
    }
};
assert_eq!(len, 5);
```

Use one backend for a container and all its readers. The generic parameter is now a backend type (`B: Backend`) instead of the old `const RP: bool`.

## Core Concepts

### Backends

The second type parameter is a backend type, defaulting to `Portable`:

- **`Portable`** executes full sequentially consistent fences on reader and writer paths. It does not probe the operating system and its ordinary write methods are infallible.
- **`Accelerated`** probes for a supported operating-system barrier during `Accelerated::try_init()`. Its reader path uses a compiler fence; collection performs the selected OS operation. Initialization can fail, and later heavy barriers can also fail.

The backend is sealed and fixed for the lifetime of the container. Give every reader created for a container that same backend. The former `SmrSwap<T, const RP: bool>` API is now `SmrSwap<T, B: Backend>`.

### Type Hierarchy

| Type | Role | Key Methods |
| ------ | ------ | ------------- |
| `SmrSwap<T, B = Portable>` | Main container and write capability | `with_backend()`, `try_store()`, `get()`, `load()`, `local_reader()`, `try_collect()` |
| `LocalReader<T, B = Portable>` | Thread-local read handle | `load()`, `map()`, `filter()`, `is_pinned()`, `version()` |
| `ReaderFactory<T, B = Portable>` | Cross-thread reader factory | `local_reader()` |
| `ReadGuard<'a, T, B = Portable>` | RAII guard, protects data during read | `Deref`, `AsRef`, `version()` |

```text
SmrSwap  ──local_reader()──►  LocalReader<T, B>   ──load()──►  ReadGuard
 (main)                        (per-thread)                   (RAII guard)
```

### Why LocalReader?

`LocalReader<T, B>` is a thread-local read handle:

- Each thread should create its own `LocalReader<T, B>` and reuse it
- `LocalReader<T, B>` is `!Sync`; when `T: Send + Sync`, it can move between threads but should not be shared concurrently
- Contains thread-local version tracking for safe memory reclamation

## API Overview

### `SmrSwap<T, B: Backend = Portable>`

Main entry point, holds data and write capability. `B` defaults to `Portable`.

Common methods on every backend:

| Method | Description |
| -------- | ------------- |
| `with_backend(initial: T, backend: B) -> SmrSwap<T, B>` | Create a container with the selected backend |
| `local_reader() -> LocalReader<T, B>` | Create a thread-local read handle |
| `reader_factory() -> ReaderFactory<T, B>` | Create a shareable reader factory |
| `try_store(new_value: T) -> Result<(), BarrierError>` | Publish a value; an error means it was committed but automatic collection failed |
| `get() -> &T` | Get reference to current value (writer-only, no pin required) |
| `try_update(f: FnOnce(&T) -> T) -> Result<(), BarrierError>` | Run the closure once and publish; an error is post-commit |
| `load() -> ReadGuard<T, B>` | Read current value using the internal handle |
| `load_cloned() -> T` | Load and clone the current value (requires `T: Clone`) |
| `try_swap(new_value: T) -> Result<T, CommittedError<T>>` | Publish and return a clone of the old value (requires `T: Clone`); error retains the clone |
| `try_update_and_fetch(f) -> Result<ReadGuard<T, B>, CommittedError<ReadGuard<T, B>>>` | Publish once and return a guard to the new value |
| `try_fetch_and_update(f) -> Result<ReadGuard<T, B>, CommittedError<ReadGuard<T, B>>>` | Pin the old value, publish once, and return its guard |
| `version() -> usize` | Get current global version |
| `garbage_count() -> usize` | Get number of objects waiting for garbage collection |
| `previous() -> Option<&T>` | Get reference to previously stored value |
| `try_collect() -> Result<(), BarrierError>` | Retry reclamation without publishing a value |

Only `SmrSwap<T, Portable>` has the infallible `new`, `store`, `update`, `collect`, `swap`, `update_and_fetch`, and `fetch_and_update` methods. `new` selects `Portable`; for another backend, use `with_backend`.

To create an accelerated container, use `SmrSwap::try_new_accelerated(initial) -> Result<SmrSwap<T, Accelerated>, BarrierError>`. This is a constructor for `Accelerated`, not a method on every backend.

An error from `try_store`, `try_update`, `try_swap`, `try_update_and_fetch`, or `try_fetch_and_update` is reported after publication. Do not replay the write or its closure. `try_update` accepts an infallible `FnOnce(&T) -> T`, not a fallible callback; if the closure panics, publication has not happened. Drop any returned guard, then retry only `try_collect`. Initialization failure from `try_new_accelerated` also consumes its input; call `Accelerated::try_init()` first if the input must be available for a Portable fallback.

`CommittedError<R>` provides `error()` for the `BarrierError` and `into_parts()` to recover both the error and the normal output (which may be a guard):

```rust
use smr_swap::{Backend, BarrierError, SmrSwap};

fn increment<B: Backend>(swap: &mut SmrSwap<u64, B>) -> Option<BarrierError> {
    match swap.try_fetch_and_update(|n| n + 1) {
        Ok(guard) => {
            drop(guard);
            None
        }
        Err(committed) => {
            let (error, guard) = committed.into_parts();
            drop(guard);
            Some(error)
        }
    }
}
```

### `LocalReader<T, B: Backend = Portable>`

Thread-local read handle.

| Method | Description |
| -------- | ------------- |
| `load() -> ReadGuard<T, B>` | Read current value, returns RAII guard |
| `load_cloned() -> T` | Load and clone the current value (requires `T: Clone`) |
| `map<F, U>(f: F) -> U` | Apply function to value and return result |
| `filter<F>(f: F) -> Option<ReadGuard<T, B>>` | Conditionally return a guard |
| `is_pinned() -> bool` | Check if this reader is currently pinned |
| `version() -> usize` | Get current global version |
| `clone()` | Create a new `LocalReader` |
| `reader_factory() -> ReaderFactory<T, B>` | Create a shareable reader factory |
| `into_swmr() -> ReaderFactory<T, B>` | Consume this reader and return a reader factory |

Cloning a `LocalReader` registers a separate reader slot. A reader is `!Sync`; it can move between threads when `T: Send + Sync`. Reuse one reader per worker rather than sharing it concurrently.

### `ReaderFactory<T, B: Backend = Portable>`

A cloneable factory for `LocalReader`. It is `Send + Sync` when `T: Send + Sync`; otherwise it can be used locally.

| Method | Description |
|--------|-------------|
| `local_reader() -> LocalReader<T, B>` | Register a `LocalReader` for the current thread |
| `clone()` | Clone the factory; cross-thread sharing requires `T: Send + Sync` |

### `ReadGuard<'a, T, B: Backend = Portable>`

RAII guard, implements `Deref<Target = T>` and `AsRef<T>`, protects data from reclamation while guard is alive.

| Method | Description |
| -------- | ------------- |
| `version() -> usize` | Get the protection version; it is not an application commit ID |
| `cloned() -> T` | Clone the inner value and return it (requires `T: Clone`) |
| `into_inner() -> T` | Consume the guard and return cloned value (requires `T: Clone`) |
| `clone()` | Clone the same protected snapshot |

A guard is neither `Send` nor `Sync`. A nested load may see a newer value while retaining the outer guard's protection version; put an application commit ID in the value if one is needed.

### Standard Trait Implementations

| Type | Traits |
| ------ | -------- |
| `SmrSwap<T, B>` | `Debug` (requires `T: Debug`); `Default` and `From<T>` for `Portable` |
| `LocalReader<T, B>` | `Clone`, `Debug`; `Send` when `T: Send + Sync` |
| `ReaderFactory<T, B>` | `Clone`, `Debug`; `Send + Sync` when `T: Send + Sync` |
| `ReadGuard<'a, T, B>` | `Deref`, `AsRef`, `Clone`, `Debug` (requires `T: Debug`); neither `Send` nor `Sync` |

## Performance

Benchmark runs on 2026-12-13 used Linux x86_64 (kernel `7.3.8-xanmod1`), an AMD Ryzen 9 7950X (16 cores / 32 threads, boost disabled), and Rust/Cargo 1.100.1. The benchmark profile is optimized. The comparison suite uses Criterion 0.8.2 and runs each SMR-Swap workload with both backends when `Accelerated::try_init()` succeeds; backend initialization is outside the timed loops. The backend probe uses 15 samples per backend, with 262,144 reads and 4,096 writes per sample.

Commands:

```sh
cargo bench --bench comparison -- --noplot
cargo bench --bench backends
```

### Backend Comparison

The comparison suite measures both SMR-Swap backends against `arc-swap` and, for selected workloads, `Mutex` and `RwLock`. Times below are the central estimates reported by Criterion.

| Scenario | SMR-Swap (`Portable`) | SMR-Swap (`Accelerated`) | ArcSwap |
| ---------- | ---------------------: | -----------------------: | ------: |
| Single-thread read | 1.26 ns | **1.10 ns** | 2.89 ns |
| Single-thread write | **15.53 ns** | 153.47 ns | 18.62 ns |
| Multi-thread read (2 readers) | 1.19 ns | **0.93 ns** | 2.97 ns |
| Multi-thread read (4 readers) | 1.20 ns | **0.94 ns** | 3.01 ns |
| Multi-thread read (8 readers) | 1.23 ns | **0.97 ns** | 3.08 ns |
| Mixed read/write (1 writer + 2 readers) | **24.35 ns** | 155.91 ns | 74.57 ns |
| Mixed read/write (1 writer + 4 readers) | **27.86 ns** | 154.85 ns | 74.25 ns |
| Mixed read/write (1 writer + 8 readers) | **39.15 ns** | 197.95 ns | 90.15 ns |
| Batch read | 1.77 ns | **1.50 ns** | 3.50 ns |
| Writes while a reader holds a guard for 10 µs | **14.52 ns** | 193.89 ns | 30.70 ns |
| Read/write under allocation pressure | **470.80 ns** | 608.94 ns | 609.46 ns |

| Per-reader read/write loop ratio (1 writer + 2 readers) | SMR-Swap (`Portable`) | SMR-Swap (`Accelerated`) | ArcSwap | RwLock | Mutex |
| -------------------------------------- | ---------------------: | -----------------------: | ------: | -----: | ----: |
| 100:1 | **208.73 ns** | 294.10 ns | 462.06 ns | 3.79 µs | 4.39 µs |
| 10:1 | **80.65 ns** | 193.99 ns | 176.06 ns | 330.29 ns | 451.92 ns |
| 1:1 | **24.71 ns** | 155.71 ns | 146.57 ns | 68.54 ns | 110.55 ns |
| 1:10 | 176.00 ns | 1.54 µs | 1.42 µs | **88.46 ns** | 164.09 ns |
| 1:100 | 1.60 µs | 15.44 µs | 14.08 µs | **350.78 ns** | 517.19 ns |

The listed ratio is each reader's read-loop count to the writer's write-loop count; with two readers, the aggregate read count is twice the listed value.

| Multi-writer/multi-reader (SMR-Swap behind a Mutex) | SMR-Swap (`Portable`) | SMR-Swap (`Accelerated`) | ArcSwap | Mutex |
| ------------------------------------------- | --------------------: | ----------------------: | ------: | -----: |
| 4 writers + 4 readers | 423.58 ns | 1.55 µs | **270.26 ns** | 312.62 ns |
| 4 writers + 8 readers | 391.51 ns | 1.52 µs | **347.12 ns** | 483.64 ns |
| 4 writers + 16 readers | **397.02 ns** | 1.55 µs | 511.70 ns | 718.13 ns |

| Operation | SMR-Swap (`Portable`) | SMR-Swap (`Accelerated`) | ArcSwap | Mutex |
| --------- | --------------------: | ----------------------: | ------: | -----: |
| Creation | 52.22 ns | 52.68 ns | 23.70 ns | 11.81 ns |
| Drop | 31.15 ns | 28.61 ns | 27.62 ns | 20.47 ns |
| Local-reader clone | 49.13 ns | 48.89 ns | 2.66 ns | 2.47 ns |
| `is_pinned()` | 0.18 ns | 0.21 ns | N/A | N/A |
| `version()` | 0.19 ns | 0.22 ns | N/A | N/A |

### Backend Probe

The backend probe uses a `u64`, reuses one reader for the read loop, and times writes separately with and without a held reader pin. Values are median ns/op across 15 samples; brackets show the minimum and maximum sample.

| Backend | Reused read | Write (automatic collection) | Write (held pin) |
| -------- | ----------: | ---------------------------: | ---------------: |
| `Portable` | 1.64 [1.59, 1.66] | **9.90** [9.87, 11.87] | **10.29** [10.22, 11.00] |
| `Accelerated` | **1.21** [1.20, 1.27] | 105.82 [105.32, 116.64] | 14.59 [14.44, 32.45] |

### Analysis

`Accelerated` reduced read time by about 12% in the single-thread case and about 22% with eight readers. Its single-thread write result was about 10× slower, and mixed and write-heavy workloads also paid for the OS barrier used during collection. The standalone backend probe shows the same tradeoff: faster reused reads, but higher automatic-collection write cost.

`Portable` was faster in the mixed read/write and read/write-ratio scenarios. Under allocation pressure, `Portable` was faster, while `Accelerated` and ArcSwap were nearly tied. The lock benchmarks update the vector in place, while both SMR-Swap backends and ArcSwap publish newly allocated 64-element vectors, so those rows do not perform identical write work. The multi-writer case wraps SMR-Swap in a `Mutex`, adding serialization around its single-writer API.

These are synthetic microbenchmarks on one machine. In the custom concurrent cases, the reported time is elapsed wall time divided by Criterion's iteration count; it is not a sum of per-thread operation times. The held-guard case synchronizes the reader pin before writes begin. The batch-read case performs ten accesses per loaded guard on each of four reader threads. The allocation-pressure case uses 10,000-element vectors. Treat the numbers as results for these specific operations and sizes.

## Design

### Single-Writer Multiple-Reader Pattern

- **`SmrSwap<T>`** holds write capability, not `Clone`
  - Single writer guaranteed by ownership system
  - Wrap in `Mutex<SmrSwap<T>>` for multiple writers if needed

- **`LocalReader<T, B>`** is `!Sync`; it is `Send` when `T: Send + Sync`
  - Contains thread-local version information
  - Each thread should have its own `LocalReader`

### Memory Management

SMR-Swap uses `swmr-cell` for version-based memory reclamation:

- Old values are queued for reclamation on write; automatic collection starts after the retired count exceeds four
- Pinned values and the newest two retirements can remain in the queue after collection
- Use `try_collect()` to retry reclamation after an accelerated barrier error; it does not publish a value
- Long-lived guards can delay reclamation. Reader handles and factories can outlive the writer, delaying final destruction

## License

This project is licensed under either of

- Apache License, Version 2.0, ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.
