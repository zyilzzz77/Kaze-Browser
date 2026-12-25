//! The secret an agent shows to be let in.
use std::fmt;
use std::sync::Arc;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use subtle::ConstantTimeEq;

const PREFIX: &str = "zph_mcp_";
const SECRET_BYTES: usize = 32;

/// Random bytes from the system.
pub(crate) fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes)
}

/// 32 random bytes from the system, as base64url.
pub(crate) fn random_text() -> Option<String> {
    random::<SECRET_BYTES>().map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hash = [0u8; 32];
    hash.copy_from_slice(digest(&SHA256, bytes).as_ref());
    hash
}

/// The access token. It never shows up in debug output.
#[derive(Clone)]
pub struct Token(Arc<str>);

impl Token {
    /// A new token, or `None` if the system has no randomness to give.
    pub fn generate() -> Option<Self> {
        random_text().map(|secret| Self(format!("{PREFIX}{secret}").into()))
    }

    /// Accepts only what [`Token::generate`] can have made.
    pub fn parse(text: &str) -> Option<Self> {
        let secret = text.strip_prefix(PREFIX)?;
        let bytes = URL_SAFE_NO_PAD.decode(secret).ok()?;
        (bytes.len() == SECRET_BYTES).then(|| Self(text.into()))
    }

    /// The token itself, for the settings file and the setup commands.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(redacted)")
    }
}

/// What the server keeps of a token. It lets nobody in, but whoever has it
/// can pass for the server, so it is kept like a secret as well.
#[derive(Clone)]
pub struct TokenHash([u8; 32]);

impl TokenHash {
    pub fn of(token: &Token) -> Self {
        Self::of_presented(token.expose().as_bytes())
    }

    pub(crate) fn of_presented(presented: &[u8]) -> Self {
        Self(sha256(presented))
    }

    /// As base64url, for the settings file.
    pub fn to_text(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }

    /// Reads what [`TokenHash::to_text`] wrote.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
        bytes.try_into().ok().map(Self)
    }

    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// In constant time, so timing says nothing about the token.
impl PartialEq for TokenHash {
    fn eq(&self, other: &Self) -> bool {
        self.0.ct_eq(&other.0).into()
    }
}

impl Eq for TokenHash {}

impl fmt::Debug for TokenHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenHash(redacted)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_token_is_unique_and_reads_back() {
        let one = Token::generate().unwrap();
        let two = Token::generate().unwrap();
        assert_ne!(one.expose(), two.expose());
        assert_eq!(one.expose().len(), PREFIX.len() + 43);
        let read = Token::parse(one.expose()).unwrap();
        assert_eq!(read.expose(), one.expose());
        let hash = TokenHash::of(&one);
        assert_eq!(hash, TokenHash::of(&read));
        assert_ne!(hash, TokenHash::of(&two));
        assert_ne!(hash, TokenHash::of_presented(b""));
        assert_eq!(TokenHash::parse(&hash.to_text()), Some(hash.clone()));
        for bad in ["", "short", &format!("{}=", hash.to_text()), one.expose()] {
            assert!(TokenHash::parse(bad).is_none());
        }
    }

    #[test]
    fn a_malformed_token_is_refused() {
        let good = Token::generate().unwrap();
        let good = good.expose();
        let short = &good[..good.len() - 1];
        let padded = format!("{good}=");
        let spaced = format!(" {good}");
        let bare = good.trim_start_matches(PREFIX);
        for bad in ["", PREFIX, short, &padded, &spaced, bare, "zph_mcp_????"] {
            assert!(Token::parse(bad).is_none());
        }
    }

    #[test]
    fn debug_output_hides_the_token() {
        let token = Token::generate().unwrap();
        assert_eq!(format!("{token:?}"), "Token(redacted)");
        let hash = TokenHash::of(&token);
        assert_eq!(format!("{hash:?}"), "TokenHash(redacted)");
    }
}
