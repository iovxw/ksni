use crate::support::dbus::{
    has_owner, session_connection, wait_until, watcher_proxy, Connection, DEFAULT_TIMEOUT,
};
use crate::support::env::{wait_for_item_registration, Env, SpawnOptions, Watcher};
use crate::support::fixtures::{snapshot_events, RegisterItemError, TestTray, UnavailableEvent};

pub fn registration<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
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
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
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
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let err = match env.spawn_tray(tray, SpawnOptions::default()) {
        Ok(_) => panic!("missing watchers must fail without assume_sni_available"),
        Err(err) => err,
    };
    assert!(matches!(err, ksni::Error::NoWatcher));
}

pub fn registration_assume_sni_available<E: Env>() {
    let env = E::new();
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(
            tray,
            SpawnOptions {
                assume_sni_available: true,
                ..Default::default()
            },
        )
        .expect("assume_sni_available should turn a missing watcher into an unavailable state");
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            snapshot_events(&events)
                .unavailable
                .contains(&UnavailableEvent::NoWatcher)
        },
        "NoWatcher tray_unavailable callback",
    );
    env.shutdown_tray(&handle);
}

pub fn registration_no_host<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(false, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let err = match env.spawn_tray(tray, SpawnOptions::default()) {
        Ok(_) => panic!("watchers without hosts should report NoHost"),
        Err(err) => err,
    };
    assert!(matches!(err, ksni::Error::NoHost));
    watcher.close();
}

pub fn registration_no_host_assume_sni_available<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(false, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(
            tray,
            SpawnOptions {
                assume_sni_available: true,
                ..Default::default()
            },
        )
        .expect("assume_sni_available should turn a missing host into an unavailable state");
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            let snapshot = snapshot_events(&events);
            snapshot.available_count == 0
                && snapshot.unavailable.contains(&UnavailableEvent::NoHost)
        },
        "NoHost tray_unavailable callback",
    );
    assert_eq!(
        watcher.registered_items().len(),
        1,
        "item should stay registered while waiting for a host"
    );

    watcher.set_host_registered(true);
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).available_count == 1,
        "tray_available after host registers",
    );

    // A repeated/incorrect host registered signal must not produce a duplicate available callback.
    watcher.emit_host_registered_signal();
    watcher.set_host_registered(false);
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).unavailable.len() >= 2,
        "NoHost tray_unavailable after host disappears",
    );

    watcher.set_host_registered(true);
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).available_count == 2,
        "second tray_available after host returns",
    );

    let snapshot = snapshot_events(&events);
    assert_eq!(snapshot.available_count, 2);
    assert_eq!(
        snapshot.unavailable,
        vec![UnavailableEvent::NoHost, UnavailableEvent::NoHost]
    );

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn registration_no_host_assume_sni_available_stops<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(false, None);
    let (mut tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    tray.continue_on_unavailable = false;
    let handle = env
        .spawn_tray(
            tray,
            SpawnOptions {
                assume_sni_available: true,
                ..Default::default()
            },
        )
        .expect("assume_sni_available should route NoHost to tray_unavailable");
    wait_until(
        DEFAULT_TIMEOUT,
        || env.is_service_stopped(&handle),
        "tray should stop after NoHost tray_unavailable returns false",
    );
    let snapshot = snapshot_events(&events);
    assert_eq!(snapshot.available_count, 0);
    assert!(snapshot.unavailable.contains(&UnavailableEvent::NoHost));
    watcher.close();
}

pub fn registration_assume_sni_available_waits_for_host<E: Env>() {
    let env = E::new();
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(
            tray,
            SpawnOptions {
                assume_sni_available: true,
                ..Default::default()
            },
        )
        .expect("assume_sni_available should start before the watcher exists");
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            snapshot_events(&events)
                .unavailable
                .contains(&UnavailableEvent::NoWatcher)
        },
        "NoWatcher tray_unavailable callback",
    );

    let watcher = Watcher::start(false, None);
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            let snapshot = snapshot_events(&events);
            watcher.registered_items().len() == 1
                && snapshot.unavailable.contains(&UnavailableEvent::NoHost)
        },
        "item registration and NoHost callback for a watcher without a host",
    );
    assert_eq!(snapshot_events(&events).available_count, 0);

    watcher.set_host_registered(true);
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).available_count == 1,
        "tray_available after host registers with the new watcher",
    );

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn registration_fails_on_watcher_error<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(
        true,
        Some(RegisterItemError::InvalidArgs("mock rejection".into())),
    );
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let err = match env.spawn_tray(tray, SpawnOptions::default()) {
        Ok(_) => panic!("watcher registration failures should surface as watcher errors"),
        Err(err) => err,
    };
    assert!(matches!(
        err,
        ksni::Error::Dbus(zbus::Error::FDO(err))
            if matches!(err.as_ref(), zbus::fdo::Error::InvalidArgs(_))
    ));
    watcher.close();
}

pub fn watcher_lifecycle<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let first_registration = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    watcher.close();

    wait_until(
        DEFAULT_TIMEOUT,
        || {
            snapshot_events(&events)
                .unavailable
                .contains(&UnavailableEvent::NoWatcher)
        },
        "NoWatcher tray_unavailable callback",
    );

    let watcher = Watcher::start(true, None);
    let second_registration = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).available_count == 1,
        "tray_available callback",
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
