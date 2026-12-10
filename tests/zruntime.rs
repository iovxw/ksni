mod async_tests;
mod common;

use macro_rules_attribute::apply;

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

async_tests::async_protocol_tests!(apply(zruntime_test));
