//! `--background`: a start that nobody at the screen asked for, because an
//! agent needs the browser. The window stays minimized until the person
//! brings it up; its button in the taskbar says that Zephium is there.

use std::ffi::OsStr;
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(target_os = "windows")]
use tauri::{Manager as _, WebviewWindow};

pub(crate) const FLAG: &str = "--background";

/// Whether these arguments, without the program's own name, are the flag
/// alone. Beside anything else, such as a link, it means nothing.
pub(crate) fn is_alone(arguments: impl IntoIterator<Item = impl AsRef<OsStr>>) -> bool {
    let mut arguments = arguments.into_iter();
    arguments
        .next()
        .is_some_and(|argument| argument.as_ref() == FLAG)
        && arguments.next().is_none()
}

/// An ordinary start, and one that has become ordinary.
#[cfg(target_os = "windows")]
const PLAIN: u8 = 0;
/// The window was not shown yet.
#[cfg(target_os = "windows")]
const ASKED: u8 = 1;
/// The window is minimized and was never restored.
#[cfg(target_os = "windows")]
const MINIMIZED: u8 = 2;

#[cfg(target_os = "windows")]
struct Launch(AtomicU8);

#[cfg(target_os = "windows")]
static LAUNCH: Launch = Launch(AtomicU8::new(PLAIN));

#[cfg(target_os = "windows")]
impl Launch {
    fn is(&self, step: u8) -> bool {
        self.0.load(Ordering::Acquire) == step
    }

    /// True once: for whoever takes the step.
    fn step(&self, from: u8, to: u8) -> bool {
        self.0
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// Reads how this process was started. False when it has nothing to do,
/// because Zephium runs already.
#[cfg(target_os = "windows")]
pub(crate) fn admit(identifier: &str) -> bool {
    if !is_alone(std::env::args_os().skip(1)) {
        return true;
    }
    if is_running(identifier) {
        return false;
    }
    LAUNCH.step(PLAIN, ASKED);
    true
}

/// This start has something to show after all.
#[cfg(target_os = "windows")]
pub(crate) fn show_normally() {
    LAUNCH.step(ASKED, PLAIN);
}

/// Whether the window waits in the taskbar for the person to bring it up.
#[cfg(target_os = "windows")]
pub(crate) fn is_waiting() -> bool {
    LAUNCH.is(MINIMIZED)
}

/// The first reveal of a background start. `None` when this is no such start,
/// or no longer one.
#[cfg(target_os = "windows")]
pub(crate) fn reveal(window: &WebviewWindow) -> Option<Result<(), String>> {
    if !LAUNCH.is(ASKED) {
        return None;
    }
    let shown = crate::window_frame::show_minimized(window);
    if shown.is_err() || !LAUNCH.step(ASKED, MINIMIZED) {
        return Some(shown);
    }
    // Nobody looks at the pages, so they are held as for any minimized window.
    if let Some(shell) = window.app_handle().try_state::<zephium_app::Handle>() {
        shell.dispatch(zephium_app::Command::SetWindowVisible(false));
    }
    crate::platform::imp::set_chrome_minimized(window, true);
    Some(shown)
}

/// The window is no longer minimized. The first time, it catches up on what a
/// shown window went through: the windowing library does not know yet that it
/// can be seen, and would hide it again or refuse to focus it.
#[cfg(target_os = "windows")]
pub(crate) fn restored(window: &WebviewWindow) {
    if !LAUNCH.step(MINIMIZED, PLAIN) {
        return;
    }
    if let Err(error) = crate::window_frame::show_restored(window) {
        crate::write_diagnostic(format_args!(
            "window: could not be shown after a background start: {error}"
        ));
    }
    crate::on_main_window_mapped(window);
}

/// Brings the window up, before anything else tries to. Does nothing for one
/// that was up before.
#[cfg(target_os = "windows")]
pub(crate) fn bring_up(window: &WebviewWindow) {
    if is_waiting() {
        crate::window_frame::restore_native(window);
        restored(window);
    }
}

/// Whether a Zephium of this identity runs in this Windows session. It holds
/// this mutex from its start on, the single-instance plugin sees to that.
#[cfg(target_os = "windows")]
pub(crate) fn is_running(identifier: &str) -> bool {
    is_held(&format!("{identifier}-sim"))
}

/// Whether some process of this Windows session has a mutex of this name.
#[cfg(target_os = "windows")]
pub(crate) fn is_held(name: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND};
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

    let name = HSTRING::from(name);
    // SAFETY: the name lives through the call, and the handle is closed right
    // away and only here.
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) } {
        Ok(mutex) => {
            let _ = unsafe { CloseHandle(mutex) };
            true
        }
        // Any other answer, such as a refusal, means that it is there.
        Err(error) => error.code() != ERROR_FILE_NOT_FOUND.to_hresult(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_flag_alone_starts_in_the_background() {
        assert!(is_alone(["--background"]));
        for arguments in [
            &[][..],
            &["--Background"],
            &["--background="],
            &["background"],
            &["--background", "--background"],
            &["--background", "https://example.com"],
            &["https://example.com", "--background"],
        ] {
            assert!(!is_alone(arguments), "{arguments:?}");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn the_window_catches_up_once_and_only_after_a_background_start() {
        let launch = Launch(AtomicU8::new(PLAIN));
        assert!(!launch.step(MINIMIZED, PLAIN), "an ordinary start");
        assert!(launch.step(PLAIN, ASKED));
        assert!(!launch.step(MINIMIZED, PLAIN), "not shown yet");
        assert!(launch.step(ASKED, MINIMIZED));
        assert!(launch.step(MINIMIZED, PLAIN));
        assert!(!launch.step(MINIMIZED, PLAIN), "caught up already");
        // Onboarding takes the window before it was shown.
        let launch = Launch(AtomicU8::new(ASKED));
        assert!(launch.step(ASKED, PLAIN));
        assert!(!launch.is(ASKED));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_running_zephium_is_seen_by_its_mutex() {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::CreateMutexW;

        let identifier = format!("app.zephium.test-running-{}", std::process::id());
        assert!(!is_running(&identifier));
        let name = HSTRING::from(format!("{identifier}-sim"));
        // SAFETY: the name lives through the call; the handle is closed below.
        let mutex = unsafe { CreateMutexW(None, true, &name) }.unwrap();
        assert!(is_running(&identifier));
        // SAFETY: the handle from above, closed once.
        unsafe { CloseHandle(mutex) }.unwrap();
        assert!(!is_running(&identifier));
    }

    /// The name is the plugin's own business; a new version may change it.
    #[cfg(target_os = "windows")]
    #[test]
    fn the_single_instance_plugin_still_names_its_mutex_so() {
        let lock = include_str!("../../Cargo.lock");
        let version = lock
            .split("name = \"tauri-plugin-single-instance\"\nversion = \"")
            .nth(1)
            .or_else(|| {
                lock.split("name = \"tauri-plugin-single-instance\"\r\nversion = \"")
                    .nth(1)
            })
            .and_then(|rest| rest.split('"').next())
            .unwrap();
        let cargo_home = std::env::var_os("CARGO_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::home_dir().map(|home| home.join(".cargo")))
            .unwrap();
        let sources = std::fs::read_dir(cargo_home.join("registry/src")).unwrap();
        let source = sources
            .flatten()
            .map(|registry| {
                registry.path().join(format!(
                    "tauri-plugin-single-instance-{version}/src/platform_impl/windows.rs"
                ))
            })
            .find_map(|file| std::fs::read_to_string(file).ok())
            .expect("the source this program was built from");
        assert!(source.contains("let mut id = app.config().identifier.clone();"));
        assert!(source.contains("encode_wide(format!(\"{id}-sim\"))"));
        assert!(source.contains("CreateMutexW(std::ptr::null(), true.into(), mutex_name.as_ptr())"));
        // With this feature the name would hold the version as well.
        let workspace = include_str!("../../Cargo.toml");
        let line = workspace
            .lines()
            .find(|line| line.starts_with("tauri-plugin-single-instance"))
            .unwrap();
        assert!(!line.contains("semver"));
    }

    #[test]
    fn the_flag_ends_with_the_start_it_was_for() {
        let relaunch = include_str!("relaunch.rs");
        assert!(relaunch.contains("background_launch::FLAG"));
        let lib = include_str!("lib.rs");
        let run = lib.split("pub fn run() {").nth(1).unwrap();
        let admitted = run.find("background_launch::admit(").unwrap();
        for later in ["open_startup_log(", "tauri::Builder::default()"] {
            assert!(admitted < run.find(later).unwrap(), "{later}");
        }
    }
}
