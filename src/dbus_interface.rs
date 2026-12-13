use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use event_listener::Event;
use futures_util::future::{select, Either};
use serde::Serialize;
use zbus::names::InterfaceName;
use zbus::{object_server::SignalEmitter, Connection};
use zbus::{ObjectPath, OwnedVariant, Type, Variant};

use crate::compat::task_local;
use crate::service::{Service, State};
use crate::{Icon, ToolTip, Tray};

pub const SNI_PATH: ObjectPath = ObjectPath::from_static_str_unchecked("/StatusNotifierItem");
pub const MENU_PATH: ObjectPath = ObjectPath::from_static_str_unchecked("/MenuBar");
pub const SNI_INTERFACE: InterfaceName =
    InterfaceName::from_static_str_unchecked("org.kde.StatusNotifierItem");
pub const MENU_INTERFACE: InterfaceName =
    InterfaceName::from_static_str_unchecked("com.canonical.dbusmenu");

/// ```text
///               |<token is valid in this duration>|
///  <------------|----------------|----------------|-------------->
///               ↑                ↑                ↑
///            -100ms              0              +20ms
///         TOKEN_MAX_AGE    EVENT ARRIVED      EVENT RUNS
/// ```
///
/// How long a token may stay queued before it is considered stale. When a token
/// is dequeued and it was obtained longer ago than this, it is discarded and the
/// next queued token is tried.
///
/// An event that may open a window and arrived without a token waits until
/// `+20ms` for one before it runs, so a host that sends the token a little
/// after the event can still have it attached to that event.
const TOKEN_MAX_AGE: Duration = Duration::from_millis(100);

/// How long an event that may open a window waits for a token sent after the
/// event itself.
///
/// Some hosts, GNOME's AppIndicator extension among them, do not wait for the
/// event's reply before sending `ProvideXdgActivationToken`, so the token often
/// arrives a few milliseconds after the event started. The event waits this
/// long for it, which lets its callback see the token. An event that gets no
/// token still runs when the wait ends, and a token arriving later is queued
/// for the next event.
const TOKEN_GRACE_PERIOD: Duration = Duration::from_millis(20);

task_local! {
    static DBUS_CONTEXT: Context;
}

#[derive(Debug, PartialEq, Clone)]
pub enum TokenState {
    Ready(String),
    Waiting(Instant),
}

impl From<TokenState> for Option<String> {
    fn from(value: TokenState) -> Self {
        match value {
            TokenState::Ready(t) => Some(t),
            _ => None,
        }
    }
}

/// The token state shared between zbus interfaces.
struct Tokens {
    /// The token of the running event, if it has one.
    current: Option<TokenState>,
    /// Tokens that arrived while no event could use them, oldest first.
    pending: VecDeque<(Instant, String)>,
    /// Tokens discarded because they were too old; only used by tests.
    #[cfg(test)]
    expired: Vec<String>,
}

impl Tokens {
    /// Takes the oldest token that is fresh enough for an event that arrived at
    /// `arrived`.
    ///
    /// A token is eligible when it was sent no longer than [`TOKEN_MAX_AGE`]
    /// before the event arrived, and no later than the event's grace period
    /// after it. Expired tokens are dropped. Tokens sent after the event's
    /// grace period stay queued for a later event; providers take their
    /// timestamps before locking, so a too-new token can precede an eligible
    /// one, and the whole (tiny) queue is scanned instead of stopping at the
    /// first entry.
    fn take_pending(
        &mut self,
        arrived: Instant,
        grace: Option<Duration>,
    ) -> Option<(Instant, String)> {
        let mut oldest_eligible = None;
        let mut index = 0;
        while index < self.pending.len() {
            let timestamp = self.pending[index].0;
            if arrived.saturating_duration_since(timestamp) > TOKEN_MAX_AGE {
                if let Some((_, token)) = self.pending.remove(index) {
                    #[cfg(test)]
                    self.expired.push(token);
                    #[cfg(not(test))]
                    let _ = token;
                }
                continue;
            }
            let too_new =
                grace.is_some_and(|grace| timestamp.saturating_duration_since(arrived) > grace);
            if !too_new {
                let older =
                    oldest_eligible.is_none_or(|oldest: usize| timestamp < self.pending[oldest].0);
                if older {
                    oldest_eligible = Some(index);
                }
            }
            index += 1;
        }
        self.pending.remove(oldest_eligible?)
    }
}

/// Called once when an event has registered its token listener; test-only.
#[cfg(test)]
type ListenHook = Box<dyn Fn() + Send>;

/// Shared state between zbus interfaces
#[derive(Clone)]
pub struct Context {
    tokens: Arc<Mutex<Tokens>>,
    /// Notified when a token is attached to the event that is waiting for one.
    token_attached: Arc<Event>,
    /// Called once when an event has registered its token listener; test-only.
    #[cfg(test)]
    listen_hook: Arc<Mutex<Option<ListenHook>>>,
    /// Grace period override; test-only, so tests can freeze the deadline.
    #[cfg(test)]
    test_grace: Arc<Mutex<TestGrace>>,
}

/// Test-only override of the grace period.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
enum TestGrace {
    #[default]
    Default,
    /// No deadline: the wait ends only when a token is attached.
    Unlimited,
}

impl Context {
    pub fn new() -> Self {
        Context {
            tokens: Arc::new(Mutex::new(Tokens {
                current: None,
                pending: VecDeque::new(),
                #[cfg(test)]
                expired: Vec::new(),
            })),
            token_attached: Arc::new(Event::new()),
            #[cfg(test)]
            listen_hook: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            test_grace: Arc::new(Mutex::new(TestGrace::default())),
        }
    }

    pub fn from_env() -> Option<Self> {
        DBUS_CONTEXT.try_get().ok()
    }

    /// The grace period an event waits for a token, if it has a deadline.
    fn grace(&self) -> Option<Duration> {
        #[cfg(test)]
        if matches!(*self.test_grace.lock().unwrap(), TestGrace::Unlimited) {
            return None;
        }
        Some(TOKEN_GRACE_PERIOD)
    }

    #[cfg(test)]
    fn set_test_grace_unlimited(&self) {
        *self.test_grace.lock().unwrap() = TestGrace::Unlimited;
    }

    /// Starts an event that may open a window.
    ///
    /// In one critical section, takes the oldest token usable for an event
    /// that arrived at `arrived`, or publishes the event as waiting from that
    /// arrival. The caller must hold the state lock, so there is only one
    /// consumer, and [`StatusNotifierItem::provide_xdg_activation_token`] can
    /// not interleave between the queue check and the published state.
    ///
    /// With `wait` false no waiting marker is published: the event only takes a
    /// token that is already queued, as `Scroll` did before the wait existed.
    ///
    /// Returns the start of the wait when the event has no token yet.
    fn begin_event(&self, arrived: Instant, wait: bool) -> Option<Instant> {
        let mut tokens = self.tokens.lock().unwrap();
        debug_assert!(tokens.current.is_none());
        if let Some((_, token)) = tokens.take_pending(arrived, self.grace()) {
            tokens.current = Some(TokenState::Ready(token));
            return None;
        }
        if !wait {
            return None;
        }
        tokens.current = Some(TokenState::Waiting(arrived));
        Some(arrived)
    }

    pub async fn enter<F: AsyncFnOnce(&mut State<T>) -> R, R, T>(
        &self,
        arrived: Instant,
        wait: bool,
        // require state lock to ensure we are the only running event
        state: &mut State<T>,
        f: F,
    ) -> R {
        let waiting_start = self.begin_event(arrived, wait);
        self.run_event(waiting_start, state, f).await
    }

    /// Runs one event after [`Self::begin_event`] published its token state.
    ///
    /// The caller must hold the state lock, which keeps events serialized: the
    /// token of one event can not be overwritten by another.
    async fn run_event<F: AsyncFnOnce(&mut State<T>) -> R, R, T>(
        &self,
        waiting_start: Option<Instant>,
        state: &mut State<T>,
        f: F,
    ) -> R {
        struct TokenGuard<'a>(&'a Context);
        impl Drop for TokenGuard<'_> {
            fn drop(&mut self) {
                self.0.tokens.lock().unwrap().current = None;
            }
        }
        let _defer = TokenGuard(self);
        if let Some(start) = waiting_start {
            self.wait_for_token(start).await;
        }
        DBUS_CONTEXT.scope(self.clone(), f(state)).await
    }

    /// Waits until the running event gets a token or its grace period passes.
    ///
    /// A token is stored before the notification is sent, and the listener is
    /// registered before the state is read, so a token can not be missed.
    ///
    /// This runs while the caller holds the state lock, so other calls that
    /// need the state wait behind the grace period too.
    async fn wait_for_token(&self, start: Instant) {
        let deadline = self.grace().map(|grace| start + grace);
        loop {
            let attached = self.token_attached.listen();
            #[cfg(test)]
            if let Some(hook) = self.listen_hook.lock().unwrap().take() {
                hook();
            }
            if matches!(
                self.tokens.lock().unwrap().current.as_ref(),
                Some(TokenState::Ready(_))
            ) {
                return;
            }
            let Some(deadline) = deadline else {
                // test-only: without a deadline only a token ends the wait
                attached.await;
                continue;
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let timer = crate::compat::sleep(remaining);
            futures_util::pin_mut!(attached, timer);
            match select(attached, timer).await {
                // the token arrived; read it again
                Either::Left(_) => continue,
                // the grace period passed (or the timer thread failed)
                Either::Right(_) => break,
            }
        }
        // Stop accepting a token for this event: a provider that has not
        // published yet must queue its token for the next event, not attach it
        // to an event whose callback is about to read no token. A token that
        // already reached `Ready` stays.
        let mut tokens = self.tokens.lock().unwrap();
        if matches!(
            tokens.current.as_ref(),
            Some(TokenState::Waiting(waiting_start)) if *waiting_start == start
        ) {
            tokens.current = None;
        }
    }

    /// Stores a token the host sent: attaches it to the event that is waiting
    /// for one, or queues it for the next event.
    fn store_token(&self, token_timestamp: Instant, token: String) {
        let grace = self.grace();
        let attached = {
            let mut tokens = self.tokens.lock().unwrap();
            let within_grace = match tokens.current.as_ref() {
                Some(TokenState::Waiting(start)) => match grace {
                    Some(grace) => token_timestamp.saturating_duration_since(*start) < grace,
                    // test-only: without a deadline any token attaches
                    None => true,
                },
                _ => false,
            };
            if within_grace {
                tokens.current = Some(TokenState::Ready(token));
                true
            } else {
                // No event is running, the event already has a token, this one
                // is too late, or the event stopped waiting: it belongs to the
                // next event.
                tokens.pending.push_back((token_timestamp, token));
                false
            }
        };
        if attached {
            // wake the event waiting for the token, after releasing the mutex
            self.token_attached.notify(1);
        }
    }

    pub fn current_event_token(&self) -> Option<String> {
        self.tokens
            .lock()
            .unwrap()
            .current
            .clone()
            .and_then(Into::into)
    }
}

#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher"
)]
pub trait StatusNotifierWatcher {
    // methods
    async fn register_status_notifier_item(&self, service: &str) -> zbus::Result<()>;
    async fn register_status_notifier_host(&self, service: &str) -> zbus::Result<()>;

    // properties
    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> zbus::Result<Vec<String>>;

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn protocol_version(&self) -> zbus::Result<i32>;

    // signals
    #[zbus(signal)]
    fn status_notifier_item_registered(&self, name: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn status_notifier_item_unregistered(&self, name: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn status_notifier_host_registered(&self) -> zbus::Result<()>;

    #[zbus(signal)]
    fn status_notifier_host_unregistered(&self) -> zbus::Result<()>;
}

pub struct StatusNotifierItem<T>(Service<T>);

impl<T> StatusNotifierItem<T> {
    pub fn new(service: Service<T>) -> Self {
        Self(service)
    }
}

/// The `org.kde.StatusNotifierItem` interface without the `Activate` method.
///
/// Used when [`Tray::MENU_ON_ACTIVATE`](crate::Tray::MENU_ON_ACTIVATE) is set.
/// The GNOME AppIndicator extension ignores `ItemIsMenu` and instead checks the
/// introspection data for an `Activate` method; when it exists, every click
/// waits out the double-click interval before opening the menu.
///
/// Hosts that call `Activate` anyway (KDE Plasma < 6.4) get `UnknownMethod`,
/// which is required for `ItemIsMenu` to work correctly.
///
/// https://github.com/ubuntu/gnome-shell-extension-appindicator/blob/557dbddc8d469d1aaa302e6cf70600855dd767d1/appIndicator.js#L803
/// https://github.com/KDE/plasma-workspace/blob/4a98130f76bcae4211d3f9b10e4a7b760613ffc6/applets/systemtray/package/contents/ui/items/StatusNotifierItem.qml#L44-L57
/// https://invent.kde.org/plasma/plasma-workspace/-/merge_requests/5332
pub struct MenuOnlyStatusNotifierItem<T>(Service<T>);

impl<T> MenuOnlyStatusNotifierItem<T> {
    pub fn new(service: Service<T>) -> Self {
        Self(service)
    }
}

// zbus's `#[zbus::interface]` reads the impl members at expansion time and
// generates the `Interface` implementation. However it does not support
// member-level `#[cfg]`: with the feature disabled, generated code still
// reference cfg'd-out property getters or signal trait methods, producing
// E0599/E0046. So we can not do this:
//
//     #[zbus::interface(name = "org.kde.StatusNotifierItem")]
//     impl<T: Tray> StatusNotifierItem<T> {
//         #[cfg(feature = "ayatana")]
//         #[zbus(property)]
//         fn icon_accessible_desc(&self) -> zbus::fdo::Result<String> {
//             Ok(String::new())
//         }
//     }
//
// There is a second constraint: macro expansion order. `#[zbus::interface]`
// expands before macros nested inside the impl. If we created an empty impl
// and tried to add methods from other macros later, zbus would only see
// `ImplItem::Macro` ↓
//
//     #[zbus::interface(name = "org.kde.StatusNotifierItem")]
//     impl<T: Tray> StatusNotifierItem<T> {
//         common_members!();
//         ayatana_members!();
//     }
//
// Instead, the final impl carrying `#[zbus::interface]` must be generated
// with all members already present as literal tokens. So the macros become
// a little bit complex, but put it simply:
//
// `compose!(member1, member2, header)`
// turning the generated header/member macros into the equivalent of
// `header { $(member1)* $(member2)* }`
//
// BTW: Generating a macro requires emitting literal `$` tokens (for example
// `$next` or `$($acc)*`), but `$` starts a metavariable in a macro transcriber.
// We use the stable "dollar trick": generators take a `$d:tt` argument and the
// caller passes a literal `$`. Thus `$d next` becomes `$next` and
// `$d($d acc:tt)*` becomes `$($acc:tt)*` in the generated macro. (`$$`
// escaping is unstable and cannot be used here.)
macro_rules! compose {
    ($first:ident $(, $rest:ident)*) => {
        $first! { [$($rest),*] }
    };
}

// ```text
// ([$next $(, $rest)*] $($acc)*) => {
//     $next! { [$($rest),*] $($acc)* <members> }
// }
// ```
macro_rules! define_members {
    ($d:tt, $name:ident, { $($members:tt)* }) => {
        macro_rules! $name {
            ([$d next:ident $d(, $d rest:ident)*] $d($d acc:tt)*) => {
                $d next! {
                    [$d($d rest),*]
                    $d($d acc)*
                    $($members)*
                }
            };
        }
    };
}

// ```text
// ([] $($members)*) => {
//     <header> {
//         $($members)*
//     }
// }
// ```
macro_rules! define_header {
    ($d:tt, $name:ident, { $($header:tt)* }) => {
        macro_rules! $name {
            ([] $d($d members:tt)*) => {
                $($header)* {
                    $d($d members)*
                }
            };
        }
    };
}

define_members!($, common_members, {
    // show a self rendered menu, not supported by ksni
    fn context_menu(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::UnknownMethod(
            "Not supported, please use `menu`".into(),
        ))
    }

    async fn secondary_activate(
        &self,
        #[zbus(connection)] conn: &Connection,
        x: i32,
        y: i32,
    ) -> zbus::fdo::Result<()> {
        //let mut service = self.0.state.lock().await; // do NOT use any self methods after this
        //service.call_secondary_activate(conn, x, y).await;
        self.0
            .lock_state_wait(async |state| {
                state.call_secondary_activate(conn, x, y).await
            })
            .await;
        Ok(())
    }

    async fn provide_xdg_activation_token(&self, token: String) -> zbus::fdo::Result<()> {
        self.0.context.store_token(Instant::now(), token);
        Ok(())
    }

    async fn scroll(
        &self,
        #[zbus(connection)] conn: &Connection,
        delta: i32,
        dir: crate::Orientation,
    ) -> zbus::fdo::Result<()> {
        // Hosts do not send a token for a scroll, so it takes a queued one as
        // before but does not wait (see `Service::lock_state`).
        self.0
            .lock_state(true, async |state| {
                state.call_scroll(conn, delta, dir).await
            })
            .await;
        Ok(())
    }

    // properties
    #[zbus(property)]
    async fn category(&self) -> zbus::fdo::Result<crate::Category> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_category())
            .await)
    }

    #[zbus(property)]
    async fn id(&self) -> zbus::fdo::Result<String> {
        Ok(self.0.lock_state(false, async |state| state.get_id()).await)
    }

    #[zbus(property)]
    async fn title(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_title())
            .await)
    }

    #[zbus(property)]
    async fn status(&self) -> zbus::fdo::Result<crate::Status> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_status())
            .await)
    }

    #[zbus(property)]
    async fn window_id(&self) -> zbus::fdo::Result<i32> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_window_id())
            .await)
    }

    #[zbus(property)]
    async fn icon_theme_path(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_icon_theme_path())
            .await)
    }

    #[zbus(property)]
    fn menu(&self) -> zbus::fdo::Result<ObjectPath<'_>> {
        Ok(MENU_PATH)
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> zbus::fdo::Result<bool> {
        Ok(T::MENU_ON_ACTIVATE)
    }

    #[zbus(property)]
    async fn icon_name(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_icon_name())
            .await)
    }

    #[zbus(property)]
    async fn icon_pixmap(&self) -> zbus::fdo::Result<Vec<Icon>> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_icon_pixmap())
            .await)
    }

    #[zbus(property)]
    async fn overlay_icon_name(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_overlay_icon_name())
            .await)
    }

    #[zbus(property)]
    async fn overlay_icon_pixmap(&self) -> zbus::fdo::Result<Vec<Icon>> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_overlay_icon_pixmap())
            .await)
    }

    #[zbus(property)]
    async fn attention_icon_name(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_attention_icon_name())
            .await)
    }

    #[zbus(property)]
    async fn attention_icon_pixmap(&self) -> zbus::fdo::Result<Vec<Icon>> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_attention_icon_pixmap())
            .await)
    }

    #[zbus(property)]
    async fn attention_movie_name(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_attention_movie_name())
            .await)
    }

    #[zbus(property)]
    async fn tool_tip(&self) -> zbus::fdo::Result<ToolTip> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_tool_tip())
            .await)
    }

    // signals
    #[zbus(signal)]
    pub async fn new_title(ctxt: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn new_icon(ctxt: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn new_attention_icon(ctxt: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn new_overlay_icon(ctxt: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn new_tool_tip(ctxt: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn new_status(ctxt: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;

    // `NewIconThemePath` is a non-standard Ayatana extension, not part of the
    // original KDE StatusNotifierItem spec. We emit it on a best-effort basis
    // for hosts that understand it (for example GNOME's AppIndicator
    // extension)
    #[zbus(signal)]
    pub async fn new_icon_theme_path(
        ctxt: &SignalEmitter<'_>,
        icon_theme_path: &str,
    ) -> zbus::Result<()>;
});

define_members!($, activate_method, {
    async fn activate(
        &self,
        #[zbus(connection)] conn: &Connection,
        x: i32,
        y: i32,
    ) -> zbus::fdo::Result<()> {
        self.0
            .lock_state_wait(async |state| state.call_activate(conn, x, y).await)
            .await;
        Ok(())
    }
});

#[cfg(feature = "ayatana")]
define_members!($, ayatana_members, {
    #[zbus(property)]
    async fn icon_accessible_desc(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_icon_accessible_desc())
            .await)
    }

    #[zbus(property)]
    async fn attention_accessible_desc(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| {
                state.get_attention_accessible_desc()
            })
            .await)
    }

    #[zbus(property)]
    async fn x_ayatana_label(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_x_ayatana_label())
            .await)
    }

    #[zbus(property)]
    async fn x_ayatana_label_guide(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_x_ayatana_label_guide())
            .await)
    }

    #[zbus(property)]
    async fn x_ayatana_ordering_index(&self) -> zbus::fdo::Result<u32> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_x_ayatana_ordering_index())
            .await)
    }

    #[zbus(signal)]
    pub async fn x_ayatana_new_label(
        ctxt: &SignalEmitter<'_>,
        label: &str,
        guide: &str,
    ) -> zbus::Result<()>;
});

define_header!($, impl_for_sni, {
    #[zbus::interface(name = "org.kde.StatusNotifierItem")]
    impl<T: Tray> StatusNotifierItem<T>
});

define_header!($, impl_for_menu_only_sni, {
    // Allow dead_code because `update_properties` emits signals through
    // `StatusNotifierItem`, so this identical copy of the signal methods is unused.
    #[allow(dead_code)]
    #[zbus::interface(name = "org.kde.StatusNotifierItem")]
    impl<T: Tray> MenuOnlyStatusNotifierItem<T>
});

#[cfg(feature = "ayatana")]
compose!(
    common_members,
    activate_method,
    ayatana_members,
    impl_for_sni
);

#[cfg(not(feature = "ayatana"))]
compose!(common_members, activate_method, impl_for_sni);

#[cfg(feature = "ayatana")]
compose!(common_members, ayatana_members, impl_for_menu_only_sni);

#[cfg(not(feature = "ayatana"))]
compose!(common_members, impl_for_menu_only_sni);

#[derive(Debug, Default, Type, Serialize, PartialEq)]
pub struct Layout {
    pub id: i32,
    pub properties: HashMap<Cow<'static, str>, OwnedVariant>,
    // The construction of OwnedVariant is recursive
    // which may overflow menu with very depth submenu
    // so we use Variant<'static> here
    pub children: Vec<Variant<'static>>,
}

impl TryFrom<Variant<'static>> for Layout {
    type Error = zbus::Error;
    fn try_from(value: Variant<'static>) -> zbus::Result<Self> {
        let mut fields = zbus::Structure::try_from(value)?.into_fields();
        Ok(Self {
            id: fields.remove(0).downcast()?,
            properties: fields.remove(0).downcast::<ItemPropsValueHelper>()?.0,
            children: fields.remove(0).downcast()?,
        })
    }
}

impl TryFrom<OwnedVariant> for Layout {
    type Error = zbus::Error;
    fn try_from(value: OwnedVariant) -> zbus::Result<Self> {
        <Self as TryFrom<Variant<'static>>>::try_from(value.into())
    }
}

impl<'a> From<Layout> for Variant<'a> {
    fn from(s: Layout) -> Self {
        Variant::from(
            zbus::Structure::builder()
                .add_field(s.id)
                .add_field(s.properties)
                .add_field(s.children)
                .build()
                .unwrap(),
        )
    }
}

impl From<Layout> for OwnedVariant {
    fn from(s: Layout) -> Self {
        Variant::from(s)
            .try_into_owned()
            .expect("Layout should not contains any fd")
    }
}

/// FIXME: remove this after `From<zbus::Variant<'_>>` is implemented for `Cow<'_, str>`
struct ItemPropsValueHelper(HashMap<Cow<'static, str>, OwnedVariant>);

impl<'a> TryFrom<Variant<'a>> for ItemPropsValueHelper {
    type Error = zbus::Error;

    fn try_from(value: Variant<'a>) -> Result<Self, Self::Error> {
        if let Variant::Dict(v) = value {
            v.into_iter()
                .map(|(key, value)| {
                    let key = String::try_from(if let Variant::Variant(v) = key {
                        *v
                    } else {
                        key
                    })
                    .map(Into::into)?;

                    let value = OwnedVariant::try_from(if let Variant::Variant(v) = value {
                        *v
                    } else {
                        value
                    })?;

                    Ok((key, value))
                })
                .collect::<Result<HashMap<Cow<'static, str>, OwnedVariant>, _>>()
                .map(ItemPropsValueHelper)
        } else {
            Err(Self::Error::IncorrectType)
        }
    }
}

pub struct DbusMenu<T>(Service<T>);

impl<T> DbusMenu<T> {
    pub fn new(service: Service<T>) -> Self {
        Self(service)
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl<T: Tray> DbusMenu<T> {
    // methods
    async fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, Layout)> {
        self.0
            .lock_state(false, async |state| {
                let tree = state.build_layout(
                    parent_id,
                    if recursion_depth < 0 {
                        None
                    } else {
                        Some(recursion_depth as usize)
                    },
                    property_names,
                );
                tree.map(|tree| (state.revision, tree))
                    .ok_or_else(|| zbus::fdo::Error::InvalidArgs("parentId not found".to_string()))
            })
            .await
    }

    async fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<Vec<(i32, HashMap<Cow<'static, str>, OwnedVariant>)>> {
        self.0
            .lock_state(false, async |state| {
                if ids.is_empty() {
                    Ok(state.get_all_item(&property_names))
                } else {
                    Ok(ids
                        .into_iter()
                        .filter_map(|id| {
                            state
                                .get_menu_item(id, &property_names)
                                .map(|properties| (id, properties))
                        })
                        .collect())
                }
            })
            .await
    }

    async fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedVariant> {
        self.0
            .lock_state(false, async |state| {
                state
                    .get_menu_item(id, &[name])
                    .ok_or_else(|| zbus::fdo::Error::InvalidArgs("id not found".into()))
                    .map(|map| map.into_iter().next().map(|entry| entry.1))
                    .transpose()
                    .unwrap_or_else(|| {
                        Err(zbus::fdo::Error::InvalidArgs("property not found".into()))
                    })
            })
            .await
    }

    async fn event(
        &self,
        #[zbus(connection)] conn: &Connection,
        id: i32,
        event_id: String,
        data: OwnedVariant,
        timestamp: u32,
    ) -> zbus::fdo::Result<()> {
        if event_id == "clicked" {
            // Validate under the state lock before entering the token path, so
            // an obsolete id or the root does not wait for a token or take one.
            match self
                .0
                .lock_state_if(
                    |state| state.has_clickable_item(id),
                    async |state| {
                        state
                            .event(conn, true, id, &event_id, data, timestamp)
                            .await
                    },
                )
                .await
            {
                Some(Ok(true)) => Ok(()),
                Some(Ok(false)) => Err(zbus::fdo::Error::InvalidArgs("id not found".into())),
                Some(Err(error)) => Err(error),
                // rejected before entering the event
                None if id == 0 => Err(zbus::fdo::Error::InvalidArgs(
                    "root menu item is not clickable".into(),
                )),
                None => Err(zbus::fdo::Error::InvalidArgs("id not found".into())),
            }
        } else {
            self.0
                .lock_state(false, async |state| {
                    if !state
                        .event(conn, true, id, &event_id, data, timestamp)
                        .await?
                    {
                        return Err(zbus::fdo::Error::InvalidArgs("id not found".into()));
                    }
                    Ok(())
                })
                .await
        }
    }

    async fn event_group(
        &self,
        #[zbus(connection)] conn: &Connection,
        events: Vec<(i32, String, OwnedVariant, u32)>,
    ) -> zbus::fdo::Result<Vec<i32>> {
        if events.is_empty() {
            return Err(zbus::fdo::Error::InvalidArgs("Empty events".into()));
        }
        let events_len = events.len();
        let last_id = events
            .last()
            .expect("`events.is_empty` should been checked")
            .0;
        let mut not_found_ids = Vec::with_capacity(events_len);
        for (id, event_id, data, timestamp) in events {
            let found = if event_id == "clicked" {
                self.0
                    .lock_state_if(
                        |state| state.has_clickable_item(id),
                        async |state| {
                            state
                                .event(conn, id == last_id, id, &event_id, data, timestamp)
                                .await
                        },
                    )
                    .await
                    // An obsolete id is reported as not found without entering
                    // the event, so a batch of them does not wait for a token.
                    .unwrap_or(Ok(false))?
            } else {
                self.0
                    .lock_state(false, async |state| {
                        state
                            .event(conn, id == last_id, id, &event_id, data, timestamp)
                            .await
                    })
                    .await?
            };
            if !found {
                not_found_ids.push(id);
            }
        }
        if not_found_ids.len() == events_len {
            Err(zbus::fdo::Error::InvalidArgs(
                "None of the id in the events can be found".into(),
            ))
        } else {
            Ok(not_found_ids)
        }
    }

    async fn about_to_show(
        &self,
        #[zbus(connection)] conn: &Connection,
        id: i32,
    ) -> zbus::fdo::Result<bool> {
        // TODO: run the hook in a separate task
        self.0
            .lock_state(false, async |state| {
                if state.run_about2show_hook(conn, id).await? {
                    // Always return false
                    // libdubusmenu does not respect the return value
                    // Qt’s solution is to always return false, and emit LayoutUpdated/PropertiesUpdated
                    // signals when the menu is updated. We follow the same approach
                    Ok(false)
                } else {
                    Err(zbus::fdo::Error::InvalidArgs("id not found".into()))
                }
            })
            .await
    }

    async fn about_to_show_group(
        &self,
        #[zbus(connection)] conn: &Connection,
        ids: Vec<i32>,
    ) -> zbus::fdo::Result<(Vec<i32>, Vec<i32>)> {
        let not_found_ids = self
            .0
            .lock_state(false, async |state| -> zbus::fdo::Result<Vec<i32>> {
                let mut not_found_ids = Vec::new();

                for &id in &ids {
                    if id == 0 {
                        state.run_about2show_hook(conn, id).await?;
                    } else if state.get_menu_item(id, &[]).is_none() {
                        // Only checks id exists, don't trigger update
                        not_found_ids.push(id);
                    }
                }

                Ok(not_found_ids)
            })
            .await?;

        if !ids.is_empty() && not_found_ids.len() == ids.len() {
            Err(zbus::fdo::Error::InvalidArgs(
                "None of the id in the group can be found".into(),
            ))
        } else {
            Ok((Vec::new(), not_found_ids))
        }
    }

    // properties
    #[zbus(property)]
    fn version(&self) -> zbus::fdo::Result<u32> {
        Ok(3)
    }

    #[zbus(property)]
    async fn text_direction(&self) -> zbus::fdo::Result<crate::TextDirection> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_text_direction())
            .await)
    }

    #[zbus(property)]
    async fn status(&self) -> zbus::fdo::Result<crate::menu::Status> {
        Ok(self
            .0
            .lock_state(false, async |state| state.get_status().to_menu_status())
            .await)
    }

    #[zbus(property)]
    async fn icon_theme_path(&self) -> zbus::fdo::Result<Vec<String>> {
        Ok(self
            .0
            .lock_state(false, async |state| {
                let path = state.get_icon_theme_path();
                if path.is_empty() {
                    vec![]
                } else {
                    vec![path]
                }
            })
            .await)
    }

    // signals
    #[zbus(signal)]
    pub async fn items_properties_updated(
        ctxt: &SignalEmitter<'_>,
        updated_props: Vec<(i32, HashMap<Cow<'static, str>, OwnedVariant>)>,
        removed_props: Vec<(i32, Vec<Cow<'static, str>>)>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn layout_updated(
        ctxt: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

/// Tests for the XDG activation token bookkeeping.
///
/// The token attribution rule is:
///
/// - A token received while no event is running is queued and belongs to the
///   next event that consumes a token, as long as it was obtained less than
///   [`TOKEN_MAX_AGE`] before being dequeued.
/// - If an event that needs a token did not receive one before it started, it
///   waits for one until [`TOKEN_GRACE_PERIOD`] has passed since the event
///   start. A token arriving in that time belongs to it; a later token is
///   queued for the next event and the event runs without one.
///
/// Tests drive [`Context`] and [`Service`] directly, with explicit arrival
/// times and a frozen grace deadline where needed, so they do not depend on
/// scheduler timing. The D-Bus suites in `tests/` cover the protocol path.
#[cfg(all(test, any(feature = "tokio", feature = "zruntime")))]
mod tests {
    use std::future::Future;
    use std::time::{Duration, Instant};

    #[cfg(feature = "zruntime")]
    use macro_rules_attribute::apply;

    use super::{Context, StatusNotifierItem, TokenState, TOKEN_GRACE_PERIOD, TOKEN_MAX_AGE};
    #[cfg(feature = "zruntime")]
    use crate::compat::zruntime_test;
    use crate::service::Service;
    use crate::Tray;

    #[derive(Clone, Default)]
    struct TokenTray;

    impl Tray for TokenTray {
        fn id(&self) -> String {
            "token-tray".into()
        }
    }

    fn service() -> Service<TokenTray> {
        Service::new(TokenTray)
    }

    /// Runs `f` on its own thread and fails if it does not finish in time, so a
    /// hung wait fails the test with a clear message instead of stalling the
    /// suite. This is an outer guard only: `f` must not use wall-clock margins
    /// for its own assertions.
    fn hang_guard<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = result_tx.send(f());
        });
        match result_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(value) => value,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("{what} did not finish within 10 s")
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("{what} panicked; see the panic above")
            }
        }
    }

    /// Runs an async test body on a runtime created on the calling thread. The
    /// body stays on that thread, so it does not need to be `Send`.
    fn run_on_worker<T, F, Fut>(build: F) -> T
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        #[cfg(all(feature = "tokio", not(feature = "zruntime")))]
        {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a test runtime should build")
                .block_on(build())
        }
        #[cfg(feature = "zruntime")]
        {
            zruntime::block_on(build())
        }
    }

    #[test]
    fn from_env_is_none_outside_event() {
        assert!(Context::from_env().is_none());
        assert_eq!(crate::current_xdg_activation_token(), None);
    }

    #[test]
    fn token_state_converts_to_option() {
        assert_eq!(
            Option::<String>::from(TokenState::Waiting(Instant::now())),
            None
        );
        assert_eq!(
            Option::<String>::from(TokenState::Ready("token".into())),
            Some("token".to_owned())
        );
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn current_event_token_before_during_and_after_event() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        let ctx = service.context.clone();
        let mut state = service.state.lock().await;

        // before: no event is running, so there is no token to report
        assert_eq!(ctx.current_event_token(), None);
        assert_eq!(crate::current_xdg_activation_token(), None);

        // a token sent before the event is used by it
        sni.provide_xdg_activation_token("token".into())
            .await
            .unwrap();
        let (private, public) = ctx
            .enter(Instant::now(), true, &mut state, async |_state| {
                (
                    ctx.current_event_token(),
                    crate::current_xdg_activation_token(),
                )
            })
            .await;
        assert_eq!(private, Some("token".to_owned()));
        assert_eq!(public, Some("token".to_owned()));

        // after: the guard cleared it again
        assert_eq!(ctx.current_event_token(), None);
        assert_eq!(crate::current_xdg_activation_token(), None);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn waiting_event_reports_no_token() {
        let service = service();
        let ctx = service.context.clone();
        let mut state = service.state.lock().await;

        let (private, public) = ctx
            .enter(Instant::now(), true, &mut state, async |_state| {
                (
                    ctx.current_event_token(),
                    crate::current_xdg_activation_token(),
                )
            })
            .await;
        assert_eq!(private, None);
        assert_eq!(public, None);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn begin_event_waits_when_queue_is_empty() {
        let ctx = Context::new();
        let before = Instant::now();
        let start = ctx
            .begin_event(Instant::now(), true)
            .expect("the event should wait for a token");
        assert!(start >= before);
        assert_eq!(ctx.current_event_token(), None);
        let current = ctx.tokens.lock().unwrap().current.clone();
        match current {
            Some(TokenState::Waiting(timestamp)) => assert_eq!(timestamp, start),
            other => panic!("expected Waiting, got {other:?}"),
        }
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn begin_event_pops_queued_tokens_fifo() {
        let ctx = Context::new();
        ctx.tokens
            .lock()
            .unwrap()
            .pending
            .push_back((Instant::now(), "first".into()));
        ctx.tokens
            .lock()
            .unwrap()
            .pending
            .push_back((Instant::now(), "second".into()));

        assert_eq!(ctx.begin_event(Instant::now(), true), None);
        assert_eq!(ctx.current_event_token(), Some("first".to_owned()));
        ctx.tokens.lock().unwrap().current = None;

        assert_eq!(ctx.begin_event(Instant::now(), true), None);
        assert_eq!(ctx.current_event_token(), Some("second".to_owned()));
        ctx.tokens.lock().unwrap().current = None;

        assert!(ctx.begin_event(Instant::now(), true).is_some());
        assert_eq!(ctx.current_event_token(), None);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn begin_event_discards_expired_token() {
        let ctx = Context::new();
        ctx.tokens.lock().unwrap().pending.push_back((
            Instant::now() - TOKEN_MAX_AGE - Duration::from_millis(1),
            "stale".into(),
        ));

        assert!(ctx.begin_event(Instant::now(), true).is_some());
        assert_eq!(ctx.current_event_token(), None);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn begin_event_skips_expired_token_and_uses_fresh_one() {
        let ctx = Context::new();
        ctx.tokens.lock().unwrap().pending.push_back((
            Instant::now() - TOKEN_MAX_AGE - Duration::from_millis(1),
            "stale".into(),
        ));
        ctx.tokens
            .lock()
            .unwrap()
            .pending
            .push_back((Instant::now(), "fresh".into()));

        assert_eq!(ctx.begin_event(Instant::now(), true), None);
        assert_eq!(ctx.current_event_token(), Some("fresh".to_owned()));
    }

    /// Providers take their timestamps before locking, so a too-new token can
    /// be queued before an older eligible one; the event still takes the
    /// eligible one and the too-new token stays queued.
    #[test]
    fn take_pending_scans_past_too_new_token() {
        let ctx = Context::new();
        let arrived = Instant::now();
        {
            let mut tokens = ctx.tokens.lock().unwrap();
            // queued first, but sent after this event's grace period
            tokens
                .pending
                .push_back((arrived + Duration::from_millis(25), "too-new".into()));
            tokens
                .pending
                .push_back((arrived - Duration::from_millis(1), "eligible".into()));
        }

        assert_eq!(ctx.begin_event(arrived, true), None);
        assert_eq!(ctx.current_event_token().as_deref(), Some("eligible"));

        ctx.tokens.lock().unwrap().current = None;
        let mut tokens = ctx.tokens.lock().unwrap();
        let (_, token) = tokens
            .pending
            .pop_front()
            .expect("the too-new token should stay queued");
        assert_eq!(token, "too-new");
        assert!(tokens.pending.is_empty());
    }

    /// A token sent before any event is delivered to the next event, and is not
    /// visible anymore once that event finished.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn advance_token_is_delivered_to_next_event() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        sni.provide_xdg_activation_token("advance".into())
            .await
            .unwrap();

        let seen = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(seen.as_deref(), Some("advance"));
        assert_eq!(service.context.current_event_token(), None);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn event_without_token_reports_none() {
        let service = service();
        let seen = service
            .lock_state_wait(async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(seen, None);
    }

    /// Queued tokens are consumed in order, and tokens older than the maximum
    /// age are discarded so they do not block newer ones.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn queued_tokens_are_fifo_and_expire() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        sni.provide_xdg_activation_token("first".into())
            .await
            .unwrap();
        std::thread::sleep(Duration::from_millis(150));
        sni.provide_xdg_activation_token("second".into())
            .await
            .unwrap();

        let first = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;
        let second = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;
        let third = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;

        assert_eq!(first.as_deref(), Some("second"));
        assert_eq!(second, None);
        assert_eq!(third, None);
    }

    /// Events that can not open a window must not steal a queued token.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn event_without_window_does_not_consume_token() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        sni.provide_xdg_activation_token("keep".into())
            .await
            .unwrap();

        service.lock_state(false, async |_state| ()).await;

        let seen = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(seen.as_deref(), Some("keep"));
    }

    /// A token arriving after the grace period belongs to the next event, and
    /// the running event is left without a token.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn late_token_beyond_grace_is_queued_for_next_event() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        let ctx = service.context.clone();
        let mut state = service.state.lock().await;

        let start = Instant::now() - Duration::from_millis(25);
        ctx.tokens.lock().unwrap().current = Some(TokenState::Waiting(start));

        let observed = ctx
            .run_event(Some(start), &mut state, async move |_state| {
                sni.provide_xdg_activation_token("late".into())
                    .await
                    .unwrap();
                crate::current_xdg_activation_token()
            })
            .await;

        assert_eq!(observed, None);
        drop(state);
        let next = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(next.as_deref(), Some("late"));
    }

    /// An event that starts without a token waits for one the host sends while
    /// it runs, so its callback sees the token. The wait has no deadline in
    /// this test, so it ends only when the token is attached; an outer guard
    /// turns a hang into a failure.
    #[test]
    fn event_waits_for_token_sent_while_it_runs() {
        let observed = hang_guard("the token wait", || {
            run_on_worker(|| async {
                let service = service();
                let sni = StatusNotifierItem::new(service.clone());
                let ctx = service.context.clone();
                let mut state = service.state.lock().await;

                // no deadline: only the notification can end the wait
                ctx.set_test_grace_unlimited();

                // deliver the token once the event registered its listener, so
                // this does not depend on a sleep lining up with the wait
                let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();
                *ctx.listen_hook.lock().unwrap() = Some(Box::new(move || {
                    let _ = waiting_tx.send(());
                }));

                let (observed, ()) = futures_util::join!(
                    ctx.enter(Instant::now(), true, &mut state, async |_state| {
                        crate::current_xdg_activation_token()
                    }),
                    async {
                        waiting_rx
                            .recv()
                            .expect("the event should start waiting for a token");
                        sni.provide_xdg_activation_token("late".into())
                            .await
                            .unwrap();
                    },
                );

                // consumed by the running event, nothing queued for the next
                assert!(ctx.tokens.lock().unwrap().pending.is_empty());
                observed
            })
        });

        assert_eq!(observed.as_deref(), Some("late"));
    }

    /// A token that was fresh when the event arrived is still used after the
    /// event waits longer than [`TOKEN_MAX_AGE`] for the state lock.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn token_fresh_at_arrival_survives_lock_contention() {
        let service = service();
        let ctx = service.context.clone();
        let state = service.state.lock().await;

        // fresh when the event arrived, older than TOKEN_MAX_AGE by the time
        // the state lock is acquired
        let arrived = Instant::now();
        ctx.store_token(arrived - Duration::from_millis(1), "fresh".into());

        let event_service = service.clone();
        let (seen, ()) = futures_util::join!(
            event_service.lock_state_wait_from(arrived, async |_state| {
                crate::current_xdg_activation_token()
            }),
            async {
                crate::compat::sleep(Duration::from_millis(150)).await;
                drop(state);
            },
        );

        assert_eq!(seen.as_deref(), Some("fresh"));
    }

    /// A token sent after the event's grace period, while the event still waits
    /// for the state lock, belongs to the next event.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn token_sent_after_arrival_grace_is_left_for_next_event() {
        let service = service();
        let ctx = service.context.clone();
        let state = service.state.lock().await;

        let arrived = Instant::now();
        let event_service = service.clone();
        let (seen, ()) = futures_util::join!(
            event_service.lock_state_wait_from(arrived, async |_state| {
                crate::current_xdg_activation_token()
            }),
            async {
                ctx.store_token(arrived + Duration::from_millis(25), "next".into());
                drop(state);
            },
        );

        assert_eq!(seen, None);
        let next = service
            .lock_state_wait(async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(next.as_deref(), Some("next"));
    }

    /// A scroll takes a token that is already queued, like before the wait, but
    /// it never waits for one; a token sent after it reaches the next event.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn scroll_takes_a_queued_token_without_waiting() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        let ctx = service.context.clone();

        sni.provide_xdg_activation_token("for-scroll".into())
            .await
            .unwrap();
        let seen = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(seen.as_deref(), Some("for-scroll"));

        // nothing queued: the scroll must not wait for a token
        let (waited_tx, waited_rx) = std::sync::mpsc::channel();
        *ctx.listen_hook.lock().unwrap() = Some(Box::new(move || {
            let _ = waited_tx.send(());
        }));
        let seen = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(seen, None);
        assert!(
            waited_rx.try_recv().is_err(),
            "a scroll must not wait for a token"
        );

        // a token sent after the scroll belongs to the next event
        sni.provide_xdg_activation_token("after-scroll".into())
            .await
            .unwrap();
        let seen = service
            .lock_state_wait(async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(seen.as_deref(), Some("after-scroll"));
    }

    /// Obsolete ids and the root are rejected under the state lock before the
    /// token path: they neither wait for a token nor take a queued one, so a
    /// following valid click gets it.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn invalid_clicks_do_not_wait_or_take_a_token() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        let ctx = service.context.clone();

        sni.provide_xdg_activation_token("keep".into())
            .await
            .unwrap();

        let (waited_tx, waited_rx) = std::sync::mpsc::channel();
        *ctx.listen_hook.lock().unwrap() = Some(Box::new(move || {
            let _ = waited_tx.send(());
        }));

        // the predicate `Event` and `EventGroup` use for clicked entries
        for id in [1_000_000_i32, 0] {
            let entered = service
                .lock_state_if(|state| state.has_clickable_item(id), async |_state| ())
                .await;
            assert!(entered.is_none(), "id {id} should be rejected");
        }
        assert!(
            waited_rx.try_recv().is_err(),
            "invalid clicks must not wait for a token"
        );
        assert_eq!(
            ctx.tokens.lock().unwrap().pending.len(),
            1,
            "invalid clicks must not take the queued token"
        );

        let seen = service
            .lock_state_wait(async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(seen.as_deref(), Some("keep"));
    }

    /// A token whose send predates the deadline but which is only published
    /// after the event timed out must not attach to it: the callback already
    /// read no token, so it goes to the next event.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn token_published_after_timeout_is_queued_for_next_event() {
        let service = service();
        let ctx = service.context.clone();
        let mut state = service.state.lock().await;

        // the event timed out a moment ago
        let start = Instant::now() - Duration::from_millis(25);
        ctx.tokens.lock().unwrap().current = Some(TokenState::Waiting(start));

        let seen = ctx
            .run_event(Some(start), &mut state, async |_state| {
                let seen = crate::current_xdg_activation_token();
                // a provider that took its timestamp inside the grace period,
                // but only publishes now, after the callback read the token
                ctx.store_token(start + Duration::from_millis(1), "late".into());
                seen
            })
            .await;

        assert_eq!(seen, None);
        drop(state);
        let next = service
            .lock_state(true, async |_state| crate::current_xdg_activation_token())
            .await;
        assert_eq!(next.as_deref(), Some("late"));
    }

    /// A provider that decides at the same time as the event starts: the token
    /// goes either into the queue before the event consumes it, or onto the
    /// published wait. Either way the event uses it and nothing is left behind.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn token_sent_while_event_starts_is_used_by_it() {
        // provider first: the event takes the token from the queue
        let service1 = service();
        let ctx = service1.context.clone();
        let mut state = service1.state.lock().await;

        let arrived = Instant::now();
        ctx.store_token(arrived - Duration::from_millis(1), "queued-first".into());
        let observed = ctx
            .enter(arrived, true, &mut state, async |_state| {
                crate::current_xdg_activation_token()
            })
            .await;
        assert_eq!(observed.as_deref(), Some("queued-first"));
        assert!(ctx.tokens.lock().unwrap().pending.is_empty());

        // event first: it publishes the wait, then the token attaches to it
        let service2 = service();
        let ctx = service2.context.clone();
        let mut state = service2.state.lock().await;

        let arrived = Instant::now();
        let waiting = ctx
            .begin_event(arrived, true)
            .expect("the event should wait for a token");
        ctx.store_token(arrived + Duration::from_millis(1), "attached".into());
        assert_eq!(ctx.current_event_token().as_deref(), Some("attached"));
        let observed = ctx
            .run_event(Some(waiting), &mut state, async |_state| {
                crate::current_xdg_activation_token()
            })
            .await;
        assert_eq!(observed.as_deref(), Some("attached"));
        assert!(ctx.tokens.lock().unwrap().pending.is_empty());
    }

    /// A queued token plus one that attaches while the event runs: the event
    /// uses exactly one, the other stays queued with its own timestamp, and
    /// nothing is dropped.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn queued_and_attached_tokens_are_each_used_once() {
        // the queued token wins; the one sent while the event runs is queued
        let service1 = service();
        let sni = StatusNotifierItem::new(service1.clone());
        let ctx = service1.context.clone();
        let mut state = service1.state.lock().await;

        let queued_at = Instant::now() - Duration::from_millis(10);
        ctx.tokens
            .lock()
            .unwrap()
            .pending
            .push_back((queued_at, "queued".into()));
        assert_eq!(ctx.begin_event(Instant::now(), true), None);
        assert_eq!(ctx.current_event_token().as_deref(), Some("queued"));

        let sent_at = Instant::now();
        sni.provide_xdg_activation_token("attached".into())
            .await
            .unwrap();
        let observed = ctx
            .run_event(None, &mut state, async |_state| {
                crate::current_xdg_activation_token()
            })
            .await;
        assert_eq!(observed.as_deref(), Some("queued"));
        {
            let mut tokens = ctx.tokens.lock().unwrap();
            let (timestamp, token) = tokens
                .pending
                .pop_front()
                .expect("the second token should stay queued");
            assert_eq!(token, "attached");
            assert!(timestamp >= sent_at);
            assert!(tokens.pending.is_empty());
        }

        // the attached token wins; one sent later keeps its own timestamp
        let service2 = service();
        let sni = StatusNotifierItem::new(service2.clone());
        let ctx = service2.context.clone();
        let mut state = service2.state.lock().await;

        let arrived = Instant::now();
        let waiting = ctx
            .begin_event(arrived, true)
            .expect("the event should wait for a token");
        ctx.store_token(arrived + Duration::from_millis(1), "attached".into());
        assert_eq!(ctx.current_event_token().as_deref(), Some("attached"));

        let sent_at = Instant::now();
        sni.provide_xdg_activation_token("queued".into())
            .await
            .unwrap();
        let sent_before = Instant::now();
        let observed = ctx
            .run_event(Some(waiting), &mut state, async |_state| {
                crate::current_xdg_activation_token()
            })
            .await;
        assert_eq!(observed.as_deref(), Some("attached"));
        {
            let mut tokens = ctx.tokens.lock().unwrap();
            let (timestamp, token) = tokens
                .pending
                .pop_front()
                .expect("the second token should stay queued");
            assert_eq!(token, "queued");
            assert!(timestamp >= sent_at && timestamp <= sent_before);
            assert!(tokens.pending.is_empty());
        }
    }

    /// An event with no token runs once the grace period ends, and a token
    /// sent after that is queued for the next event.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn event_runs_without_token_after_grace() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        let ctx = service.context.clone();
        let mut state = service.state.lock().await;

        let before = Instant::now();
        let callback_start = ctx
            .enter(Instant::now(), true, &mut state, async |_state| {
                Instant::now()
            })
            .await;
        assert!(callback_start.saturating_duration_since(before) >= TOKEN_GRACE_PERIOD);
        assert_eq!(ctx.current_event_token(), None);

        sni.provide_xdg_activation_token("after".into())
            .await
            .unwrap();
        let next = ctx
            .enter(Instant::now(), true, &mut state, async |_state| {
                crate::current_xdg_activation_token()
            })
            .await;
        assert_eq!(next.as_deref(), Some("after"));
    }

    /// A token must not overwrite the token of an event that already has one;
    /// it goes to the next event instead.
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn token_does_not_override_event_that_already_has_token() {
        let service = service();
        let sni = StatusNotifierItem::new(service.clone());
        let ctx = service.context.clone();
        ctx.tokens.lock().unwrap().current = Some(TokenState::Ready("first".into()));

        sni.provide_xdg_activation_token("second".into())
            .await
            .unwrap();

        assert_eq!(ctx.current_event_token(), Some("first".to_owned()));
        let mut tokens = ctx.tokens.lock().unwrap();
        let (_, token) = tokens
            .pending
            .pop_front()
            .expect("the second token should be queued");
        assert_eq!(token, "second");
        assert!(tokens.pending.is_empty());
    }

    /// A token-less event must not need the caller's tokio runtime to have a
    /// time driver: the wait is woken by a short-lived thread.
    #[cfg(feature = "tokio")]
    #[test]
    fn token_wait_does_not_need_a_tokio_time_driver() {
        let seen = hang_guard("the no-time-driver test", || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
                .expect("a tokio runtime without the time driver should build");
            runtime.block_on(async {
                let service = service();
                let ctx = service.context.clone();
                let mut state = service.state.lock().await;
                ctx.enter(Instant::now(), true, &mut state, async |_state| {
                    crate::current_xdg_activation_token()
                })
                .await
            })
        });
        assert_eq!(seen, None);
    }

    /// If the timer thread can not be spawned, the event must still run
    /// instead of panicking and skipping its callback.
    #[cfg(feature = "tokio")]
    #[test]
    fn token_wait_runs_the_event_when_the_timer_thread_fails() {
        let (seen, failure_pending) = hang_guard("the timer failure test", || {
            // the seam is thread-local, so set and read it on this worker
            crate::compat::fail_next_timer_spawn();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
                .expect("a tokio runtime should build");
            let seen = runtime.block_on(async {
                let service = service();
                let ctx = service.context.clone();
                let mut state = service.state.lock().await;
                ctx.enter(Instant::now(), true, &mut state, async |_state| {
                    crate::current_xdg_activation_token()
                })
                .await
            });
            (seen, crate::compat::timer_spawn_failure_pending())
        });
        assert_eq!(seen, None);
        assert!(
            !failure_pending,
            "the injected spawn failure should have been consumed"
        );
    }

    /// Many events and providers running at once must consume every token
    /// exactly once, whether it is taken from the queue or attached.
    #[cfg(feature = "tokio")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_tokens_are_consumed_exactly_once() {
        use std::collections::HashSet;

        let service = service();
        let ctx = service.context.clone();
        let mut state = service.state.lock().await;
        let mut consumed = HashSet::new();

        for i in 0..100 {
            let provider = StatusNotifierItem::new(service.clone());
            let token = format!("token-{i}");
            let provide_token = token.clone();
            let task = tokio::spawn(async move {
                provider
                    .provide_xdg_activation_token(provide_token)
                    .await
                    .unwrap();
            });
            let seen = ctx
                .enter(Instant::now(), true, &mut state, async |_state| {
                    crate::current_xdg_activation_token()
                })
                .await;
            task.await.expect("the provider task should not panic");
            if let Some(token) = seen {
                assert!(consumed.insert(token), "a token was consumed twice");
            }
        }

        // drain tokens whose event ended before they arrived
        loop {
            let seen = ctx
                .enter(Instant::now(), true, &mut state, async |_state| {
                    crate::current_xdg_activation_token()
                })
                .await;
            match seen {
                Some(token) => assert!(consumed.insert(token), "a token was consumed twice"),
                None => break,
            }
        }

        // Tokens that the drain could not use are either too old (a side
        // effect of a slow test task, covered by the tests that advance age on
        // purpose) or still queued. Neither is lost.
        let mut tokens = ctx.tokens.lock().unwrap();
        let expired = std::mem::take(&mut tokens.expired);
        let pending = std::mem::take(&mut tokens.pending);
        drop(tokens);
        for (_, token) in pending {
            assert!(consumed.insert(token), "a token was consumed twice");
        }
        assert!(
            expired.iter().all(|token| !consumed.contains(token)),
            "an expired token was consumed"
        );
        assert_eq!(consumed.len() + expired.len(), 100, "some tokens were lost");
    }
}
