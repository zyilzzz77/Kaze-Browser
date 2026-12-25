//! How the bridge finds out that it talks to Zephium before it shows its
//! token. While Zephium is closed any program can take the port, so the
//! server first proves that it knows the token already.
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hyper::header::HeaderName;
use ring::hmac;
use subtle::ConstantTimeEq;

use crate::TokenHash;

pub(crate) const PATH: &str = "/hello";
/// Which token the server should know: the start of its hash, in hex.
pub(crate) const KEY: HeaderName = HeaderName::from_static("x-zephium-key");
pub(crate) const NONCE: HeaderName = HeaderName::from_static("x-zephium-nonce");
pub(crate) const PROOF: HeaderName = HeaderName::from_static("x-zephium-proof");

const CONTEXT: &[u8] = b"zephium:browser-mcp:hello:v1";
const KEY_BYTES: usize = 8;

/// Never sent twice, so an old proof is worth nothing.
pub(crate) type Nonce = [u8; 32];

pub(crate) fn key_of(hash: &TokenHash) -> String {
    hash.bytes()
        .iter()
        .take(KEY_BYTES)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn is_key_of(hash: &TokenHash, key: &str) -> bool {
    key_of(hash).as_bytes().ct_eq(key.as_bytes()).into()
}

pub(crate) fn nonce_text(nonce: &Nonce) -> String {
    URL_SAFE_NO_PAD.encode(nonce)
}

pub(crate) fn read_nonce(text: &str) -> Option<Nonce> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

/// The port is part of it, so that a program on another port cannot pass on
/// what the real server says.
fn message(nonce: &Nonce, port: u16) -> Vec<u8> {
    [CONTEXT, nonce, &port.to_be_bytes()].concat()
}

fn key(hash: &TokenHash) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, hash.bytes())
}

pub(crate) fn prove(hash: &TokenHash, nonce: &Nonce, port: u16) -> String {
    URL_SAFE_NO_PAD.encode(hmac::sign(&key(hash), &message(nonce, port)))
}

pub(crate) fn is_proof(hash: &TokenHash, nonce: &Nonce, port: u16, proof: &[u8]) -> bool {
    URL_SAFE_NO_PAD
        .decode(proof)
        .is_ok_and(|proof| hmac::verify(&key(hash), &message(nonce, port), &proof).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Token;

    #[test]
    fn a_proof_is_good_for_one_token_one_nonce_and_one_port() {
        let hash = TokenHash::of(&Token::generate().unwrap());
        let other = TokenHash::of(&Token::generate().unwrap());
        let nonce = [7; 32];
        let proof = prove(&hash, &nonce, 47831);
        assert!(is_proof(&hash, &nonce, 47831, proof.as_bytes()));
        assert!(!is_proof(&other, &nonce, 47831, proof.as_bytes()));
        assert!(!is_proof(&hash, &[8; 32], 47831, proof.as_bytes()));
        assert!(!is_proof(&hash, &nonce, 19223, proof.as_bytes()));
        for bad in ["", "?", &proof[..proof.len() - 1]] {
            assert!(!is_proof(&hash, &nonce, 47831, bad.as_bytes()));
        }
    }

    #[test]
    fn the_wire_format_stays_as_it_is() {
        let hash = TokenHash::of_presented(b"abc");
        assert_eq!(key_of(&hash), "ba7816bf8f01cfea");
        assert!(is_key_of(&hash, "ba7816bf8f01cfea"));
        assert!(!is_key_of(&hash, "ba7816bf8f01cfeb"));
        assert!(!is_key_of(&hash, ""));
        let nonce = [1; 32];
        assert_eq!(read_nonce(&nonce_text(&nonce)), Some(nonce));
        assert_eq!(read_nonce("AQID"), None);
    }
}
