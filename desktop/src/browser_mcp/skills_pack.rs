//! Safe, atomic 1-click installer & uninstaller for Zephium's master `SKILL.md`
//! across locally installed AI agent harnesses.
//!
//! Security invariants:
//! - Never runs automatically on startup; only invoked by explicit user click.
//! - Rejects symlinks and Windows `FILE_ATTRIBUTE_REPARSE_POINT` across the
//!   entire target directory chain (`<root>`, `skills/`, `zephium-browser/`,
//!   and `SKILL.md`), including custom `$CODEX_HOME` / `$CLAUDE_CONFIG_DIR`.
//! - Idempotent: compares installed bytes vs embedded `SKILL_MARKDOWN` and
//!   skips writing/backing up when already identical (`UpToDate`).
//! - Atomic write via `NamedTempFile` + `sync_all` + `persist` with
//!   `.zephium-backup` created only when overwriting differing content.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;
use zephium_browser_mcp::SKILL_MARKDOWN;

use super::apps::Places;
use super::commands::{
    BrowserMcpSkillActionResult, BrowserMcpSkillState, BrowserMcpSkillTarget,
    BrowserMcpSkillsStatus,
};

const SKILL_DIR_NAME: &str = "zephium-browser";
const SKILL_FILE_NAME: &str = "SKILL.md";
const BACKUP_SUFFIX: &str = ".zephium-backup";
const MAX_SKILL_BYTES: u64 = 512 * 1024;
const LIVE_TOOL_COUNT: u32 = 34;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

struct HarnessSpec {
    id: &'static str,
    name: &'static str,
    root: fn(&Places) -> PathBuf,
    detected: fn(&Places, &Path) -> bool,
}

static HARNESSES: [HarnessSpec; 5] = [
    HarnessSpec {
        id: "claude",
        name: "Claude Code",
        root: |places| {
            places
                .claude_dir
                .clone()
                .unwrap_or_else(|| places.home.join(".claude"))
        },
        detected: |places, root| {
            root.is_dir() || places.program(&["claude.exe", "claude.cmd"]).is_some()
        },
    },
    HarnessSpec {
        id: "gemini",
        name: "Gemini CLI & Antigravity",
        root: |places| places.home.join(".gemini"),
        detected: |places, root| {
            root.is_dir() || places.program(&["gemini.cmd", "agy.exe"]).is_some()
        },
    },
    HarnessSpec {
        id: "agents",
        name: "Universal Agents",
        root: |places| places.home.join(".agents"),
        detected: |_places, root| root.is_dir(),
    },
    HarnessSpec {
        id: "codex",
        name: "Codex",
        root: |places| {
            places
                .codex_home
                .clone()
                .unwrap_or_else(|| places.home.join(".codex"))
        },
        detected: |places, root| {
            root.is_dir() || places.program(&["codex.exe", "codex.cmd"]).is_some()
        },
    },
    HarnessSpec {
        id: "cursor",
        name: "Cursor",
        root: |places| places.home.join(".cursor"),
        detected: |places, root| {
            root.is_dir()
                || places.has_program(r"cursor\Cursor.exe")
                || places.program(&["cursor.cmd"]).is_some()
        },
    },
];

struct TargetPaths {
    root: PathBuf,
    skills_dir: PathBuf,
    skill_dir: PathBuf,
    skill_file: PathBuf,
}

fn paths_for(spec: &HarnessSpec, places: &Places) -> TargetPaths {
    let root = (spec.root)(places);
    let skills_dir = root.join("skills");
    let skill_dir = skills_dir.join(SKILL_DIR_NAME);
    let skill_file = skill_dir.join(SKILL_FILE_NAME);
    TargetPaths {
        root,
        skills_dir,
        skill_dir,
        skill_file,
    }
}

fn is_symlink_or_reparse(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Ok(true);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt as _;
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// Validates that `root` is absolute and NO existing component in the chain
/// (`root`, `skills/`, `zephium-browser/`, `SKILL.md`) is a symlink or Windows
/// reparse point.
fn verify_chain_safe(paths: &TargetPaths) -> Result<(), &'static str> {
    if !paths.root.is_absolute() {
        return Err("Refused: skill root path is not absolute.");
    }
    for component in [
        paths.root.as_path(),
        paths.skills_dir.as_path(),
        paths.skill_dir.as_path(),
        paths.skill_file.as_path(),
    ] {
        match is_symlink_or_reparse(component) {
            Ok(true) => {
                return Err("Refused: target path contains a symlink or reparse point.");
            }
            Ok(false) => {}
            Err(_) => {
                return Err("Refused: unable to inspect target skill path.");
            }
        }
    }
    Ok(())
}

fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    match File::open(path) {
        Ok(file) => {
            let mut buf = Vec::new();
            file.take(MAX_SKILL_BYTES + 1)
                .read_to_end(&mut buf)
                .map_err(|_| "Unable to read existing SKILL.md.")?;
            if buf.len() as u64 > MAX_SKILL_BYTES {
                return Err("Existing SKILL.md exceeds maximum safe size.");
            }
            Ok(Some(buf))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Unable to open existing SKILL.md."),
    }
}

fn inspect_state(paths: &TargetPaths) -> BrowserMcpSkillState {
    if verify_chain_safe(paths).is_err() {
        return BrowserMcpSkillState::Unreadable;
    }
    match read_bounded(&paths.skill_file) {
        Ok(None) => BrowserMcpSkillState::NotInstalled,
        Ok(Some(existing)) => {
            if existing.as_slice() == SKILL_MARKDOWN.as_bytes() {
                BrowserMcpSkillState::UpToDate
            } else {
                BrowserMcpSkillState::UpdateAvailable
            }
        }
        Err(_) => BrowserMcpSkillState::Unreadable,
    }
}

fn display_path(places: &Places, path: &Path) -> String {
    match path.strip_prefix(&places.home) {
        Ok(rest) if !places.home.as_os_str().is_empty() => {
            Path::new("~").join(rest).display().to_string()
        }
        _ => path.display().to_string(),
    }
}

/// Inspects all supported local skill harnesses without modifying any file.
pub(super) fn status(places: &Places) -> BrowserMcpSkillsStatus {
    let targets = HARNESSES
        .iter()
        .map(|spec| {
            let paths = paths_for(spec, places);
            let detected = (spec.detected)(places, &paths.root);
            let state = inspect_state(&paths);
            BrowserMcpSkillTarget {
                id: spec.id.to_owned(),
                name: spec.name.to_owned(),
                detected,
                state,
                file: display_path(places, &paths.skill_file),
            }
        })
        .collect();
    BrowserMcpSkillsStatus {
        prompt_count: zephium_browser_mcp::PROMPT_COUNT as u32,
        tool_count: LIVE_TOOL_COUNT,
        targets,
    }
}

fn write_atomic(dir: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let make = |path: &Path| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
    };
    let mut temp: NamedTempFile = tempfile::Builder::new().make_in(dir, make)?;
    temp.as_file_mut().write_all(bytes)?;
    temp.as_file_mut().sync_all()?;
    temp.persist(target).map(|_| ()).map_err(|err| err.error)
}

fn failed_result(message: impl Into<String>) -> BrowserMcpSkillActionResult {
    BrowserMcpSkillActionResult {
        done: false,
        changed: false,
        backup: None,
        error: Some(message.into()),
    }
}

/// Installs or updates `SKILL.md` for one harness (`target_id`), idempotently.
pub(super) fn install(places: &Places, target_id: &str) -> BrowserMcpSkillActionResult {
    let Some(spec) = HARNESSES.iter().find(|spec| spec.id == target_id) else {
        return failed_result("Unknown skill target.");
    };
    let paths = paths_for(spec, places);
    if let Err(msg) = verify_chain_safe(&paths) {
        return failed_result(msg);
    }

    let existing = match read_bounded(&paths.skill_file) {
        Ok(bytes) => bytes,
        Err(msg) => return failed_result(msg),
    };

    // Idempotent fast path: identical content -> no write, no backup.
    if existing.as_deref() == Some(SKILL_MARKDOWN.as_bytes()) {
        return BrowserMcpSkillActionResult {
            done: true,
            changed: false,
            backup: None,
            error: None,
        };
    }

    if std::fs::create_dir_all(&paths.skill_dir).is_err() {
        return failed_result("Unable to create skill directory.");
    }
    // Re-check chain after directory creation to close TOCTOU window.
    if let Err(msg) = verify_chain_safe(&paths) {
        return failed_result(msg);
    }

    let backup_path = if let Some(old_bytes) = existing {
        let backup = paths
            .skill_dir
            .join(format!("{SKILL_FILE_NAME}{BACKUP_SUFFIX}"));
        if is_symlink_or_reparse(&backup).unwrap_or(true) {
            return failed_result("Refused: backup path is a symlink or reparse point.");
        }
        if write_atomic(&paths.skill_dir, &backup, &old_bytes).is_err() {
            return failed_result("Unable to create backup before updating SKILL.md.");
        }
        Some(display_path(places, &backup))
    } else {
        None
    };

    if write_atomic(
        &paths.skill_dir,
        &paths.skill_file,
        SKILL_MARKDOWN.as_bytes(),
    )
    .is_err()
    {
        return failed_result("Unable to write SKILL.md atomically.");
    }

    BrowserMcpSkillActionResult {
        done: true,
        changed: true,
        backup: backup_path,
        error: None,
    }
}

/// Safely removes `SKILL.md` (and empty `zephium-browser/` folder) for one harness.
pub(super) fn uninstall(places: &Places, target_id: &str) -> BrowserMcpSkillActionResult {
    let Some(spec) = HARNESSES.iter().find(|spec| spec.id == target_id) else {
        return failed_result("Unknown skill target.");
    };
    let paths = paths_for(spec, places);
    if let Err(msg) = verify_chain_safe(&paths) {
        return failed_result(msg);
    }
    if !paths.skill_file.exists() {
        return BrowserMcpSkillActionResult {
            done: true,
            changed: false,
            backup: None,
            error: None,
        };
    }
    if std::fs::remove_file(&paths.skill_file).is_err() {
        return failed_result("Unable to remove SKILL.md.");
    }
    // Best-effort cleanup of empty zephium-browser/ folder; leaves skills/ intact.
    let _ = std::fs::remove_dir(&paths.skill_dir);
    BrowserMcpSkillActionResult {
        done: true,
        changed: true,
        backup: None,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_places(dir: &TempDir) -> Places {
        let home = dir.path().to_path_buf();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".gemini")).unwrap();
        Places {
            home: home.clone(),
            roaming: home.join("AppData").join("Roaming"),
            local: home.join("AppData").join("Local"),
            path: Vec::new(),
            codex_home: None,
            claude_dir: None,
            workbuddy: false,
        }
    }

    #[test]
    fn install_is_idempotent_backs_up_on_update_and_uninstalls_cleanly() {
        let dir = TempDir::new().unwrap();
        let places = test_places(&dir);

        let before = status(&places);
        assert_eq!(before.prompt_count, 8);
        assert_eq!(before.tool_count, 34);
        let claude = before.targets.iter().find(|t| t.id == "claude").unwrap();
        assert!(claude.detected);
        assert_eq!(claude.state, BrowserMcpSkillState::NotInstalled);

        // 1. Fresh install -> UpToDate, no backup
        let first = install(&places, "claude");
        assert!(first.done && first.changed && first.backup.is_none());
        let after_first = status(&places);
        let claude = after_first
            .targets
            .iter()
            .find(|t| t.id == "claude")
            .unwrap();
        assert_eq!(claude.state, BrowserMcpSkillState::UpToDate);

        // 2. Second install -> idempotent no-op, still no backup
        let second = install(&places, "claude");
        assert!(second.done && !second.changed && second.backup.is_none());
        let skill_dir = dir
            .path()
            .join(".claude")
            .join("skills")
            .join("zephium-browser");
        assert!(!skill_dir.join("SKILL.md.zephium-backup").exists());

        // 3. Modify SKILL.md -> UpdateAvailable -> install creates backup & restores content
        let skill_file = skill_dir.join("SKILL.md");
        std::fs::write(&skill_file, b"old custom content").unwrap();
        let modified = status(&places);
        let claude = modified.targets.iter().find(|t| t.id == "claude").unwrap();
        assert_eq!(claude.state, BrowserMcpSkillState::UpdateAvailable);

        let updated = install(&places, "claude");
        assert!(updated.done && updated.changed && updated.backup.is_some());
        assert_eq!(
            std::fs::read_to_string(skill_dir.join("SKILL.md.zephium-backup")).unwrap(),
            "old custom content"
        );
        assert_eq!(
            std::fs::read_to_string(&skill_file).unwrap(),
            SKILL_MARKDOWN
        );

        // 4. Uninstall removes SKILL.md cleanly
        let removed = uninstall(&places, "claude");
        assert!(removed.done && removed.changed);
        assert!(!skill_file.exists());
        let after_remove = status(&places);
        let claude = after_remove
            .targets
            .iter()
            .find(|t| t.id == "claude")
            .unwrap();
        assert_eq!(claude.state, BrowserMcpSkillState::NotInstalled);
    }

    #[test]
    fn relative_codex_home_is_rejected_as_unreadable() {
        let dir = TempDir::new().unwrap();
        let mut places = test_places(&dir);
        places.codex_home = Some(PathBuf::from("relative/codex"));

        let st = status(&places);
        let codex = st.targets.iter().find(|t| t.id == "codex").unwrap();
        assert_eq!(codex.state, BrowserMcpSkillState::Unreadable);

        let res = install(&places, "codex");
        assert!(!res.done);
        assert!(res.error.is_some());
    }
}
