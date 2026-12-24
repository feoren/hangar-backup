//! TLS to a server with a certificate of its own. The invite names the certificate's fingerprint,
//! and the client accepts that certificate and no other: no certificate authority, no name and no
//! expiry date has a say.

use std::sync::Arc;

use hangar_backup_protocol::disk::RESCUE_HALF_BYTES;
use hangar_backup_protocol::Fingerprint;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use sha2::{Digest, Sha256};

pub fn fingerprint(certificate: &CertificateDer<'_>) -> Fingerprint {
    Fingerprint(Sha256::digest(certificate).into())
}

/// TLS 1.3 to exactly the server with this certificate.
pub fn client_config(expected: Fingerprint) -> Result<ClientConfig, Error> {
    pinned(Expected::Whole(expected))
}

/// TLS 1.3 to a server whose certificate's fingerprint begins like this. For the boot stick, whose
/// code holds the first 80 bits: enough that no other certificate can be made to fit.
pub fn client_config_starting(start: [u8; RESCUE_HALF_BYTES]) -> Result<ClientConfig, Error> {
    pinned(Expected::Start(start))
}

fn pinned(expected: Expected) -> Result<ClientConfig, Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = Pinned {
        expected,
        provider: provider.clone(),
    };
    Ok(ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}

#[derive(Debug)]
enum Expected {
    Whole(Fingerprint),
    Start([u8; RESCUE_HALF_BYTES]),
}

#[derive(Debug)]
struct Pinned {
    expected: Expected,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let found = fingerprint(certificate);
        let fits = match self.expected {
            Expected::Whole(whole) => found == whole,
            Expected::Start(start) => found.0.starts_with(&start),
        };
        if fits {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.2 is not offered".into()))
    }

    /// Anybody may show the certificate; only the server can sign with its key.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
