//! This example demonstrates the Ayatana extension properties exposed by the
//! `ayatana` feature.
//!
//! Run it with:
//!
//! ```sh
//! cargo run --example ayatana --features ayatana
//! ```
//!
//! The label and its guide are mainly shown by AppIndicator-based hosts, such
//! as Ubuntu's appindicators extension for GNOME.

use std::time::Duration;

use ksni::TrayMethods;

#[derive(Debug)]
struct AyatanaTray {
    percent: u32,
}

impl ksni::Tray for AyatanaTray {
    fn id(&self) -> String {
        "ksni-ayatana-example".into()
    }

    fn title(&self) -> String {
        "Ayatana Example".into()
    }

    fn icon_name(&self) -> String {
        "utilities-system-monitor".into()
    }

    // Read by screen readers.
    fn icon_accessible_desc(&self) -> String {
        "Ayatana example tray icon".into()
    }

    fn attention_icon_name(&self) -> String {
        "dialog-warning".into()
    }

    // Read by screen readers when the attention icon is shown.
    fn attention_accessible_desc(&self) -> String {
        "Ayatana example needs attention".into()
    }

    // A short label displayed next to the icon by AppIndicator-based hosts.
    fn x_ayatana_label(&self) -> String {
        format!("{}%", self.percent)
    }

    // The widest string `x_ayatana_label` can produce, so the panel can reserve
    // enough space and avoid jiggling while the label updates.
    fn x_ayatana_label_guide(&self) -> String {
        "100%".into()
    }

    // `0` lets the host decide the position. A non-zero value asks the host to
    // group this indicator with other indicators using the same index.
    fn x_ayatana_ordering_index(&self) -> u32 {
        42
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        vec![
            StandardItem {
                label: format!("Label: {}%", self.percent),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Reset label".into(),
                icon_name: "edit-undo".into(),
                activate: Box::new(|tray: &mut Self, _| tray.percent = 0),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Set label to 99%".into(),
                activate: Box::new(|tray: &mut Self, _| tray.percent = 99),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Exit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|_, _| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let handle = AyatanaTray { percent: 0 }.spawn().await.unwrap();

    // Updating the tray every second makes the Ayatana label animate. Each
    // change emits `PropertiesChanged` and `XAyatanaNewLabel`.
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = handle
            .update(|tray: &mut AyatanaTray| {
                tray.percent = (tray.percent + 1) % 101;
            })
            .await;
    }
}
