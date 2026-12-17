//! The server's own certificate: made at the first start, kept in the config folder. Agents know
//! it by its fingerprint from the invite, so it must not change.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use hangar_backup_protocol::Fingerprint;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::store::files;

/// Key and certificate in one file: a crash cannot leave one without the other.
pub const CERTIFICATE_FILE: &str = "server.pem";

#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("the certificate file {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("the certificate file {0} does not hold a certificate and its key")]
    Invalid(PathBuf),
    #[error("making a certificate: {0}")]
    Make(#[from] rcgen::Error),
    #[error("TLS: {0}")]
    Tls(#[from] rustls::Error),
}

pub struct Identity {
    certificate: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    pin: String,
}

impl Identity {
    /// `None` when there is no certificate yet.
    pub fn load(config: &Path) -> Result<Option<Self>, TlsError> {
        let path = config.join(CERTIFICATE_FILE);
        let pem = match std::fs::read(&path) {
            Ok(pem) => Zeroizing::new(pem),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(TlsError::Io { path, source }),
        };
        match (
            CertificateDer::from_pem_slice(&pem),
            PrivateKeyDer::from_pem_slice(&pem),
        ) {
            (Ok(certificate), Ok(key)) => {
                let pin = pin(&certificate).ok_or_else(|| TlsError::Invalid(path))?;
                Ok(Some(Self {
                    certificate,
                    key,
                    pin,
                }))
            }
            _ => Err(TlsError::Invalid(path)),
        }
    }

    pub fn load_or_make(config: &Path) -> Result<Self, TlsError> {
        if let Some(identity) = Self::load(config)? {
            return Ok(identity);
        }
        // The names only please browsers that were told to trust it; agents compare the
        // fingerprint.
        let made = rcgen::generate_simple_self_signed(vec![
            "hangar-backup".to_owned(),
            "localhost".to_owned(),
            "127.0.0.1".to_owned(),
        ])?;
        let key = Zeroizing::new(made.signing_key.serialize_pem());
        let pem = Zeroizing::new(format!("{}{}", key.as_str(), made.cert.pem()));
        let path = config.join(CERTIFICATE_FILE);
        files::write_secret(&path, pem.as_bytes()).map_err(|source| TlsError::Io {
            path: path.clone(),
            source,
        })?;
        Self::load(config)?.ok_or(TlsError::Invalid(path))
    }

    pub fn fingerprint(&self) -> Fingerprint {
        hangar_backup_tls::fingerprint(&self.certificate)
    }

    /// For `curl --pinnedpubkey` (ADR 0004): unlike the fingerprint it names the public key only.
    pub fn pin(&self) -> &str {
        &self.pin
    }

    /// TLS 1.3 and HTTP/1.1 only.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>, TlsError> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![self.certificate.clone()], self.key.clone_key())?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

/// `sha256//` and the base64 of the SHA-256 of the certificate's SubjectPublicKeyInfo, the form
/// `curl --pinnedpubkey` compares.
fn pin(certificate: &CertificateDer<'_>) -> Option<String> {
    let parsed = webpki::EndEntityCert::try_from(certificate).ok()?;
    let key = parsed.subject_public_key_info();
    let hash = Sha256::digest(key.as_ref());
    Some(format!(
        "sha256//{}",
        base64::engine::general_purpose::STANDARD.encode(hash)
    ))
}

#[cfg(test)]
mod tests {
    use rcgen::{KeyPair, PublicKeyData as _};

    use super::*;

    /// Made and measured with OpenSSL 4.1.0:
    /// `openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj /CN=hangar-backup-test`
    const OPENSSL_CERTIFICATE: &str = "-----BEGIN CERTIFICATE-----
MIIBcTCCARagAwIBAgIUfnyjJ0rK3g3Zg23MOA0v2jxLMCEwCgYIKoZIzj0EAwIw
HTEbMBkGA1UEAwwSaGFuZ2FyLWJhY2t1cC10ZXN0MCAXDTI2MTIxNzAwMDcwOFoY
DzIxMjYxMTIzMDAwNzA4WjAdMRswGQYDVQQDDBJoYW5nYXItYmFja3VwLXRlc3Qw
WTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAASqx7KhOay8oiJezRfQP2Wb/qMKXEQO
xLcZcJZvZbUrjxg3pNyD/HOU9MeXlsgRNQPZ5O+xuBassjpiyTAC21OVozIwMDAd
BgNVHQ4EFgQU3CcFLEG/fRpS41vNv5oXHKZxdMMwDwYDVR0TAQH/BAUwAwEB/zAK
BggqhkjOPQQDAgNJADBGAiEA9R6FSWEeiyCTnpCjpFuUha7vBBvc6qOMujpPWQW/
GGYCIQCjwaGC85B7ETCzQM/IDlxfA0VZJE1lSPa3rdfJU56e0w==
-----END CERTIFICATE-----
";

    #[test]
    fn the_pin_is_the_one_openssl_and_curl_compute() {
        let certificate = CertificateDer::from_pem_slice(OPENSSL_CERTIFICATE.as_bytes()).unwrap();
        // openssl x509 -pubkey -noout | openssl pkey -pubin -outform der
        //   | openssl dgst -sha256 -binary | openssl base64 -A
        assert_eq!(
            pin(&certificate).as_deref(),
            Some("sha256//gvRFIlhkkELJ/M86j/xqQa5XS5IHFfTvslwQu/1o2r0=")
        );
        // That of the whole certificate (openssl x509 -outform der | ...) is something else.
        let whole = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&certificate));
        assert_eq!(whole, "BwwiH5cm+vxoKfI6TBxF8/pIfXFoXYGwmeK+S/S+wnw=");
        assert_eq!(pin(&CertificateDer::from(b"no certificate".to_vec())), None);
    }

    #[test]
    fn the_pin_is_the_hash_of_the_public_key_not_of_the_certificate() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/.tmp/tls-pin");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let identity = Identity::load_or_make(&folder).unwrap();
        // The key file holds the same key, read by another parser than the certificate.
        let pem = std::fs::read_to_string(folder.join(CERTIFICATE_FILE)).unwrap();
        let key = KeyPair::from_pem(&pem).unwrap().subject_public_key_info();
        let expected = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&key));
        assert_eq!(identity.pin(), format!("sha256//{expected}"));
        // Of the whole certificate it would be something else.
        let whole = Sha256::digest(identity.certificate.as_ref());
        assert!(!identity
            .pin()
            .contains(&base64::engine::general_purpose::STANDARD.encode(whole)));
        // A 32 byte hash is 44 characters of base64, with one `=` at the end.
        assert_eq!(identity.pin().len(), "sha256//".len() + 44);
        assert_eq!(
            Identity::load(&folder).unwrap().unwrap().pin(),
            identity.pin()
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
