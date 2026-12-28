//! Protocol tests for every enabled runtime backend.

mod protocol_tests;
mod support;

// protocol_suites! {
//     suites {
//         suite: Env,
//     }
//     tests {
//         a, b
//     }
// }
// ↓↓↓↓↓↓↓↓↓↓↓↓↓↓↓↓↓↓
// mod suite {
//     #[test]
//     fn a() {
//         protocol_tests::a::<Env>();
//     }
//     #[test]
//     fn b() {
//         protocol_tests::b::<Env>();
//     }
// }

macro_rules! protocol_suite {
    (
        $(#[$suite_cfg:meta])*
        $suite:ident : $env:ty;
        tests {
            $($(#[$test_cfg:meta])* $test:ident),* $(,)?
        }
    ) => {
        $(#[$suite_cfg])*
        mod $suite {
            $(
                $(#[$test_cfg])*
                #[test]
                fn $test() {
                    crate::protocol_tests::$test::<$env>();
                }
            )*
        }
    };
}

macro_rules! protocol_suites {
    (
        suites {
            $($(#[$suite_cfg:meta])* $suite:ident : $env:ty),* $(,)?
        }
        tests $tests:tt
    ) => {
        $(
            protocol_suite! {
                $(#[$suite_cfg])*
                $suite: $env;
                tests $tests
            }
        )*
    };
}

protocol_suites! {
    suites {
        #[cfg(feature = "tokio")]
        tokio_single_suite: crate::protocol_tests::TokioSingleEnv,
        #[cfg(feature = "tokio")]
        tokio_multi_suite: crate::protocol_tests::TokioMultiEnv,
        #[cfg(feature = "zruntime")]
        common_suite: crate::protocol_tests::CommonEnv,
        #[cfg(feature = "blocking")]
        blocking_suite: crate::protocol_tests::BlockingEnv,
    }

    tests {
        registration,
        registration_with_unique_name,
        registration_fails_without_watcher,
        registration_assume_sni_available,
        registration_no_host,
        registration_no_host_assume_sni_available,
        registration_no_host_assume_sni_available_stops,
        registration_assume_sni_available_waits_for_host,
        registration_fails_on_watcher_error,
        watcher_lifecycle,
        watcher_restart_checks_host_registration,
        status_notifier_item,
        default_activate_no_update,
        activate_calling_default_hook_triggers_update,
        xdg_activation_token,
        xdg_activation_token_group,
        xdg_activation_token_timeout,
        dbusmenu_layout,
        dbusmenu_item_updates,
        dbusmenu_root_layout_update,
        dbusmenu_submenu_layout_update,
        dbusmenu_checkmark_click,
        dbusmenu_events,
        dbusmenu_about_to_show,
        menu_about_to_show_dynamic,
        submenu_open_close_callbacks,
        non_standard_compatibility,
        #[cfg(feature = "ayatana")]
        ayatana_protocol,
        #[cfg(not(feature = "ayatana"))]
        ayatana_absent,
        dynamic_watcher_properties,
        tray_unavailable_stops_service,
        update_after_shutdown_returns_none,
        tray_service_is_stopped,
        handle_clone,
        menu_item_optional_properties,
        watcher_multiple_unavailable_available_cycles,
        watcher_reregistration_failure,
        about_to_show_implemented_counter,
        about_to_show_not_implemented_counter,
        submenu_about_to_show_dynamic,
        submenu_layout_update_workaround,
        gtk_item_rebuild_workaround,
        gtk_item_rebuild_preserves_repaired_nested_submenus,
        gtk_item_rebuild_applies_pending_layout_updates,
        gtk_item_rebuild_workaround_without_submenu,
        submenu_about_to_show_group,
        submenu_about_to_show_not_implemented_counter,
        submenu_open_close_not_implemented_counter,
        clicked_not_implemented_counter,
    }
}
