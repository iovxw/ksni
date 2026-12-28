//! Protocol tests shared by every runtime backend.
//!
//! Each test is generic over `Env`, so the tokio, zruntime and blocking
//! suites all run the exact same assertions.

#[cfg(feature = "ayatana")]
mod ayatana;
#[cfg(not(feature = "ayatana"))]
mod ayatana_absent;
mod handle;
mod menu;
mod registration;
mod sni;
mod tokens;
mod watcher;

#[cfg(feature = "ayatana")]
pub use ayatana::*;
#[cfg(not(feature = "ayatana"))]
pub use ayatana_absent::*;
pub use handle::*;
pub use menu::*;
pub use registration::*;
pub use sni::*;
pub use tokens::*;
pub use watcher::*;

#[cfg(feature = "blocking")]
pub use crate::support::env::BlockingEnv;
#[cfg(feature = "zruntime")]
pub use crate::support::env::CommonEnv;
#[cfg(feature = "tokio")]
pub use crate::support::env::{TokioMultiEnv, TokioSingleEnv};
