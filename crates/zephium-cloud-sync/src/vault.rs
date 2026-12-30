//! The vault of logins and cards as it lies in Drive. The key comes from a
//! passphrase only the person knows, so neither Google nor anybody who gets at
//! the file can read it. DPAPI could not do this: what it seals opens on this
//! computer alone.

use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::backup::MAX_PAYLOAD;
use crate::CloudError;

/// The least characters a passphrase may have.
pub const MIN_PASSPHRASE: usize = 10;
const SALT: usize = 16;
const KDF: &str = "argon2id";
const CIPHER: &str = "aes-256-gcm";
/// 64 MiB, three passes: a guess costs an attacker as much as it does here.
const COST: Cost = Cost {
    memory_kib: 64 * 1024,
    passes: 3,
    lanes: 1,
};
/// A file asking for more than this wants to exhaust the computer.
const MOST: Cost = Cost {
    memory_kib: 256 * 1024,
    passes: 10,
    lanes: 4,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cost {
    memory_kib: u32,
    passes: u32,
    lanes: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    kdf: String,
    cost: Cost,
    cipher: String,
    salt: String,
    nonce: String,
    ciphertext: String,
}

fn key(passphrase: &str, salt: &[u8], cost: Cost) -> Result<LessSafeKey, CloudError> {
    let params = Params::new(cost.memory_kib, cost.passes, cost.lanes, Some(32))
        .map_err(|_| CloudError::Malformed)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut_slice())
        .map_err(|_| CloudError::Malformed)?;
    UnboundKey::new(&AES_256_GCM, key.as_slice())
        .map(LessSafeKey::new)
        .map_err(|_| CloudError::Malformed)
}

/// What the seal also covers, so that nothing around the content can be
/// changed to make it cheaper to guess.
///
/// Version 2 (Kaze) binds `"kaze-vault\01"`, while legacy version 1 (Zephium)
/// binds `"zephium-vault\01"` so existing encrypted backups remain readable.
fn header(version: u32, cost: Cost, salt: &[u8]) -> Result<Vec<u8>, CloudError> {
    let domain = match version {
        2 => "kaze-vault\u{0}1",
        1 => "zephium-vault\u{0}1",
        _ => return Err(CloudError::Malformed),
    };
    let mut header = format!(
        "{domain}\u{0}{KDF}\u{0}{}\u{0}{}\u{0}{}\u{0}{CIPHER}\u{0}",
        cost.memory_kib, cost.passes, cost.lanes
    )
    .into_bytes();
    header.extend_from_slice(salt);
    Ok(header)
}

/// Seals `content` for `passphrase`. Slow and heavy on purpose: call it off
/// the threads that must answer.
pub fn seal(passphrase: &str, content: &[u8]) -> Result<Vec<u8>, CloudError> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(CloudError::WeakPassphrase);
    }
    if content.len() > MAX_PAYLOAD / 2 {
        return Err(CloudError::TooLarge);
    }
    let random = SystemRandom::new();
    let (mut salt, mut nonce) = ([0u8; SALT], [0u8; NONCE_LEN]);
    random.fill(&mut salt).map_err(|_| CloudError::Local)?;
    random.fill(&mut nonce).map_err(|_| CloudError::Local)?;
    let key = key(passphrase, &salt, COST)?;
    // Room for the tag, or growing would leave a copy of the content behind.
    let mut sealed = Zeroizing::new(Vec::with_capacity(content.len() + 16));
    sealed.extend_from_slice(content);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(header(2, COST, &salt)?),
        &mut *sealed,
    )
    .map_err(|_| CloudError::Local)?;
    serde_json::to_vec(&Envelope {
        version: 2,
        kdf: KDF.into(),
        cost: COST,
        cipher: CIPHER.into(),
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(sealed.as_slice()),
    })
    .map_err(|_| CloudError::Malformed)
}

/// Opens what [`seal`] made (both v2 Kaze and legacy v1 Zephium envelopes).
/// A wrong passphrase and a changed file look the same, and neither gives
/// anything out.
pub fn open(passphrase: &str, file: &[u8]) -> Result<Zeroizing<Vec<u8>>, CloudError> {
    if file.len() > MAX_PAYLOAD {
        return Err(CloudError::TooLarge);
    }
    let envelope: Envelope = serde_json::from_slice(file).map_err(|_| CloudError::Malformed)?;
    let cost = envelope.cost;
    if !matches!(envelope.version, 1 | 2)
        || envelope.kdf != KDF
        || envelope.cipher != CIPHER
        || cost.memory_kib > MOST.memory_kib
        || cost.passes > MOST.passes
        || cost.lanes > MOST.lanes
    {
        return Err(CloudError::Malformed);
    }
    let bytes = |text: &str| STANDARD.decode(text).map_err(|_| CloudError::Malformed);
    let salt = bytes(&envelope.salt)?;
    let nonce = Nonce::try_assume_unique_for_key(&bytes(&envelope.nonce)?)
        .map_err(|_| CloudError::Malformed)?;
    if salt.len() != SALT {
        return Err(CloudError::Malformed);
    }
    let aad = header(envelope.version, cost, &salt)?;
    let mut content = Zeroizing::new(bytes(&envelope.ciphertext)?);
    let length = key(passphrase, &salt, cost)?
        .open_in_place(nonce, Aad::from(aad), &mut content)
        .map_err(|_| CloudError::WrongPassphrase)?
        .len();
    content.truncate(length);
    Ok(content)
}
