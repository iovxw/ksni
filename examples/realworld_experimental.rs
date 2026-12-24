use std::{io::Write, thread};

use ksni::experimental::{menu::*, Event, Tray, TrayMethods, TrayView};
use tokio::sync::mpsc::UnboundedReceiver;

struct ImeTray {
    selected_im: InputMethod,
    available_ims: Vec<InputMethod>,
    switching_im: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Msg {
    SelectIm(InputMethod),
    ReloadConfig,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum InputMethod {
    English,
    Chinese,
    Japanese,
}

impl ToString for InputMethod {
    fn to_string(&self) -> String {
        match self {
            InputMethod::English => "English".into(),
            InputMethod::Chinese => "Chinese".into(),
            InputMethod::Japanese => "Japanese".into(),
        }
    }
}

impl TrayView for ImeTray {
    type Msg = Msg;

    fn view(&self) -> Tray<Msg> {
        Tray {
            id: env!("CARGO_PKG_NAME").into(),
            title: "Fake IME".into(),
            icon_name: "keyboard".into(),
            menu: vec![
                Submenu {
                    label: "Input Method".into(),
                    submenu: vec![Item::RadioGroup(RadioGroup {
                        selected: Msg::SelectIm(self.selected_im),
                        options: self
                            .available_ims
                            .iter()
                            .map(|im| RadioItem {
                                select: Some(Msg::SelectIm(*im)),
                                label: im.to_string(),
                                enabled: !self.switching_im,
                                ..Default::default()
                            })
                            .collect(),
                    })],
                    ..Default::default()
                }
                .into(),
                Item::Separator,
                StandardItem {
                    label: "Reload config".into(),
                    icon_name: "reload".into(),
                    activate: Some(Msg::ReloadConfig),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Exit".into(),
                    icon_name: "application-exit".into(),
                    activate: Some(Msg::Exit),
                    ..Default::default()
                }
                .into(),
            ],
            ..Default::default()
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let tray = ImeTray {
        selected_im: InputMethod::English,
        available_ims: vec![InputMethod::English, InputMethod::Chinese],
        switching_im: false,
    };
    let mut handle = tray
        .disable_dbus_name(ashpd::is_sandboxed())
        .spawn()
        .await
        .unwrap();

    let mut stdin = stdin_lines();
    print_prompt();
    loop {
        tokio::select! {
            Some(line) = stdin.recv() => {
                match &*line {
                    "0" => break Ok(()),
                    "1" => {
                        let added = handle
                            .update(|tray| {
                                if tray.available_ims.contains(&InputMethod::Japanese) {
                                    false
                                } else {
                                    tray.available_ims.push(InputMethod::Japanese);
                                    true
                                }
                            })
                            .await
                            .expect("tray running");
                        if added {
                            println!("Done");
                        } else {
                            println!("Already added");
                        }
                    }
                    _ => {}
                }
                print_prompt();
            }
            Some(event) = handle.recv() => match event {
                Event::ItemClick {
                    msg: Msg::SelectIm(im),
                    ..
                } => {
                    handle
                        .update(|tray| {
                            tray.switching_im = true;
                        })
                        .await
                        .expect("tray running");

                    let handle = handle.clone();
                    // don't block the main loop
                    tokio::spawn(async move {
                        println!("Switching Input Method to {im:?}...");
                        // do something to switch input method
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        // done, update the tray state
                        handle
                            .update(|tray| {
                                tray.switching_im = false;
                                tray.selected_im = im;
                            })
                            .await;
                        println!("Selected Input Method: {im:?}");
                    });
                }
                Event::ItemClick {
                    msg: Msg::ReloadConfig,
                    ..
                } => {
                    // run blocking operation in a new task
                    tokio::spawn(async {
                        tokio::process::Command::new("echo")
                            .arg("Reloading config...")
                            .status()
                            .await
                            .expect("command executed");
                    });
                }
                Event::ItemClick { msg: Msg::Exit, .. } => {
                    handle.shutdown().await;
                    break Ok(());
                }
                _ => {}
            },
            else => break Ok(()),
        }
    }
}

fn print_prompt() {
    println!("0. Exit, 1. Add a Japanese Input Method");
    print!("Please choose:\n> ");
    std::io::stdout().flush().unwrap();
}

// tokio::io::stdin are not for interactive uses
// so we make our own here
// https://docs.rs/tokio/latest/tokio/io/fn.stdin.html
fn stdin_lines() -> UnboundedReceiver<String> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    thread::spawn(move || {
        for line in std::io::stdin().lines() {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    rx
}
