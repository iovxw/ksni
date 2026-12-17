use crate::support::dbus::{
    has_owner, session_connection, wait_until, watcher_proxy, Connection, DEFAULT_TIMEOUT,
};
use crate::support::env::{wait_for_item_registration, Env, SpawnOptions, Watcher};
use crate::support::fixtures::{snapshot_events, RegisterItemError, TestTray};

pub fn registration<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray");
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should register with the mock watcher");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    assert!(service_name.starts_with("org.kde.StatusNotifierItem-"));
    {
        let connection = session_connection();
        registration_and_watcher_assertions(&connection, &service_name);
    };
    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn registration_with_unique_name<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray");
    let handle = env
        .spawn_tray(
            tray,
            SpawnOptions {
                disable_dbus_name: true,
                ..Default::default()
            },
        )
        .expect("tray should register with its unique name when dbus names are disabled");
    let unique_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    assert!(unique_name.starts_with(':'));
    {
        let connection = session_connection();
        assert!(has_owner(&connection, &unique_name));
    };
    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn registration_fails_without_watcher<E: Env>() {
    let env = E::new();
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray");
    let err = match env.spawn_tray(tray, SpawnOptions::default()) {
        Ok(_) => panic!("missing watchers must fail without assume_sni_available"),
        Err(err) => err,
    };
    assert!(matches!(
        err,
        ksni::Error::Watcher(zbus::fdo::Error::ServiceUnknown(_))
    ));
}

pub fn registration_assume_sni_available<E: Env>() {
    let env = E::new();
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray");
    let handle = env
        .spawn_tray(
            tray,
            SpawnOptions {
                assume_sni_available: true,
                ..Default::default()
            },
        )
        .expect("assume_sni_available should turn missing watchers into a soft offline state");
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            snapshot_events(&events)
                .offline
                .iter()
                .any(|entry| entry.contains("ServiceUnknown"))
        },
        "ServiceUnknown watcher_offline callback",
    );
    env.shutdown_tray(&handle);
}

pub fn registration_wont_show<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(false, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray");
    let err = match env.spawn_tray(tray, SpawnOptions::default()) {
        Ok(_) => panic!("watchers without hosts should report WontShow"),
        Err(err) => err,
    };
    assert!(matches!(err, ksni::Error::WontShow));
    watcher.close();
}

pub fn registration_fails_on_watcher_error<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(
        true,
        Some(RegisterItemError::InvalidArgs("mock rejection".into())),
    );
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray");
    let err = match env.spawn_tray(tray, SpawnOptions::default()) {
        Ok(_) => panic!("watcher registration failures should surface as watcher errors"),
        Err(err) => err,
    };
    assert!(matches!(
        err,
        ksni::Error::Watcher(zbus::fdo::Error::InvalidArgs(_))
    ));
    watcher.close();
}

pub fn watcher_lifecycle<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray");
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let first_registration = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    watcher.close();

    wait_until(
        DEFAULT_TIMEOUT,
        || {
            snapshot_events(&events)
                .offline
                .iter()
                .any(|entry| entry.contains("No"))
        },
        "watcher offline callback",
    );

    let watcher = Watcher::start(true, None);
    let second_registration = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).online_count == 1,
        "watcher online callback",
    );
    assert_eq!(first_registration, second_registration);

    env.shutdown_tray(&handle);
    watcher.close();
}

fn registration_and_watcher_assertions(connection: &Connection, service_name: &str) {
    let watcher = watcher_proxy(connection);
    let registered_items: Vec<String> = watcher
        .get_property("RegisteredStatusNotifierItems")
        .expect("watcher should expose registered items");
    assert_eq!(registered_items, vec![service_name.to_string()]);

    let host_registered: bool = watcher
        .get_property("IsStatusNotifierHostRegistered")
        .expect("watcher should expose host registration state");
    assert!(host_registered);

    let protocol_version: i32 = watcher
        .get_property("ProtocolVersion")
        .expect("watcher should expose protocol version");
    assert_eq!(protocol_version, 0);

    assert!(has_owner(connection, service_name));
}
