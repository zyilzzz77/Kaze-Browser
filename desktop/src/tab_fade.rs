//! Carries "Fade tab switches" to the Windows stage. Reduce motion reaches it
//! with the smooth-scroll settings and wins over it.

const ENABLED: &str = "ui.tab-fade";
const REDUCE_MOTION: &str = "ui.reduce-motion";

/// On until it is turned off.
fn enabled(value: Option<&str>) -> bool {
    value != Some("false")
}

/// Reads the saved choice before the first page view is built.
pub(crate) fn load(read: impl Fn(&str) -> Option<String>) {
    zephium_engine::set_tab_fade(enabled(read(ENABLED).as_deref()));
}

/// Applies a changed preference. Called after the smooth-scroll settings have
/// taken Reduce motion.
pub(crate) fn preference_changed(app: &tauri::AppHandle, key: &str, value: &str) {
    let changed = match key {
        ENABLED => zephium_engine::set_tab_fade(enabled(Some(value))),
        REDUCE_MOTION => true,
        _ => false,
    };
    if changed {
        let _ = app.run_on_main_thread(zephium_engine::refresh_tab_fade);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_on_until_turned_off_and_is_kept() {
        assert!(enabled(None));
        assert!(enabled(Some("true")));
        assert!(!enabled(Some("false")));
        assert!(zephium_core::preferences::KEYS.contains(&ENABLED));
        assert!(zephium_core::preferences::KEYS.contains(&REDUCE_MOTION));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn what_was_saved_is_in_force_from_launch() {
        load(|key| (key == ENABLED).then(|| "false".to_owned()));
        // Already off, so turning it off again is no change.
        assert!(!zephium_engine::set_tab_fade(false));
        load(|_| None);
        assert!(!zephium_engine::set_tab_fade(true));
    }
}
