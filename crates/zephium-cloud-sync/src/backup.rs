//! The folder a backup is: one for each version of Zephium, six folders in it
//! and a manifest that says what they hold. The manifest is written last, so
//! what it describes is there.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::drive::Drive;
use crate::{digest, Category, CloudError, Http};

const PREFIX: &str = "Backup Settingan Kaze Version (";
const LEGACY_PREFIX: &str = "Backup Settingan Zephium Version (";
const LIST_QUERY_PREFIX: &str = "Backup Settingan ";
pub const MANIFEST_FILE: &str = "manifest.json";
/// The most one category may weigh.
pub const MAX_PAYLOAD: usize = 32 * 1024 * 1024;
const MAX_MANIFEST: usize = 256 * 1024;
const MAX_BACKUPS: usize = 40;

/// The name of the folder a version keeps its backup in.
pub fn folder_name(version: &str) -> String {
    format!("{PREFIX}{version})")
}

/// The version a folder is for, if it is a Kaze or legacy Zephium backup folder.
pub fn version_of(name: &str) -> Option<&str> {
    name.strip_prefix(PREFIX)
        .or_else(|| name.strip_prefix(LEGACY_PREFIX))?
        .strip_suffix(')')
        .filter(|version| {
            !version.is_empty() && version.len() <= 64 && !version.contains(['(', ')'])
        })
}

/// What the manifest says of one category.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub file: String,
    /// Of the file as it lies in Drive.
    pub sha256: String,
    pub bytes: u64,
    pub items: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub schema: u32,
    pub app_version: String,
    pub device: String,
    /// Unix seconds.
    pub saved_at: i64,
    pub categories: BTreeMap<Category, Entry>,
}

/// A backup there is in Drive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub folder: String,
    pub version: String,
    /// None for a folder whose backup never came to its end.
    pub manifest: Option<Manifest>,
}

/// One category, ready to go.
pub struct Payload {
    pub category: Category,
    pub bytes: Zeroizing<Vec<u8>>,
    pub items: u64,
}

/// Whose backup it is that is written.
pub struct Target<'a> {
    pub version: &'a str,
    pub device: &'a str,
    pub saved_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Folder,
    Upload(Category),
    Finish,
}

/// Where the parts of a backup are, so that the next one need not look.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub root: String,
    pub folders: BTreeMap<Category, String>,
    pub files: BTreeMap<Category, String>,
    pub manifest: Option<String>,
}

impl Layout {
    /// Finds the folder of `version` and its six, and makes what is missing.
    pub async fn ensure(http: &Http, token: &str, version: &str) -> Result<Self, CloudError> {
        let drive = Drive { http, token };
        let (root, created) = drive.root_folder(&folder_name(version)).await?;
        let mut layout = Self {
            root,
            ..Self::default()
        };
        let [b, p, s, sp, a, e] = Category::ALL;
        if created {
            let (fb, fp, fs, fsp, fa, fe) = tokio::try_join!(
                drive.make_folder(Some(&layout.root), b.folder()),
                drive.make_folder(Some(&layout.root), p.folder()),
                drive.make_folder(Some(&layout.root), s.folder()),
                drive.make_folder(Some(&layout.root), sp.folder()),
                drive.make_folder(Some(&layout.root), a.folder()),
                drive.make_folder(Some(&layout.root), e.folder()),
            )?;
            for (category, folder) in [(b, fb), (p, fp), (s, fs), (sp, fsp), (a, fa), (e, fe)] {
                layout.folders.insert(category, folder);
            }
            return Ok(layout);
        }
        let existing = drive.sub_folders(&layout.root).await?;
        let ensure_one = |category: Category| {
            let existing = existing
                .iter()
                .find(|found| found.name == category.folder())
                .map(|found| found.id.clone());
            let root = layout.root.as_str();
            let drive = &drive;
            async move {
                match existing {
                    Some(folder) => {
                        let file = drive.child(&folder, category.file()).await?;
                        Ok::<_, CloudError>((category, folder, file))
                    }
                    None => {
                        let folder = drive.make_folder(Some(root), category.folder()).await?;
                        Ok((category, folder, None))
                    }
                }
            }
        };
        let (rb, rp, rs, rsp, ra, re, manifest) = tokio::try_join!(
            ensure_one(b),
            ensure_one(p),
            ensure_one(s),
            ensure_one(sp),
            ensure_one(a),
            ensure_one(e),
            drive.child(&layout.root, MANIFEST_FILE),
        )?;
        for (category, folder, file) in [rb, rp, rs, rsp, ra, re] {
            if let Some(file) = file {
                layout.files.insert(category, file);
            }
            layout.folders.insert(category, folder);
        }
        layout.manifest = manifest;
        Ok(layout)
    }

    /// The backup of `version`, if Drive has one (prefers Kaze folder, falls
    /// back to legacy Zephium folder). Makes nothing.
    pub async fn find(
        http: &Http,
        token: &str,
        version: &str,
    ) -> Result<Option<Backup>, CloudError> {
        let name = folder_name(version);
        let drive = Drive { http, token };
        let found = if let Some(hit) = drive
            .folders(&name)
            .await?
            .into_iter()
            .find(|found| found.name == name)
        {
            Some(hit)
        } else {
            let legacy = format!("{LEGACY_PREFIX}{version})");
            drive
                .folders(&legacy)
                .await?
                .into_iter()
                .find(|found| found.name == legacy)
        };
        let Some(found) = found else {
            return Ok(None);
        };
        Ok(Some(Backup {
            manifest: manifest(&drive, &found.id).await?,
            folder: found.id,
            version: version.to_owned(),
        }))
    }

    /// What the manifest says now, for a check before anything is written.
    pub async fn manifest(&self, http: &Http, token: &str) -> Result<Manifest, CloudError> {
        let drive = Drive { http, token };
        match &self.manifest {
            Some(id) => read_manifest(&drive, id).await,
            None => Ok(Manifest::default()),
        }
    }

    /// Writes `payloads` and then the manifest, which goes on naming the
    /// categories that are not among them.
    pub async fn push(
        &mut self,
        http: &Http,
        token: &str,
        target: &Target<'_>,
        mut manifest: Manifest,
        payloads: &[Payload],
        mut step: impl FnMut(Step),
    ) -> Result<Manifest, CloudError> {
        let drive = Drive { http, token };
        for payload in payloads {
            if payload.bytes.len() > MAX_PAYLOAD {
                return Err(CloudError::TooLarge);
            }
            step(Step::Upload(payload.category));
            let folder = self
                .folders
                .get(&payload.category)
                .ok_or(CloudError::Gone)?;
            let file = drive
                .write(
                    folder,
                    self.files.get(&payload.category).map(String::as_str),
                    payload.category.file(),
                    &payload.bytes,
                )
                .await?;
            self.files.insert(payload.category, file);
            manifest.categories.insert(
                payload.category,
                Entry {
                    file: format!("{}/{}", payload.category.folder(), payload.category.file()),
                    sha256: digest(&payload.bytes),
                    bytes: payload.bytes.len() as u64,
                    items: payload.items,
                },
            );
        }
        step(Step::Finish);
        manifest.schema = 1;
        manifest.app_version = target.version.to_owned();
        manifest.device = target.device.to_owned();
        manifest.saved_at = target.saved_at;
        let text = serde_json::to_vec_pretty(&manifest).map_err(|_| CloudError::Malformed)?;
        let id = drive
            .write(&self.root, self.manifest.as_deref(), MANIFEST_FILE, &text)
            .await?;
        self.manifest = Some(id);
        Ok(manifest)
    }
}

async fn read_manifest(drive: &Drive<'_>, id: &str) -> Result<Manifest, CloudError> {
    let bytes = drive.read(id, MAX_MANIFEST).await?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| CloudError::Malformed)?;
    // One of a later Zephium may mean something else by it.
    if manifest.schema > 1 {
        return Err(CloudError::Malformed);
    }
    Ok(manifest)
}

async fn manifest(drive: &Drive<'_>, folder: &str) -> Result<Option<Manifest>, CloudError> {
    let Some(id) = drive.child(folder, MANIFEST_FILE).await? else {
        return Ok(None);
    };
    match read_manifest(drive, &id).await {
        Ok(manifest) => Ok(Some(manifest)),
        Err(CloudError::Malformed | CloudError::TooLarge | CloudError::Gone) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Backup {
    /// Every backup in Drive, the latest first.
    pub async fn list(http: &Http, token: &str) -> Result<Vec<Self>, CloudError> {
        let drive = Drive { http, token };
        let mut backups = Vec::new();
        for found in drive.folders(LIST_QUERY_PREFIX.trim_end()).await? {
            let Some(version) = version_of(&found.name) else {
                continue;
            };
            backups.push(Self {
                version: version.to_owned(),
                manifest: manifest(&drive, &found.id).await?,
                folder: found.id,
            });
            if backups.len() == MAX_BACKUPS {
                break;
            }
        }
        backups.sort_by_key(|backup| {
            std::cmp::Reverse(backup.manifest.as_ref().map_or(0, |one| one.saved_at))
        });
        Ok(backups)
    }

    /// Reads one category, and takes it only if it is what the manifest says.
    pub async fn read(
        &self,
        http: &Http,
        token: &str,
        category: Category,
    ) -> Result<Zeroizing<Vec<u8>>, CloudError> {
        let entry = self
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.categories.get(&category))
            .ok_or(CloudError::Gone)?;
        let drive = Drive { http, token };
        let folder = drive
            .child(&self.folder, category.folder())
            .await?
            .ok_or(CloudError::Gone)?;
        let file = drive
            .child(&folder, category.file())
            .await?
            .ok_or(CloudError::Gone)?;
        let bytes = drive.read(&file, MAX_PAYLOAD).await?;
        if digest(&bytes) != entry.sha256 {
            return Err(CloudError::Malformed);
        }
        Ok(bytes)
    }
}
