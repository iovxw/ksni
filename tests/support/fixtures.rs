//! Mock watcher and tray fixtures shared by the protocol tests.

use std::sync::{Arc, Mutex};

use ksni::menu::{
    CheckmarkItem, Disposition, RadioGroup, RadioItem, StandardItem, Submenu, TextDirection,
};
use ksni::{Category, Icon, MenuItem, Status, ToolTip};

#[derive(Clone, Debug)]
pub enum RegisterItemError {
    InvalidArgs(String),
    Failed(String),
}

impl RegisterItemError {
    pub fn into_fdo_error(self) -> zbus::fdo::Error {
        match self {
            Self::InvalidArgs(message) => zbus::fdo::Error::InvalidArgs(message),
            Self::Failed(message) => zbus::fdo::Error::Failed(message),
        }
    }
}

pub struct WatcherState {
    pub registered_items: Vec<String>,
    pub host_registered: bool,
    pub protocol_version: i32,
    pub register_item_error: Option<RegisterItemError>,
}

pub struct MockWatcher {
    pub state: Arc<Mutex<WatcherState>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl MockWatcher {
    async fn register_status_notifier_item(&self, service: &str) -> zbus::fdo::Result<()> {
        let mut state = self.state.lock().unwrap();
        if let Some(error) = state.register_item_error.clone() {
            return Err(error.into_fdo_error());
        }
        state.registered_items.push(service.to_string());
        Ok(())
    }

    async fn register_status_notifier_host(&self, _service: &str) -> zbus::fdo::Result<()> {
        Ok(())
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> zbus::fdo::Result<Vec<String>> {
        Ok(self.state.lock().unwrap().registered_items.clone())
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> zbus::fdo::Result<bool> {
        Ok(self.state.lock().unwrap().host_registered)
    }

    #[zbus(property)]
    fn protocol_version(&self) -> zbus::fdo::Result<i32> {
        Ok(self.state.lock().unwrap().protocol_version)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnavailableEvent {
    NoWatcher,
    NoHost,
    Error(String),
}

#[derive(Clone, Debug, Default)]
pub struct CallbackLog {
    pub activations: Vec<(i32, i32)>,
    pub secondary_activations: Vec<(i32, i32)>,
    pub scrolls: Vec<(i32, String)>,
    pub menu_clicks: Vec<String>,
    pub menu_opens: Vec<String>,
    pub menu_closes: Vec<String>,
    pub unavailable: Vec<UnavailableEvent>,
    pub available_count: usize,
    /// The `xdg_token` received by the matching event callback, in callback
    /// order.
    pub activation_tokens: Vec<Option<String>>,
    pub secondary_activation_tokens: Vec<Option<String>>,
    pub scroll_tokens: Vec<Option<String>>,
    pub menu_click_tokens: Vec<Option<String>>,
}

pub type CallbackProbe = Arc<Mutex<CallbackLog>>;

pub fn snapshot_events(probe: &CallbackProbe) -> CallbackLog {
    probe.lock().unwrap().clone()
}

pub struct TestTray<const MENU_ON_ACTIVATE: bool> {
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
    pub standard_label: String,
    pub standard_enabled: bool,
    pub standard_visible: bool,
    pub standard_icon_name: String,
    pub standard_icon_data: Vec<u8>,
    pub standard_shortcut: Vec<Vec<String>>,
    pub standard_disposition: Disposition,
    pub checkmark_label: String,
    pub checkmark_checked: bool,
    pub submenu_label: String,
    pub submenu_child_label: String,
    pub extra_submenu_child: bool,
    pub radio_selected: usize,
    pub include_extra_item: bool,
    pub include_separator: bool,
    pub menu_about_to_show_extra: bool,
    pub continue_on_unavailable: bool,
    pub events: CallbackProbe,
}

impl<const MENU_ON_ACTIVATE: bool> TestTray<MENU_ON_ACTIVATE> {
    pub fn new(id: &str) -> (Self, CallbackProbe) {
        let events = Arc::new(Mutex::new(CallbackLog::default()));
        (
            Self {
                id: id.to_string(),
                category: Category::Hardware,
                title: "Mock Tray".into(),
                status: Status::Active,
                window_id: 7,
                icon_theme_path: "/tmp/mock-icons".into(),
                icon_name: "main-icon".into(),
                icon_pixmap: vec![icon(0x11)],
                overlay_icon_name: "overlay-icon".into(),
                overlay_icon_pixmap: vec![icon(0x22)],
                attention_icon_name: "attention-icon".into(),
                attention_icon_pixmap: vec![icon(0x33)],
                attention_movie_name: "attention.gif".into(),
                tool_tip: ToolTip {
                    icon_name: "tooltip-icon".into(),
                    icon_pixmap: vec![icon(0x44)],
                    title: "Mock tooltip".into(),
                    description: "Tooltip description".into(),
                },
                text_direction: TextDirection::LeftToRight,
                #[cfg(feature = "ayatana")]
                icon_accessible_desc: String::new(),
                #[cfg(feature = "ayatana")]
                attention_accessible_desc: String::new(),
                #[cfg(feature = "ayatana")]
                x_ayatana_label: String::new(),
                #[cfg(feature = "ayatana")]
                x_ayatana_label_guide: String::new(),
                #[cfg(feature = "ayatana")]
                x_ayatana_ordering_index: 0,
                standard_label: "Open".into(),
                standard_enabled: true,
                standard_visible: true,
                standard_icon_name: "open-icon".into(),
                standard_icon_data: vec![1, 2, 3, 4],
                standard_shortcut: vec![vec!["Control".into(), "O".into()]],
                standard_disposition: Disposition::Informative,
                checkmark_label: "Pinned".into(),
                checkmark_checked: true,
                submenu_label: "More".into(),
                submenu_child_label: "Nested".into(),
                extra_submenu_child: false,
                radio_selected: 1,
                include_extra_item: false,
                include_separator: false,
                menu_about_to_show_extra: false,
                continue_on_unavailable: true,
                events: events.clone(),
            },
            events,
        )
    }
}

impl<const MENU_ON_ACTIVATE: bool> ksni::Tray for TestTray<MENU_ON_ACTIVATE> {
    const MENU_ON_ACTIVATE: bool = MENU_ON_ACTIVATE;

    fn id(&self) -> String {
        self.id.clone()
    }

    fn activate(&mut self, x: i32, y: i32, token: Option<String>) {
        let mut events = self.events.lock().unwrap();
        events.activations.push((x, y));
        events.activation_tokens.push(token);
    }

    fn secondary_activate(&mut self, x: i32, y: i32, token: Option<String>) {
        let mut events = self.events.lock().unwrap();
        events.secondary_activations.push((x, y));
        events.secondary_activation_tokens.push(token);
    }

    fn scroll(&mut self, delta: i32, orientation: ksni::Orientation, token: Option<String>) {
        let mut events = self.events.lock().unwrap();
        events.scrolls.push((delta, format!("{orientation:?}")));
        events.scroll_tokens.push(token);
    }

    fn category(&self) -> Category {
        self.category
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn status(&self) -> Status {
        self.status
    }

    fn window_id(&self) -> i32 {
        self.window_id
    }

    fn icon_theme_path(&self) -> String {
        self.icon_theme_path.clone()
    }

    fn icon_name(&self) -> String {
        self.icon_name.clone()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon_pixmap.clone()
    }

    fn overlay_icon_name(&self) -> String {
        self.overlay_icon_name.clone()
    }

    fn overlay_icon_pixmap(&self) -> Vec<Icon> {
        self.overlay_icon_pixmap.clone()
    }

    fn attention_icon_name(&self) -> String {
        self.attention_icon_name.clone()
    }

    fn attention_icon_pixmap(&self) -> Vec<Icon> {
        self.attention_icon_pixmap.clone()
    }

    fn attention_movie_name(&self) -> String {
        self.attention_movie_name.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        self.tool_tip.clone()
    }

    fn text_direction(&self) -> TextDirection {
        self.text_direction
    }

    #[cfg(feature = "ayatana")]
    fn icon_accessible_desc(&self) -> String {
        self.icon_accessible_desc.clone()
    }

    #[cfg(feature = "ayatana")]
    fn attention_accessible_desc(&self) -> String {
        self.attention_accessible_desc.clone()
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_label(&self) -> String {
        self.x_ayatana_label.clone()
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_label_guide(&self) -> String {
        self.x_ayatana_label_guide.clone()
    }

    #[cfg(feature = "ayatana")]
    fn x_ayatana_ordering_index(&self) -> u32 {
        self.x_ayatana_ordering_index
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items = vec![
            StandardItem {
                label: self.standard_label.clone(),
                // Empty sends no `accessible-desc`: the protocol tests' property
                // lists stay exactly as they were.
                accessible_desc: String::new(),
                enabled: self.standard_enabled,
                visible: self.standard_visible,
                icon_name: self.standard_icon_name.clone(),
                icon_data: self.standard_icon_data.clone(),
                shortcut: self.standard_shortcut.clone(),
                disposition: self.standard_disposition,
                activate: Box::new(|tray: &mut Self, token| {
                    let mut events = tray.events.lock().unwrap();
                    events.menu_clicks.push("standard".into());
                    events.menu_click_tokens.push(token);
                }),
            }
            .into(),
            CheckmarkItem {
                label: self.checkmark_label.clone(),
                checked: self.checkmark_checked,
                activate: Box::new(|tray: &mut Self, _token| {
                    tray.checkmark_checked = !tray.checkmark_checked;
                    tray.events
                        .lock()
                        .unwrap()
                        .menu_clicks
                        .push("checkmark".into());
                }),
                ..Default::default()
            }
            .into(),
            Submenu {
                label: self.submenu_label.clone(),
                open: Box::new(|tray: &mut Self| {
                    tray.events
                        .lock()
                        .unwrap()
                        .menu_opens
                        .push("submenu".into());
                }),
                close: Box::new(|tray: &mut Self| {
                    tray.events
                        .lock()
                        .unwrap()
                        .menu_closes
                        .push("submenu".into());
                }),
                submenu: {
                    let mut children = vec![StandardItem {
                        label: self.submenu_child_label.clone(),
                        activate: Box::new(|tray: &mut Self, _token| {
                            tray.events
                                .lock()
                                .unwrap()
                                .menu_clicks
                                .push("submenu-child".into());
                        }),
                        ..Default::default()
                    }
                    .into()];
                    if self.extra_submenu_child {
                        children.push(
                            StandardItem {
                                label: "Nested extra".into(),
                                activate: Box::new(|tray: &mut Self, _token| {
                                    tray.events
                                        .lock()
                                        .unwrap()
                                        .menu_clicks
                                        .push("submenu-extra".into());
                                }),
                                ..Default::default()
                            }
                            .into(),
                        );
                    }
                    children
                },
                ..Default::default()
            }
            .into(),
            RadioGroup {
                selected: self.radio_selected,
                select: Box::new(|tray: &mut Self, index, _token| {
                    tray.radio_selected = index;
                    tray.events
                        .lock()
                        .unwrap()
                        .menu_clicks
                        .push(format!("radio:{index}"));
                }),
                options: vec![
                    RadioItem {
                        label: "Mode A".into(),
                        ..Default::default()
                    },
                    RadioItem {
                        label: "Mode B".into(),
                        disposition: Disposition::Warning,
                        ..Default::default()
                    },
                ],
            }
            .into(),
        ];

        if self.include_extra_item {
            items.push(
                StandardItem {
                    label: "Extra".into(),
                    activate: Box::new(|tray: &mut Self, _token| {
                        tray.events.lock().unwrap().menu_clicks.push("extra".into());
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        if self.include_separator {
            items.push(MenuItem::Separator);
        }

        items
    }

    fn menu_about_to_show(&mut self) {
        if self.menu_about_to_show_extra {
            self.include_extra_item = !self.include_extra_item;
        }
    }

    fn tray_available(&self) {
        self.events.lock().unwrap().available_count += 1;
    }

    fn tray_unavailable(&self, reason: ksni::Error) -> bool {
        let event = match reason {
            ksni::Error::NoWatcher => UnavailableEvent::NoWatcher,
            ksni::Error::NoHost => UnavailableEvent::NoHost,
            error => UnavailableEvent::Error(format!("{error:?}")),
        };
        self.events.lock().unwrap().unavailable.push(event);
        self.continue_on_unavailable
    }
}

fn icon(seed: u8) -> Icon {
    Icon {
        width: 1,
        height: 1,
        data: vec![seed, 0, 0, 0xff],
    }
}
