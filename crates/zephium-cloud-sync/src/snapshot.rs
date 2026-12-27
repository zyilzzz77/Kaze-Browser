//! What this computer held before a restore, kept beside its profile so that a
//! restore can be taken back by hand. The newest few stay.

use std::path::{Path, PathBuf};

use crate::{Category, CloudError};

const KEPT: usize = 5;
const PREFIX: &str = "pre-cloud-import-";

pub struct Snapshots(PathBuf);

impl Snapshots {
    pub fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// Writes one, whole or not at all, and lets the oldest go. `sealed` holds
    /// what may lie on a disk: a vault only as its passphrase or this computer
    /// sealed it.
    pub fn keep(&self, at: i64, sealed: &[(Category, Vec<u8>)]) -> Result<PathBuf, CloudError> {
        let failed = |_| CloudError::Local;
        std::fs::create_dir_all(&self.0).map_err(failed)?;
        let folder = self.0.join(format!("{PREFIX}{at}"));
        let unfinished = self.0.join(format!(".{PREFIX}{at}"));
        let _ = std::fs::remove_dir_all(&unfinished);
        std::fs::create_dir(&unfinished).map_err(failed)?;
        for (category, bytes) in sealed {
            std::fs::write(unfinished.join(category.file()), bytes).map_err(failed)?;
        }
        std::fs::rename(&unfinished, &folder).map_err(failed)?;
        self.let_go();
        Ok(folder)
    }

    /// Those there are, newest first.
    pub fn list(&self) -> Vec<PathBuf> {
        let mut found: Vec<(i64, PathBuf)> = std::fs::read_dir(&self.0)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| Some((taken_at(&entry.path())?, entry.path())))
            .collect();
        found.sort_unstable_by_key(|(at, _)| std::cmp::Reverse(*at));
        found.into_iter().map(|(_, path)| path).collect()
    }

    fn let_go(&self) {
        for old in self.list().into_iter().skip(KEPT) {
            let _ = std::fs::remove_dir_all(old);
        }
    }
}

fn taken_at(path: &Path) -> Option<i64> {
    path.file_name()?
        .to_str()?
        .strip_prefix(PREFIX)?
        .parse()
        .ok()
}
