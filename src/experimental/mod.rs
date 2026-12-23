//! Experimental message-driven tray API.
//!
//! This module provides a view-based API.
//! Your state implements [`TrayView`].
//! Events are delivered through [`Handle::recv`].
//!
//! Enable with Cargo feature `experimental`.
//!
//! # Example
//!
//! ```no_run
//! use ksni::experimental::{menu::*, Event, Tray, TrayMethods, TrayView};
//!
//! #[derive(Clone, PartialEq, Eq, Hash)]
//! enum Msg {
//!     Opt(usize),
//!     Open,
//!     Quit,
//! }
//!
//! struct MyTray {
//!     // use Msg as ID
//!     selected: Msg,
//! }
//!
//! impl TrayView for MyTray {
//!     type Msg = Msg;
//!
//!     fn view(&self) -> Tray<Msg> {
//!         Tray {
//!             id: "my-tray".into(),
//!             title: "My Tray".into(),
//!             icon_name: "help-about".into(),
//!             menu: vec![
//!                 Item::Standard(StandardItem {
//!                     label: "Open".into(),
//!                     activate: Some(Msg::Open),
//!                     ..Default::default()
//!                 }),
//!                 Item::RadioGroup(RadioGroup {
//!                     selected: self.selected.clone(),
//!                     options: vec![
//!                         RadioItem {
//!                             select: Some(Msg::Opt(0)),
//!                             label: "A".into(),
//!                             ..Default::default()
//!                         },
//!                         RadioItem {
//!                             select: Some(Msg::Opt(1)),
//!                             label: "B".into(),
//!                             ..Default::default()
//!                         },
//!                     ],
//!                 }),
//!                 Item::Separator,
//!                 Item::Standard(StandardItem {
//!                     label: "Quit".into(),
//!                     activate: Some(Msg::Quit),
//!                     ..Default::default()
//!                 }),
//!             ],
//!             ..Default::default()
//!         }
//!     }
//! }
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), ksni::Error> {
//!     let mut handle = MyTray {
//!         selected: Msg::Opt(0),
//!     }
//!     .spawn()
//!     .await?;
//!     while let Some(event) = handle.recv().await {
//!         match event {
//!             Event::ItemClick {
//!                 msg: msg @ Msg::Opt(_),
//!                 ..
//!             } => {
//!                 handle.update(|t| t.selected = msg).await;
//!             }
//!             Event::ItemClick {
//!                 msg: Msg::Open,
//!                 token,
//!             } => {
//!                 todo!("open window with the XDG token");
//!             }
//!             Event::ItemClick { msg: Msg::Quit, .. } => {
//!                 handle.shutdown().await;
//!                 break;
//!             }
//!             _ => {}
//!         }
//!     }
//!     Ok(())
//! }
//! ```
//!
//! # Notes
//!
//! - Menu callbacks with `Some(msg)` emit an [`Event`]. `None` means no [`Event`] is emitted.
//! - Tray never refreshed automatically. Call [`Handle::update`] after receiving an event to update the state and refresh the tray.

pub mod menu;

use std::cell::RefCell;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_queue::ArrayQueue;
use rustc_hash::FxHashSet;

use crate::compat::{Mutex, Notify};
use crate::menu as core_menu;
use crate::{Category, Error, Icon, Orientation, Status, TextDirection, ToolTip};

const EVENT_QUEUE_CAPACITY: usize = 64;

struct EventQueue<T> {
    queue: ArrayQueue<T>,
    notify: Notify,
    closed: AtomicBool,
}

impl<T> EventQueue<T> {
    fn new(capacity: usize) -> Self {
        Self {
            queue: ArrayQueue::new(capacity),
            notify: Notify::new(),
            closed: AtomicBool::new(false),
        }
    }

    fn send(&self, event: T) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        // Size 64; when full, evict the oldest item.
        let _ = self.queue.force_push(event);
        self.notify.notify_waiters();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    async fn wait_for_event(&self) -> Option<()> {
        loop {
            // Register before checking to avoid a lost wakeup.
            let wait = self.notify.notified();

            if self.closed.load(Ordering::Acquire) {
                return None;
            }

            if !self.queue.is_empty() {
                return Some(());
            }

            wait.await;
        }
    }

    fn try_recv(&self) -> Option<T> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        self.queue.pop()
    }
}

/// A snapshot of the tray's visual state and menu.
#[derive(Clone, Debug)]
pub struct Tray<Msg> {
    /// It's a name that should be unique for this application and consistent
    /// between sessions, such as the application name itself.
    pub id: String,
    /// Describes the category of this item.
    pub category: Category,
    /// It's a name that describes the application, it can be more descriptive
    /// than [`Self::id`].
    pub title: String,
    /// Describes the status of this item or of the associated application.
    pub status: Status,
    // NOTE: u32 in org.freedesktop.StatusNotifierItem
    // but we are actually org.kde.StatusNotifierItem
    // https://github.com/ubuntu/gnome-shell-extension-appindicator/issues/389
    /// It's the windowing-system dependent identifier for a window, the
    /// application can chose one of its windows to be available through this
    /// property or just set 0 if it's not interested.
    pub window_id: i32,
    /// An additional path to add to the theme search path to find the icons.
    pub icon_theme_path: String,
    /// The StatusNotifierItem can carry an icon that can be used by the
    /// visualization to identify the item.
    pub icon_name: String,
    /// Carries an ARGB32 binary representation of the icon
    pub icon_pixmap: Vec<Icon>,
    /// The Freedesktop-compliant name of an icon. This can be used by the
    /// visualization to indicate extra state information, for instance as an
    /// overlay for the main icon.
    pub overlay_icon_name: String,
    /// ARGB32 binary representation of the overlay icon described in the
    /// previous paragraph.
    pub overlay_icon_pixmap: Vec<Icon>,
    /// The Freedesktop-compliant name of an icon. this can be used by the
    /// visualization to indicate that the item is in RequestingAttention state.
    pub attention_icon_name: String,
    /// ARGB32 binary representation of the requesting attention icon describe in
    /// the previous paragraph.
    pub attention_icon_pixmap: Vec<Icon>,
    /// An item can also specify an animation associated to the
    /// RequestingAttention state.
    /// This should be either a Freedesktop-compliant icon name or a full path.
    /// The visualization can chose between the movie or AttentionIconPixmap (or
    /// using neither of those) at its discretion.
    pub attention_movie_name: String,
    /// Data structure that describes extra information associated to this item,
    /// that can be visualized for instance by a tooltip (or by any other mean
    /// the visualization consider appropriate.
    pub tool_tip: ToolTip,
    /// Represents the way the text direction of the application.  This
    /// allows the server to handle mismatches intelligently.
    pub text_direction: TextDirection,

    /// The menu shown by the tray item.
    pub menu: Vec<menu::Item<Msg>>,

    /// The Ayatana-specific non-standard `IconAccessibleDesc` property
    ///
    /// An accessible description of the icon for screen readers. Hosts fall
    /// back to other properties such as [`Self::title`] when this is empty.
    ///
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    pub icon_accessible_desc: String,
    /// The Ayatana-specific non-standard `AttentionAccessibleDesc` property
    ///
    /// An accessible description of the attention icon for screen readers.
    ///
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    pub attention_accessible_desc: String,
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
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    pub x_ayatana_label: String,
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
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    pub x_ayatana_label_guide: String,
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
    /// `0` lets the host decide.
    ///
    /// Available with the "ayatana" feature.
    #[cfg(feature = "ayatana")]
    pub x_ayatana_ordering_index: u32,
}

impl<Msg> Default for Tray<Msg> {
    fn default() -> Self {
        Self {
            id: String::default(),
            category: Category::ApplicationStatus,
            title: String::default(),
            status: Status::Active,
            window_id: 0,
            icon_theme_path: String::default(),
            icon_name: String::default(),
            icon_pixmap: Vec::default(),
            overlay_icon_name: String::default(),
            overlay_icon_pixmap: Vec::default(),
            attention_icon_name: String::default(),
            attention_icon_pixmap: Vec::default(),
            attention_movie_name: String::default(),
            tool_tip: ToolTip::default(),
            text_direction: TextDirection::LeftToRight,
            menu: Vec::default(),
            #[cfg(feature = "ayatana")]
            icon_accessible_desc: String::default(),
            #[cfg(feature = "ayatana")]
            attention_accessible_desc: String::default(),
            #[cfg(feature = "ayatana")]
            x_ayatana_label: String::default(),
            #[cfg(feature = "ayatana")]
            x_ayatana_label_guide: String::default(),
            #[cfg(feature = "ayatana")]
            x_ayatana_ordering_index: 0,
        }
    }
}

/// Events emitted by a tray.
///
/// Menu item events are emitted only when the corresponding menu field was set to `Some(msg)`.
#[non_exhaustive]
#[derive(Debug)]
pub enum Event<Msg> {
    /// The tray item was activated (typically a left click).
    Activate {
        /// Screen X coordinate of the activation.
        x: i32,
        /// Screen Y coordinate of the activation.
        y: i32,
        /// XDG activation token provided by the host for this event, if any.
        token: Option<String>,
    },
    /// The tray item was secondary-activated (typically a middle click).
    SecondaryActivate {
        /// Screen X coordinate of the activation.
        x: i32,
        /// Screen Y coordinate of the activation.
        y: i32,
        /// XDG activation token provided by the host for this event, if any.
        token: Option<String>,
    },
    /// The user requested a scroll action over the tray item.
    Scroll {
        /// Amount of scroll requested by the host.
        delta: i32,
        /// Orientation of the scroll request.
        orientation: Orientation,
        /// XDG activation token provided by the host for this event, if any.
        token: Option<String>,
    },

    /// The root menu is about to be shown.
    RootMenuAboutToShow,
    /// The root menu was opened.
    RootMenuOpen,
    /// The root menu was closed.
    RootMenuClose,

    /// A submenu's "about to show" event was triggered.
    MenuAboutToShow {
        /// The message configured on the submenu item.
        msg: Msg,
    },
    /// A submenu was opened.
    MenuOpen {
        /// The message configured on the submenu item.
        msg: Msg,
    },
    /// A submenu was closed.
    MenuClose {
        /// The message configured on the submenu item.
        msg: Msg,
    },

    /// A standard, checkmark, or radio group menu item was clicked.
    ItemClick {
        /// The message configured on the menu item.
        msg: Msg,
        /// XDG activation token provided by the host for this event, if any.
        token: Option<String>,
    },

    /// The tray service became unavailable.
    ///
    /// The service may recover and emit [`Event::TrayAvailable`] later.
    TrayUnavailable {
        /// The error reported by the service.
        reason: Error,
    },
    /// The tray service became available again after being unavailable.
    TrayAvailable,
}

/// A view-driven tray.
///
/// The service polls [`TrayView::view`] to build the current tray state.
pub trait TrayView {
    /// Message type emitted by menu events.
    type Msg: Clone + Eq + Hash + Send + 'static;

    /// Replaces the default activate behavior with opening the menu.
    ///
    /// If `true`, when the user triggers the activate action (usually a mouse left click),
    /// no [`Event::Activate`] is emitted; the host opens the menu instead.
    ///
    /// Default is `false`.
    const MENU_ON_ACTIVATE: bool = false;

    /// Returns the current tray view.
    ///
    /// The tray service polls this view to update the tray.
    /// Don't do blocking operations inside.
    fn view(&self) -> Tray<Self::Msg>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EventKind {
    ItemClick,
    MenuAboutToShow,
    MenuOpen,
    MenuClose,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct EventKey<Msg> {
    kind: EventKind,
    msg: Msg,
}

impl<Msg: Clone> EventKey<Msg> {
    fn from_event(event: &Event<Msg>) -> Option<Self> {
        match event {
            Event::MenuAboutToShow { msg } => Some(Self {
                kind: EventKind::MenuAboutToShow,
                msg: msg.clone(),
            }),
            Event::MenuOpen { msg } => Some(Self {
                kind: EventKind::MenuOpen,
                msg: msg.clone(),
            }),
            Event::MenuClose { msg } => Some(Self {
                kind: EventKind::MenuClose,
                msg: msg.clone(),
            }),
            Event::ItemClick { msg, .. } => Some(Self {
                kind: EventKind::ItemClick,
                msg: msg.clone(),
            }),
            Event::Activate { .. }
            | Event::SecondaryActivate { .. }
            | Event::Scroll { .. }
            | Event::RootMenuAboutToShow
            | Event::RootMenuOpen
            | Event::RootMenuClose
            | Event::TrayUnavailable { .. }
            | Event::TrayAvailable => None,
        }
    }
}

fn collect_menu_event_keys<Msg: Clone + Eq + Hash>(
    items: &[menu::Item<Msg>],
    keys: &mut FxHashSet<EventKey<Msg>>,
) {
    fn insert_event_key<Msg: Clone + Eq + Hash>(
        keys: &mut FxHashSet<EventKey<Msg>>,
        kind: EventKind,
        msg: &Option<Msg>,
    ) {
        if let Some(msg) = msg {
            keys.insert(EventKey {
                kind,
                msg: msg.clone(),
            });
        }
    }
    for item in items {
        match item {
            menu::Item::Standard(item) => {
                if item.enabled && item.visible {
                    insert_event_key(keys, EventKind::ItemClick, &item.activate);
                }
            }
            menu::Item::Separator => {}
            menu::Item::Checkmark(item) => {
                if item.enabled && item.visible {
                    insert_event_key(keys, EventKind::ItemClick, &item.activate);
                }
            }
            menu::Item::Submenu(item) => {
                if !item.enabled || !item.visible {
                    continue;
                }
                insert_event_key(keys, EventKind::MenuAboutToShow, &item.about_to_show);
                insert_event_key(keys, EventKind::MenuOpen, &item.open);
                insert_event_key(keys, EventKind::MenuClose, &item.close);
                collect_menu_event_keys(&item.submenu, keys);
            }
            menu::Item::RadioGroup(item) => {
                for opt in &item.options {
                    if opt.enabled && opt.visible {
                        insert_event_key(keys, EventKind::ItemClick, &opt.select);
                    }
                }
            }
        }
    }
}

fn collect_view_event_keys<Msg: Clone + Eq + Hash>(view: &Tray<Msg>) -> FxHashSet<EventKey<Msg>> {
    let mut keys = FxHashSet::default();
    collect_menu_event_keys(&view.menu, &mut keys);
    keys
}

struct EventSender<Msg>(Arc<EventQueue<Event<Msg>>>);

impl<Msg> Drop for EventSender<Msg> {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct Inner<T: TrayView> {
    state: T,
    events: EventSender<T::Msg>,
    view_cache: RefCell<Option<Tray<T::Msg>>>,
}

impl<T: TrayView> Inner<T> {
    fn send(&self, event: Event<T::Msg>) {
        self.events.0.send(event);
    }

    fn invalidate_view(&mut self) {
        *self.view_cache.get_mut() = None;
    }

    fn with_view<R>(&self, f: impl FnOnce(&Tray<T::Msg>) -> R) -> R {
        if self.view_cache.borrow().is_none() {
            let view = self.state.view();
            *self.view_cache.borrow_mut() = Some(view);
        }
        let cache = self.view_cache.borrow();
        f(cache.as_ref().expect("view cache was just populated"))
    }
}

fn convert_menu<T>(items: Vec<menu::Item<T::Msg>>) -> Vec<core_menu::MenuItem<Inner<T>>>
where
    T: TrayView,
{
    items.into_iter().map(convert_item::<T>).collect()
}

fn convert_item<T>(item: menu::Item<T::Msg>) -> core_menu::MenuItem<Inner<T>>
where
    T: TrayView,
{
    match item {
        menu::Item::Standard(item) => core_menu::MenuItem::Standard(core_menu::StandardItem {
            label: item.label,
            accessible_desc: item.accessible_desc,
            enabled: item.enabled,
            visible: item.visible,
            icon_name: item.icon_name,
            icon_data: item.icon_data,
            shortcut: item.shortcut,
            disposition: item.disposition,
            activate: Box::new(move |inner: &mut Inner<T>, token| {
                if let Some(msg) = item.activate.clone() {
                    inner.send(Event::ItemClick { msg, token });
                }
                core_menu::mark_default();
            }),
        }),
        menu::Item::Separator => core_menu::MenuItem::Separator,
        menu::Item::Checkmark(item) => core_menu::MenuItem::Checkmark(core_menu::CheckmarkItem {
            label: item.label,
            accessible_desc: item.accessible_desc,
            enabled: item.enabled,
            visible: item.visible,
            checked: item.checked,
            icon_name: item.icon_name,
            icon_data: item.icon_data,
            shortcut: item.shortcut,
            disposition: item.disposition,
            activate: Box::new(move |inner: &mut Inner<T>, token| {
                if let Some(msg) = item.activate.clone() {
                    inner.send(Event::ItemClick { msg, token });
                }
                core_menu::mark_default();
            }),
        }),
        menu::Item::Submenu(item) => {
            let about_to_show_msg = item.about_to_show;
            let open_msg = item.open;
            let close_msg = item.close;
            core_menu::MenuItem::Submenu(core_menu::Submenu {
                label: item.label,
                accessible_desc: item.accessible_desc,
                enabled: item.enabled,
                visible: item.visible,
                icon_name: item.icon_name,
                icon_data: item.icon_data,
                shortcut: item.shortcut,
                disposition: item.disposition,
                about_to_show: Box::new(move |inner: &mut Inner<T>| {
                    if let Some(msg) = about_to_show_msg.clone() {
                        inner.send(Event::MenuAboutToShow { msg });
                    }
                    core_menu::mark_default();
                }),
                open: Box::new(move |inner: &mut Inner<T>| {
                    if let Some(msg) = open_msg.clone() {
                        inner.send(Event::MenuOpen { msg });
                    }
                    core_menu::mark_default();
                }),
                close: Box::new(move |inner: &mut Inner<T>| {
                    if let Some(msg) = close_msg.clone() {
                        inner.send(Event::MenuClose { msg });
                    }
                    core_menu::mark_default();
                }),
                submenu: convert_menu::<T>(item.submenu),
            })
        }
        menu::Item::RadioGroup(item) => {
            let option_ids: Vec<Option<T::Msg>> =
                item.options.iter().map(|opt| opt.select.clone()).collect();
            let selected = option_ids
                .iter()
                .position(|id| id.as_ref() == Some(&item.selected))
                .unwrap_or(option_ids.len());
            core_menu::MenuItem::RadioGroup(core_menu::RadioGroup {
                selected,
                select: Box::new(move |inner: &mut Inner<T>, index, token| {
                    if let Some(msg) = option_ids.get(index).and_then(|id| id.clone()) {
                        inner.send(Event::ItemClick { msg, token });
                    }
                    core_menu::mark_default();
                }),
                options: item
                    .options
                    .into_iter()
                    .map(|opt| core_menu::RadioItem {
                        label: opt.label,
                        accessible_desc: opt.accessible_desc,
                        enabled: opt.enabled,
                        visible: opt.visible,
                        icon_name: opt.icon_name,
                        icon_data: opt.icon_data,
                        shortcut: opt.shortcut,
                        disposition: opt.disposition,
                    })
                    .collect(),
            })
        }
    }
}

impl<T> crate::Tray for Inner<T>
where
    T: TrayView + Send + 'static,
{
    const MENU_ON_ACTIVATE: bool = T::MENU_ON_ACTIVATE;

    fn activate(&mut self, x: i32, y: i32, token: Option<String>) {
        self.send(Event::Activate { x, y, token });
        crate::mark_default::<crate::tray_hook::Activate>();
    }

    fn secondary_activate(&mut self, x: i32, y: i32, token: Option<String>) {
        self.send(Event::SecondaryActivate { x, y, token });
        crate::mark_default::<crate::tray_hook::SecondaryActivate>();
    }

    fn scroll(&mut self, delta: i32, orientation: Orientation, token: Option<String>) {
        self.send(Event::Scroll {
            delta,
            orientation,
            token,
        });
        crate::mark_default::<crate::tray_hook::Scroll>();
    }

    fn id(&self) -> String {
        self.with_view(|v| v.id.clone())
    }

    fn category(&self) -> Category {
        self.with_view(|v| v.category)
    }

    fn title(&self) -> String {
        self.with_view(|v| v.title.clone())
    }

    fn status(&self) -> Status {
        self.with_view(|v| v.status)
    }

    fn window_id(&self) -> i32 {
        self.with_view(|v| v.window_id)
    }

    fn icon_theme_path(&self) -> String {
        self.with_view(|v| v.icon_theme_path.clone())
    }

    fn icon_name(&self) -> String {
        self.with_view(|v| v.icon_name.clone())
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.with_view(|v| v.icon_pixmap.clone())
    }

    fn overlay_icon_name(&self) -> String {
        self.with_view(|v| v.overlay_icon_name.clone())
    }

    fn overlay_icon_pixmap(&self) -> Vec<Icon> {
        self.with_view(|v| v.overlay_icon_pixmap.clone())
    }

    fn attention_icon_name(&self) -> String {
        self.with_view(|v| v.attention_icon_name.clone())
    }

    fn attention_icon_pixmap(&self) -> Vec<Icon> {
        self.with_view(|v| v.attention_icon_pixmap.clone())
    }

    fn attention_movie_name(&self) -> String {
        self.with_view(|v| v.attention_movie_name.clone())
    }

    fn tool_tip(&self) -> ToolTip {
        self.with_view(|v| v.tool_tip.clone())
    }

    fn text_direction(&self) -> TextDirection {
        self.with_view(|v| v.text_direction)
    }

    fn menu(&self) -> Vec<core_menu::MenuItem<Self>> {
        let menu = self.with_view(|v| v.menu.clone());
        convert_menu::<T>(menu)
    }

    fn menu_about_to_show(&mut self) {
        self.send(Event::RootMenuAboutToShow);
        crate::mark_default::<crate::tray_hook::MenuAboutToShow>();
    }

    fn menu_open(&mut self) {
        self.send(Event::RootMenuOpen);
        crate::mark_default::<crate::tray_hook::MenuOpen>();
    }

    fn menu_close(&mut self) {
        self.send(Event::RootMenuClose);
        crate::mark_default::<crate::tray_hook::MenuClose>();
    }

    fn tray_unavailable(&self, reason: Error) -> bool {
        self.send(Event::TrayUnavailable { reason });
        true
    }

    fn tray_available(&self) {
        self.send(Event::TrayAvailable);
    }

    #[cfg(feature = "ayatana")]
    fn icon_accessible_desc(&self) -> String {
        self.with_view(|v| v.icon_accessible_desc.clone())
    }

    #[cfg(feature = "ayatana")]
    fn attention_accessible_desc(&self) -> String {
        self.with_view(|v| v.attention_accessible_desc.clone())
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_label(&self) -> String {
        self.with_view(|v| v.x_ayatana_label.clone())
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_label_guide(&self) -> String {
        self.with_view(|v| v.x_ayatana_label_guide.clone())
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_ordering_index(&self) -> u32 {
        self.with_view(|v| v.x_ayatana_ordering_index)
    }
}

/// Handle to the tray.
pub struct Handle<T: TrayView> {
    inner: crate::Handle<Inner<T>>,
    events: Arc<EventQueue<Event<T::Msg>>>,
    allowed_events: Arc<Mutex<FxHashSet<EventKey<T::Msg>>>>,
}

impl<T: TrayView> Clone for Handle<T> {
    fn clone(&self) -> Self {
        Handle {
            inner: self.inner.clone(),
            events: self.events.clone(),
            allowed_events: self.allowed_events.clone(),
        }
    }
}

impl<T> Handle<T>
where
    T: TrayView + Send + 'static,
{
    /// Receives the next event.
    ///
    /// Returns `None` when the service has been shutdown. Pending events are
    /// discarded once shutdown is finished.
    ///
    /// When the inner queue is full, the oldest event is evicted. So keep polling
    pub async fn recv(&mut self) -> Option<Event<T::Msg>> {
        loop {
            self.events.wait_for_event().await?;
            let allowed_events = self.allowed_events.lock().await;
            let Some(event) = self.events.try_recv() else {
                continue;
            };
            // do not yield after we got event
            // otherwise this Future is not Drop safe
            let valid = match EventKey::from_event(&event) {
                Some(key) => allowed_events.contains(&key),
                None => true,
            };
            drop(allowed_events);
            if valid {
                return Some(event);
            }
        }
    }

    /// Mutates the state and refreshes the tray.
    ///
    /// Returns `None` if the tray service has been shutdown.
    pub async fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        // Serialize event validation with the state and allowed-event update.
        let mut allowed_events = self.allowed_events.lock().await;
        let (result, keys) = self
            .inner
            .update(|inner| {
                let r = f(&mut inner.state);
                inner.invalidate_view();
                let keys = inner.with_view(collect_view_event_keys);
                (r, keys)
            })
            .await?;
        *allowed_events = keys;
        Some(result)
    }

    /// Shutdown the tray service.
    ///
    /// Returns a future that can be used to wait for shutdown to complete.
    pub fn shutdown(&self) -> crate::ShutdownAwaiter {
        self.inner.shutdown()
    }

    /// Returns `true` if the tray service has been shut down.
    pub fn is_stopped(&self) -> bool {
        self.inner.is_stopped()
    }
}

/// Builder to customize tray service.
pub struct TrayServiceBuilder<T: TrayView> {
    tray: T,
    own_name: bool,
    assume_sni_available: bool,
    xdg_token_timeout: Duration,
}

impl<T> TrayServiceBuilder<T>
where
    T: TrayView + Send + 'static,
{
    fn new(tray: T) -> Self {
        Self {
            tray,
            own_name: true,
            assume_sni_available: false,
            xdg_token_timeout: crate::DEFAULT_XDG_TOKEN_TIMEOUT,
        }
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
    /// # use ksni::experimental::{Tray, TrayMethods, TrayView};
    /// # struct MyTray;
    /// # impl TrayView for MyTray {
    /// #     type Msg = ();
    /// #     fn view(&self) -> Tray<()> {
    /// #         Tray { id: "my_tray".into(), ..Default::default() }
    /// #     }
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
    pub fn disable_dbus_name(mut self, disable: bool) -> Self {
        self.own_name = !disable;
        self
    }

    /// Set how long to wait for an XDG activation token before an event callback
    ///
    /// The default is 20ms. This is sufficient for most cases. Do not set this too high,
    /// or users will notice a delay when the host does not provide a token.
    /// When no token arrives in time, callbacks receive `None`.
    pub fn xdg_token_timeout(mut self, timeout: Duration) -> Self {
        self.xdg_token_timeout = timeout;
        self
    }

    /// Assume the system has a working [StatusNotifierItem] implementation
    ///
    /// Useful when your application may start before the desktop environment is fully
    /// initialized. SNI support is assumed to exist but not to have started yet, so the tray may
    /// never appear if it is truly absent.
    ///
    /// When `true`, an [`Error::NoWatcher`] or an [`Error::NoHost`] does not make [`spawn()`] fail
    /// immediately. The two error are reported to [`Event::TrayUnavailable`] instead.
    /// The service stays alive and waits for an SNI, [`Event::TrayAvailable`] is emitted once the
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
    pub fn assume_sni_available(mut self, assume_available: bool) -> Self {
        self.assume_sni_available = assume_available;
        self
    }

    /// Run the tray service in background
    ///
    /// If your application will be running in a sandbox, set [`disable_dbus_name`] first
    ///
    /// [`disable_dbus_name`]: Self::disable_dbus_name
    pub async fn spawn(self) -> Result<Handle<T>, Error> {
        let initial_view = self.tray.view();
        let allowed_events = Arc::new(Mutex::new(collect_view_event_keys(&initial_view)));
        let events = Arc::new(EventQueue::new(EVENT_QUEUE_CAPACITY));
        let inner = Inner {
            state: self.tray,
            events: EventSender(events.clone()),
            view_cache: RefCell::new(Some(initial_view)),
        };

        let builder = crate::TrayMethods::disable_dbus_name(inner, !self.own_name)
            .xdg_token_timeout(self.xdg_token_timeout)
            .assume_sni_available(self.assume_sni_available);
        let inner_handle = builder.spawn().await?;
        Ok(Handle {
            inner: inner_handle,
            events,
            allowed_events,
        })
    }
}

/// Provides methods for [`TrayView`].
#[allow(async_fn_in_trait)]
pub trait TrayMethods: TrayView + Sized + Send + 'static {
    /// Run the tray service in background
    ///
    /// If your application will be running in a sandbox, set [`disable_dbus_name`] first
    ///
    /// [`disable_dbus_name`]: Self::disable_dbus_name
    async fn spawn(self) -> Result<Handle<Self>, Error> {
        TrayServiceBuilder::new(self).spawn().await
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
    /// # use ksni::experimental::{Tray, TrayMethods, TrayView};
    /// # struct MyTray;
    /// # impl TrayView for MyTray {
    /// #     type Msg = ();
    /// #     fn view(&self) -> Tray<()> {
    /// #         Tray { id: "my_tray".into(), ..Default::default() }
    /// #     }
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
    /// immediately. The two error are reported to [`Event::TrayUnavailable`] instead.
    /// The service stays alive and waits for an SNI, [`Event::TrayAvailable`] is emitted once the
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

impl<T> TrayMethods for T where T: TrayView + Sized + Send + 'static {}
