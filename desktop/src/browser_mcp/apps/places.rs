//! Where the apps and their settings are on this computer.

use std::path::{Path, PathBuf};

/// Every folder this module may look in. The rest of it asks the system for
/// nothing, so a test can never reach the settings of a real app.
#[derive(Clone, Debug, Default)]
pub(crate) struct Places {
    pub home: PathBuf,
    pub roaming: PathBuf,
    pub local: PathBuf,
    /// Folders with programs, absolute ones only.
    pub path: Vec<PathBuf>,
    pub codex_home: Option<PathBuf>,
    pub claude_dir: Option<PathBuf>,
    /// WorkBuddy is in Windows' list of installed programs. Its folders stay
    /// behind when it is removed, so they prove nothing.
    pub workbuddy: bool,
}

impl Places {
    /// The only place that reads the environment, a known folder or the
    /// registry. Blocks on the registry for a moment.
    #[cfg(windows)]
    pub(crate) fn live() -> Option<Self> {
        use windows::Win32::UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData,
        };
        let folder = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|folder| folder.is_absolute())
        };
        let home = system::known_folder(&FOLDERID_Profile)?;
        let roaming = system::known_folder(&FOLDERID_RoamingAppData)?;
        // Both installers add their folder to the path, but a Zephium that
        // was already running does not see that.
        let usual = [home.join(r".local\bin"), roaming.join("npm")];
        let listed = std::env::var_os("PATH").unwrap_or_default();
        Some(Self {
            local: system::known_folder(&FOLDERID_LocalAppData)?,
            path: program_folders(std::env::split_paths(&listed).chain(usual)),
            codex_home: folder("CODEX_HOME"),
            claude_dir: folder("CLAUDE_CONFIG_DIR"),
            workbuddy: system::installed_names().any(|name| is_workbuddy(&name)),
            home,
            roaming,
        })
    }

    #[cfg(not(windows))]
    pub(crate) fn live() -> Option<Self> {
        None
    }

    /// The first of `names` in a folder of the path, folder by folder.
    pub(super) fn program(&self, names: &[&str]) -> Option<PathBuf> {
        self.path
            .iter()
            .flat_map(|folder| names.iter().map(|name| folder.join(name)))
            .find(|file| file.is_file())
    }

    /// A program installed for this account alone.
    pub(super) fn has_program(&self, below: &str) -> bool {
        self.local.join("Programs").join(below).is_file()
    }

    /// The folder Windows keeps for a store package while it is installed.
    pub(super) fn has_package(&self, family: &str) -> bool {
        self.package(family).is_dir()
    }

    pub(super) fn package(&self, family: &str) -> PathBuf {
        self.local.join("Packages").join(family)
    }

    /// As the person reads it, with their own folder as `~`.
    pub(super) fn shown(&self, file: &Path) -> String {
        match file.strip_prefix(&self.home) {
            Ok(rest) if !self.home.as_os_str().is_empty() => {
                Path::new("~").join(rest).display().to_string()
            }
            _ => file.display().to_string(),
        }
    }
}

/// A relative folder would mean whatever folder Zephium was started in.
#[cfg(any(windows, test))]
pub(super) fn program_folders(folders: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut kept: Vec<PathBuf> = Vec::new();
    for folder in folders {
        if folder.is_absolute() && !kept.contains(&folder) {
            kept.push(folder);
        }
    }
    kept
}

#[cfg(any(windows, test))]
pub(super) fn is_workbuddy(name: &str) -> bool {
    name.starts_with("WorkBuddy")
}

#[cfg(windows)]
mod system {
    use std::path::PathBuf;

    use windows::core::{w, GUID, PCWSTR, PWSTR};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
        HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_SAM_FLAGS,
        RRF_RT_REG_SZ,
    };
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    /// The longest name a key may have, and its end.
    const KEY_CHARS: usize = 256;
    /// A longer display name is not one we look for.
    const NAME_CHARS: usize = 512;
    const MOST_PROGRAMS: u32 = 10_000;

    pub(super) fn known_folder(id: &GUID) -> Option<PathBuf> {
        // SAFETY: the buffer the call returns is read before it is freed, and
        // freed once.
        unsafe {
            let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let path = text.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(text.0.cast()));
            path.filter(|path| path.is_absolute())
        }
    }

    /// The names under Windows' "Installed apps", for this account and for
    /// every one.
    pub(super) fn installed_names() -> impl Iterator<Item = String> {
        [
            (HKEY_CURRENT_USER, KEY_READ),
            (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_64KEY),
            (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_32KEY),
        ]
        .into_iter()
        .filter_map(|(root, access)| Uninstall::open(root, access))
        .flat_map(|key| (0..MOST_PROGRAMS).map_while(move |index| key.name(index)))
        .flatten()
    }

    struct Uninstall(HKEY);

    impl Uninstall {
        fn open(root: HKEY, access: REG_SAM_FLAGS) -> Option<Self> {
            let mut key = HKEY::default();
            // SAFETY: the name is a constant and `key` outlives the call.
            let opened = unsafe {
                RegOpenKeyExW(
                    root,
                    w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall"),
                    None,
                    access,
                    &mut key,
                )
            };
            (opened == ERROR_SUCCESS).then_some(Self(key))
        }

        /// The outer `None` means there is no such entry, the inner one that
        /// it shows no name.
        fn name(&self, index: u32) -> Option<Option<String>> {
            let mut entry = [0_u16; KEY_CHARS];
            let mut length = KEY_CHARS as u32;
            // SAFETY: the buffer holds `length` characters and the call ends
            // the name inside it.
            let listed = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(entry.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if listed != ERROR_SUCCESS {
                return None;
            }
            let mut name = [0_u16; NAME_CHARS];
            let mut bytes = std::mem::size_of_val(&name) as u32;
            // SAFETY: `entry` was just ended by the system, and `bytes` is
            // the size of the buffer.
            let read = unsafe {
                RegGetValueW(
                    self.0,
                    PCWSTR(entry.as_ptr()),
                    w!("DisplayName"),
                    RRF_RT_REG_SZ,
                    None,
                    Some(name.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
            };
            Some((read == ERROR_SUCCESS).then(|| {
                let end = name.iter().position(|unit| *unit == 0);
                String::from_utf16_lossy(&name[..end.unwrap_or(name.len())])
            }))
        }
    }

    impl Drop for Uninstall {
        fn drop(&mut self) {
            // SAFETY: opened by `open` and closed only here.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}
