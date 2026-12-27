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
        with(&|file| file["version"] = 2.into()),
        CloudError::Malformed
    );
    assert_eq!(
        open(PHRASE, b"not a vault").unwrap_err(),
        CloudError::Malformed
    );
}

#[test]
fn a_short_passphrase_is_refused() {
    assert_eq!(
        seal("tooshort", LOGINS).unwrap_err(),
        CloudError::WeakPassphrase
    );
}
