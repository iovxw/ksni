//! Types used to construct a menu

use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};

use rustc_hash::FxHashMap;
use serde::Serialize;
use zbus::{OwnedVariant, Str, Type, Variant};

crate::compat::task_local! {
    static IS_DEFAULT: Cell<bool>;
}

/// Mark that a default menu item callback is running.
pub(crate) fn mark_default() {
    let _ = IS_DEFAULT.try_with(|b| b.set(true));
}

/// Run a menu item callback in a fresh scope.
///
/// Returns `true` if a non-default implementation ran, meaning the caller
/// should update.
pub(crate) fn run_hook(f: impl FnOnce()) -> bool {
    IS_DEFAULT.sync_scope(Cell::new(false), || {
        f();
        !IS_DEFAULT.get().get()
    })
}

// pub struct Properties {
//     /// Tells if the menus are in a normal state or they believe that they
//     /// could use some attention.  Cases for showing them would be if help
//     /// were referring to them or they accessors were being highlighted.
//     /// This property can have two values: "normal" in almost all cases and
//     /// "notice" when they should have a higher priority to be shown.
//     pub status: Status,
//     /// A list of directories that should be used for finding icons using
//     /// the icon naming spec.  Idealy there should only be one for the icon
//     /// theme, but additional ones are often added by applications for
//     /// app specific icons.
//     pub icon_theme_path: Vec<String>,
// }

/// Direction of texts
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Type, Serialize)]
#[zbus(signature = "s")]
pub enum TextDirection {
    #[serde(rename = "ltr")]
    LeftToRight,
    #[serde(rename = "rtl")]
    RightToLeft,
}

// The Variant dervie macro can only handle `dict` or `a{sv}` values
// so we impl it manually
impl From<TextDirection> for Variant<'_> {
    fn from(value: TextDirection) -> Self {
        value.to_string().into()
    }
}

impl fmt::Display for TextDirection {
    fn fmt(&self, f: &mut fmt::Formatter) -> Result<(), fmt::Error> {
        self.serialize(f)
    }
}

#[derive(Type, Serialize)]
#[zbus(signature = "s")]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    Normal,
    Notice,
}

// The Variant dervie macro can only handle `dict` or `a{sv}` values
// so we impl it manually
impl From<Status> for Variant<'_> {
    fn from(value: Status) -> Self {
        value.to_string().into()
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter) -> Result<(), fmt::Error> {
        self.serialize(f)
    }
}

/// All types of menu item
///
/// Do not use directly (except [`MenuItem::Separator`]), see examples in top level documents
pub enum MenuItem<T> {
    Standard(StandardItem<T>),
    /// A separator
    Separator,
    Checkmark(CheckmarkItem<T>),
    Submenu(Submenu<T>),
    RadioGroup(RadioGroup<T>),
}

impl<T> fmt::Debug for MenuItem<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            MenuItem::Standard(item) => f.debug_tuple("Standard").field(item).finish(),
            MenuItem::Separator => f.debug_tuple("Separator").finish(),
            MenuItem::Checkmark(item) => f.debug_tuple("Checkmark").field(item).finish(),
            MenuItem::Submenu(item) => f.debug_tuple("Submenu").field(item).finish(),
            MenuItem::RadioGroup(item) => f.debug_tuple("RadioGroup").field(item).finish(),
        }
    }
}

/// Menu item, the standard one
pub struct StandardItem<T> {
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
    pub disposition: Disposition,
    /// Callback invoked when the item is activated
    ///
    /// The first parameter is a mutable reference to the [`crate::Tray`] that
    /// owns this menu. Any changes you make to it inside the callback are
    /// propagated back to the menu after this callback returns.
    ///
    /// The second parameter is the [XDG activation token] provided by the host
    /// for this click, if any. The service waits up to the timeout configured by
    /// [`crate::TrayMethods::xdg_token_timeout`] for it.
    ///
    /// [XDG activation token]: https://wayland.app/protocols/xdg-activation-v1
    ///
    /// The primary purpose of this callback is to notify your application
    /// that the user activated this menu item, so avoid blocking operations
    /// here or the menu will freeze. Hand off work to other places
    /// (e.g., via channels; most unbounded channels provide a non-blocking send)
    /// or `spawn` a new task and keep this callback lightweight. If you need to
    /// update the tray after doing work elsewhere, call [`crate::Handle::update`].
    ///
    /// See the [examples/realworld.rs] for typical usage patterns.
    ///
    /// [examples/realworld.rs]: https://github.com/iovxw/ksni/blob/master/examples/realworld.rs
    pub activate: Box<dyn Fn(&mut T, Option<String>) + Send>,
}

impl<T> fmt::Debug for StandardItem<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("StandardItem")
            .field("label", &self.label)
            .field("accessible_desc", &self.accessible_desc)
            .field("enabled", &self.enabled)
            .field("visible", &self.visible)
            .field("icon_name", &self.icon_name)
            .field("icon_data", &format!("<{} bytes>", self.icon_data.len()))
            .field("shortcut", &self.shortcut)
            .field("disposition", &self.disposition)
            .field(
                "activate",
                &format_args!("<fn @ {:p}>", &*self.activate as *const _),
            )
            .finish()
    }
}

impl<T> Default for StandardItem<T> {
    fn default() -> Self {
        StandardItem {
            label: String::default(),
            accessible_desc: String::default(),
            enabled: true,
            visible: true,
            icon_name: String::default(),
            icon_data: Vec::default(),
            shortcut: Vec::default(),
            disposition: Disposition::Normal,
            activate: Box::new(|_this, _| {
                mark_default();
            }),
        }
    }
}

impl<T> From<StandardItem<T>> for MenuItem<T> {
    fn from(item: StandardItem<T>) -> Self {
        MenuItem::Standard(item)
    }
}

impl<T: 'static> From<StandardItem<T>> for RawMenuItem<T> {
    fn from(item: StandardItem<T>) -> Self {
        Self {
            r#type: ItemType::Standard,
            label: item.label,
            accessible_desc: item.accessible_desc,
            enabled: item.enabled,
            visible: item.visible,
            icon_name: item.icon_name,
            icon_data: item.icon_data,
            shortcut: item.shortcut,
            disposition: item.disposition,
            on_clicked: item.activate,
            ..Default::default()
        }
    }
}

/// Menu item, a container of another menu tree
///
/// Avoid blocking operations in callbacks or the menu will freeze. Hand off
/// work to other places (e.g., via channels; most unbounded channels provide a
/// non-blocking send) or `spawn` a new task and keep callbacks lightweight. If
/// you need to update the tray after doing work elsewhere, call
/// [`crate::Handle::update`].
pub struct Submenu<T> {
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
    pub disposition: Disposition,
    /// Callback invoked when the submenu is about to show
    ///
    /// This is called when the host is prepare to show this submenu.
    /// It can be used to update the submenu contents before the submenu is shown,
    /// but some hosts may call this after or while the submenu is being displayed.
    ///
    /// The order relative to [`Self::open`] is not guaranteed.
    pub about_to_show: Box<dyn Fn(&mut T) + Send>,
    /// Callback invoked when the submenu is opened
    ///
    /// Not all hosts implement this event.
    pub open: Box<dyn Fn(&mut T) + Send>,
    /// Callback invoked when the submenu is closed
    ///
    /// Not all hosts implement this event.
    pub close: Box<dyn Fn(&mut T) + Send>,
    /// List of submenu items
    pub submenu: Vec<MenuItem<T>>,
}

impl<T> fmt::Debug for Submenu<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Submenu")
            .field("label", &self.label)
            .field("accessible_desc", &self.accessible_desc)
            .field("enabled", &self.enabled)
            .field("visible", &self.visible)
            .field("icon_name", &self.icon_name)
            .field("icon_data", &format!("<{} bytes>", self.icon_data.len()))
            .field("shortcut", &self.shortcut)
            .field("disposition", &self.disposition)
            .field(
                "about_to_show",
                &format_args!("<fn @ {:p}>", &*self.about_to_show as *const _),
            )
            .field(
                "open",
                &format_args!("<fn @ {:p}>", &*self.open as *const _),
            )
            .field(
                "close",
                &format_args!("<fn @ {:p}>", &*self.close as *const _),
            )
            .field("submenu", &self.submenu)
            .finish()
    }
}

impl<T> Default for Submenu<T> {
    fn default() -> Self {
        Self {
            label: String::default(),
            accessible_desc: String::default(),
            enabled: true,
            visible: true,
            icon_name: String::default(),
            icon_data: Vec::default(),
            shortcut: Vec::default(),
            disposition: Disposition::Normal,
            about_to_show: Box::new(|_: &mut T| {
                mark_default();
            }),
            open: Box::new(|_this: &mut T| {
                mark_default();
            }),
            close: Box::new(|_this: &mut T| {
                mark_default();
            }),
            submenu: Vec::default(),
        }
    }
}

impl<T> From<Submenu<T>> for MenuItem<T> {
    fn from(item: Submenu<T>) -> Self {
        MenuItem::Submenu(item)
    }
}

impl<T> From<Submenu<T>> for RawMenuItem<T> {
    fn from(item: Submenu<T>) -> Self {
        Self {
            r#type: ItemType::Standard,
            label: item.label,
            accessible_desc: item.accessible_desc,
            enabled: item.enabled,
            visible: item.visible,
            icon_name: item.icon_name,
            icon_data: item.icon_data,
            shortcut: item.shortcut,
            disposition: item.disposition,
            is_submenu: true,
            on_clicked: Box::new(move |_this: &mut T, _| {
                mark_default();
            }),
            on_about_to_show: item.about_to_show,
            on_opened: item.open,
            on_closed: item.close,
            ..Default::default()
        }
    }
}

/// Menu item, but checkable
pub struct CheckmarkItem<T> {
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
    pub disposition: Disposition,
    /// Callback invoked when the item is activated
    ///
    /// The first parameter is a mutable reference to the [`crate::Tray`] that
    /// owns this menu. Any changes you make to it inside the callback are
    /// propagated back to the menu after this callback returns.
    ///
    /// The second parameter is the [XDG activation token] provided by the host
    /// for this click, if any. The service waits up to the timeout configured by
    /// [`crate::TrayMethods::xdg_token_timeout`] for it.
    ///
    /// [XDG activation token]: https://wayland.app/protocols/xdg-activation-v1
    ///
    /// The primary purpose of this callback is to notify your application
    /// that the user activated this menu item, so avoid blocking operations
    /// here or the menu will freeze. Hand off work to other places
    /// (e.g., via channels; most unbounded channels provide a non-blocking send)
    /// or `spawn` a new task and keep this callback lightweight. If you need to
    /// update the tray after doing work elsewhere, call [`crate::Handle::update`].
    ///
    /// # Examples
    /// ```
    /// struct MyTray {
    ///     checked: bool,
    /// }
    /// impl ksni::Tray for MyTray {
    /// #   fn id(&self) -> String { "MyTray".into() }
    ///     fn menu(&self) -> Vec<ksni::menu::MenuItem<Self>> {
    ///         vec![
    ///             ksni::menu::CheckmarkItem {
    ///                 label: "Check me".into(),
    ///                 checked: self.checked,
    ///                 activate: Box::new(|tray: &mut Self, _| {
    ///                     tray.checked = !tray.checked;
    ///                 }),
    ///                 ..Default::default()
    ///             }
    ///             .into(),
    ///         ]
    ///     }
    /// }
    /// ```
    pub activate: Box<dyn Fn(&mut T, Option<String>) + Send>,
}

impl<T> fmt::Debug for CheckmarkItem<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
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
            .field(
                "activate",
                &format_args!("<fn @ {:p}>", &*self.activate as *const _),
            )
            .finish()
    }
}

impl<T> Default for CheckmarkItem<T> {
    fn default() -> Self {
        CheckmarkItem {
            label: String::default(),
            accessible_desc: String::default(),
            enabled: true,
            visible: true,
            checked: false,
            icon_name: String::default(),
            icon_data: Vec::default(),
            shortcut: Vec::default(),
            disposition: Disposition::Normal,
            activate: Box::new(|_this, _| {
                mark_default();
            }),
        }
    }
}

impl<T> From<CheckmarkItem<T>> for MenuItem<T> {
    fn from(item: CheckmarkItem<T>) -> Self {
        MenuItem::Checkmark(item)
    }
}

impl<T: 'static> From<CheckmarkItem<T>> for RawMenuItem<T> {
    fn from(item: CheckmarkItem<T>) -> Self {
        Self {
            r#type: ItemType::Standard,
            label: item.label,
            accessible_desc: item.accessible_desc,
            enabled: item.enabled,
            visible: item.visible,
            icon_name: item.icon_name,
            icon_data: item.icon_data,
            shortcut: item.shortcut,
            toggle_type: ToggleType::Checkmark,
            toggle_state: if item.checked {
                ToggleState::On
            } else {
                ToggleState::Off
            },
            disposition: item.disposition,
            on_clicked: item.activate,
            ..Default::default()
        }
    }
}

/// Menu item, a group of [`RadioItem`]s
pub struct RadioGroup<T> {
    /// Index of the current selected radio item
    pub selected: usize,
    /// Callback invoked when an item is selected
    ///
    /// The first parameter is a mutable reference to the [`crate::Tray`] that
    /// owns this menu. Any changes you make to it inside the callback are
    /// propagated back to the menu after this callback returns.
    ///
    /// The second parameter is the index of the user clicked radio item.
    ///
    /// The third parameter is the [XDG activation token] provided by the host
    /// for this click, if any. The service waits up to the timeout configured by
    /// [`crate::TrayMethods::xdg_token_timeout`] for it.
    ///
    /// [XDG activation token]: https://wayland.app/protocols/xdg-activation-v1
    ///
    /// The primary purpose of this callback is to notify your application
    /// that the user activated this menu item, so avoid blocking operations
    /// here or the menu will freeze. Hand off work to other places
    /// (e.g., via channels; most unbounded channels provide a non-blocking send)
    /// or `spawn` a new task and keep this callback lightweight. If you need to
    /// update the tray after doing work elsewhere, call [`crate::Handle::update`].
    ///
    /// # Examples
    /// ```
    /// struct MyTray {
    ///     selected: usize,
    /// }
    /// impl ksni::Tray for MyTray {
    /// #   fn id(&self) -> String { "MyTray".into() }
    ///     fn menu(&self) -> Vec<ksni::menu::MenuItem<Self>> {
    ///         vec![
    ///             ksni::menu::RadioGroup {
    ///                 selected: self.selected,
    ///                 select: Box::new(|tray: &mut Self, index: usize, _| {
    ///                     tray.selected = index;
    ///                 }),
    ///                 options: vec![
    ///                     ksni::menu::RadioItem {
    ///                         label: "Option 1".into(),
    ///                         ..Default::default()
    ///                     },
    ///                 ],
    ///             }
    ///             .into(),
    ///         ]
    ///     }
    /// }
    /// ```
    pub select: Box<dyn Fn(&mut T, usize, Option<String>) + Send>,
    /// List of radio items
    pub options: Vec<RadioItem>,
}

impl<T> fmt::Debug for RadioGroup<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("RadioGroup")
            .field("selected", &self.selected)
            .field(
                "select",
                &format_args!("<fn @ {:p}>", &*self.select as *const _),
            )
            .field("options", &self.options)
            .finish()
    }
}

impl<T> Default for RadioGroup<T> {
    fn default() -> Self {
        Self {
            selected: 0,
            select: Box::new(|_, _, _| {
                mark_default();
            }),
            options: Default::default(),
        }
    }
}

impl<T> From<RadioGroup<T>> for MenuItem<T> {
    fn from(item: RadioGroup<T>) -> Self {
        MenuItem::RadioGroup(item)
    }
}

/// Not a menu item, but items of [`RadioGroup`]
///
/// See [`RadioGroup`] for details
#[derive(Clone)]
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
    pub disposition: Disposition,
}

impl fmt::Debug for RadioItem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("RadioItem")
            .field("label", &self.label)
            .field("accessible_desc", &self.accessible_desc)
            .field("enabled", &self.enabled)
            .field("visible", &self.visible)
            .field("icon_name", &self.icon_name)
            .field("icon_data", &format!("<{} bytes>", self.icon_data.len()))
            .field("shortcut", &self.shortcut)
            .field("disposition", &self.disposition)
            .finish()
    }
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
            disposition: Disposition::Normal,
        }
    }
}

pub(crate) struct RawMenuItem<T> {
    r#type: ItemType,
    /// Text of the item, except that:
    /// -# two consecutive underscore characters "__" are displayed as a
    /// single underscore,
    /// -# any remaining underscore characters are not displayed at all,
    /// -# the first of those remaining underscore characters (unless it is
    /// the last character in the string) indicates that the following
    /// character is the access key.
    label: String,
    /// Description of the item for assistive technology (`accessible-desc`).
    accessible_desc: String,
    /// Whether the item can be activated or not.
    enabled: bool,
    /// True if the item is visible in the menu.
    visible: bool,
    /// Icon name of the item, following the freedesktop.org icon spec.
    icon_name: String,
    /// PNG data of the icon.
    icon_data: Vec<u8>,
    /// The shortcut of the item. Each array represents the key press
    /// in the list of keypresses. Each list of strings contains a list of
    /// modifiers and then the key that is used. The modifier strings
    /// allowed are: "Control", "Alt", "Shift" and "Super".
    /// - A simple shortcut like Ctrl+S is represented as:
    ///   [["Control", "S"]]
    /// - A complex shortcut like Ctrl+Q, Alt+X is represented as:
    ///   [["Control", "Q"], ["Alt", "X"]]
    shortcut: Vec<Vec<String>>,
    toggle_type: ToggleType,
    /// Describe the current state of a "togglable" item.
    /// Note:
    /// The implementation does not itself handle ensuring that only one
    /// item in a radio group is set to "on", or that a group does not have
    /// "on" and "indeterminate" items simultaneously; maintaining this
    /// policy is up to the toolkit wrappers.
    toggle_state: ToggleState,
    /// How the menuitem feels the information it's displaying to the
    /// user should be presented.
    disposition: Disposition,
    /// Whether this item is a submenu, even if it has no children yet.
    is_submenu: bool,
    /// Callback invoked when the item is clicked.
    pub on_clicked: Box<dyn Fn(&mut T, Option<String>) + Send>,
    /// Callback invoked when the submenu is about to show.
    pub on_about_to_show: Box<dyn Fn(&mut T) + Send>,
    /// Callback invoked when the submenu is opened.
    pub on_opened: Box<dyn Fn(&mut T) + Send>,
    /// Callback invoked when the submenu is closed.
    pub on_closed: Box<dyn Fn(&mut T) + Send>,
}

#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum MenuProperty {
    ChildrenDisplay,
    Type,
    Label,
    AccessibleDesc,
    Enabled,
    Visible,
    IconName,
    IconData,
    Shortcut,
    ToggleType,
    ToggleState,
    Disposition,
}

impl MenuProperty {
    const COUNT: u16 = 12;

    const fn bit(self) -> u16 {
        1 << (self as u16)
    }

    const fn from_index(idx: u16) -> Option<Self> {
        if idx < Self::COUNT {
            // SAFETY: `MenuProperty` is `#[repr(u16)]` and its discriminants
            // are contiguous over 0..COUNT.
            Some(unsafe { std::mem::transmute::<u16, MenuProperty>(idx) })
        } else {
            None
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::ChildrenDisplay => "children-display",
            Self::Type => "type",
            Self::Label => "label",
            Self::AccessibleDesc => "accessible-desc",
            Self::Enabled => "enabled",
            Self::Visible => "visible",
            Self::IconName => "icon-name",
            Self::IconData => "icon-data",
            Self::Shortcut => "shortcut",
            Self::ToggleType => "toggle-type",
            Self::ToggleState => "toggle-state",
            Self::Disposition => "disposition",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "children-display" => Some(Self::ChildrenDisplay),
            "type" => Some(Self::Type),
            "label" => Some(Self::Label),
            "accessible-desc" => Some(Self::AccessibleDesc),
            "enabled" => Some(Self::Enabled),
            "visible" => Some(Self::Visible),
            "icon-name" => Some(Self::IconName),
            "icon-data" => Some(Self::IconData),
            "shortcut" => Some(Self::Shortcut),
            "toggle-type" => Some(Self::ToggleType),
            "toggle-state" => Some(Self::ToggleState),
            "disposition" => Some(Self::Disposition),
            _ => None,
        }
    }
}

impl zbus::Type for MenuProperty {
    const SIGNATURE: &'static zbus::Signature = <&str as zbus::Type>::SIGNATURE;
}

impl zbus::Basic for MenuProperty {
    const SIGNATURE_CHAR: char = <&str as zbus::Basic>::SIGNATURE_CHAR;
    const SIGNATURE_STR: &'static str = <&str as zbus::Basic>::SIGNATURE_STR;
}

impl<'a> From<MenuProperty> for Variant<'a> {
    fn from(value: MenuProperty) -> Self {
        value.as_str().into()
    }
}

impl<'a> TryFrom<Variant<'a>> for MenuProperty {
    type Error = zbus::Error;

    fn try_from(value: Variant<'a>) -> Result<Self, Self::Error> {
        let name = Str::try_from(value)?;
        Self::from_name(name.as_str())
            .ok_or_else(|| zbus::Error::Failure(format!("unknown dbusmenu property: {name}")))
    }
}

impl serde::Serialize for MenuProperty {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for MenuProperty {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let name = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        Self::from_name(&name)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown dbusmenu property: {name}")))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PropertySet(u16);

impl PropertySet {
    pub(crate) const fn empty() -> Self {
        Self(0)
    }

    pub(crate) const fn contains(self, prop: MenuProperty) -> bool {
        self.0 & prop.bit() != 0
    }

    pub(crate) const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = MenuProperty> {
        let mut bits = self.0;
        std::iter::from_fn(move || {
            (bits != 0).then(|| {
                let idx = bits.trailing_zeros() as u16;
                bits &= bits - 1;
                MenuProperty::from_index(idx).expect("invalid PropertySet bit")
            })
        })
    }
}

impl std::ops::Add<MenuProperty> for PropertySet {
    type Output = Self;

    fn add(mut self, rhs: MenuProperty) -> Self::Output {
        self += rhs;
        self
    }
}

impl std::ops::AddAssign<MenuProperty> for PropertySet {
    fn add_assign(&mut self, rhs: MenuProperty) {
        self.0 |= rhs.bit();
    }
}

impl std::ops::Add for PropertySet {
    type Output = Self;

    fn add(mut self, rhs: Self) -> Self::Output {
        self += rhs;
        self
    }
}

impl std::ops::AddAssign for PropertySet {
    fn add_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl std::ops::Sub<MenuProperty> for PropertySet {
    type Output = Self;

    fn sub(mut self, rhs: MenuProperty) -> Self::Output {
        self -= rhs;
        self
    }
}

impl std::ops::SubAssign<MenuProperty> for PropertySet {
    fn sub_assign(&mut self, rhs: MenuProperty) {
        self.0 &= !rhs.bit();
    }
}

impl std::ops::Sub for PropertySet {
    type Output = Self;

    fn sub(mut self, rhs: Self) -> Self::Output {
        self -= rhs;
        self
    }
}

impl std::ops::SubAssign for PropertySet {
    fn sub_assign(&mut self, rhs: Self) {
        self.0 &= !rhs.0;
    }
}

impl zbus::Type for PropertySet {
    const SIGNATURE: &'static zbus::Signature = <Vec<&str> as zbus::Type>::SIGNATURE;
}

impl serde::Serialize for PropertySet {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.len()))?;
        for prop in self.iter() {
            seq.serialize_element(prop.as_str())?;
        }
        seq.end()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct PropertyFilter {
    pub(crate) valid: PropertySet,
    pub(crate) unknown: HashSet<String>,
}

impl PropertyFilter {
    pub(crate) fn is_empty(&self) -> bool {
        self.valid.is_empty() && self.unknown.is_empty()
    }

    pub(crate) fn contains(&self, prop: MenuProperty) -> bool {
        self.is_empty() || self.valid.contains(prop)
    }
}

impl zbus::Type for PropertyFilter {
    const SIGNATURE: &'static zbus::Signature = <Vec<&str> as zbus::Type>::SIGNATURE;
}

impl<'de> serde::Deserialize<'de> for PropertyFilter {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = PropertyFilter;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("an array of dbusmenu property names")
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut filter = PropertyFilter::default();
                while let Some(name) = seq.next_element::<std::borrow::Cow<'de, str>>()? {
                    if let Some(prop) = MenuProperty::from_name(&name) {
                        filter.valid += prop;
                    } else {
                        filter.unknown.insert(name.into_owned());
                    }
                }
                Ok(filter)
            }
        }

        deserializer.deserialize_seq(Visitor)
    }
}

impl<T> fmt::Debug for RawMenuItem<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Item {}", self.label)
    }
}

impl<T> RawMenuItem<T> {
    pub(crate) fn is_submenu(&self) -> bool {
        self.is_submenu
    }

    /// Whether two items are the very same menu entry.
    ///
    /// Only the fields that describe *what* the entry is are compared. The
    /// mutable presentation state (`enabled`, `visible`, `toggle_state`,
    /// `disposition`) is ignored on purpose, so a state change updates the
    /// item in place instead of replacing it.
    ///
    /// A non-empty, unchanged `accessible_desc` anchors identity, so a label
    /// rename alone does not replace the item.
    pub(crate) fn same_item(&self, other: &Self) -> bool {
        if !self.compatible_with(other) {
            return false;
        }

        // A non-empty, unchanged accessible_desc anchors identity, so a label-only
        // change still means the same item.
        let desc_anchors_identity =
            !self.accessible_desc.is_empty() && self.accessible_desc == other.accessible_desc;

        (self.label == other.label || desc_anchors_identity)
            && self.accessible_desc == other.accessible_desc
            && self.icon_name == other.icon_name
            && self.icon_data == other.icon_data
            && self.shortcut == other.shortcut
    }

    /// Whether two items are the same kind of entry, so a property update can
    /// be applied in place (reuse the id) instead of replacing the whole item.
    ///
    /// When this returns `false` the id MUST be replaced. Reporting these
    /// properties through `ItemsPropertiesUpdated` is invalid, implementations
    /// do not handle an item changing its `type`, `toggle-type` or
    /// `children-display` in place. The only valid update is to drop the old id,
    /// insert a new one and emit `LayoutUpdated`.
    pub(crate) fn compatible_with(&self, other: &Self) -> bool {
        self.r#type == other.r#type
            && self.toggle_type == other.toggle_type
            && self.is_submenu == other.is_submenu
    }

    /// > To reduce the amount of DBus traffic, a property should only be returned
    /// > if its value is not the default value.
    pub(crate) fn to_dbus_map(
        &self,
        property_filter: &PropertyFilter,
    ) -> FxHashMap<MenuProperty, OwnedVariant> {
        let mut properties: FxHashMap<MenuProperty, OwnedVariant> = FxHashMap::default();
        if self.is_submenu && property_filter.contains(MenuProperty::ChildrenDisplay) {
            properties.insert(
                MenuProperty::ChildrenDisplay,
                Str::from_static("submenu").into(),
            );
        }

        let default: RawMenuItem<T> = RawMenuItem::default();
        if property_filter.contains(MenuProperty::Type) && self.r#type != default.r#type {
            properties.insert(MenuProperty::Type, OwnedVariant::from(self.r#type));
        }
        if property_filter.contains(MenuProperty::Label) && self.label != default.label {
            properties.insert(
                MenuProperty::Label,
                OwnedVariant::from(Str::from(self.label.clone())),
            );
        }
        if property_filter.contains(MenuProperty::AccessibleDesc)
            && self.accessible_desc != default.accessible_desc
        {
            properties.insert(
                MenuProperty::AccessibleDesc,
                OwnedVariant::from(Str::from(self.accessible_desc.clone())),
            );
        }
        if property_filter.contains(MenuProperty::Enabled) && self.enabled != default.enabled {
            properties.insert(MenuProperty::Enabled, OwnedVariant::from(self.enabled));
        }
        if property_filter.contains(MenuProperty::Visible) && self.visible != default.visible {
            properties.insert(MenuProperty::Visible, OwnedVariant::from(self.visible));
        }
        if property_filter.contains(MenuProperty::IconName) && self.icon_name != default.icon_name {
            properties.insert(
                MenuProperty::IconName,
                OwnedVariant::from(Str::from(self.icon_name.clone())),
            );
        }
        if property_filter.contains(MenuProperty::IconData) && self.icon_data != default.icon_data {
            let variant: OwnedVariant = Variant::from(&self.icon_data)
                .try_into_owned()
                .expect("unreachable: Vec<u8> to OwnedVariant");
            properties.insert(MenuProperty::IconData, variant);
        }
        if property_filter.contains(MenuProperty::Shortcut) && self.shortcut != default.shortcut {
            let variant: OwnedVariant = Variant::from(&self.shortcut)
                .try_into_owned()
                .expect("unreachable: Vec<Vec<String>> to OwnedVariant");
            properties.insert(MenuProperty::Shortcut, variant);
        }
        if property_filter.contains(MenuProperty::ToggleType)
            && self.toggle_type != default.toggle_type
        {
            properties.insert(
                MenuProperty::ToggleType,
                OwnedVariant::from(self.toggle_type),
            );
        }
        if property_filter.contains(MenuProperty::ToggleState)
            && self.toggle_state != default.toggle_state
        {
            properties.insert(
                MenuProperty::ToggleState,
                OwnedVariant::from(self.toggle_state),
            );
        }
        if property_filter.contains(MenuProperty::Disposition)
            && self.disposition != default.disposition
        {
            properties.insert(
                MenuProperty::Disposition,
                OwnedVariant::from(self.disposition),
            );
        }

        properties
    }

    /// Properties that changed between a pair of items sharing an id.
    ///
    /// Both items must be [`Self::compatible_with`] each other: `diff_menu`
    /// only keeps an id when that holds, so the identity properties (`type`,
    /// `toggle-type`, `children-display`) can never change here.
    pub(crate) fn diff(
        &self,
        other: &Self,
    ) -> Option<(FxHashMap<MenuProperty, OwnedVariant>, PropertySet)> {
        debug_assert!(self.compatible_with(other));
        let default = Self::default();
        let mut updated_props: FxHashMap<MenuProperty, OwnedVariant> = FxHashMap::default();
        let mut removed_props = PropertySet::empty();
        if self.label != other.label {
            if other.label == default.label {
                removed_props += MenuProperty::Label;
            } else {
                updated_props.insert(
                    MenuProperty::Label,
                    <OwnedVariant as From<Str>>::from(other.label.clone().into()),
                );
            }
        }
        if self.accessible_desc != other.accessible_desc {
            if other.accessible_desc == default.accessible_desc {
                removed_props += MenuProperty::AccessibleDesc;
            } else {
                updated_props.insert(
                    MenuProperty::AccessibleDesc,
                    <OwnedVariant as From<Str>>::from(other.accessible_desc.clone().into()),
                );
            }
        }
        if self.enabled != other.enabled {
            if other.enabled == default.enabled {
                removed_props += MenuProperty::Enabled;
            } else {
                updated_props.insert(MenuProperty::Enabled, OwnedVariant::from(other.enabled));
            }
        }
        if self.visible != other.visible {
            if other.visible == default.visible {
                removed_props += MenuProperty::Visible;
            } else {
                updated_props.insert(MenuProperty::Visible, OwnedVariant::from(other.visible));
            }
        }
        if self.icon_name != other.icon_name {
            if other.icon_name == default.icon_name {
                removed_props += MenuProperty::IconName;
            } else {
                updated_props.insert(
                    MenuProperty::IconName,
                    <OwnedVariant as From<Str>>::from(other.icon_name.clone().into()),
                );
            }
        }
        if self.icon_data != other.icon_data {
            if other.icon_data == default.icon_data {
                removed_props += MenuProperty::IconData;
            } else {
                updated_props.insert(
                    MenuProperty::IconData,
                    Variant::from(&other.icon_data)
                        .try_into_owned()
                        .expect("unreachable: Vec<u8> to OwnedVariant"),
                );
            }
        }
        if self.shortcut != other.shortcut {
            if other.shortcut == default.shortcut {
                removed_props += MenuProperty::Shortcut;
            } else {
                updated_props.insert(
                    MenuProperty::Shortcut,
                    Variant::from(&other.shortcut)
                        .try_into_owned()
                        .expect("unreachable: Vec<Vec<String>> to OwnedVariant"),
                );
            }
        }
        if self.toggle_state != other.toggle_state {
            if other.toggle_state == default.toggle_state {
                removed_props += MenuProperty::ToggleState;
            } else {
                updated_props.insert(
                    MenuProperty::ToggleState,
                    OwnedVariant::from(other.toggle_state as i32),
                );
            }
        }
        if self.disposition != other.disposition {
            if other.disposition == default.disposition {
                removed_props += MenuProperty::Disposition;
            } else {
                updated_props.insert(MenuProperty::Disposition, other.disposition.into());
            }
        }
        if updated_props.is_empty() && removed_props.is_empty() {
            None
        } else {
            Some((updated_props, removed_props))
        }
    }
}

impl<T> Default for RawMenuItem<T> {
    fn default() -> Self {
        RawMenuItem {
            r#type: ItemType::Standard,
            label: String::default(),
            accessible_desc: String::default(),
            enabled: true,
            visible: true,
            icon_name: String::default(),
            icon_data: Vec::default(),
            shortcut: Vec::default(),
            toggle_type: ToggleType::Null,
            toggle_state: ToggleState::Indeterminate,
            disposition: Disposition::Normal,
            is_submenu: false,
            //submenu: Vec::default(),
            on_clicked: Box::new(|_this: &mut T, _| {
                mark_default();
            }),
            on_about_to_show: Box::new(|_: &mut T| {
                mark_default();
            }),
            on_opened: Box::new(|_this: &mut T| {
                mark_default();
            }),
            on_closed: Box::new(|_this: &mut T| {
                mark_default();
            }),
        }
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum ItemType {
    /// An item which can be clicked to trigger an action or show another menu
    Standard,
    /// A separator
    Separator,
}

impl fmt::Display for ItemType {
    fn fmt(&self, f: &mut fmt::Formatter) -> Result<(), fmt::Error> {
        use ItemType::*;
        match self {
            Standard => f.write_str("standard"),
            Separator => f.write_str("separator"),
        }
    }
}

impl From<ItemType> for OwnedVariant {
    fn from(value: ItemType) -> Self {
        use ItemType::*;
        let s = match value {
            Standard => "standard",
            Separator => "separator",
        };
        Str::from_static(s).into()
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum ToggleType {
    /// Item is an independent togglable item
    Checkmark,
    /// Item is part of a group where only one item can be toggled at a time
    Radio,
    /// Item cannot be toggled
    Null,
}

impl fmt::Display for ToggleType {
    fn fmt(&self, f: &mut fmt::Formatter) -> Result<(), fmt::Error> {
        use ToggleType::*;
        let r = match self {
            Checkmark => "checkmark",
            Radio => "radio",
            Null => "",
        };
        f.write_str(r)
    }
}

impl From<ToggleType> for OwnedVariant {
    fn from(value: ToggleType) -> Self {
        use ToggleType::*;
        let s = match value {
            Checkmark => "checkmark",
            Radio => "radio",
            Null => "",
        };
        Str::from_static(s).into()
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum ToggleState {
    Off = 0,
    On = 1,
    Indeterminate = -1,
}

impl From<ToggleState> for OwnedVariant {
    fn from(value: ToggleState) -> Self {
        (value as i32).into()
    }
}

/// How the menuitem feels the information it's displaying to the
/// user should be presented.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Disposition {
    /// A standard menu item
    Normal,
    /// Providing additional information to the user
    Informative,
    /// Looking at potentially harmful results
    Warning,
    /// Something bad could potentially happen
    Alert,
}

/// Item disposition
impl fmt::Display for Disposition {
    fn fmt(&self, f: &mut fmt::Formatter) -> Result<(), fmt::Error> {
        use Disposition::*;
        let r = match self {
            Normal => "normal",
            Informative => "informative",
            Warning => "warning",
            Alert => "alert",
        };
        f.write_str(r)
    }
}

impl From<Disposition> for OwnedVariant {
    fn from(value: Disposition) -> Self {
        use Disposition::*;
        let s = match value {
            Normal => "normal",
            Informative => "informative",
            Warning => "warning",
            Alert => "alert",
        };
        Str::from_static(s).into()
    }
}

pub(crate) fn menu_flatten<T: 'static>(
    items: Vec<MenuItem<T>>,
) -> Vec<(RawMenuItem<T>, Vec<usize>)> {
    let mut result: Vec<(RawMenuItem<T>, Vec<usize>)> = Vec::with_capacity(items.len() + 1);
    result.push((
        RawMenuItem {
            // The root item is the menu container itself, even when it is empty.
            is_submenu: true,
            ..Default::default()
        },
        Vec::with_capacity(items.len()),
    ));

    // Vec to VecDeque guaranteed O(1) and no alloc
    let mut stack = vec![(VecDeque::from(items), 0)]; // (menu, menu's parent index in result)

    while let Some((mut current_submenu, parent_index)) = stack.pop() {
        while let Some(menu_item) = current_submenu.pop_front() {
            match menu_item {
                MenuItem::Standard(item) => {
                    let index = result.len();
                    result.push((item.into(), Vec::new()));
                    // Add self to parent's submenu
                    result[parent_index].1.push(index);
                }
                MenuItem::Separator => {
                    let item = RawMenuItem {
                        r#type: ItemType::Separator,
                        ..Default::default()
                    };
                    let index = result.len();
                    result.push((item, Vec::new()));
                    result[parent_index].1.push(index);
                }
                MenuItem::Checkmark(item) => {
                    let index = result.len();
                    result.push((item.into(), Vec::new()));
                    result[parent_index].1.push(index);
                }
                MenuItem::Submenu(mut item) => {
                    let submenu = std::mem::replace(&mut item.submenu, Default::default());
                    let index = result.len();
                    result.push((item.into(), Vec::with_capacity(submenu.len())));
                    result[parent_index].1.push(index);
                    if !submenu.is_empty() {
                        stack.push((current_submenu, parent_index));
                        stack.push((VecDeque::from(submenu), index));
                        break;
                    }
                }
                MenuItem::RadioGroup(group) => {
                    let on_selected = Arc::new(Mutex::new(group.select));
                    for (idx, option) in group.options.into_iter().enumerate() {
                        let on_selected = on_selected.clone();
                        let item = RawMenuItem {
                            r#type: ItemType::Standard,
                            label: option.label,
                            accessible_desc: option.accessible_desc,
                            enabled: option.enabled,
                            visible: option.visible,
                            icon_name: option.icon_name,
                            icon_data: option.icon_data,
                            shortcut: option.shortcut,
                            toggle_type: ToggleType::Radio,
                            toggle_state: if idx == group.selected {
                                ToggleState::On
                            } else {
                                ToggleState::Off
                            },
                            disposition: option.disposition,
                            on_clicked: Box::new(move |this: &mut T, token| {
                                (on_selected.lock().unwrap())(this, idx, token);
                            }),
                            ..Default::default()
                        };
                        let index = result.len();
                        result.push((item, Vec::new()));
                        result[parent_index].1.push(index);
                    }
                }
            }
        }
    }

    result
}

#[cfg(test)]
mod test {
    use super::*;

    impl PropertyFilter {
        pub(crate) fn from_names<I, S>(names: I) -> Self
        where
            I: IntoIterator<Item = S>,
            S: AsRef<str>,
        {
            let mut filter = Self::default();
            for name in names {
                if let Some(prop) = MenuProperty::from_name(name.as_ref()) {
                    filter.valid += prop;
                } else {
                    filter.unknown.insert(name.as_ref().to_owned());
                }
            }
            filter
        }
    }

    #[test]
    fn test_accessible_desc_property() {
        fn raw(desc: &str) -> RawMenuItem<()> {
            StandardItem {
                label: "Open".into(),
                accessible_desc: desc.into(),
                ..Default::default()
            }
            .into()
        }
        let desc = |props: &FxHashMap<MenuProperty, OwnedVariant>| {
            props
                .get(&MenuProperty::AccessibleDesc)
                .map(|v| String::try_from(v.try_clone().unwrap()).unwrap())
        };
        // Empty (the default) sends nothing, so existing menus are unchanged.
        assert_eq!(desc(&raw("").to_dbus_map(&PropertyFilter::default())), None);
        let props = raw("Opens the window").to_dbus_map(&PropertyFilter::default());
        assert_eq!(desc(&props).as_deref(), Some("Opens the window"));
        // A property filter that leaves it out drops it.
        assert_eq!(
            desc(&raw("Opens the window").to_dbus_map(&PropertyFilter::from_names(["label"]))),
            None
        );

        // Changing it is reported as an update; clearing it as a removal.
        let (updated, removed) = raw("a").diff(&raw("b")).expect("changed");
        assert_eq!(desc(&updated).as_deref(), Some("b"));
        assert!(removed.is_empty());
        let (updated, removed) = raw("a").diff(&raw("")).expect("cleared");
        assert!(updated.is_empty());
        assert!(removed.contains(MenuProperty::AccessibleDesc));
        assert_eq!(removed.len(), 1);
        assert!(raw("a").diff(&raw("a")).is_none());

        let check: RawMenuItem<()> = CheckmarkItem {
            accessible_desc: "Current choice".into(),
            ..Default::default()
        }
        .into();
        assert_eq!(
            desc(&check.to_dbus_map(&PropertyFilter::default())).as_deref(),
            Some("Current choice")
        );
        let sub: RawMenuItem<()> = Submenu {
            accessible_desc: "More".into(),
            ..Default::default()
        }
        .into();
        assert_eq!(
            desc(&sub.to_dbus_map(&PropertyFilter::default())).as_deref(),
            Some("More")
        );
        // An empty submenu still advertises itself as a submenu.
        assert!(
            sub.to_dbus_map(&PropertyFilter::default())
                .contains_key(&MenuProperty::ChildrenDisplay)
        );

        let flat = menu_flatten(vec![
            RadioGroup::<()> {
                options: vec![RadioItem {
                    label: "A".into(),
                    accessible_desc: "Option A".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }
            .into(),
        ]);
        // index 0 is the root
        assert_eq!(
            desc(&flat[1].0.to_dbus_map(&PropertyFilter::default())).as_deref(),
            Some("Option A")
        );
    }

    #[test]
    fn same_item_compares_identity_and_ignores_state() {
        fn item() -> RawMenuItem<()> {
            StandardItem {
                label: "Open".into(),
                accessible_desc: "Open the file".into(),
                icon_name: "document-open".into(),
                icon_data: vec![1, 2, 3],
                shortcut: vec![vec!["Control".into(), "O".into()]],
                ..Default::default()
            }
            .into()
        }

        let base = item();
        assert!(base.same_item(&item()));

        // Presentation state is not part of the identity.
        let mut stateful = item();
        stateful.enabled = false;
        stateful.visible = false;
        stateful.toggle_state = ToggleState::On;
        stateful.disposition = Disposition::Warning;
        assert!(base.same_item(&stateful));

        // A non-empty, unchanged accessible_desc anchors identity across a label-only
        // rename.
        let mut renamed = item();
        renamed.label = "Close".into();
        assert!(base.same_item(&renamed));

        // The anchor only allows a label change; other identity changes still differ.
        let mut renamed_and_icon_changed = item();
        renamed_and_icon_changed.label = "Close".into();
        renamed_and_icon_changed.icon_name = "document-close".into();
        assert!(!base.same_item(&renamed_and_icon_changed));

        // Without a non-empty desc anchor, a label change is a different item.
        let mut no_desc = item();
        no_desc.accessible_desc.clear();
        let mut renamed_no_desc = item();
        renamed_no_desc.accessible_desc.clear();
        renamed_no_desc.label = "Close".into();
        assert!(!no_desc.same_item(&renamed_no_desc));

        // Every other identity field is compared.
        let mutations: [fn(&mut RawMenuItem<()>); 4] = [
            |item| item.accessible_desc = "Close the file".into(),
            |item| item.icon_name = "document-close".into(),
            |item| item.icon_data = vec![4, 5, 6],
            |item| item.shortcut = vec![vec!["Control".into(), "W".into()]],
        ];
        for mutate in mutations {
            let mut mutated = item();
            mutate(&mut mutated);
            assert!(!base.same_item(&mutated));
        }

        // The entry kind is part of the identity as well.
        let separator = RawMenuItem::<()> {
            r#type: ItemType::Separator,
            label: "Open".into(),
            ..Default::default()
        };
        assert!(!base.same_item(&separator));
        let checkmark: RawMenuItem<()> = CheckmarkItem {
            label: "Open".into(),
            ..Default::default()
        }
        .into();
        assert!(!base.same_item(&checkmark));
        let submenu: RawMenuItem<()> = Submenu {
            label: "Open".into(),
            ..Default::default()
        }
        .into();
        assert!(!base.same_item(&submenu));
    }

    #[test]
    fn test_menu_property_variant_roundtrip() {
        for idx in 0..MenuProperty::COUNT {
            let prop = MenuProperty::from_index(idx).expect("valid property index");
            let variant = Variant::from(prop);
            assert_eq!(MenuProperty::try_from(variant).unwrap(), prop);
        }

        assert!(MenuProperty::try_from(Variant::from("not-a-property")).is_err());
    }

    #[test]
    fn test_enums() {
        assert_eq!(TextDirection::LeftToRight.to_string(), "ltr");
        assert_eq!(TextDirection::RightToLeft.to_string(), "rtl");
    }

    #[test]
    fn test_menu_flatten() {
        let x: Vec<MenuItem<()>> = vec![
            Submenu {
                label: "a".into(),
                submenu: vec![
                    Submenu {
                        label: "a1".into(),
                        submenu: vec![
                            StandardItem {
                                label: "a1.1".into(),
                                ..Default::default()
                            }
                            .into(),
                        ],
                        ..Default::default()
                    }
                    .into(),
                    StandardItem {
                        label: "a2".into(),
                        ..Default::default()
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "b".into(),
                ..Default::default()
            }
            .into(),
            Submenu {
                label: "c".into(),
                submenu: vec![
                    StandardItem {
                        label: "c1".into(),
                        ..Default::default()
                    }
                    .into(),
                    Submenu {
                        label: "c2".into(),
                        submenu: vec![
                            StandardItem {
                                label: "c2.1".into(),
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
        ];

        let r = menu_flatten(x);
        let expect: Vec<(RawMenuItem<()>, Vec<usize>)> = vec![
            (
                RawMenuItem {
                    label: "".into(),
                    ..Default::default()
                },
                vec![1, 5, 6],
            ),
            (
                RawMenuItem {
                    label: "a".into(),
                    ..Default::default()
                },
                vec![2, 4],
            ),
            (
                RawMenuItem {
                    label: "a1".into(),
                    ..Default::default()
                },
                vec![3],
            ),
            (
                RawMenuItem {
                    label: "a1.1".into(),
                    ..Default::default()
                },
                vec![],
            ),
            (
                RawMenuItem {
                    label: "a2".into(),
                    ..Default::default()
                },
                vec![],
            ),
            (
                RawMenuItem {
                    label: "b".into(),
                    ..Default::default()
                },
                vec![],
            ),
            (
                RawMenuItem {
                    label: "c".into(),
                    ..Default::default()
                },
                vec![7, 8],
            ),
            (
                RawMenuItem {
                    label: "c1".into(),
                    ..Default::default()
                },
                vec![],
            ),
            (
                RawMenuItem {
                    label: "c2".into(),
                    ..Default::default()
                },
                vec![9],
            ),
            (
                RawMenuItem {
                    label: "c2.1".into(),
                    ..Default::default()
                },
                vec![],
            ),
        ];
        assert_eq!(r.len(), 10);
        assert_eq!(r[0].1, expect[0].1);
        assert_eq!(r[1].1, expect[1].1);
        assert_eq!(r[2].1, expect[2].1);
        assert_eq!(r[3].1, expect[3].1);
        assert_eq!(r[4].1, expect[4].1);
        assert_eq!(r[5].1, expect[5].1);
        assert_eq!(r[6].1, expect[6].1);
        assert_eq!(r[7].1, expect[7].1);
        assert_eq!(r[8].1, expect[8].1);
        assert_eq!(r[9].1, expect[9].1);
        assert_eq!(r[0].0.label, expect[0].0.label);
        assert_eq!(r[1].0.label, expect[1].0.label);
        assert_eq!(r[2].0.label, expect[2].0.label);
        assert_eq!(r[3].0.label, expect[3].0.label);
        assert_eq!(r[4].0.label, expect[4].0.label);
        assert_eq!(r[5].0.label, expect[5].0.label);
        assert_eq!(r[6].0.label, expect[6].0.label);
        assert_eq!(r[7].0.label, expect[7].0.label);
        assert_eq!(r[8].0.label, expect[8].0.label);
        assert_eq!(r[9].0.label, expect[9].0.label);
    }
}
