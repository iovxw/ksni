use std::time::{Duration, Instant};

use ksni::MenuItem;
use ksni::menu::StandardItem;
use zbus::OwnedVariant;

use crate::support::dbus::{
    Connection, DEFAULT_TIMEOUT, LayoutTuple, decode_layout, find_layout_by_label, menu_proxy,
    session_connection, sni_proxy,
};
use crate::support::env::{Env, SpawnOptions, Watcher, wait_for_item_registration};
use crate::support::fixtures::{CallbackProbe, TestTray, snapshot_events};

fn token_menu(_tray: &TestTray<false>) -> Vec<MenuItem<TestTray<false>>> {
    vec![
        StandardItem {
            label: "Open".into(),
            activate: Box::new(|tray: &mut TestTray<false>, token| {
                let mut events = tray.events.lock().unwrap();
                events.menu_clicks.push("standard".into());
                events.menu_click_tokens.push(token);
            }),
            ..Default::default()
        }
        .into(),
    ]
}

/// Drives the tray the way the reference hosts do and checks that every event
/// callback receives the token for its own event. See
/// `xdg_activation_token_assertions` in this module for the exact sequences.
pub fn xdg_activation_token<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), token_menu);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    {
        let connection = session_connection();
        xdg_activation_token_assertions(&connection, &service_name, &events);
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

/// Drives `EventGroup` the way hosts batch menu events and checks the XDG
/// activation token attribution. See `xdg_activation_token_group_assertions`
/// in this module for the exact sequences.
pub fn xdg_activation_token_group<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), token_menu);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    {
        let connection = session_connection();
        xdg_activation_token_group_assertions(&connection, &service_name, &events);
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

/// Checks that `xdg_token_timeout` is configurable and that a token arriving
/// during the wait wakes up the event.
pub fn xdg_activation_token_timeout<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), token_menu);
    let handle = env
        .spawn_tray(
            tray,
            SpawnOptions {
                xdg_token_timeout: Some(Duration::from_secs(1)),
                ..Default::default()
            },
        )
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    {
        let connection = session_connection();
        xdg_activation_token_timeout_assertions(
            &connection,
            &service_name,
            &events,
            Duration::from_secs(1),
        );
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

/// Drives the tray the way real hosts do and checks that every event callback
/// receives the token for its own event.
///
/// The call order mirrors the reference implementations:
///
/// - GNOME `appIndicator.js` sends `ProvideXdgActivationToken` (and awaits it)
///   right before `Activate` / `SecondaryActivate`.
/// - KDE `statusnotifieritemsource.cpp` asks for a token, sends
///   `ProvideXdgActivationToken` and only then triggers the menu `clicked`
///   event.
fn xdg_activation_token_assertions(
    connection: &Connection,
    service_name: &str,
    events: &CallbackProbe,
) {
    let sni = sni_proxy(connection, service_name);
    let menu = menu_proxy(connection, service_name);

    let activate = |token: Option<&str>, x: i32, y: i32| {
        if let Some(token) = token {
            sni.call::<_, _, ()>("ProvideXdgActivationToken", &(token,))
                .unwrap();
        }
        sni.call::<_, _, ()>("Activate", &(x, y)).unwrap();
    };

    // GNOME: token before Activate is attached to the activation.
    activate(Some("gnome-activate"), 11, 12);
    assert_eq!(
        snapshot_events(events).activation_tokens.last(),
        Some(&Some("gnome-activate".to_owned()))
    );

    // GNOME: token before SecondaryActivate is attached to it as well.
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("gnome-secondary",))
        .unwrap();
    sni.call::<_, _, ()>("SecondaryActivate", &(21_i32, 22_i32))
        .unwrap();
    assert_eq!(
        snapshot_events(events).secondary_activation_tokens.last(),
        Some(&Some("gnome-secondary".to_owned()))
    );

    // KDE: token before a menu click is attached to it.
    let (_, layout): (u32, LayoutTuple) = menu
        .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
        .unwrap();
    let layout = decode_layout(layout);
    let standard = find_layout_by_label(&layout, "Open").expect("standard item should exist");
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("kde-menu",))
        .unwrap();
    menu.call::<_, _, ()>(
        "Event",
        &(
            standard.id,
            "clicked".to_string(),
            OwnedVariant::from(0_u8),
            0_u32,
        ),
    )
    .unwrap();
    assert_eq!(
        snapshot_events(events).menu_click_tokens.last(),
        Some(&Some("kde-menu".to_owned()))
    );

    // Without a token an activation reports none.
    activate(None, 31, 32);
    assert_eq!(
        snapshot_events(events).activation_tokens.last(),
        Some(&None)
    );

    // A single token is consumed by the first event only.
    activate(Some("only-one"), 41, 42);
    activate(None, 43, 44);
    let tokens = snapshot_events(events).activation_tokens;
    assert_eq!(tokens[tokens.len() - 2].as_deref(), Some("only-one"));
    assert_eq!(tokens[tokens.len() - 1], None);

    // Several tokens are queued and consumed in order.
    activate(Some("fifo-a"), 51, 52);
    activate(Some("fifo-b"), 53, 54);
    let tokens = snapshot_events(events).activation_tokens;
    assert_eq!(tokens[tokens.len() - 2].as_deref(), Some("fifo-a"));
    assert_eq!(tokens[tokens.len() - 1].as_deref(), Some("fifo-b"));

    // Scroll callbacks receive a token as well.
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("scroll-token",))
        .unwrap();
    sni.call::<_, _, ()>("Scroll", &(5_i32, "vertical"))
        .unwrap();
    assert_eq!(
        snapshot_events(events).scroll_tokens.last(),
        Some(&Some("scroll-token".to_owned()))
    );

    // A non-clicked event must not consume a queued token.
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("keep-for-click",))
        .unwrap();
    menu.call::<_, _, ()>(
        "Event",
        &(
            standard.id,
            "opened".to_string(),
            OwnedVariant::from(0_u8),
            0_u32,
        ),
    )
    .unwrap();
    menu.call::<_, _, ()>(
        "Event",
        &(
            standard.id,
            "clicked".to_string(),
            OwnedVariant::from(0_u8),
            0_u32,
        ),
    )
    .unwrap();
    assert_eq!(
        snapshot_events(events).menu_click_tokens.last(),
        Some(&Some("keep-for-click".to_owned()))
    );

    // A clicked event for an unknown id is rejected, but the token the host
    // sent for that click is still consumed: the token count follows the number
    // of clicked events.
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("consumed-by-invalid",))
        .unwrap();
    let err = menu
        .call::<_, _, ()>(
            "Event",
            &(
                999_i32,
                "clicked".to_string(),
                OwnedVariant::from(0_u8),
                0_u32,
            ),
        )
        .unwrap_err();
    assert!(format!("{err:?}").contains("InvalidArgs"));
    sni.call::<_, _, ()>("Activate", &(71_i32, 72_i32)).unwrap();
    assert_eq!(
        snapshot_events(events).activation_tokens.last(),
        Some(&None)
    );

    // A later token is still delivered normally.
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("after-invalid",))
        .unwrap();
    sni.call::<_, _, ()>("Activate", &(73_i32, 74_i32)).unwrap();
    assert_eq!(
        snapshot_events(events).activation_tokens.last(),
        Some(&Some("after-invalid".to_owned()))
    );
}

/// Checks the configured `xdg_token_timeout`: an event without a token waits
/// about that long and then receives `None`, while a token arriving during the
/// wait wakes it up and is delivered to the callback.
fn xdg_activation_token_timeout_assertions(
    connection: &Connection,
    service_name: &str,
    events: &CallbackProbe,
    timeout: Duration,
) {
    let sni = sni_proxy(connection, service_name);

    let start = Instant::now();
    sni.call::<_, _, ()>("Activate", &(81_i32, 82_i32)).unwrap();
    let elapsed = start.elapsed();
    assert!(
        elapsed >= timeout.saturating_sub(Duration::from_millis(20)),
        "Activate returned after {elapsed:?}, expected to wait about {timeout:?}"
    );
    assert_eq!(
        snapshot_events(events).activation_tokens.last(),
        Some(&None)
    );

    // Send a token while Activate is waiting. Reuse a connection created
    // outside the timed section so connection setup cannot eat the timeout.
    let token_service = service_name.to_owned();
    let sender_connection = session_connection();
    let sender = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        let sni = sni_proxy(&sender_connection, &token_service);
        sni.call::<_, _, ()>("ProvideXdgActivationToken", &("timed",))
            .unwrap();
    });
    sni.call::<_, _, ()>("Activate", &(83_i32, 84_i32)).unwrap();
    sender.join().unwrap();
    assert_eq!(
        snapshot_events(events).activation_tokens.last(),
        Some(&Some("timed".to_owned()))
    );
}

/// Group-event token attribution, driven through `EventGroup` the way hosts
/// batch menu events:
///
/// - A group containing only non-`clicked` events (`opened`/`closed`, i.e.
///   submenu expansion) must not consume a token.
/// - A group with several `clicked` events waits for and consumes one token
///   per event; each callback sees its own token.
fn xdg_activation_token_group_assertions(
    connection: &Connection,
    service_name: &str,
    events: &CallbackProbe,
) {
    let sni = sni_proxy(connection, service_name);
    let menu = menu_proxy(connection, service_name);

    let (_, layout): (u32, LayoutTuple) = menu
        .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
        .unwrap();
    let layout = decode_layout(layout);
    let standard = find_layout_by_label(&layout, "Open").expect("standard item should exist");

    let menu_event =
        |id: i32, event_id: &str| (id, event_id.to_string(), OwnedVariant::from(0_u8), 0_u32);

    // A group without "clicked" (submenu opened/closed) must not consume a
    // token: the queued token survives and is attached to the next click.
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("group-keep",))
        .unwrap();
    let clicks_before = snapshot_events(events).menu_clicks.len();
    let not_found: Vec<i32> = menu
        .call(
            "EventGroup",
            &(vec![
                menu_event(standard.id, "opened"),
                menu_event(standard.id, "closed"),
            ],),
        )
        .unwrap();
    assert_eq!(not_found, Vec::<i32>::new());
    assert_eq!(
        snapshot_events(events).menu_clicks.len(),
        clicks_before,
        "opened/closed must not trigger the activate closure"
    );
    menu.call::<_, _, ()>("Event", &menu_event(standard.id, "clicked"))
        .unwrap();
    assert_eq!(
        snapshot_events(events).menu_click_tokens.last(),
        Some(&Some("group-keep".to_owned()))
    );

    // Several "clicked" events in one group each consume their own token.
    // An extra queued token must survive: only as many tokens as clicked events
    // are consumed.
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("group-first",))
        .unwrap();
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("group-second",))
        .unwrap();
    sni.call::<_, _, ()>("ProvideXdgActivationToken", &("group-extra",))
        .unwrap();
    let not_found: Vec<i32> = menu
        .call(
            "EventGroup",
            &(vec![
                menu_event(standard.id, "clicked"),
                menu_event(standard.id, "clicked"),
            ],),
        )
        .unwrap();
    assert_eq!(not_found, Vec::<i32>::new());
    let tokens = snapshot_events(events).menu_click_tokens;
    assert_eq!(tokens[tokens.len() - 2].as_deref(), Some("group-first"));
    assert_eq!(tokens[tokens.len() - 1].as_deref(), Some("group-second"));

    // Exactly two tokens were consumed, so the extra one goes to the next event.
    sni.call::<_, _, ()>("Activate", &(61_i32, 62_i32)).unwrap();
    assert_eq!(
        snapshot_events(events).activation_tokens.last(),
        Some(&Some("group-extra".to_owned()))
    );
    sni.call::<_, _, ()>("Activate", &(63_i32, 64_i32)).unwrap();
    assert_eq!(
        snapshot_events(events).activation_tokens.last(),
        Some(&None)
    );
}
