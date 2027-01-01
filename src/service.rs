use std::borrow::Cow;
use std::collections::HashMap;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::{StreamExt, future::Either, stream};
use pastey::paste;
use rustc_hash::{FxHashMap, FxHashSet};
use zbus::Connection;
use zbus::fdo::DBusProxy;
use zbus::object_server::SignalEmitter;
use zbus::{OwnedVariant, Variant};

use crate::compat::{Mutex, mpsc, select};
use crate::dbus_interface::{
    Context, DbusMenu, Layout, MENU_INTERFACE, MENU_PATH, MenuOnlyStatusNotifierItem,
    SNI_INTERFACE, SNI_PATH, StatusNotifierItem, StatusNotifierWatcherProxy,
};
use crate::menu;
use crate::{Error, HandleRequest, Tray};

static INSTANCE_COUNTER: AtomicUsize = AtomicUsize::new(1);

async fn register_item(watcher: &StatusNotifierWatcherProxy<'_>, name: &str) -> Result<(), Error> {
    match watcher.register_status_notifier_item(name).await {
        Ok(()) => Ok(()),
        Err(zbus::Error::FDO(fdo_err))
            if matches!(
                fdo_err.as_ref(),
                zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_)
            ) =>
        {
            Err(Error::NoWatcher)
        }
        Err(e) => Err(Error::Dbus(e)),
    }
}

async fn query_host(watcher: &StatusNotifierWatcherProxy<'_>) -> Result<bool, Error> {
    watcher
        .is_status_notifier_host_registered()
        .await
        .map_err(Error::Dbus)
}

pub(crate) async fn run<T: Tray>(
    service: Service<T>,
    mut handle_rx: mpsc::UnboundedReceiver<HandleRequest>,
    own_name: bool,
    assume_sni_available: bool,
) -> Result<impl Future<Output = ()>, Error> {
    let menu_obj = DbusMenu::new(service.clone());

    // zbus 6 builders defer every error, an invalid path included, to `build()`
    let builder = zbus::connection::Builder::session();
    let builder = if T::MENU_ON_ACTIVATE {
        builder.serve_at(SNI_PATH, MenuOnlyStatusNotifierItem::new(service.clone()))
    } else {
        builder.serve_at(SNI_PATH, StatusNotifierItem::new(service.clone()))
    };
    let conn = builder
        .serve_at(MENU_PATH, menu_obj)
        .build()
        .await
        .map_err(|e| Error::Dbus(e))?;

    let name = if own_name {
        let name = format!(
            "org.kde.StatusNotifierItem-{}-{}",
            std::process::id(),
            INSTANCE_COUNTER.fetch_add(1, Ordering::AcqRel)
        );
        conn.request_name(&*name).await.map_err(|e| {
            assert_ne!(e, zbus::Error::NameTaken, "generated name should be unique");
            Error::Dbus(e)
        })?;
        name
    } else {
        conn.unique_name()
            .expect("unique name should be set after connected")
            .to_string()
    };

    let snw_object = StatusNotifierWatcherProxy::builder(&conn)
        // property caching internally calls DBus GetAll, which is not allowed under Snap strict confinement
        // https://github.com/canonical/snapd/blob/0cc7bc56cf8ad82387c98fad5c2b6bd1d063d8ea/interfaces/builtin/unity7.go#L413-L418
        // https://github.com/canonical/snapd/blob/0cc7bc56cf8ad82387c98fad5c2b6bd1d063d8ea/interfaces/builtin/desktop.go#L222-L227
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .expect("macro generated dbus Proxy should be valid");

    // Subscribe before registering/querying so changes during initialization are not lost.
    let dbus_object = DBusProxy::new(&conn)
        .await
        .expect("built-in Proxy should be valid");
    let mut name_changed_signal = dbus_object
        .receive_name_owner_changed_with_args(&[(0, "org.kde.StatusNotifierWatcher")])
        .await
        .map_err(|e| Error::Dbus(e))?;
    let host_registered_signal = snw_object
        .receive_status_notifier_host_registered()
        .await
        .map_err(|e| Error::Dbus(e))?;
    let host_unregistered_signal = snw_object
        .receive_status_notifier_host_unregistered()
        .await
        .map_err(|e| Error::Dbus(e))?;
    let mut host_signals = stream::select(
        host_registered_signal.map(|_| ()),
        host_unregistered_signal.map(|_| ()),
    );
    let mut watcher_exists = true;
    let mut host_exists = true;

    match register_item(&snw_object, &name).await {
        Ok(()) => {
            if !query_host(&snw_object).await? {
                if assume_sni_available {
                    host_exists = false;
                    if !service.tray_unavailable(Error::NoHost).await {
                        let _ = conn.close().await;
                        return Ok(Either::Left(std::future::ready(())));
                    }
                } else {
                    return Err(Error::NoHost);
                }
            }
        }
        Err(Error::NoWatcher) if assume_sni_available => {
            watcher_exists = false;
            host_exists = false;
            if !service.tray_unavailable(Error::NoWatcher).await {
                let _ = conn.close().await;
                // The error was handled by tray_unavailable, just Ok()
                return Ok(Either::Left(std::future::ready(())));
            }
        }
        Err(e) => return Err(e),
    }

    let service_task = async move {
        loop {
            select! {
                biased;
                Some(event) = name_changed_signal.next() => {
                    let args = event.args().expect("dbus daemon should follow the specification");
                    let was_available = watcher_exists && host_exists;
                    match args.new_owner.as_ref() {
                        Some(_new_owner) => {
                            match register_item(&snw_object, &name).await {
                                Ok(()) => {
                                    watcher_exists = true;
                                    match query_host(&snw_object).await {
                                        Ok(true) => {
                                            host_exists = true;
                                            if !was_available {
                                                service.tray_available().await;
                                            }
                                        }
                                        Ok(false) => {
                                            host_exists = false;
                                            if !service.tray_unavailable(Error::NoHost).await {
                                                let _ = conn.close().await;
                                                break;
                                            }
                                        }
                                        Err(reason) => {
                                            host_exists = false;
                                            if !service.tray_unavailable(reason).await {
                                                let _ = conn.close().await;
                                                break;
                                            }
                                        }
                                    }
                                }
                                Err(reason) => {
                                    watcher_exists = false;
                                    host_exists = false;
                                    if !service.tray_unavailable(reason).await {
                                        let _ = conn.close().await;
                                        break;
                                    }
                                }
                            }
                        }
                        None => {
                            watcher_exists = false;
                            host_exists = false;
                            if !service.tray_unavailable(Error::NoWatcher).await {
                                let _ = conn.close().await;
                                break;
                            }
                        }
                    }
                }
                Some(()) = host_signals.next() => {
                    if !watcher_exists {
                        continue;
                    }

                    // Host signals are only a wake-up. Queued registered/unregistered
                    // messages may be stale after watcher state changes, so re-query the
                    // current host availability instead of inferring it from signal kind
                    // or order.
                    match query_host(&snw_object).await {
                        Ok(true) if !host_exists => {
                            host_exists = true;
                            service.tray_available().await;
                        }
                        Ok(false) if host_exists => {
                            host_exists = false;
                            if !service.tray_unavailable(Error::NoHost).await {
                                let _ = conn.close().await;
                                break;
                            }
                        }
                        Err(reason) => {
                            host_exists = false;
                            if !service.tray_unavailable(reason).await {
                                let _ = conn.close().await;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                Some(msg) = handle_rx.recv() => {
                    match msg {
                        HandleRequest::Update(signal) => {
                            service
                                .lock_state(async |state| {
                                    let _ = state.update(&conn).await;
                                })
                                .await;
                            let _ = signal.send(());
                        }
                        HandleRequest::Shutdown(signal) => {
                            let _ = conn.close().await;
                            let _ = signal.send(());
                            break;
                        }
                    }
                }
                else => {
                    break;
                }
            }
        }
    };
    Ok(Either::Right(service_task))
}

pub(crate) struct State<T> {
    pub tray: T,
    menu: FxHashMap<i32, MenuItemEntry<T>>,
    next_item_id: i32,
    prop_monitor: PropertiesMonitor,
    pub revision: u32,
    /// Workaround for libdbusmenu-qt and libdbusmenu-lxqt dropping the first
    /// `LayoutUpdated` of a submenu. It is only enabled after observing the
    /// importer's initial `GetLayout(0, 1)` request, so other hosts are not
    /// affected.
    /// https://github.com/lxqt/libdbusmenu-lxqt/pull/39
    /// https://bugs.kde.org/show_bug.cgi?id=530280
    qt_double_layout_workaround_enabled: bool,
    /// Submenus that have already received an `AboutToShow`.
    qt_seen_about_to_show_ids: FxHashSet<i32>,
    /// Submenus whose next `LayoutUpdated` must be sent twice.
    pending_qt_double_layout_ids: FxHashSet<i32>,
    /// Workaround for libdbusmenu-glib/libdbusmenu-gtk assuming that replies to
    /// concurrent `GetGroupProperties` calls arrive in request order. D-Bus does
    /// not guarantee this; if a child's reply is arrived before its parent's,
    /// the child may be dropped.
    /// Enabled after observing libdbusmenu's initial
    /// `GetLayout(0, -1, <fixed property list>)` request.
    gtk_item_rebuild_workaround_enabled: bool,
    /// Submenus whose direct children have not yet been rebuilt by the GTK
    /// reply-order workaround.
    pending_gtk_submenu_ids: FxHashSet<i32>,
}

struct MenuItemEntry<T> {
    item: menu::RawMenuItem<T>,
    /// Child ids in display order.
    children: Vec<i32>,
}

fn gtk_rebuild_child_ids<T>(menu: &FxHashMap<i32, MenuItemEntry<T>>, id: i32) -> Vec<i32> {
    let mut ids = menu
        .get(&id)
        .map(|entry| entry.children.clone())
        .unwrap_or_default();
    ids.sort_unstable();
    ids
}

pub(crate) struct Service<T> {
    pub state: Arc<Mutex<State<T>>>,
    pub context: Context,
}

impl<T> Clone for Service<T> {
    fn clone(&self) -> Self {
        Service {
            state: self.state.clone(),
            context: self.context.clone(),
        }
    }
}

impl<T: Tray> Service<T> {
    pub fn new(tray: T, xdg_token_timeout: std::time::Duration) -> Self {
        let flat_menu = menu::menu_flatten(T::menu(&tray));
        let mut ids = Vec::with_capacity(flat_menu.len());
        let mut next_item_id: i32 = 1;
        for index in 0..flat_menu.len() {
            let id = if index == 0 {
                // The root item always has id 0.
                0
            } else {
                let id = next_item_id;
                next_item_id = next_item_id.checked_add(1).expect("id overflow");
                id
            };
            ids.push(id);
        }

        let mut menu = FxHashMap::with_capacity_and_hasher(flat_menu.len(), Default::default());
        for (index, (item, children)) in flat_menu.into_iter().enumerate() {
            menu.insert(
                ids[index],
                MenuItemEntry {
                    item,
                    children: children.into_iter().map(|child| ids[child]).collect(),
                },
            );
        }

        let prop_monitor = PropertiesMonitor::new(&tray);
        Service {
            state: Arc::new(Mutex::new(State {
                tray,
                menu,
                next_item_id,
                prop_monitor,
                revision: 0,
                qt_double_layout_workaround_enabled: false,
                qt_seen_about_to_show_ids: FxHashSet::default(),
                pending_qt_double_layout_ids: FxHashSet::default(),
                gtk_item_rebuild_workaround_enabled: false,
                pending_gtk_submenu_ids: FxHashSet::default(),
            })),
            context: Context::new(xdg_token_timeout),
        }
    }

    pub async fn lock_state<F, R>(&self, f: F) -> R
    where
        F: AsyncFnOnce(&mut State<T>) -> R,
    {
        let mut state = self.state.lock().await;
        crate::IN_CALLBACK.scope(true, f(&mut state)).await
    }

    async fn tray_unavailable(&self, reason: Error) -> bool {
        self.lock_state(async |state| state.tray.tray_unavailable(reason))
            .await
    }

    async fn tray_available(&self) {
        self.lock_state(async |state| state.tray.tray_available())
            .await
    }
}

impl<T: Tray> State<T> {
    async fn update_properties(&mut self, conn: &Connection) -> zbus::Result<()> {
        let sni_emitter = SignalEmitter::new(conn, SNI_PATH)?;
        let menu_obj = conn
            .object_server()
            .interface::<_, DbusMenu<T>>(MENU_PATH)
            .await?;

        let mut sni_changed: HashMap<&str, Variant> = HashMap::new();
        let mut menu_changed: HashMap<&str, Variant> = HashMap::new();

        if self.text_direction_changed() {
            menu_changed.insert("TextDirection", self.get_text_direction().into());
        }

        if self.status_changed() {
            StatusNotifierItem::<T>::new_status(&sni_emitter, &self.get_status().to_string())
                .await?;
            menu_changed.insert("Status", self.get_status().to_menu_status().into());
        }

        if self.icon_theme_path_changed() {
            let icon_theme_path = self.get_icon_theme_path();
            // `NewIconThemePath` is a non-standard Ayatana extension to the KDE
            // StatusNotifierItem spec. Emit it on a best-effort for hosts that
            // support it. `PropertiesChanged` covers the rest.
            StatusNotifierItem::<T>::new_icon_theme_path(&sni_emitter, &icon_theme_path).await?;
            sni_changed.insert("IconThemePath", icon_theme_path.clone().into());
            menu_changed.insert("IconThemePath", vec![icon_theme_path].into());
        }

        if self.category_changed() {
            sni_changed.insert("Category", self.get_category().into());
        }

        if self.window_id_changed() {
            sni_changed.insert("WindowId", self.get_window_id().into());
        }

        // TODO: assert the id is consistent

        if self.title_changed() {
            StatusNotifierItem::<T>::new_title(&sni_emitter).await?;
        }
        #[cfg(feature = "ayatana")]
        if self.icon_accessible_desc_changed() {
            sni_changed.insert("IconAccessibleDesc", self.get_icon_accessible_desc().into());
        }
        #[cfg(feature = "ayatana")]
        if self.attention_accessible_desc_changed() {
            sni_changed.insert(
                "AttentionAccessibleDesc",
                self.get_attention_accessible_desc().into(),
            );
        }
        #[cfg(feature = "ayatana")]
        {
            let label_changed = self.x_ayatana_label_changed();
            let guide_changed = self.x_ayatana_label_guide_changed();
            if label_changed || guide_changed {
                let label = self.get_x_ayatana_label();
                let guide = self.get_x_ayatana_label_guide();
                // `XAyatanaNew*` signals require an
                // `/org/ayatana/NotificationItem/*` path, so they are filtered
                // out on snap; emitting them here is only best-effort.
                // snapd >= 2.78 supports `PropertiesChanged` for this item
                // path, which is enough for us.
                // https://github.com/canonical/snapd/blob/0cc7bc56cf8ad82387c98fad5c2b6bd1d063d8ea/interfaces/builtin/unity7.go#L507-L512
                // https://github.com/canonical/snapd/commit/0cc7bc56cf8ad82387c98fad5c2b6bd1d063d8ea
                StatusNotifierItem::<T>::x_ayatana_new_label(&sni_emitter, &label, &guide).await?;
                if label_changed {
                    sni_changed.insert("XAyatanaLabel", label.into());
                }
                if guide_changed {
                    sni_changed.insert("XAyatanaLabelGuide", guide.into());
                }
            }
        }
        #[cfg(feature = "ayatana")]
        if self.x_ayatana_ordering_index_changed() {
            sni_changed.insert(
                "XAyatanaOrderingIndex",
                self.get_x_ayatana_ordering_index().into(),
            );
        }
        if self.icon_name_changed() || self.icon_pixmap_changed() {
            StatusNotifierItem::<T>::new_icon(&sni_emitter).await?;
        }
        if self.overlay_icon_name_changed() || self.overlay_icon_pixmap_changed() {
            StatusNotifierItem::<T>::new_overlay_icon(&sni_emitter).await?;
        }
        if self.attention_icon_name_changed()
            || self.attention_icon_pixmap_changed()
            || self.attention_movie_name_changed()
        {
            StatusNotifierItem::<T>::new_attention_icon(&sni_emitter).await?;
        }
        if self.tool_tip_changed() {
            StatusNotifierItem::<T>::new_tool_tip(&sni_emitter).await?;
        }

        if !sni_changed.is_empty() {
            zbus::fdo::Properties::properties_changed(
                &sni_emitter,
                SNI_INTERFACE,
                sni_changed,
                Cow::Borrowed(&[]),
            )
            .await?;
        }
        if !menu_changed.is_empty() {
            zbus::fdo::Properties::properties_changed(
                menu_obj.signal_emitter(),
                MENU_INTERFACE,
                menu_changed,
                Cow::Borrowed(&[]),
            )
            .await?;
        }

        Ok(())
    }

    async fn update_menu(&mut self, conn: &Connection, emit_signals: bool) -> zbus::Result<bool> {
        let new_menu = menu::menu_flatten(self.tray.menu());
        let mut next_item_id = self.next_item_id;
        let diff = diff_menu(&self.menu, new_menu, &mut next_item_id);
        self.next_item_id = next_item_id;

        let layout_updated = !diff.changed_parents.is_empty();
        let prop_updated = !diff.updated_props.is_empty() || !diff.removed_props.is_empty();

        if layout_updated {
            self.revision = self.revision.wrapping_add(1);
            if self.gtk_item_rebuild_workaround_enabled {
                self.pending_gtk_submenu_ids
                    .retain(|id| diff.menu.contains_key(id));
                for (&id, entry) in &diff.menu {
                    if id != 0 && entry.item.is_submenu() && !self.menu.contains_key(&id) {
                        self.pending_gtk_submenu_ids.insert(id);
                    }
                }
            }
        }

        if emit_signals && (layout_updated || prop_updated) {
            let menu_obj = conn
                .object_server()
                .interface::<_, DbusMenu<T>>(MENU_PATH)
                .await?;
            if prop_updated {
                DbusMenu::<T>::items_properties_updated(
                    menu_obj.signal_emitter(),
                    diff.updated_props,
                    diff.removed_props,
                )
                .await?;
            }
            if layout_updated {
                for &parent in &diff.changed_parents {
                    // libdbusmenu-qt and libdbusmenu-lxqt remember the id of
                    // a submenu refreshed by `AboutToShow` and ignore the
                    // next `LayoutUpdated` for it. The first signal consumes
                    // that stale id, the second one delivers the update.
                    // https://github.com/lxqt/libdbusmenu-lxqt/pull/39
                    // https://bugs.kde.org/show_bug.cgi?id=530280
                    let double = self.qt_double_layout_workaround_enabled
                        && self.pending_qt_double_layout_ids.remove(&parent);
                    let count = if double { 2 } else { 1 };
                    for _ in 0..count {
                        DbusMenu::<T>::layout_updated(
                            menu_obj.signal_emitter(),
                            self.revision,
                            parent,
                        )
                        .await?;
                    }
                }
            }
        }

        // Always replace the cached menu: `on_clicked` closures may change
        // even when nothing observable changed.
        self.menu = diff.menu;
        Ok(layout_updated || prop_updated)
    }

    async fn update(&mut self, conn: &Connection) -> zbus::Result<()> {
        self.update_properties(&conn).await?;
        self.update_menu(&conn, true).await?;
        Ok(())
    }
}

struct MenuDiff<T> {
    menu: FxHashMap<i32, MenuItemEntry<T>>,
    changed_parents: Vec<i32>,
    updated_props: Vec<(i32, FxHashMap<menu::MenuProperty, OwnedVariant>)>,
    removed_props: Vec<(i32, menu::PropertySet)>,
}

/// Build the next menu while keeping the ids of unchanged items.
///
/// `new_flat` is the temporary flatten output, its child values are indices
/// into `new_flat` and are only used during this function.
fn diff_menu<T>(
    old: &FxHashMap<i32, MenuItemEntry<T>>,
    new_flat: Vec<(menu::RawMenuItem<T>, Vec<usize>)>,
    next_item_id: &mut i32,
) -> MenuDiff<T> {
    assert!(
        !new_flat.is_empty(),
        "flattened menu should have a root item"
    );

    let mut ids = vec![0; new_flat.len()];
    let mut changed_parents = Vec::new();
    let mut updated_props = Vec::new();
    let mut removed_props = Vec::new();

    // The root item always has id 0.
    let mut stack = vec![(Some(0i32), 0usize)];
    while let Some((old_id, new_index)) = stack.pop() {
        let old_entry = old_id.and_then(|id| old.get(&id));
        let new_children = &new_flat[new_index].1;

        let matches = match old_entry {
            Some(old_entry) => {
                if let Some((updated, removed)) = old_entry.item.diff(&new_flat[new_index].0) {
                    if !updated.is_empty() {
                        updated_props.push((old_id.expect("old entry has an id"), updated));
                    }
                    if !removed.is_empty() {
                        removed_props.push((old_id.expect("old entry has an id"), removed));
                    }
                }
                match_children(old, &old_entry.children, &new_flat, new_children)
            }
            None => vec![None; new_children.len()],
        };

        let mut new_child_ids = Vec::with_capacity(new_children.len());
        for (position, &new_child) in new_children.iter().enumerate() {
            let id = match matches[position] {
                Some(old_child_id) => old_child_id,
                None => {
                    let id = *next_item_id;
                    *next_item_id = next_item_id.checked_add(1).expect("id overflow");
                    id
                }
            };
            ids[new_child] = id;
            new_child_ids.push(id);
        }

        if let Some(old_entry) = old_entry
            && old_entry.children != new_child_ids
        {
            changed_parents.push(old_id.expect("old entry has an id"));
        }

        for (position, &new_child) in new_children.iter().enumerate() {
            stack.push((matches[position], new_child));
        }
    }

    let mut menu = FxHashMap::with_capacity_and_hasher(new_flat.len(), Default::default());
    for (index, (item, children)) in new_flat.into_iter().enumerate() {
        menu.insert(
            ids[index],
            MenuItemEntry {
                item,
                children: children.into_iter().map(|child| ids[child]).collect(),
            },
        );
    }

    changed_parents.sort_unstable();
    updated_props.sort_unstable_by_key(|(id, _)| *id);
    removed_props.sort_unstable_by_key(|(id, _)| *id);

    MenuDiff {
        menu,
        changed_parents,
        updated_props,
        removed_props,
    }
}

/// Align the children of one parent. Returns, for every new child, the id of
/// the old child it reuses.
///
/// Ids are kept while the level's layout is unchanged to reduce LayoutUpdated
/// Once the layout changed, an id is only reused for the same item
fn match_children<T>(
    old: &FxHashMap<i32, MenuItemEntry<T>>,
    old_children: &[i32],
    new_flat: &[(menu::RawMenuItem<T>, Vec<usize>)],
    new_children: &[usize],
) -> Vec<Option<i32>> {
    let new_item = |position: usize| &new_flat[new_children[position]].0;

    // Fast path: nothing moved, was added or was removed
    if old_children.len() == new_children.len()
        && old_children.iter().enumerate().all(|(position, &id)| {
            old.get(&id)
                .is_some_and(|entry| entry.item.compatible_with(new_item(position)))
        })
    {
        return old_children.iter().copied().map(Some).collect();
    }

    // The layout changed: only the very same item may keep its id
    // Same-level menus are small, so a linear search is enough
    let mut used = vec![false; old_children.len()];
    (0..new_children.len())
        .map(|position| {
            let item = new_item(position);
            let (index, id) = old_children
                .iter()
                .copied()
                .enumerate()
                .find(|(index, id)| {
                    !used[*index] && old.get(id).is_some_and(|entry| entry.item.same_item(item))
                })?;
            used[index] = true;
            Some(id)
        })
        .collect()
}

fn single_thread_runtime() -> bool {
    // User can enable zbus's `tokio` feature without enabling
    // ksni's own `tokio` feature:
    //
    //   app using tokio
    //   ├── ksni (default-features = false, features = ["zruntime"])
    //   └── zbus (features = ["tokio"])
    //
    // Cargo resolves that to:
    //
    //   zbus: default-rt + tokio
    //   ksni: zruntime
    //
    // zbus may then run on Tokio while `#[cfg(feature = "tokio")]` is false
    // here.
    #[cfg(feature = "tokio")]
    if let Ok(handle) = tokio::runtime::Handle::try_current()
        && handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread
    {
        return true;
    }

    // zbus dispatches methods on the connection's runtime, so `SharedRuntime::running()`
    // identifies a zruntime connection.
    #[cfg(feature = "zruntime")]
    if zruntime::SharedRuntime::running().is_some() {
        return true;
    }

    false
}

// dbus methods
impl<T: Tray> State<T> {
    pub(crate) fn enable_workarounds(
        &mut self,
        parent_id: i32,
        recursion_depth: i32,
        property_filter: &menu::PropertyFilter,
    ) {
        // libdbusmenu-qt and libdbusmenu-lxqt initially call `GetLayout(0, 1)`.
        // Enable the double-layout workaround only after observing that request.
        // https://github.com/lxqt/libdbusmenu-lxqt/pull/39
        // https://bugs.kde.org/show_bug.cgi?id=530280
        if parent_id == 0 && recursion_depth == 1 {
            self.qt_double_layout_workaround_enabled = true;
            return;
        }

        // libdbusmenu-glib/libdbusmenu-gtk always starts with a
        // GetLayout(parentId = 0, recursionDepth = -1,
        //           propertyNames = ["type", "label", "visible", "enabled",
        //                            "children-display", "accessible-desc"])
        // Use that request to detect it
        // https://github.com/iovxw/ksni/issues/65
        let expected = menu::PropertySet::empty()
            + menu::MenuProperty::Type
            + menu::MenuProperty::Label
            + menu::MenuProperty::Visible
            + menu::MenuProperty::Enabled
            + menu::MenuProperty::ChildrenDisplay
            + menu::MenuProperty::AccessibleDesc;

        if parent_id == 0
            && recursion_depth == -1
            && property_filter.unknown.is_empty()
            && property_filter.valid == expected
            && !single_thread_runtime()
            && !self.gtk_item_rebuild_workaround_enabled
        {
            self.gtk_item_rebuild_workaround_enabled = true;
            self.pending_gtk_submenu_ids.extend(
                self.menu
                    .iter()
                    .filter(|&(&id, ref entry)| id != 0 && entry.item.is_submenu())
                    .map(|(&id, _)| id),
            );
            return;
        }
    }

    /// Build a menu tree from flattened menu
    /// Return None if parent_id not found
    pub fn build_layout(
        &self,
        parent_id: i32,
        recursion_depth: Option<usize>,
        property_filter: &menu::PropertyFilter,
    ) -> Option<Layout> {
        if !self.menu.contains_key(&parent_id) {
            return None;
        }

        let mut stack = vec![(parent_id, 0, false)];
        let mut pending_children: Vec<Variant<'static>> = Vec::new();

        while let Some((id, depth, all_childs_processed)) = stack.pop() {
            let entry = self
                .menu
                .get(&id)
                .expect("queued item should exist in the menu");

            let reach_limit = recursion_depth.is_some_and(|limit| depth >= limit);

            if all_childs_processed {
                let child_count = if reach_limit { 0 } else { entry.children.len() };
                let children = pending_children.split_off(pending_children.len() - child_count);

                let layout = Layout {
                    id,
                    properties: entry.item.to_dbus_map(property_filter),
                    children,
                };

                if id == parent_id {
                    // DONE
                    return Some(layout);
                }

                pending_children.push(layout.into());
            } else {
                stack.push((id, depth, true));

                if !reach_limit {
                    stack.extend(
                        entry
                            .children
                            .iter()
                            .rev() // because pop
                            .map(|&child_id| (child_id, depth + 1, false)),
                    );
                }
            }
        }

        unreachable!("the root item should be processed at the end of loop");
    }

    pub fn get_all_item(
        &self,
        property_filter: &menu::PropertyFilter,
    ) -> Vec<(i32, FxHashMap<menu::MenuProperty, OwnedVariant>)> {
        let mut items: Vec<_> = self
            .menu
            .iter()
            .map(|(&id, entry)| (id, entry.item.to_dbus_map(property_filter)))
            .collect();
        items.sort_unstable_by_key(|(id, _)| *id);
        items
    }

    pub fn get_menu_item(
        &self,
        id: i32,
        property_filter: &menu::PropertyFilter,
    ) -> Option<FxHashMap<menu::MenuProperty, OwnedVariant>> {
        self.menu
            .get(&id)
            .map(|entry| entry.item.to_dbus_map(property_filter))
    }

    /// Return `false` if item not found
    #[allow(clippy::too_many_arguments)]
    pub async fn event(
        &mut self,
        conn: &Connection,
        do_update: bool,
        id: i32,
        event_id: &str,
        _data: OwnedVariant,
        _timestamp: u32,
        token: Option<String>,
    ) -> zbus::fdo::Result<bool> {
        let Some(entry) = self.menu.get(&id) else {
            return Ok(false);
        };
        match event_id {
            "clicked" if id == 0 => {
                return Err(zbus::fdo::Error::InvalidArgs(
                    "root menu item is not clickable".to_string(),
                ));
            }
            "clicked" => {
                if crate::menu::run_hook(|| (entry.item.on_clicked)(&mut self.tray, token))
                    && do_update
                {
                    self.update(conn).await?;
                }
            }
            "opened" => {
                let changed = if id == 0 {
                    crate::run_hook::<crate::tray_hook::MenuOpen>(|| self.tray.menu_open())
                } else {
                    crate::menu::run_hook(|| (entry.item.on_opened)(&mut self.tray))
                };
                if changed && do_update {
                    self.update(conn).await?;
                }
            }
            "closed" => {
                let changed = if id == 0 {
                    crate::run_hook::<crate::tray_hook::MenuClose>(|| self.tray.menu_close())
                } else {
                    crate::menu::run_hook(|| (entry.item.on_closed)(&mut self.tray))
                };
                if changed && do_update {
                    self.update(conn).await?;
                }
            }
            _ => (),
        }
        Ok(true)
    }

    pub async fn event_group<I>(
        &mut self,
        conn: &Connection,
        events: I,
        tokens: Vec<String>,
    ) -> zbus::fdo::Result<Vec<i32>>
    where
        I: IntoIterator<Item = (i32, String)>,
    {
        let mut not_found_ids = Vec::new();
        let mut changed = false;
        let mut tokens = tokens.into_iter();

        for (id, event) in events {
            let Some(entry) = self.menu.get(&id) else {
                not_found_ids.push(id);
                continue;
            };

            match event.as_str() {
                "clicked" => {
                    changed |= crate::menu::run_hook(|| {
                        (entry.item.on_clicked)(&mut self.tray, tokens.next())
                    });
                }
                "opened" => {
                    changed |= if id == 0 {
                        crate::run_hook::<crate::tray_hook::MenuOpen>(|| self.tray.menu_open())
                    } else {
                        crate::menu::run_hook(|| (entry.item.on_opened)(&mut self.tray))
                    };
                }
                "closed" => {
                    changed |= if id == 0 {
                        crate::run_hook::<crate::tray_hook::MenuClose>(|| self.tray.menu_close())
                    } else {
                        crate::menu::run_hook(|| (entry.item.on_closed)(&mut self.tray))
                    };
                }
                _ => {}
            }
        }

        if changed {
            self.update(conn).await?;
        }

        Ok(not_found_ids)
    }

    /// Make libdbusmenu-glib recreate the direct children of a submenu while
    /// keeping their ids. Changing the cached `type` to a temporary sentinel
    /// makes the client's layout recycling check fail, so it realizes the items
    /// again in the already built submenu.
    ///
    /// https://github.com/iovxw/ksni/issues/65
    async fn rebuild_gtk_items(&mut self, conn: &Connection, id: i32) -> zbus::Result<()> {
        let updated_ids = gtk_rebuild_child_ids(&self.menu, id);
        if updated_ids.is_empty() {
            return Ok(());
        }

        let mut props = FxHashMap::default();
        props.insert(
            menu::MenuProperty::Type,
            OwnedVariant::from(zbus::Str::from_static("x-ksni-rebuild")),
        );
        let updated_props = updated_ids
            .into_iter()
            .map(|id| (id, props.clone()))
            .collect();

        let menu_obj = conn
            .object_server()
            .interface::<_, DbusMenu<T>>(MENU_PATH)
            .await?;
        DbusMenu::<T>::items_properties_updated(
            menu_obj.signal_emitter(),
            updated_props,
            Vec::new(),
        )
        .await?;
        self.revision = self.revision.wrapping_add(1);
        DbusMenu::<T>::layout_updated(menu_obj.signal_emitter(), self.revision, 0).await?;
        Ok(())
    }

    /// Return `false` if item not found
    pub async fn run_about2show_hook(
        &mut self,
        conn: &Connection,
        id: i32,
    ) -> zbus::fdo::Result<bool> {
        if id == 0 {
            if crate::run_hook::<crate::tray_hook::MenuAboutToShow>(|| {
                self.tray.menu_about_to_show()
            }) {
                self.update_properties(conn).await?;
                self.update_menu(conn, true).await?;
            }
        } else {
            let Some(entry) = self.menu.get(&id) else {
                return Ok(false);
            };
            if crate::menu::run_hook(|| (entry.item.on_about_to_show)(&mut self.tray)) {
                self.update_properties(conn).await?;
                self.update_menu(conn, true).await?;
            }
            if self.qt_double_layout_workaround_enabled {
                // libdbusmenu-qt and libdbusmenu-lxqt re-add the id after
                // every `AboutToShow` while their local submenu is empty, so
                // an empty submenu has to keep the next update doubled until
                // it becomes non-empty.
                // https://github.com/lxqt/libdbusmenu-lxqt/pull/39
                // https://bugs.kde.org/show_bug.cgi?id=530280
                let is_empty = self
                    .menu
                    .get(&id)
                    .is_some_and(|entry| entry.children.is_empty());
                let is_first = self.qt_seen_about_to_show_ids.insert(id);
                if is_empty || is_first {
                    self.pending_qt_double_layout_ids.insert(id);
                }
            }
            // only submenu need this workaround
            if self.gtk_item_rebuild_workaround_enabled
                && self.pending_gtk_submenu_ids.contains(&id)
            {
                self.rebuild_gtk_items(conn, id).await?;
                self.pending_gtk_submenu_ids.remove(&id);
            }
        }
        Ok(true)
    }

    pub async fn call_activate(
        &mut self,
        conn: &Connection,
        x: i32,
        y: i32,
        token: Option<String>,
    ) {
        if crate::run_hook::<crate::tray_hook::Activate>(|| self.tray.activate(x, y, token)) {
            let _ = self.update(conn).await;
        }
    }

    pub async fn call_secondary_activate(
        &mut self,
        conn: &Connection,
        x: i32,
        y: i32,
        token: Option<String>,
    ) {
        if crate::run_hook::<crate::tray_hook::SecondaryActivate>(|| {
            self.tray.secondary_activate(x, y, token)
        }) {
            let _ = self.update(conn).await;
        }
    }

    pub async fn call_scroll(
        &mut self,
        conn: &Connection,
        delta: i32,
        orientation: crate::Orientation,
        token: Option<String>,
    ) {
        if crate::run_hook::<crate::tray_hook::Scroll>(|| {
            self.tray.scroll(delta, orientation, token)
        }) {
            let _ = self.update(conn).await;
        }
    }
}

macro_rules! def_properties_monitor {
    (
        raw {
            $( $(#[$raw_meta:meta])* $raw_name:ident : $raw_type:path ),+ $(,)?
        }
        hash {
            $( $(#[$hash_meta:meta])* $hash_name:ident : $hash_type:path ),+ $(,)?
        }
    ) => {
        struct PropertiesMonitor {
            $(
                $(#[$raw_meta])*
                $raw_name: $raw_type,
            )*
            $(
                $(#[$hash_meta])*
                $hash_name: u64,
            )*
        }

        impl PropertiesMonitor {
            fn new<T: Tray>(tray: &T) -> Self {
                Self {
                    $(
                        $(#[$raw_meta])*
                        $raw_name: tray.$raw_name(),
                    )*
                    $(
                        $(#[$hash_meta])*
                        $hash_name: hash_of(tray.$hash_name()),
                    )*
                }
            }
        }
        impl<T: Tray> State<T> {
            paste! {
                $(
                    $(#[$raw_meta])*
                    /// Generated by def_properties_monitor
                    fn [<$raw_name _changed>](&mut self) -> bool {
                        let old = std::mem::replace(
                            &mut self.prop_monitor.$raw_name,
                            self.tray.$raw_name(),
                        );
                        old != self.prop_monitor.$raw_name
                    }
                    $(#[$raw_meta])*
                    /// Generated by def_properties_monitor
                    pub fn [<get_ $raw_name>](&self) -> $raw_type {
                        self.tray.$raw_name()
                    }
                )*
                $(
                    $(#[$hash_meta])*
                    /// Generated by def_properties_monitor
                    fn [<$hash_name _changed>](&mut self) -> bool {
                        let new = hash_of(self.tray.$hash_name());
                        let old = std::mem::replace(&mut self.prop_monitor.$hash_name, new);
                        new != old
                    }
                    $(#[$hash_meta])*
                    /// Generated by def_properties_monitor
                    pub fn [<get_ $hash_name>](&self) -> $hash_type {
                        self.tray.$hash_name()
                    }
                )*
            }
        }
    }
}

// dbus properties monitor
def_properties_monitor! {
    raw {
        category: crate::Category,
        title: String,
        #[cfg(feature = "ayatana")]
        icon_accessible_desc: String,
        #[cfg(feature = "ayatana")]
        attention_accessible_desc: String,
        #[cfg(feature = "ayatana")]
        x_ayatana_label: String,
        #[cfg(feature = "ayatana")]
        x_ayatana_label_guide: String,
        #[cfg(feature = "ayatana")]
        x_ayatana_ordering_index: u32,
        status: crate::Status,
        window_id: i32,
        icon_theme_path: String,
        icon_name: String,
        overlay_icon_name: String,
        attention_icon_name: String,
        attention_movie_name: String,
        text_direction: crate::TextDirection
    }
    hash {
        icon_pixmap: Vec<crate::Icon>,
        overlay_icon_pixmap: Vec<crate::Icon>,
        attention_icon_pixmap: Vec<crate::Icon>,
        tool_tip: crate::ToolTip
    }
}

impl<T: Tray> State<T> {
    // skip PropertiesMonitor,
    // id is a const property in T lifetime
    pub fn get_id(&self) -> String {
        self.tray.id()
    }
}

fn hash_of<T: Hash>(v: T) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    let mut hasher = DefaultHasher::new();
    v.hash(&mut hasher);
    hasher.finish()
}

#[cfg(all(test, any(feature = "tokio", feature = "zruntime")))]
mod tests {
    use std::sync::Arc;

    use super::{Service, State};
    use crate::Tray;
    #[cfg(feature = "zruntime")]
    use crate::compat::zruntime_test;
    use crate::menu::{MenuProperty, PropertyFilter, StandardItem};
    #[cfg(feature = "zruntime")]
    use macro_rules_attribute::apply;
    use zbus::OwnedVariant;

    #[derive(Clone, Default)]
    struct TestTray;

    impl Tray for TestTray {
        fn id(&self) -> String {
            "test-tray".into()
        }

        fn menu(&self) -> Vec<crate::MenuItem<Self>> {
            vec![
                crate::menu::Submenu {
                    label: "root-submenu".into(),
                    submenu: vec![
                        crate::menu::Submenu {
                            label: "nested-submenu".into(),
                            submenu: vec![
                                StandardItem {
                                    label: "deep-item".into(),
                                    ..Default::default()
                                }
                                .into(),
                            ],
                            ..Default::default()
                        }
                        .into(),
                        StandardItem {
                            label: "nested-item".into(),
                            ..Default::default()
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "item".into(),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    #[cfg(all(feature = "tokio", not(feature = "zruntime")))]
    fn blocking_lock_service<'a, T>(
        service: &'a Arc<crate::compat::Mutex<State<T>>>,
    ) -> tokio::sync::MutexGuard<'a, State<T>> {
        service.blocking_lock()
    }

    #[cfg(all(feature = "zruntime", not(feature = "tokio")))]
    fn blocking_lock_service<'a, T>(
        service: &'a Arc<crate::compat::Mutex<State<T>>>,
    ) -> zruntime::sync::lock::MutexGuard<'a, State<T>> {
        zruntime::block_on(service.lock())
    }

    #[cfg(all(feature = "tokio", feature = "zruntime"))]
    fn blocking_lock_service<'a, T>(
        service: &'a Arc<crate::compat::Mutex<State<T>>>,
    ) -> crate::compat::MutexGuard<'a, State<T>> {
        zruntime::block_on(service.lock())
    }

    fn layout_children(
        layout: &crate::dbus_interface::Layout,
    ) -> Vec<crate::dbus_interface::Layout> {
        layout
            .children
            .iter()
            .cloned()
            .map(|value| value.try_into().unwrap())
            .collect()
    }

    macro_rules! repetition_utils {
        (@count $($tokens:tt),*) => {{
            [$(repetition_utils!(@replace $tokens => ())),*].len()
        }};

        (@replace $x:tt => $y:tt) => { $y }
    }

    macro_rules! properties {
        () => {{ rustc_hash::FxHashMap::default() }};

        ( $( $key:expr => $value:expr ),* $(,)? ) => {{
            let mut map = rustc_hash::FxHashMap::with_capacity_and_hasher(
                const { repetition_utils!(@count $($key),*) },
                Default::default()
            );
            $(
                let value = zbus::Variant::from($value).try_into_owned().unwrap();
                map.insert($key.into(), value);
            )*
            map
        }}
    }

    fn find_layout_by_label(
        layout: &crate::dbus_interface::Layout,
        label: &str,
    ) -> Option<crate::dbus_interface::Layout> {
        if layout
            .properties
            .get(&MenuProperty::Label)
            .and_then(|value| value.clone().try_into().ok())
            == Some(label.to_string())
        {
            return Some(crate::dbus_interface::Layout {
                id: layout.id,
                properties: layout.properties.clone(),
                children: layout.children.clone(),
            });
        }

        for child in layout_children(layout) {
            if let Some(found) = find_layout_by_label(&child, label) {
                return Some(found);
            }
        }

        None
    }

    #[test]
    fn menu_ids_start_at_zero_and_are_contiguous() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);
        let len = service.menu.len() as i32;

        assert!(service.menu.contains_key(&0), "the root item uses id 0");
        for id in 0..len {
            assert!(service.menu.contains_key(&id), "missing id {id}");
        }
        assert_eq!(service.next_item_id, len);

        assert!(
            service
                .get_menu_item(-1, &PropertyFilter::default())
                .is_none()
        );
        assert!(
            service
                .get_menu_item(len, &PropertyFilter::default())
                .is_none()
        );
    }

    #[test]
    fn gtk_workaround_requires_initial_layout_property_set() {
        const PROPS: [&str; 6] = [
            "type",
            "label",
            "visible",
            "enabled",
            "children-display",
            "accessible-desc",
        ];
        let valid = || PropertyFilter::from_names(PROPS);
        let mut extra = PROPS.map(str::to_owned).to_vec();
        extra.push("icon-name".into());
        let mut unknown = extra.clone();
        unknown.push("unknown-property".into());
        let mut missing = PROPS.map(str::to_owned).to_vec();
        missing.pop();
        let invalid_cases = [
            (1, -1, valid()),
            (0, 0, valid()),
            (0, -2, valid()),
            (0, -1, PropertyFilter::from_names(&extra)),
            (0, -1, PropertyFilter::from_names(&unknown)),
            (0, -1, PropertyFilter::from_names(&missing)),
            (0, -1, PropertyFilter::default()),
        ];

        for (parent_id, recursion_depth, property_filter) in invalid_cases {
            let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
            let mut service = blocking_lock_service(&service);
            service.enable_workarounds(parent_id, recursion_depth, &property_filter);
            assert!(!service.gtk_item_rebuild_workaround_enabled);
            assert!(service.pending_gtk_submenu_ids.is_empty());
        }

        #[cfg(feature = "tokio")]
        {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
                let mut service = service.lock().await;
                service.enable_workarounds(0, -1, &valid());
                assert!(service.gtk_item_rebuild_workaround_enabled);
            });
        }

        #[cfg(not(feature = "tokio"))]
        {
            let runtime = zruntime::SharedRuntime::new().unwrap();
            runtime.block_on(async {
                let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
                let mut service = service.lock().await;
                service.enable_workarounds(0, -1, &valid());
                assert!(!service.gtk_item_rebuild_workaround_enabled);
            });
        }
    }

    #[test]
    fn get_all_item_returns_sorted_real_ids() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let all = service.get_all_item(&PropertyFilter::default());
        let len = service.menu.len();
        assert_eq!(all.len(), len);
        assert_eq!(
            all.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            (0..len as i32).collect::<Vec<_>>()
        );
        for (id, properties) in all {
            assert_eq!(
                properties,
                service
                    .get_menu_item(id, &PropertyFilter::default())
                    .unwrap()
            );
        }
    }

    #[derive(Clone, Default)]
    struct InsertTray {
        insert: bool,
    }

    impl Tray for InsertTray {
        fn id(&self) -> String {
            "insert-tray".into()
        }

        fn menu(&self) -> Vec<crate::MenuItem<Self>> {
            let mut submenu = vec![
                crate::menu::Submenu {
                    label: "nested-submenu".into(),
                    submenu: vec![
                        StandardItem {
                            label: "deep-item".into(),
                            ..Default::default()
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
            ];
            if self.insert {
                submenu.push(
                    StandardItem {
                        label: "inserted-item".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            submenu.push(
                StandardItem {
                    label: "nested-item".into(),
                    ..Default::default()
                }
                .into(),
            );

            vec![
                crate::menu::Submenu {
                    label: "root-submenu".into(),
                    submenu,
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "item".into(),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    #[test]
    fn diff_submenu_insert_only_marks_the_submenu_as_changed() {
        let service = Service::new(InsertTray::default(), crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);
        let old_root_children = service.menu.get(&0).unwrap().children.clone();
        let submenu_id = old_root_children[0];
        let old_submenu_children = service.menu.get(&submenu_id).unwrap().children.clone();

        let new_flat = crate::menu::menu_flatten(InsertTray { insert: true }.menu());
        let mut next_item_id = service.next_item_id;
        let diff = super::diff_menu(&service.menu, new_flat, &mut next_item_id);

        assert_eq!(
            diff.changed_parents,
            vec![submenu_id],
            "only the modified submenu should be announced"
        );
        assert_eq!(diff.menu.get(&0).unwrap().children, old_root_children);

        let new_submenu_children = diff.menu.get(&submenu_id).unwrap().children.clone();
        assert_eq!(new_submenu_children.len(), old_submenu_children.len() + 1);
        assert_eq!(&new_submenu_children[..1], &old_submenu_children[..1]);
        assert_eq!(&new_submenu_children[2..], &old_submenu_children[1..]);

        let inserted_id = new_submenu_children[1];
        assert!(!old_submenu_children.contains(&inserted_id));
        assert_eq!(inserted_id, service.next_item_id, "new items get fresh ids");
        assert_eq!(next_item_id, service.next_item_id + 1);

        for id in &old_root_children {
            assert!(
                diff.menu.contains_key(id),
                "unrelated ids should stay alive"
            );
        }
    }

    #[derive(Clone, Default)]
    struct EmptySubmenuTray {
        filled: bool,
    }

    impl Tray for EmptySubmenuTray {
        fn id(&self) -> String {
            "empty-submenu-tray".into()
        }

        fn menu(&self) -> Vec<crate::MenuItem<Self>> {
            vec![
                crate::menu::Submenu {
                    label: "empty".into(),
                    submenu: if self.filled {
                        vec![
                            StandardItem {
                                label: "first-child".into(),
                                ..Default::default()
                            }
                            .into(),
                        ]
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "other".into(),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    #[test]
    fn diff_empty_submenu_keeps_its_id_when_filled_or_emptied() {
        let service = Service::new(
            EmptySubmenuTray::default(),
            crate::DEFAULT_XDG_TOKEN_TIMEOUT,
        )
        .state;
        let service = blocking_lock_service(&service);
        let root_children = service.menu.get(&0).unwrap().children.clone();
        let submenu_id = root_children[0];
        assert!(service.menu.get(&submenu_id).unwrap().children.is_empty());

        let mut next_item_id = service.next_item_id;
        let filled = super::diff_menu(
            &service.menu,
            crate::menu::menu_flatten(EmptySubmenuTray { filled: true }.menu()),
            &mut next_item_id,
        );
        assert_eq!(filled.changed_parents, vec![submenu_id]);
        assert_eq!(filled.menu.get(&0).unwrap().children, root_children);
        assert!(filled.menu.contains_key(&submenu_id));
        assert_eq!(
            filled.menu.get(&submenu_id).unwrap().children,
            vec![service.next_item_id]
        );
        assert_eq!(next_item_id, service.next_item_id + 1);
        assert!(filled.updated_props.is_empty());

        drop(service);

        let service = Service::new(
            EmptySubmenuTray { filled: true },
            crate::DEFAULT_XDG_TOKEN_TIMEOUT,
        )
        .state;
        let service = blocking_lock_service(&service);
        let submenu_id = service.menu.get(&0).unwrap().children[0];
        let child_id = service.menu.get(&submenu_id).unwrap().children[0];
        let mut next_item_id = service.next_item_id;
        let emptied = super::diff_menu(
            &service.menu,
            crate::menu::menu_flatten(EmptySubmenuTray::default().menu()),
            &mut next_item_id,
        );
        assert_eq!(emptied.changed_parents, vec![submenu_id]);
        assert!(emptied.menu.contains_key(&submenu_id));
        assert!(emptied.menu.get(&submenu_id).unwrap().children.is_empty());
        assert!(!emptied.menu.contains_key(&child_id));
        assert_eq!(next_item_id, service.next_item_id);
        assert!(emptied.updated_props.is_empty());
    }

    #[test]
    fn diff_property_change_does_not_touch_the_layout() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let mut items: Vec<crate::MenuItem<TestTray>> = TestTray.menu();
        if let crate::MenuItem::Standard(item) = &mut items[1] {
            item.label = "renamed".into();
        } else {
            panic!("expected a standard item");
        }

        let new_flat = crate::menu::menu_flatten(items);
        let mut next_item_id = service.next_item_id;
        let diff = super::diff_menu(&service.menu, new_flat, &mut next_item_id);

        assert!(diff.changed_parents.is_empty());
        assert_eq!(diff.updated_props.len(), 1);
        assert_eq!(diff.removed_props.len(), 0);
        assert_eq!(next_item_id, service.next_item_id);
    }

    #[test]
    fn diff_property_change_at_start_keeps_ids() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);
        let old_children = service.menu.get(&0).unwrap().children.clone();

        let mut items: Vec<crate::MenuItem<TestTray>> = TestTray.menu();
        if let crate::MenuItem::Submenu(item) = &mut items[0] {
            item.label = "renamed".into();
        } else {
            panic!("expected a submenu");
        }

        let new_flat = crate::menu::menu_flatten(items);
        let mut next_item_id = service.next_item_id;
        let diff = super::diff_menu(&service.menu, new_flat, &mut next_item_id);

        assert!(diff.changed_parents.is_empty());
        assert_eq!(diff.updated_props.len(), 1);
        assert!(diff.removed_props.is_empty());
        assert_eq!(diff.menu.get(&0).unwrap().children, old_children);
        assert_eq!(next_item_id, service.next_item_id);
    }

    #[test]
    fn diff_all_labels_changed_keeps_ids_positionally() {
        #[derive(Clone)]
        struct FlatTray {
            labels: Vec<&'static str>,
        }

        impl Tray for FlatTray {
            fn id(&self) -> String {
                "flat-tray".into()
            }

            fn menu(&self) -> Vec<crate::MenuItem<Self>> {
                self.labels
                    .iter()
                    .map(|label| {
                        StandardItem {
                            label: (*label).into(),
                            ..Default::default()
                        }
                        .into()
                    })
                    .collect()
            }
        }

        let service = Service::new(
            FlatTray {
                labels: vec!["a", "b", "c", "d"],
            },
            crate::DEFAULT_XDG_TOKEN_TIMEOUT,
        )
        .state;
        let service = blocking_lock_service(&service);
        let old_children = service.menu.get(&0).unwrap().children.clone();

        let new_flat = crate::menu::menu_flatten(
            FlatTray {
                labels: vec!["a2", "b2", "c2", "d2"],
            }
            .menu(),
        );
        let mut next_item_id = service.next_item_id;
        let diff = super::diff_menu(&service.menu, new_flat, &mut next_item_id);

        assert!(diff.changed_parents.is_empty());
        assert_eq!(diff.updated_props.len(), old_children.len());
        assert_eq!(diff.menu.get(&0).unwrap().children, old_children);
        assert_eq!(next_item_id, service.next_item_id);
    }

    #[test]
    fn diff_unchanged_menu_is_noop() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let new_flat = crate::menu::menu_flatten(TestTray.menu());
        let mut next_item_id = service.next_item_id;
        let diff = super::diff_menu(&service.menu, new_flat, &mut next_item_id);

        assert!(diff.changed_parents.is_empty());
        assert!(diff.updated_props.is_empty());
        assert!(diff.removed_props.is_empty());
        assert_eq!(next_item_id, service.next_item_id);
    }

    /// A flat menu built from a list of entries, for diffing tests.
    #[derive(Clone)]
    struct ListEntry {
        label: &'static str,
        icon_name: &'static str,
        separator: bool,
    }

    impl ListEntry {
        fn item(label: &'static str) -> Self {
            Self {
                label,
                icon_name: "",
                separator: false,
            }
        }

        fn with_icon(label: &'static str, icon_name: &'static str) -> Self {
            Self {
                label,
                icon_name,
                separator: false,
            }
        }

        fn separator() -> Self {
            Self {
                label: "",
                icon_name: "",
                separator: true,
            }
        }
    }

    #[derive(Clone, Default)]
    struct ListTray {
        entries: Vec<ListEntry>,
    }

    impl ListTray {
        fn new(entries: &[ListEntry]) -> Self {
            Self {
                entries: entries.to_vec(),
            }
        }
    }

    impl Tray for ListTray {
        fn id(&self) -> String {
            "list-tray".into()
        }

        fn menu(&self) -> Vec<crate::MenuItem<Self>> {
            self.entries
                .iter()
                .map(|entry| {
                    if entry.separator {
                        crate::MenuItem::Separator
                    } else {
                        StandardItem {
                            label: entry.label.into(),
                            icon_name: entry.icon_name.into(),
                            ..Default::default()
                        }
                        .into()
                    }
                })
                .collect()
        }
    }

    /// Diff `old` against `new`, returning the diff, the root's old child ids,
    /// the first id handed out and the next free id.
    fn diff_list(
        old: &[ListEntry],
        new: &[ListEntry],
    ) -> (super::MenuDiff<ListTray>, Vec<i32>, i32, i32) {
        let service = Service::new(ListTray::new(old), crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);
        let old_children = service.menu.get(&0).unwrap().children.clone();
        let base = service.next_item_id;
        let mut next_item_id = base;
        let diff = super::diff_menu(
            &service.menu,
            crate::menu::menu_flatten(ListTray::new(new).menu()),
            &mut next_item_id,
        );
        (diff, old_children, base, next_item_id)
    }

    #[test]
    fn diff_unchanged_layout_reuses_ids_for_property_changes() {
        let (diff, old_children, base, next_item_id) = diff_list(
            &[ListEntry::item("a"), ListEntry::item("b")],
            &[ListEntry::with_icon("a", "icon-a"), ListEntry::item("b")],
        );

        assert_eq!(next_item_id, base, "no new ids are needed");
        assert!(diff.changed_parents.is_empty());
        assert_eq!(diff.menu.get(&0).unwrap().children, old_children);
        assert_eq!(diff.updated_props.len(), 1);
        assert!(diff.removed_props.is_empty());
    }

    #[test]
    fn diff_changed_layout_requires_same_item_to_reuse_ids() {
        let (diff, old_children, base, next_item_id) = diff_list(
            &[
                ListEntry::item("a"),
                ListEntry::item("b"),
                ListEntry::item("c"),
            ],
            &[
                ListEntry::item("a"),
                ListEntry::item("renamed"),
                ListEntry::item("c"),
                ListEntry::item("d"),
            ],
        );

        assert_eq!(next_item_id, base + 2);
        assert_eq!(diff.changed_parents, vec![0]);
        let children = &diff.menu.get(&0).unwrap().children;
        assert_eq!(children.len(), 4);
        assert_eq!(children[0], old_children[0], "a keeps its id");
        assert_eq!(children[2], old_children[2], "c keeps its id");
        assert!(
            !children.contains(&old_children[1]),
            "the renamed item is not the same item any more"
        );
        assert_eq!(children[1], base);
        assert_eq!(children[3], base + 1);
        assert!(
            diff.updated_props.is_empty(),
            "a replaced item is inserted instead of updated"
        );
    }

    #[test]
    fn diff_changed_layout_keeps_ids_of_moved_items() {
        let (diff, old_children, base, next_item_id) = diff_list(
            &[
                ListEntry::item("a"),
                ListEntry::item("b"),
                ListEntry::item("c"),
            ],
            &[
                ListEntry::item("b"),
                ListEntry::item("a"),
                ListEntry::item("c"),
                ListEntry::item("d"),
            ],
        );

        assert_eq!(next_item_id, base + 1);
        assert_eq!(
            diff.menu.get(&0).unwrap().children,
            vec![old_children[1], old_children[0], old_children[2], base],
            "moving an item keeps its id, only the order changes"
        );
        assert_eq!(diff.changed_parents, vec![0]);
        assert!(diff.updated_props.is_empty());
    }

    #[test]
    fn diff_duplicate_items_get_distinct_ids() {
        let (diff, old_children, base, next_item_id) = diff_list(
            &[ListEntry::item("a")],
            &[ListEntry::item("a"), ListEntry::item("a")],
        );

        assert_eq!(next_item_id, base + 1);
        assert_eq!(
            diff.menu.get(&0).unwrap().children,
            vec![old_children[0], base]
        );
        assert_eq!(diff.changed_parents, vec![0]);
    }

    #[test]
    fn diff_changed_item_kind_replaces_the_id() {
        let (diff, old_children, base, next_item_id) = diff_list(
            &[
                ListEntry::item("a"),
                ListEntry::item("b"),
                ListEntry::item("c"),
            ],
            &[
                ListEntry::item("a"),
                ListEntry::separator(),
                ListEntry::item("c"),
            ],
        );

        assert_eq!(next_item_id, base + 1);
        assert_eq!(
            diff.menu.get(&0).unwrap().children,
            vec![old_children[0], base, old_children[2]]
        );
        assert_eq!(diff.changed_parents, vec![0]);
        assert!(diff.updated_props.is_empty());
    }

    #[test]
    fn diff_shifted_items_in_an_unchanged_layout_are_property_updates() {
        let (diff, old_children, base, next_item_id) = diff_list(
            &[
                ListEntry::item("a"),
                ListEntry::item("b"),
                ListEntry::item("c"),
            ],
            &[
                ListEntry::item("b"),
                ListEntry::item("c"),
                ListEntry::item("d"),
            ],
        );

        assert_eq!(next_item_id, base, "same length stays the same layout");
        assert!(diff.changed_parents.is_empty());
        assert_eq!(diff.menu.get(&0).unwrap().children, old_children);
        assert_eq!(
            diff.updated_props
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            old_children
        );
    }

    #[test]
    fn build_layout_with_zero_recursion_keeps_children_hidden() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let layout = service
            .build_layout(0, Some(0), &PropertyFilter::default())
            .expect("root layout should exist");

        assert_eq!(layout.id, 0);
        assert_eq!(
            layout.properties,
            properties! { MenuProperty::ChildrenDisplay => "submenu" }
        );
        assert!(
            layout.children.is_empty(),
            "recursionDepth=0 must not include children"
        );
    }

    #[test]
    fn build_layout_generates_complex_deeply_nested_menu() {
        #[derive(Clone, Default)]
        struct ComplexTray;

        impl Tray for ComplexTray {
            fn id(&self) -> String {
                "complex-tray".into()
            }

            fn menu(&self) -> Vec<crate::MenuItem<Self>> {
                vec![
                    crate::menu::Submenu {
                        label: "0".into(),
                        submenu: vec![
                            StandardItem {
                                label: "0.0".into(),
                                ..Default::default()
                            }
                            .into(),
                            crate::menu::Submenu {
                                label: "0.1".into(),
                                submenu: vec![
                                    StandardItem {
                                        label: "0.1.0".into(),
                                        ..Default::default()
                                    }
                                    .into(),
                                    crate::menu::Submenu {
                                        label: "0.1.1".into(),
                                        submenu: vec![
                                            StandardItem {
                                                label: "0.1.1.0".into(),
                                                ..Default::default()
                                            }
                                            .into(),
                                            crate::menu::Submenu {
                                                label: "0.1.1.1".into(),
                                                submenu: vec![
                                                    crate::menu::Submenu {
                                                        label: "0.1.1.1.0".into(),
                                                        submenu: vec![
                                                            StandardItem {
                                                                label: "0.1.1.1.0.0".into(),
                                                                ..Default::default()
                                                            }
                                                            .into(),
                                                            crate::menu::Submenu {
                                                                label: "0.1.1.1.0.1".into(),
                                                                submenu: vec![
                                                                    StandardItem {
                                                                        label: "0.1.1.1.0.1.0"
                                                                            .into(),
                                                                        ..Default::default()
                                                                    }
                                                                    .into(),
                                                                ],
                                                                ..Default::default()
                                                            }
                                                            .into(),
                                                        ],
                                                        ..Default::default()
                                                    }
                                                    .into(),
                                                    StandardItem {
                                                        label: "0.1.1.1.1".into(),
                                                        ..Default::default()
                                                    }
                                                    .into(),
                                                ],
                                                ..Default::default()
                                            }
                                            .into(),
                                            StandardItem {
                                                label: "0.1.1.2".into(),
                                                ..Default::default()
                                            }
                                            .into(),
                                        ],
                                        ..Default::default()
                                    }
                                    .into(),
                                    StandardItem {
                                        label: "0.1.2".into(),
                                        ..Default::default()
                                    }
                                    .into(),
                                ],
                                ..Default::default()
                            }
                            .into(),
                            StandardItem {
                                label: "0.2".into(),
                                ..Default::default()
                            }
                            .into(),
                            crate::menu::Submenu {
                                label: "0.3".into(),
                                submenu: vec![
                                    StandardItem {
                                        label: "0.3.0".into(),
                                        ..Default::default()
                                    }
                                    .into(),
                                ],
                                ..Default::default()
                            }
                            .into(),
                        ],
                        ..Default::default()
                    }
                    .into(),
                    StandardItem {
                        label: "1".into(),
                        ..Default::default()
                    }
                    .into(),
                    crate::menu::Submenu {
                        label: "2".into(),
                        submenu: vec![
                            StandardItem {
                                label: "2.0".into(),
                                ..Default::default()
                            }
                            .into(),
                            crate::menu::Submenu {
                                label: "2.1".into(),
                                submenu: vec![
                                    StandardItem {
                                        label: "2.1.0".into(),
                                        ..Default::default()
                                    }
                                    .into(),
                                    StandardItem {
                                        label: "2.1.1".into(),
                                        ..Default::default()
                                    }
                                    .into(),
                                    crate::menu::Submenu {
                                        label: "2.1.2".into(),
                                        submenu: vec![
                                            StandardItem {
                                                label: "2.1.2.0".into(),
                                                ..Default::default()
                                            }
                                            .into(),
                                        ],
                                        ..Default::default()
                                    }
                                    .into(),
                                ],
                                ..Default::default()
                            }
                            .into(),
                            StandardItem {
                                label: "2.2".into(),
                                ..Default::default()
                            }
                            .into(),
                        ],
                        ..Default::default()
                    }
                    .into(),
                    crate::menu::Submenu {
                        label: "3".into(),
                        submenu: vec![
                            crate::menu::Submenu {
                                label: "3.0".into(),
                                submenu: vec![
                                    crate::menu::Submenu {
                                        label: "3.0.0".into(),
                                        submenu: vec![
                                            StandardItem {
                                                label: "3.0.0.0".into(),
                                                ..Default::default()
                                            }
                                            .into(),
                                            StandardItem {
                                                label: "3.0.0.1".into(),
                                                ..Default::default()
                                            }
                                            .into(),
                                            crate::menu::Submenu {
                                                label: "3.0.0.2".into(),
                                                submenu: Vec::new(),
                                                ..Default::default()
                                            }
                                            .into(),
                                            StandardItem {
                                                label: "3.0.0.3".into(),
                                                ..Default::default()
                                            }
                                            .into(),
                                        ],
                                        ..Default::default()
                                    }
                                    .into(),
                                ],
                                ..Default::default()
                            }
                            .into(),
                            StandardItem {
                                label: "3.1".into(),
                                ..Default::default()
                            }
                            .into(),
                            crate::menu::Submenu {
                                label: "3.2".into(),
                                submenu: Vec::new(),
                                ..Default::default()
                            }
                            .into(),
                            StandardItem {
                                label: "3.3".into(),
                                ..Default::default()
                            }
                            .into(),
                            crate::menu::Submenu {
                                label: "3.4".into(),
                                submenu: vec![
                                    StandardItem {
                                        label: "3.4.0".into(),
                                        ..Default::default()
                                    }
                                    .into(),
                                    StandardItem {
                                        label: "3.4.1".into(),
                                        ..Default::default()
                                    }
                                    .into(),
                                    crate::menu::Submenu {
                                        label: "3.4.2".into(),
                                        submenu: Vec::new(),
                                        ..Default::default()
                                    }
                                    .into(),
                                ],
                                ..Default::default()
                            }
                            .into(),
                        ],
                        ..Default::default()
                    }
                    .into(),
                    crate::menu::Submenu {
                        label: "4".into(),
                        submenu: Vec::new(),
                        ..Default::default()
                    }
                    .into(),
                    StandardItem {
                        label: "5".into(),
                        ..Default::default()
                    }
                    .into(),
                    crate::menu::Submenu {
                        label: "6".into(),
                        submenu: vec![
                            StandardItem {
                                label: "6.0".into(),
                                ..Default::default()
                            }
                            .into(),
                            crate::menu::Submenu {
                                label: "6.1".into(),
                                submenu: Vec::new(),
                                ..Default::default()
                            }
                            .into(),
                            StandardItem {
                                label: "6.2".into(),
                                ..Default::default()
                            }
                            .into(),
                        ],
                        ..Default::default()
                    }
                    .into(),
                ]
            }
        }

        let service = Service::new(ComplexTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let layout = service
            .build_layout(
                0,
                None,
                &PropertyFilter::from_names(["label", "children-display"]),
            )
            .expect("root layout should exist");

        assert_eq!(
            layout,
            crate::dbus_interface::Layout {
                id: 0,
                properties: properties! { MenuProperty::ChildrenDisplay => "submenu" },
                children: vec![
                    crate::dbus_interface::Layout {
                        id: 1,
                        properties: properties! {
                            MenuProperty::Label => "0",
                            MenuProperty::ChildrenDisplay => "submenu",
                        },
                        children: vec![
                            crate::dbus_interface::Layout {
                                id: 2,
                                properties: properties! { MenuProperty::Label => "0.0" },
                                children: vec![],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 3,
                                properties: properties! {
                                    MenuProperty::Label => "0.1",
                                    MenuProperty::ChildrenDisplay => "submenu",
                                },
                                children: vec![
                                    crate::dbus_interface::Layout {
                                        id: 4,
                                        properties: properties! { MenuProperty::Label => "0.1.0" },
                                        children: vec![],
                                    }
                                    .into(),
                                    crate::dbus_interface::Layout {
                                        id: 5,
                                        properties: properties! {
                                            MenuProperty::Label => "0.1.1",
                                            MenuProperty::ChildrenDisplay => "submenu",
                                        },
                                        children: vec![
                                            crate::dbus_interface::Layout {
                                                id: 6,
                                                properties: properties! { MenuProperty::Label => "0.1.1.0" },
                                                children: vec![],
                                            }
                                            .into(),
                                            crate::dbus_interface::Layout {
                                                id: 7,
                                                properties: properties! {
                                                    MenuProperty::Label => "0.1.1.1",
                                                    MenuProperty::ChildrenDisplay => "submenu",
                                                },
                                                children: vec![
                                                    crate::dbus_interface::Layout {
                                                        id: 8,
                                                        properties: properties! {
                                                            MenuProperty::Label => "0.1.1.1.0",
                                                            MenuProperty::ChildrenDisplay => "submenu",
                                                        },
                                                        children: vec![
                                                            crate::dbus_interface::Layout {
                                                                id: 9,
                                                                properties: properties! {
                                                                    MenuProperty::Label => "0.1.1.1.0.0"
                                                                },
                                                                children: vec![],
                                                            }
                                                            .into(),
                                                            crate::dbus_interface::Layout {
                                                                id: 10,
                                                                properties: properties! {
                                                                    MenuProperty::Label => "0.1.1.1.0.1",
                                                                    MenuProperty::ChildrenDisplay => "submenu",
                                                                },
                                                                children: vec![
                                                                    crate::dbus_interface::Layout {
                                                                        id: 11,
                                                                        properties: properties! {
                                                                            MenuProperty::Label =>
                                                                                "0.1.1.1.0.1.0"
                                                                        },
                                                                        children: vec![],
                                                                    }
                                                                    .into(),
                                                                ],
                                                            }
                                                            .into(),
                                                        ],
                                                    }
                                                    .into(),
                                                    crate::dbus_interface::Layout {
                                                        id: 12,
                                                        properties: properties! {
                                                            MenuProperty::Label => "0.1.1.1.1"
                                                        },
                                                        children: vec![],
                                                    }
                                                    .into(),
                                                ],
                                            }
                                            .into(),
                                            crate::dbus_interface::Layout {
                                                id: 13,
                                                properties: properties! { MenuProperty::Label => "0.1.1.2" },
                                                children: vec![],
                                            }
                                            .into(),
                                        ],
                                    }
                                    .into(),
                                    crate::dbus_interface::Layout {
                                        id: 14,
                                        properties: properties! { MenuProperty::Label => "0.1.2" },
                                        children: vec![],
                                    }
                                    .into(),
                                ],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 15,
                                properties: properties! { MenuProperty::Label => "0.2" },
                                children: vec![],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 16,
                                properties: properties! {
                                    MenuProperty::Label => "0.3",
                                    MenuProperty::ChildrenDisplay => "submenu",
                                },
                                children: vec![crate::dbus_interface::Layout {
                                    id: 17,
                                    properties: properties! { MenuProperty::Label => "0.3.0" },
                                    children: vec![],
                                }
                                .into(),],
                            }
                            .into(),
                        ],
                    }
                    .into(),
                    crate::dbus_interface::Layout {
                        id: 18,
                        properties: properties! { MenuProperty::Label => "1" },
                        children: vec![],
                    }
                    .into(),
                    crate::dbus_interface::Layout {
                        id: 19,
                        properties: properties! {
                            MenuProperty::Label => "2",
                            MenuProperty::ChildrenDisplay => "submenu",
                        },
                        children: vec![
                            crate::dbus_interface::Layout {
                                id: 20,
                                properties: properties! { MenuProperty::Label => "2.0" },
                                children: vec![],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 21,
                                properties: properties! {
                                    MenuProperty::Label => "2.1",
                                    MenuProperty::ChildrenDisplay => "submenu",
                                },
                                children: vec![
                                    crate::dbus_interface::Layout {
                                        id: 22,
                                        properties: properties! { MenuProperty::Label => "2.1.0" },
                                        children: vec![],
                                    }
                                    .into(),
                                    crate::dbus_interface::Layout {
                                        id: 23,
                                        properties: properties! { MenuProperty::Label => "2.1.1" },
                                        children: vec![],
                                    }
                                    .into(),
                                    crate::dbus_interface::Layout {
                                        id: 24,
                                        properties: properties! {
                                            MenuProperty::Label => "2.1.2",
                                            MenuProperty::ChildrenDisplay => "submenu",
                                        },
                                        children: vec![crate::dbus_interface::Layout {
                                            id: 25,
                                            properties: properties! { MenuProperty::Label => "2.1.2.0" },
                                            children: vec![],
                                        }
                                        .into(),],
                                    }
                                    .into(),
                                ],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 26,
                                properties: properties! { MenuProperty::Label => "2.2" },
                                children: vec![],
                            }
                            .into(),
                        ],
                    }
                    .into(),
                    crate::dbus_interface::Layout {
                        id: 27,
                        properties: properties! {
                            MenuProperty::Label => "3",
                            MenuProperty::ChildrenDisplay => "submenu",
                        },
                        children: vec![
                            crate::dbus_interface::Layout {
                                id: 28,
                                properties: properties! {
                                    MenuProperty::Label => "3.0",
                                    MenuProperty::ChildrenDisplay => "submenu",
                                },
                                children: vec![crate::dbus_interface::Layout {
                                    id: 29,
                                    properties: properties! {
                                        MenuProperty::Label => "3.0.0",
                                        MenuProperty::ChildrenDisplay => "submenu",
                                    },
                                    children: vec![
                                        crate::dbus_interface::Layout {
                                            id: 30,
                                            properties: properties! { MenuProperty::Label => "3.0.0.0" },
                                            children: vec![],
                                        }
                                        .into(),
                                        crate::dbus_interface::Layout {
                                            id: 31,
                                            properties: properties! { MenuProperty::Label => "3.0.0.1" },
                                            children: vec![],
                                        }
                                        .into(),
                                        crate::dbus_interface::Layout {
                                            id: 32,
                                            properties: properties! {
                                                MenuProperty::Label => "3.0.0.2",
                                                MenuProperty::ChildrenDisplay => "submenu",
                                            },
                                            children: vec![],
                                        }
                                        .into(),
                                        crate::dbus_interface::Layout {
                                            id: 33,
                                            properties: properties! { MenuProperty::Label => "3.0.0.3" },
                                            children: vec![],
                                        }
                                        .into(),
                                    ],
                                }
                                .into(),],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 34,
                                properties: properties! { MenuProperty::Label => "3.1" },
                                children: vec![],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 35,
                                properties: properties! {
                                    MenuProperty::Label => "3.2",
                                    MenuProperty::ChildrenDisplay => "submenu",
                                },
                                children: vec![],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 36,
                                properties: properties! { MenuProperty::Label => "3.3" },
                                children: vec![],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 37,
                                properties: properties! {
                                    MenuProperty::Label => "3.4",
                                    MenuProperty::ChildrenDisplay => "submenu",
                                },
                                children: vec![
                                    crate::dbus_interface::Layout {
                                        id: 38,
                                        properties: properties! { MenuProperty::Label => "3.4.0" },
                                        children: vec![],
                                    }
                                    .into(),
                                    crate::dbus_interface::Layout {
                                        id: 39,
                                        properties: properties! { MenuProperty::Label => "3.4.1" },
                                        children: vec![],
                                    }
                                    .into(),
                                    crate::dbus_interface::Layout {
                                        id: 40,
                                        properties: properties! {
                                            MenuProperty::Label => "3.4.2",
                                            MenuProperty::ChildrenDisplay => "submenu",
                                        },
                                        children: vec![],
                                    }
                                    .into(),
                                ],
                            }
                            .into(),
                        ],
                    }
                    .into(),
                    crate::dbus_interface::Layout {
                        id: 41,
                        properties: properties! {
                            MenuProperty::Label => "4",
                            MenuProperty::ChildrenDisplay => "submenu",
                        },
                        children: vec![],
                    }
                    .into(),
                    crate::dbus_interface::Layout {
                        id: 42,
                        properties: properties! { MenuProperty::Label => "5" },
                        children: vec![],
                    }
                    .into(),
                    crate::dbus_interface::Layout {
                        id: 43,
                        properties: properties! {
                            MenuProperty::Label => "6",
                            MenuProperty::ChildrenDisplay => "submenu",
                        },
                        children: vec![
                            crate::dbus_interface::Layout {
                                id: 44,
                                properties: properties! { MenuProperty::Label => "6.0" },
                                children: vec![],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 45,
                                properties: properties! {
                                    MenuProperty::Label => "6.1",
                                    MenuProperty::ChildrenDisplay => "submenu",
                                },
                                children: vec![],
                            }
                            .into(),
                            crate::dbus_interface::Layout {
                                id: 46,
                                properties: properties! { MenuProperty::Label => "6.2" },
                                children: vec![],
                            }
                            .into(),
                        ],
                    }
                    .into(),
                ],
            }
        );
    }

    #[test]
    fn build_layout_handles_very_deep_menu_without_stack_overflow() {
        const DEPTH: usize = 8192;

        #[derive(Clone, Default)]
        struct DeepTray;

        impl Tray for DeepTray {
            fn id(&self) -> String {
                "deep-tray".into()
            }

            fn menu(&self) -> Vec<crate::MenuItem<Self>> {
                // the deepest item
                let mut item: crate::MenuItem<Self> = StandardItem {
                    label: DEPTH.to_string(),
                    ..Default::default()
                }
                .into();

                for depth in (0..DEPTH).rev() {
                    item = crate::menu::Submenu {
                        label: depth.to_string(),
                        submenu: vec![item],
                        ..Default::default()
                    }
                    .into();
                }

                vec![item]
            }
        }

        let service = Service::new(DeepTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let mut layout = service
            .build_layout(0, None, &PropertyFilter::from_names(["label"]))
            .expect("root layout should exist");

        // the deepest item lable is DEPTH, so we use ..=
        for depth in 0..=DEPTH {
            assert_eq!(layout.children.len(), 1);
            layout = layout
                .children
                .remove(0)
                .try_into()
                .expect("children should be Layout");
            let label = depth.to_string();
            assert_eq!(
                layout.properties,
                properties! { MenuProperty::Label => label }
            );
        }
    }

    #[test]
    fn build_layout_respects_positive_recursion_depth() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let layout = service
            .build_layout(0, Some(1), &PropertyFilter::default())
            .expect("root layout should exist");
        let root_children = layout_children(&layout);

        assert_eq!(root_children.len(), 2);
        assert_eq!(
            root_children[0].properties,
            properties! {
                MenuProperty::Label => "root-submenu",
                MenuProperty::ChildrenDisplay => "submenu",
            }
        );
        assert_eq!(
            root_children[1].properties,
            properties! { MenuProperty::Label => "item" }
        );
        assert!(
            root_children[0].children.is_empty(),
            "recursionDepth=1 should not include grandchildren"
        );
    }

    #[test]
    fn build_layout_without_recursion_limit_includes_full_subtree_in_order() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let layout = service
            .build_layout(
                0,
                None,
                &PropertyFilter::from_names(["label", "children-display"]),
            )
            .expect("root layout should exist");
        let root_children = layout_children(&layout);

        assert_eq!(root_children.len(), 2);
        assert_eq!(
            root_children[0].properties,
            properties! {
                MenuProperty::Label => "root-submenu",
                MenuProperty::ChildrenDisplay => "submenu",
            }
        );
        assert_eq!(
            root_children[1].properties,
            properties! { MenuProperty::Label => "item" }
        );

        let submenu_children = layout_children(&root_children[0]);
        assert_eq!(submenu_children.len(), 2);
        assert_eq!(
            submenu_children[0].properties,
            properties! {
                MenuProperty::Label => "nested-submenu",
                MenuProperty::ChildrenDisplay => "submenu",
            }
        );
        assert_eq!(
            submenu_children[1].properties,
            properties! { MenuProperty::Label => "nested-item" }
        );

        let deep_children = layout_children(&submenu_children[0]);
        assert_eq!(deep_children.len(), 1);
        assert_eq!(
            deep_children[0].properties,
            properties! { MenuProperty::Label => "deep-item" }
        );
    }

    #[test]
    fn build_layout_for_submenu_parent_returns_its_subtree() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let root_layout = service
            .build_layout(
                0,
                None,
                &PropertyFilter::from_names(["label", "children-display"]),
            )
            .expect("root layout should exist");
        let root_submenu =
            find_layout_by_label(&root_layout, "root-submenu").expect("root submenu should exist");

        let layout = service
            .build_layout(
                root_submenu.id,
                None,
                &PropertyFilter::from_names(["label", "children-display"]),
            )
            .expect("submenu layout should exist");
        let subtree_children = layout_children(&layout);

        assert_eq!(layout.id, root_submenu.id);
        assert_eq!(
            layout.properties,
            properties! {
                MenuProperty::Label => "root-submenu",
                MenuProperty::ChildrenDisplay => "submenu",
            }
        );
        assert_eq!(subtree_children.len(), 2);
        assert_eq!(
            subtree_children[0].properties,
            properties! {
                MenuProperty::Label => "nested-submenu",
                MenuProperty::ChildrenDisplay => "submenu",
            }
        );
        assert_eq!(
            subtree_children[1].properties,
            properties! { MenuProperty::Label => "nested-item" }
        );
    }

    #[test]
    fn build_layout_returns_none_for_unknown_parent_id() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        assert!(
            service
                .build_layout(999, None, &PropertyFilter::default())
                .is_none()
        );
    }

    #[test]
    fn build_layout_preserves_children_display_when_properties_are_filtered() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let layout = service
            .build_layout(0, None, &PropertyFilter::from_names(["children-display"]))
            .expect("root layout should exist");
        let root_children = layout_children(&layout);

        assert_eq!(
            layout.properties,
            properties! { MenuProperty::ChildrenDisplay => "submenu" }
        );
        assert_eq!(
            root_children[0].properties,
            properties! { MenuProperty::ChildrenDisplay => "submenu" }
        );
        assert_eq!(root_children[1].properties, properties! {});

        let submenu_children = layout_children(&root_children[0]);
        assert_eq!(
            submenu_children[0].properties,
            properties! { MenuProperty::ChildrenDisplay => "submenu" }
        );
        assert_eq!(submenu_children[1].properties, properties! {});
        assert_eq!(
            layout_children(&submenu_children[0])[0].properties,
            properties! {}
        );
    }

    #[test]
    fn build_layout_excludes_children_display_when_not_in_filter() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let layout = service
            .build_layout(0, None, &PropertyFilter::from_names(["label"]))
            .expect("root layout should exist");
        let root_children = layout_children(&layout);

        assert_eq!(layout.properties, properties! {});
        assert_eq!(
            root_children[0].properties,
            properties! { MenuProperty::Label => "root-submenu" }
        );
        assert_eq!(
            root_children[1].properties,
            properties! { MenuProperty::Label => "item" }
        );
    }

    #[test]
    fn get_menu_item_returns_none_for_unknown_id() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        assert!(
            service
                .get_menu_item(999, &PropertyFilter::default())
                .is_none()
        );
    }

    #[test]
    fn get_menu_item_with_empty_filter_returns_all_properties() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let root_layout = service
            .build_layout(
                0,
                None,
                &PropertyFilter::from_names(["label", "children-display"]),
            )
            .expect("root layout should exist");
        let root_submenu =
            find_layout_by_label(&root_layout, "root-submenu").expect("root-submenu should exist");

        let properties = service
            .get_menu_item(root_submenu.id, &PropertyFilter::default())
            .expect("root-submenu should exist");

        assert_eq!(
            properties,
            properties! {
                MenuProperty::Label => "root-submenu",
                MenuProperty::ChildrenDisplay => "submenu",
            }
        );
    }

    #[test]
    fn get_menu_item_filter_excludes_unspecified_properties() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let root_layout = service
            .build_layout(
                0,
                None,
                &PropertyFilter::from_names(["label", "children-display"]),
            )
            .expect("root layout should exist");
        let root_submenu =
            find_layout_by_label(&root_layout, "root-submenu").expect("root-submenu should exist");

        let properties = service
            .get_menu_item(root_submenu.id, &PropertyFilter::from_names(["label"]))
            .expect("root-submenu should exist");

        assert_eq!(
            properties,
            properties! { MenuProperty::Label => "root-submenu" }
        );
    }

    #[test]
    fn get_menu_item_includes_children_display_when_in_filter() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let root_layout = service
            .build_layout(
                0,
                None,
                &PropertyFilter::from_names(["label", "children-display"]),
            )
            .expect("root layout should exist");
        let root_submenu =
            find_layout_by_label(&root_layout, "root-submenu").expect("root-submenu should exist");

        let properties = service
            .get_menu_item(
                root_submenu.id,
                &PropertyFilter::from_names(["children-display"]),
            )
            .expect("root-submenu should exist");

        assert_eq!(
            properties,
            properties! { MenuProperty::ChildrenDisplay => "submenu" }
        );
    }

    #[test]
    fn get_menu_item_leaf_item_never_has_children_display() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let service = blocking_lock_service(&service);

        let root_layout = service
            .build_layout(
                0,
                None,
                &PropertyFilter::from_names(["label", "children-display"]),
            )
            .expect("root layout should exist");
        let item = find_layout_by_label(&root_layout, "item").expect("item should exist");

        let properties = service
            .get_menu_item(item.id, &PropertyFilter::default())
            .expect("item should exist");

        assert_eq!(properties, properties! { MenuProperty::Label => "item" });
    }

    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn assert_root_menu_clicked_returns_invalid_args() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let conn = zbus::Connection::session().await.unwrap();
        let mut service = service.lock().await;

        let err = service
            .event(
                &conn,
                false,
                0,
                "clicked",
                OwnedVariant::from(0_u8),
                0,
                None,
            )
            .await
            .expect_err("root menu clicked should return InvalidArgs");

        assert!(matches!(err, zbus::fdo::Error::InvalidArgs(_)));
    }

    /// Calling `run_about2show_hook` with a valid non-root submenu ID returns
    /// `true` (the submenu exists).
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn run_about2show_hook_valid_non_root_returns_true() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let conn = zbus::Connection::session().await.unwrap();
        let mut service = service.lock().await;

        // id=1 is the first non-root submenu ("root-submenu")
        let result = service
            .run_about2show_hook(&conn, 1)
            .await
            .expect("valid id should not error");
        assert!(result, "valid submenu id should return true");
    }

    /// Calling `run_about2show_hook` with an unknown or negative ID returns
    /// `false` (item not found).
    #[cfg_attr(all(feature = "tokio", not(feature = "zruntime")), tokio::test)]
    #[cfg_attr(feature = "zruntime", apply(zruntime_test))]
    async fn run_about2show_hook_invalid_id_returns_false() {
        let service = Service::new(TestTray, crate::DEFAULT_XDG_TOKEN_TIMEOUT).state;
        let conn = zbus::Connection::session().await.unwrap();
        let mut service = service.lock().await;

        let result = service
            .run_about2show_hook(&conn, 999)
            .await
            .expect("invalid id should not error");
        assert!(!result, "unknown id should return false");

        // Negative ids are also invalid
        let result = service
            .run_about2show_hook(&conn, -1)
            .await
            .expect("negative id should not error");
        assert!(!result, "negative id should return false");
    }
}
