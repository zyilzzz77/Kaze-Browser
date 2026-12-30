use crate::{open, seal, CloudError};

const PHRASE: &str = "correct horse battery";
const LOGINS: &[u8] = br#"{"logins":[{"username":"ann","password":"hunter2-secret"}]}"#;

#[test]
fn a_vault_opens_for_its_passphrase_alone() {
    let sealed = seal(PHRASE, LOGINS).unwrap();
    assert_eq!(open(PHRASE, &sealed).unwrap().as_slice(), LOGINS);
    assert_eq!(
        open("correct horse batterz", &sealed).unwrap_err(),
        CloudError::WrongPassphrase
    );
    // Nothing of what it holds is to be seen in it.
    let text = String::from_utf8(sealed).unwrap();
    for part in ["ann", "hunter2", "logins"] {
        assert!(!text.contains(part), "{part}");
    }
    assert!(text.contains(r#""kdf":"argon2id""#) && text.contains(r#""cipher":"aes-256-gcm""#));
}

#[test]
fn the_same_vault_is_never_sealed_the_same_way_twice() {
    assert_ne!(seal(PHRASE, LOGINS).unwrap(), seal(PHRASE, LOGINS).unwrap());
}

#[test]
fn a_changed_vault_does_not_open() {
    let sealed: serde_json::Value = serde_json::from_slice(&seal(PHRASE, LOGINS).unwrap()).unwrap();
    let with = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut other = sealed.clone();
        change(&mut other);
        open(PHRASE, &serde_json::to_vec(&other).unwrap()).unwrap_err()
    };
    let text = sealed["ciphertext"].as_str().unwrap();
    let turned = if text.starts_with('A') { "B" } else { "A" };
    let changed = format!("{turned}{}", &text[1..]);
    assert_eq!(
        with(&|file| file["ciphertext"] = changed.clone().into()),
        CloudError::WrongPassphrase
    );
    // Made cheaper to guess, it is not the same vault any more.
    assert_eq!(
        with(&|file| file["cost"]["passes"] = 1.into()),
        CloudError::WrongPassphrase
    );
    // Nor may a file ask for all the memory there is.
    assert_eq!(
        with(&|file| file["cost"]["memory_kib"] = 4_000_000.into()),
        CloudError::Malformed
    );
    assert_eq!(
        with(&|file| file["version"] = 1.into()),
        CloudError::WrongPassphrase
    );
    assert_eq!(
        with(&|file| file["version"] = 3.into()),
        CloudError::Malformed
    );
    assert_eq!(
        open(PHRASE, b"not a vault").unwrap_err(),
        CloudError::Malformed
    );
}

#[test]
fn legacy_v1_zephium_vault_still_decrypts() {
    use argon2::{Algorithm, Argon2, Params, Version};
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};

    let salt = [7u8; 16];
    let nonce = [9u8; 12];
    let params = Params::new(64 * 1024, 3, 1, Some(32)).unwrap();
    let mut raw_key = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(PHRASE.as_bytes(), &salt, &mut raw_key)
        .unwrap();
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &raw_key).unwrap());
    let mut aad = b"zephium-vault\x001\x00argon2id\x0065536\x003\x001\x00aes-256-gcm\x00".to_vec();
    aad.extend_from_slice(&salt);
    let mut sealed = LOGINS.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad),
        &mut sealed,
    )
    .unwrap();
    let legacy = serde_json::json!({
        "version": 1,
        "kdf": "argon2id",
        "cost": { "memory_kib": 65536, "passes": 3, "lanes": 1 },
        "cipher": "aes-256-gcm",
        "salt": STANDARD.encode(salt),
        "nonce": STANDARD.encode(nonce),
        "ciphertext": STANDARD.encode(sealed),
    });
    let bytes = serde_json::to_vec(&legacy).unwrap();
    assert_eq!(open(PHRASE, &bytes).unwrap().as_slice(), LOGINS);
    assert_eq!(
        open("wrong passphrase here", &bytes).unwrap_err(),
        CloudError::WrongPassphrase
    );
}

#[test]
fn a_short_passphrase_is_refused() {
    assert_eq!(
        seal("tooshort", LOGINS).unwrap_err(),
        CloudError::WeakPassphrase
    );
}
