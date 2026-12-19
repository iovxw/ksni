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
        tokio_suite: crate::protocol_tests::TokioEnv,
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
        registration_wont_show,
        registration_fails_on_watcher_error,
        watcher_lifecycle,
        status_notifier_item,
        default_activate_no_update,
        activate_calling_default_hook_triggers_update,
        xdg_activation_token,
        xdg_activation_token_group,
        xdg_activation_token_timeout,
        dbusmenu,
        menu_about_to_show_dynamic,
        submenu_open_close_callbacks,
        non_standard_compatibility,
        #[cfg(feature = "ayatana")]
        ayatana_protocol,
        #[cfg(not(feature = "ayatana"))]
        ayatana_absent,
        dynamic_watcher_properties,
        watcher_offline_stops_tray,
        update_after_shutdown_returns_none,
        handle_is_closed,
        handle_clone,
        menu_item_optional_properties,
        watcher_multiple_offline_online_cycles,
        watcher_reregistration_failure,
        about_to_show_implemented_counter,
        about_to_show_not_implemented_counter,
        submenu_about_to_show_dynamic,
        submenu_about_to_show_group,
        submenu_about_to_show_not_implemented_counter,
        submenu_open_close_not_implemented_counter,
        clicked_not_implemented_counter,
    }
}
