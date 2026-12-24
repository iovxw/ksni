//! Synchronous D-Bus helpers shared by the protocol tests.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use zbus::Message;
use zbus::OwnedVariant;

pub use crate::support::sync_zbus::Connection;
use crate::support::sync_zbus::{connection, Proxy};

pub const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
pub const WATCHER_PATH: &str = "/StatusNotifierWatcher";
pub const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";
pub const SNI_PATH: &str = "/StatusNotifierItem";
pub const SNI_INTERFACE: &str = "org.kde.StatusNotifierItem";
pub const MENU_PATH: &str = "/MenuBar";
pub const MENU_INTERFACE: &str = "com.canonical.dbusmenu";
pub const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);

/// The Ayatana extension properties of `org.kde.StatusNotifierItem`.
pub const AYATANA_PROPERTIES: [&str; 5] = [
    "IconAccessibleDesc",
    "AttentionAccessibleDesc",
    "XAyatanaLabel",
    "XAyatanaLabelGuide",
    "XAyatanaOrderingIndex",
];
/// The Ayatana extension signal emitted when the label or its guide changes.
pub const AYATANA_NEW_LABEL_SIGNAL: &str = "XAyatanaNewLabel";

macro_rules! properties {
    () => {{ std::collections::HashMap::new() }};

    ( $( $key:expr => $value:expr ),* $(,)? ) => {{
        let mut map = std::collections::HashMap::with_capacity([$(stringify!($key)),*].len());
        $(
            let value = zbus::Variant::from($value).try_into_owned().unwrap();
            map.insert($key.into(), value);
        )*
        map
    }}
}
pub(crate) use properties;

pub type LayoutTuple = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

#[derive(Clone, Debug)]
pub struct LayoutNode {
    pub id: i32,
    pub properties: HashMap<String, OwnedVariant>,
    pub children: Vec<LayoutNode>,
}

pub fn decode_layout(layout: LayoutTuple) -> LayoutNode {
    LayoutNode {
        id: layout.0,
        properties: layout.1,
        children: layout.2.into_iter().map(layout_from_value).collect(),
    }
}

pub fn layout_from_value(value: OwnedVariant) -> LayoutNode {
    let layout: LayoutTuple = value
        .try_into()
        .expect("value should decode into a layout tuple");
    decode_layout(layout)
}

pub fn find_layout_by_label<'a>(layout: &'a LayoutNode, label: &str) -> Option<&'a LayoutNode> {
    if layout
        .properties
        .get("label")
        .and_then(|value| value.clone().try_into().ok())
        == Some(label.to_string())
    {
        return Some(layout);
    }

    layout
        .children
        .iter()
        .find_map(|child| find_layout_by_label(child, label))
}

pub fn session_connection() -> Connection {
    connection::Builder::session()
        .method_timeout(DEFAULT_TIMEOUT)
        .build()
        .expect("session bus connection should be available")
}

pub fn watcher_proxy<'a>(connection: &'a Connection) -> Proxy<'a> {
    Proxy::new(connection, WATCHER_NAME, WATCHER_PATH, WATCHER_INTERFACE)
        .expect("watcher proxy should be valid")
}

pub fn sni_proxy<'a>(connection: &'a Connection, destination: &'a str) -> Proxy<'a> {
    Proxy::new(connection, destination, SNI_PATH, SNI_INTERFACE).expect("SNI proxy should be valid")
}

pub fn menu_proxy<'a>(connection: &'a Connection, destination: &'a str) -> Proxy<'a> {
    Proxy::new(connection, destination, MENU_PATH, MENU_INTERFACE)
        .expect("dbusmenu proxy should be valid")
}

pub fn has_owner(connection: &Connection, name: &str) -> bool {
    Proxy::new(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .expect("DBus proxy should be valid")
    .call("NameHasOwner", &(name.to_string(),))
    .expect("NameHasOwner should succeed")
}

pub fn wait_until(timeout: Duration, condition: impl Fn() -> bool, description: &str) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    assert!(condition(), "timed out waiting for {description}");
}

pub struct SignalWaiter {
    rx: mpsc::Receiver<Message>,
    context: String,
}

impl SignalWaiter {
    pub fn wait(self, timeout: Duration) -> Message {
        self.rx
            .recv_timeout(timeout)
            .unwrap_or_else(|_| panic!("timed out waiting for {}", self.context))
    }

    pub fn wait_n(self, count: usize, timeout: Duration) -> Vec<Message> {
        let deadline = Instant::now() + timeout;
        let mut messages = Vec::with_capacity(count);
        for _ in 0..count {
            let remaining = deadline.saturating_duration_since(Instant::now());
            messages.push(
                self.rx
                    .recv_timeout(remaining)
                    .unwrap_or_else(|_| panic!("timed out waiting for {}", self.context)),
            );
        }
        messages
    }

    #[cfg(feature = "ayatana")]
    /// Assert that **no** signal arrives within `timeout`.
    ///
    /// Unlike [`wait`](Self::wait), this does **not** panic on timeout – a
    /// timeout means the signal was correctly *not* emitted. It panics only if
    /// a signal actually arrives.
    pub fn expect_no_signal(self, timeout: Duration) {
        match self.rx.recv_timeout(timeout) {
            Ok(msg) => panic!("unexpected signal {}: {:?}", self.context, msg.body()),
            Err(_) => (),
        }
    }
}

pub fn spawn_signal_waiter(
    destination: &str,
    path: &'static str,
    interface: &'static str,
    signal_name: &'static str,
) -> SignalWaiter {
    spawn_filtered_signal_waiter(destination, path, interface, signal_name, Vec::new())
}

pub fn spawn_filtered_signal_waiter(
    destination: &str,
    path: &'static str,
    interface: &'static str,
    signal_name: &'static str,
    args: Vec<(u8, String)>,
) -> SignalWaiter {
    let destination = destination.to_string();
    let context = format!("{interface}.{signal_name}");
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (message_tx, message_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let connection = session_connection();
        let proxy = Proxy::new(&connection, destination.as_str(), path, interface)
            .expect("signal proxy should be valid");
        let refs = args
            .iter()
            .map(|(index, value)| (*index, value.as_str()))
            .collect::<Vec<_>>();
        let mut signals = proxy
            .receive_signal_with_args(signal_name, &refs)
            .expect("signal subscription should succeed");
        ready_tx
            .send(())
            .expect("signal waiter should notify readiness");
        for signal in signals.by_ref() {
            if message_tx.send(signal).is_err() {
                break;
            }
        }
    });
    ready_rx
        .recv_timeout(DEFAULT_TIMEOUT)
        .unwrap_or_else(|_| panic!("timed out arming {context}"));
    SignalWaiter {
        rx: message_rx,
        context,
    }
}

pub fn message_body<T>(message: Message) -> T
where
    T: serde::de::DeserializeOwned + zbus::Type,
{
    message
        .body()
        .deserialize()
        .expect("message body should deserialize")
}
