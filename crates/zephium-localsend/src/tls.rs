//! Persistent self-signed X.509 TLS identity and mTLS / fingerprint-pinned rustls configs.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, Error as RustlsError, SignatureScheme};
use sha2::{Digest, Sha256};

use crate::protocol::{hex_lower, LocalSendError};

const CERT_FILE: &str = "localsend-cert.pem";
const KEY_FILE: &str = "localsend-key.pem";

#[derive(Clone, Debug)]
pub struct DeviceIdentity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub fingerprint: String,
}

impl DeviceIdentity {
    /// Loads a persisted self-signed X.509 certificate from `dir` or generates
    /// and saves a new one. The SHA-256 hex digest of the DER certificate is
    /// used as the LocalSend v2.1 `fingerprint`.
    pub fn load_or_generate(dir: &Path) -> Result<Self, LocalSendError> {
        std::fs::create_dir_all(dir).map_err(|e| LocalSendError::Io(e.to_string()))?;
        let cert_path = dir.join(CERT_FILE);
        let key_path = dir.join(KEY_FILE);

        if cert_path.is_file() && key_path.is_file() {
            if let Ok(loaded) = Self::load_from_pem(&cert_path, &key_path) {
                return Ok(loaded);
            }
        }

        let generated = Self::generate_ephemeral()?;
        let cert_pem = pem_encode("CERTIFICATE", &generated.cert_der);
        let key_pem = pem_encode("PRIVATE KEY", &generated.key_der);
        std::fs::write(&cert_path, cert_pem).map_err(|e| LocalSendError::Io(e.to_string()))?;
        std::fs::write(&key_path, key_pem).map_err(|e| LocalSendError::Io(e.to_string()))?;
        Ok(generated)
    }

    pub fn generate_ephemeral() -> Result<Self, LocalSendError> {
        let cert = rcgen::generate_simple_self_signed(vec![
            "localhost".to_owned(),
            "127.0.0.1".to_owned(),
            "zephium.local".to_owned(),
        ])
        .map_err(|e| LocalSendError::Tls(format!("certificate generation failed: {e}")))?;

        let cert_der = cert.cert.der().to_vec();
        let key_der = cert.key_pair.serialize_der();
        let fingerprint = hex_lower(&Sha256::digest(&cert_der));
        Ok(Self {
            cert_der,
            key_der,
            fingerprint,
        })
    }

    fn load_from_pem(cert_path: &Path, key_path: &Path) -> Result<Self, LocalSendError> {
        let cert_pem =
            std::fs::read_to_string(cert_path).map_err(|e| LocalSendError::Io(e.to_string()))?;
        let key_pem =
            std::fs::read_to_string(key_path).map_err(|e| LocalSendError::Io(e.to_string()))?;
        let cert_der = pem_decode(&cert_pem, "CERTIFICATE")?;
        let key_der = pem_decode(&key_pem, "PRIVATE KEY")?;
        let fingerprint = hex_lower(&Sha256::digest(&cert_der));
        Ok(Self {
            cert_der,
            key_der,
            fingerprint,
        })
    }
}

pub fn build_server_config(
    identity: &DeviceIdentity,
) -> Result<Arc<rustls::ServerConfig>, LocalSendError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cert = CertificateDer::from(identity.cert_der.clone());
    let key = PrivateKeyDer::try_from(identity.key_der.clone())
        .map_err(|e| LocalSendError::Tls(format!("invalid private key: {e}")))?;
    let client_verifier = Arc::new(OptionalSelfSignedClientCertVerifier {
        provider: provider.clone(),
    });
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| LocalSendError::Tls(e.to_string()))?
        .with_client_cert_verifier(client_verifier)
        .with_single_cert(vec![cert], key)
        .map_err(|e| LocalSendError::Tls(e.to_string()))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

pub type CapturedFingerprint = Arc<Mutex<Option<String>>>;

pub fn build_client_config(
    identity: &DeviceIdentity,
    expected_fingerprint: Option<String>,
) -> Result<(Arc<rustls::ClientConfig>, CapturedFingerprint), LocalSendError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let captured_fingerprint = Arc::new(Mutex::new(None));
    let verifier = Arc::new(LocalSendCertVerifier {
        expected_fingerprint: expected_fingerprint.map(|s| s.to_ascii_lowercase()),
        captured_fingerprint: captured_fingerprint.clone(),
        provider: provider.clone(),
    });
    let cert = CertificateDer::from(identity.cert_der.clone());
    let key = PrivateKeyDer::try_from(identity.key_der.clone())
        .map_err(|e| LocalSendError::Tls(format!("invalid client private key: {e}")))?;
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| LocalSendError::Tls(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![cert], key)
        .map_err(|e| LocalSendError::Tls(format!("client auth cert config failed: {e}")))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((Arc::new(config), captured_fingerprint))
}

#[derive(Debug)]
struct OptionalSelfSignedClientCertVerifier {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ClientCertVerifier for OptionalSelfSignedClientCertVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, RustlsError> {
        if end_entity.as_ref().is_empty() {
            return Err(RustlsError::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[derive(Debug)]
struct LocalSendCertVerifier {
    expected_fingerprint: Option<String>,
    captured_fingerprint: Arc<Mutex<Option<String>>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for LocalSendCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let actual = hex_lower(&Sha256::digest(end_entity.as_ref()));
        if let Some(expected) = &self.expected_fingerprint {
            if actual != *expected {
                return Err(RustlsError::General(format!(
                    "peer certificate fingerprint mismatch (expected {expected}, got {actual})"
                )));
            }
        }
        *self
            .captured_fingerprint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(actual);
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn pem_encode(label: &str, der: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::with_capacity(der.len().div_ceil(3) * 4);
    for chunk in der.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        b64.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        b64.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        b64.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        b64.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in b64.as_bytes().chunks(64) {
        if let Ok(s) = std::str::from_utf8(line) {
            out.push_str(s);
            out.push('\n');
        }
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

fn pem_decode(pem: &str, label: &str) -> Result<Vec<u8>, LocalSendError> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let start = pem
        .find(&begin)
        .ok_or_else(|| LocalSendError::Tls("missing PEM header".to_owned()))?
        + begin.len();
    let stop = pem[start..]
        .find(&end)
        .ok_or_else(|| LocalSendError::Tls("missing PEM footer".to_owned()))?
        + start;
    let body: Vec<u8> = pem[start..stop]
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    for chunk in body.chunks(4) {
        if chunk.len() != 4 {
            return Err(LocalSendError::Tls("truncated PEM block".to_owned()));
        }
        let v0 = b64_val(chunk[0])?;
        let v1 = b64_val(chunk[1])?;
        out.push((v0 << 2) | (v1 >> 4));
        if chunk[2] != b'=' {
            let v2 = b64_val(chunk[2])?;
            out.push((v1 << 4) | (v2 >> 2));
            if chunk[3] != b'=' {
                let v3 = b64_val(chunk[3])?;
                out.push((v2 << 6) | v3);
            }
        }
    }
    Ok(out)
}

fn b64_val(c: u8) -> Result<u8, LocalSendError> {
    match c {
        b'A'..=b'Z' => Ok(c - b'A'),
        b'a'..=b'z' => Ok(c - b'a' + 26),
        b'0'..=b'9' => Ok(c - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(LocalSendError::Tls("invalid base64 byte in PEM".to_owned())),
    }
}
