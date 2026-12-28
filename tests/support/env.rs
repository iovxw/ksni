//! Runtime abstractions shared by the protocol tests.
//!
//! The tests themselves only depend on [`Env`]; the three implementations cover
//! the tokio async runtime, a generic non-tokio runtime driven by
//! `futures_executor`, and the blocking API.

use std::borrow::Cow;
use std::collections::HashMap;
#[cfg(feature = "tokio")]
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_executor::block_on;
use ksni::Tray;

use crate::support::dbus::{DEFAULT_TIMEOUT, WATCHER_NAME, WATCHER_PATH};
use crate::support::fixtures::{MockWatcher, RegisterItemError, WatcherState};
use crate::support::sync_zbus;

/// The builder options used by the protocol tests.
#[derive(Default, Clone, Copy)]
pub struct SpawnOptions {
    pub disable_dbus_name: bool,
    pub assume_sni_available: bool,
    pub xdg_token_timeout: Option<Duration>,
}

/// The runtime-specific parts of a protocol test.
pub trait Env: Sized + 'static {
    type Handle<T: Tray>: Clone;

    fn new() -> Self;

    /// Whether the tray service runs on a multi-threaded runtime.
    fn is_multi_thread_runtime() -> bool;

    fn spawn_tray<T: Tray>(
        &self,
        tray: T,
        options: SpawnOptions,
    ) -> Result<Self::Handle<T>, ksni::Error>;

    fn update_tray<T: Tray, R, F>(&self, handle: &Self::Handle<T>, f: F) -> Option<R>
    where
        R: Send + 'static,
        F: FnOnce(&mut T) -> R + Send + 'static;

    fn shutdown_tray<T: Tray>(&self, handle: &Self::Handle<T>);
    fn is_service_stopped<T: Tray>(&self, handle: &Self::Handle<T>) -> bool;
}

/// A mock `org.kde.StatusNotifierWatcher` shared by all backends.
///
/// The mock watcher is a standalone D-Bus peer, so it is always served by a
/// synchronous connection on zbus's default runtime instead of the runtime
/// under test.
pub struct Watcher {
    connection: sync_zbus::Connection,
    state: Arc<Mutex<WatcherState>>,
}

impl Watcher {
    pub fn start(host_registered: bool, register_item_error: Option<RegisterItemError>) -> Self {
        let state = new_watcher_state(host_registered, register_item_error);
        let connection = sync_zbus::connection::Builder::session()
            .method_timeout(DEFAULT_TIMEOUT)
            .serve_at(
                WATCHER_PATH,
                MockWatcher {
                    state: state.clone(),
                },
            )
            .name(WATCHER_NAME)
            .build()
            .expect("mock watcher should start");
        Self { connection, state }
    }

    pub fn close(self) {
        self.connection
            .close()
            .expect("watcher connection should close");
    }

    pub fn registered_items(&self) -> Vec<String> {
        self.state.lock().unwrap().registered_items.clone()
    }

    pub fn set_host_registered(&self, value: bool) {
        let changed = {
            let mut state = self.state.lock().unwrap();
            let old = state.host_registered;
            state.host_registered = value;
            old != value
        };
        if changed {
            self.emit_host_registered_property(value);
            self.emit_host_signal(if value {
                "StatusNotifierHostRegistered"
            } else {
                "StatusNotifierHostUnregistered"
            });
        }
    }

    pub fn emit_host_registered_signal(&self) {
        self.emit_host_signal("StatusNotifierHostRegistered");
    }

    fn emit_host_registered_property(&self, value: bool) {
        let changed =
            HashMap::from([("IsStatusNotifierHostRegistered", zbus::Variant::from(value))]);
        block_on(async {
            let emitter =
                zbus::object_server::SignalEmitter::new(self.connection.raw(), WATCHER_PATH)
                    .expect("signal emitter should be valid");
            zbus::fdo::Properties::properties_changed(
                &emitter,
                zbus::names::InterfaceName::from_static_str_unchecked(
                    "org.kde.StatusNotifierWatcher",
                ),
                changed,
                Cow::Borrowed(&[]),
            )
            .await
            .expect("PropertiesChanged should be emitted");
        });
    }

    fn emit_host_signal(&self, signal: &str) {
        block_on(async {
            let emitter =
                zbus::object_server::SignalEmitter::new(self.connection.raw(), WATCHER_PATH)
                    .expect("signal emitter should be valid");
            emitter
                .emit("org.kde.StatusNotifierWatcher", signal, &())
                .await
                .expect("host signal should be emitted");
        });
    }

    pub fn set_protocol_version(&self, value: i32) {
        self.state.lock().unwrap().protocol_version = value;
    }
}

fn new_watcher_state(
    host_registered: bool,
    register_item_error: Option<RegisterItemError>,
) -> Arc<Mutex<WatcherState>> {
    Arc::new(Mutex::new(WatcherState {
        registered_items: Vec::new(),
        host_registered,
        protocol_version: 0,
        register_item_error,
    }))
}

#[cfg(feature = "tokio")]
pub struct TokioEnv<const MULTI_THREAD: bool> {
    handle: tokio::runtime::Handle,
}

#[cfg(feature = "tokio")]
pub type TokioSingleEnv = TokioEnv<false>;

#[cfg(feature = "tokio")]
pub type TokioMultiEnv = TokioEnv<true>;

#[cfg(feature = "tokio")]
impl<const MULTI_THREAD: bool> Env for TokioEnv<MULTI_THREAD> {
    type Handle<T: Tray> = ksni::Handle<T>;

    fn new() -> Self {
        let mut builder = if MULTI_THREAD {
            tokio::runtime::Builder::new_multi_thread()
        } else {
            tokio::runtime::Builder::new_current_thread()
        };
        builder.enable_all();
        if MULTI_THREAD {
            builder.worker_threads(2);
        }
        let runtime = builder.build().expect("tokio runtime should start");
        let handle = runtime.handle().clone();
        std::thread::spawn(move || {
            runtime.block_on(std::future::pending::<()>());
        });
        Self { handle }
    }

    fn is_multi_thread_runtime() -> bool {
        MULTI_THREAD
    }

    fn spawn_tray<T: Tray>(
        &self,
        tray: T,
        options: SpawnOptions,
    ) -> Result<Self::Handle<T>, ksni::Error> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.handle.spawn(async move {
            let builder = ksni::TrayMethods::disable_dbus_name(tray, options.disable_dbus_name)
                .assume_sni_available(options.assume_sni_available);
            let builder = match options.xdg_token_timeout {
                Some(timeout) => builder.xdg_token_timeout(timeout),
                None => builder,
            };
            let _ = tx.send(builder.spawn().await);
        });
        rx.recv().expect("spawn task should complete")
    }

    fn update_tray<T: Tray, R, F>(&self, handle: &Self::Handle<T>, f: F) -> Option<R>
    where
        R: Send + 'static,
        F: FnOnce(&mut T) -> R + Send + 'static,
    {
        let handle = handle.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        self.handle.spawn(async move {
            let _ = tx.send(ksni::Handle::update(&handle, f).await);
        });
        rx.recv().expect("update task should complete")
    }

    fn shutdown_tray<T: Tray>(&self, handle: &Self::Handle<T>) {
        let handle = handle.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        self.handle.spawn(async move {
            ksni::Handle::shutdown(&handle).await;
            let _ = tx.send(());
        });
        rx.recv().expect("shutdown task should complete");
    }

    fn is_service_stopped<T: Tray>(&self, handle: &Self::Handle<T>) -> bool {
        ksni::Handle::is_stopped(handle)
    }
}

/// Generic async backend driven by `futures_executor::block_on`.
///
/// This is used for the `zruntime` Cargo feature. It does not bind to a
/// zruntime handle: zruntime is compatible with non-tokio runtimes, so each
/// operation is executed directly with `futures_executor::block_on`.
#[cfg(feature = "zruntime")]
pub struct CommonEnv;

#[cfg(feature = "zruntime")]
impl Env for CommonEnv {
    type Handle<T: Tray> = ksni::Handle<T>;

    fn new() -> Self {
        Self
    }

    fn is_multi_thread_runtime() -> bool {
        false
    }

    fn spawn_tray<T: Tray>(
        &self,
        tray: T,
        options: SpawnOptions,
    ) -> Result<Self::Handle<T>, ksni::Error> {
        futures_executor::block_on(async move {
            let builder = ksni::TrayMethods::disable_dbus_name(tray, options.disable_dbus_name)
                .assume_sni_available(options.assume_sni_available);
            let builder = match options.xdg_token_timeout {
                Some(timeout) => builder.xdg_token_timeout(timeout),
                None => builder,
            };
            builder.spawn().await
        })
    }

    fn update_tray<T: Tray, R, F>(&self, handle: &Self::Handle<T>, f: F) -> Option<R>
    where
        R: Send + 'static,
        F: FnOnce(&mut T) -> R + Send + 'static,
    {
        futures_executor::block_on(async move { ksni::Handle::update(handle, f).await })
    }

    fn shutdown_tray<T: Tray>(&self, handle: &Self::Handle<T>) {
        futures_executor::block_on(async move {
            ksni::Handle::shutdown(handle).await;
        });
    }

    fn is_service_stopped<T: Tray>(&self, handle: &Self::Handle<T>) -> bool {
        ksni::Handle::is_stopped(handle)
    }
}

/// [`Env`] implementation for the blocking API.
#[cfg(feature = "blocking")]
pub struct BlockingEnv;

#[cfg(feature = "blocking")]
impl Env for BlockingEnv {
    type Handle<T: Tray> = ksni::blocking::Handle<T>;

    fn new() -> Self {
        Self
    }

    fn is_multi_thread_runtime() -> bool {
        false
    }

    fn spawn_tray<T: Tray>(
        &self,
        tray: T,
        options: SpawnOptions,
    ) -> Result<Self::Handle<T>, ksni::Error> {
        let builder =
            ksni::blocking::TrayMethods::disable_dbus_name(tray, options.disable_dbus_name)
                .assume_sni_available(options.assume_sni_available);
        let builder = match options.xdg_token_timeout {
            Some(timeout) => builder.xdg_token_timeout(timeout),
            None => builder,
        };
        builder.spawn()
    }

    fn update_tray<T: Tray, R, F>(&self, handle: &Self::Handle<T>, f: F) -> Option<R>
    where
        R: Send + 'static,
        F: FnOnce(&mut T) -> R + Send + 'static,
    {
        ksni::blocking::Handle::update(handle, f)
    }

    fn shutdown_tray<T: Tray>(&self, handle: &Self::Handle<T>) {
        ksni::blocking::Handle::shutdown(handle).wait();
    }

    fn is_service_stopped<T: Tray>(&self, handle: &Self::Handle<T>) -> bool {
        ksni::blocking::Handle::is_stopped(handle)
    }
}

/// Wait until at least `count` items were registered with the mock watcher.
pub fn wait_for_registration_count(
    watcher: &Watcher,
    count: usize,
    timeout: Duration,
) -> Vec<String> {
    crate::support::dbus::wait_until(
        timeout,
        || watcher.registered_items().len() >= count,
        "tray registrations",
    );
    watcher.registered_items()
}

/// Wait for the first registered item and return its service name.
pub fn wait_for_item_registration(watcher: &Watcher, timeout: Duration) -> String {
    wait_for_registration_count(watcher, 1, timeout)
        .into_iter()
        .next()
        .expect("at least one registration should exist")
}
