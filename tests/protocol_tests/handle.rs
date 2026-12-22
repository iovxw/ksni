use crate::support::dbus::{wait_until, DEFAULT_TIMEOUT};
use crate::support::env::{wait_for_item_registration, Env, SpawnOptions, Watcher};
use crate::support::fixtures::TestTray;

pub fn tray_service_is_stopped<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    assert!(
        !env.is_service_stopped(&handle),
        "handle should report the service as running"
    );
    env.shutdown_tray(&handle);
    wait_until(
        DEFAULT_TIMEOUT,
        || env.is_service_stopped(&handle),
        "handle should report the service as stopped after shutdown",
    );
    watcher.close();
}

pub fn handle_clone<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    let handle2 = handle.clone();

    env.update_tray(&handle, |t| {
        t.title = "from-original".into();
    })
    .expect("update from original should work");
    env.update_tray(&handle2, |t| {
        t.title = "from-clone".into();
    })
    .expect("update from clone should work");
    assert!(
        !env.is_service_stopped(&handle2),
        "cloned handle should report the service as running"
    );

    env.shutdown_tray(&handle);
    wait_until(
        DEFAULT_TIMEOUT,
        || env.is_service_stopped(&handle2),
        "cloned handle should report the service as stopped after shutdown",
    );
    assert!(
        env.is_service_stopped(&handle),
        "original handle should report the service as stopped after shutdown"
    );
    watcher.close();
}

pub fn update_after_shutdown_returns_none<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| Vec::new());
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    env.shutdown_tray(&handle);
    wait_until(
        DEFAULT_TIMEOUT,
        || env.is_service_stopped(&handle),
        "handle should report the service as stopped after shutdown",
    );
    let result = env.update_tray(&handle, |_| ());
    assert!(result.is_none(), "update after shutdown should return None");
    watcher.close();
}
