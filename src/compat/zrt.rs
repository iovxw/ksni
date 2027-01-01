use std::future::Future;
use std::time::Duration;

pub use task_local::task_local;
#[cfg(all(feature = "blocking", not(feature = "tokio")))]
pub use zruntime::block_on;
pub use zruntime::sync::lock::Mutex;
#[cfg(feature = "tokio")]
pub use zruntime::sync::lock::MutexGuard;

pub struct Notify(zruntime::sync::Event);

impl Notify {
    pub fn new() -> Self {
        Self(zruntime::sync::Event::new())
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
    (biased; $($tt:tt)*) => {
        $crate::select!(@parse [] $($tt)*)
    };

    // Normalize the branches into `(pattern = expression => block)` groups so
    // that a trailing `else => block` can be parsed unambiguously.
    (@parse [$($branches:tt)*] , $($rest:tt)*) => {
        $crate::select!(@parse [$($branches)*] $($rest)*)
    };

    (@parse [$($branches:tt)*] else => $else:block) => {
        $crate::select!(@impl [$else] $($branches)*)
    };

    (@parse [$($branches:tt)*] $pat:pat = $exp:expr, if $guard:expr => $blk:block $($rest:tt)*) => {
        $crate::select!(@parse [$($branches)* ($pat = $exp, if $guard => $blk)] $($rest)*)
    };

    (@parse [$($branches:tt)*] $pat:pat = $exp:expr => $blk:block $($rest:tt)*) => {
        $crate::select!(@parse [$($branches)* ($pat = $exp, if true => $blk)] $($rest)*)
    };

    (@parse [$($branches:tt)*]) => {
        compile_error!("select! requires an `else => { ... }` branch");
    };

    (@impl [$else:block] $(($pat:pat = $exp:expr, if $guard:expr => $blk:block))*) => {{
        // the &remaining crossed .await point
        // requires Send + Sync, just use atomic
        let remaining = ::std::sync::atomic::AtomicUsize::new(
            0usize $(+ { let _ = stringify!($pat); 1usize })*
        );

        futures_util::select_biased! {
            $( value = futures_util::FutureExt::fuse(async {
                let guard = $guard;
                let future = $exp;

                if !guard {
                    // The last branch to be disabled triggers the `else` handler.
                    if remaining.fetch_sub(
                        1,
                        ::std::sync::atomic::Ordering::Relaxed,
                    ) == 1 {
                        return Err(());
                    }

                    // Keep this disabled branch from being selected while the
                    // remaining branches wait.
                    futures_util::future::pending::<()>().await;
                }

                let value = future.await;

                #[allow(unused_variables)]
                let matched = matches!(&value, $pat);
                if !matched {
                    // The last branch to fail triggers the `else` handler.
                    if remaining.fetch_sub(
                        1,
                        ::std::sync::atomic::Ordering::Relaxed,
                    ) == 1 {
                        return Err(());
                    }

                    // Keep this branch from being selected again in this
                    // `select!` invocation while the remaining branches wait.
                    futures_util::future::pending::<()>().await;
                }

                Ok(value)
            }) => {
                match value {
                    Ok(value) => {
                        #[allow(irrefutable_let_patterns)]
                        let $pat = value else { unreachable!() };
                        $blk
                    }
                    Err(()) => $else,
                }
            } )*
        }
    }};

    ($($tt:tt)*) => {
        compile_error!("select! requires `biased;`");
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
    pub use futures_channel::oneshot::{Receiver, Sender, channel};
}

#[cfg(test)]
mod tests {
    use std::future;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn select_guard_true() {
        let result = futures_executor::block_on(async {
            crate::select! {
                biased;
                value = future::ready(1u8), if true => {
                    value
                }
                _ = future::pending::<()>() => {
                    unreachable!()
                }
                else => {
                    unreachable!()
                }
            }
        });
        assert_eq!(result, 1);
    }

    #[test]
    fn select_guard_false_disables_branch() {
        let polls = Arc::new(AtomicUsize::new(0));
        let branch_polls = polls.clone();
        let result = futures_executor::block_on(async {
            let disabled = Box::pin(async move {
                branch_polls.fetch_add(1, Ordering::Relaxed);
                1u8
            });
            crate::select! {
                biased;
                value = disabled, if false => {
                    value
                }
                value = future::ready(2u8) => {
                    value
                }
                else => {
                    unreachable!()
                }
            }
        });
        assert_eq!(result, 2);
        assert_eq!(polls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn select_all_guards_false_uses_else() {
        let result = futures_executor::block_on(async {
            crate::select! {
                biased;
                _ = future::ready(1u8), if false => {
                    1
                }
                _ = future::pending::<()>(), if false => {
                    2
                }
                else => {
                    3
                }
            }
        });
        assert_eq!(result, 3);
    }

    #[test]
    fn select_guard_and_pattern_mismatch_use_else() {
        let result = futures_executor::block_on(async {
            crate::select! {
                biased;
                Some(_) = future::ready(None::<u8>), if true => {
                    1
                }
                Some(_) = future::ready(Some(2u8)), if false => {
                    2
                }
                _ = future::pending::<()>(), if false => {
                    3
                }
                else => {
                    4
                }
            }
        });
        assert_eq!(result, 4);
    }

    #[test]
    fn select_guard_is_reevaluated() {
        let seen = futures_executor::block_on(async {
            let mut allow = false;
            let mut seen = Vec::new();
            for _ in 0..2 {
                crate::select! {
                    biased;
                    value = future::ready(1u8), if allow => {
                        seen.push(value);
                    }
                    else => {
                        seen.push(0);
                    }
                }
                allow = true;
            }
            seen
        });
        assert_eq!(seen, vec![0, 1]);
    }
}
