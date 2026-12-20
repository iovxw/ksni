use std::collections::HashMap;

use ksni::menu::TextDirection;
use ksni::{Category, Status};
use zbus::{OwnedObjectPath, OwnedVariant};

use crate::support::dbus::{
    message_body, properties, session_connection, sni_proxy, spawn_filtered_signal_waiter,
    spawn_signal_waiter, wait_until, Connection, DEFAULT_TIMEOUT, MENU_INTERFACE, MENU_PATH,
    PROPERTIES_INTERFACE, SNI_INTERFACE, SNI_PATH,
};
use crate::support::env::{wait_for_item_registration, Env, SpawnOptions, Watcher};
use crate::support::fixtures::{snapshot_events, CallbackProbe, TestTray};

pub fn status_notifier_item<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    {
        let connection = session_connection();
        sni_property_and_method_assertions(&connection, &service_name, &events);
    }

    let (
        new_title,
        new_icon,
        new_overlay,
        new_attention,
        new_tool_tip,
        new_status,
        new_icon_theme_path,
        sni_properties_changed,
        menu_properties_changed,
    ) = {
        (
            spawn_signal_waiter(&service_name, SNI_PATH, SNI_INTERFACE, "NewTitle"),
            spawn_signal_waiter(&service_name, SNI_PATH, SNI_INTERFACE, "NewIcon"),
            spawn_signal_waiter(&service_name, SNI_PATH, SNI_INTERFACE, "NewOverlayIcon"),
            spawn_signal_waiter(&service_name, SNI_PATH, SNI_INTERFACE, "NewAttentionIcon"),
            spawn_signal_waiter(&service_name, SNI_PATH, SNI_INTERFACE, "NewToolTip"),
            spawn_signal_waiter(&service_name, SNI_PATH, SNI_INTERFACE, "NewStatus"),
            spawn_signal_waiter(&service_name, SNI_PATH, SNI_INTERFACE, "NewIconThemePath"),
            spawn_filtered_signal_waiter(
                &service_name,
                SNI_PATH,
                PROPERTIES_INTERFACE,
                "PropertiesChanged",
                vec![(0, SNI_INTERFACE.to_string())],
            ),
            spawn_filtered_signal_waiter(
                &service_name,
                MENU_PATH,
                PROPERTIES_INTERFACE,
                "PropertiesChanged",
                vec![(0, MENU_INTERFACE.to_string())],
            ),
        )
    };

    env.update_tray(&handle, mutate_sni_properties)
        .expect("tray should still be alive for updates");

    {
        let _: () = message_body(new_title.wait(DEFAULT_TIMEOUT));
        let _: () = message_body(new_icon.wait(DEFAULT_TIMEOUT));
        let _: () = message_body(new_overlay.wait(DEFAULT_TIMEOUT));
        let _: () = message_body(new_attention.wait(DEFAULT_TIMEOUT));
        let _: () = message_body(new_tool_tip.wait(DEFAULT_TIMEOUT));
        let (status,): (String,) = message_body(new_status.wait(DEFAULT_TIMEOUT));
        assert_eq!(status, "NeedsAttention");
        let (icon_theme_path,): (String,) = message_body(new_icon_theme_path.wait(DEFAULT_TIMEOUT));
        assert_eq!(icon_theme_path, "/tmp/mock-icons-updated");

        let (sni_iface, sni_changed, sni_invalidated): (
            String,
            HashMap<String, OwnedVariant>,
            Vec<String>,
        ) = message_body(sni_properties_changed.wait(DEFAULT_TIMEOUT));
        assert_eq!(sni_iface, SNI_INTERFACE);
        assert!(sni_invalidated.is_empty());
        assert_eq!(
            sni_changed,
            properties! {
                "Category" => "Communications",
                "WindowId" => 42_i32,
                "IconThemePath" => "/tmp/mock-icons-updated",
            }
        );

        let (menu_iface, menu_changed, menu_invalidated): (
            String,
            HashMap<String, OwnedVariant>,
            Vec<String>,
        ) = message_body(menu_properties_changed.wait(DEFAULT_TIMEOUT));
        assert_eq!(menu_iface, MENU_INTERFACE);
        assert!(menu_invalidated.is_empty());
        assert_eq!(
            menu_changed,
            properties! {
                "TextDirection" => "rtl",
                "Status" => "notice",
                "IconThemePath" => vec!["/tmp/mock-icons-updated".to_string()],
            }
        );

        let connection = session_connection();
        let proxy = sni_proxy(&connection, &service_name);
        assert_eq!(
            proxy.get_property::<String>("Title").unwrap(),
            "Updated Mock Tray"
        );
        assert_eq!(
            proxy.get_property::<String>("Status").unwrap(),
            "NeedsAttention"
        );
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn non_standard_compatibility<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<true>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    {
        let connection = session_connection();
        let proxy = sni_proxy(&connection, &service_name);

        let item_is_menu: bool = proxy.get_property("ItemIsMenu").unwrap();
        assert!(item_is_menu);

        // menu-only items must not advertise Activate in introspection, otherwise
        // GNOME's AppIndicator extension waits a double-click interval on every click.
        let xml = proxy
            .introspect()
            .expect("StatusNotifierItem should be introspectable");
        assert!(
            !xml.contains("method name=\"Activate\""),
            "menu-only items should not expose Activate:\n{xml}"
        );

        // hosts that call Activate anyway get UnknownMethod
        let activate_err = proxy
            .call::<_, _, ()>("Activate", &(1_i32, 2_i32))
            .expect_err("MENU_ON_ACTIVATE trays should reject Activate calls");
        let activate_err = format!("{activate_err:?}");
        assert!(activate_err.contains("UnknownMethod"));

        // non-standard compatibility behavior: ksni does not implement ContextMenu and reports
        // UnknownMethod instead of trying to render a menu itself.
        let context_err = proxy
            .call::<_, _, ()>("ContextMenu", &(0_i32, 0_i32))
            .expect_err("ContextMenu should not be implemented");
        let context_err = format!("{context_err:?}");
        assert!(context_err.contains("UnknownMethod"));
    };

    // updates must still emit signals when the menu-only interface is served
    let (new_title, properties_changed) = {
        (
            spawn_signal_waiter(&service_name, SNI_PATH, SNI_INTERFACE, "NewTitle"),
            spawn_filtered_signal_waiter(
                &service_name,
                SNI_PATH,
                PROPERTIES_INTERFACE,
                "PropertiesChanged",
                vec![(0, SNI_INTERFACE.to_string())],
            ),
        )
    };
    env.update_tray(&handle, |tray| {
        tray.title = "Updated Mock Tray".into();
        tray.window_id = 42;
    })
    .expect("tray should still be alive for updates");
    {
        let _: () = message_body(new_title.wait(DEFAULT_TIMEOUT));
        let (interface, changed, invalidated): (
            String,
            HashMap<String, OwnedVariant>,
            Vec<String>,
        ) = message_body(properties_changed.wait(DEFAULT_TIMEOUT));
        assert_eq!(interface, SNI_INTERFACE);
        assert!(invalidated.is_empty());
        assert!(changed.contains_key("WindowId"));

        let connection = session_connection();
        let proxy = sni_proxy(&connection, &service_name);
        let title: String = proxy.get_property("Title").unwrap();
        assert_eq!(title, "Updated Mock Tray");
        let window_id: i32 = proxy.get_property("WindowId").unwrap();
        assert_eq!(window_id, 42);
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn default_activate_no_update<E: Env>() {
    let env = E::new();
    use std::cell::Cell;

    struct Tray(Cell<usize>);

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "default-activate-counter".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            self.0.set(self.0.get() + 1);
            Vec::new()
        }
    }

    let watcher = Watcher::start(true, None);
    let tray = Tray(Cell::new(0));
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 1);

    {
        let connection = session_connection();
        let proxy = sni_proxy(&connection, &service_name);
        proxy.call::<_, _, ()>("Activate", &(1_i32, 2_i32)).unwrap();
        proxy
            .call::<_, _, ()>("SecondaryActivate", &(3_i32, 4_i32))
            .unwrap();
        proxy
            .call::<_, _, ()>("Scroll", &(5_i32, "vertical"))
            .unwrap();
    }

    // init(1) + first handle.update side-effect(→2)
    // default activate/secondary_activate/scroll do NOT trigger update_menu(→2)
    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 2);

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn activate_calling_default_hook_triggers_update<E: Env>() {
    let env = E::new();
    use std::cell::Cell;

    struct Tray(Cell<usize>);

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "nested-default-hook-counter".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            self.0.set(self.0.get() + 1);
            Vec::new()
        }

        fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
            // A non-default hook calling a default hook must not make this
            // implementation look like the default one.
            self.menu_open();
        }
    }

    let watcher = Watcher::start(true, None);
    let tray = Tray(Cell::new(0));
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 1);

    {
        let connection = session_connection();
        let proxy = sni_proxy(&connection, &service_name);
        proxy.call::<_, _, ()>("Activate", &(1_i32, 2_i32)).unwrap();
    }

    // init(1) + first handle.update side-effect(→2) + Activate triggers update_menu(→3)
    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 3);

    env.shutdown_tray(&handle);
    watcher.close();
}

fn mutate_sni_properties(tray: &mut TestTray<false>) {
    tray.category = Category::Communications;
    tray.title = "Updated Mock Tray".into();
    tray.status = Status::NeedsAttention;
    tray.window_id = 42;
    tray.icon_theme_path = "/tmp/mock-icons-updated".into();
    tray.icon_name = "main-icon-updated".into();
    tray.overlay_icon_name = "overlay-icon-updated".into();
    tray.attention_icon_name = "attention-icon-updated".into();
    tray.attention_movie_name = "attention-updated.gif".into();
    tray.tool_tip.title = "Updated tooltip".into();
    tray.tool_tip.description = "Updated tooltip description".into();
    tray.text_direction = TextDirection::RightToLeft;
}

fn sni_property_and_method_assertions(
    connection: &Connection,
    service_name: &str,
    events: &CallbackProbe,
) {
    let proxy = sni_proxy(connection, service_name);

    let xml = proxy
        .introspect()
        .expect("StatusNotifierItem should be introspectable");
    assert!(
        xml.contains("method name=\"Activate\""),
        "regular items should expose Activate:\n{xml}"
    );

    let category: String = proxy.get_property("Category").unwrap();
    let id: String = proxy.get_property("Id").unwrap();
    let title: String = proxy.get_property("Title").unwrap();
    let status: String = proxy.get_property("Status").unwrap();
    let window_id: i32 = proxy.get_property("WindowId").unwrap();
    let icon_theme_path: String = proxy.get_property("IconThemePath").unwrap();
    let menu_path: OwnedObjectPath = proxy.get_property("Menu").unwrap();
    let item_is_menu: bool = proxy.get_property("ItemIsMenu").unwrap();
    let icon_name: String = proxy.get_property("IconName").unwrap();
    let icon_pixmap: Vec<(i32, i32, Vec<u8>)> = proxy.get_property("IconPixmap").unwrap();
    let overlay_icon_name: String = proxy.get_property("OverlayIconName").unwrap();
    let overlay_icon_pixmap: Vec<(i32, i32, Vec<u8>)> =
        proxy.get_property("OverlayIconPixmap").unwrap();
    let attention_icon_name: String = proxy.get_property("AttentionIconName").unwrap();
    let attention_icon_pixmap: Vec<(i32, i32, Vec<u8>)> =
        proxy.get_property("AttentionIconPixmap").unwrap();
    let attention_movie_name: String = proxy.get_property("AttentionMovieName").unwrap();
    let tool_tip: (String, Vec<(i32, i32, Vec<u8>)>, String, String) =
        proxy.get_property("ToolTip").unwrap();

    assert_eq!(category, "Hardware");
    assert_eq!(id, "runtime-protocol-tray");
    assert_eq!(title, "Mock Tray");
    assert_eq!(status, "Active");
    assert_eq!(window_id, 7);
    assert_eq!(icon_theme_path, "/tmp/mock-icons");
    assert_eq!(menu_path.as_str(), MENU_PATH);
    assert!(!item_is_menu);
    assert_eq!(icon_name, "main-icon");
    assert_eq!(icon_pixmap, vec![(1, 1, vec![0x11, 0, 0, 0xff])]);
    assert_eq!(overlay_icon_name, "overlay-icon");
    assert_eq!(overlay_icon_pixmap, vec![(1, 1, vec![0x22, 0, 0, 0xff])]);
    assert_eq!(attention_icon_name, "attention-icon");
    assert_eq!(attention_icon_pixmap, vec![(1, 1, vec![0x33, 0, 0, 0xff])]);
    assert_eq!(attention_movie_name, "attention.gif");
    assert_eq!(tool_tip.0, "tooltip-icon");
    assert_eq!(tool_tip.1, vec![(1, 1, vec![0x44, 0, 0, 0xff])]);
    assert_eq!(tool_tip.2, "Mock tooltip");
    assert_eq!(tool_tip.3, "Tooltip description");

    proxy
        .call::<_, _, ()>("Activate", &(10_i32, 20_i32))
        .unwrap();
    proxy
        .call::<_, _, ()>("SecondaryActivate", &(30_i32, 40_i32))
        .unwrap();
    proxy
        .call::<_, _, ()>("ProvideXdgActivationToken", &("test-token",))
        .unwrap();
    proxy
        .call::<_, _, ()>("Scroll", &(7_i32, "horizontal"))
        .unwrap();
    proxy
        .call::<_, _, ()>("Scroll", &(3_i32, "vertical"))
        .unwrap();

    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(events).scrolls.len() == 2,
        "tray method callbacks",
    );
    let snapshot = snapshot_events(events);
    assert_eq!(snapshot.activations, vec![(10, 20)]);
    assert_eq!(snapshot.secondary_activations, vec![(30, 40)]);
    assert_eq!(
        snapshot.scrolls,
        vec![(7, "Horizontal".into()), (3, "Vertical".into())]
    );
}
