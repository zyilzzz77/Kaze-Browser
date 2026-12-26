//! Per-Space (`storage_profile`) Autofill & Save Manager SQLite persistence.
//!
//! All secrets (passwords, payment card PANs, general form answers) are stored
//! exclusively as caller-encrypted opaque BLOBs. So is a payment card's security
//! code, which is null for every card whose owner did not ask to keep it.

use rusqlite::params;
use sha2::{Digest, Sha256};

use zephium_core::autofill::{
    AutofillNeverCategory, CardKind, MAX_CARDS_PER_SPACE, MAX_FORM_ENTRIES_PER_SPACE,
    MAX_LOGINS_PER_SPACE, MAX_NEVER_SAVE_PER_SPACE,
};
use zephium_core::ids::ProfileId;

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredLoginRecord {
    pub id: String,
    pub storage_profile: ProfileId,
    pub origin: String,
    pub username: String,
    pub password_enc: Vec<u8>,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: Option<i64>,
    pub use_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCardRecord {
    pub id: String,
    pub storage_profile: ProfileId,
    pub nickname: String,
    pub cardholder_name: String,
    pub pan_enc: Vec<u8>,
    pub last4: String,
    pub brand: String,
    pub exp_month: u8,
    pub exp_year: u16,
    pub kind: CardKind,
    /// The sealed security code, where the owner asked to keep it.
    pub code_enc: Option<Vec<u8>>,
    pub billing_postal: String,
    pub billing_country: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredFormEntryRecord {
    pub id: String,
    pub storage_profile: ProfileId,
    pub field_key: String,
    pub value_enc: Vec<u8>,
    pub origin_scope: Option<String>,
    pub last_used_at: i64,
    pub use_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredNeverSaveRecord {
    pub origin: String,
    pub category: AutofillNeverCategory,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct UpsertLoginInput {
    pub id: Option<String>,
    pub origin: String,
    pub username: String,
    pub password_enc: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct UpsertCardInput {
    pub id: Option<String>,
    pub nickname: String,
    pub cardholder_name: String,
    pub pan_enc: Vec<u8>,
    pub last4: String,
    pub brand: String,
    pub exp_month: u8,
    pub exp_year: u16,
    pub kind: CardKind,
    /// The sealed security code, where the owner asked to keep it.
    pub code_enc: Option<Vec<u8>>,
    pub billing_postal: String,
    pub billing_country: String,
}

#[derive(Clone, Debug)]
pub struct UpsertFormEntryInput {
    pub field_key: String,
    pub value_enc: Vec<u8>,
    pub value_hash: [u8; 32],
    pub origin_scope: Option<String>,
}

/// Deterministic SHA-256 deduplication key scoped by `storage_profile` + `field_key`
/// so duplicate form entries upsert cleanly without storing plaintext values.
pub fn form_entry_dedup_hash(storage_profile: ProfileId, field_key: &str, value: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"zephium:form-dedup:v1\0");
    hasher.update(storage_profile.to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(field_key.as_bytes());
    hasher.update(b"\0");
    hasher.update(value.as_bytes());
    hasher.finalize().into()
}

fn new_record_id() -> String {
    ulid::Ulid::new().to_string()
}

impl Hub {
    pub(crate) fn autofill_list_logins(
        &self,
        storage_profile: ProfileId,
        origin_filter: Option<&str>,
    ) -> rusqlite::Result<Vec<StoredLoginRecord>> {
        if !self.knows(storage_profile) {
            return Ok(Vec::new());
        }
        let sp = storage_profile.to_string();
        let mut results = Vec::new();
        if let Some(origin) = origin_filter {
            let mut stmt = self.meta.prepare(
                "SELECT id, origin, username, password_enc, created_at, updated_at, last_used_at, use_count
                 FROM saved_logins
                 WHERE storage_profile = ?1 AND origin = ?2
                 ORDER BY coalesce(last_used_at, updated_at) DESC, username ASC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![sp, origin, MAX_LOGINS_PER_SPACE as i64], |row| {
                Ok(StoredLoginRecord {
                    id: row.get(0)?,
                    storage_profile,
                    origin: row.get(1)?,
                    username: row.get(2)?,
                    password_enc: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                    last_used_at: row.get(6)?,
                    use_count: u32::try_from(row.get::<_, i64>(7)?.max(0)).unwrap_or(u32::MAX),
                })
            })?;
            for row in rows {
                results.push(row?);
            }
        } else {
            let mut stmt = self.meta.prepare(
                "SELECT id, origin, username, password_enc, created_at, updated_at, last_used_at, use_count
                 FROM saved_logins
                 WHERE storage_profile = ?1
                 ORDER BY origin ASC, username ASC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![sp, MAX_LOGINS_PER_SPACE as i64], |row| {
                Ok(StoredLoginRecord {
                    id: row.get(0)?,
                    storage_profile,
                    origin: row.get(1)?,
                    username: row.get(2)?,
                    password_enc: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                    last_used_at: row.get(6)?,
                    use_count: u32::try_from(row.get::<_, i64>(7)?.max(0)).unwrap_or(u32::MAX),
                })
            })?;
            for row in rows {
                results.push(row?);
            }
        }
        Ok(results)
    }

    /// The logins of an origin and, where `domain` names one, of every HTTPS
    /// host under it. The caller settles which of them are the same site.
    pub(crate) fn autofill_list_site_logins(
        &self,
        storage_profile: ProfileId,
        origin: &str,
        domain: Option<&str>,
    ) -> rusqlite::Result<Vec<StoredLoginRecord>> {
        let mut logins = self.autofill_list_logins(storage_profile, Some(origin))?;
        let Some(domain) = domain else {
            return Ok(logins);
        };
        let apex = format!("https://{domain}");
        let under = format!(".{domain}");
        let mut origins = self.meta.prepare(
            "SELECT DISTINCT origin FROM saved_logins
             WHERE storage_profile = ?1 AND origin <> ?2
               AND (origin = ?3
                    OR (substr(origin, 1, 8) = 'https://'
                        AND substr(origin, -length(?4)) = ?4))
             ORDER BY origin LIMIT 32",
        )?;
        let others = origins
            .query_map(
                params![storage_profile.to_string(), origin, apex, under],
                |row| row.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for other in others {
            logins.extend(self.autofill_list_logins(storage_profile, Some(&other))?);
        }
        Ok(logins)
    }

    pub(crate) fn autofill_get_login(
        &self,
        storage_profile: ProfileId,
        id: &str,
    ) -> rusqlite::Result<Option<StoredLoginRecord>> {
        if !self.knows(storage_profile) {
            return Ok(None);
        }
        self.meta
            .query_row(
                "SELECT id, origin, username, password_enc, created_at, updated_at, last_used_at, use_count
                 FROM saved_logins
                 WHERE storage_profile = ?1 AND id = ?2",
                params![storage_profile.to_string(), id],
                |row| {
                    Ok(StoredLoginRecord {
                        id: row.get(0)?,
                        storage_profile,
                        origin: row.get(1)?,
                        username: row.get(2)?,
                        password_enc: row.get(3)?,
                        created_at: row.get(4)?,
                        updated_at: row.get(5)?,
                        last_used_at: row.get(6)?,
                        use_count: u32::try_from(row.get::<_, i64>(7)?.max(0)).unwrap_or(u32::MAX),
                    })
                },
            )
            .optional()
    }

    pub(crate) fn autofill_upsert_login(
        &mut self,
        storage_profile: ProfileId,
        input: &UpsertLoginInput,
    ) -> rusqlite::Result<Option<String>> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(None);
        }
        let sp = storage_profile.to_string();
        let now = now_secs();
        if let Some(id) = input.id.as_deref().filter(|s| s.len() == 26) {
            let changed = self.meta.execute(
                "UPDATE saved_logins
                 SET origin = ?3, username = ?4, password_enc = ?5, updated_at = ?6
                 WHERE storage_profile = ?1 AND id = ?2",
                params![
                    sp,
                    id,
                    input.origin,
                    input.username,
                    input.password_enc,
                    now
                ],
            )?;
            if changed == 1 {
                return Ok(Some(id.to_owned()));
            }
        }
        let existing_id: Option<String> = self
            .meta
            .query_row(
                "SELECT id FROM saved_logins
                 WHERE storage_profile = ?1 AND origin = ?2 AND username = ?3",
                params![sp, input.origin, input.username],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing_id {
            self.meta.execute(
                "UPDATE saved_logins
                 SET password_enc = ?3, updated_at = ?4
                 WHERE storage_profile = ?1 AND id = ?2",
                params![sp, id, input.password_enc, now],
            )?;
            return Ok(Some(id));
        }

        let count: i64 = self.meta.query_row(
            "SELECT count(*) FROM saved_logins WHERE storage_profile = ?1",
            [&sp],
            |r| r.get(0),
        )?;
        if count >= MAX_LOGINS_PER_SPACE as i64 {
            return Ok(None);
        }
        let id = new_record_id();
        self.meta.execute(
            "INSERT INTO saved_logins(id, storage_profile, origin, username, password_enc, created_at, updated_at, last_used_at, use_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, NULL, 0)",
            params![id, sp, input.origin, input.username, input.password_enc, now],
        )?;
        Ok(Some(id))
    }

    /// Writes a batch of imported logins as one change: all of those the vault
    /// has room for, or none. Answers how many were written.
    pub(crate) fn autofill_import_logins(
        &mut self,
        storage_profile: ProfileId,
        inputs: &[UpsertLoginInput],
    ) -> rusqlite::Result<u32> {
        self.meta.execute_batch("SAVEPOINT import_logins")?;
        let mut written = 0;
        for input in inputs {
            match self.autofill_upsert_login(storage_profile, input) {
                Ok(id) => written += u32::from(id.is_some()),
                Err(error) => {
                    self.meta
                        .execute_batch("ROLLBACK TO import_logins; RELEASE import_logins")?;
                    return Err(error);
                }
            }
        }
        self.meta.execute_batch("RELEASE import_logins")?;
        Ok(written)
    }

    pub(crate) fn autofill_touch_login(
        &mut self,
        storage_profile: ProfileId,
        id: &str,
    ) -> rusqlite::Result<bool> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(false);
        }
        let changed = self.meta.execute(
            "UPDATE saved_logins
             SET last_used_at = ?3, use_count = use_count + 1
             WHERE storage_profile = ?1 AND id = ?2",
            params![storage_profile.to_string(), id, now_secs()],
        )?;
        Ok(changed == 1)
    }

    pub(crate) fn autofill_delete_login(
        &mut self,
        storage_profile: ProfileId,
        id: &str,
    ) -> rusqlite::Result<bool> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(false);
        }
        let changed = self.meta.execute(
            "DELETE FROM saved_logins WHERE storage_profile = ?1 AND id = ?2",
            params![storage_profile.to_string(), id],
        )?;
        Ok(changed > 0)
    }

    pub(crate) fn autofill_list_cards(
        &self,
        storage_profile: ProfileId,
    ) -> rusqlite::Result<Vec<StoredCardRecord>> {
        if !self.knows(storage_profile) {
            return Ok(Vec::new());
        }
        let mut stmt = self.meta.prepare(
            "SELECT id, nickname, cardholder_name, pan_enc, last4, brand, exp_month, exp_year, created_at, updated_at, last_used_at, kind, code_enc, billing_postal, billing_country
             FROM saved_cards
             WHERE storage_profile = ?1
             ORDER BY coalesce(last_used_at, updated_at) DESC, id ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![storage_profile.to_string(), MAX_CARDS_PER_SPACE as i64],
            |row| {
                Ok(StoredCardRecord {
                    id: row.get(0)?,
                    storage_profile,
                    nickname: row.get(1)?,
                    cardholder_name: row.get(2)?,
                    pan_enc: row.get(3)?,
                    last4: row.get(4)?,
                    brand: row.get(5)?,
                    exp_month: u8::try_from(row.get::<_, i64>(6)?).unwrap_or(1),
                    exp_year: u16::try_from(row.get::<_, i64>(7)?).unwrap_or(2000),
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                    last_used_at: row.get(10)?,
                    kind: CardKind::parse(&row.get::<_, String>(11)?).unwrap_or_default(),
                    code_enc: row.get(12)?,
                    billing_postal: row.get(13)?,
                    billing_country: row.get(14)?,
                })
            },
        )?;
        let mut results = Vec::new();
        for row in rows {
            results.push(row?);
        }
        Ok(results)
    }

    pub(crate) fn autofill_get_card(
        &self,
        storage_profile: ProfileId,
        id: &str,
    ) -> rusqlite::Result<Option<StoredCardRecord>> {
        if !self.knows(storage_profile) {
            return Ok(None);
        }
        self.meta
            .query_row(
                "SELECT id, nickname, cardholder_name, pan_enc, last4, brand, exp_month, exp_year, created_at, updated_at, last_used_at, kind, code_enc, billing_postal, billing_country
                 FROM saved_cards
                 WHERE storage_profile = ?1 AND id = ?2",
                params![storage_profile.to_string(), id],
                |row| {
                    Ok(StoredCardRecord {
                        id: row.get(0)?,
                        storage_profile,
                        nickname: row.get(1)?,
                        cardholder_name: row.get(2)?,
                        pan_enc: row.get(3)?,
                        last4: row.get(4)?,
                        brand: row.get(5)?,
                        exp_month: u8::try_from(row.get::<_, i64>(6)?).unwrap_or(1),
                        exp_year: u16::try_from(row.get::<_, i64>(7)?).unwrap_or(2000),
                        created_at: row.get(8)?,
                        updated_at: row.get(9)?,
                        last_used_at: row.get(10)?,
                        kind: CardKind::parse(&row.get::<_, String>(11)?).unwrap_or_default(),
                        code_enc: row.get(12)?,
                        billing_postal: row.get(13)?,
                        billing_country: row.get(14)?,
                    })
                },
            )
            .optional()
    }

    pub(crate) fn autofill_upsert_card(
        &mut self,
        storage_profile: ProfileId,
        input: &UpsertCardInput,
    ) -> rusqlite::Result<Option<String>> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(None);
        }
        let sp = storage_profile.to_string();
        let now = now_secs();
        if let Some(id) = input.id.as_deref().filter(|s| s.len() == 26) {
            let changed = self.meta.execute(
                "UPDATE saved_cards
                 SET nickname = ?3, cardholder_name = ?4, pan_enc = ?5, last4 = ?6,
                     brand = ?7, exp_month = ?8, exp_year = ?9, updated_at = ?10,
                     kind = ?11, code_enc = ?12, billing_postal = ?13, billing_country = ?14
                 WHERE storage_profile = ?1 AND id = ?2",
                params![
                    sp,
                    id,
                    input.nickname,
                    input.cardholder_name,
                    input.pan_enc,
                    input.last4,
                    input.brand,
                    i64::from(input.exp_month),
                    i64::from(input.exp_year),
                    now,
                    input.kind.as_str(),
                    input.code_enc,
                    input.billing_postal,
                    input.billing_country,
                ],
            )?;
            if changed == 1 {
                return Ok(Some(id.to_owned()));
            }
        }
        let count: i64 = self.meta.query_row(
            "SELECT count(*) FROM saved_cards WHERE storage_profile = ?1",
            [&sp],
            |r| r.get(0),
        )?;
        if count >= MAX_CARDS_PER_SPACE as i64 {
            return Ok(None);
        }
        let id = new_record_id();
        self.meta.execute(
            "INSERT INTO saved_cards(id, storage_profile, nickname, cardholder_name, pan_enc, last4, brand, exp_month, exp_year, created_at, updated_at, last_used_at, kind, code_enc, billing_postal, billing_country)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, NULL, ?11, ?12, ?13, ?14)",
            params![
                id,
                sp,
                input.nickname,
                input.cardholder_name,
                input.pan_enc,
                input.last4,
                input.brand,
                i64::from(input.exp_month),
                i64::from(input.exp_year),
                now,
                input.kind.as_str(),
                input.code_enc,
                input.billing_postal,
                input.billing_country,
            ],
        )?;
        Ok(Some(id))
    }

    pub(crate) fn autofill_touch_card(
        &mut self,
        storage_profile: ProfileId,
        id: &str,
    ) -> rusqlite::Result<bool> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(false);
        }
        let changed = self.meta.execute(
            "UPDATE saved_cards SET last_used_at = ?3 WHERE storage_profile = ?1 AND id = ?2",
            params![storage_profile.to_string(), id, now_secs()],
        )?;
        Ok(changed == 1)
    }

    pub(crate) fn autofill_delete_card(
        &mut self,
        storage_profile: ProfileId,
        id: &str,
    ) -> rusqlite::Result<bool> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(false);
        }
        let changed = self.meta.execute(
            "DELETE FROM saved_cards WHERE storage_profile = ?1 AND id = ?2",
            params![storage_profile.to_string(), id],
        )?;
        Ok(changed > 0)
    }

    pub(crate) fn autofill_list_form_entries(
        &self,
        storage_profile: ProfileId,
        field_key: Option<&str>,
    ) -> rusqlite::Result<Vec<StoredFormEntryRecord>> {
        if !self.knows(storage_profile) {
            return Ok(Vec::new());
        }
        let sp = storage_profile.to_string();
        let mut results = Vec::new();
        if let Some(key) = field_key {
            let mut stmt = self.meta.prepare(
                "SELECT id, field_key, value_enc, origin_scope, last_used_at, use_count
                 FROM saved_form_entries
                 WHERE storage_profile = ?1 AND field_key = ?2
                 ORDER BY last_used_at DESC, use_count DESC
                 LIMIT 24",
            )?;
            let rows = stmt.query_map(params![sp, key], |row| {
                Ok(StoredFormEntryRecord {
                    id: row.get(0)?,
                    storage_profile,
                    field_key: row.get(1)?,
                    value_enc: row.get(2)?,
                    origin_scope: row.get(3)?,
                    last_used_at: row.get(4)?,
                    use_count: u32::try_from(row.get::<_, i64>(5)?.max(1)).unwrap_or(1),
                })
            })?;
            for row in rows {
                results.push(row?);
            }
        } else {
            let mut stmt = self.meta.prepare(
                "SELECT id, field_key, value_enc, origin_scope, last_used_at, use_count
                 FROM saved_form_entries
                 WHERE storage_profile = ?1
                 ORDER BY last_used_at DESC, field_key ASC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![sp, MAX_FORM_ENTRIES_PER_SPACE as i64], |row| {
                Ok(StoredFormEntryRecord {
                    id: row.get(0)?,
                    storage_profile,
                    field_key: row.get(1)?,
                    value_enc: row.get(2)?,
                    origin_scope: row.get(3)?,
                    last_used_at: row.get(4)?,
                    use_count: u32::try_from(row.get::<_, i64>(5)?.max(1)).unwrap_or(1),
                })
            })?;
            for row in rows {
                results.push(row?);
            }
        }
        Ok(results)
    }

    pub(crate) fn autofill_upsert_form_entry(
        &mut self,
        storage_profile: ProfileId,
        input: &UpsertFormEntryInput,
    ) -> rusqlite::Result<bool> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(false);
        }
        let sp = storage_profile.to_string();
        let now = now_secs();
        let existing: Option<String> = self
            .meta
            .query_row(
                "SELECT id FROM saved_form_entries
                 WHERE storage_profile = ?1 AND field_key = ?2 AND value_hash = ?3",
                params![sp, input.field_key, &input.value_hash[..]],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            self.meta.execute(
                "UPDATE saved_form_entries
                 SET value_enc = ?3, last_used_at = ?4, use_count = use_count + 1
                 WHERE storage_profile = ?1 AND id = ?2",
                params![sp, id, input.value_enc, now],
            )?;
            return Ok(true);
        }

        let count: i64 = self.meta.query_row(
            "SELECT count(*) FROM saved_form_entries WHERE storage_profile = ?1",
            [&sp],
            |r| r.get(0),
        )?;
        if count >= MAX_FORM_ENTRIES_PER_SPACE as i64 {
            // Evict the oldest entry so recent answers remain usable within bounds.
            self.meta.execute(
                "DELETE FROM saved_form_entries WHERE id IN (
                    SELECT id FROM saved_form_entries
                    WHERE storage_profile = ?1
                    ORDER BY last_used_at ASC, use_count ASC
                    LIMIT 1
                 )",
                [&sp],
            )?;
        }
        let id = new_record_id();
        self.meta.execute(
            "INSERT INTO saved_form_entries(id, storage_profile, field_key, value_enc, value_hash, origin_scope, last_used_at, use_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
            params![
                id,
                sp,
                input.field_key,
                input.value_enc,
                &input.value_hash[..],
                input.origin_scope,
                now
            ],
        )?;
        Ok(true)
    }

    pub(crate) fn autofill_delete_form_entry(
        &mut self,
        storage_profile: ProfileId,
        id: &str,
    ) -> rusqlite::Result<bool> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(false);
        }
        let changed = self.meta.execute(
            "DELETE FROM saved_form_entries WHERE storage_profile = ?1 AND id = ?2",
            params![storage_profile.to_string(), id],
        )?;
        Ok(changed > 0)
    }

    pub(crate) fn autofill_clear_form_entries(
        &mut self,
        storage_profile: ProfileId,
    ) -> rusqlite::Result<u32> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(0);
        }
        let changed = self.meta.execute(
            "DELETE FROM saved_form_entries WHERE storage_profile = ?1",
            [storage_profile.to_string()],
        )?;
        Ok(u32::try_from(changed).unwrap_or(u32::MAX))
    }

    pub(crate) fn autofill_is_never_save(
        &self,
        storage_profile: ProfileId,
        origin: &str,
        category: AutofillNeverCategory,
    ) -> rusqlite::Result<bool> {
        if !self.knows(storage_profile) {
            return Ok(false);
        }
        self.meta.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM autofill_never_save
                WHERE storage_profile = ?1 AND origin = ?2 AND category = ?3
             )",
            params![storage_profile.to_string(), origin, category.as_str()],
            |r| r.get(0),
        )
    }

    pub(crate) fn autofill_list_never_save(
        &self,
        storage_profile: ProfileId,
    ) -> rusqlite::Result<Vec<StoredNeverSaveRecord>> {
        if !self.knows(storage_profile) {
            return Ok(Vec::new());
        }
        let mut stmt = self.meta.prepare(
            "SELECT origin, category, created_at
             FROM autofill_never_save
             WHERE storage_profile = ?1
             ORDER BY origin ASC, category ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![storage_profile.to_string(), MAX_NEVER_SAVE_PER_SPACE as i64],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            let (origin, raw_cat, created_at) = row?;
            if let Some(category) = AutofillNeverCategory::parse(&raw_cat) {
                out.push(StoredNeverSaveRecord {
                    origin,
                    category,
                    created_at,
                });
            }
        }
        Ok(out)
    }

    pub(crate) fn autofill_add_never_save(
        &mut self,
        storage_profile: ProfileId,
        origin: &str,
        category: AutofillNeverCategory,
    ) -> rusqlite::Result<bool> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(false);
        }
        let sp = storage_profile.to_string();
        let count: i64 = self.meta.query_row(
            "SELECT count(*) FROM autofill_never_save WHERE storage_profile = ?1",
            [&sp],
            |r| r.get(0),
        )?;
        if count >= MAX_NEVER_SAVE_PER_SPACE as i64 {
            return Ok(false);
        }
        self.meta.execute(
            "INSERT OR REPLACE INTO autofill_never_save(storage_profile, origin, category, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![sp, origin, category.as_str(), now_secs()],
        )?;
        Ok(true)
    }

    pub(crate) fn autofill_remove_never_save(
        &mut self,
        storage_profile: ProfileId,
        origin: &str,
        category: AutofillNeverCategory,
    ) -> rusqlite::Result<bool> {
        if self.recovery_required.is_some() || !self.knows(storage_profile) {
            return Ok(false);
        }
        let changed = self.meta.execute(
            "DELETE FROM autofill_never_save
             WHERE storage_profile = ?1 AND origin = ?2 AND category = ?3",
            params![storage_profile.to_string(), origin, category.as_str()],
        )?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zephium_core::session::{PersistedProfile, PersistedSpace, SessionState};

    fn session_two_spaces(
        profile: ProfileId,
        space1: SpaceId,
        space2: SpaceId,
        storage2: ProfileId,
    ) -> SessionState {
        SessionState {
            profiles: vec![PersistedProfile {
                id: profile,
                name: "Default".into(),
                kind: ProfileKind::Default,
            }],
            spaces: vec![
                PersistedSpace {
                    id: space1,
                    profile,
                    storage_profile: Some(profile),
                    name: "Space A".into(),
                    look: Default::default(),
                },
                PersistedSpace {
                    id: space2,
                    profile,
                    storage_profile: Some(storage2),
                    name: "Space B".into(),
                    look: Default::default(),
                },
            ],
            items: Vec::new(),
            active_item: None,
            active_space: Some(space1),
            splits: None,
            recently_closed: Vec::new(),
        }
    }

    /// A security code has one place, the sealed column of a card: no other
    /// table or column may name one, and that one takes only bytes.
    #[test]
    fn a_security_code_has_no_place_but_the_sealed_column() {
        let hub = Hub::in_memory().unwrap();
        let mut stmt = hub
            .meta
            .prepare(
                "SELECT t.name, c.name, c.type FROM sqlite_schema t, pragma_table_info(t.name) c
                 WHERE t.type = 'table'",
            )
            .unwrap();
        let columns: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (table, column, _) in &columns {
            let lower = column.to_ascii_lowercase();
            for forbidden in ["cvv", "cvc", "csc", "cid", "security"] {
                assert!(!lower.contains(forbidden), "{table}.{column}");
            }
        }
        let codes: Vec<_> = columns
            .iter()
            .filter(|(table, column, _)| table == "saved_cards" && column.contains("code"))
            .collect();
        assert_eq!(
            codes,
            [&(
                "saved_cards".to_owned(),
                "code_enc".to_owned(),
                "BLOB".to_owned()
            )]
        );
    }

    #[test]
    fn a_card_keeps_a_code_only_when_given_one_and_never_as_text() {
        let mut hub = Hub::in_memory().unwrap();
        let (profile, storage_b) = (ProfileId::generate(), ProfileId::generate());
        let (space_a, space_b) = (SpaceId::generate(), SpaceId::generate());
        hub.save(&session_two_spaces(profile, space_a, space_b, storage_b))
            .unwrap();
        let mut card = UpsertCardInput {
            id: None,
            nickname: "Jago SaaS".into(),
            cardholder_name: String::new(),
            pan_enc: b"sealed number".to_vec(),
            last4: "4242".into(),
            brand: "visa".into(),
            exp_month: 8,
            exp_year: 2029,
            kind: CardKind::Virtual,
            code_enc: None,
            billing_postal: "10110".into(),
            billing_country: "ID".into(),
        };
        let id = hub.autofill_upsert_card(profile, &card).unwrap().unwrap();
        let read = |hub: &Hub| hub.autofill_get_card(profile, &id).unwrap().unwrap();
        let kept = read(&hub);
        assert_eq!(kept.code_enc, None);
        assert_eq!(kept.kind, CardKind::Virtual);
        assert_eq!(
            (kept.billing_postal.as_str(), kept.billing_country.as_str()),
            ("10110", "ID")
        );

        card.id = Some(id.clone());
        card.code_enc = Some(vec![7; 64]);
        hub.autofill_upsert_card(profile, &card).unwrap().unwrap();
        assert_eq!(read(&hub).code_enc, Some(vec![7; 64]));
        // Bytes as short as a bare code are refused by the table itself.
        card.code_enc = Some(b"123".to_vec());
        assert!(hub.autofill_upsert_card(profile, &card).is_err());
        card.code_enc = None;
        hub.autofill_upsert_card(profile, &card).unwrap().unwrap();
        assert_eq!(read(&hub).code_enc, None);
        assert_eq!(hub.autofill_list_cards(profile).unwrap().len(), 1);
    }

    #[test]
    fn a_site_s_logins_are_its_own_first_and_then_its_other_hosts() {
        let mut hub = Hub::in_memory().unwrap();
        let (profile, storage_b) = (ProfileId::generate(), ProfileId::generate());
        let (space_a, space_b) = (SpaceId::generate(), SpaceId::generate());
        hub.save(&session_two_spaces(profile, space_a, space_b, storage_b))
            .unwrap();
        for (vault, origin) in [
            (profile, "https://example.com"),
            (profile, "https://www.example.com"),
            (profile, "https://login.example.com"),
            (profile, "https://notexample.com"),
            (profile, "https://example.com.evil.test"),
            (profile, "http://localhost"),
            (storage_b, "https://b.example.com"),
        ] {
            hub.autofill_upsert_login(
                vault,
                &UpsertLoginInput {
                    id: None,
                    origin: origin.into(),
                    username: "ann".into(),
                    password_enc: b"x".to_vec(),
                },
            )
            .unwrap()
            .unwrap();
        }
        let of = |domain| -> Vec<String> {
            hub.autofill_list_site_logins(profile, "https://login.example.com", domain)
                .unwrap()
                .into_iter()
                .map(|login| login.origin)
                .collect()
        };
        assert_eq!(of(None), ["https://login.example.com"]);
        assert_eq!(
            of(Some("example.com")),
            [
                "https://login.example.com",
                "https://example.com",
                "https://www.example.com"
            ]
        );
    }

    #[test]
    fn an_import_adds_updates_and_stops_at_the_vault_s_size() {
        let mut hub = Hub::in_memory().unwrap();
        let profile = ProfileId::generate();
        let storage_b = ProfileId::generate();
        let (space_a, space_b) = (SpaceId::generate(), SpaceId::generate());
        hub.save(&session_two_spaces(profile, space_a, space_b, storage_b))
            .unwrap();
        let login = |username: String, password: &[u8]| UpsertLoginInput {
            id: None,
            origin: "https://a.example".into(),
            username,
            password_enc: password.to_vec(),
        };
        let batch: Vec<_> = (0..MAX_LOGINS_PER_SPACE + 3)
            .map(|at| login(format!("user{at}"), b"one"))
            .collect();
        assert_eq!(
            hub.autofill_import_logins(profile, &batch).unwrap() as usize,
            MAX_LOGINS_PER_SPACE
        );
        // Full, it still takes a new password for what it has.
        let changed = [
            login("user7".into(), b"two"),
            login("one more".into(), b"two"),
        ];
        assert_eq!(hub.autofill_import_logins(profile, &changed).unwrap(), 1);
        let logins = hub.autofill_list_logins(profile, None).unwrap();
        assert_eq!(logins.len(), MAX_LOGINS_PER_SPACE);
        let seven = logins.iter().find(|l| l.username == "user7").unwrap();
        assert_eq!(seven.password_enc, b"two");
        assert!(hub
            .autofill_list_logins(storage_b, None)
            .unwrap()
            .is_empty());

        // A row the table refuses takes the whole batch back.
        let broken = [login("before".into(), b"x"), login("empty".into(), b"")];
        for login in &logins[..2] {
            hub.autofill_delete_login(profile, &login.id).unwrap();
        }
        assert!(hub.autofill_import_logins(profile, &broken).is_err());
        assert!(!hub
            .autofill_list_logins(profile, None)
            .unwrap()
            .iter()
            .any(|l| l.username == "before"));
    }

    #[test]
    fn space_isolation_and_deleted_space_purge_cover_all_autofill_tables() {
        let mut hub = Hub::in_memory().unwrap();
        let profile = ProfileId::generate();
        let storage_b = ProfileId::generate();
        let space_a = SpaceId::generate();
        let space_b = SpaceId::generate();
        hub.save(&session_two_spaces(profile, space_a, space_b, storage_b))
            .unwrap();

        // Save items in Space A (`profile`) and Space B (`storage_b`).
        hub.autofill_upsert_login(
            profile,
            &UpsertLoginInput {
                id: None,
                origin: "https://github.com".into(),
                username: "alice-a".into(),
                password_enc: b"enc-a".to_vec(),
            },
        )
        .unwrap()
        .unwrap();
        hub.autofill_upsert_login(
            storage_b,
            &UpsertLoginInput {
                id: None,
                origin: "https://github.com".into(),
                username: "bob-b".into(),
                password_enc: b"enc-b".to_vec(),
            },
        )
        .unwrap()
        .unwrap();
        hub.autofill_upsert_card(
            storage_b,
            &UpsertCardInput {
                id: None,
                nickname: "Corp".into(),
                cardholder_name: "Bob".into(),
                pan_enc: b"enc-pan-b".to_vec(),
                last4: "4242".into(),
                brand: "visa".into(),
                exp_month: 12,
                exp_year: 2029,
                kind: CardKind::Credit,
                code_enc: None,
                billing_postal: String::new(),
                billing_country: String::new(),
            },
        )
        .unwrap()
        .unwrap();
        assert!(hub
            .autofill_upsert_form_entry(
                storage_b,
                &UpsertFormEntryInput {
                    field_key: "email".into(),
                    value_enc: b"enc-email-b".to_vec(),
                    value_hash: form_entry_dedup_hash(storage_b, "email", "bob@example.com"),
                    origin_scope: Some("https://shop.example".into()),
                }
            )
            .unwrap());
        assert!(hub
            .autofill_add_never_save(
                storage_b,
                "https://bank.example",
                AutofillNeverCategory::Password
            )
            .unwrap());

        // Space A MUST NOT see any of Space B's entries.
        let logins_a = hub.autofill_list_logins(profile, None).unwrap();
        assert_eq!(logins_a.len(), 1);
        assert_eq!(logins_a[0].username, "alice-a");
        assert!(hub.autofill_list_cards(profile).unwrap().is_empty());
        assert!(hub
            .autofill_list_form_entries(profile, None)
            .unwrap()
            .is_empty());
        assert!(hub.autofill_list_never_save(profile).unwrap().is_empty());

        // Delete Space B and purge its storage_profile.
        let mut trimmed = session_two_spaces(profile, space_a, space_b, storage_b);
        trimmed.spaces.retain(|s| s.id != space_b);
        hub.save(&trimmed).unwrap();
        assert!(hub.purge_storage_profile_data(storage_b).unwrap());

        for table in [
            "saved_logins",
            "saved_cards",
            "saved_form_entries",
            "autofill_never_save",
        ] {
            let remaining: i64 = hub
                .meta
                .query_row(
                    &format!("SELECT count(*) FROM {table} WHERE storage_profile = ?1"),
                    [storage_b.to_string()],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(remaining, 0, "{table} must be empty after Space B purge");
        }
        // Space A remains completely intact.
        assert_eq!(hub.autofill_list_logins(profile, None).unwrap().len(), 1);
    }
}
