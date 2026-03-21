#![cfg_attr(not(feature = "std"), no_std)]

//! A minimal locking, version-based concurrent swap library.
//!
//! This library provides a mechanism to swap values atomically while allowing concurrent readers
//! to access the old value until they are done. It uses `swmr-cell` for version-based garbage collection.
//!
//! # Example
//!
//! ```rust
//! use smr_swap::SmrSwap;
//! use std::thread;
//!
//! let mut swap = SmrSwap::new(0);
//!
//! // Get a thread-local reader
//! let local = swap.local_reader();
//!
//! // Writer stores a new value
//! swap.store(1);
//!
//! // Read in another thread
//! let local2 = swap.local_reader();
//! let handle = thread::spawn(move || {
//!     let guard = local2.load();
//!     assert_eq!(*guard, 1);
//! });
//!
//! handle.join().unwrap();
//! ```

use core::fmt;
use core::ops::Deref;
use swmr_cell::SwmrCell;

// Re-export for backward compatibility
pub use swmr_cell::{
    LocalReader as CellLocalReader, PinGuard, SwmrReaderFactory as CellSwmrReader,
};

/// Main entry point for the SMR swap library.
///
/// A single-writer, multi-reader swap container with version-based garbage collection.
///
/// SMR swap 库的主入口点。
///
/// 单写多读的交换容器，带有基于版本的垃圾回收。
pub struct SmrSwap<T: 'static, const RP: bool = false> {
    cell: SwmrCell<T, RP>,
    local: LocalReader<T, RP>,
}

/// A handle for creating `LocalReader`s that can be shared across threads.
///
/// Unlike `LocalReader`, which is `!Sync` and bound to a single thread,
/// `ReaderFactory` is `Sync` and `Clone`. It acts as a factory for `LocalReader`s.
///
/// 可以跨线程共享的用于创建 `LocalReader` 的句柄。
///
/// 与 `!Sync` 且绑定到单个线程的 `LocalReader` 不同，
/// `ReaderFactory` 是 `Sync` 和 `Clone` 的。它充当 `LocalReader` 的工厂。
pub struct ReaderFactory<T: 'static, const RP: bool = false> {
    inner: CellSwmrReader<T, RP>,
}

impl<T: 'static, const RP: bool> ReaderFactory<T, RP> {
    /// Create a new `LocalReader` for the current thread.
    ///
    /// 为当前线程创建一个新的 `LocalReader`。
    #[inline]
    pub fn local_reader(&self) -> LocalReader<T, RP> {
        LocalReader {
            inner: self.inner.local_reader(),
        }
    }
}

impl<T: 'static, const RP: bool> Clone for ReaderFactory<T, RP> {
    #[inline]
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T: 'static, const RP: bool> fmt::Debug for ReaderFactory<T, RP> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReaderFactory")
            .field("read_preferred", &RP)
            .finish()
    }
}

/// Thread-local reader handle, not Sync.
///
/// Each thread should create its own `LocalReader` via `SmrSwap::local_reader()` and reuse it.
/// `LocalReader` is `!Sync` and should not be shared between threads.
///
/// 线程本地的读取句柄，不是 Sync。
///
/// 每个线程应该通过 `SmrSwap::local_reader()` 创建自己的 `LocalReader` 并重复使用。
/// `LocalReader` 是 `!Sync` 的，不应在线程之间共享。
pub struct LocalReader<T: 'static, const RP: bool = false> {
    inner: CellLocalReader<T, RP>,
}

/// RAII guard for reading values.
///
/// Dereference to access the value. The value is protected until the guard is dropped.
///
/// 用于读取值的 RAII 守卫。
///
/// 解引用以访问值。在守卫被 drop 之前，值是受保护的。
pub struct ReadGuard<'a, T: 'static, const RP: bool = false> {
    inner: PinGuard<'a, T, RP>,
}

impl<'a, T, const RP: bool> Deref for ReadGuard<'a, T, RP> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        &self.inner
    }
}

impl<'a, T, const RP: bool> Clone for ReadGuard<'a, T, RP> {
    #[inline]
    fn clone(&self) -> Self {
        ReadGuard {
            inner: self.inner.clone(),
        }
    }
}

// ============================================================================
// SmrSwap implementation
// ============================================================================

impl<T: 'static> SmrSwap<T, false> {
    /// Create a new SMR container with the given initial value.
    ///
    /// 使用给定的初始值创建新的 SMR 容器。
    #[inline]
    pub fn new(initial: T) -> Self {
        let cell = SwmrCell::builder()
            .auto_reclaim_threshold(Some(4))
            .build(initial);
        let local = LocalReader {
            inner: cell.local_reader(),
        };
        Self { cell, local }
    }
}

impl<T: 'static> SmrSwap<T, true> {
    /// Create a new SMR container with Read-Preferred optimization.
    ///
    /// This mode uses heavy memory barriers on the writer side to achieve
    /// zero-lock, zero-wait reads.
    ///
    /// 使用读优先优化创建新的 SMR 容器。
    /// 此模式在写者侧使用重内存屏障，以实现零锁、零等待读取。
    #[inline]
    pub fn new_read_preferred(initial: T) -> Self {
        let cell = SwmrCell::builder()
            .read_preferred()
            .auto_reclaim_threshold(Some(4))
            .build(initial);
        let local = LocalReader {
            inner: cell.local_reader(),
        };
        Self { cell, local }
    }
}

impl<T: 'static, const RP: bool> SmrSwap<T, RP> {
    /// Create a new thread-local reader for this container.
    ///
    /// Each thread should create its own `LocalReader` and reuse it.
    /// The `LocalReader` is `Send` but not `Sync`.
    ///
    /// 为此容器创建一个新的线程本地读取者。
    ///
    /// 每个线程应该创建自己的 `LocalReader` 并重复使用。
    /// `LocalReader` 是 `Send` 但不是 `Sync`。
    #[inline]
    pub fn local_reader(&self) -> LocalReader<T, RP> {
        LocalReader {
            inner: self.cell.local_reader(),
        }
    }

    /// Create a new `ReaderFactory` that can be shared across threads.
    ///
    /// `ReaderFactory` is `Sync` + `Clone` and acts as a factory for `LocalReader`s.
    /// This is useful for distributing reader creation capability to other threads.
    ///
    /// 创建一个新的 `ReaderFactory`，可以在线程之间共享。
    ///
    /// `ReaderFactory` 是 `Sync` + `Clone` 的，充当 `LocalReader` 的工厂。
    /// 这对于将读者创建能力分发给其他线程很有用。
    #[inline]
    pub fn reader_factory(&self) -> ReaderFactory<T, RP> {
        ReaderFactory {
            inner: self.cell.reader_factory(),
        }
    }

    /// Store a new value, making it visible to readers.
    ///
    /// The old value is retired and will be garbage collected when safe.
    ///
    /// 存储新值，使其对读者可见。
    ///
    /// 旧值已退休，将在安全时被垃圾回收。
    #[inline]
    pub fn store(&mut self, new_value: T) {
        self.cell.store(new_value);
    }

    /// Get a reference to the current value (writer-only, no pinning required).
    ///
    /// This is only accessible from the writer thread since `SmrSwap` is `!Sync`.
    ///
    /// 获取当前值的引用（仅写者可用，无需 pin）。
    ///
    /// 这只能从写者线程访问，因为 `SmrSwap` 是 `!Sync` 的。
    #[inline]
    pub fn get(&self) -> &T {
        self.cell.get()
    }

    /// Update the value using a closure.
    ///
    /// The closure receives the current value and should return the new value.
    /// This is equivalent to `swap.store(f(swap.get()))` but more ergonomic.
    ///
    /// 使用闭包更新值。
    ///
    /// 闭包接收当前值并应返回新值。
    /// 这相当于 `swap.store(f(swap.get()))` 但更符合人体工程学。
    #[inline]
    pub fn update<F>(&mut self, f: F)
    where
        F: FnOnce(&T) -> T,
    {
        self.cell.update(f);
    }

    /// Get the current global version.
    ///
    /// The version is incremented each time `store()` is called.
    ///
    /// 获取当前全局版本。
    ///
    /// 每次调用 `store()` 时版本会增加。
    #[inline]
    pub fn version(&self) -> usize {
        self.cell.version()
    }

    /// Get the number of retired objects waiting for garbage collection.
    ///
    /// 获取等待垃圾回收的已退休对象数量。
    #[inline]
    pub fn garbage_count(&self) -> usize {
        self.cell.garbage_count()
    }

    /// Get a reference to the previously stored value, if any.
    ///
    /// Returns `None` if no previous value exists (i.e., only the initial value has been stored).
    ///
    /// 获取上一个存储值的引用（如果存在）。
    ///
    /// 如果不存在上一个值（即只存储了初始值），则返回 `None`。
    #[inline]
    pub fn previous(&self) -> Option<&T> {
        self.cell.previous()
    }

    /// Manually trigger garbage collection.
    ///
    /// This is usually not necessary as garbage is collected automatically.
    ///
    /// 手动触发垃圾回收。
    ///
    /// 通常不需要，因为垃圾会自动回收。
    #[inline]
    pub fn collect(&mut self) {
        self.cell.collect();
    }

    /// Read the current value with RAII guard.
    ///
    /// Returns a `ReadGuard` that can be dereferenced to access the value.
    /// The value is protected until the guard is dropped.
    ///
    /// 使用 RAII 守卫读取当前值。
    ///
    /// 返回一个可以解引用来访问值的 `ReadGuard`。
    /// 在守卫被 drop 之前，值是受保护的。
    #[inline]
    pub fn load(&self) -> ReadGuard<'_, T, RP> {
        self.local.load()
    }

    /// Load the current value and clone it.
    ///
    /// This is a convenience method equivalent to `self.load().cloned()`.
    ///
    /// # Example
    ///
    /// ```rust
    /// use smr_swap::SmrSwap;
    ///
    /// let swap = SmrSwap::new(String::from("hello"));
    ///
    /// // Instead of: (*swap.load()).clone()
    /// // Or: swap.load().cloned()
    /// let value: String = swap.load_cloned();
    /// assert_eq!(value, "hello");
    /// ```
    ///
    /// 加载当前值并克隆它。
    ///
    /// 这是一个便捷方法，等同于 `self.load().cloned()`。
    #[inline]
    pub fn load_cloned(&self) -> T
    where
        T: Clone,
    {
        self.load().cloned()
    }

    /// Atomically swap the current value with a new one.
    ///
    /// Returns the old value.
    ///
    /// 原子地将当前值与新值交换。
    ///
    /// 返回旧的值。
    #[inline]
    pub fn swap(&mut self, new_value: T) -> T
    where
        T: Clone,
    {
        let old_value = self.cell.get().clone();
        self.cell.store(new_value);
        old_value
    }

    /// Apply a closure function to the current value and return the result.
    ///
    /// The closure receives a reference to the current value and returns a new value.
    /// Returns a guard to the new value.
    ///
    /// 对当前值应用闭包函数并返回结果。
    ///
    /// 闭包接收当前值的引用，返回新值。
    /// 返回新值的守卫。
    #[inline]
    pub fn update_and_fetch<F>(&mut self, f: F) -> ReadGuard<'_, T, RP>
    where
        F: FnOnce(&T) -> T,
    {
        let new_value = f(self.cell.get());
        self.cell.store(new_value);
        self.local.load()
    }

    /// Apply a closure function to the current value with mutable access to both.
    ///
    /// The closure receives the current value and should return the new value.
    /// Returns a guard to the old value (before update).
    ///
    /// 对当前值应用闭包函数，具有对两者的可变访问。
    ///
    /// 闭包接收当前值并应返回新值。
    /// 返回旧值（更新前）的守卫。
    #[inline]
    pub fn fetch_and_update<F>(&mut self, f: F) -> ReadGuard<'_, T, RP>
    where
        F: FnOnce(&T) -> T,
    {
        let old_guard = self.local.load();
        let new_value = f(self.cell.get());
        self.cell.store(new_value);
        old_guard
    }
}

// ============================================================================
// LocalReader implementation
// ============================================================================

impl<T: 'static, const RP: bool> LocalReader<T, RP> {
    /// Read the current value with RAII guard.
    ///
    /// Returns a `ReadGuard` that holds the pin and the reference.
    /// The pin is automatically released when the guard is dropped.
    ///
    /// 使用 RAII 守卫读取当前值。
    ///
    /// 返回一个持有 pin 和引用的 `ReadGuard`。
    /// 当守卫被 drop 时，pin 会自动释放。
    #[inline]
    pub fn load(&self) -> ReadGuard<'_, T, RP> {
        ReadGuard {
            inner: self.inner.pin(),
        }
    }

    /// Check if this reader is currently pinned.
    ///
    /// 检查此读者当前是否被 pin。
    #[inline]
    pub fn is_pinned(&self) -> bool {
        self.inner.is_pinned()
    }

    /// Get the current global version.
    ///
    /// Note: This returns the global version, not the pinned version.
    /// To get the pinned version, use `ReadGuard::version()`.
    ///
    /// 获取当前全局版本。
    ///
    /// 注意：这返回全局版本，而不是 pin 的版本。
    /// 要获取 pin 的版本，请使用 `ReadGuard::version()`。
    #[inline]
    pub fn version(&self) -> usize {
        self.inner.version()
    }

    /// Apply a closure function to the current value and transform the result.
    ///
    /// This method reads the current value, applies the closure to transform it,
    /// and returns the transformed result.
    ///
    /// 对当前值应用闭包函数并转换结果。
    ///
    /// 这个方法读取当前值，应用闭包进行转换，并返回转换后的结果。
    #[inline]
    pub fn map<F, U>(&self, f: F) -> U
    where
        F: FnOnce(&T) -> U,
    {
        let guard = self.inner.pin();
        f(&*guard)
    }

    /// Apply a closure function to the current value, returning Some if the closure returns true.
    ///
    /// 对当前值应用闭包函数，如果闭包返回 true 则返回 Some。
    #[inline]
    pub fn filter<F>(&self, f: F) -> Option<ReadGuard<'_, T, RP>>
    where
        F: FnOnce(&T) -> bool,
    {
        let guard = self.inner.pin();
        if f(&*guard) {
            Some(ReadGuard { inner: guard })
        } else {
            None
        }
    }

    /// Load the current value and clone it.
    ///
    /// This is a convenience method equivalent to `self.load().cloned()`.
    ///
    /// # Example
    ///
    /// ```rust
    /// use smr_swap::SmrSwap;
    ///
    /// let swap = SmrSwap::new(String::from("hello"));
    /// let local = swap.local_reader();
    ///
    /// // Instead of: (*local.load()).clone()
    /// // Or: local.load().cloned()
    /// let value: String = local.load_cloned();
    /// assert_eq!(value, "hello");
    /// ```
    ///
    /// 加载当前值并克隆它。
    ///
    /// 这是一个便捷方法，等同于 `self.load().cloned()`。
    #[inline]
    pub fn load_cloned(&self) -> T
    where
        T: Clone,
    {
        self.load().cloned()
    }

    /// Create a new `ReaderFactory` from this `LocalReader`.
    ///
    /// `ReaderFactory` is `Sync` + `Clone` and acts as a factory for `LocalReader`s.
    /// 此方法等同于调用 `swap.reader_factory()`，但使用 `LocalReader` 对共享状态的引用。
    #[inline]
    pub fn reader_factory(&self) -> ReaderFactory<T, RP> {
        ReaderFactory {
            inner: self.inner.reader_factory(),
        }
    }

    /// Convert this `LocalReader` into a `ReaderFactory`.
    ///
    /// This consumes the `LocalReader` and returns a `ReaderFactory`
    /// that can be sent to another thread to create new `LocalReader`s.
    ///
    /// 将此 `LocalReader` 转换为 `ReaderFactory`。
    /// 这会消耗 `LocalReader` 并返回一个 `ReaderFactory`，
    /// 该 `ReaderFactory` 可以发送到另一个线程以创建新 `LocalReader`。
    #[inline]
    pub fn into_swmr(self) -> ReaderFactory<T, RP> {
        ReaderFactory {
            inner: self.inner.into_swmr(),
        }
    }
}

impl<T: 'static, const RP: bool> Clone for LocalReader<T, RP> {
    #[inline]
    fn clone(&self) -> Self {
        LocalReader {
            inner: self.inner.clone(),
        }
    }
}

impl<T: 'static, const RP: bool> fmt::Debug for LocalReader<T, RP> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalReader")
            .field("is_pinned", &self.is_pinned())
            .field("version", &self.version())
            .field("read_preferred", &RP)
            .finish()
    }
}

// ============================================================================
// ReadGuard additional implementations
// ============================================================================

impl<T: 'static, const RP: bool> ReadGuard<'_, T, RP> {
    /// Get the version that this guard is pinned to.
    ///
    /// 获取此守卫被 pin 到的版本。
    #[inline]
    pub fn version(&self) -> usize {
        self.inner.version()
    }

    /// Clone the inner value and return it.
    ///
    /// This is useful when you need to return the value instead of the guard.
    ///
    /// # Example
    ///
    /// ```rust
    /// use smr_swap::SmrSwap;
    ///
    /// let swap = SmrSwap::new(42);
    /// let value: i32 = swap.load().cloned();
    /// assert_eq!(value, 42);
    /// ```
    ///
    /// 克隆内部值并返回。
    ///
    /// 当你需要返回值而不是守卫时很有用。
    #[inline]
    pub fn cloned(&self) -> T
    where
        T: Clone,
    {
        self.deref().clone()
    }

    /// Convert the guard into the inner value by cloning.
    ///
    /// This consumes the guard and returns a clone of the inner value.
    ///
    /// 通过克隆将守卫转换为内部值。
    ///
    /// 这会消耗守卫并返回内部值的克隆。
    #[inline]
    pub fn into_inner(self) -> T
    where
        T: Clone,
    {
        self.deref().clone()
    }
}

impl<T: 'static, const RP: bool> AsRef<T> for ReadGuard<'_, T, RP> {
    #[inline]
    fn as_ref(&self) -> &T {
        self.deref()
    }
}

impl<T: fmt::Debug + 'static, const RP: bool> fmt::Debug for ReadGuard<'_, T, RP> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadGuard")
            .field("value", &self.deref())
            .field("version", &self.version())
            .field("read_preferred", &RP)
            .finish()
    }
}

// ============================================================================
// Standard Trait Implementations
// 标准 trait 实现
// ============================================================================

impl<T: Default + 'static> Default for SmrSwap<T, false> {
    /// Create a new SmrSwap with the default value.
    ///
    /// 使用默认值创建一个新的 SmrSwap。
    #[inline]
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: 'static> From<T> for SmrSwap<T, false> {
    /// Create a new SmrSwap from a value.
    ///
    /// 从一个值创建一个新的 SmrSwap。
    #[inline]
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T: fmt::Debug + 'static, const RP: bool> fmt::Debug for SmrSwap<T, RP> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmrSwap")
            .field("value", self.get())
            .field("version", &self.version())
            .field("garbage_count", &self.garbage_count())
            .field("read_preferred", &RP)
            .finish()
    }
}

#[cfg(test)]
mod tests;
