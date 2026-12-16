use std::future::Future;
use std::time::Duration;

pub use task_local::task_local;
#[cfg(all(feature = "blocking", not(feature = "tokio")))]
pub use zruntime::block_on;
pub use zruntime::lock::Mutex;
#[cfg(feature = "tokio")]
pub use zruntime::lock::MutexGuard;

pub struct Notify(zruntime::Event);

impl Notify {
    pub fn new() -> Self {
        Self(zruntime::Event::new())
    }

    // do not use async fn, we need call listen() immediately
    pub fn notified(&self) -> impl Future<Output = ()> + '_ {
        let listener = self.0.listen(); // listen first
        async move {
            listener.await;
        }
    }

    pub fn notify_waiters(&self) {
        self.0.notify(usize::MAX);
    }
}

pub fn spawn<F>(future: F)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    zruntime::spawn(future).detach();
}

pub async fn sleep(duration: Duration) {
    zruntime::SharedRuntime::current()
        .expect("zruntime should be available")
        .sleep(duration)
        .await;
}

#[doc(hidden)]
#[macro_export]
macro_rules! select {
        ($($patten:pat = $exp:expr => $blk:block)*) => {
            futures_util::select! {
                $( v = futures_util::FutureExt::fuse($exp) => {
                    #[allow(irrefutable_let_patterns)]
                    let $patten = v else { continue };
                    $blk
                } )*
            }
        };
    }
pub use crate::select;

pub mod mpsc {
    use futures_util::StreamExt;

    pub use futures_channel::mpsc::TrySendError as SendError;

    pub fn unbounded_channel<T>() -> (UnboundedSender<T>, UnboundedReceiver<T>) {
        let (tx, rx) = futures_channel::mpsc::unbounded();
        (UnboundedSender(tx), UnboundedReceiver(rx))
    }

    pub struct UnboundedSender<T>(futures_channel::mpsc::UnboundedSender<T>);
    impl<T> UnboundedSender<T> {
        pub fn send(&self, value: T) -> Result<(), SendError<T>> {
            self.0.unbounded_send(value)
        }
        pub fn is_closed(&self) -> bool {
            self.0.is_closed()
        }
    }
    impl<T> Clone for UnboundedSender<T> {
        fn clone(&self) -> Self {
            UnboundedSender(self.0.clone())
        }
    }

    pub struct UnboundedReceiver<T>(futures_channel::mpsc::UnboundedReceiver<T>);
    impl<T> UnboundedReceiver<T> {
        pub fn recv(
            &mut self,
        ) -> futures_util::stream::Next<'_, futures_channel::mpsc::UnboundedReceiver<T>> {
            self.0.next()
        }
    }
}

pub mod oneshot {
    pub use futures_channel::oneshot::{channel, Receiver, Sender};
}
