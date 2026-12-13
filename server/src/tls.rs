//! The server's own certificate: made at the first start, kept in the config folder. Agents know
//! it by its fingerprint from the invite, so it must not change.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hangar_backup_protocol::Fingerprint;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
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
            (Ok(certificate), Ok(key)) => Ok(Some(Self { certificate, key })),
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
