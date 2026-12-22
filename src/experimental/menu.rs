use std::fmt;

pub use crate::menu::{Disposition, TextDirection};

/// Experimental menu item, message-driven.
#[derive(Clone)]
pub enum Item<Msg> {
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

#[derive(Clone)]
/// A standard clickable menu item.
pub struct StandardItem<Msg> {
    /// Text of the item, except that:
    /// -# two consecutive underscore characters "__" are displayed as a
    /// single underscore,
    /// -# any remaining underscore characters are not displayed at all,
    /// -# the first of those remaining underscore characters (unless it is
    /// the last character in the string) indicates that the following
    /// character is the access key.
    pub label: String,
    /// Provide a textual description of any information that the icon may
    /// convey. The contents of this property are passed through to
    /// assistive technologies such as the Orca screen reader. The contents
    /// of this property will not be visible in the menu item. If this
    /// property is set, Orca will use this property instead of the label
    /// property.
    ///
    /// This property is defined in libdbusmenu but is not part of the
    /// DBusMenu specification XML, so it may not be widely supported.
    pub accessible_desc: String,
    /// Whether the item can be activated or not.
    pub enabled: bool,
    /// True if the item is visible in the menu.
    pub visible: bool,
    /// Icon name of the item, following the freedesktop.org icon spec.
    pub icon_name: String,
    /// PNG data of the icon.
    pub icon_data: Vec<u8>,
    /// The shortcut of the item. Each array represents the key press
    /// in the list of keypresses. Each list of strings contains a list of
    /// modifiers and then the key that is used. The modifier strings
    /// allowed are: "Control", "Alt", "Shift" and "Super".
    /// - A simple shortcut like Ctrl+S is represented as:
    ///   [["Control", "S"]]
    /// - A complex shortcut like Ctrl+Q, Alt+X is represented as:
    ///   [["Control", "Q"], ["Alt", "X"]]
    pub shortcut: Vec<Vec<String>>,
    /// How the menuitem feels the information it's displaying to the
    /// user should be presented.
    pub disposition: crate::menu::Disposition,

    /// Message emitted as [`crate::experimental::Event::ItemClick`] when the item is activated.
    ///
    /// `None` means no event is emitted.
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

/// A checkable menu item.
#[derive(Clone)]
pub struct CheckmarkItem<Msg> {
    /// Text of the item, except that:
    /// -# two consecutive underscore characters "__" are displayed as a
    /// single underscore,
    /// -# any remaining underscore characters are not displayed at all,
    /// -# the first of those remaining underscore characters (unless it is
    /// the last character in the string) indicates that the following
    /// character is the access key.
    pub label: String,
    /// Provide a textual description of any information that the icon may
    /// convey. The contents of this property are passed through to
    /// assistive technologies such as the Orca screen reader. The contents
    /// of this property will not be visible in the menu item. If this
    /// property is set, Orca will use this property instead of the label
    /// property.
    ///
    /// This property is defined in libdbusmenu but is not part of the
    /// DBusMenu specification XML, so it may not be widely supported.
    pub accessible_desc: String,
    /// Whether the item can be activated or not.
    pub enabled: bool,
    /// True if the item is visible in the menu.
    pub visible: bool,
    /// Whether the item is currently checked.
    pub checked: bool,
    /// Icon name of the item, following the freedesktop.org icon spec.
    pub icon_name: String,
    /// PNG data of the icon.
    pub icon_data: Vec<u8>,
    /// The shortcut of the item. Each array represents the key press
    /// in the list of keypresses. Each list of strings contains a list of
    /// modifiers and then the key that is used. The modifier strings
    /// allowed are: "Control", "Alt", "Shift" and "Super".
    /// - A simple shortcut like Ctrl+S is represented as:
    ///   [["Control", "S"]]
    /// - A complex shortcut like Ctrl+Q, Alt+X is represented as:
    ///   [["Control", "Q"], ["Alt", "X"]]
    pub shortcut: Vec<Vec<String>>,
    /// How the menuitem feels the information it's displaying to the
    /// user should be presented.
    pub disposition: crate::menu::Disposition,

    /// Message emitted as [`crate::experimental::Event::ItemClick`] when the item is activated.
    ///
    /// `None` means no event is emitted.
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

/// A menu item that opens a sub-menu.
#[derive(Clone)]
pub struct Submenu<Msg> {
    /// Text of the item, except that:
    /// -# two consecutive underscore characters "__" are displayed as a
    /// single underscore,
    /// -# any remaining underscore characters are not displayed at all,
    /// -# the first of those remaining underscore characters (unless it is
    /// the last character in the string) indicates that the following
    /// character is the access key.
    pub label: String,
    /// Provide a textual description of any information that the icon may
    /// convey. The contents of this property are passed through to
    /// assistive technologies such as the Orca screen reader. The contents
    /// of this property will not be visible in the menu item. If this
    /// property is set, Orca will use this property instead of the label
    /// property.
    ///
    /// This property is defined in libdbusmenu but is not part of the
    /// DBusMenu specification XML, so it may not be widely supported.
    pub accessible_desc: String,
    /// Whether the item can be activated or not.
    pub enabled: bool,
    /// True if the item is visible in the menu.
    pub visible: bool,
    /// Icon name of the item, following the freedesktop.org icon spec.
    pub icon_name: String,
    /// PNG data of the icon.
    pub icon_data: Vec<u8>,
    /// The shortcut of the item. Each array represents the key press
    /// in the list of keypresses. Each list of strings contains a list of
    /// modifiers and then the key that is used. The modifier strings
    /// allowed are: "Control", "Alt", "Shift" and "Super".
    /// - A simple shortcut like Ctrl+S is represented as:
    ///   [["Control", "S"]]
    /// - A complex shortcut like Ctrl+Q, Alt+X is represented as:
    ///   [["Control", "Q"], ["Alt", "X"]]
    pub shortcut: Vec<Vec<String>>,
    /// How the menuitem feels the information it's displaying to the
    /// user should be presented.
    pub disposition: crate::menu::Disposition,

    /// Message emitted as [`crate::experimental::Event::MenuAboutToShow`] when the submenu is about to show.
    ///
    /// Emitted when the host is preparing to show this submenu.
    ///
    /// This can be used to update the submenu contents before the submenu is shown,
    /// but some hosts may emit this after or while the submenu is being displayed.
    ///
    /// The order relative to `open` is not guaranteed.
    /// `None` means no event is emitted.
    pub about_to_show: Option<Msg>,
    /// Message emitted as [`crate::experimental::Event::MenuOpen`] when the submenu is opened.
    ///
    /// Not all hosts implement this event.
    /// `None` means no event is emitted.
    pub open: Option<Msg>,
    /// Message emitted as [`crate::experimental::Event::MenuClose`] when the submenu is closed.
    ///
    /// Not all hosts implement this event.
    /// `None` means no event is emitted.
    pub close: Option<Msg>,

    /// List of child menu items.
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

/// A group of mutually-exclusive radio options.
#[derive(Clone)]
pub struct RadioGroup<Msg> {
    /// Index of the currently selected radio item.
    pub selected: usize,

    /// Message emitted as [`crate::experimental::Event::OptionSelect`] when an option is selected.
    ///
    /// The event includes the selected item's index and, when available, the XDG activation token.
    /// `None` means no event is emitted.
    pub select: Option<Msg>,

    /// List of radio options.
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

/// A single option inside a [`RadioGroup`].
#[derive(Clone, Debug)]
pub struct RadioItem {
    /// Text of the item, except that:
    /// -# two consecutive underscore characters "__" are displayed as a
    /// single underscore,
    /// -# any remaining underscore characters are not displayed at all,
    /// -# the first of those remaining underscore characters (unless it is
    /// the last character in the string) indicates that the following
    /// character is the access key.
    pub label: String,
    /// Provide a textual description of any information that the icon may
    /// convey. The contents of this property are passed through to
    /// assistive technologies such as the Orca screen reader. The contents
    /// of this property will not be visible in the menu item. If this
    /// property is set, Orca will use this property instead of the label
    /// property.
    ///
    /// This property is defined in libdbusmenu but is not part of the
    /// DBusMenu specification XML, so it may not be widely supported.
    pub accessible_desc: String,
    /// Whether the item can be activated or not.
    pub enabled: bool,
    /// True if the item is visible in the menu.
    pub visible: bool,
    /// Icon name of the item, following the freedesktop.org icon spec.
    pub icon_name: String,
    /// PNG data of the icon.
    pub icon_data: Vec<u8>,
    /// The shortcut of the item. Each array represents the key press
    /// in the list of keypresses. Each list of strings contains a list of
    /// modifiers and then the key that is used. The modifier strings
    /// allowed are: "Control", "Alt", "Shift" and "Super".
    /// - A simple shortcut like Ctrl+S is represented as:
    ///   [["Control", "S"]]
    /// - A complex shortcut like Ctrl+Q, Alt+X is represented as:
    ///   [["Control", "Q"], ["Alt", "X"]]
    pub shortcut: Vec<Vec<String>>,
    /// How the menuitem feels the information it's displaying to the
    /// user should be presented.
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
