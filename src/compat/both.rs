// Both features can be enabled at once through Cargo feature unification. In that
// case the runtime is chosen at run time: Tokio when a Tokio runtime is current,
// zruntime otherwise. This matches how zbus 6 picks the runtime for a connection.

use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::time::Duration;

use futures_util::future::Either;

// Macros cannot be selected at run time
pub use super::zrt::{select, task_local};

fn tokio_running() -> bool {
    tokio::runtime::Handle::try_current().is_ok()
}

pub fn spawn<F>(future: F)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    if tokio_running() {
        super::tokio::spawn(future);
    } else {
        super::zrt::spawn(future);
    }
}

pub async fn sleep(duration: Duration) {
    if tokio_running() {
        super::tokio::sleep(duration).await
    } else {
        super::zrt::sleep(duration).await
    }
}

#[cfg(feature = "blocking")]
pub use zbus::block_on;

// The runtime can only be chosen when the lock is created: every user of one
// `Mutex` must share the same lock primitive. Both primitives keep working
// when awaited from another runtime, so a `Handle` can move between runtimes.
pub struct Mutex<T>(MutexInner<T>);

enum MutexInner<T> {
    Tokio(super::tokio::Mutex<T>),
    ZRuntime(super::zrt::Mutex<T>),
}

impl<T> Mutex<T> {
    pub fn new(value: T) -> Self {
        if tokio_running() {
            Self(MutexInner::Tokio(super::tokio::Mutex::new(value)))
        } else {
            Self(MutexInner::ZRuntime(super::zrt::Mutex::new(value)))
        }
    }

    pub async fn lock(&self) -> MutexGuard<'_, T> {
        match &self.0 {
            MutexInner::Tokio(mutex) => MutexGuard(MutexGuardInner::Tokio(mutex.lock().await)),
            MutexInner::ZRuntime(mutex) => {
                MutexGuard(MutexGuardInner::ZRuntime(mutex.lock().await))
            }
        }
    }
}

pub struct MutexGuard<'a, T>(MutexGuardInner<'a, T>);

enum MutexGuardInner<'a, T> {
    Tokio(super::tokio::MutexGuard<'a, T>),
    ZRuntime(super::zrt::MutexGuard<'a, T>),
}

impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        match &self.0 {
            MutexGuardInner::Tokio(guard) => &**guard,
            MutexGuardInner::ZRuntime(guard) => &**guard,
        }
    }
}

impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match &mut self.0 {
            MutexGuardInner::Tokio(guard) => &mut **guard,
            MutexGuardInner::ZRuntime(guard) => &mut **guard,
        }
    }
}

/// Always listen before check, and re-check the queue in a
/// loop after each notification.
///
/// ```ignore
/// loop {
///     let notified = notify.notified(); // listen
///     if condition() { // check
///         // ...
///         break;
///     }
///     notified.await;
/// }
/// ```
pub struct Notify(NotifyInner);

enum NotifyInner {
    Tokio(super::tokio::Notify),
    ZRuntime(super::zrt::Notify),
}

impl Notify {
    pub fn new() -> Self {
        if tokio_running() {
            Self(NotifyInner::Tokio(super::tokio::Notify::new()))
        } else {
            Self(NotifyInner::ZRuntime(super::zrt::Notify::new()))
        }
    }

    // do not use async fn, we need call inner.notified() immediately
    pub fn notified(&self) -> impl Future<Output = ()> + '_ {
        match &self.0 {
            NotifyInner::Tokio(n) => Either::Left(n.notified()),
            NotifyInner::ZRuntime(n) => Either::Right(n.notified()),
        }
    }

    pub fn notify_waiters(&self) {
        match &self.0 {
            NotifyInner::Tokio(n) => n.notify_waiters(),
            NotifyInner::ZRuntime(n) => n.notify_waiters(),
        }
    }
}

// Like `Mutex`, the channel backend is chosen at creation time so both ends
// use the same primitive. The futures are runtime-agnostic once created.
pub mod mpsc {
    #[derive(Debug)]
    pub struct SendError<T>(pub T);

    pub fn unbounded_channel<T>() -> (UnboundedSender<T>, UnboundedReceiver<T>) {
        if super::tokio_running() {
            let (tx, rx) = super::super::tokio::mpsc::unbounded_channel();
            (
                UnboundedSender(UnboundedSenderInner::Tokio(tx)),
                UnboundedReceiver(UnboundedReceiverInner::Tokio(rx)),
            )
        } else {
            let (tx, rx) = super::super::zrt::mpsc::unbounded_channel();
            (
                UnboundedSender(UnboundedSenderInner::ZRuntime(tx)),
                UnboundedReceiver(UnboundedReceiverInner::ZRuntime(rx)),
            )
        }
    }

    enum UnboundedSenderInner<T> {
        Tokio(super::super::tokio::mpsc::UnboundedSender<T>),
        ZRuntime(super::super::zrt::mpsc::UnboundedSender<T>),
    }

    pub struct UnboundedSender<T>(UnboundedSenderInner<T>);

    impl<T> UnboundedSender<T> {
        pub fn send(&self, value: T) -> Result<(), SendError<T>> {
            match &self.0 {
                UnboundedSenderInner::Tokio(tx) => tx.send(value).map_err(|e| SendError(e.0)),
                UnboundedSenderInner::ZRuntime(tx) => {
                    tx.send(value).map_err(|e| SendError(e.into_inner()))
                }
            }
        }

        pub fn is_closed(&self) -> bool {
            match &self.0 {
                UnboundedSenderInner::Tokio(tx) => tx.is_closed(),
                UnboundedSenderInner::ZRuntime(tx) => tx.is_closed(),
            }
        }
    }

    impl<T> Clone for UnboundedSender<T> {
        fn clone(&self) -> Self {
            match &self.0 {
                UnboundedSenderInner::Tokio(tx) => Self(UnboundedSenderInner::Tokio(tx.clone())),
                UnboundedSenderInner::ZRuntime(tx) => {
                    Self(UnboundedSenderInner::ZRuntime(tx.clone()))
                }
            }
        }
    }

    enum UnboundedReceiverInner<T> {
        Tokio(super::super::tokio::mpsc::UnboundedReceiver<T>),
        ZRuntime(super::super::zrt::mpsc::UnboundedReceiver<T>),
    }

    pub struct UnboundedReceiver<T>(UnboundedReceiverInner<T>);

    impl<T> UnboundedReceiver<T> {
        pub async fn recv(&mut self) -> Option<T> {
            match &mut self.0 {
                UnboundedReceiverInner::Tokio(rx) => rx.recv().await,
                UnboundedReceiverInner::ZRuntime(rx) => rx.recv().await,
            }
        }
    }
}

pub mod oneshot {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    #[derive(Debug)]
    pub struct RecvError;

    pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
        if super::tokio_running() {
            let (tx, rx) = super::super::tokio::oneshot::channel();
            (
                Sender(SenderInner::Tokio(tx)),
                Receiver(ReceiverInner::Tokio(rx)),
            )
        } else {
            let (tx, rx) = super::super::zrt::oneshot::channel();
            (
                Sender(SenderInner::ZRuntime(tx)),
                Receiver(ReceiverInner::ZRuntime(rx)),
            )
        }
    }

    enum SenderInner<T> {
        Tokio(super::super::tokio::oneshot::Sender<T>),
        ZRuntime(super::super::zrt::oneshot::Sender<T>),
    }

    pub struct Sender<T>(SenderInner<T>);

    impl<T> Sender<T> {
        pub fn send(self, t: T) -> Result<(), T> {
            match self.0 {
                SenderInner::Tokio(tx) => tx.send(t),
                SenderInner::ZRuntime(tx) => tx.send(t),
            }
        }
    }

    enum ReceiverInner<T> {
        Tokio(super::super::tokio::oneshot::Receiver<T>),
        ZRuntime(super::super::zrt::oneshot::Receiver<T>),
    }

    pub struct Receiver<T>(ReceiverInner<T>);

    impl<T> Future for Receiver<T> {
        type Output = Result<T, RecvError>;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let inner = &mut self.get_mut().0;
            match inner {
                ReceiverInner::Tokio(rx) => Pin::new(rx).poll(cx).map_err(|_| RecvError),
                ReceiverInner::ZRuntime(rx) => Pin::new(rx).poll(cx).map_err(|_| RecvError),
            }
        }
    }
}
