use std::collections::HashMap;

use zbus::OwnedVariant;

use crate::support::dbus::{
    message_body, properties, session_connection, sni_proxy, spawn_filtered_signal_waiter,
    spawn_signal_waiter, Connection, SignalWaiter, AYATANA_NEW_LABEL_SIGNAL, AYATANA_PROPERTIES,
    DEFAULT_TIMEOUT, PROPERTIES_INTERFACE, SNI_INTERFACE, SNI_PATH,
};
use crate::support::env::{wait_for_item_registration, Env, SpawnOptions, Watcher};
use crate::support::fixtures::TestTray;

/// The "ayatana" feature exports the Ayatana extension properties and signal
/// and keeps them updated, while emitting `XAyatanaNewLabel` only when the
/// label or its guide changes.
#[cfg(feature = "ayatana")]
pub fn ayatana_protocol<E: Env>() {
    let env = E::new();

    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    // The extension members are exported and expose the trait defaults.
    {
        let connection = session_connection();
        ayatana_property_assertions(&connection, &service_name);
    }

    // Changing everything at once: one NewLabel signal carrying both values
    // and one PropertiesChanged containing all five properties.
    let new_label = spawn_signal_waiter(
        &service_name,
        SNI_PATH,
        SNI_INTERFACE,
        AYATANA_NEW_LABEL_SIGNAL,
    );
    let properties_changed = spawn_sni_properties_changed_waiter(&service_name);

    env.update_tray(&handle, mutate_ayatana_properties)
        .expect("tray should still be alive for updates");

    {
        let (label, guide): (String, String) = message_body(new_label.wait(DEFAULT_TIMEOUT));
        assert_eq!(label, "42%");
        assert_eq!(guide, "100%");
        assert_eq!(
            sni_properties_changed_map(properties_changed),
            properties! {
                "IconAccessibleDesc" => "Main icon description",
                "AttentionAccessibleDesc" => "Attention icon description",
                "XAyatanaLabel" => "42%",
                "XAyatanaLabelGuide" => "100%",
                "XAyatanaOrderingIndex" => 7_u32,
            }
        );

        let connection = session_connection();
        ayatana_updated_property_assertions(&connection, &service_name);
    }

    // Changing only the label: the signal still carries the current guide and
    // PropertiesChanged contains only the changed property.
    let new_label = spawn_signal_waiter(
        &service_name,
        SNI_PATH,
        SNI_INTERFACE,
        AYATANA_NEW_LABEL_SIGNAL,
    );
    let properties_changed = spawn_sni_properties_changed_waiter(&service_name);

    env.update_tray(&handle, |tray| tray.x_ayatana_label = "43%".into())
        .expect("tray should still be alive for updates");

    {
        let (label, guide): (String, String) = message_body(new_label.wait(DEFAULT_TIMEOUT));
        assert_eq!(label, "43%");
        assert_eq!(guide, "100%");
        assert_eq!(
            sni_properties_changed_map(properties_changed),
            properties! { "XAyatanaLabel" => "43%" }
        );
    }

    // Changing only the guide: same signal, still carrying the current label.
    let new_label = spawn_signal_waiter(
        &service_name,
        SNI_PATH,
        SNI_INTERFACE,
        AYATANA_NEW_LABEL_SIGNAL,
    );
    let properties_changed = spawn_sni_properties_changed_waiter(&service_name);

    env.update_tray(&handle, |tray| tray.x_ayatana_label_guide = "999%".into())
        .expect("tray should still be alive for updates");

    {
        let (label, guide): (String, String) = message_body(new_label.wait(DEFAULT_TIMEOUT));
        assert_eq!(label, "43%");
        assert_eq!(guide, "999%");
        assert_eq!(
            sni_properties_changed_map(properties_changed),
            properties! { "XAyatanaLabelGuide" => "999%" }
        );
    }

    // Changing only the other extension properties must not emit
    // XAyatanaNewLabel.
    let new_label = spawn_signal_waiter(
        &service_name,
        SNI_PATH,
        SNI_INTERFACE,
        AYATANA_NEW_LABEL_SIGNAL,
    );
    let properties_changed = spawn_sni_properties_changed_waiter(&service_name);

    env.update_tray(&handle, |tray| {
        tray.icon_accessible_desc = "Updated icon description".into();
        tray.attention_accessible_desc = "Updated attention description".into();
        tray.x_ayatana_ordering_index = 9;
    })
    .expect("tray should still be alive for updates");

    {
        new_label.expect_no_signal(DEFAULT_TIMEOUT);
        assert_eq!(
            sni_properties_changed_map(properties_changed),
            properties! {
                "IconAccessibleDesc" => "Updated icon description",
                "AttentionAccessibleDesc" => "Updated attention description",
                "XAyatanaOrderingIndex" => 9_u32,
            }
        );

        let connection = session_connection();
        let proxy = sni_proxy(&connection, &service_name);
        assert_eq!(
            proxy.get_property::<u32>("XAyatanaOrderingIndex").unwrap(),
            9
        );
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

fn mutate_ayatana_properties(tray: &mut TestTray<false>) {
    tray.icon_accessible_desc = "Main icon description".into();
    tray.attention_accessible_desc = "Attention icon description".into();
    tray.x_ayatana_label = "42%".into();
    tray.x_ayatana_label_guide = "100%".into();
    tray.x_ayatana_ordering_index = 7;
}

/// Asserts the Ayatana members are exported and expose the [`ksni::Tray`]
/// defaults while the tray has not been mutated.
#[cfg(feature = "ayatana")]
fn ayatana_property_assertions(connection: &Connection, service_name: &str) {
    let proxy = sni_proxy(connection, service_name);
    let xml = proxy
        .introspect()
        .expect("StatusNotifierItem should be introspectable");

    for property in AYATANA_PROPERTIES {
        assert!(
            xml.contains(&format!("property name=\"{property}\"")),
            "introspection should expose {property}:\n{xml}"
        );
    }
    assert!(
        xml.contains(&format!("signal name=\"{AYATANA_NEW_LABEL_SIGNAL}\"")),
        "introspection should expose {AYATANA_NEW_LABEL_SIGNAL}:\n{xml}"
    );
    assert!(
        xml.contains("arg name=\"label\" type=\"s\""),
        "{AYATANA_NEW_LABEL_SIGNAL} should carry a label argument:\n{xml}"
    );
    assert!(
        xml.contains("arg name=\"guide\" type=\"s\""),
        "{AYATANA_NEW_LABEL_SIGNAL} should carry a guide argument:\n{xml}"
    );

    assert_eq!(
        proxy.get_property::<String>("IconAccessibleDesc").unwrap(),
        ""
    );
    assert_eq!(
        proxy
            .get_property::<String>("AttentionAccessibleDesc")
            .unwrap(),
        ""
    );
    assert_eq!(proxy.get_property::<String>("XAyatanaLabel").unwrap(), "");
    assert_eq!(
        proxy.get_property::<String>("XAyatanaLabelGuide").unwrap(),
        ""
    );
    assert_eq!(
        proxy.get_property::<u32>("XAyatanaOrderingIndex").unwrap(),
        0
    );
}

/// Asserts the values set by [`mutate_ayatana_properties`] are readable.
#[cfg(feature = "ayatana")]
fn ayatana_updated_property_assertions(connection: &Connection, service_name: &str) {
    let proxy = sni_proxy(connection, service_name);
    assert_eq!(
        proxy.get_property::<String>("IconAccessibleDesc").unwrap(),
        "Main icon description"
    );
    assert_eq!(
        proxy
            .get_property::<String>("AttentionAccessibleDesc")
            .unwrap(),
        "Attention icon description"
    );
    assert_eq!(
        proxy.get_property::<String>("XAyatanaLabel").unwrap(),
        "42%"
    );
    assert_eq!(
        proxy.get_property::<String>("XAyatanaLabelGuide").unwrap(),
        "100%"
    );
    assert_eq!(
        proxy.get_property::<u32>("XAyatanaOrderingIndex").unwrap(),
        7
    );
}

#[cfg(feature = "ayatana")]
pub fn spawn_sni_properties_changed_waiter(service_name: &str) -> SignalWaiter {
    spawn_filtered_signal_waiter(
        service_name,
        SNI_PATH,
        PROPERTIES_INTERFACE,
        "PropertiesChanged",
        vec![(0, SNI_INTERFACE.to_string())],
    )
}

/// Waits for a `PropertiesChanged` signal on the SNI interface and returns the
/// changed properties.
#[cfg(feature = "ayatana")]
pub fn sni_properties_changed_map(waiter: SignalWaiter) -> HashMap<String, OwnedVariant> {
    let (interface, changed, invalidated): (String, HashMap<String, OwnedVariant>, Vec<String>) =
        message_body(waiter.wait(DEFAULT_TIMEOUT));
    assert_eq!(interface, SNI_INTERFACE);
    assert!(invalidated.is_empty());
    changed
}
