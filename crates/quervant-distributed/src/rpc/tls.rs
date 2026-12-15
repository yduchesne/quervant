//! TLS material and configuration for mutual-TLS endpoints.
//!
//! Credentials are supplied by the embedding process; this module never reads
//! ambient environment credentials, never fetches certificates and never
//! provides an insecure option. Verification (chain, validity window, usages,
//! hostname) is performed entirely by the TLS library.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as RustlsError, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use tonic::transport::{Certificate, ClientTlsConfig, Identity, ServerTlsConfig};

use crate::service::ConfigError;

/// Maximum accepted size of any single PEM blob.
pub(crate) const MAX_PEM_BYTES: usize = 65_536;

/// Fixed TLS handshake bound.
pub(crate) const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);

/// Maximum accepted length of a configured expected DNS name.
pub(crate) const MAX_DNS_NAME_BYTES: usize = 253;

fn validate_pem(bytes: &[u8], required_label: &[u8]) -> Result<(), ConfigError> {
    if bytes.is_empty() {
        return Err(ConfigError::EmptyTlsMaterial);
    }
    if bytes.len() > MAX_PEM_BYTES {
        return Err(ConfigError::OversizedTlsMaterial);
    }
    // Structural armor-label presence only; this is not X.509 parsing. Invalid
    // DER still fails during the real TLS handshake.
    if !bytes
        .windows(required_label.len())
        .any(|window| window == required_label)
    {
        return Err(ConfigError::EmptyTlsMaterial);
    }
    Ok(())
}

const CERT_LABEL: &[u8] = b"-----BEGIN CERTIFICATE-----";
const KEY_LABELS: [&[u8]; 3] = [
    b"-----BEGIN PRIVATE KEY-----",
    b"-----BEGIN RSA PRIVATE KEY-----",
    b"-----BEGIN EC PRIVATE KEY-----",
];

fn validate_key(bytes: &[u8], name: &'static str) -> Result<(), ConfigError> {
    if bytes.is_empty() {
        return Err(ConfigError::EmptyTlsMaterial);
    }
    if bytes.len() > MAX_PEM_BYTES {
        return Err(ConfigError::OversizedTlsMaterial);
    }
    if !KEY_LABELS
        .iter()
        .any(|label| bytes.windows(label.len()).any(|window| window == *label))
    {
        return Err(ConfigError::EmptyTlsMaterial);
    }
    let _ = name;
    Ok(())
}

/// Server-side TLS material: identity plus the client trust root.
pub struct ServerTlsMaterial {
    cert_chain_pem: Vec<u8>,
    key_pem: Vec<u8>,
    client_ca_pem: Vec<u8>,
}

impl ServerTlsMaterial {
    /// Creates server TLS material.
    ///
    /// This performs **structural** checks only: non-empty, bounded size and the
    /// presence of the expected PEM armor label. Success here is *not* an
    /// accepted TLS configuration and *not* a completed handshake. The
    /// authoritative prepared boundary is
    /// [`crate::rpc::RpcServer::new`] / [`crate::rpc::ServerConfig`], which build
    /// the real Tonic/rustls acceptor and reject malformed DER, an unparsable
    /// trust root or a certificate/key mismatch before any listener is served.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] for empty, oversized or structurally non-PEM input.
    pub fn new(
        cert_chain_pem: Vec<u8>,
        key_pem: Vec<u8>,
        client_ca_pem: Vec<u8>,
    ) -> Result<Self, ConfigError> {
        validate_pem(&cert_chain_pem, CERT_LABEL)?;
        validate_key(&key_pem, "server key")?;
        validate_pem(&client_ca_pem, CERT_LABEL)?;
        Ok(Self {
            cert_chain_pem,
            key_pem,
            client_ca_pem,
        })
    }

    pub(crate) fn server_tls_config(&self) -> ServerTlsConfig {
        ServerTlsConfig::new()
            .identity(Identity::from_pem(&self.cert_chain_pem, &self.key_pem))
            .client_ca_root(Certificate::from_pem(&self.client_ca_pem))
            .client_auth_optional(false)
            .timeout(TLS_HANDSHAKE_TIMEOUT)
    }
}

impl fmt::Debug for ServerTlsMaterial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerTlsMaterial")
            .field("cert_chain_pem", &"<redacted>")
            .field("key_pem", &"<redacted>")
            .field("client_ca_pem", &"<redacted>")
            .finish()
    }
}

/// Client-side TLS material: identity, trust root and expected server DNS name.
#[derive(Clone)]
pub struct ClientTlsMaterial {
    cert_chain_pem: Vec<u8>,
    key_pem: Vec<u8>,
    server_ca_pem: Vec<u8>,
    expected_dns_name: String,
}

impl ClientTlsMaterial {
    /// Creates client TLS material.
    ///
    /// As with [`ServerTlsMaterial::new`], this is a structural check only; the
    /// real trust root, identity and hostname are validated by the TLS library
    /// during the documented handshake.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] for empty, oversized or structurally non-PEM input,
    /// or when the expected DNS name is empty, over-long, non-ASCII, contains a
    /// wildcard or contains a character that cannot appear in a DNS name.
    pub fn new(
        cert_chain_pem: Vec<u8>,
        key_pem: Vec<u8>,
        server_ca_pem: Vec<u8>,
        expected_dns_name: impl Into<String>,
    ) -> Result<Self, ConfigError> {
        validate_pem(&cert_chain_pem, CERT_LABEL)?;
        validate_key(&key_pem, "client key")?;
        validate_pem(&server_ca_pem, CERT_LABEL)?;
        let expected_dns_name = expected_dns_name.into();
        validate_dns_name(&expected_dns_name)?;
        Ok(Self {
            cert_chain_pem,
            key_pem,
            server_ca_pem,
            expected_dns_name,
        })
    }

    /// Returns the configured expected server DNS name.
    #[must_use]
    pub fn expected_dns_name(&self) -> &str {
        &self.expected_dns_name
    }

    pub(crate) fn client_tls_config(&self) -> ClientTlsConfig {
        ClientTlsConfig::new()
            .ca_certificate(Certificate::from_pem(&self.server_ca_pem))
            .identity(Identity::from_pem(&self.cert_chain_pem, &self.key_pem))
            .domain_name(self.expected_dns_name.clone())
    }

    /// Builds the Authority client TLS configuration with identity and SNI
    /// only. The trust root is enforced by the custom pinned verifier, so the
    /// default CA field must not be set alongside it.
    pub(crate) fn authority_client_tls_config(&self) -> ClientTlsConfig {
        ClientTlsConfig::new()
            .identity(Identity::from_pem(&self.cert_chain_pem, &self.key_pem))
            .domain_name(self.expected_dns_name.clone())
    }

    /// Computes the bounded configuration identity used only to decide whether
    /// a cached client channel may be reused for the same CA, DNS name and
    /// client certificate/key material. This is a SHA-256 digest over
    /// length-prefixed configuration bytes, never a credential or pin proof.
    pub(crate) fn identity_digest(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for part in [&self.cert_chain_pem, &self.key_pem, &self.server_ca_pem] {
            hasher.update((part.len() as u64).to_be_bytes());
            hasher.update(part);
        }
        let dns = self.expected_dns_name.as_bytes();
        hasher.update((dns.len() as u64).to_be_bytes());
        hasher.update(dns);
        let digest = hasher.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_slice());
        out
    }

    /// Builds the pinned Authority server-leaf verifier from this material's
    /// configured CA.
    ///
    /// The library `WebPkiServerVerifier` performs the complete chain, DNS,
    /// validity, usage and signature verification. This wrapper delegates every
    /// verifier method to it and only adds an exact end-entity leaf digest
    /// check after library verification succeeds.
    pub(crate) fn pinned_server_verifier(
        &self,
        pinned_leaf_sha256: [u8; 32],
    ) -> Result<Arc<dyn ServerCertVerifier>, ConfigError> {
        if pinned_leaf_sha256 == [0u8; 32] {
            return Err(ConfigError::ZeroFingerprint);
        }
        let mut roots = RootCertStore::empty();
        let mut parsed = 0usize;
        for cert in CertificateDer::pem_slice_iter(&self.server_ca_pem) {
            let cert = cert.map_err(|_| ConfigError::EmptyTlsMaterial)?;
            roots.add(cert).map_err(|_| ConfigError::EmptyTlsMaterial)?;
            parsed += 1;
        }
        if parsed == 0 || roots.is_empty() {
            return Err(ConfigError::EmptyTlsMaterial);
        }
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|_| ConfigError::EmptyTlsMaterial)?;
        Ok(Arc::new(PinnedServerVerifier {
            inner,
            pinned_leaf_sha256,
        }))
    }
}

impl fmt::Debug for ClientTlsMaterial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientTlsMaterial")
            .field("cert_chain_pem", &"<redacted>")
            .field("key_pem", &"<redacted>")
            .field("server_ca_pem", &"<redacted>")
            .field("expected_dns_name", &self.expected_dns_name)
            .finish()
    }
}

/// A verifying wrapper around the library `WebPkiServerVerifier` that also
/// requires the verified end-entity leaf certificate to match one configured
/// SHA-256 digest (computed with the vetted `sha2` crate).
struct PinnedServerVerifier {
    inner: Arc<WebPkiServerVerifier>,
    pinned_leaf_sha256: [u8; 32],
}

impl fmt::Debug for PinnedServerVerifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PinnedServerVerifier")
            .field("pinned_leaf_sha256", &"<configured>")
            .finish_non_exhaustive()
    }
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let verified = self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        )?;
        let digest = Sha256::digest(end_entity.as_ref());
        if digest.as_slice() != self.pinned_leaf_sha256 {
            return Err(RustlsError::General(
                "server certificate does not match the configured pin".to_owned(),
            ));
        }
        Ok(verified)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }

    fn requires_raw_public_keys(&self) -> bool {
        self.inner.requires_raw_public_keys()
    }

    fn root_hint_subjects(&self) -> Option<&[rustls::DistinguishedName]> {
        self.inner.root_hint_subjects()
    }
}

fn validate_dns_name(name: &str) -> Result<(), ConfigError> {
    if name.is_empty() || name.len() > MAX_DNS_NAME_BYTES || !name.is_ascii() {
        return Err(ConfigError::InvalidDnsName);
    }
    if name.contains('*') {
        return Err(ConfigError::InvalidDnsName);
    }
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.')
    {
        return Err(ConfigError::InvalidDnsName);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CERT: &[u8] = b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    const KEY: &[u8] = b"-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n";

    #[test]
    fn u06_server_material_validation() {
        assert!(ServerTlsMaterial::new(CERT.to_vec(), KEY.to_vec(), CERT.to_vec()).is_ok());
        assert_eq!(
            ServerTlsMaterial::new(Vec::new(), KEY.to_vec(), CERT.to_vec()).err(),
            Some(ConfigError::EmptyTlsMaterial)
        );
        assert_eq!(
            ServerTlsMaterial::new(CERT.to_vec(), Vec::new(), CERT.to_vec()).err(),
            Some(ConfigError::EmptyTlsMaterial)
        );
        assert_eq!(
            ServerTlsMaterial::new(CERT.to_vec(), KEY.to_vec(), Vec::new()).err(),
            Some(ConfigError::EmptyTlsMaterial)
        );
        assert_eq!(
            ServerTlsMaterial::new(vec![b'x'; MAX_PEM_BYTES + 1], KEY.to_vec(), CERT.to_vec())
                .err(),
            Some(ConfigError::OversizedTlsMaterial)
        );
        assert_eq!(
            ServerTlsMaterial::new(b"not a pem".to_vec(), KEY.to_vec(), CERT.to_vec()).err(),
            Some(ConfigError::EmptyTlsMaterial)
        );
        // A private key is not a certificate.
        assert_eq!(
            ServerTlsMaterial::new(KEY.to_vec(), KEY.to_vec(), CERT.to_vec()).err(),
            Some(ConfigError::EmptyTlsMaterial)
        );
    }

    #[test]
    fn u06_client_material_and_dns_validation() {
        let ok = ClientTlsMaterial::new(CERT.to_vec(), KEY.to_vec(), CERT.to_vec(), "localhost")
            .expect("material");
        assert_eq!(ok.expected_dns_name(), "localhost");

        for bad in [
            "",
            "*.example.com",
            "local host",
            "local_host",
            "localhost/evil",
            "éxample.com",
        ] {
            assert_eq!(
                ClientTlsMaterial::new(CERT.to_vec(), KEY.to_vec(), CERT.to_vec(), bad).err(),
                Some(ConfigError::InvalidDnsName),
                "{bad:?}"
            );
        }
        assert_eq!(
            ClientTlsMaterial::new(
                CERT.to_vec(),
                KEY.to_vec(),
                CERT.to_vec(),
                "a".repeat(MAX_DNS_NAME_BYTES + 1)
            )
            .err(),
            Some(ConfigError::InvalidDnsName)
        );
        assert!(
            ClientTlsMaterial::new(
                CERT.to_vec(),
                KEY.to_vec(),
                CERT.to_vec(),
                "a".repeat(MAX_DNS_NAME_BYTES)
            )
            .is_ok()
        );
    }

    #[test]
    fn u32_debug_output_never_reveals_material() {
        let server = ServerTlsMaterial::new(
            b"-----BEGIN CERTIFICATE-----\nSECRETMARKER\n-----END CERTIFICATE-----\n".to_vec(),
            b"-----BEGIN PRIVATE KEY-----\nPRIVATEMARKER\n-----END PRIVATE KEY-----\n".to_vec(),
            CERT.to_vec(),
        )
        .expect("material");
        let rendered = format!("{server:?}");
        assert!(!rendered.contains("SECRETMARKER"));
        assert!(!rendered.contains("PRIVATEMARKER"));
        assert!(!rendered.contains("BEGIN"));
        assert!(rendered.contains("redacted"));

        let client = ClientTlsMaterial::new(
            CERT.to_vec(),
            b"-----BEGIN PRIVATE KEY-----\nPRIVATEMARKER\n-----END PRIVATE KEY-----\n".to_vec(),
            CERT.to_vec(),
            "localhost",
        )
        .expect("material");
        let rendered = format!("{client:?}");
        assert!(!rendered.contains("PRIVATEMARKER"));
        assert!(!rendered.contains("BEGIN"));
    }

    #[test]
    fn tls_handshake_timeout_is_fixed() {
        assert_eq!(TLS_HANDSHAKE_TIMEOUT, Duration::from_secs(3));
    }
}
