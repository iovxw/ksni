use zbus::OwnedVariant;

use crate::support::dbus::{
    session_connection, sni_proxy, Connection, AYATANA_NEW_LABEL_SIGNAL, AYATANA_PROPERTIES,
    DEFAULT_TIMEOUT,
};
use crate::support::env::{wait_for_item_registration, Env, SpawnOptions, Watcher};
use crate::support::fixtures::TestTray;

/// Without the "ayatana" feature, the extension members must not be part of
/// the `org.kde.StatusNotifierItem` interface.
#[cfg(not(feature = "ayatana"))]
pub fn ayatana_absent<E: Env>() {
    let env = E::new();

    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    {
        let connection = session_connection();
        ayatana_absent_assertions(&connection, &service_name);
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

/// Asserts the Ayatana members are compiled out when the feature is disabled.
#[cfg(not(feature = "ayatana"))]
pub fn ayatana_absent_assertions(connection: &Connection, service_name: &str) {
    let proxy = sni_proxy(connection, service_name);
    let xml = proxy
        .introspect()
        .expect("StatusNotifierItem should be introspectable");

    for property in AYATANA_PROPERTIES {
        assert!(
            !xml.contains(&format!("property name=\"{property}\"")),
            "introspection should not expose {property} without the ayatana feature:\n{xml}"
        );
    }
    assert!(
        !xml.contains(&format!("signal name=\"{AYATANA_NEW_LABEL_SIGNAL}\"")),
        "introspection should not expose {AYATANA_NEW_LABEL_SIGNAL} without the ayatana feature:\n{xml}"
    );

    let error = proxy
        .get_property::<OwnedVariant>("XAyatanaLabel")
        .expect_err("XAyatanaLabel should not be readable without the ayatana feature");
    assert!(
        format!("{error:?}").contains("UnknownProperty"),
        "unexpected error for XAyatanaLabel: {error:?}"
    );
}
