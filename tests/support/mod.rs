//! Shared test infrastructure.
//!
//! This module only contains fixtures, D-Bus helpers and runtime adapters.
//! Test bodies and their assertions live in `protocol_tests`.

pub mod dbus;
pub mod env;
pub mod fixtures;
pub mod sync_zbus;
