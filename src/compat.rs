#[cfg(all(not(feature = "zruntime"), not(feature = "tokio")))]
compile_error!(r#"Either "zruntime" or "tokio" must be enabled."#);

#[cfg(feature = "tokio")]
mod tokio;
#[cfg(all(feature = "tokio", not(feature = "zruntime")))]
pub use tokio::*;

#[cfg(feature = "zruntime")]
mod zrt;
#[cfg(all(feature = "zruntime", not(feature = "tokio")))]
pub use zrt::*;

#[cfg(all(feature = "tokio", feature = "zruntime"))]
mod both;
#[cfg(all(feature = "tokio", feature = "zruntime"))]
pub use both::*;

#[cfg(all(test, feature = "zruntime"))]
macro_rules! zruntime_test {
    (
        $(#[$meta:meta])*
        async fn $name:ident() $body:block
    ) => {
        $(#[$meta])*
        #[test]
        fn $name() {
            zruntime::block_on(async move $body)
        }
    };
}
#[cfg(all(test, feature = "zruntime"))]
pub(crate) use zruntime_test;
