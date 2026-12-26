//! Service keys, sealed by the OS for the current user: DPAPI with entropy of
//! their own on Windows, a Keychain item on macOS.

use zephium_credentials::dpapi::Zeroizing;

use crate::Service;

#[cfg(windows)]
const DPAPI_PREFIX: &str = "dpapi:";
#[cfg(target_os = "macos")]
const KEYCHAIN_MARKER: &str = "keychain";

/// What separates one service's key from every other secret.
fn purpose(service: Service) -> Option<&'static str> {
    match service {
        Service::DeepL => Some("translate-deepl"),
        Service::Libre => Some("translate-libre"),
        Service::Google | Service::Ollama => None,
    }
}

#[cfg(target_os = "macos")]
fn keychain_service(purpose: &str) -> String {
    format!("app.zephium.{purpose}")
}

/// A typed key without the space around it, if a header could carry it.
fn clean(key: &str) -> Option<&str> {
    let key = key.trim();
    (!key.is_empty() && key.len() <= 512 && key.bytes().all(|byte| byte.is_ascii_graphic()))
        .then_some(key)
}

/// Seals `key` for `service`; `None` when it is no key or the OS cannot.
pub fn seal(service: Service, key: &str) -> Option<String> {
    let purpose = purpose(service)?;
    let key = clean(key)?;
    #[cfg(windows)]
    {
        use base64::Engine as _;
        let sealed =
            zephium_credentials::dpapi::protect_current_user(key.as_bytes(), purpose.as_bytes())
                .ok()?;
        Some(format!(
            "{DPAPI_PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(sealed.as_bytes())
        ))
    }
    #[cfg(target_os = "macos")]
    {
        let _turn = zephium_credentials::turn().ok()?;
        zephium_credentials::write(&keychain_service(purpose), key.as_bytes()).ok()?;
        Some(KEYCHAIN_MARKER.into())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (purpose, key);
        None
    }
}

/// The key, for one request.
pub fn open(service: Service, sealed: &str) -> Option<Zeroizing<Vec<u8>>> {
    let purpose = purpose(service)?;
    #[cfg(windows)]
    {
        use base64::Engine as _;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(sealed.strip_prefix(DPAPI_PREFIX)?)
            .ok()?;
        let sealed = zephium_credentials::dpapi::EncryptedSecret::from_bytes(raw).ok()?;
        zephium_credentials::dpapi::unprotect_current_user(&sealed, purpose.as_bytes()).ok()
    }
    #[cfg(target_os = "macos")]
    {
        if sealed != KEYCHAIN_MARKER {
            return None;
        }
        let _turn = zephium_credentials::turn().ok()?;
        zephium_credentials::read(&keychain_service(purpose)).ok()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (purpose, sealed);
        None
    }
}

/// Forgets a sealed key that is no longer kept.
pub fn forget(service: Service, sealed: Option<&str>) {
    #[cfg(target_os = "macos")]
    if let (Some(purpose), Some(KEYCHAIN_MARKER)) = (purpose(service), sealed) {
        if let Ok(_turn) = zephium_credentials::turn() {
            let _ = zephium_credentials::delete(&keychain_service(purpose));
        }
    }
    let _ = (service, sealed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_key_of_a_keyed_service_is_sealed() {
        for key in ["", "  ", "a\nb", "a b", "ключ", &"k".repeat(513)] {
            assert!(seal(Service::DeepL, key).is_none());
        }
        assert!(seal(Service::Google, "key").is_none());
        assert!(open(Service::Ollama, "dpapi:AAAA").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_key_opens_for_its_own_service_only() {
        let sealed = seal(Service::DeepL, "  test-key-123:fx ").unwrap();
        assert!(!sealed.contains("test-key-123"));
        assert_eq!(
            &open(Service::DeepL, &sealed).unwrap()[..],
            b"test-key-123:fx"
        );
        assert!(open(Service::Libre, &sealed).is_none());
        for garbage in ["", "plain", "dpapi:", "dpapi:not-base64!", "dpapi:AAAA"] {
            assert!(open(Service::DeepL, garbage).is_none(), "{garbage}");
        }
    }
}
