//! Lets the installer replace the program a bridge runs.
//!
//! The installer closes whatever runs that program, but has no right to close
//! a bridge whose agent was started as administrator. It would give up, after
//! Zephium has closed for the update. So such a bridge says that it is there
//! and looks out for the installer's wish that it ends. Both signs are
//! mutexes, which go with the process that made them. The other side is in
//! `windows/installer-hooks.nsh`.

/// Ends when this bridge has to go. One the installer can close by itself
/// waits for nothing.
#[cfg(not(windows))]
pub(super) async fn asked_to(_identifier: &str) {
    std::future::pending().await
}

#[cfg(windows)]
pub(super) async fn asked_to(identifier: &str) {
    if live::is_raised() {
        live::watch(identifier).await;
    } else {
        std::future::pending().await
    }
}

#[cfg(windows)]
mod live {
    use std::time::Duration;

    use windows::core::HSTRING;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken};

    use crate::background_launch::is_held;

    /// The installer waits for five seconds.
    const LOOK: Duration = Duration::from_millis(500);
    pub(super) const HERE: &str = "-mcp-raised";
    pub(super) const LEAVE: &str = "-mcp-leave";

    pub(super) async fn watch(identifier: &str) {
        let here = HSTRING::from(format!("{identifier}{HERE}"));
        // SAFETY: the name lives through the call. The handle is left open on
        // purpose: the sign must stay until the process has really ended.
        let _ = unsafe { CreateMutexW(None, false, &here) };
        let leave = format!("{identifier}{LEAVE}");
        while !is_held(&leave) {
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Whether this process has the rights of an administrator. One that
    /// cannot tell looks out for the installer as well.
    pub(super) fn is_raised() -> bool {
        let mut token = HANDLE::default();
        let mut elevation = TOKEN_ELEVATION::default();
        let mut written = 0;
        // SAFETY: the process handle is a constant that is never closed. The
        // token is closed once, after its only use, and the value it is read
        // into is as long as is said.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return true;
            }
            let read = GetTokenInformation(
                token,
                TokenElevation,
                Some(std::ptr::from_mut(&mut elevation).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut written,
            );
            let _ = CloseHandle(token);
            read.is_err() || elevation.TokenIsElevated != 0
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::time::Duration;

    use windows::core::HSTRING;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::CreateMutexW;

    use super::live::{watch, HERE, LEAVE};
    use crate::background_launch::is_held;

    #[tokio::test]
    async fn a_bridge_the_installer_cannot_close_leaves_when_it_is_asked_to() {
        let identifier = format!("app.zephium.test-leave-{}", std::process::id());
        let mut watching = Box::pin(watch(&identifier));
        let early = tokio::time::timeout(Duration::from_millis(50), &mut watching).await;
        assert!(early.is_err(), "nobody asked yet");
        assert!(is_held(&format!("{identifier}{HERE}")));
        let name = HSTRING::from(format!("{identifier}{LEAVE}"));
        // SAFETY: the name lives through the call; the handle is closed below.
        let asking = unsafe { CreateMutexW(None, false, &name) }.unwrap();
        tokio::time::timeout(Duration::from_secs(5), watching)
            .await
            .expect("it leaves within the time the installer waits");
        // SAFETY: the handle from above, closed once.
        unsafe { CloseHandle(asking) }.unwrap();
    }

    /// The program and the installer have to use the same names, before the
    /// installer looks at who has the program open.
    #[test]
    fn the_installer_asks_by_the_same_names() {
        let hooks = include_str!("../../windows/installer-hooks.nsh");
        for name in [HERE, LEAVE] {
            let named = format!("\"${{BUNDLEID}}{name}\"");
            assert_eq!(hooks.matches(&named).count(), 1, "{named}");
        }
        for hook in ["NSIS_HOOK_PREINSTALL", "NSIS_HOOK_PREUNINSTALL"] {
            let hook = hooks.split(&format!("!macro {hook}")).nth(1).unwrap();
            let hook = hook.split("!macroend").next().unwrap();
            assert!(hook.contains("!insertmacro ASK_BRIDGES_TO_LEAVE"));
        }
    }
}
