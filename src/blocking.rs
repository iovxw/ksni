//! The blocking API

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::{
    compat::{self, mpsc},
    private, service, Error, Tray, DEFAULT_XDG_TOKEN_TIMEOUT,
};

/// Provides blocking methods for [`Tray`]
pub trait TrayMethods: Tray + private::Sealed {
    /// Run the tray service in background
    ///
    /// If your application will be running in a sandbox, set [`disable_dbus_name`] first
    ///
    /// [`disable_dbus_name`]: Self::disable_dbus_name
    fn spawn(self) -> Result<Handle<Self>, Error> {
        TrayServiceBuilder::new(self).spawn()
    }

    #[doc(hidden)]
    #[deprecated(
        note = "use `disable_dbus_name(true).spawn()` instead",
        since = "0.3.4"
    )]
    /// Run the tray service in background, but without a dbus well-known name
    ///
    /// This violates the [StatusNotifierItem] specification, but is required in some sandboxed
    /// environments (e.g., flatpak).
    ///
    /// See <https://chromium-review.googlesource.com/c/chromium/src/+/4179380>
    ///
    /// [StatusNotifierItem]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierItem/
    fn spawn_without_dbus_name(self) -> Result<Handle<Self>, Error> {
        self.disable_dbus_name(true).spawn()
    }

    /// Disable owning a D-Bus well-known name (`StatusNotifierItem-PID-ID`) for the tray service
    ///
    /// This violates the [StatusNotifierItem] specification, but is required in some sandboxed
    /// environments (e.g., flatpak).
    ///
    /// See <https://chromium-review.googlesource.com/c/chromium/src/+/4179380>
    ///
    /// To determine whether the application is running in a sandbox, use
    /// [ashpd::is_sandboxed()](https://docs.rs/ashpd/0.12.0/ashpd/fn.is_sandboxed.html).
    ///
    /// # Examples
    /// ```no_run
    /// # use ksni::blocking::TrayMethods;
    /// # struct MyTray;
    /// # impl ksni::Tray for MyTray {
    /// # fn id(&self) -> String { "my_tray".into() }
    /// # }
    /// # fn test() {
    /// let handle = MyTray
    ///     .disable_dbus_name(true)
    ///     .spawn()
    ///     .expect("system should have a working SNI implementation");
    /// # }
    /// ```
    ///
    /// [StatusNotifierItem]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierItem/
    fn disable_dbus_name(self, disable: bool) -> TrayServiceBuilder<Self> {
        TrayServiceBuilder::new(self).disable_dbus_name(disable)
    }

    /// Set how long to wait for an XDG activation token before an event callback
    ///
    /// The default is 20ms. This is sufficient for most cases. Do not set this too high,
    /// or users will notice a delay when the host does not provide a token.
    /// When no token arrives in time, callbacks receive `None`.
    fn xdg_token_timeout(self, timeout: Duration) -> TrayServiceBuilder<Self> {
        TrayServiceBuilder::new(self).xdg_token_timeout(timeout)
    }

    /// Assume the system has a working [StatusNotifierItem] implementation
    ///
    /// Useful when your application may start before the desktop environment is fully
    /// initialized. SNI support is assumed to exist but not to have started yet, so the tray may
    /// never appear if it is truly absent.
    ///
    /// When `true`, an [`Error::NoWatcher`] or an [`Error::NoHost`] does not make [`spawn()`] fail
    /// immediately. The two error are reported to [`Tray::tray_unavailable`] instead.
    /// The service stays alive and waits for an SNI, [`Tray::tray_available`] is called once the
    /// SNI becomes available.
    ///
    /// This option only covers the case where SNI is not up yet. Failures that make SNI impossible,
    /// such as a missing D-Bus daemon, still make [`spawn()`] fail immediately.
    ///
    /// Default is `fasle`.
    ///
    /// Use with caution.
    ///
    /// [`spawn()`]: Self::spawn
    /// [StatusNotifierItem]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierItem/
    fn assume_sni_available(self, assume_available: bool) -> TrayServiceBuilder<Self> {
        TrayServiceBuilder::new(self).assume_sni_available(assume_available)
    }
}

/// Builder to customize tray service
///
/// All methods are equivalent to those in [`TrayMethods`]
///
/// Should not be constructed directly, use [`TrayMethods`] instead.
pub struct TrayServiceBuilder<T: Tray> {
    tray: T,
    own_name: bool,
    assume_sni_available: bool,
    xdg_token_timeout: Duration,
}

impl<T: Tray> TrayServiceBuilder<T> {
    /// Create a new builder with default options
    /// DO NOT PUBLIC
    fn new(tray: T) -> Self {
        Self {
            tray,
            own_name: true,
            assume_sni_available: false,
            xdg_token_timeout: DEFAULT_XDG_TOKEN_TIMEOUT,
        }
    }

    /// Run the tray service in background
    ///
    /// If your application will be running in a sandbox, set [`disable_dbus_name`] first
    ///
    /// [`disable_dbus_name`]: Self::disable_dbus_name
    pub fn spawn(self) -> Result<Handle<T>, Error> {
        spawn_with_options(
            self.tray,
            self.own_name,
            self.assume_sni_available,
            self.xdg_token_timeout,
        )
    }

    /// Disable owning a D-Bus well-known name (`StatusNotifierItem-PID-ID`) for the tray service
    ///
    /// This violates the [StatusNotifierItem] specification, but is required in some sandboxed
    /// environments (e.g., flatpak).
    ///
    /// See <https://chromium-review.googlesource.com/c/chromium/src/+/4179380>
    ///
    /// To determine whether the application is running in a sandbox, use
    /// [ashpd::is_sandboxed()](https://docs.rs/ashpd/0.12.0/ashpd/fn.is_sandboxed.html).
    ///
    /// # Examples
    /// ```no_run
    /// # use ksni::blocking::TrayMethods;
    /// # struct MyTray;
    /// # impl ksni::Tray for MyTray {
    /// # fn id(&self) -> String { "my_tray".into() }
    /// # }
    /// # fn test() {
    /// let handle = MyTray
    ///     .disable_dbus_name(true)
    ///     .spawn()
    ///     .expect("system should have a working SNI implementation");
    /// # }
    /// ```
    ///
    /// [StatusNotifierItem]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierItem/
    pub fn disable_dbus_name(self, disable: bool) -> Self {
        Self {
            own_name: !disable,
            ..self
        }
    }

    /// Set how long to wait for an XDG activation token before an event callback
    ///
    /// The default is 20ms. This is sufficient for most cases. Do not set this too high,
    /// or users will notice a delay when the host does not provide a token.
    /// When no token arrives in time, callbacks receive `None`.
    pub fn xdg_token_timeout(self, timeout: Duration) -> Self {
        Self {
            xdg_token_timeout: timeout,
            ..self
        }
    }

    /// Assume the system has a working [StatusNotifierItem] implementation
    ///
    /// Useful when your application may start before the desktop environment is fully
    /// initialized. SNI support is assumed to exist but not to have started yet, so the tray may
    /// never appear if it is truly absent.
    ///
    /// When `true`, an [`Error::NoWatcher`] or an [`Error::NoHost`] does not make [`spawn()`] fail
    /// immediately. The two error are reported to [`Tray::tray_unavailable`] instead.
    /// The service stays alive and waits for an SNI, [`Tray::tray_available`] is called once the
    /// SNI becomes available.
    ///
    /// This option only covers the case where SNI is not up yet. Failures that make SNI impossible,
    /// such as a missing D-Bus daemon, still make [`spawn()`] fail immediately.
    ///
    /// Default is `fasle`.
    ///
    /// Use with caution.
    ///
    /// [`spawn()`]: Self::spawn
    /// [StatusNotifierItem]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierItem/
    pub fn assume_sni_available(self, assume_available: bool) -> Self {
        Self {
            assume_sni_available: assume_available,
            ..self
        }
    }
}

fn spawn_with_options<T: Tray>(
    tray: T,
    own_name: bool,
    assume_sni_available: bool,
    xdg_token_timeout: Duration,
) -> Result<Handle<T>, Error> {
    let (handle_tx, handle_rx) = mpsc::unbounded_channel();
    let service = service::Service::new(tray, xdg_token_timeout);
    let weak_state = Arc::downgrade(&service.state);
    let service_task = compat::block_on(service::run(
        service,
        handle_rx,
        own_name,
        assume_sni_available,
    ))?;
    thread::spawn(move || {
        compat::block_on(service_task);
    });
    Ok(Handle(crate::Handle {
        state: weak_state,
        sender: handle_tx,
    }))
}

impl<T: Tray> TrayMethods for T {}

/// Handle to the tray
pub struct Handle<T>(crate::Handle<T>);

impl<T> Handle<T> {
    /// Update the tray
    ///
    /// Returns the result of `f`, returns `None` if the tray service
    /// has been shutdown.
    ///
    /// # Panics
    ///
    /// Panics if called in a Tray callback.
    pub fn update<R, F: FnOnce(&mut T) -> R>(&self, f: F) -> Option<R> {
        crate::assert_not_in_callback("Handle::update");
        compat::block_on(self.0.update(f))
    }

    /// Shutdown the tray service
    pub fn shutdown(&self) -> ShutdownAwaiter {
        ShutdownAwaiter(self.0.shutdown())
    }

    /// Returns `true` if the tray service has been shutdown
    pub fn is_stopped(&self) -> bool {
        self.0.is_stopped()
    }
}

/// Returned by [`Handle::shutdown`]
///
/// # Panics
///
/// Panics if awaited in a Tray callback.
pub struct ShutdownAwaiter(crate::ShutdownAwaiter);

impl ShutdownAwaiter {
    /// Wait the shutdown to complete
    ///
    /// # Panics
    ///
    /// Panics if called in a Tray callback.
    pub fn wait(self) {
        crate::assert_not_in_callback("ShutdownAwaiter::wait");
        compat::block_on(self.0)
    }
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        Handle(self.0.clone())
    }
}
