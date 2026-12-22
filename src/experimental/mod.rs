pub mod menu;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossbeam_queue::ArrayQueue;

use crate::compat::Notify;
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

    fn push(&self, event: T) {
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

    async fn recv(&self) -> Option<T> {
        loop {
            // Register before checking to avoid a lost wakeup.
            let wait = self.notify.notified();

            if let Some(event) = self.queue.pop() {
                return Some(event);
            }

            if self.closed.load(Ordering::Acquire) {
                // Drain events that were pushed before close was observed.
                if let Some(event) = self.queue.pop() {
                    return Some(event);
                }
                return None;
            }

            wait.await;
        }
    }
}

pub struct Tray<Msg = ()> {
    // StatusNotifierItem properties
    pub id: String,
    pub category: Category,
    pub title: String,
    pub status: Status,
    pub window_id: i32,
    pub icon_theme_path: String,
    pub icon_name: String,
    pub icon_pixmap: Vec<Icon>,
    pub overlay_icon_name: String,
    pub overlay_icon_pixmap: Vec<Icon>,
    pub attention_icon_name: String,
    pub attention_icon_pixmap: Vec<Icon>,
    pub attention_movie_name: String,
    pub tool_tip: ToolTip,
    pub text_direction: TextDirection,

    pub menu: Vec<menu::Item<Msg>>,

    #[cfg(feature = "ayatana")]
    pub icon_accessible_desc: String,
    #[cfg(feature = "ayatana")]
    pub attention_accessible_desc: String,
    #[cfg(feature = "ayatana")]
    pub x_ayatana_label: String,
    #[cfg(feature = "ayatana")]
    pub x_ayatana_label_guide: String,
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

impl<Msg: std::fmt::Debug> std::fmt::Debug for Tray<Msg> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("Tray");
        d.field("id", &self.id)
            .field("category", &self.category)
            .field("title", &self.title)
            .field("status", &self.status)
            .field("window_id", &self.window_id)
            .field("icon_theme_path", &self.icon_theme_path)
            .field("icon_name", &self.icon_name)
            .field("icon_pixmap", &self.icon_pixmap)
            .field("overlay_icon_name", &self.overlay_icon_name)
            .field("overlay_icon_pixmap", &self.overlay_icon_pixmap)
            .field("attention_icon_name", &self.attention_icon_name)
            .field("attention_icon_pixmap", &self.attention_icon_pixmap)
            .field("attention_movie_name", &self.attention_movie_name)
            .field("tool_tip", &self.tool_tip)
            .field("text_direction", &self.text_direction)
            .field("menu", &self.menu);
        #[cfg(feature = "ayatana")]
        {
            d.field("icon_accessible_desc", &self.icon_accessible_desc)
                .field("attention_accessible_desc", &self.attention_accessible_desc)
                .field("x_ayatana_label", &self.x_ayatana_label)
                .field("x_ayatana_label_guide", &self.x_ayatana_label_guide)
                .field("x_ayatana_ordering_index", &self.x_ayatana_ordering_index);
        }
        d.finish()
    }
}

#[non_exhaustive]
pub enum Event<Msg = ()> {
    // StatusNotifierItem events
    Activate {
        x: i32,
        y: i32,
        token: Option<String>,
    },
    SecondaryActivate {
        x: i32,
        y: i32,
        token: Option<String>,
    },
    Scroll {
        delta: i32,
        orientation: Orientation,
        token: Option<String>,
    },

    RootMenuAboutToShow,
    RootMenuOpen,
    RootMenuClose,

    // Submenu lifecycle (only emitted when the submenu field is Some(msg))
    MenuAboutToShow {
        msg: Msg,
    },
    MenuOpen {
        msg: Msg,
    },
    MenuClose {
        msg: Msg,
    },

    // Menu item actions
    MenuActivate {
        msg: Msg,
        token: Option<String>,
    },
    MenuSelect {
        msg: Msg,
        index: usize,
        token: Option<String>,
    },

    // Service availability
    TrayUnavailable {
        reason: Error,
    },
    TrayAvailable,
}

impl<Msg: std::fmt::Debug> std::fmt::Debug for Event<Msg> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Event::Activate { x, y, token } => f
                .debug_struct("Activate")
                .field("x", x)
                .field("y", y)
                .field("token", token)
                .finish(),
            Event::SecondaryActivate { x, y, token } => f
                .debug_struct("SecondaryActivate")
                .field("x", x)
                .field("y", y)
                .field("token", token)
                .finish(),
            Event::Scroll {
                delta,
                orientation,
                token,
            } => f
                .debug_struct("Scroll")
                .field("delta", delta)
                .field("orientation", orientation)
                .field("token", token)
                .finish(),
            Event::RootMenuAboutToShow => f.write_str("RootMenuAboutToShow"),
            Event::RootMenuOpen => f.write_str("RootMenuOpen"),
            Event::RootMenuClose => f.write_str("RootMenuClose"),
            Event::MenuAboutToShow { msg } => {
                f.debug_struct("MenuAboutToShow").field("msg", msg).finish()
            }
            Event::MenuOpen { msg } => f.debug_struct("MenuOpen").field("msg", msg).finish(),
            Event::MenuClose { msg } => f.debug_struct("MenuClose").field("msg", msg).finish(),
            Event::MenuActivate { msg, token } => f
                .debug_struct("MenuActivate")
                .field("msg", msg)
                .field("token", token)
                .finish(),
            Event::MenuSelect { msg, index, token } => f
                .debug_struct("MenuSelect")
                .field("msg", msg)
                .field("index", index)
                .field("token", token)
                .finish(),
            Event::TrayUnavailable { reason } => f
                .debug_struct("TrayUnavailable")
                .field("reason", reason)
                .finish(),
            Event::TrayAvailable => f.write_str("TrayAvailable"),
        }
    }
}

pub trait TrayView {
    type Msg: Clone + Send + 'static;

    const MENU_ON_ACTIVATE: bool = false;

    fn view(&self) -> Tray<Self::Msg>;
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
}

impl<T: TrayView> Inner<T> {
    fn push(&self, event: Event<T::Msg>) {
        self.events.0.push(event);
    }

    fn view(&self) -> Tray<T::Msg> {
        self.state.view()
    }
}

fn convert_menu<T>(items: Vec<menu::Item<T::Msg>>) -> Vec<core_menu::MenuItem<Inner<T>>>
where
    T: TrayView + Send + 'static,
    T::Msg: Clone + Send + 'static,
{
    items.into_iter().map(convert_item::<T>).collect()
}

fn convert_item<T>(item: menu::Item<T::Msg>) -> core_menu::MenuItem<Inner<T>>
where
    T: TrayView + Send + 'static,
    T::Msg: Clone + Send + 'static,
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
                    inner.push(Event::MenuActivate { msg, token });
                } else {
                    core_menu::mark_default();
                }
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
                    inner.push(Event::MenuActivate { msg, token });
                } else {
                    core_menu::mark_default();
                }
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
                        inner.push(Event::MenuAboutToShow { msg });
                    } else {
                        core_menu::mark_default();
                    }
                }),
                open: Box::new(move |inner: &mut Inner<T>| {
                    if let Some(msg) = open_msg.clone() {
                        inner.push(Event::MenuOpen { msg });
                    } else {
                        core_menu::mark_default();
                    }
                }),
                close: Box::new(move |inner: &mut Inner<T>| {
                    if let Some(msg) = close_msg.clone() {
                        inner.push(Event::MenuClose { msg });
                    } else {
                        core_menu::mark_default();
                    }
                }),
                submenu: convert_menu::<T>(item.submenu),
            })
        }
        menu::Item::RadioGroup(item) => core_menu::MenuItem::RadioGroup(core_menu::RadioGroup {
            selected: item.selected,
            select: Box::new(move |inner: &mut Inner<T>, index, token| {
                if let Some(msg) = item.select.clone() {
                    inner.push(Event::MenuSelect { msg, index, token });
                } else {
                    core_menu::mark_default();
                }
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
        }),
    }
}

impl<T> crate::Tray for Inner<T>
where
    T: TrayView + Send + 'static,
    T::Msg: Clone + Send + 'static,
{
    const MENU_ON_ACTIVATE: bool = T::MENU_ON_ACTIVATE;

    fn activate(&mut self, x: i32, y: i32, token: Option<String>) {
        self.push(Event::Activate { x, y, token });
    }

    fn secondary_activate(&mut self, x: i32, y: i32, token: Option<String>) {
        self.push(Event::SecondaryActivate { x, y, token });
    }

    fn scroll(&mut self, delta: i32, orientation: Orientation, token: Option<String>) {
        self.push(Event::Scroll {
            delta,
            orientation,
            token,
        });
    }

    fn id(&self) -> String {
        self.view().id
    }

    fn category(&self) -> Category {
        self.view().category
    }

    fn title(&self) -> String {
        self.view().title
    }

    fn status(&self) -> Status {
        self.view().status
    }

    fn window_id(&self) -> i32 {
        self.view().window_id
    }

    fn icon_theme_path(&self) -> String {
        self.view().icon_theme_path
    }

    fn icon_name(&self) -> String {
        self.view().icon_name
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.view().icon_pixmap
    }

    fn overlay_icon_name(&self) -> String {
        self.view().overlay_icon_name
    }

    fn overlay_icon_pixmap(&self) -> Vec<Icon> {
        self.view().overlay_icon_pixmap
    }

    fn attention_icon_name(&self) -> String {
        self.view().attention_icon_name
    }

    fn attention_icon_pixmap(&self) -> Vec<Icon> {
        self.view().attention_icon_pixmap
    }

    fn attention_movie_name(&self) -> String {
        self.view().attention_movie_name
    }

    fn tool_tip(&self) -> ToolTip {
        self.view().tool_tip
    }

    fn text_direction(&self) -> TextDirection {
        self.view().text_direction
    }

    fn menu(&self) -> Vec<core_menu::MenuItem<Self>> {
        convert_menu::<T>(self.view().menu)
    }

    fn menu_about_to_show(&mut self) {
        self.push(Event::RootMenuAboutToShow);
    }

    fn menu_open(&mut self) {
        self.push(Event::RootMenuOpen);
    }

    fn menu_close(&mut self) {
        self.push(Event::RootMenuClose);
    }

    fn tray_unavailable(&self, reason: Error) -> bool {
        self.push(Event::TrayUnavailable { reason });
        true
    }

    fn tray_available(&self) {
        self.push(Event::TrayAvailable);
    }

    #[cfg(feature = "ayatana")]
    fn icon_accessible_desc(&self) -> String {
        self.view().icon_accessible_desc
    }

    #[cfg(feature = "ayatana")]
    fn attention_accessible_desc(&self) -> String {
        self.view().attention_accessible_desc
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_label(&self) -> String {
        self.view().x_ayatana_label
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_label_guide(&self) -> String {
        self.view().x_ayatana_label_guide
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_ordering_index(&self) -> u32 {
        self.view().x_ayatana_ordering_index
    }
}

/// Handle to the experimental tray.
pub struct Handle<T: TrayView> {
    inner: crate::Handle<Inner<T>>,
    events: Arc<EventQueue<Event<T::Msg>>>,
}

impl<T> Handle<T>
where
    T: TrayView + Send + 'static,
    T::Msg: Clone + Send + 'static,
{
    pub async fn recv(&mut self) -> Option<Event<T::Msg>> {
        self.events.recv().await
    }

    /// Mutates the owned state and refreshes the tray from `TrayView::view()`.
    pub async fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.inner.update(|inner| f(&mut inner.state)).await
    }

    pub fn shutdown(&self) -> crate::ShutdownAwaiter {
        let awaiter = self.inner.shutdown();
        self.events.close();
        awaiter
    }

    pub fn is_stopped(&self) -> bool {
        self.inner.is_stopped()
    }
}

/// Builder to customize experimental tray service.
pub struct TrayServiceBuilder<T: TrayView> {
    tray: T,
    own_name: bool,
    assume_sni_available: bool,
    xdg_token_timeout: Duration,
}

impl<T> TrayServiceBuilder<T>
where
    T: TrayView + Send + 'static,
    T::Msg: Clone + Send + 'static,
{
    fn new(tray: T) -> Self {
        Self {
            tray,
            own_name: true,
            assume_sni_available: false,
            xdg_token_timeout: crate::DEFAULT_XDG_TOKEN_TIMEOUT,
        }
    }

    pub fn disable_dbus_name(mut self, disable: bool) -> Self {
        self.own_name = !disable;
        self
    }

    pub fn xdg_token_timeout(mut self, timeout: Duration) -> Self {
        self.xdg_token_timeout = timeout;
        self
    }

    pub fn assume_sni_available(mut self, assume_available: bool) -> Self {
        self.assume_sni_available = assume_available;
        self
    }

    pub async fn spawn(self) -> Result<Handle<T>, Error> {
        let events = Arc::new(EventQueue::new(EVENT_QUEUE_CAPACITY));
        let inner = Inner {
            state: self.tray,
            events: EventSender(events.clone()),
        };

        let builder = crate::TrayMethods::disable_dbus_name(inner, !self.own_name)
            .xdg_token_timeout(self.xdg_token_timeout)
            .assume_sni_available(self.assume_sni_available);
        let inner_handle = builder.spawn().await?;
        Ok(Handle {
            inner: inner_handle,
            events,
        })
    }
}

/// Provides methods for [`TrayView`].
#[allow(async_fn_in_trait)]
pub trait TrayMethods: TrayView + Sized + Send + 'static
where
    Self::Msg: Clone + Send + 'static,
{
    fn disable_dbus_name(self, disable: bool) -> TrayServiceBuilder<Self> {
        TrayServiceBuilder::new(self).disable_dbus_name(disable)
    }

    fn xdg_token_timeout(self, timeout: Duration) -> TrayServiceBuilder<Self> {
        TrayServiceBuilder::new(self).xdg_token_timeout(timeout)
    }

    fn assume_sni_available(self, assume_available: bool) -> TrayServiceBuilder<Self> {
        TrayServiceBuilder::new(self).assume_sni_available(assume_available)
    }

    async fn spawn(self) -> Result<Handle<Self>, Error> {
        TrayServiceBuilder::new(self).spawn().await
    }
}

impl<T> TrayMethods for T
where
    T: TrayView + Sized + Send + 'static,
    T::Msg: Clone + Send + 'static,
{
}
