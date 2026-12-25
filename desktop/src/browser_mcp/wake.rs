//! Starts Zephium for a connected app that needs it and finds it closed.
//!
//! It is Explorer that starts it, never the bridge. A child of the bridge
//! would end with the agent's job, inherit the agent's environment and
//! rights, and under a packaged agent might find a redirected copy of the
//! person's profile instead of the profile.

use zephium_browser_mcp::bridge::Wake;

/// How long nobody else tries, so that agents that start together open one
/// Zephium between them.
const CLAIM_LASTS: std::time::Duration = std::time::Duration::from_secs(60);

/// The right to start Zephium, for as long as it is held.
pub(super) type Held = Box<dyn Send>;

pub(super) enum Claim {
    Ours(Held),
    /// Another bridge is starting it.
    Taken,
    Failed,
}

pub(super) trait Launcher: Send + Sync {
    /// Zephium runs, though its server may not listen yet.
    fn running(&self) -> bool;
    fn claim(&self) -> Claim;
    /// Whether it was started.
    fn start(&self) -> bool;
    /// Keeps the claim for a while after a start.
    fn hold(&self, held: Held);
}

pub(super) fn wake(may_start: bool, launcher: &dyn Launcher) -> Wake {
    if !may_start {
        return Wake::No;
    }
    if launcher.running() {
        return Wake::Starting;
    }
    match launcher.claim() {
        Claim::Taken => Wake::Starting,
        Claim::Failed => Wake::Failed,
        Claim::Ours(held) => {
            if launcher.start() {
                launcher.hold(held);
                Wake::Started
            } else {
                Wake::Failed
            }
        }
    }
}

#[cfg(test)]
pub(super) use live::ask_explorer;
pub(super) use live::Explorer;

mod live {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    use windows::core::{Interface as _, BSTR, HSTRING};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HANDLE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IServiceProvider, CLSCTX_LOCAL_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser,
        ShellWindows, CSIDL_DESKTOP, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use super::{Claim, Held, Launcher, CLAIM_LASTS};
    use crate::background_launch;

    /// Explorer may hang; the bridge must not hang with it.
    const START_LIMIT: Duration = Duration::from_secs(10);

    pub(in crate::browser_mcp) struct Explorer {
        identifier: String,
    }

    impl Explorer {
        pub(in crate::browser_mcp) fn new(identifier: String) -> Self {
            Self { identifier }
        }
    }

    /// The mutex goes with its last handle, also when the process ends.
    struct Mutex(HANDLE);

    // SAFETY: a handle to a kernel object is good in every thread of the
    // process, and this one is only ever closed.
    unsafe impl Send for Mutex {}

    impl Drop for Mutex {
        fn drop(&mut self) {
            // SAFETY: the handle is this value's own and is closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    pub(super) fn claim(identifier: &str) -> Claim {
        let name = HSTRING::from(format!("{identifier}-mcp-launch"));
        // SAFETY: the name lives through the call. The error is read right
        // after it, on the same thread, as the call leaves it there also when
        // it succeeds.
        let (made, error) = unsafe { (CreateMutexW(None, false, &name), GetLastError()) };
        match made.map(Mutex) {
            Ok(held) if error != ERROR_ALREADY_EXISTS => Claim::Ours(Box::new(held)),
            Ok(_) => Claim::Taken,
            // It is there, and belongs to a bridge with other rights.
            Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => Claim::Taken,
            Err(_) => Claim::Failed,
        }
    }

    impl Launcher for Explorer {
        fn running(&self) -> bool {
            background_launch::is_running(&self.identifier)
        }

        fn claim(&self) -> Claim {
            claim(&self.identifier)
        }

        fn start(&self) -> bool {
            std::env::current_exe()
                .is_ok_and(|program| ask_explorer(program, background_launch::FLAG.to_owned()))
        }

        fn hold(&self, held: Held) {
            // Without a thread the claim ends now, and at worst a second
            // Zephium starts and finds the first.
            let _ = std::thread::Builder::new()
                .name("zephium-launch-claim".into())
                .spawn(move || {
                    std::thread::sleep(CLAIM_LASTS);
                    drop(held);
                });
        }
    }

    pub(in crate::browser_mcp) fn ask_explorer(program: PathBuf, argument: String) -> bool {
        let (done, started) = mpsc::channel();
        // A thread of its own: COM is set up for it alone, and it can be left
        // behind when Explorer does not answer.
        let asking = std::thread::Builder::new()
            .name("zephium-launch".into())
            .spawn(move || {
                let _ = done.send(execute(&program, &argument).is_ok());
            });
        asking.is_ok() && started.recv_timeout(START_LIMIT).unwrap_or(false)
    }

    struct Com;

    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: pairs with the successful initialisation that made it.
            unsafe { CoUninitialize() };
        }
    }

    /// Has the desktop's own window start the program, as if the person had
    /// opened it there.
    fn execute(program: &Path, argument: &str) -> windows::core::Result<()> {
        let nothing = VARIANT::default();
        // SAFETY: COM is set up on this thread first and torn down last, after
        // every interface below is released. All arguments are owned here and
        // live through their calls.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let _com = Com;
            let windows: IShellWindows =
                CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let mut window = 0;
            let desktop = windows.FindWindowSW(
                &VARIANT::from(CSIDL_DESKTOP as i32),
                &nothing,
                SWC_DESKTOP,
                &mut window,
                SWFO_NEEDDISPATCH,
            )?;
            let browser: IShellBrowser = desktop
                .cast::<IServiceProvider>()?
                .QueryService(&SID_STopLevelBrowser)?;
            let folder: IShellFolderViewDual = browser
                .QueryActiveShellView()?
                .GetItemObject::<windows::Win32::System::Com::IDispatch>(SVGIO_BACKGROUND)?
                .cast()?;
            folder
                .Application()?
                .cast::<IShellDispatch2>()?
                .ShellExecute(
                    &BSTR::from_wide(&HSTRING::from(program)),
                    &VARIANT::from(argument),
                    &nothing,
                    &nothing,
                    &VARIANT::from(SW_SHOWNORMAL.0),
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Fake {
        running: bool,
        broken: bool,
        claimed: Arc<AtomicBool>,
        starts: AtomicU32,
        held: Mutex<Vec<Held>>,
    }

    struct Release(Arc<AtomicBool>);

    impl Drop for Release {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }

    impl Launcher for Fake {
        fn running(&self) -> bool {
            self.running
        }

        fn claim(&self) -> Claim {
            if self.claimed.swap(true, Ordering::SeqCst) {
                Claim::Taken
            } else {
                Claim::Ours(Box::new(Release(self.claimed.clone())))
            }
        }

        fn start(&self) -> bool {
            self.starts.fetch_add(1, Ordering::SeqCst);
            !self.broken
        }

        fn hold(&self, held: Held) {
            self.held.lock().unwrap().push(held);
        }
    }

    #[test]
    fn it_starts_only_what_is_wanted_and_not_there() {
        let fake = Fake::default();
        assert_eq!(wake(false, &fake), Wake::No);
        assert_eq!(fake.starts.load(Ordering::SeqCst), 0);
        let running = Fake {
            running: true,
            ..Fake::default()
        };
        assert_eq!(wake(true, &running), Wake::Starting);
        assert_eq!(running.starts.load(Ordering::SeqCst), 0);
        assert_eq!(wake(true, &fake), Wake::Started);
    }

    #[test]
    fn ten_bridges_start_one_zephium() {
        let fake = Fake::default();
        let woken: Vec<Wake> = std::thread::scope(|scope| {
            let tries: Vec<_> = (0..10).map(|_| scope.spawn(|| wake(true, &fake))).collect();
            tries.into_iter().map(|one| one.join().unwrap()).collect()
        });
        assert_eq!(fake.starts.load(Ordering::SeqCst), 1);
        let started = woken.iter().filter(|wake| **wake == Wake::Started).count();
        let starting = woken.iter().filter(|wake| **wake == Wake::Starting).count();
        assert_eq!((started, starting), (1, 9));
    }

    #[test]
    fn a_start_that_failed_leaves_the_way_free() {
        let fake = Fake {
            broken: true,
            ..Fake::default()
        };
        assert_eq!(wake(true, &fake), Wake::Failed);
        assert!(!fake.claimed.load(Ordering::SeqCst));
    }

    #[test]
    fn one_claim_at_a_time_holds_for_real() {
        let name = format!("app.zephium.test-{}", std::process::id());
        let first = live::claim(&name);
        assert!(matches!(first, Claim::Ours(_)));
        assert!(matches!(live::claim(&name), Claim::Taken));
        drop(first);
        assert!(matches!(live::claim(&name), Claim::Ours(_)));
    }

    /// Asks the real Explorer to run a harmless program that leaves a file.
    #[test]
    #[ignore = "needs a desktop with Explorer"]
    fn explorer_starts_a_program_that_is_no_child_of_ours() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("a script.cmd");
        std::fs::write(&script, "@echo %1> \"%~dp0ran.txt\"\r\n").unwrap();
        assert!(live::ask_explorer(script, "--background".into()));
        let ran = folder.path().join("ran.txt");
        let said = (0..100).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::read_to_string(&ran)
                .ok()
                .filter(|said| !said.is_empty())
        });
        assert_eq!(said.unwrap().trim(), "--background");
    }
}
