//! A Rust implementation of the KDE/freedesktop StatusNotifierItem specification
//!
//! ## Example
//!
//! ```rust
//! #[derive(Debug)]
//! struct MyTray {
//!     checked: bool,
//! }
//!
//! impl ksni::Tray for MyTray {
//!     fn id(&self) -> String {
//!         env!("CARGO_PKG_NAME").into()
//!     }
//!     fn icon_name(&self) -> String {
//!         "help-about".into()
//!     }
//!     fn title(&self) -> String {
//!         if self.checked { "CHECKED!" } else { "MyTray" }.into()
//!     }
//!     fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
//!         use ksni::menu::*;
//!         vec![
//!             CheckmarkItem {
//!                 label: "Checkable".into(),
//!                 checked: self.checked,
//!                 activate: Box::new(|this: &mut Self, _| this.checked = !this.checked),
//!                 ..Default::default()
//!             }
//!             .into(),
//!             StandardItem {
//!                 label: "Exit".into(),
//!                 icon_name: "application-exit".into(),
//!                 activate: Box::new(|_, _| std::process::exit(0)),
//!                 ..Default::default()
//!             }
//!             .into(),
//!         ]
//!     }
//! }
//! ```
//!
//! ## Async Runtime
//!
//! ksni uses [Tokio] by default, but can be runtime-agnostic by enabling the "[zruntime]" feature, which runtime to use is then determined at runtime.
//!
//! ```toml
//! [dependencies]
//! ksni = { version = "0.3", features = ["zruntime"] }
//! ```
//!
//! If you don't use Tokio at all, disable the default features to remove the dependencies.
//!
//! ```toml
//! [dependencies]
//! ksni = { version = "0.3", default-features = false, features = ["zruntime"] }
//! ```
//!
//! [Tokio]: https://tokio.rs
//! [zruntime]: https://docs.rs/zruntime
//!
//! ## Blocking API
//!
//! Enable the "blocking" feature in Cargo.toml to get a non-async API
//!
//! ```toml
//! [dependencies]
//! ksni = { version = "0.3", features = ["blocking"] }
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]

use std::any::TypeId;
use std::cell::Cell;
use std::sync::{Arc, Weak};
use std::time::Duration;

#[cfg(feature = "blocking")]
#[cfg_attr(docsrs, doc(cfg(feature = "blocking")))]
pub mod blocking;
mod compat;
mod dbus_interface;
#[cfg(feature = "experimental")]
#[cfg_attr(docsrs, doc(cfg(feature = "experimental")))]
pub mod experimental;
pub mod menu;
mod service;
mod tray;

#[doc(inline)]
pub use menu::{MenuItem, TextDirection};
pub use tray::{Category, Icon, Orientation, Status, ToolTip};

use crate::compat::{mpsc, oneshot, task_local, Mutex};

task_local! {
    static IS_DEFAULT: Cell<TypeId>;
}

task_local! {
    pub(crate) static IN_CALLBACK: bool;
}

pub(crate) fn assert_not_in_callback(what: &str) {
    let in_callback = IN_CALLBACK.try_with(|v| *v).unwrap_or(false);
    assert!(!in_callback, "{what} cannot be called in a Tray callback.");
}

/// Marker types for each tray hook, used to tell their default implementations apart.
pub(crate) mod tray_hook {
    pub struct Activate;
    pub struct SecondaryActivate;
    pub struct Scroll;
    pub struct MenuAboutToShow;
    pub struct MenuOpen;
    pub struct MenuClose;
}

/// Mark that the default implementation of the tray hook `H` is running.
pub(crate) fn mark_default<H: 'static>() {
    let _ = IS_DEFAULT.try_with(|c| c.set(TypeId::of::<H>()));
}

/// Run a tray hook in a fresh scope.
///
/// Returns `true` if a non-default implementation ran, meaning the caller
/// should update.
pub(crate) fn run_hook<H: 'static>(f: impl FnOnce()) -> bool {
    IS_DEFAULT.sync_scope(Cell::new(TypeId::of::<()>()), || {
        f();
        IS_DEFAULT.get().get() != TypeId::of::<H>()
    })
}

pub(crate) const DEFAULT_XDG_TOKEN_TIMEOUT: Duration = Duration::from_millis(20);

/// A system tray, implement this to create your tray
pub trait Tray: Sized + Send + 'static {
    /// Replaces the default activate behavior with opening the menu
    ///
    /// If `true`, when users triggers the activate action (usually a mouse left click),
    /// [`Self::activate`] will NOT be called, it will instead open the [`Self::menu`]
    ///
    /// Default is `false`
    const MENU_ON_ACTIVATE: bool = false;

    /// It's a name that should be unique for this application and consistent
    /// between sessions, such as the application name itself.
    ///
    /// # Examples
    ///
    /// ```
    /// # struct X;
    /// # impl ksni::Tray for X {
    /// fn id(&self) -> String {
    ///     env!("CARGO_PKG_NAME").into()
    /// }
    /// # }
    /// ```
    fn id(&self) -> String;

    /// Asks the status notifier item for activation, this is typically a
    /// consequence of user input, such as mouse left click over the graphical
    /// representation of the item.
    /// The application will perform any task is considered appropriate as an
    /// activation request.
    ///
    /// the x and y parameters are in screen coordinates and is to be considered
    /// an hint to the item where to show eventual windows (if any).
    ///
    /// `xdg_token` is the [XDG activation token] provided by the host for this
    /// event, if any. On Wayland it is required to bring a window to the front;
    /// pass it to the toolkit before presenting the window. The service waits up
    /// to the timeout configured by [`TrayMethods::xdg_token_timeout`] for it.
    ///
    /// [XDG activation token]: https://wayland.app/protocols/xdg-activation-v1
    // the default impl doesn't use this parameter, but it should be used by user, so keep the name
    // without _ for autocomplete
    #[allow(unused_variables)]
    fn activate(&mut self, x: i32, y: i32, xdg_token: Option<String>) {
        mark_default::<tray_hook::Activate>();
    }

    /// Is to be considered a secondary and less important form of activation
    /// compared to Activate.
    /// This is typically a consequence of user input, such as mouse middle
    /// click over the graphical representation of the item.
    /// The application will perform any task is considered appropriate as an
    /// activation request.
    ///
    /// the x and y parameters are in screen coordinates and is to be considered
    /// an hint to the item where to show eventual windows (if any).
    ///
    /// `xdg_token` is the [XDG activation token] provided by the host for this
    /// event, if any.
    ///
    /// [XDG activation token]: https://wayland.app/protocols/xdg-activation-v1
    // the default impl doesn't use this parameter, but it should be used by user, so keep the name
    // without _ for autocomplete
    #[allow(unused_variables)]
    fn secondary_activate(&mut self, x: i32, y: i32, xdg_token: Option<String>) {
        mark_default::<tray_hook::SecondaryActivate>();
    }

    /// The user asked for a scroll action. This is caused from input such as
    /// mouse wheel over the graphical representation of the item.
    ///
    /// The delta parameter represent the amount of scroll, the orientation
    /// parameter represent the horizontal or vertical orientation of the scroll
    /// request.
    ///
    /// `xdg_token` is the [XDG activation token] provided by the host for this
    /// event, if any.
    ///
    /// [XDG activation token]: https://wayland.app/protocols/xdg-activation-v1
    // the default impl doesn't use this parameter, but it should be used by user, so keep the name
    // without _ for autocomplete
    #[allow(unused_variables)]
    fn scroll(&mut self, delta: i32, orientation: Orientation, xdg_token: Option<String>) {
        mark_default::<tray_hook::Scroll>();
    }

    /// Describes the category of this item.
    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    /// It's a name that describes the application, it can be more descriptive
    /// than Id.
    fn title(&self) -> String {
        Default::default()
    }

    /// Describes the status of this item or of the associated application.
    fn status(&self) -> Status {
        Status::Active
    }

    // NOTE: u32 in org.freedesktop.StatusNotifierItem
    // but we are actually org.kde.StatusNotifierItem
    // https://github.com/ubuntu/gnome-shell-extension-appindicator/issues/389
    /// It's the windowing-system dependent identifier for a window, the
    /// application can chose one of its windows to be available through this
    /// property or just set 0 if it's not interested.
    fn window_id(&self) -> i32 {
        0
    }

    /// An additional path to add to the theme search path to find the icons.
    fn icon_theme_path(&self) -> String {
        Default::default()
    }

    /// The item only support the context menu, the visualization
    /// should prefer showing the menu or sending ContextMenu()
    /// instead of Activate()
    // fn item_is_menu() -> bool { false }

    /// The StatusNotifierItem can carry an icon that can be used by the
    /// visualization to identify the item.
    fn icon_name(&self) -> String {
        Default::default()
    }

    /// Carries an ARGB32 binary representation of the icon
    fn icon_pixmap(&self) -> Vec<Icon> {
        Default::default()
    }

    /// The Freedesktop-compliant name of an icon. This can be used by the
    /// visualization to indicate extra state information, for instance as an
    /// overlay for the main icon.
    fn overlay_icon_name(&self) -> String {
        Default::default()
    }

    /// ARGB32 binary representation of the overlay icon described in the
    /// previous paragraph.
    fn overlay_icon_pixmap(&self) -> Vec<Icon> {
        Default::default()
    }

    /// The Freedesktop-compliant name of an icon. this can be used by the
    /// visualization to indicate that the item is in RequestingAttention state.
    fn attention_icon_name(&self) -> String {
        Default::default()
    }

    /// ARGB32 binary representation of the requesting attention icon describe in
    /// the previous paragraph.
    fn attention_icon_pixmap(&self) -> Vec<Icon> {
        Default::default()
    }

    /// An item can also specify an animation associated to the
    /// RequestingAttention state.
    /// This should be either a Freedesktop-compliant icon name or a full path.
    /// The visualization can chose between the movie or AttentionIconPixmap (or
    /// using neither of those) at its discretion.
    fn attention_movie_name(&self) -> String {
        Default::default()
    }

    /// Data structure that describes extra information associated to this item,
    /// that can be visualized for instance by a tooltip (or by any other mean
    /// the visualization consider appropriate.
    fn tool_tip(&self) -> ToolTip {
        Default::default()
    }

    /// Represents the way the text direction of the application.  This
    /// allows the server to handle mismatches intelligently.
    fn text_direction(&self) -> TextDirection {
        TextDirection::LeftToRight
    }

    /// The menu you want to display
    ///
    /// See examples in root documentation
    fn menu(&self) -> Vec<MenuItem<Self>> {
        Default::default()
    }

    /// The root menu is about to show
    ///
    /// This method is semantically called before the root menu is shown, although the host may
    /// call it after or while the menu is being displayed.
    ///
    /// The root menu is the first level of the [`Self::menu`], not any [`menu::Submenu`].
    /// Use [`menu::Submenu::about_to_show`] for submenus.
    ///
    /// The order relative to [`Self::menu_open`] is not guaranteed.
    fn menu_about_to_show(&mut self) {
        mark_default::<tray_hook::MenuAboutToShow>();
    }

    /// The root menu was opened
    ///
    /// The root menu is the first level of [`Self::menu`], not any [`menu::Submenu`].
    /// Use [`menu::Submenu::open`] for submenus.
    ///
    /// Not all hosts implement this event.
    fn menu_open(&mut self) {
        mark_default::<tray_hook::MenuOpen>();
    }

    /// The root menu was closed
    ///
    /// The root menu is the first level of [`Self::menu`], not any [`menu::Submenu`].
    /// Use [`menu::Submenu::close`] for submenus.
    ///
    /// Not all hosts implement this event.
    fn menu_close(&mut self) {
        mark_default::<tray_hook::MenuClose>();
    }

    /// The tray is currently unavailable for display to the user
    ///
    /// Called when the system [StatusNotifierItem] goes away. See [`Error`] for details.
    ///
    /// You can set up a fallback tray here. Return `false` to shut down the tray service.
    ///
    /// [StatusNotifierItem]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierItem/
    // the default impl doesn't use this parameter, but it should be used by user, so keep the name
    // without _ for autocomplete
    #[allow(unused_variables)]
    fn tray_unavailable(&self, reason: Error) -> bool {
        true
    }

    /// The tray is available again
    ///
    /// Called after the system [StatusNotifierItem] returns, indicating recovery from a previously
    /// reported [`Self::tray_unavailable`] state.
    ///
    /// [StatusNotifierItem]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierItem/
    fn tray_available(&self) {}

    /// The Ayatana-specific non-standard `IconAccessibleDesc` property
    ///
    /// An accessible description of the icon for screen readers. Hosts fall
    /// back to other properties such as [`Self::title`] when this is empty.
    ///
    /// Empty by default.
    ///
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    #[cfg_attr(docsrs, doc(cfg(feature = "ayatana")))]
    fn icon_accessible_desc(&self) -> String {
        Default::default()
    }

    /// The Ayatana-specific non-standard `AttentionAccessibleDesc` property
    ///
    /// An accessible description of the attention icon for screen readers.
    ///
    /// Empty by default.
    ///
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    #[cfg_attr(docsrs, doc(cfg(feature = "ayatana")))]
    fn attention_accessible_desc(&self) -> String {
        Default::default()
    }

    /// The Ayatana-specific non-standard `XAyatanaLabel` property
    ///
    /// A short text label shown next to the icon by AppIndicator-based hosts
    /// (for example GNOME's ubuntu-appindicators extension).
    ///
    /// The label will not be shown unless there is an icon
    /// as well. The label is useful for numerical and other frequently
    /// updated information. In general, it shouldn't be shown unless a
    /// user requests it as it can take up a significant amount of space
    /// on the user's panel. This may not be shown in all visualizations.
    ///
    /// Empty by default.
    ///
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    #[cfg_attr(docsrs, doc(cfg(feature = "ayatana")))]
    fn x_ayatana_label(&self) -> String {
        Default::default()
    }

    /// The Ayatana-specific non-standard `XAyatanaLabelGuide` property
    ///
    /// An optional string to provide guidance to the panel on how big
    /// the [`Self::x_ayatana_label`] string could get. If this is set
    /// correctly then the panel should never 'jiggle' as the string
    /// adjusts throughout the range of options. For instance, if you
    /// were providing a percentage like "54% thrust" in
    /// [`Self::x_ayatana_label`] you'd want to set this string to
    /// "100% thrust" to ensure space when Scotty can get you enough
    /// power.
    ///
    /// Use the widest value the label can produce as the guide, since
    /// character widths differ. For example, if the label may reach
    /// `200%`, a guide of `100%` is too narrow because `2` is wider
    /// than `1` in non-mono fonts.
    ///
    /// Empty by default.
    ///
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    #[cfg_attr(docsrs, doc(cfg(feature = "ayatana")))]
    fn x_ayatana_label_guide(&self) -> String {
        Default::default()
    }

    /// The Ayatana-specific non-standard `XAyatanaOrderingIndex` property
    ///
    /// The ordering index is an odd parameter, and if you think you
    /// don't need it you're probably right. In general, the application
    /// indicator service will try to place the indicators in a
    /// recreatable place taking into account which category they're in
    /// to try and group them. But, there are some cases when you'd want
    /// to ensure indicators are next to each other. To do that you can
    /// override the generated ordering index and replace it with a new
    /// one. Again, you probably don't want to do this, but in case you
    /// do, this is the way.
    ///
    /// `0` lets the host decide. `0` by default.
    ///
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    #[cfg_attr(docsrs, doc(cfg(feature = "ayatana")))]
    fn x_ayatana_ordering_index(&self) -> u32 {
        0
    }
}

/// An error while starting or running the tray service
///
/// Also passed to [`Tray::tray_unavailable`] when the tray becomes unavailable.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The [StatusNotifierWatcher] is not available
    ///
    /// # What this means
    ///
    /// ## Returned from [`TrayMethods::spawn`]
    ///
    /// 1. The tray starts before the desktop environment.
    ///   - Try [`TrayMethods::assume_sni_available`]
    /// 2. The current environment does not support the [StatusNotifierItem] specification.
    ///   - Consider setting a fallback tray
    ///
    /// ## Received in [`Tray::tray_unavailable`]
    ///
    /// 1. The desktop environment or tray plugin is restarting.
    /// 2. The session is temporarily unavailable, such as while the screen is locked.
    ///
    /// In most cases, no action is needed, the watcher will become available again automatically.
    ///
    /// [StatusNotifierWatcher]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierWatcher/
    /// [StatusNotifierItem]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierItem/
    NoWatcher,
    /// The tray can not be displayed because no [StatusNotifierHost]
    ///
    /// A [StatusNotifierWatcher] exists, but no [StatusNotifierHost] is registered.
    /// A host is the process that actually renders tray items, so the tray cannot be displayed
    /// until a host registers with the watcher.
    ///
    /// In most implementations, both the Watcher and the Host are in the same process, so this
    /// error is quite rare.
    ///
    /// Starting the tray before the initialization of the desktop environment finished may
    /// cause this error. Try [`TrayMethods::assume_sni_available`].
    ///
    /// [StatusNotifierHost]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierHost/
    /// [StatusNotifierWatcher]: https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/StatusNotifierWatcher/
    NoHost,
    /// D-Bus communication or call error
    ///
    /// Can not connect to the session D-Bus daemon, or encounter an error during a D-Bus call.
    ///
    /// The system may not have a D-Bus daemon (which is extremely rare in Linux desktop) or you
    /// are in a sandbox environment which is not configured correctly.
    Dbus(zbus::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use Error::*;
        match self {
            NoWatcher => write!(f, "no StatusNotifierWatcher is available"),
            NoHost => write!(f, "no StatusNotifierHost is registered"),
            Dbus(e) => write!(f, "D-Bus error: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        use Error::*;
        match self {
            NoWatcher => None,
            NoHost => None,
            Dbus(e) => e.source(),
        }
    }
}

/// Provides methods for [`Tray`]
// the returned `Future` of all methods is always `Send`, because `Tray: Send` and `Self: Tray`
// verified by `_assert_tray_methods_returned_future_is_send`
#[allow(async_fn_in_trait)]
pub trait TrayMethods: Tray + private::Sealed {
    // Get [`Handle`] of a running [`Tray`]
    //
    // # Panics
    //
    // Will panic if the tray is not running, should only be used in [Tray::menu]
    // callbacks
    //fn handle(&self) -> Handle<Self> {
    //    todo!()
    //}

    /// Run the tray service in background
    ///
    /// If your application will be running in a sandbox, set [`disable_dbus_name`] first
    ///
    /// [`disable_dbus_name`]: Self::disable_dbus_name
    async fn spawn(self) -> Result<Handle<Self>, Error> {
        TrayServiceBuilder::new(self).spawn().await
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
    async fn spawn_without_dbus_name(self) -> Result<Handle<Self>, Error> {
        self.disable_dbus_name(true).spawn().await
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
    /// # use ksni::TrayMethods;
    /// # struct MyTray;
    /// # impl ksni::Tray for MyTray {
    /// # fn id(&self) -> String { "my_tray".into() }
    /// # }
    /// # async fn test() {
    /// let handle = MyTray
    ///     .disable_dbus_name(true)
    ///     .spawn()
    ///     .await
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
impl<T: Tray> TrayMethods for T {}

fn _assert_tray_methods_returned_future_is_send<T: Tray + Clone>(x: T) {
    fn assert_send<T: Send>(_: T) {}
    assert_send(x.clone().spawn());
    #[allow(deprecated)]
    assert_send(x.clone().spawn_without_dbus_name());
}

mod private {
    pub trait Sealed {}
    impl<T: crate::Tray> Sealed for T {}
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
    pub async fn spawn(self) -> Result<Handle<T>, Error> {
        spawn_with_options(
            self.tray,
            self.own_name,
            self.assume_sni_available,
            self.xdg_token_timeout,
        )
        .await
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
    /// # use ksni::TrayMethods;
    /// # struct MyTray;
    /// # impl ksni::Tray for MyTray {
    /// # fn id(&self) -> String { "my_tray".into() }
    /// # }
    /// # async fn test() {
    /// let handle = MyTray
    ///     .disable_dbus_name(true)
    ///     .spawn()
    ///     .await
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

async fn spawn_with_options<T: Tray>(
    tray: T,
    own_name: bool,
    assume_sni_available: bool,
    xdg_token_timeout: Duration,
) -> Result<Handle<T>, Error> {
    let (handle_tx, handle_rx) = mpsc::unbounded_channel();
    let service = service::Service::new(tray, xdg_token_timeout);
    let weak_state = Arc::downgrade(&service.state);
    let service_task = service::run(service, handle_rx, own_name, assume_sni_available).await?;
    compat::spawn(service_task);
    Ok(Handle {
        state: weak_state,
        sender: handle_tx,
    })
}

pub(crate) enum HandleRequest {
    Update(oneshot::Sender<()>),
    Shutdown(oneshot::Sender<()>),
}

/// Handle to the tray
pub struct Handle<T> {
    state: Weak<Mutex<service::State<T>>>,
    sender: mpsc::UnboundedSender<HandleRequest>,
}

impl<T> Handle<T> {
    /// Update the tray
    ///
    /// Returns the result of `f`, returns `None` if the tray service
    /// has been shutdown.
    ///
    /// # Panics
    ///
    /// Panics if called in a Tray callback.
    pub async fn update<R, F: FnOnce(&mut T) -> R>(&self, f: F) -> Option<R> {
        crate::assert_not_in_callback("Handle::update");
        if let Some(state) = self.state.upgrade() {
            // NOTE: free the lock before send any message
            let mut state = state.lock().await;
            let r = crate::IN_CALLBACK.sync_scope(true, || f(&mut state.tray));
            drop(state);
            let (tx, rx) = oneshot::channel();
            if self.sender.send(HandleRequest::Update(tx)).is_ok() {
                let _ = rx.await;
                return Some(r);
            }
        }
        None
    }

    /// Shutdown the tray service
    pub fn shutdown(&self) -> ShutdownAwaiter {
        let (tx, rx) = oneshot::channel();
        if self.sender.send(HandleRequest::Shutdown(tx)).is_ok() {
            ShutdownAwaiter::new(rx)
        } else {
            ShutdownAwaiter::empty()
        }
    }

    /// Returns `true` if the tray service has been shutdown
    pub fn is_stopped(&self) -> bool {
        self.sender.is_closed()
    }
}

/// Returned by [`Handle::shutdown`]
///
/// Just `.await` if you want to wait the shutdown to complete
///
/// # Panics
///
/// Panics if awaited in a Tray callback.
pub struct ShutdownAwaiter {
    rx: Option<oneshot::Receiver<()>>,
    done: bool,
}

impl ShutdownAwaiter {
    fn new(rx: oneshot::Receiver<()>) -> Self {
        Self {
            rx: Some(rx),
            done: false,
        }
    }
    fn empty() -> Self {
        Self {
            rx: None,
            done: false,
        }
    }
}

impl std::future::Future for ShutdownAwaiter {
    type Output = ();
    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        crate::assert_not_in_callback("ShutdownAwaiter");
        let s = self.get_mut();
        if let Some(rx) = &mut s.rx {
            if std::pin::pin!(rx).poll(cx).is_ready() {
                s.rx.take();
                s.done = true;
                return std::task::Poll::Ready(());
            }
        } else if !s.done {
            s.done = true;
            return std::task::Poll::Ready(());
        }
        std::task::Poll::Pending
    }
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        Handle {
            state: self.state.clone(),
            sender: self.sender.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_marker_scope() {
        assert!(!IN_CALLBACK.try_with(|v| *v).unwrap_or(false));
        IN_CALLBACK.sync_scope(true, || {
            assert!(IN_CALLBACK.try_with(|v| *v).unwrap_or(false));
        });
        assert!(!IN_CALLBACK.try_with(|v| *v).unwrap_or(false));
    }

    #[test]
    fn update_panics_in_callback() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let handle: Handle<()> = Handle {
            state: Weak::new(),
            sender: tx,
        };
        let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            IN_CALLBACK.sync_scope(true, || {
                futures_executor::block_on(handle.update(|_: &mut ()| ()));
            });
        }));
        let err = err.unwrap_err();
        let msg = err
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| err.downcast_ref::<String>().map(String::as_str))
            .unwrap_or_else(|| panic!("unexpected panic payload"));
        assert!(msg.contains("Handle::update"));
    }

    #[test]
    fn update_outside_callback_returns_none_when_closed() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let handle: Handle<()> = Handle {
            state: Weak::new(),
            sender: tx,
        };
        assert!(futures_executor::block_on(handle.update(|_: &mut ()| ())).is_none());
    }

    #[test]
    fn shutdown_awaiter_panics_in_callback() {
        let (_tx, rx) = oneshot::channel::<()>();
        let mut awaiter = ShutdownAwaiter::new(rx);
        let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            IN_CALLBACK.sync_scope(true, || {
                let _ = futures_executor::block_on(&mut awaiter);
            });
        }));
        assert!(err.is_err());
    }
}
