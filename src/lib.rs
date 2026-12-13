#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(not(swmr_loom), doc = include_str!("../README.md"))]
#![cfg_attr(
    swmr_loom,
    doc = "Loom models for smr-swap. Use only inside a Loom model."
)]

#[cfg(all(swmr_loom, not(feature = "loom")))]
compile_error!("--cfg swmr_loom requires --features loom");

use core::{any::type_name, error::Error, fmt, ops::Deref};
use swmr_cell::SwmrCell;

pub use swmr_cell::{
    Accelerated, Backend, BarrierError, LocalReader as CellLocalReader, PinGuard, Portable,
    SwmrReaderFactory as CellSwmrReader,
};

/// A write committed, but automatic reclamation failed. **Do not replay the write.**
///
/// Use [`Self::into_parts`] to recover the normal return value (possibly a
/// guard borrowing the writer). Drop that guard before retrying collection.
/// Formatting the error does not format the application value.
///
/// 写入已提交，但自动回收失败。取出业务结果并释放守卫后，只重试回收。
pub struct CommittedError<R> {
    error: BarrierError,
    output: R,
}

impl<R> CommittedError<R> {
    /// The barrier failure after publication.
    pub fn error(&self) -> &BarrierError {
        &self.error
    }

    /// Recover the barrier error and the result of the committed write.
    pub fn into_parts(self) -> (BarrierError, R) {
        (self.error, self.output)
    }
}

impl<R> fmt::Debug for CommittedError<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommittedError")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl<R> fmt::Display for CommittedError<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "write committed; automatic reclamation failed: {}",
            self.error
        )
    }
}

impl<R> Error for CommittedError<R> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.error)
    }
}

#[inline]
fn committed<R>(status: Result<(), BarrierError>, output: R) -> Result<R, CommittedError<R>> {
    match status {
        Ok(()) => Ok(output),
        Err(error) => Err(CommittedError { error, output }),
    }
}

/// Main entry point for the SMR swap library.
///
/// A single-writer, multi-reader swap container with version-based garbage collection.
///
/// SMR swap 库的主入口点。
///
/// 单写多读的交换容器，带有基于版本的垃圾回收。
///
/// The second parameter is a [`Backend`] type, not a boolean.
/// ```compile_fail,E0747
/// use smr_swap::SmrSwap;
/// type Legacy = SmrSwap<u32, true>;
/// ```
///
/// Only [`Portable`] has an infallible write API.
/// ```compile_fail,E0599
/// use smr_swap::{Accelerated, SmrSwap};
/// fn wrong(swap: &mut SmrSwap<u32, Accelerated>) { swap.store(1); }
/// ```
///
/// The writer itself cannot be shared.
/// ```compile_fail,E0277
/// fn shared<T: Sync>() {}
/// shared::<smr_swap::SmrSwap<u32>>();
/// ```
pub struct SmrSwap<T: 'static, B: Backend = Portable> {
    cell: SwmrCell<T, B>,
    local: LocalReader<T, B>,
}

/// A cloneable factory for registering new [`LocalReader`]s.
/// Send and Sync when `T: Send + Sync`; otherwise usable locally.
///
/// 工厂可克隆。仅当 `T: Send + Sync` 时才可跨线程共享。
///
/// ```compile_fail,E0277
/// use core::cell::Cell;
/// fn movable<T: Send>() {}
/// movable::<smr_swap::ReaderFactory<Cell<u32>>>();
/// ```
pub struct ReaderFactory<T: 'static, B: Backend = Portable> {
    inner: CellSwmrReader<T, B>,
}

impl<T: 'static, B: Backend> ReaderFactory<T, B> {
    /// Create a new `LocalReader` for the current thread.
    ///
    /// 为当前线程创建一个新的 `LocalReader`。
    #[inline]
    pub fn local_reader(&self) -> LocalReader<T, B> {
        LocalReader {
            inner: self.inner.local_reader(),
        }
    }
}

impl<T: 'static, B: Backend> Clone for ReaderFactory<T, B> {
    #[inline]
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T: 'static, B: Backend> fmt::Debug for ReaderFactory<T, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReaderFactory")
            .field("backend", &type_name::<B>())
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
///
/// ```compile_fail,E0277
/// fn shared<T: Sync>() {}
/// shared::<smr_swap::LocalReader<u32>>();
/// ```
///
/// A local reader retains its backend.
/// ```compile_fail,E0308
/// use smr_swap::{Accelerated, LocalReader, ReaderFactory};
/// fn wrong(f: ReaderFactory<u32, Accelerated>) -> LocalReader<u32> {
///     f.local_reader()
/// }
/// ```
pub struct LocalReader<T: 'static, B: Backend = Portable> {
    inner: CellLocalReader<T, B>,
}

/// RAII guard for reading values.
///
/// Dereference to access the value. The value is protected until the guard is dropped.
///
/// 用于读取值的 RAII 守卫。
///
/// 解引用以访问值。在守卫被 drop 之前，值是受保护的。
///
/// A guard cannot move to or be shared with another thread.
/// ```compile_fail,E0277
/// fn movable<T: Send>() {}
/// movable::<smr_swap::ReadGuard<'static, u32>>();
/// ```
/// ```compile_fail,E0277
/// fn shared<T: Sync>() {}
/// shared::<smr_swap::ReadGuard<'static, u32>>();
/// ```
pub struct ReadGuard<'a, T: 'static, B: Backend = Portable> {
    inner: PinGuard<'a, T, B>,
}

impl<'a, T, B: Backend> Deref for ReadGuard<'a, T, B> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        &self.inner
    }
}

impl<'a, T, B: Backend> Clone for ReadGuard<'a, T, B> {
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

impl<T: 'static> SmrSwap<T, Portable> {
    /// Create a portable container without probing the OS.
    #[inline]
    pub fn new(initial: T) -> Self {
        Self::with_backend(initial, Portable)
    }

    /// Publish a new value and retire the old one.
    #[inline]
    pub fn store(&mut self, new_value: T) {
        self.cell.store(new_value);
    }

    /// Run `f` once and publish its result.
    #[inline]
    pub fn update<F: FnOnce(&T) -> T>(&mut self, f: F) {
        self.cell.update(f);
    }

    /// Reclaim eligible retired values without publishing a new one.
    #[inline]
    pub fn collect(&mut self) {
        self.cell.collect();
    }

    /// Clone the old value, publish the new one and return the clone.
    #[inline]
    pub fn swap(&mut self, new_value: T) -> T
    where
        T: Clone,
    {
        self.try_swap(new_value)
            .expect("the portable barrier is infallible")
    }

    /// Publish `f(current)`, then pin and return the new value.
    #[inline]
    pub fn update_and_fetch<F: FnOnce(&T) -> T>(&mut self, f: F) -> ReadGuard<'_, T> {
        self.try_update_and_fetch(f)
            .expect("the portable barrier is infallible")
    }

    /// Pin the old value, publish `f(current)` and return the original guard.
    #[inline]
    pub fn fetch_and_update<F: FnOnce(&T) -> T>(&mut self, f: F) -> ReadGuard<'_, T> {
        self.try_fetch_and_update(f)
            .expect("the portable barrier is infallible")
    }
}

impl<T: 'static> SmrSwap<T, Accelerated> {
    /// Validate OS support before admitting readers. Failure consumes `initial`.
    /// For fallback without losing `initial`, probe [`Accelerated::try_init`]
    /// first and pass the result to [`Self::with_backend`].
    #[inline]
    pub fn try_new_accelerated(initial: T) -> Result<Self, BarrierError> {
        Ok(Self::with_backend(initial, Accelerated::try_init()?))
    }
}

impl<T: 'static, B: Backend> SmrSwap<T, B> {
    /// Construct a writer and register its internal reader on the same cell.
    /// Try automatic collection when the retired count exceeds four.
    #[inline]
    pub fn with_backend(initial: T, backend: B) -> Self {
        let cell = SwmrCell::builder()
            .with_backend(backend)
            .auto_reclaim_threshold(Some(4))
            .build(initial);
        let local = LocalReader {
            inner: cell.local_reader(),
        };
        Self { cell, local }
    }

    /// Create a new thread-local reader for this container.
    ///
    /// Each thread should create its own `LocalReader` and reuse it.
    /// The `LocalReader` is `Send` for `T: Send + Sync`, but never `Sync`.
    ///
    /// 为此容器创建一个新的线程本地读取者。
    ///
    /// 每个线程应该创建自己的 `LocalReader` 并重复使用。
    /// 当 `T: Send + Sync` 时它可跨线程移动，但不能共享。
    #[inline]
    pub fn local_reader(&self) -> LocalReader<T, B> {
        LocalReader {
            inner: self.cell.local_reader(),
        }
    }

    /// Create a new `ReaderFactory` that can be shared across threads.
    ///
    /// `ReaderFactory` is cloneable and shareable for `T: Send + Sync`.
    /// This is useful for distributing reader creation capability to other threads.
    ///
    /// 创建一个新的 `ReaderFactory`，可以在线程之间共享。
    ///
    /// `ReaderFactory` 可克隆，当 `T: Send + Sync` 时可共享。
    /// 这对于将读者创建能力分发给其他线程很有用。
    #[inline]
    pub fn reader_factory(&self) -> ReaderFactory<T, B> {
        ReaderFactory {
            inner: self.cell.reader_factory(),
        }
    }

    /// Publish a new value. On `Err`, publication and version advancement
    /// have **already happened**; only automatic reclamation failed.
    /// Retry [`Self::try_collect`], never this write.
    #[inline]
    pub fn try_store(&mut self, new_value: T) -> Result<(), BarrierError> {
        self.cell.try_store(new_value)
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

    /// Run `f` once and publish the result. An error refers to subsequent
    /// automatic collection, not the closure. The write has committed; only
    /// retry [`Self::try_collect`]. A panic in `f` precedes publication.
    #[inline]
    pub fn try_update<F: FnOnce(&T) -> T>(&mut self, f: F) -> Result<(), BarrierError> {
        self.cell.try_update(f)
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

    /// Reclaim eligible retired values. This does not publish a value or
    /// increment the version. Safe to retry after a barrier failure; success
    /// does not imply that pinned or recently retired values were freed.
    #[inline]
    pub fn try_collect(&mut self) -> Result<(), BarrierError> {
        self.cell.try_collect()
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
    pub fn load(&self) -> ReadGuard<'_, T, B> {
        self.local.load()
    }

    /// Load the current value and clone it.
    ///
    /// This is a convenience method equivalent to `self.load().cloned()`.
    ///
    /// # Example
    ///
    /// ```rust
    /// # fn demo() {
    /// use smr_swap::SmrSwap;
    ///
    /// let swap = SmrSwap::new(String::from("hello"));
    ///
    /// // Instead of: (*swap.load()).clone()
    /// // Or: swap.load().cloned()
    /// let value: String = swap.load_cloned();
    /// assert_eq!(value, "hello");
    /// # }
    /// # #[cfg(swmr_loom)] loom::model(demo);
    /// # #[cfg(not(swmr_loom))] demo();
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

    /// Clone the old value once before publishing `new_value`. If automatic
    /// collection fails the write has committed and the error owns the clone.
    #[inline]
    pub fn try_swap(&mut self, new_value: T) -> Result<T, CommittedError<T>>
    where
        T: Clone,
    {
        self.swap_with(|cell| cell.try_store(new_value))
    }

    /// Publish `f(current)` once, then pin the **new** value. If collection
    /// failed, recover its guard from [`CommittedError::into_parts`].
    #[inline]
    pub fn try_update_and_fetch(
        &mut self,
        f: impl FnOnce(&T) -> T,
    ) -> Result<ReadGuard<'_, T, B>, CommittedError<ReadGuard<'_, T, B>>> {
        self.update_and_fetch_with(|cell| cell.try_update(f))
    }

    /// Pin the **old** value before publishing `f(current)` once. If collection
    /// failed, the error still carries that original guard. Drop it before
    /// retrying [`Self::try_collect`]; do not rerun the update.
    #[inline]
    pub fn try_fetch_and_update(
        &mut self,
        f: impl FnOnce(&T) -> T,
    ) -> Result<ReadGuard<'_, T, B>, CommittedError<ReadGuard<'_, T, B>>> {
        self.fetch_and_update_with(|cell| cell.try_update(f))
    }

    // Private write steps let tests model post-publication errors without
    // replacing the backend. A step must commit exactly once, even on Err.
    #[inline]
    fn swap_with(
        &mut self,
        publish: impl FnOnce(&mut SwmrCell<T, B>) -> Result<(), BarrierError>,
    ) -> Result<T, CommittedError<T>>
    where
        T: Clone,
    {
        let old = self.cell.get().clone();
        committed(publish(&mut self.cell), old)
    }

    #[inline]
    fn update_and_fetch_with(
        &mut self,
        publish: impl FnOnce(&mut SwmrCell<T, B>) -> Result<(), BarrierError>,
    ) -> Result<ReadGuard<'_, T, B>, CommittedError<ReadGuard<'_, T, B>>> {
        let status = publish(&mut self.cell);
        committed(status, self.local.load())
    }

    #[inline]
    fn fetch_and_update_with(
        &mut self,
        publish: impl FnOnce(&mut SwmrCell<T, B>) -> Result<(), BarrierError>,
    ) -> Result<ReadGuard<'_, T, B>, CommittedError<ReadGuard<'_, T, B>>> {
        let old = self.local.load();
        committed(publish(&mut self.cell), old)
    }
}

// ============================================================================
// LocalReader implementation
// ============================================================================

impl<T: 'static, B: Backend> LocalReader<T, B> {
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
    pub fn load(&self) -> ReadGuard<'_, T, B> {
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
    pub fn filter<F>(&self, f: F) -> Option<ReadGuard<'_, T, B>>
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
    /// # fn demo() {
    /// use smr_swap::SmrSwap;
    ///
    /// let swap = SmrSwap::new(String::from("hello"));
    /// let local = swap.local_reader();
    ///
    /// // Instead of: (*local.load()).clone()
    /// // Or: local.load().cloned()
    /// let value: String = local.load_cloned();
    /// assert_eq!(value, "hello");
    /// # }
    /// # #[cfg(swmr_loom)] loom::model(demo);
    /// # #[cfg(not(swmr_loom))] demo();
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
    /// `ReaderFactory` is cloneable and shareable for `T: Send + Sync`.
    /// 此方法等同于调用 `swap.reader_factory()`，但使用 `LocalReader` 对共享状态的引用。
    #[inline]
    pub fn reader_factory(&self) -> ReaderFactory<T, B> {
        ReaderFactory {
            inner: self.inner.reader_factory(),
        }
    }

    /// Convert this `LocalReader` into a `ReaderFactory`.
    ///
    /// This consumes the `LocalReader` and returns a `ReaderFactory`
    /// that can cross threads when `T: Send + Sync`.
    ///
    /// 将此 `LocalReader` 转换为 `ReaderFactory`。
    /// 这会消耗 `LocalReader` 并返回一个 `ReaderFactory`，
    /// 该 `ReaderFactory` 可以发送到另一个线程以创建新 `LocalReader`。
    #[inline]
    pub fn into_swmr(self) -> ReaderFactory<T, B> {
        ReaderFactory {
            inner: self.inner.into_swmr(),
        }
    }
}

impl<T: 'static, B: Backend> Clone for LocalReader<T, B> {
    #[inline]
    fn clone(&self) -> Self {
        LocalReader {
            inner: self.inner.clone(),
        }
    }
}

impl<T: 'static, B: Backend> fmt::Debug for LocalReader<T, B> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalReader")
            .field("is_pinned", &self.is_pinned())
            .field("version", &self.version())
            .field("backend", &type_name::<B>())
            .finish()
    }
}

// ============================================================================
// ReadGuard additional implementations
// ============================================================================

impl<T: 'static, B: Backend> ReadGuard<'_, T, B> {
    /// The protection lower bound, not the value's commit ID. A nested load
    /// may see a newer pointer while retaining the outer guard's version.
    ///
    /// 返回保护版本下界，而非值的提交编号。嵌套读取可能沿用外层版本。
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
    /// # fn demo() {
    /// use smr_swap::SmrSwap;
    ///
    /// let swap = SmrSwap::new(42);
    /// let value: i32 = swap.load().cloned();
    /// assert_eq!(value, 42);
    /// # }
    /// # #[cfg(swmr_loom)] loom::model(demo);
    /// # #[cfg(not(swmr_loom))] demo();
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

impl<T: 'static, B: Backend> AsRef<T> for ReadGuard<'_, T, B> {
    #[inline]
    fn as_ref(&self) -> &T {
        self.deref()
    }
}

impl<T: fmt::Debug + 'static, B: Backend> fmt::Debug for ReadGuard<'_, T, B> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadGuard")
            .field("value", &self.deref())
            .field("version", &self.version())
            .field("backend", &type_name::<B>())
            .finish()
    }
}

// ============================================================================
// Standard Trait Implementations
// 标准 trait 实现
// ============================================================================

impl<T: Default + 'static> Default for SmrSwap<T, Portable> {
    /// Create a new SmrSwap with the default value.
    ///
    /// 使用默认值创建一个新的 SmrSwap。
    #[inline]
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: 'static> From<T> for SmrSwap<T, Portable> {
    /// Create a new SmrSwap from a value.
    ///
    /// 从一个值创建一个新的 SmrSwap。
    #[inline]
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T: fmt::Debug + 'static, B: Backend> fmt::Debug for SmrSwap<T, B> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmrSwap")
            .field("value", self.get())
            .field("version", &self.version())
            .field("garbage_count", &self.garbage_count())
            .field("backend", &type_name::<B>())
            .finish()
    }
}

#[cfg(all(test, not(swmr_loom)))]
mod tests;
