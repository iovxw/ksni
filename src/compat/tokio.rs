use std::future::Future;

#[cfg(not(feature = "zruntime"))]
pub use tokio::select;
pub use tokio::sync::Mutex;
#[cfg(feature = "zruntime")]
pub use tokio::sync::MutexGuard;
pub use tokio::sync::Notify;
#[cfg(not(feature = "zruntime"))]
pub use tokio::task_local;
pub use tokio::time::sleep;

// remove the return value to compat with zruntime
pub fn spawn<F>(future: F)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(future);
}

#[cfg(all(feature = "blocking", not(feature = "zruntime")))]
pub fn block_on<T>(future: impl Future<Output = T>) -> T {
    use std::sync::LazyLock;
    use tokio::runtime::Runtime;
    static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    });
    RUNTIME.block_on(future)
}

pub mod mpsc {
    pub use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
}
pub mod oneshot {
    pub use tokio::sync::oneshot::{channel, Receiver, Sender};
}
