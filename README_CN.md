# SMR-Swap: 基于版本的单写多读交换容器

[![Crates.io](https://img.shields.io/crates/v/smr-swap)](https://crates.io/crates/smr-swap)
[![Documentation](https://docs.rs/smr-swap/badge.svg)](https://docs.rs/smr-swap)
[![License](https://img.shields.io/crates/l/smr-swap)](LICENSE-MIT)
![no_std compatible](https://img.shields.io/badge/no_std-compatible-success.svg)

一个高性能的 Rust 库，使用基于版本的内存回收机制，安全地在单个写入者和多个读取者之间共享可变数据。

[English](README.md) | [中文文档](README_CN.md)

## 特性

- **基于版本的读取**: 读取者在访问快照时会 pin 版本；读取者注册和内存回收可能需要同步
- **高性能**: 针对读写操作进行了优化
- **简洁 API**: 仅三个核心类型 `SmrSwap`、`LocalReader`、`ReadGuard`
- **内存安全**: 使用基于版本的回收机制（通过 `swmr-cell`）防止 Use-After-Free
- **零拷贝读取**: 读取者通过 RAII 守卫直接获得当前值的引用
- **no_std 兼容**: 支持具有指针原子操作和分配器的 `no_std` 目标；需启用 `spin` 使用 no_std 锁实现

## 快速开始

### 安装

在 `Cargo.toml` 中添加：

```toml
[dependencies]
smr-swap = "0.11"
```

### no_std 用法

对于 `no_std` 目标，请禁用默认 feature 并启用 `spin`。目标必须支持指针原子操作，并提供分配器：

```toml
[dependencies]
smr-swap = { version = "0.11", default-features = false, features = ["spin"] }
```

### 基本用法

```rust
use smr_swap::SmrSwap;
use std::thread;

fn main() {
    // 创建一个新的 SMR 容器
    let mut swap = SmrSwap::new(0);

    // 为当前线程获取本地读取句柄
    let local = swap.local_reader();

    // 写入者存储新值
    swap.store(1);

    // 在另一个线程中读取
    let local2 = swap.local_reader();
    let handle = thread::spawn(move || {
        let guard = local2.load();
        assert_eq!(*guard, 1);
    });

    handle.join().unwrap();
}
```

### 多线程读取

```rust
use smr_swap::SmrSwap;
use std::thread;

fn main() {
    let mut swap = SmrSwap::new(vec![1, 2, 3]);
    
    // 为每个线程创建独立的 LocalReader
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

    // 写入者存储新值
    swap.store(vec![4, 5, 6]);

    for handle in handles {
        handle.join().unwrap();
    }
}
```

### 使用闭包操作

```rust
use smr_swap::SmrSwap;

fn main() {
    let mut swap = SmrSwap::new(vec![1, 2, 3]);
    let local = swap.local_reader();

    // 使用 map 转换值
    let sum: i32 = local.map(|v| v.iter().sum());
    println!("Sum: {}", sum);

    // 使用 filter 条件性获取守卫
    if let Some(guard) = local.filter(|v| v.len() > 2) {
        println!("Vector has more than 2 elements: {:?}", *guard);
    }

    // 使用 update_and_fetch 更新并获取新值
    let new_guard = swap.update_and_fetch(|v| {
        let mut new_vec = v.clone();
        new_vec.push(4);
        new_vec
    });
    println!("New value: {:?}", *new_guard);
}
```

### 使用 `ReaderFactory` 共享读取者创建能力

如果需要将创建读取者的能力分发给多个线程（例如，在线程动态变化的线程池中），可以使用 `ReaderFactory`。它可克隆；当 `T: Send + Sync` 时实现 `Send + Sync`。与 `LocalReader` 不同，只有调用 `local_reader()` 时才会注册读取者槽。

```rust
use smr_swap::SmrSwap;
use std::thread;

let mut swap = SmrSwap::new(0);

// 创建一个可以共享的 ReaderFactory 工厂
let reader_factory = swap.reader_factory();

for i in 0..3 {
    // 为每个线程克隆工厂
    let factory = reader_factory.clone();
    
    thread::spawn(move || {
        // 使用工厂在线程上创建 LocalReader
        let local = factory.local_reader();
        
        // ... 使用 local reader ...
    });
}
```

### 选择 Backend

`SmrSwap<T>` 默认使用 `Portable` backend。它不探测操作系统，并提供无错误的写方法。如需使用操作系统加速的屏障，请在创建读取者之前初始化 `Accelerated`。目标可能不支持加速，后续屏障调用也可能失败。

```rust
use smr_swap::{Accelerated, BarrierError, SmrSwap};

fn start() -> Result<SmrSwap<u64, Accelerated>, BarrierError> {
    SmrSwap::try_new_accelerated(42)
}
```

即使探测失败，`try_new_accelerated` 也会消耗初始值。若要在回退时保留它，请先探测，再把选定的 backend 传给 `with_backend`：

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
        eprintln!("使用 Portable: {error}");
        serve(SmrSwap::new(initial))
    }
};
assert_eq!(len, 5);
```

容器及其所有读取者使用同一个 backend。泛型参数现在是 backend 类型（`B: Backend`），取代旧版的 `const RP: bool`。

## 核心概念

### Backend

第二个类型参数是 backend 类型，默认为 `Portable`：

- **`Portable`** 在读取端和写入端都执行完整的顺序一致性屏障。无需探测操作系统，普通写方法不会返回错误。
- **`Accelerated`** 会在 `Accelerated::try_init()` 时探测操作系统是否支持屏障。读取路径使用编译器屏障，回收时执行选定的操作系统操作。初始化可能失败，后续的重量级屏障也可能失败。

Backend trait 已封闭，容器生命周期内 backend 固定。一个容器创建的所有读取者都使用同一个 backend。旧版 `SmrSwap<T, const RP: bool>` 现在改为 `SmrSwap<T, B: Backend>`。

### 类型层次

| 类型 | 角色 | 关键方法 |
| ------ | ------ | -------- |
| `SmrSwap<T, B = Portable>` | 主容器和写入能力 | `with_backend()`, `try_store()`, `get()`, `load()`, `local_reader()`, `try_collect()` |
| `LocalReader<T, B = Portable>` | 线程本地读取句柄 | `load()`, `map()`, `filter()`, `is_pinned()`, `version()` |
| `ReaderFactory<T, B = Portable>` | 线程间共享的读取者工厂 | `local_reader()` |
| `ReadGuard<'a, T, B = Portable>` | RAII 守卫，保护读取期间的数据 | `Deref`, `AsRef`, `version()` |

```text
SmrSwap  ──local_reader()──►  LocalReader<T, B>  ──load()──►  ReadGuard
 (主容器)              (线程本地)                      (RAII 守卫)
```

### 为什么需要 LocalReader？

`LocalReader<T, B>` 是线程本地的读取句柄：

- 每个线程应该创建自己的 `LocalReader<T, B>` 并重复使用
- `LocalReader<T, B>` 是 `!Sync`；当 `T: Send + Sync` 时可以在线程间移动，但不应同时共享
- 包含线程本地的版本追踪信息，用于安全的内存回收

## API 概览

### `SmrSwap<T, B: Backend = Portable>`

主入口点，持有数据和写入能力。`B` 默认为 `Portable`。

所有 backend 都支持以下方法：

| 方法 | 描述 |
| ------ | ------ |
| `with_backend(initial: T, backend: B) -> SmrSwap<T, B>` | 使用选定 backend 创建容器 |
| `local_reader() -> LocalReader<T, B>` | 创建线程本地的读取句柄 |
| `reader_factory() -> ReaderFactory<T, B>` | 创建可共享的读取者工厂 |
| `try_store(new_value: T) -> Result<(), BarrierError>` | 发布新值；返回错误表示写入已提交，但自动回收失败 |
| `get() -> &T` | 获取当前值的引用（仅写者，无需 pin） |
| `try_update(f: FnOnce(&T) -> T) -> Result<(), BarrierError>` | 闭包仅执行一次并发布；错误发生在提交之后 |
| `load() -> ReadGuard<T, B>` | 使用内部句柄读取当前值 |
| `load_cloned() -> T` | 加载并克隆当前值（需要 `T: Clone`） |
| `try_swap(new_value: T) -> Result<T, CommittedError<T>>` | 发布新值并返回旧值的克隆（需要 `T: Clone`）；错误中保留该克隆 |
| `try_update_and_fetch(f) -> Result<ReadGuard<T, B>, CommittedError<ReadGuard<T, B>>>` | 发布一次并返回新值的守卫 |
| `try_fetch_and_update(f) -> Result<ReadGuard<T, B>, CommittedError<ReadGuard<T, B>>>` | pin 旧值，发布一次，并返回旧值的守卫 |
| `version() -> usize` | 获取当前全局版本 |
| `garbage_count() -> usize` | 获取等待回收的垃圾数量 |
| `previous() -> Option<&T>` | 获取上一个存储值的引用 |
| `try_collect() -> Result<(), BarrierError>` | 重试回收，不发布新值 |

只有 `SmrSwap<T, Portable>` 提供无错误的 `new`、`store`、`update`、`collect`、`swap`、`update_and_fetch` 和 `fetch_and_update`。`new` 选择 `Portable`；其他 backend 使用 `with_backend`。

创建加速容器时，调用 `SmrSwap::try_new_accelerated(initial) -> Result<SmrSwap<T, Accelerated>, BarrierError>`。这是 `Accelerated` 的构造方法，不是所有 backend 都有的方法。

`try_store`、`try_update`、`try_swap`、`try_update_and_fetch` 或 `try_fetch_and_update` 返回错误时，写入已完成。不要重放写入或闭包。`try_update` 接受不可失败的 `FnOnce(&T) -> T`，不接受可失败的回调；如果闭包 panic，则不会发布新值。释放任何返回的守卫，然后只重试 `try_collect`。`try_new_accelerated` 探测失败时也会消耗初始值；若要保留初始值以便回退到 Portable，请先调用 `Accelerated::try_init()`。

`CommittedError<R>` 提供 `error()` 获取 `BarrierError`，并通过 `into_parts()` 取回错误和常规输出（输出也可能是守卫）：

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

线程本地的读取句柄。

| 方法 | 描述 |
| ------ | ------ |
| `load() -> ReadGuard<T, B>` | 读取当前值，返回 RAII 守卫 |
| `load_cloned() -> T` | 加载并克隆当前值（需要 `T: Clone`） |
| `map<F, U>(f: F) -> U` | 对值应用函数并返回结果 |
| `filter<F>(f: F) -> Option<ReadGuard<T, B>>` | 条件性返回守卫 |
| `is_pinned() -> bool` | 检查此读者是否当前被 pin |
| `version() -> usize` | 获取当前全局版本 |
| `clone()` | 创建新的 `LocalReader` |
| `reader_factory() -> ReaderFactory<T, B>` | 创建可共享的读取者工厂 |
| `into_swmr() -> ReaderFactory<T, B>` | 消耗此读取者并返回读取者工厂 |

克隆 `LocalReader` 会注册独立的读取者槽。读取者是 `!Sync`；当 `T: Send + Sync` 时可以在线程间移动。每个工作线程应复用自己的读取者，而不是同时共享一个读取者。

### `ReaderFactory<T, B: Backend = Portable>`

可克隆的 `LocalReader` 工厂。当 `T: Send + Sync` 时，它实现 `Send + Sync`；否则仅可在本地使用。

| 方法 | 描述 |
|------|------|
| `local_reader() -> LocalReader<T, B>` | 为当前线程注册一个 `LocalReader` |
| `clone()` | 克隆工厂；跨线程共享需要 `T: Send + Sync` |

### `ReadGuard<'a, T, B: Backend = Portable>`

RAII 守卫，实现 `Deref<Target = T>` and `AsRef<T>`，在守卫存活期间保护数据不被回收。

| 方法 | 描述 |
| ------ | ------ |
| `version() -> usize` | 获取保护版本；它不是业务提交编号 |
| `cloned() -> T` | 克隆内部值并返回（需要 `T: Clone`） |
| `into_inner() -> T` | 消耗守卫并返回克隆的值（需要 `T: Clone`） |
| `clone()` | 克隆并继续保护同一个快照 |

守卫既不是 `Send` 也不是 `Sync`。嵌套读取可能看到较新的值，同时仍沿用外层守卫的保护版本；如果需要业务提交编号，请将它保存在值中。

### 标准 Trait 实现

| 类型 | Trait |
| ------ | ------- |
| `SmrSwap<T, B>` | `Debug` (要求 `T: Debug`)；`Portable` 实现 `Default` 和 `From<T>` |
| `LocalReader<T, B>` | `Clone`, `Debug`；当 `T: Send + Sync` 时实现 `Send` |
| `ReaderFactory<T, B>` | `Clone`, `Debug`；当 `T: Send + Sync` 时实现 `Send + Sync` |
| `ReadGuard<'a, T, B>` | `Deref`, `AsRef`, `Clone`, `Debug` (要求 `T: Debug`)；不实现 `Send` 或 `Sync` |

## 性能测试

测试于 2026-12-13 在本地运行：Linux x86_64（内核 `7.3.8-xanmod1`）、AMD Ryzen 9 7950X（16 核 / 32 线程，已关闭 CPU Boost）、Rust/Cargo 1.100.1，使用优化的 bench profile。对比套件使用 Criterion 0.8.2；在 `Accelerated::try_init()` 成功时，每项 SMR-Swap 负载都会分别测试两个 backend，初始化不计入耗时。backend 微基准每个 backend 采样 15 次，每个样本执行 262,144 次读取和 4,096 次写入。

运行命令：

```sh
cargo bench --bench comparison -- --noplot
cargo bench --bench backends
```

### Backend 对比

对比套件分别测试两个 SMR-Swap backend，并与 `arc-swap` 对比；部分负载也包含 `Mutex` 和 `RwLock`。下表为 Criterion 报告的中心估计值。

| 场景 | SMR-Swap (`Portable`) | SMR-Swap (`Accelerated`) | ArcSwap |
| ---------- | ---------------------: | -----------------------: | ------: |
| 单线程读取 | 1.26 ns | **1.10 ns** | 2.89 ns |
| 单线程写入 | **15.53 ns** | 153.47 ns | 18.62 ns |
| 多线程读取（2 个读取者） | 1.19 ns | **0.93 ns** | 2.97 ns |
| 多线程读取（4 个读取者） | 1.20 ns | **0.94 ns** | 3.01 ns |
| 多线程读取（8 个读取者） | 1.23 ns | **0.97 ns** | 3.08 ns |
| 混合读写（1 写 + 2 读） | **24.35 ns** | 155.91 ns | 74.57 ns |
| 混合读写（1 写 + 4 读） | **27.86 ns** | 154.85 ns | 74.25 ns |
| 混合读写（1 写 + 8 读） | **39.15 ns** | 197.95 ns | 90.15 ns |
| 批量读取 | 1.77 ns | **1.50 ns** | 3.50 ns |
| 读取者持有守卫 10 µs 时的写入 | **14.52 ns** | 193.89 ns | 30.70 ns |
| 分配压力下的读写 | **470.80 ns** | 608.94 ns | 609.46 ns |

| 每个读取者的读写循环比例（1 写 + 2 读） | SMR-Swap (`Portable`) | SMR-Swap (`Accelerated`) | ArcSwap | RwLock | Mutex |
| ----------------------- | ---------------------: | -----------------------: | ------: | -----: | ----: |
| 100:1 | **208.73 ns** | 294.10 ns | 462.06 ns | 3.79 µs | 4.39 µs |
| 10:1 | **80.65 ns** | 193.99 ns | 176.06 ns | 330.29 ns | 451.92 ns |
| 1:1 | **24.71 ns** | 155.71 ns | 146.57 ns | 68.54 ns | 110.55 ns |
| 1:10 | 176.00 ns | 1.54 µs | 1.42 µs | **88.46 ns** | 164.09 ns |
| 1:100 | 1.60 µs | 15.44 µs | 14.08 µs | **350.78 ns** | 517.19 ns |

表中比例表示每个读取者的读取循环数与写入者写入循环数之比；由于有两个读取者，合计读取次数是该比例的两倍。

| 多写多读（SMR-Swap 外包 Mutex） | SMR-Swap (`Portable`) | SMR-Swap (`Accelerated`) | ArcSwap | Mutex |
| ------------------------------ | --------------------: | ----------------------: | ------: | -----: |
| 4 写 + 4 读 | 423.58 ns | 1.55 µs | **270.26 ns** | 312.62 ns |
| 4 写 + 8 读 | 391.51 ns | 1.52 µs | **347.12 ns** | 483.64 ns |
| 4 写 + 16 读 | **397.02 ns** | 1.55 µs | 511.70 ns | 718.13 ns |

| 操作 | SMR-Swap (`Portable`) | SMR-Swap (`Accelerated`) | ArcSwap | Mutex |
| --------- | --------------------: | ----------------------: | ------: | -----: |
| 创建 | 52.22 ns | 52.68 ns | 23.70 ns | 11.81 ns |
| 销毁 | 31.15 ns | 28.61 ns | 27.62 ns | 20.47 ns |
| 克隆本地读取者 | 49.13 ns | 48.89 ns | 2.66 ns | 2.47 ns |
| `is_pinned()` | 0.18 ns | 0.21 ns | 不适用 | 不适用 |
| `version()` | 0.19 ns | 0.22 ns | 不适用 | 不适用 |

### Backend 微基准

使用 `u64` 测试；读取循环复用一个读取者。写入分别在没有 pin 和有读取者 pin 的情况下计时。结果是 15 个样本的中位数，方括号内为样本最小值和最大值，单位为 ns/op。

| Backend | 复用读取 | 写入（自动回收） | 写入（持有 pin） |
| -------- | --------: | ----------------: | ---------------: |
| `Portable` | 1.64 [1.59, 1.66] | **9.90** [9.87, 11.87] | **10.29** [10.22, 11.00] |
| `Accelerated` | **1.21** [1.20, 1.27] | 105.82 [105.32, 116.64] | 14.59 [14.44, 32.45] |

### 性能分析

`Accelerated` 的读取耗时在单线程下比 `Portable` 低约 12%，8 个读取者时低约 22%。但其单线程写入约慢 10 倍，混合读写和写入密集负载也受到回收时操作系统屏障的影响。独立 backend 微基准也显示了相同取舍：复用读取更快，自动回收写入成本更高。

混合读写和读写比例场景中，`Portable` 更快。分配压力下，`Portable` 更快，而 `Accelerated` 与 ArcSwap 的结果几乎相同。锁基准对向量进行原地更新，而两个 SMR-Swap backend 和 ArcSwap 会发布新分配的 64 项向量，因此这些行的写入工作并不完全相同。多写者场景还会在 SMR-Swap 外包一层 `Mutex`，以串行化其单写者 API。

这些是单台机器上的合成微基准。自定义并发场景报告的是整个线程作用域的耗时除以 Criterion 迭代次数，并非各线程操作耗时的总和。持有守卫场景会先同步确认读取者已 pin，再开始写入。批量读取场景中，4 个读取线程各自加载一个守卫并访问 10 次；分配压力场景使用长度为 10,000 的向量。请将结果理解为这些具体操作和数据规模下的测量值。

## 设计原理

### 单写多读模式

- **`SmrSwap<T>`** 持有写入能力，不可 `Clone`
  - 通过所有权系统保证单个写入者
  - 如需多写入者，可包装在 `Mutex<SmrSwap<T>>` 中

- **`LocalReader<T, B>`** 是 `!Sync`；当 `T: Send + Sync` 时实现 `Send`
  - 包含线程本地的版本信息
  - 每个线程应有自己的 `LocalReader`

### 内存管理

SMR-Swap 使用 `swmr-cell` 库进行基于版本的内存回收：

- 写入时旧值会加入回收队列；待回收数量超过四个后开始自动回收
- 被 pin 的值和最新的两次退休记录可能在回收后仍留在队列中
- 加速屏障出错后，可用 `try_collect()` 重试回收；它不会发布新值
- 长期持有的守卫会延迟回收。读取者句柄和工厂可以长于写者，延迟最终析构

## 许可证

本项目采用以下任一许可证授权：

- Apache License, Version 2.0, ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

由你选择。
