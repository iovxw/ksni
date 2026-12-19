use crate::support::dbus::{session_connection, wait_until, watcher_proxy, DEFAULT_TIMEOUT};
use crate::support::env::{wait_for_item_registration, Env, SpawnOptions, Watcher};
use crate::support::fixtures::{snapshot_events, RegisterItemError, TestTray, UnavailableEvent};

pub fn dynamic_watcher_properties<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray");
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    // Mutate watcher state while the tray is running; changes must be
    // immediately visible via D-Bus since the handle shares the same
    // Arc<Mutex<WatcherState>> as the MockWatcher interface.
    watcher.set_protocol_version(42);
    watcher.set_host_registered(false);

    let (protocol_version, host_registered) = {
        let connection = session_connection();
        let proxy = watcher_proxy(&connection);
        let version: i32 = proxy
            .get_property("ProtocolVersion")
            .expect("watcher should expose protocol version");
        let host: bool = proxy
            .get_property("IsStatusNotifierHostRegistered")
            .expect("watcher should expose host registration state");
        (version, host)
    };
    assert_eq!(protocol_version, 42);
    assert!(!host_registered);

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn tray_unavailable_stops_service<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (mut tray, _) = TestTray::<false>::new("runtime-protocol-tray");
    tray.continue_on_unavailable = false;
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    watcher.close();

    wait_until(
        DEFAULT_TIMEOUT,
        || env.is_handle_closed(&handle),
        "tray should stop after tray_unavailable returns false",
    );
}

pub fn watcher_multiple_unavailable_available_cycles<E: Env>() {
    let env = E::new();
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray");
    let mut watcher = Watcher::start(true, None);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    for cycle in 1..=3_usize {
        watcher.close();
        wait_until(
            DEFAULT_TIMEOUT,
            || snapshot_events(&events).unavailable.len() >= cycle,
            "tray_unavailable callback",
        );

        watcher = Watcher::start(true, None);
        wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
        wait_until(
            DEFAULT_TIMEOUT,
            || snapshot_events(&events).available_count >= cycle,
            "tray_available callback",
        );
    }

    let snapshot = snapshot_events(&events);
    assert_eq!(snapshot.unavailable, vec![UnavailableEvent::NoWatcher; 3]);
    assert_eq!(snapshot.available_count, 3);

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn watcher_reregistration_failure<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray");
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    watcher.close();
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            snapshot_events(&events)
                .unavailable
                .contains(&UnavailableEvent::NoWatcher)
        },
        "tray_unavailable after watcher close",
    );

    let watcher = Watcher::start(
        true,
        Some(RegisterItemError::Failed("registration rejected".into())),
    );
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            let snap = snapshot_events(&events);
            snap.unavailable.len() >= 2 && matches!(snap.unavailable[1], UnavailableEvent::Error(_))
        },
        "tray_unavailable with Error reason should be called when re-registration fails",
    );
    assert_eq!(
        snapshot_events(&events).available_count,
        0,
        "failed registration must not report tray_available"
    );

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn watcher_restart_checks_host_registration<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray");
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    watcher.close();
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            let snap = snapshot_events(&events);
            snap.available_count == 0 && snap.unavailable == vec![UnavailableEvent::NoWatcher]
        },
        "NoWatcher tray_unavailable callback",
    );

    let watcher = Watcher::start(false, None);
    wait_until(
        DEFAULT_TIMEOUT,
        || watcher.registered_items().len() == 1,
        "item should register with the restarted watcher",
    );
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            let snap = snapshot_events(&events);
            snap.available_count == 0
                && snap.unavailable == vec![UnavailableEvent::NoWatcher, UnavailableEvent::NoHost]
        },
        "NoHost tray_unavailable callback for the restarted watcher without a host",
    );

    // Property-only updates cover watchers that do not emit host signals.
    watcher.set_host_registered_property_only(true);
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).available_count == 1,
        "tray_available after host registers with the restarted watcher",
    );

    watcher.set_host_registered_property_only(false);
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            let snap = snapshot_events(&events);
            snap.available_count == 1
                && snap.unavailable
                    == vec![
                        UnavailableEvent::NoWatcher,
                        UnavailableEvent::NoHost,
                        UnavailableEvent::NoHost,
                    ]
        },
        "NoHost tray_unavailable callback after host disappears",
    );

    watcher.set_host_registered(true);
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).available_count == 2,
        "tray_available after host returns",
    );

    env.shutdown_tray(&handle);
    watcher.close();
}
