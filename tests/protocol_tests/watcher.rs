use crate::support::dbus::{session_connection, wait_until, watcher_proxy, DEFAULT_TIMEOUT};
use crate::support::env::{wait_for_item_registration, Env, SpawnOptions, Watcher};
use crate::support::fixtures::{snapshot_events, RegisterItemError, TestTray};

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

pub fn watcher_offline_stops_tray<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (mut tray, _) = TestTray::<false>::new("runtime-protocol-tray");
    tray.continue_on_offline = false;
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    watcher.close();

    wait_until(
        DEFAULT_TIMEOUT,
        || env.is_handle_closed(&handle),
        "tray should stop after watcher_offline returns false",
    );
}

pub fn watcher_multiple_offline_online_cycles<E: Env>() {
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
            || snapshot_events(&events).offline.len() >= cycle,
            "watcher offline callback",
        );

        watcher = Watcher::start(true, None);
        wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
        wait_until(
            DEFAULT_TIMEOUT,
            || snapshot_events(&events).online_count >= cycle,
            "watcher online callback",
        );
    }

    let snapshot = snapshot_events(&events);
    assert_eq!(snapshot.offline.len(), 3);
    assert_eq!(snapshot.online_count, 3);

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
                .offline
                .iter()
                .any(|e| e.contains("No"))
        },
        "watcher offline after close",
    );

    let watcher = Watcher::start(
        true,
        Some(RegisterItemError::Failed("registration rejected".into())),
    );
    wait_until(
        DEFAULT_TIMEOUT,
        || snapshot_events(&events).online_count >= 1,
        "watcher_online should be called when new watcher appears",
    );
    wait_until(
        DEFAULT_TIMEOUT,
        || {
            let snap = snapshot_events(&events);
            snap.offline.len() >= 2 && snap.offline[1].contains("Error")
        },
        "watcher_offline with Error reason should be called when re-registration fails",
    );

    env.shutdown_tray(&handle);
    watcher.close();
}
