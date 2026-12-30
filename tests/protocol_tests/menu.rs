use std::collections::HashMap;

use ksni::MenuItem;
use ksni::menu::{CheckmarkItem, Disposition, RadioGroup, RadioItem, StandardItem, Submenu};
use zbus::OwnedVariant;

use crate::support::dbus::{
    Connection, DEFAULT_TIMEOUT, LayoutNode, LayoutTuple, MENU_INTERFACE, MENU_PATH, decode_layout,
    find_layout_by_label, menu_proxy, message_body, properties, session_connection,
    spawn_signal_waiter, wait_until,
};
use crate::support::env::{Env, SpawnOptions, Watcher, wait_for_item_registration};
use crate::support::fixtures::{TestTray, snapshot_events};

fn layout_menu(_tray: &TestTray<false>) -> Vec<MenuItem<TestTray<false>>> {
    vec![
        StandardItem {
            label: "Open".into(),
            // Empty sends no `accessible-desc`: the protocol tests' property
            // lists stay exactly as they were.
            accessible_desc: String::new(),
            enabled: true,
            visible: true,
            icon_name: "open-icon".into(),
            icon_data: vec![1, 2, 3, 4],
            shortcut: vec![vec!["Control".into(), "O".into()]],
            disposition: Disposition::Informative,
            ..Default::default()
        }
        .into(),
        CheckmarkItem {
            label: "Pinned".into(),
            checked: true,
            ..Default::default()
        }
        .into(),
        Submenu {
            label: "More".into(),
            submenu: vec![
                StandardItem {
                    label: "Nested".into(),
                    ..Default::default()
                }
                .into(),
            ],
            ..Default::default()
        }
        .into(),
        RadioGroup {
            selected: 1,
            options: vec![
                RadioItem {
                    label: "Mode A".into(),
                    ..Default::default()
                },
                RadioItem {
                    label: "Mode B".into(),
                    disposition: Disposition::Warning,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
        .into(),
    ]
}

struct ItemUpdateState {
    label: String,
    checked: bool,
}

impl Default for ItemUpdateState {
    fn default() -> Self {
        Self {
            label: "Open".into(),
            checked: true,
        }
    }
}

fn item_update_menu(
    tray: &TestTray<false, ItemUpdateState>,
) -> Vec<MenuItem<TestTray<false, ItemUpdateState>>> {
    vec![
        StandardItem {
            label: tray.state.label.clone(),
            accessible_desc: String::new(),
            ..Default::default()
        }
        .into(),
        CheckmarkItem {
            label: "Pinned".into(),
            checked: tray.state.checked,
            ..Default::default()
        }
        .into(),
    ]
}

fn root_layout_update_menu(tray: &TestTray<false, bool>) -> Vec<MenuItem<TestTray<false, bool>>> {
    let mut items = vec![
        StandardItem {
            label: "Open".into(),
            ..Default::default()
        }
        .into(),
    ];
    if tray.state {
        items.push(
            StandardItem {
                label: "Extra".into(),
                ..Default::default()
            }
            .into(),
        );
    }
    items
}

fn submenu_layout_update_menu(
    tray: &TestTray<false, bool>,
) -> Vec<MenuItem<TestTray<false, bool>>> {
    let mut children = vec![
        StandardItem {
            label: "Nested".into(),
            ..Default::default()
        }
        .into(),
    ];
    if tray.state {
        children.push(
            StandardItem {
                label: "Nested extra".into(),
                ..Default::default()
            }
            .into(),
        );
    }
    vec![
        StandardItem {
            label: "Open".into(),
            ..Default::default()
        }
        .into(),
        Submenu {
            label: "More".into(),
            submenu: children,
            ..Default::default()
        }
        .into(),
    ]
}

fn checkmark_click_menu(tray: &TestTray<false, bool>) -> Vec<MenuItem<TestTray<false, bool>>> {
    vec![
        CheckmarkItem {
            label: "Pinned".into(),
            checked: tray.state,
            activate: Box::new(|tray: &mut TestTray<false, bool>, _token| {
                tray.state = !tray.state;
                tray.events
                    .lock()
                    .unwrap()
                    .menu_clicks
                    .push("checkmark".into());
            }),
            ..Default::default()
        }
        .into(),
    ]
}

fn about_to_show_menu(tray: &TestTray<false, bool>) -> Vec<MenuItem<TestTray<false, bool>>> {
    let mut items = vec![
        StandardItem {
            label: "Open".into(),
            ..Default::default()
        }
        .into(),
    ];
    if tray.state {
        items.push(
            StandardItem {
                label: "Extra".into(),
                ..Default::default()
            }
            .into(),
        );
    }
    items
}

fn open_item_menu(_tray: &TestTray<false>) -> Vec<MenuItem<TestTray<false>>> {
    vec![
        StandardItem {
            label: "Open".into(),
            activate: Box::new(|tray: &mut TestTray<false>, _token| {
                tray.events
                    .lock()
                    .unwrap()
                    .menu_clicks
                    .push("standard".into());
            }),
            ..Default::default()
        }
        .into(),
    ]
}

pub fn dbusmenu_layout<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), layout_menu);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    {
        let connection = session_connection();
        dbusmenu_layout_assertions(&connection, &service_name);
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn dbusmenu_item_updates<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false, ItemUpdateState>::new(
        "runtime-protocol-tray",
        ItemUpdateState::default(),
        item_update_menu,
    );
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    let items_properties_updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    env.update_tray(&handle, |tray| {
        tray.state.label = "Open updated".into();
        tray.state.checked = false;
    })
    .expect("tray should still be alive for updates");
    {
        let (updated_props, removed_props): (
            Vec<(i32, HashMap<String, OwnedVariant>)>,
            Vec<(i32, Vec<String>)>,
        ) = message_body(items_properties_updated.wait(DEFAULT_TIMEOUT));
        assert!(removed_props.is_empty());
        let updated_props: Vec<_> = updated_props.into_iter().collect();
        assert_eq!(
            updated_props,
            vec![
                (1, properties! { "label" => "Open updated" }),
                (2, properties! { "toggle-state" => 0_i32 }),
            ]
        );
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn dbusmenu_root_layout_update<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) =
        TestTray::<false, bool>::new("runtime-protocol-tray", false, root_layout_update_menu);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    let layout_updated =
        { spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated") };
    env.update_tray(&handle, |tray| {
        tray.state = true;
    })
    .expect("tray should still be alive for layout updates");
    {
        let (revision, parent): (u32, i32) = message_body(layout_updated.wait(DEFAULT_TIMEOUT));
        assert_eq!(parent, 0);
        assert!(revision > 0);

        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        assert!(find_layout_by_label(&layout, "Extra").is_some());
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn dbusmenu_submenu_layout_update<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) =
        TestTray::<false, bool>::new("runtime-protocol-tray", false, submenu_layout_update_menu);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    let (revision, root_children_before, submenu_id) = {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let (revision, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        let submenu_id = find_layout_by_label(&layout, "More")
            .expect("submenu should exist")
            .id;
        let root_children_before: Vec<i32> = layout.children.iter().map(|child| child.id).collect();
        (revision, root_children_before, submenu_id)
    };

    let layout_updated =
        { spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated") };
    env.update_tray(&handle, |tray| {
        tray.state = true;
    })
    .expect("tray should still be alive for submenu layout updates");
    {
        let (submenu_revision, parent): (u32, i32) =
            message_body(layout_updated.wait(DEFAULT_TIMEOUT));
        assert_eq!(
            parent, submenu_id,
            "only the changed submenu should be announced"
        );
        assert!(submenu_revision > revision);

        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let (_, submenu_layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(submenu_id, -1_i32, Vec::<String>::new()))
            .unwrap();
        let submenu_layout = decode_layout(submenu_layout);
        assert!(find_layout_by_label(&submenu_layout, "Nested extra").is_some());

        let (_, layout_all_after): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout_all_after = decode_layout(layout_all_after);
        let root_children_after: Vec<i32> = layout_all_after
            .children
            .iter()
            .map(|child| child.id)
            .collect();
        assert_eq!(
            root_children_before, root_children_after,
            "root-level item ids must stay stable"
        );
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn dbusmenu_checkmark_click<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) =
        TestTray::<false, bool>::new("runtime-protocol-tray", true, checkmark_click_menu);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        let checkmark =
            find_layout_by_label(&layout, "Pinned").expect("checkmark item should exist");

        proxy
            .call::<_, _, ()>(
                "Event",
                &(
                    checkmark.id,
                    "clicked".to_string(),
                    OwnedVariant::from(0_u8),
                    0_u32,
                ),
            )
            .unwrap();
        wait_until(
            DEFAULT_TIMEOUT,
            || {
                snapshot_events(&events)
                    .menu_clicks
                    .iter()
                    .any(|entry| entry == "checkmark")
            },
            "checkmark click",
        );
        let toggle_state: OwnedVariant = proxy
            .call("GetProperty", &(checkmark.id, "toggle-state".to_string()))
            .unwrap();
        let toggle_state: i32 = toggle_state.try_into().unwrap();
        assert_eq!(toggle_state, 0);
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn dbusmenu_events<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), open_item_menu);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        let standard = find_layout_by_label(&layout, "Open").expect("standard item should exist");

        assert!(
            format!(
                "{:?}",
                proxy
                    .call::<_, _, ()>(
                        "Event",
                        &(
                            0_i32,
                            "clicked".to_string(),
                            OwnedVariant::from(0_u8),
                            0_u32
                        )
                    )
                    .expect_err("root menu clicks must fail")
            )
            .contains("InvalidArgs")
        );
        assert!(
            format!(
                "{:?}",
                proxy
                    .call::<_, _, ()>(
                        "Event",
                        &(
                            999_i32,
                            "clicked".to_string(),
                            OwnedVariant::from(0_u8),
                            0_u32
                        )
                    )
                    .expect_err("invalid menu ids must fail")
            )
            .contains("InvalidArgs")
        );

        let before_hover = snapshot_events(&events).menu_clicks.len();
        for event_name in ["hovered", "opened", "closed", "x-test-custom"] {
            proxy
                .call::<_, _, ()>(
                    "Event",
                    &(
                        standard.id,
                        event_name.to_string(),
                        OwnedVariant::from(0_u8),
                        0_u32,
                    ),
                )
                .unwrap();
        }
        assert_eq!(snapshot_events(&events).menu_clicks.len(), before_hover);

        assert!(
            format!(
                "{:?}",
                proxy
                    .call::<_, _, Vec<i32>>(
                        "EventGroup",
                        &(Vec::<(i32, String, OwnedVariant, u32)>::new(),)
                    )
                    .expect_err("empty EventGroup calls must fail")
            )
            .contains("InvalidArgs")
        );

        let not_found: Vec<i32> = proxy
            .call(
                "EventGroup",
                &(vec![
                    (
                        999_i32,
                        "clicked".to_string(),
                        OwnedVariant::from(0_u8),
                        0_u32,
                    ),
                    (
                        standard.id,
                        "clicked".to_string(),
                        OwnedVariant::from(0_u8),
                        0_u32,
                    ),
                ],),
            )
            .unwrap();
        assert_eq!(not_found, vec![999]);
        wait_until(
            DEFAULT_TIMEOUT,
            || {
                snapshot_events(&events)
                    .menu_clicks
                    .iter()
                    .any(|entry| entry == "standard")
            },
            "valid click in mixed EventGroup",
        );
        assert_eq!(
            snapshot_events(&events).menu_clicks,
            vec!["standard".to_string()]
        );
        assert!(
            format!(
                "{:?}",
                proxy
                    .call::<_, _, Vec<i32>>(
                        "EventGroup",
                        &(vec![(
                            999_i32,
                            "clicked".to_string(),
                            OwnedVariant::from(0_u8),
                            0_u32
                        )],),
                    )
                    .expect_err("all-invalid EventGroup calls must fail")
            )
            .contains("InvalidArgs")
        );
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn dbusmenu_about_to_show<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), open_item_menu);
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        let standard = find_layout_by_label(&layout, "Open").expect("standard item should exist");

        let about_to_show: bool = proxy.call("AboutToShow", &(standard.id,)).unwrap();
        assert!(!about_to_show);
        assert!(
            format!(
                "{:?}",
                proxy
                    .call::<_, _, bool>("AboutToShow", &(999_i32,))
                    .expect_err("invalid AboutToShow ids must fail")
            )
            .contains("InvalidArgs")
        );

        let (updates_needed, id_errors): (Vec<i32>, Vec<i32>) = proxy
            .call("AboutToShowGroup", &(vec![standard.id, 999_i32],))
            .unwrap();
        assert!(updates_needed.is_empty());
        assert_eq!(id_errors, vec![999]);
        assert!(
            format!(
                "{:?}",
                proxy
                    .call::<_, _, (Vec<i32>, Vec<i32>)>("AboutToShowGroup", &(vec![999_i32],))
                    .expect_err("all-invalid AboutToShowGroup ids must fail")
            )
            .contains("InvalidArgs")
        );

        // Root AboutToShow returns false when the tray does not modify its menu
        let about_to_show_root: bool = proxy.call("AboutToShow", &(0_i32,)).unwrap();
        assert!(!about_to_show_root);

        // AboutToShowGroup with root + invalid id: root returns Some(false) → unchanged,
        // invalid returns None → error, so changed is empty and id_errors contains the bad id
        let (updates_needed, id_errors): (Vec<i32>, Vec<i32>) = proxy
            .call("AboutToShowGroup", &(vec![0_i32, 999_i32],))
            .unwrap();
        assert!(updates_needed.is_empty());
        assert_eq!(id_errors, vec![999]);
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

/// When `Tray::menu_about_to_show` modifies the menu, `AboutToShow(0)` must
/// return `false` (Qt workaround: libdbusmenu does not respect the return
/// value; signals are used instead). The change must be reflected in `GetLayout`.
///
/// `AboutToShowGroup` must report an empty `updatesNeeded` list.
pub fn menu_about_to_show_dynamic<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _events) =
        TestTray::<false, bool>::new("runtime-protocol-tray", false, about_to_show_menu);
    let tray = tray.with_menu_about_to_show(|tray| {
        tray.state = !tray.state;
    });
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);

        // First call: menu changes (include_extra_item toggles from false to true)
        let needs_update: bool = proxy.call("AboutToShow", &(0_i32,)).unwrap();
        assert!(
            !needs_update,
            "AboutToShow(0) should return false (Qt workaround)"
        );

        // Verify Extra item is now in the layout
        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        assert!(
            find_layout_by_label(&layout, "Extra").is_some(),
            "Extra item should appear after AboutToShow"
        );

        // Second call: menu changes back (include_extra_item toggles from true to false)
        let needs_update: bool = proxy.call("AboutToShow", &(0_i32,)).unwrap();
        assert!(
            !needs_update,
            "AboutToShow(0) should return false (Qt workaround)"
        );

        // AboutToShowGroup with root - always returns empty updatesNeeded
        // Reset state first by calling once more so include_extra_item goes false→true
        let _: bool = proxy.call("AboutToShow", &(0_i32,)).unwrap();
        // Now call AboutToShowGroup
        let (updates_needed, id_errors): (Vec<i32>, Vec<i32>) =
            proxy.call("AboutToShowGroup", &(vec![0_i32],)).unwrap();
        assert!(
            updates_needed.is_empty(),
            "updatesNeeded should be empty (Qt workaround)"
        );
        assert!(id_errors.is_empty());
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn menu_item_optional_properties<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);
    let (tray, _) = TestTray::<false>::new("runtime-protocol-tray", (), |_| {
        vec![
            StandardItem {
                label: "Open".into(),
                accessible_desc: String::new(),
                enabled: false,
                visible: false,
                icon_name: "open-icon".into(),
                icon_data: vec![1, 2, 3, 4],
                shortcut: vec![vec!["Control".into(), "O".into()]],
                disposition: Disposition::Informative,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ]
    });
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);

        let standard = find_layout_by_label(&layout, "Open").expect("standard item should exist");
        assert_eq!(
            standard.properties,
            properties! {
                "label" => "Open",
                "enabled" => false,
                "visible" => false,
                "icon-name" => "open-icon",
                "icon-data" => vec![1_u8, 2, 3, 4],
                "shortcut" => vec![vec!["Control".to_string(), "O".to_string()]],
                "disposition" => "informative",
            }
        );

        let separator = layout
            .children
            .iter()
            .find(|node| {
                node.properties
                    .get("type")
                    .and_then(|v| v.clone().try_into().ok())
                    == Some("separator".to_string())
            })
            .expect("separator item should exist in the menu");
        assert_eq!(separator.properties, properties! { "type" => "separator" });
    };

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn about_to_show_implemented_counter<E: Env>() {
    let env = E::new();
    use std::cell::Cell;

    struct Tray(Cell<usize>);

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "about-to-show-counter".into()
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            self.0.set(self.0.get() + 1);
            vec![]
        }
        fn menu_about_to_show(&mut self) {
            // Override: do nothing, so the default impl marker is not set
        }
    }

    let watcher = Watcher::start(true, None);
    let tray = Tray(Cell::new(0));
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 1);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let _: bool = proxy.call("AboutToShow", &(0_i32,)).unwrap();
    };

    // Counter increased by 1 more than the not-implemented case:
    // init(1) + first handle.update side-effect(→2) + AboutToShow triggers update_menu(→3)
    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 3);

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn about_to_show_not_implemented_counter<E: Env>() {
    let env = E::new();
    use std::cell::Cell;

    struct Tray(Cell<usize>);

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "about-to-show-counter".into()
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            self.0.set(self.0.get() + 1);
            vec![]
        }
        // menu_about_to_show not overridden — uses default impl which sets the marker
    }

    let watcher = Watcher::start(true, None);
    let tray = Tray(Cell::new(0));
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);

    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 1);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let _: bool = proxy.call("AboutToShow", &(0_i32,)).unwrap();
    };

    // Counter stays the same as before AboutToShow:
    // init(1) + first handle.update side-effect(→2) + AboutToShow does NOT trigger update_menu(→2)
    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 2);

    env.shutdown_tray(&handle);
    watcher.close();
}

fn collect_descendant_ids(node: &LayoutNode) -> Vec<i32> {
    fn walk(node: &LayoutNode, ids: &mut Vec<i32>) {
        ids.push(node.id);
        for child in &node.children {
            walk(child, ids);
        }
    }

    let mut ids = Vec::new();
    for child in &node.children {
        walk(child, &mut ids);
    }
    ids.sort_unstable();
    ids
}

fn assert_sentinel_updates(
    updated_props: &[(i32, HashMap<String, OwnedVariant>)],
    removed_props: &[(i32, Vec<String>)],
    expected_ids: &[i32],
) {
    assert!(removed_props.is_empty());
    assert_eq!(
        updated_props.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        expected_ids
    );
    for (_, props) in updated_props {
        assert_eq!(props.len(), 1);
        let item_type: String = props
            .get("type")
            .expect("sentinel type should be present")
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(item_type, "x-ksni-rebuild");
    }
}

fn wait_for_submenu_id(watcher: &Watcher, label: &str) -> (String, i32) {
    let connection = session_connection();
    let deadline = std::time::Instant::now() + DEFAULT_TIMEOUT;
    loop {
        for name in watcher.registered_items() {
            let proxy = menu_proxy(&connection, &name);
            if let Ok((_, layout)) = proxy.call::<_, _, (u32, LayoutTuple)>(
                "GetLayout",
                &(0_i32, -1_i32, Vec::<String>::new()),
            ) {
                let layout = decode_layout(layout);
                if let Some(node) = find_layout_by_label(&layout, label) {
                    return (name, node.id);
                }
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for menu containing {label}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

pub fn submenu_layout_update_workaround<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);

    struct Tray {
        more_extra: bool,
        more_empty: bool,
        empty_extra: bool,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "submenu-layout-update-workaround".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            let mut more = Vec::new();
            if !self.more_empty {
                more.push(
                    StandardItem {
                        label: "Child".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            if self.more_extra {
                more.push(
                    StandardItem {
                        label: "Extra".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }

            let mut empty = Vec::new();
            if self.empty_extra {
                empty.push(
                    StandardItem {
                        label: "Empty child".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }

            vec![
                Submenu {
                    label: "More".into(),
                    submenu: more,
                    ..Default::default()
                }
                .into(),
                Submenu {
                    label: "Empty".into(),
                    submenu: empty,
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let handle = env
        .spawn_tray(
            Tray {
                more_extra: false,
                more_empty: false,
                empty_extra: false,
            },
            SpawnOptions::default(),
        )
        .expect("tray should start");
    let (service_name, more_id) = wait_for_submenu_id(&watcher, "More");
    let (empty_service_name, empty_id) = wait_for_submenu_id(&watcher, "Empty");
    assert_eq!(service_name, empty_service_name);

    let connection = session_connection();
    let proxy = menu_proxy(&connection, &service_name);

    // libdbusmenu-lxqt and libdbusmenu-qt enable the workaround by their
    // initial GetLayout(0, 1).
    let _: (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, 1_i32, Vec::<String>::new()))
        .unwrap();

    // First non-empty submenu update after AboutToShow is sent twice.
    let _: bool = proxy.call("AboutToShow", &(more_id,)).unwrap();
    let updates = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| {
        tray.more_extra = true;
    })
    .expect("tray should still be alive for layout updates");
    let updates = updates.wait_n(2, DEFAULT_TIMEOUT);
    let bodies: Vec<(u32, i32)> = updates.into_iter().map(message_body).collect();
    assert_eq!(bodies[0].1, more_id);
    assert_eq!(bodies[1], bodies[0]);

    // An empty submenu keeps the pending double send until it becomes non-empty.
    let _: bool = proxy.call("AboutToShow", &(empty_id,)).unwrap();
    let updates = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| {
        tray.empty_extra = true;
    })
    .expect("tray should still be alive for layout updates");
    let updates = updates.wait_n(2, DEFAULT_TIMEOUT);
    let bodies: Vec<(u32, i32)> = updates.into_iter().map(message_body).collect();
    assert_eq!(bodies[0].1, empty_id);
    assert_eq!(bodies[1], bodies[0]);

    // Non-empty -> empty -> non-empty enters the empty branch again.
    env.update_tray(&handle, |tray| {
        tray.more_extra = false;
        tray.more_empty = true;
    })
    .expect("tray should still be alive for layout updates");
    let _: bool = proxy.call("AboutToShow", &(more_id,)).unwrap();
    let updates = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| {
        tray.more_empty = false;
        tray.more_extra = true;
    })
    .expect("tray should still be alive for layout updates");
    let updates = updates.wait_n(2, DEFAULT_TIMEOUT);
    let bodies: Vec<(u32, i32)> = updates.into_iter().map(message_body).collect();
    assert_eq!(bodies[0].1, more_id);
    assert_eq!(bodies[1], bodies[0]);

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn gtk_item_rebuild_workaround<E: Env>() {
    if !E::is_multi_thread_runtime() {
        return;
    }

    let env = E::new();
    let watcher = Watcher::start(true, None);

    #[derive(Clone)]
    struct Tray {
        extra: bool,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "gtk-item-rebuild-workaround".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            let mut children = vec![
                StandardItem {
                    label: "Child".into(),
                    ..Default::default()
                }
                .into(),
            ];
            if self.extra {
                children.push(
                    StandardItem {
                        label: "Extra".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            vec![
                StandardItem {
                    label: "Open".into(),
                    ..Default::default()
                }
                .into(),
                Submenu {
                    label: "More".into(),
                    submenu: children,
                    ..Default::default()
                }
                .into(),
                Submenu {
                    label: "Other".into(),
                    submenu: vec![
                        StandardItem {
                            label: "OtherChild".into(),
                            ..Default::default()
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let handle = env
        .spawn_tray(Tray { extra: false }, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    let connection = session_connection();
    let proxy = menu_proxy(&connection, &service_name);
    let layout_properties = || {
        [
            "type",
            "label",
            "visible",
            "enabled",
            "children-display",
            "accessible-desc",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };

    fn assert_no_type_property(node: &crate::support::dbus::LayoutNode) {
        assert!(!node.properties.contains_key("type"), "id {}", node.id);
        for child in &node.children {
            assert_no_type_property(child);
        }
    }

    // Detection arms the workaround, but the initial reply itself must not
    // trigger a rebuild before AboutToShow.
    let initial_updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let initial_layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let (revision, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties()))
        .unwrap();
    initial_updated.expect_no_signal(std::time::Duration::from_millis(100));
    initial_layout_updated.expect_no_signal(std::time::Duration::from_millis(100));
    let layout = decode_layout(layout);
    let more = find_layout_by_label(&layout, "More").expect("More submenu should exist");
    let more_id = more.id;
    let more_child_ids = collect_descendant_ids(more);
    assert_eq!(more_child_ids.len(), 1);
    let other = find_layout_by_label(&layout, "Other").expect("Other submenu should exist");
    let other_id = other.id;
    let other_child_ids = collect_descendant_ids(other);
    assert_eq!(other_child_ids.len(), 1);

    // A leaf item does not consume the pending rebuild of any submenu.
    let open_id = find_layout_by_label(&layout, "Open")
        .expect("Open item should exist")
        .id;
    let updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let _: bool = proxy.call("AboutToShow", &(open_id,)).unwrap();
    updated.expect_no_signal(std::time::Duration::from_millis(100));
    layout_updated.expect_no_signal(std::time::Duration::from_millis(100));

    // Rebuild only the requested submenu's descendants on AboutToShow. The
    // submenu itself is left in place so its GtkMenu is preserved.
    let updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let _: bool = proxy.call("AboutToShow", &(more_id,)).unwrap();

    let (updated_props, removed_props): (
        Vec<(i32, HashMap<String, OwnedVariant>)>,
        Vec<(i32, Vec<String>)>,
    ) = message_body(updated.wait(DEFAULT_TIMEOUT));
    assert_sentinel_updates(&updated_props, &removed_props, &more_child_ids);
    let (rebuild_revision, parent): (u32, i32) = message_body(layout_updated.wait(DEFAULT_TIMEOUT));
    assert_eq!(parent, 0);
    assert_eq!(rebuild_revision, revision.wrapping_add(1));

    // The sentinel only exists in the signal; normal menu data is unchanged.
    let (_, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties()))
        .unwrap();
    assert_no_type_property(&decode_layout(layout));

    // Repeating AboutToShow for the same layout does not rebuild again.
    let updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let _: bool = proxy.call("AboutToShow", &(more_id,)).unwrap();
    updated.expect_no_signal(std::time::Duration::from_millis(100));
    layout_updated.expect_no_signal(std::time::Duration::from_millis(100));

    // The other submenu remains pending and rebuilds independently.
    let updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let _: bool = proxy.call("AboutToShow", &(other_id,)).unwrap();
    let (updated_props, removed_props): (
        Vec<(i32, HashMap<String, OwnedVariant>)>,
        Vec<(i32, Vec<String>)>,
    ) = message_body(updated.wait(DEFAULT_TIMEOUT));
    assert_sentinel_updates(&updated_props, &removed_props, &other_child_ids);
    let (other_revision, parent): (u32, i32) = message_body(layout_updated.wait(DEFAULT_TIMEOUT));
    assert_eq!(parent, 0);
    assert_eq!(other_revision, rebuild_revision.wrapping_add(1));
    let rebuild_revision = other_revision;

    // Root AboutToShow is not handled by the GTK submenu workaround.
    let updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let _: bool = proxy.call("AboutToShow", &(0_i32,)).unwrap();
    updated.expect_no_signal(std::time::Duration::from_millis(100));
    layout_updated.expect_no_signal(std::time::Duration::from_millis(100));

    // Adding a child to an already-rebuilt submenu does not requeue it.
    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.extra = true)
        .expect("tray should still be alive for layout updates");
    let (update_revision, _): (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    assert_eq!(update_revision, rebuild_revision.wrapping_add(1));

    let (_, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties()))
        .unwrap();
    let layout = decode_layout(layout);
    let more_child_ids = collect_descendant_ids(
        find_layout_by_label(&layout, "More").expect("More submenu should still exist"),
    );
    assert_eq!(more_child_ids.len(), 2);

    for id in [more_id, other_id] {
        let updated = spawn_signal_waiter(
            &service_name,
            MENU_PATH,
            MENU_INTERFACE,
            "ItemsPropertiesUpdated",
        );
        let layout_updated =
            spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
        let _: bool = proxy.call("AboutToShow", &(id,)).unwrap();
        updated.expect_no_signal(std::time::Duration::from_millis(100));
        layout_updated.expect_no_signal(std::time::Duration::from_millis(100));
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn gtk_item_rebuild_preserves_repaired_nested_submenus<E: Env>() {
    if !E::is_multi_thread_runtime() {
        return;
    }

    let env = E::new();
    let watcher = Watcher::start(true, None);

    #[derive(Clone)]
    struct Tray {
        extra_leaf: bool,
        refill: bool,
        extra_submenu: bool,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "gtk-item-rebuild-preserves-nested".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            let mut a_children = vec![
                Submenu {
                    label: "B".into(),
                    submenu: vec![
                        StandardItem {
                            label: "BChild".into(),
                            ..Default::default()
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
                Submenu {
                    label: "R".into(),
                    submenu: if self.refill {
                        vec![
                            StandardItem {
                                label: "RChild".into(),
                                ..Default::default()
                            }
                            .into(),
                        ]
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                }
                .into(),
            ];
            if self.extra_leaf {
                a_children.push(
                    StandardItem {
                        label: "Leaf".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            if self.extra_submenu {
                a_children.push(
                    Submenu {
                        label: "N".into(),
                        submenu: vec![
                            StandardItem {
                                label: "NChild".into(),
                                ..Default::default()
                            }
                            .into(),
                        ],
                        ..Default::default()
                    }
                    .into(),
                );
            }
            vec![
                Submenu {
                    label: "A".into(),
                    submenu: a_children,
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let handle = env
        .spawn_tray(
            Tray {
                extra_leaf: false,
                refill: true,
                extra_submenu: false,
            },
            SpawnOptions::default(),
        )
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    let connection = session_connection();
    let proxy = menu_proxy(&connection, &service_name);
    let layout_properties = [
        "type",
        "label",
        "visible",
        "enabled",
        "children-display",
        "accessible-desc",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();

    let (_, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties.clone()))
        .unwrap();
    let layout = decode_layout(layout);
    let a_id = find_layout_by_label(&layout, "A").unwrap().id;
    let b_id = find_layout_by_label(&layout, "B").unwrap().id;
    let r_id = find_layout_by_label(&layout, "R").unwrap().id;
    let b_child_id = find_layout_by_label(&layout, "BChild").unwrap().id;
    let r_child_id = find_layout_by_label(&layout, "RChild").unwrap().id;

    let expect_rebuild = |submenu_id: i32, expected_children: &[i32]| {
        let updated = spawn_signal_waiter(
            &service_name,
            MENU_PATH,
            MENU_INTERFACE,
            "ItemsPropertiesUpdated",
        );
        let layout_updated =
            spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
        let _: bool = proxy.call("AboutToShow", &(submenu_id,)).unwrap();
        let (updated_props, removed_props): (
            Vec<(i32, HashMap<String, OwnedVariant>)>,
            Vec<(i32, Vec<String>)>,
        ) = message_body(updated.wait(DEFAULT_TIMEOUT));
        assert!(removed_props.is_empty());
        let ids: Vec<i32> = updated_props.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, expected_children);
        let (_, parent): (u32, i32) = message_body(layout_updated.wait(DEFAULT_TIMEOUT));
        assert_eq!(parent, 0);
    };
    let expect_no_rebuild = |submenu_id: i32| {
        let updated = spawn_signal_waiter(
            &service_name,
            MENU_PATH,
            MENU_INTERFACE,
            "ItemsPropertiesUpdated",
        );
        let layout_updated =
            spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
        let _: bool = proxy.call("AboutToShow", &(submenu_id,)).unwrap();
        updated.expect_no_signal(std::time::Duration::from_millis(100));
        layout_updated.expect_no_signal(std::time::Duration::from_millis(100));
    };

    // Every initial submenu is pending. Rebuilding A replaces B, but B stays
    // pending and still rebuilds on its own first AboutToShow.
    expect_rebuild(a_id, &[b_id, r_id]);
    expect_rebuild(b_id, &[b_child_id]);
    expect_rebuild(r_id, &[r_child_id]);

    // Adding a leaf and emptying then refilling R only adds new leaf items, so
    // neither A nor R is requeued.
    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| {
        tray.extra_leaf = true;
        tray.refill = false;
    })
    .expect("tray should still be alive for layout updates");
    let _: (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.refill = true)
        .expect("tray should still be alive for layout updates");
    let _: (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    expect_no_rebuild(a_id);
    expect_no_rebuild(r_id);

    // A newly added submenu is queued, but its existing parent is not.
    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.extra_submenu = true)
        .expect("tray should still be alive for layout updates");
    let _: (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    let (_, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties))
        .unwrap();
    let layout = decode_layout(layout);
    let n = find_layout_by_label(&layout, "N").unwrap();
    let n_id = n.id;
    let n_child_id = find_layout_by_label(&layout, "NChild").unwrap().id;

    expect_no_rebuild(a_id);
    expect_rebuild(n_id, &[n_child_id]);

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn gtk_item_rebuild_applies_pending_layout_updates<E: Env>() {
    if !E::is_multi_thread_runtime() {
        return;
    }

    let env = E::new();
    let watcher = Watcher::start(true, None);

    #[derive(Clone)]
    struct Tray {
        leaf: bool,
        extra: bool,
        nested: bool,
        nested_extra: bool,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "gtk-item-rebuild-pending-updates".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            let mut a_children = Vec::new();
            if self.leaf {
                a_children.push(
                    StandardItem {
                        label: "Leaf".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            if self.extra {
                a_children.push(
                    StandardItem {
                        label: "Extra".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            a_children.push(
                Submenu {
                    label: "B".into(),
                    submenu: vec![
                        StandardItem {
                            label: "BChild".into(),
                            ..Default::default()
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
            );
            if self.nested {
                let mut n_children = vec![
                    StandardItem {
                        label: "NChild".into(),
                        ..Default::default()
                    }
                    .into(),
                ];
                if self.nested_extra {
                    n_children.push(
                        StandardItem {
                            label: "NExtra".into(),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
                a_children.push(
                    Submenu {
                        label: "N".into(),
                        submenu: n_children,
                        ..Default::default()
                    }
                    .into(),
                );
            }
            vec![
                Submenu {
                    label: "A".into(),
                    submenu: a_children,
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let handle = env
        .spawn_tray(
            Tray {
                leaf: true,
                extra: false,
                nested: false,
                nested_extra: false,
            },
            SpawnOptions::default(),
        )
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    let connection = session_connection();
    let proxy = menu_proxy(&connection, &service_name);
    let layout_properties = || {
        [
            "type",
            "label",
            "visible",
            "enabled",
            "children-display",
            "accessible-desc",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };

    // Detection arms the workaround, but the initial reply itself must not
    // trigger a rebuild before AboutToShow.
    let initial_updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let initial_layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let (mut revision, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties()))
        .unwrap();
    initial_updated.expect_no_signal(std::time::Duration::from_millis(100));
    initial_layout_updated.expect_no_signal(std::time::Duration::from_millis(100));
    let layout = decode_layout(layout);
    let a_id = find_layout_by_label(&layout, "A").unwrap().id;
    let b_id = find_layout_by_label(&layout, "B").unwrap().id;
    let b_child_id = find_layout_by_label(&layout, "BChild").unwrap().id;

    let expect_rebuild = |submenu_id: i32, expected_children: &[i32], expected_revision: u32| {
        let updated = spawn_signal_waiter(
            &service_name,
            MENU_PATH,
            MENU_INTERFACE,
            "ItemsPropertiesUpdated",
        );
        let layout_updated =
            spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
        let _: bool = proxy.call("AboutToShow", &(submenu_id,)).unwrap();
        let (updated_props, removed_props): (
            Vec<(i32, HashMap<String, OwnedVariant>)>,
            Vec<(i32, Vec<String>)>,
        ) = message_body(updated.wait(DEFAULT_TIMEOUT));
        assert_sentinel_updates(&updated_props, &removed_props, expected_children);
        let (rebuild_revision, parent): (u32, i32) =
            message_body(layout_updated.wait(DEFAULT_TIMEOUT));
        assert_eq!(parent, 0);
        assert_eq!(rebuild_revision, expected_revision);
    };

    // Minimal pending submenu layout updates: add then remove one leaf before
    // the submenu's first AboutToShow.
    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.extra = true)
        .expect("tray should still be alive for layout updates");
    let (update_revision, parent): (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    assert_eq!(parent, a_id);
    assert_eq!(update_revision, revision.wrapping_add(1));
    revision = update_revision;

    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.leaf = false)
        .expect("tray should still be alive for layout updates");
    let (update_revision, parent): (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    assert_eq!(parent, a_id);
    assert_eq!(update_revision, revision.wrapping_add(1));
    revision = update_revision;

    // Adding one submenu triggers LayoutUpdated for its pending parent while
    // queueing the newly created submenu itself.
    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.nested = true)
        .expect("tray should still be alive for layout updates");
    let (update_revision, parent): (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    assert_eq!(parent, a_id);
    assert_eq!(update_revision, revision.wrapping_add(1));
    revision = update_revision;

    let (_, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties()))
        .unwrap();
    let layout = decode_layout(layout);
    assert!(find_layout_by_label(&layout, "Leaf").is_none());
    let extra_id = find_layout_by_label(&layout, "Extra").unwrap().id;
    let n_id = find_layout_by_label(&layout, "N").unwrap().id;
    let n_child_id = find_layout_by_label(&layout, "NChild").unwrap().id;

    // Update the still-pending nested submenu before its first AboutToShow.
    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.nested_extra = true)
        .expect("tray should still be alive for layout updates");
    let (update_revision, parent): (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    assert_eq!(parent, n_id);
    assert_eq!(update_revision, revision.wrapping_add(1));
    revision = update_revision;

    let (_, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties()))
        .unwrap();
    let layout = decode_layout(layout);
    let n_extra_id = find_layout_by_label(&layout, "NExtra").unwrap().id;

    // Pending submenus rebuild from their current children, and rebuilding A
    // does not consume the pending state of its nested submenus.
    let mut a_child_ids = vec![extra_id, b_id, n_id];
    a_child_ids.sort_unstable();
    revision = revision.wrapping_add(1);
    expect_rebuild(a_id, &a_child_ids, revision);

    revision = revision.wrapping_add(1);
    expect_rebuild(b_id, &[b_child_id], revision);

    let mut n_child_ids = vec![n_child_id, n_extra_id];
    n_child_ids.sort_unstable();
    revision = revision.wrapping_add(1);
    expect_rebuild(n_id, &n_child_ids, revision);

    // Once rebuilt, a minimal layout update does not requeue the submenu.
    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.nested_extra = false)
        .expect("tray should still be alive for layout updates");
    let (update_revision, parent): (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    assert_eq!(parent, n_id);
    assert_eq!(update_revision, revision.wrapping_add(1));
    revision = update_revision;

    let updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let _: bool = proxy.call("AboutToShow", &(n_id,)).unwrap();
    updated.expect_no_signal(std::time::Duration::from_millis(100));
    layout_updated.expect_no_signal(std::time::Duration::from_millis(100));

    let changed = spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    env.update_tray(&handle, |tray| tray.leaf = true)
        .expect("tray should still be alive for layout updates");
    let (update_revision, parent): (u32, i32) = message_body(changed.wait(DEFAULT_TIMEOUT));
    assert_eq!(parent, a_id);
    assert_eq!(update_revision, revision.wrapping_add(1));

    let updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let _: bool = proxy.call("AboutToShow", &(a_id,)).unwrap();
    updated.expect_no_signal(std::time::Duration::from_millis(100));
    layout_updated.expect_no_signal(std::time::Duration::from_millis(100));

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn gtk_item_rebuild_workaround_without_submenu<E: Env>() {
    if !E::is_multi_thread_runtime() {
        return;
    }

    let env = E::new();
    let watcher = Watcher::start(true, None);

    struct Tray;

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "gtk-item-rebuild-workaround-without-submenu".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            vec![
                StandardItem {
                    label: "Open".into(),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let handle = env
        .spawn_tray(Tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    let connection = session_connection();
    let proxy = menu_proxy(&connection, &service_name);
    let layout_properties = [
        "type",
        "label",
        "visible",
        "enabled",
        "children-display",
        "accessible-desc",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();

    let updated = spawn_signal_waiter(
        &service_name,
        MENU_PATH,
        MENU_INTERFACE,
        "ItemsPropertiesUpdated",
    );
    let layout_updated =
        spawn_signal_waiter(&service_name, MENU_PATH, MENU_INTERFACE, "LayoutUpdated");
    let _: (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, layout_properties))
        .unwrap();
    let _: bool = proxy.call("AboutToShow", &(0_i32,)).unwrap();
    updated.expect_no_signal(std::time::Duration::from_millis(100));
    layout_updated.expect_no_signal(std::time::Duration::from_millis(100));

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn submenu_about_to_show_dynamic<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);

    struct Tray {
        extra: bool,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "submenu-about-to-show".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            let mut submenu = vec![
                StandardItem {
                    label: "Child".into(),
                    ..Default::default()
                }
                .into(),
            ];
            if self.extra {
                submenu.push(
                    StandardItem {
                        label: "Extra".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            vec![
                Submenu {
                    label: "More".into(),
                    about_to_show: Box::new(|tray: &mut Self| {
                        tray.extra = !tray.extra;
                    }),
                    submenu,
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let handle = env
        .spawn_tray(Tray { extra: false }, SpawnOptions::default())
        .expect("tray should start");
    let (service_name, submenu_id) = wait_for_submenu_id(&watcher, "More");

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);

        let needs_update: bool = proxy.call("AboutToShow", &(submenu_id,)).unwrap();
        assert!(
            !needs_update,
            "AboutToShow should return false (Qt workaround)"
        );

        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(submenu_id, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        assert!(find_layout_by_label(&layout, "Extra").is_some());
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn submenu_about_to_show_group<E: Env>() {
    let env = E::new();
    let watcher = Watcher::start(true, None);

    struct Tray {
        extra: bool,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "submenu-about-to-show-group".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            let mut submenu = vec![
                StandardItem {
                    label: "Child".into(),
                    ..Default::default()
                }
                .into(),
            ];
            if self.extra {
                submenu.push(
                    StandardItem {
                        label: "Extra".into(),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            vec![
                Submenu {
                    label: "More".into(),
                    about_to_show: Box::new(|tray: &mut Self| {
                        tray.extra = !tray.extra;
                    }),
                    submenu,
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let handle = env
        .spawn_tray(Tray { extra: false }, SpawnOptions::default())
        .expect("tray should start");
    let (service_name, submenu_id) = wait_for_submenu_id(&watcher, "More");

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);

        let (updates_needed, id_errors): (Vec<i32>, Vec<i32>) = proxy
            .call("AboutToShowGroup", &(vec![submenu_id],))
            .unwrap();
        assert!(updates_needed.is_empty());
        assert!(id_errors.is_empty());

        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(submenu_id, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        assert!(find_layout_by_label(&layout, "Extra").is_some());
    }

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn submenu_about_to_show_not_implemented_counter<E: Env>() {
    let env = E::new();
    use std::cell::Cell;

    struct Tray(Cell<usize>);

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "submenu-about-to-show-counter".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            self.0.set(self.0.get() + 1);
            vec![
                Submenu {
                    label: "More".into(),
                    submenu: vec![
                        StandardItem {
                            label: "Child".into(),
                            ..Default::default()
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let watcher = Watcher::start(true, None);
    let tray = Tray(Cell::new(0));
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let (service_name, submenu_id) = wait_for_submenu_id(&watcher, "More");

    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 1);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let _: bool = proxy.call("AboutToShow", &(submenu_id,)).unwrap();
    }

    // init(1) + first handle.update side-effect(→2) + AboutToShow does NOT trigger update_menu(→2)
    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 2);

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn submenu_open_close_not_implemented_counter<E: Env>() {
    let env = E::new();
    use std::cell::Cell;

    struct Tray(Cell<usize>);

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "submenu-open-close-counter".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            self.0.set(self.0.get() + 1);
            vec![
                Submenu {
                    label: "More".into(),
                    submenu: vec![
                        StandardItem {
                            label: "Child".into(),
                            ..Default::default()
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let watcher = Watcher::start(true, None);
    let tray = Tray(Cell::new(0));
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let (service_name, submenu_id) = wait_for_submenu_id(&watcher, "More");

    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 1);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);

        proxy
            .call::<_, _, ()>(
                "Event",
                &(
                    submenu_id,
                    "opened".to_string(),
                    OwnedVariant::from(0_u8),
                    0_u32,
                ),
            )
            .unwrap();
        proxy
            .call::<_, _, ()>(
                "Event",
                &(
                    submenu_id,
                    "closed".to_string(),
                    OwnedVariant::from(0_u8),
                    0_u32,
                ),
            )
            .unwrap();

        let not_found: Vec<i32> = proxy
            .call(
                "EventGroup",
                &(vec![
                    (
                        submenu_id,
                        "opened".to_string(),
                        OwnedVariant::from(0_u8),
                        0_u32,
                    ),
                    (
                        submenu_id,
                        "closed".to_string(),
                        OwnedVariant::from(0_u8),
                        0_u32,
                    ),
                ],),
            )
            .unwrap();
        assert!(not_found.is_empty());
    }

    // init(1) + first handle.update side-effect(→2)
    // default open/close do NOT trigger update_menu(→2)
    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 2);

    env.shutdown_tray(&handle);
    watcher.close();
}

pub fn clicked_not_implemented_counter<E: Env>() {
    let env = E::new();
    use std::cell::Cell;

    struct Tray(Cell<usize>);

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "clicked-counter".into()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            self.0.set(self.0.get() + 1);
            vec![
                StandardItem {
                    label: "Open".into(),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let watcher = Watcher::start(true, None);
    let tray = Tray(Cell::new(0));
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&watcher, DEFAULT_TIMEOUT);
    let item_id = {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        let (_, layout): (u32, LayoutTuple) = proxy
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .unwrap();
        let layout = decode_layout(layout);
        find_layout_by_label(&layout, "Open")
            .expect("standard item should exist")
            .id
    };

    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 1);

    {
        let connection = session_connection();
        let proxy = menu_proxy(&connection, &service_name);
        proxy
            .call::<_, _, ()>(
                "Event",
                &(
                    item_id,
                    "clicked".to_string(),
                    OwnedVariant::from(0_u8),
                    0_u32,
                ),
            )
            .unwrap();
        let not_found: Vec<i32> = proxy
            .call(
                "EventGroup",
                &(vec![(
                    item_id,
                    "clicked".to_string(),
                    OwnedVariant::from(0_u8),
                    0_u32,
                )],),
            )
            .unwrap();
        assert!(not_found.is_empty());
    }

    // init(1) + first handle.update side-effect(→2)
    // default clicked handler does NOT trigger update_menu(→2)
    assert_eq!(env.update_tray(&handle, |t| t.0.get()).unwrap(), 2);

    env.shutdown_tray(&handle);
    watcher.close();
}

fn dbusmenu_layout_assertions(connection: &Connection, service_name: &str) {
    let proxy = menu_proxy(connection, service_name);

    let version: u32 = proxy.get_property("Version").unwrap();
    let text_direction: String = proxy.get_property("TextDirection").unwrap();
    let status: String = proxy.get_property("Status").unwrap();
    let icon_theme_path: Vec<String> = proxy.get_property("IconThemePath").unwrap();

    assert_eq!(version, 3);
    assert_eq!(text_direction, "ltr");
    assert_eq!(status, "normal");
    assert_eq!(icon_theme_path, vec!["/tmp/mock-icons".to_string()]);

    let (_, layout_all): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
        .unwrap();
    let layout_all = decode_layout(layout_all);
    assert_eq!(layout_all.id, 0);
    assert_eq!(
        layout_all.properties,
        properties! { "children-display" => "submenu" }
    );
    assert_eq!(layout_all.children.len(), 5);

    let standard = find_layout_by_label(&layout_all, "Open").expect("standard item should exist");
    assert_eq!(
        standard.properties,
        properties! {
            "label" => "Open",
            "icon-name" => "open-icon",
            "icon-data" => vec![1_u8, 2, 3, 4],
            "shortcut" => vec![vec!["Control".to_string(), "O".to_string()]],
            "disposition" => "informative",
        }
    );

    let checkmark =
        find_layout_by_label(&layout_all, "Pinned").expect("checkmark item should exist");
    assert_eq!(
        checkmark.properties,
        properties! {
            "label" => "Pinned",
            "toggle-type" => "checkmark",
            "toggle-state" => 1_i32,
        }
    );

    let submenu = find_layout_by_label(&layout_all, "More").expect("submenu should exist");
    assert_eq!(
        submenu.properties,
        properties! {
            "label" => "More",
            "children-display" => "submenu",
        }
    );
    assert_eq!(submenu.children.len(), 1);
    assert_eq!(
        submenu.children[0].properties,
        properties! { "label" => "Nested" }
    );

    let radio_a = find_layout_by_label(&layout_all, "Mode A").expect("radio item A should exist");
    let radio_b = find_layout_by_label(&layout_all, "Mode B").expect("radio item B should exist");
    assert_eq!(
        radio_a.properties,
        properties! {
            "label" => "Mode A",
            "toggle-type" => "radio",
            "toggle-state" => 0_i32,
        }
    );
    assert_eq!(
        radio_b.properties,
        properties! {
            "label" => "Mode B",
            "toggle-type" => "radio",
            "toggle-state" => 1_i32,
            "disposition" => "warning",
        }
    );

    let (_, layout_zero): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, 0_i32, Vec::<String>::new()))
        .unwrap();
    assert!(decode_layout(layout_zero).children.is_empty());

    let (_, layout_one): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, 1_i32, Vec::<String>::new()))
        .unwrap();
    let layout_one = decode_layout(layout_one);
    let one_submenu = find_layout_by_label(&layout_one, "More").expect("submenu should exist");
    assert!(one_submenu.children.is_empty());

    let group_all: Vec<(i32, HashMap<String, OwnedVariant>)> = proxy
        .call(
            "GetGroupProperties",
            &(Vec::<i32>::new(), Vec::<String>::new()),
        )
        .unwrap();
    assert_eq!(group_all.len(), 7);
    assert_eq!(group_all[0].0, 0);
    assert_eq!(
        group_all[0].1,
        properties! { "children-display" => "submenu" }
    );

    let filtered: Vec<(i32, HashMap<String, OwnedVariant>)> = proxy
        .call(
            "GetGroupProperties",
            &(vec![standard.id], vec!["label".to_string()]),
        )
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].1, properties! { "label" => "Open" });

    let label_value: OwnedVariant = proxy
        .call("GetProperty", &(standard.id, "label".to_string()))
        .unwrap();
    let label_value: String = label_value.try_into().unwrap();
    assert_eq!(label_value, "Open".to_string());
    assert!(
        format!(
            "{:?}",
            proxy
                .call::<_, _, OwnedVariant>("GetProperty", &(999_i32, "label".to_string()))
                .expect_err("invalid item ids must fail")
        )
        .contains("InvalidArgs")
    );
    assert!(
        format!(
            "{:?}",
            proxy
                .call::<_, _, OwnedVariant>("GetProperty", &(standard.id, "missing".to_string()))
                .expect_err("invalid property names must fail")
        )
        .contains("InvalidArgs")
    );
}

pub fn submenu_open_close_callbacks<E: Env>() {
    let env = E::new();
    let _watcher = Watcher::start(true, None);
    let (tray, events) = TestTray::<false>::new("runtime-protocol-tray", (), |_| {
        vec![
            Submenu {
                label: "More".into(),
                open: Box::new(|tray: &mut TestTray<false>| {
                    tray.events
                        .lock()
                        .unwrap()
                        .menu_opens
                        .push("submenu".into());
                }),
                close: Box::new(|tray: &mut TestTray<false>| {
                    tray.events
                        .lock()
                        .unwrap()
                        .menu_closes
                        .push("submenu".into());
                }),
                submenu: vec![
                    StandardItem {
                        label: "Nested".into(),
                        ..Default::default()
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        ]
    });
    let handle = env
        .spawn_tray(tray, SpawnOptions::default())
        .expect("tray should start");
    let service_name = wait_for_item_registration(&_watcher, DEFAULT_TIMEOUT);

    let connection = session_connection();
    let proxy = menu_proxy(&connection, &service_name);

    let (_, layout): (u32, LayoutTuple) = proxy
        .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
        .unwrap();
    let layout = decode_layout(layout);
    let submenu = find_layout_by_label(&layout, "More").expect("submenu should exist");

    let before = snapshot_events(&events);
    assert!(before.menu_opens.is_empty());
    assert!(before.menu_closes.is_empty());

    proxy
        .call::<_, _, ()>(
            "Event",
            &(
                submenu.id,
                "opened".to_string(),
                OwnedVariant::from(0_u8),
                0_u32,
            ),
        )
        .unwrap();
    let after_open = snapshot_events(&events);
    assert_eq!(after_open.menu_opens, vec!["submenu".to_string()]);
    assert!(after_open.menu_closes.is_empty());
    assert_eq!(after_open.menu_clicks, before.menu_clicks);

    proxy
        .call::<_, _, ()>(
            "Event",
            &(
                submenu.id,
                "closed".to_string(),
                OwnedVariant::from(0_u8),
                0_u32,
            ),
        )
        .unwrap();
    let after_close = snapshot_events(&events);
    assert_eq!(after_close.menu_opens, vec!["submenu".to_string()]);
    assert_eq!(after_close.menu_closes, vec!["submenu".to_string()]);

    let not_found: Vec<i32> = proxy
        .call(
            "EventGroup",
            &(vec![
                (
                    submenu.id,
                    "opened".to_string(),
                    OwnedVariant::from(0_u8),
                    0_u32,
                ),
                (
                    submenu.id,
                    "closed".to_string(),
                    OwnedVariant::from(0_u8),
                    0_u32,
                ),
            ],),
        )
        .unwrap();
    assert_eq!(not_found, Vec::<i32>::new());
    let after_group = snapshot_events(&events);
    assert_eq!(
        after_group.menu_opens,
        vec!["submenu".to_string(), "submenu".to_string()]
    );
    assert_eq!(
        after_group.menu_closes,
        vec!["submenu".to_string(), "submenu".to_string()]
    );

    env.shutdown_tray(&handle);
}
