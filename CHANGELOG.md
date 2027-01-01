# 0.4.1 (unreleased)

## Fixed
- Add a workaround for missing submenu items in libdbusmenu-gtk (#65)
- Property reads no longer suppress pending tray update signals (#54)

# 0.4.0 (2026-12-24)

BREAKING CHANGES

## Removed
- `current_xdg_activation_token()`
  - Token now passed as a parameter.
- `async-io` feature
  - Replaced by `zruntime`, which is the new default runtime used by zbus
    - We switched to it too to minimize dependencies
    - No migration is needed beyond changing the feature name
- `OfflineReason`
  - now use `Error`
- `node` feature and `menu::Node`
- `TrayMethods::spawn_without_dbus_name`
  - Deprecated since v0.3.3

## Changed
- zbus 5 -> 6 (#48) by @jmortlock
- The two runtimes, `tokio` and `zruntime` can now be enabled together and are selected automatically at runtime:
  - Tokio when tokio is running, otherwise zruntime
- Event callbacks now receive the XDG activation token directly as an `Option<String>` parameter:
  - `Tray::activate`, `Tray::secondary_activate` and `Tray::scroll`
  - `StandardItem::activate`, `CheckmarkItem::activate` and `RadioGroup::select`
- Event callbacks now wait for the XDG token before running
  - The wait can be limited by `xdg_token_timeout`
- `SubMenu` -> `Submenu`
- `Handle::is_closed` -> `Handle::is_stopped`
- Tray availability API renames:
  - `Tray::watcher_online` -> `Tray::tray_available`
  - `Tray::watcher_offline` -> `Tray::tray_unavailable`
  - `Error::Watcher` -> `Error::NoWatcher`
  - `Error::WontShow` -> `Error::NoHost`
- `Handle::update` now panic when called in a tray callback, instead of deadlocking
- Reduce unnecessary tray/menu updates
- Protocol: Minimal menu layout updates
  - `LayoutUpdated` is emitted for each submenu instead of the whole menu
  - The old behavior was a workaround for some broken hosts, they are fixed now

## Added
- `accessible_desc` on `StandardItem`, `CheckmarkItem`, `SubMenu` and `RadioItem` (#49) by @puneetx
  - So screen readers can describe an item beyond its label
- `xdg_token_timeout` on `TrayMethods` and `TrayServiceBuilder` (async and blocking)
  - To configure how long event callbacks wait for an XDG activation token. Defaults to 20ms.
- `Tray::menu_open` `Tray::menu_close` `Submenu::open` `Submenu::close` 
- `Submenu::about_to_show`

## Fixed
- Empty submenus now set `children-display = "submenu"`

# 0.3.9 (2026-12-12)

## Fixed
- Property reads no longer suppress pending tray update signals (#54)

# 0.3.8 (2026-11-25)

## Added
- `ayatana` feature, support for the Ayatana StatusNotifierItem extension properties:
  - `Tray::icon_accessible_desc`
  - `Tray::attention_accessible_desc`
  - `Tray::x_ayatana_label` (#42) by @HEXDude
  - `Tray::x_ayatana_label_guide`
  - `Tray::x_ayatana_ordering_index`
- Emit the non-standard `NewIconThemePath` signal when `Tray::icon_theme_path` changes
- `examples/ayatana.rs`

> NOTE: When using Snap, the `ayatana` feature requires snapd >= 2.78.

## Fixed
- Remove gnome-shell-extension-appindicator's click delay for menu-only trays (`Tray::MENU_ON_ACTIVATE`) (#41) by @bmisiak

# 0.3.7 (2026-10-20)

## Added
- `ksni::current_xdg_activation_token`, returns the XDG activation token of the current event

# 0.3.6 (2026-07-15)

## Added
- `Tray::menu_about_to_show`, nothing changes if you don't override this method

# 0.3.5 (2026-06-10)

## Added
- Mocked protocol test suites for StatusNotifierWatcher, StatusNotifierItem, and DBusMenu across tokio, async-io, and blocking runtimes
- Lifetime management for the `async-io` executor to ensure no background thread when all trays stopped
- Allow SubMenu to be nested to an unlimited depth

## Changed
- Report the unsupported `tokio + async-io` feature combination with an explicit compile-time error

## Fixed (spec compliance)
- Correct DBusMenu `GetGroupProperties` behavior on empty `ids`
- Correct DBusMenu `GetLayout` `recursionDepth` (previously returned `recursionDepth + 1`)
- Correct DBusMenu `AboutToShow` and `AboutToShowGroup` argument handling (regression introduced in 0.3)
- Correct DBusMenu status mapping for property updates (regression introduced in 0.3)

## Fixed
- Don't panic when a D-Bus client sends a illegal root menu `clicked` event (`id=0`)

# 0.3.4 (2026-04-10)

## Fixed
- Compatibility with Snap strict confinement (#37) by @sniper1720

# 0.3.3 (2025-12-20)

## Added
- A new transparent builder pattern to configure `spawn` options, which contains:
  - `TrayServiceBuilder`: just a helper
  - `TrayMethods::disable_dbus_name`: replacement for `TrayMethods::spawn_without_dbus_name`
  e.g. `tray.spawn_without_dbus_name()` -> `tray.disable_dbus_name(true).spawn()`
- `TrayMethods::assume_sni_available`: allow you to setup the tray before the desktop environment
  is fully initialized. Thanks to @FrostyCoolSlug
- Blocking version of above API
- More documentation
- More tests

## Changed
- Switch to pastey crate: https://rustsec.org/advisories/RUSTSEC-2024-0436 by @NyCodeGHG

## Deprecated
- `TrayMethods::spawn_without_dbus_name`
- `blocking::TrayMethods::spawn_without_dbus_name`
Will be removed in the next major release.

# 0.3.2 (2025-12-07)

## Fixed
- `ksni::spawn` hang under `async-io` feature
    This is a regression introduced in 34e4161
    `spawn_without_dbus_name` is unaffected
- Deadlock in macro generated properties changed signal
    All `StatusNotifierItem` properties except `Status` are unaffected

# 0.3.1 (2024-12-07)

- Fixed compatibility of `Orientation` with org.kde.StatusNotifierItem, previously only with
  org.freedesktop.StatusNotifierItem
- Documentation updates

# 0.3.0 (2024-12-05)

Replaced dbus-rs with zbus, got async

All methods of `TrayService` have been moved into `TrayMethods`. `TrayMethods` is a trait that is
implemented by default for all `T where T: Tray` ([RFC #445]), so you no longer need to wrap a
`Tray` with `TrayService` to call the spawn method.

The new `spawn` method returns a `Result<Handle, Error>`. Any error during the tray creation is
returned directly. If the spawn succeeds, tray is created. No longer need to impl `watcher_online`
and `watcher_offline` to handle the result of a spawned tray.

The `run` method has been removed, no one's actually using it. With this change, we don't have to
provide a separate method to return the `Handle`, it can be returned directly by the spawn method.

Big thanks to [@lunixbochs](https://github.com/lunixbochs)

[RFC #445]: https://rust-lang.github.io/rfcs/0445-extension-trait-conventions.html

## Added

- `TrayMethods`
- `OfflineReason`, see below #Changed
- `Orientation`
- `blocking::*` for blocking API
- `Tray::MENU_ON_ACTIVATE` for the org.freedesktop.StatusNotifierItem.ItemIsMenu

## Removed

- `TrayService`, see the new `TrayMethods`
- Deprecated methods in 0.2

## Changed

- All methods that should be async are now async
- `Tray` now requires `Send`. If you are using `.spawn`, this won't affect you.
- `Tray::id` is a required method now, default impl removed
- `Tray::scroll(&mut self, i32, &str)` -> `Tray::scroll(&mut self, i32, Orientation)`
- `Tray::watcher_offline` have a new `OfflineReason` argument
- `Tray::watcher_online` or `Tray::watcher_offline` won't be called immediately after tray started,
now only be called after the state of watcher changed

# 0.2.2 (2024-04-27)

## New methods

- `TrayService::run_without_dbus_name`
- `TrayService::spwan_without_dbus_name`

See https://github.com/iovxw/ksni/pull/25 for details
