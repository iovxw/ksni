use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_queue::ArrayQueue;
use rustc_hash::FxHashMap;
use serde::Serialize;
use zbus::names::InterfaceName;
use zbus::{object_server::SignalEmitter, Connection};
use zbus::{ObjectPath, OwnedVariant, Type, Variant};

use crate::compat::{select, sleep, Notify};
use crate::menu::{MenuProperty, PropertyFilter, PropertySet};
use crate::service::Service;
use crate::{Icon, ToolTip, Tray};

pub const SNI_PATH: ObjectPath = ObjectPath::from_static_str_unchecked("/StatusNotifierItem");
pub const MENU_PATH: ObjectPath = ObjectPath::from_static_str_unchecked("/MenuBar");
pub const SNI_INTERFACE: InterfaceName =
    InterfaceName::from_static_str_unchecked("org.kde.StatusNotifierItem");
pub const MENU_INTERFACE: InterfaceName =
    InterfaceName::from_static_str_unchecked("com.canonical.dbusmenu");

/// How old a queued token may be when it is dequeued before it is discarded.
///
/// The host provides a token right before the event it belongs to, so a token
/// that has been waiting this long is an orphan: its event was never delivered,
/// or was one that does not consume a token. Delivering such a token to a later
/// event would use a token the compositor may already have expired.
const TOKEN_MAX_AGE: Duration = Duration::from_secs(1);

/// Shared state between zbus interfaces
#[derive(Clone)]
pub struct Context {
    token_notifier: Arc<Notify>,
    pending_tokens: Arc<ArrayQueue<(Instant, String)>>,
    xdg_token_timeout: Duration,
}

impl Context {
    pub fn new(xdg_token_timeout: Duration) -> Self {
        Context {
            token_notifier: Arc::new(Notify::new()),
            pending_tokens: Arc::new(ArrayQueue::new(32)),
            xdg_token_timeout,
        }
    }

    pub async fn retrieve_tokens(&self, n: usize) -> Vec<String> {
        if n == 0 {
            return Vec::new();
        }
        let mut tokens = Vec::with_capacity(n);
        let mut timeout = std::pin::pin!(sleep(self.xdg_token_timeout));

        loop {
            // register notified before the check to avoid notify lost
            let wait = self.token_notifier.notified();
            while let Some((timestamp, token)) = self.pending_tokens.pop() {
                if timestamp.elapsed() > TOKEN_MAX_AGE {
                    continue;
                }
                tokens.push(token);
                if tokens.len() >= n {
                    return tokens;
                }
            }
            select! {
                _ = wait => {}
                _ = &mut timeout => {
                    break;
                }
                else => {
                    unreachable!("both patterns are irrefutable")
                }
            }
        }
        tokens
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
        let token = self.0.context.retrieve_tokens(1).await.into_iter().next();
        self.0
            .lock_state(async |state| {
                state.call_secondary_activate(conn, x, y, token).await
            })
            .await;
        Ok(())
    }

    async fn provide_xdg_activation_token(&self, token: String) -> zbus::fdo::Result<()> {
        let token_timestamp = Instant::now();
        self.0.context.pending_tokens.force_push((token_timestamp, token));
        self.0.context.token_notifier.notify_waiters();
        Ok(())
    }

    async fn scroll(
        &self,
        #[zbus(connection)] conn: &Connection,
        delta: i32,
        dir: crate::Orientation,
    ) -> zbus::fdo::Result<()> {
        let token = self.0.context.retrieve_tokens(1).await.into_iter().next();
        self.0
            .lock_state(async |state| {
                state.call_scroll(conn, delta, dir, token).await
            })
            .await;
        Ok(())
    }

    // properties
    #[zbus(property)]
    async fn category(&self) -> zbus::fdo::Result<crate::Category> {
        Ok(self
            .0
            .lock_state(async |state| state.get_category())
            .await)
    }

    #[zbus(property)]
    async fn id(&self) -> zbus::fdo::Result<String> {
        Ok(self.0.lock_state(async |state| state.get_id()).await)
    }

    #[zbus(property)]
    async fn title(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(async |state| state.get_title())
            .await)
    }

    #[zbus(property)]
    async fn status(&self) -> zbus::fdo::Result<crate::Status> {
        Ok(self
            .0
            .lock_state(async |state| state.get_status())
            .await)
    }

    #[zbus(property)]
    async fn window_id(&self) -> zbus::fdo::Result<i32> {
        Ok(self
            .0
            .lock_state(async |state| state.get_window_id())
            .await)
    }

    #[zbus(property)]
    async fn icon_theme_path(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(async |state| state.get_icon_theme_path())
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
            .lock_state(async |state| state.get_icon_name())
            .await)
    }

    #[zbus(property)]
    async fn icon_pixmap(&self) -> zbus::fdo::Result<Vec<Icon>> {
        Ok(self
            .0
            .lock_state(async |state| state.get_icon_pixmap())
            .await)
    }

    #[zbus(property)]
    async fn overlay_icon_name(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(async |state| state.get_overlay_icon_name())
            .await)
    }

    #[zbus(property)]
    async fn overlay_icon_pixmap(&self) -> zbus::fdo::Result<Vec<Icon>> {
        Ok(self
            .0
            .lock_state(async |state| state.get_overlay_icon_pixmap())
            .await)
    }

    #[zbus(property)]
    async fn attention_icon_name(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(async |state| state.get_attention_icon_name())
            .await)
    }

    #[zbus(property)]
    async fn attention_icon_pixmap(&self) -> zbus::fdo::Result<Vec<Icon>> {
        Ok(self
            .0
            .lock_state(async |state| state.get_attention_icon_pixmap())
            .await)
    }

    #[zbus(property)]
    async fn attention_movie_name(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(async |state| state.get_attention_movie_name())
            .await)
    }

    #[zbus(property)]
    async fn tool_tip(&self) -> zbus::fdo::Result<ToolTip> {
        Ok(self
            .0
            .lock_state(async |state| state.get_tool_tip())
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
        let token = self.0.context.retrieve_tokens(1).await.into_iter().next();
        self.0
            .lock_state(async |state| state.call_activate(conn, x, y, token).await)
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
            .lock_state(async |state| state.get_icon_accessible_desc())
            .await)
    }

    #[zbus(property)]
    async fn attention_accessible_desc(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(async |state| {
                state.get_attention_accessible_desc()
            })
            .await)
    }

    #[zbus(property)]
    async fn x_ayatana_label(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(async |state| state.get_x_ayatana_label())
            .await)
    }

    #[zbus(property)]
    async fn x_ayatana_label_guide(&self) -> zbus::fdo::Result<String> {
        Ok(self
            .0
            .lock_state(async |state| state.get_x_ayatana_label_guide())
            .await)
    }

    #[zbus(property)]
    async fn x_ayatana_ordering_index(&self) -> zbus::fdo::Result<u32> {
        Ok(self
            .0
            .lock_state(async |state| state.get_x_ayatana_ordering_index())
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
pub(crate) struct Layout {
    pub(crate) id: i32,
    pub(crate) properties: FxHashMap<MenuProperty, OwnedVariant>,
    // The construction of OwnedVariant is recursive
    // which may overflow menu with very depth submenu
    // so we use Variant<'static> here
    pub(crate) children: Vec<Variant<'static>>,
}

impl TryFrom<Variant<'static>> for Layout {
    type Error = zbus::Error;
    fn try_from(value: Variant<'static>) -> zbus::Result<Self> {
        let mut fields = zbus::Structure::try_from(value)?.into_fields();
        Ok(Self {
            id: fields.remove(0).downcast()?,
            properties: fields.remove(0).downcast()?,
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
        property_filter: PropertyFilter,
    ) -> zbus::fdo::Result<(u32, Layout)> {
        self.0
            .lock_state(async |state| {
                let tree = state.build_layout(
                    parent_id,
                    if recursion_depth < 0 {
                        None
                    } else {
                        Some(recursion_depth as usize)
                    },
                    &property_filter,
                );
                tree.map(|tree| (state.revision, tree))
                    .ok_or_else(|| zbus::fdo::Error::InvalidArgs("parentId not found".to_string()))
            })
            .await
    }

    async fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_filter: PropertyFilter,
    ) -> zbus::fdo::Result<Vec<(i32, FxHashMap<MenuProperty, OwnedVariant>)>> {
        self.0
            .lock_state(async |state| {
                if ids.is_empty() {
                    Ok(state.get_all_item(&property_filter))
                } else {
                    Ok(ids
                        .into_iter()
                        .filter_map(|id| {
                            state
                                .get_menu_item(id, &property_filter)
                                .map(|properties| (id, properties))
                        })
                        .collect())
                }
            })
            .await
    }

    async fn get_property(&self, id: i32, name: MenuProperty) -> zbus::fdo::Result<OwnedVariant> {
        self.0
            .lock_state(async |state| {
                let filter = PropertyFilter {
                    valid: PropertySet::empty() + name,
                    unknown: Default::default(),
                };
                state
                    .get_menu_item(id, &filter)
                    .ok_or_else(|| zbus::fdo::Error::InvalidArgs("id not found".into()))
                    .map(|map| map.into_iter().next().map(|entry| entry.1))
                    .transpose()
                    .unwrap_or_else(|| {
                        // FIXME: unreachable?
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
        let token = if event_id == "clicked" {
            self.0.context.retrieve_tokens(1).await.into_iter().next()
        } else {
            None
        };
        self.0
            .lock_state(async |state| {
                if !state
                    .event(conn, true, id, &event_id, data, timestamp, token)
                    .await?
                {
                    return Err(zbus::fdo::Error::InvalidArgs("id not found".into()));
                }
                Ok(())
            })
            .await
    }

    async fn event_group(
        &self,
        #[zbus(connection)] conn: &Connection,
        events: Vec<(i32, String, OwnedVariant, u32)>,
    ) -> zbus::fdo::Result<Vec<i32>> {
        if events.is_empty() {
            return Err(zbus::fdo::Error::InvalidArgs("Empty events".into()));
        }

        // peer sends a token for every "clicked" event
        // so we always need to consume that many tokens
        // regardless of whether the ID is valid
        let clicked_n = events
            .iter()
            .filter(|(_, event, _, _)| event == "clicked")
            .count();
        let tokens = self.0.context.retrieve_tokens(clicked_n).await;

        if events
            .iter()
            .any(|(id, event, _, _)| *id == 0 && event == "clicked")
        {
            return Err(zbus::fdo::Error::InvalidArgs(
                "root menu item is not clickable".to_string(),
            ));
        }

        let events_len = events.len();
        let not_found_ids = self
            .0
            .lock_state(async |state| {
                state
                    .event_group(
                        conn,
                        events.into_iter().map(|(id, event, _, _)| (id, event)),
                        tokens,
                    )
                    .await
            })
            .await?;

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
            .lock_state(async |state| {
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
            .lock_state(async |state| -> zbus::fdo::Result<Vec<i32>> {
                let mut not_found_ids = Vec::new();

                for &id in &ids {
                    if id == 0 {
                        state.run_about2show_hook(conn, id).await?;
                    } else if state
                        .get_menu_item(id, &PropertyFilter::default())
                        .is_none()
                    {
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
            .lock_state(async |state| state.get_text_direction())
            .await)
    }

    #[zbus(property)]
    async fn status(&self) -> zbus::fdo::Result<crate::menu::Status> {
        Ok(self
            .0
            .lock_state(async |state| state.get_status().to_menu_status())
            .await)
    }

    #[zbus(property)]
    async fn icon_theme_path(&self) -> zbus::fdo::Result<Vec<String>> {
        Ok(self
            .0
            .lock_state(async |state| {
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
        updated_props: Vec<(i32, FxHashMap<MenuProperty, OwnedVariant>)>,
        removed_props: Vec<(i32, PropertySet)>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn layout_updated(
        ctxt: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

/// Tests for the XDG activation token queue.
///
/// Tokens provided by the host are queued. Events call
/// [`Context::retrieve_tokens`] to take the tokens they need and wait up to
/// `xdg_token_timeout` for more. Tokens older than [`TOKEN_MAX_AGE`] are
/// discarded when they are dequeued.
#[cfg(all(test, any(feature = "tokio", feature = "zruntime")))]
mod tests {
    use std::time::{Duration, Instant};

    #[cfg(feature = "zruntime")]
    use macro_rules_attribute::apply;

    use super::{Context, StatusNotifierItem};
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

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_times_out_with_empty_queue() {
        let ctx = Context::new(Duration::from_millis(20));
        let start = Instant::now();
        assert!(ctx.retrieve_tokens(1).await.is_empty());
        assert!(start.elapsed() >= Duration::from_millis(10));
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_zero_returns_immediately() {
        let ctx = Context::new(Duration::from_secs(10));
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "queued".into()));

        let start = Instant::now();
        assert!(ctx.retrieve_tokens(0).await.is_empty());
        assert!(start.elapsed() < Duration::from_secs(1));
        // The queued token was not consumed.
        assert_eq!(ctx.retrieve_tokens(1).await, vec!["queued"]);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_returns_immediately_when_enough_are_queued() {
        let ctx = Context::new(Duration::from_secs(10));
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "first".into()));
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "second".into()));

        let start = Instant::now();
        assert_eq!(ctx.retrieve_tokens(2).await, vec!["first", "second"]);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_returns_exactly_requested_count() {
        let ctx = Context::new(Duration::ZERO);
        for token in ["a", "b", "c"] {
            let _ = ctx
                .pending_tokens
                .force_push((Instant::now(), token.into()));
        }

        assert_eq!(ctx.retrieve_tokens(2).await, vec!["a", "b"]);
        assert_eq!(ctx.retrieve_tokens(1).await, vec!["c"]);
        assert!(ctx.retrieve_tokens(1).await.is_empty());
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_waits_for_requested_count_until_timeout() {
        let ctx = Context::new(Duration::from_millis(20));
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "first".into()));

        let start = Instant::now();
        assert_eq!(ctx.retrieve_tokens(2).await, vec!["first"]);
        assert!(start.elapsed() >= Duration::from_millis(10));
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_pops_fifo() {
        let ctx = Context::new(Duration::ZERO);
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "first".into()));
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "second".into()));

        assert_eq!(ctx.retrieve_tokens(1).await, vec!["first"]);
        assert_eq!(ctx.retrieve_tokens(1).await, vec!["second"]);
        assert!(ctx.retrieve_tokens(1).await.is_empty());
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_discards_expired_token() {
        let ctx = Context::new(Duration::ZERO);
        let _ = ctx.pending_tokens.force_push((
            Instant::now() - super::TOKEN_MAX_AGE - Duration::from_millis(1),
            "stale".into(),
        ));

        assert!(ctx.retrieve_tokens(1).await.is_empty());
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_skips_expired_token_and_returns_fresh_one() {
        let ctx = Context::new(Duration::ZERO);
        let _ = ctx.pending_tokens.force_push((
            Instant::now() - super::TOKEN_MAX_AGE - Duration::from_millis(1),
            "stale".into(),
        ));
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "fresh".into()));

        assert_eq!(ctx.retrieve_tokens(2).await, vec!["fresh"]);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn advance_token_is_delivered_to_next_event() {
        let service = Service::new(TokenTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT);
        let sni = StatusNotifierItem::new(service.clone());
        sni.provide_xdg_activation_token("advance".into())
            .await
            .unwrap();

        assert_eq!(service.context.retrieve_tokens(1).await, vec!["advance"]);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn retrieve_tokens_without_token_returns_empty() {
        let ctx = Context::new(Duration::ZERO);
        assert!(ctx.retrieve_tokens(1).await.is_empty());
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn queued_tokens_are_fifo_before_expiry() {
        let ctx = Context::new(Duration::ZERO);
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "first".into()));
        crate::compat::sleep(Duration::from_millis(150)).await;
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "second".into()));

        assert_eq!(ctx.retrieve_tokens(1).await, vec!["first"]);
        assert_eq!(ctx.retrieve_tokens(1).await, vec!["second"]);
        assert!(ctx.retrieve_tokens(1).await.is_empty());
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn lock_state_does_not_consume_token() {
        let service = Service::new(TokenTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT);
        let sni = StatusNotifierItem::new(service.clone());
        sni.provide_xdg_activation_token("keep".into())
            .await
            .unwrap();

        service.lock_state(async |_state| ()).await;

        assert_eq!(service.context.retrieve_tokens(1).await, vec!["keep"]);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn token_provided_after_retrieve_timeout_is_queued_for_next_event() {
        let ctx = Context::new(Duration::from_millis(10));
        assert!(ctx.retrieve_tokens(1).await.is_empty());

        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "late".into()));
        assert_eq!(ctx.retrieve_tokens(1).await, vec!["late"]);
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn tokens_are_appended_not_overwritten() {
        let ctx = Context::new(Duration::ZERO);
        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "first".into()));
        assert_eq!(ctx.retrieve_tokens(1).await, vec!["first"]);

        let _ = ctx
            .pending_tokens
            .force_push((Instant::now(), "second".into()));
        assert_eq!(ctx.retrieve_tokens(1).await, vec!["second"]);
    }
}
