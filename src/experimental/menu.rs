use std::fmt;

pub use crate::menu::{Disposition, TextDirection};

/// Experimental menu item, message-driven.
pub enum Item<Msg = ()> {
    Standard(StandardItem<Msg>),
    Separator,
    Checkmark(CheckmarkItem<Msg>),
    Submenu(Submenu<Msg>),
    RadioGroup(RadioGroup<Msg>),
}

impl<Msg: fmt::Debug> fmt::Debug for Item<Msg> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Item::Standard(item) => f.debug_tuple("Standard").field(item).finish(),
            Item::Separator => f.write_str("Separator"),
            Item::Checkmark(item) => f.debug_tuple("Checkmark").field(item).finish(),
            Item::Submenu(item) => f.debug_tuple("Submenu").field(item).finish(),
            Item::RadioGroup(item) => f.debug_tuple("RadioGroup").field(item).finish(),
        }
    }
}

pub struct StandardItem<Msg = ()> {
    pub label: String,
    pub accessible_desc: String,
    pub enabled: bool,
    pub visible: bool,
    pub icon_name: String,
    pub icon_data: Vec<u8>,
    pub shortcut: Vec<Vec<String>>,
    pub disposition: crate::menu::Disposition,

    /// Emits `Event::MenuActivate { msg, token }` when activated.
    pub activate: Option<Msg>,
}

impl<Msg: fmt::Debug> fmt::Debug for StandardItem<Msg> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StandardItem")
            .field("label", &self.label)
            .field("accessible_desc", &self.accessible_desc)
            .field("enabled", &self.enabled)
            .field("visible", &self.visible)
            .field("icon_name", &self.icon_name)
            .field("icon_data", &format!("<{} bytes>", self.icon_data.len()))
            .field("shortcut", &self.shortcut)
            .field("disposition", &self.disposition)
            .field("activate", &self.activate)
            .finish()
    }
}

impl<Msg> Default for StandardItem<Msg> {
    fn default() -> Self {
        Self {
            label: String::default(),
            accessible_desc: String::default(),
            enabled: true,
            visible: true,
            icon_name: String::default(),
            icon_data: Vec::default(),
            shortcut: Vec::default(),
            disposition: crate::menu::Disposition::Normal,
            activate: None,
        }
    }
}

pub struct CheckmarkItem<Msg = ()> {
    pub label: String,
    pub accessible_desc: String,
    pub enabled: bool,
    pub visible: bool,
    pub checked: bool,
    pub icon_name: String,
    pub icon_data: Vec<u8>,
    pub shortcut: Vec<Vec<String>>,
    pub disposition: crate::menu::Disposition,

    /// Emits `Event::MenuActivate { msg, token }` when activated.
    pub activate: Option<Msg>,
}

impl<Msg: fmt::Debug> fmt::Debug for CheckmarkItem<Msg> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheckmarkItem")
            .field("label", &self.label)
            .field("accessible_desc", &self.accessible_desc)
            .field("enabled", &self.enabled)
            .field("visible", &self.visible)
            .field("checked", &self.checked)
            .field("icon_name", &self.icon_name)
            .field("icon_data", &format!("<{} bytes>", self.icon_data.len()))
            .field("shortcut", &self.shortcut)
            .field("disposition", &self.disposition)
            .field("activate", &self.activate)
            .finish()
    }
}

impl<Msg> Default for CheckmarkItem<Msg> {
    fn default() -> Self {
        Self {
            label: String::default(),
            accessible_desc: String::default(),
            enabled: true,
            visible: true,
            checked: false,
            icon_name: String::default(),
            icon_data: Vec::default(),
            shortcut: Vec::default(),
            disposition: crate::menu::Disposition::Normal,
            activate: None,
        }
    }
}

pub struct Submenu<Msg = ()> {
    pub label: String,
    pub accessible_desc: String,
    pub enabled: bool,
    pub visible: bool,
    pub icon_name: String,
    pub icon_data: Vec<u8>,
    pub shortcut: Vec<Vec<String>>,
    pub disposition: crate::menu::Disposition,

    /// Emits `Event::MenuAboutToShow { msg }`.
    pub about_to_show: Option<Msg>,
    /// Emits `Event::MenuOpen { msg }`.
    pub open: Option<Msg>,
    /// Emits `Event::MenuClose { msg }`.
    pub close: Option<Msg>,

    pub submenu: Vec<Item<Msg>>,
}

impl<Msg: fmt::Debug> fmt::Debug for Submenu<Msg> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Submenu")
            .field("label", &self.label)
            .field("accessible_desc", &self.accessible_desc)
            .field("enabled", &self.enabled)
            .field("visible", &self.visible)
            .field("icon_name", &self.icon_name)
            .field("icon_data", &format!("<{} bytes>", self.icon_data.len()))
            .field("shortcut", &self.shortcut)
            .field("disposition", &self.disposition)
            .field("about_to_show", &self.about_to_show)
            .field("open", &self.open)
            .field("close", &self.close)
            .field("submenu", &self.submenu)
            .finish()
    }
}

impl<Msg> Default for Submenu<Msg> {
    fn default() -> Self {
        Self {
            label: String::default(),
            accessible_desc: String::default(),
            enabled: true,
            visible: true,
            icon_name: String::default(),
            icon_data: Vec::default(),
            shortcut: Vec::default(),
            disposition: crate::menu::Disposition::Normal,
            about_to_show: None,
            open: None,
            close: None,
            submenu: Vec::default(),
        }
    }
}

pub struct RadioGroup<Msg = ()> {
    pub selected: usize,

    /// Emits `Event::MenuSelect { msg, index, token }`.
    pub select: Option<Msg>,

    pub options: Vec<RadioItem>,
}

impl<Msg: fmt::Debug> fmt::Debug for RadioGroup<Msg> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RadioGroup")
            .field("selected", &self.selected)
            .field("select", &self.select)
            .field("options", &self.options)
            .finish()
    }
}

impl<Msg> Default for RadioGroup<Msg> {
    fn default() -> Self {
        Self {
            selected: 0,
            select: None,
            options: Vec::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct RadioItem {
    pub label: String,
    pub accessible_desc: String,
    pub enabled: bool,
    pub visible: bool,
    pub icon_name: String,
    pub icon_data: Vec<u8>,
    pub shortcut: Vec<Vec<String>>,
    pub disposition: crate::menu::Disposition,
}

impl Default for RadioItem {
    fn default() -> Self {
        Self {
            label: String::default(),
            accessible_desc: String::default(),
            enabled: true,
            visible: true,
            icon_name: String::default(),
            icon_data: Vec::default(),
            shortcut: Vec::default(),
            disposition: crate::menu::Disposition::Normal,
        }
    }
}
