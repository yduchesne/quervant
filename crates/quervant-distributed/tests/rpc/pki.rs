//! Runtime-generated test PKI.
//!
//! No private key material is ever committed, and no cryptographic primitive is
//! implemented here: certificates are produced by `rcgen` (ring backend) and all
//! fingerprints are computed with the RustCrypto `sha2` digest that the
//! production code already depends on.

use std::fs;
use std::path::{Path, PathBuf};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SerialNumber, date_time_ymd,
};
use sha2::{Digest, Sha256};

use quervant_distributed::service::ServiceRole;

/// Marker that must never appear in child process output.
pub const SECRET_MARKER: &str = "D01-TEST-SECRET-MARKER-9F2A";

/// One leaf certificate with its private key on disk.
#[derive(Clone, Debug)]
pub struct LeafFiles {
    /// PEM path of the leaf certificate.
    pub cert: PathBuf,
    /// PEM path of the leaf private key (mode 0600).
    pub key: PathBuf,
    /// SHA-256 fingerprint of the DER leaf certificate.
    pub fingerprint: [u8; 32],
}

impl LeafFiles {
    /// Returns the certificate as PEM text.
    pub fn cert_pem(&self) -> Vec<u8> {
        fs::read(&self.cert).expect("read leaf certificate")
    }

    /// Returns the private key as PEM text.
    pub fn key_pem(&self) -> Vec<u8> {
        fs::read(&self.key).expect("read leaf key")
    }
}

/// A generated test PKI rooted in two independent CAs.
#[derive(Clone, Debug)]
pub struct TestPki {
    /// Trusted CA certificate path.
    pub ca_a: PathBuf,
    /// Untrusted CA certificate path.
    pub ca_b: PathBuf,
    /// `localhost` server leaf signed by CA A.
    pub server: LeafFiles,
    /// Server leaf signed by CA A with only an unrelated SAN.
    pub server_wrong_dns: LeafFiles,
    /// Enrolled client leaves, one per role.
    pub clients: Vec<(String, ServiceRole, LeafFiles)>,
    /// Valid CA-A leaf that is deliberately not enrolled.
    pub unenrolled: LeafFiles,
    /// Valid leaf signed by the untrusted CA B.
    pub ca_b_leaf: LeafFiles,
    /// Expired CA-A leaf.
    pub expired: LeafFiles,
    /// Different CA-A leaf paired with the wrong private key file.
    pub mismatched: LeafFiles,
}

/// Returns the SHA-256 fingerprint of a DER certificate.
pub fn fingerprint_of(der: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(der);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    out
}

fn common_name(name: &str) -> DistinguishedName {
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, name);
    dn
}

fn ca_params(name: &str, serial: u8) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    params.distinguished_name = common_name(name);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    params.serial_number = Some(SerialNumber::from(vec![serial, 0, 0, 1]));
    params.not_before = date_time_ymd(2020, 1, 1);
    params.not_after = date_time_ymd(2040, 1, 1);
    params
}

fn leaf_params(
    name: &str,
    san: &[&str],
    usage: ExtendedKeyUsagePurpose,
    serial: u8,
    expired: bool,
) -> CertificateParams {
    let mut params = CertificateParams::new(
        san.iter()
            .map(|value| (*value).to_owned())
            .collect::<Vec<_>>(),
    )
    .expect("leaf params");
    params.distinguished_name = common_name(name);
    params.is_ca = IsCa::NoCa;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![usage];
    params.serial_number = Some(SerialNumber::from(vec![serial, 0x0f, 0x00, 0x01]));
    if expired {
        params.not_before = date_time_ymd(2020, 1, 1);
        params.not_after = date_time_ymd(2021, 1, 1);
    } else {
        params.not_before = date_time_ymd(2020, 1, 1);
        params.not_after = date_time_ymd(2040, 1, 1);
    }
    params
}

fn write_key(dir: &Path, name: &str, key: &KeyPair) -> PathBuf {
    let path = dir.join(format!("{name}.key"));
    fs::write(&path, key.serialize_pem()).expect("write key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("key perms");
    }
    path
}

fn write_leaf(
    dir: &Path,
    name: &str,
    params: &CertificateParams,
    key: &KeyPair,
    signer: Option<&Issuer<'_, &KeyPair>>,
) -> LeafFiles {
    let (cert, key_pair) = match signer {
        Some(issuer) => (
            params
                .signed_by(key, issuer)
                .expect("signed leaf certificate"),
            key,
        ),
        None => (
            params.self_signed(key).expect("self-signed certificate"),
            key,
        ),
    };
    let cert_path = dir.join(format!("{name}.pem"));
    fs::write(&cert_path, cert.pem()).expect("write certificate");
    let key_path = write_key(dir, name, key_pair);
    LeafFiles {
        cert: cert_path,
        key: key_path,
        fingerprint: fingerprint_of(cert.der()),
    }
}

/// Generates the full test PKI into `dir`.
///
/// The caller owns `dir` and its lifecycle; a `tempfile::TempDir` is expected.
pub fn generate(dir: &Path) -> TestPki {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).expect("temp dir perms");
    }

    let ca_a_key = KeyPair::generate().expect("ca a key");
    let ca_a_params = ca_params("Quervant D01 Test CA A", 1);
    let ca_a_cert = ca_a_params.self_signed(&ca_a_key).expect("ca a");
    let ca_a_path = dir.join("ca_a.pem");
    fs::write(&ca_a_path, ca_a_cert.pem()).expect("write ca a");

    let ca_b_key = KeyPair::generate().expect("ca b key");
    let ca_b_params = ca_params("Quervant D01 Test CA B", 2);
    let ca_b_cert = ca_b_params.self_signed(&ca_b_key).expect("ca b");
    let ca_b_path = dir.join("ca_b.pem");
    fs::write(&ca_b_path, ca_b_cert.pem()).expect("write ca b");

    let issuer_a = Issuer::from_params(&ca_a_params, &ca_a_key);
    let issuer_b = Issuer::from_params(&ca_b_params, &ca_b_key);

    let server_key = KeyPair::generate().expect("server key");
    let server = write_leaf(
        dir,
        "server",
        &leaf_params(
            "quervant-d01-server",
            &["localhost"],
            ExtendedKeyUsagePurpose::ServerAuth,
            10,
            false,
        ),
        &server_key,
        Some(&issuer_a),
    );

    let wrong_dns_key = KeyPair::generate().expect("wrong dns key");
    let server_wrong_dns = write_leaf(
        dir,
        "server_wrong_dns",
        &leaf_params(
            "quervant-d01-server-wrong-dns",
            &["other.invalid"],
            ExtendedKeyUsagePurpose::ServerAuth,
            11,
            false,
        ),
        &wrong_dns_key,
        Some(&issuer_a),
    );

    let roles = [
        ("coordinator", ServiceRole::Coordinator),
        ("aggregator", ServiceRole::QueryAggregator),
        ("indexing-coordinator", ServiceRole::IndexingCoordinator),
        ("search-node", ServiceRole::SearchNode),
        ("publication-authority", ServiceRole::PublicationAuthority),
    ];
    let mut clients = Vec::new();
    for (index, (name, role)) in roles.iter().enumerate() {
        let key = KeyPair::generate().expect("client key");
        let leaf = write_leaf(
            dir,
            &format!("client_{name}"),
            &leaf_params(
                &format!("quervant-d01-client-{name}"),
                &[],
                ExtendedKeyUsagePurpose::ClientAuth,
                u8::try_from(20 + index).expect("serial"),
                false,
            ),
            &key,
            Some(&issuer_a),
        );
        clients.push(((*name).to_owned(), *role, leaf));
    }

    let unenrolled_key = KeyPair::generate().expect("unenrolled key");
    let unenrolled = write_leaf(
        dir,
        "client_unenrolled",
        &leaf_params(
            "quervant-d01-client-unenrolled",
            &[],
            ExtendedKeyUsagePurpose::ClientAuth,
            40,
            false,
        ),
        &unenrolled_key,
        Some(&issuer_a),
    );

    let ca_b_key_leaf = KeyPair::generate().expect("ca b leaf key");
    let ca_b_leaf = write_leaf(
        dir,
        "client_ca_b",
        &leaf_params(
            "quervant-d01-client-ca-b",
            &[],
            ExtendedKeyUsagePurpose::ClientAuth,
            41,
            false,
        ),
        &ca_b_key_leaf,
        Some(&issuer_b),
    );

    let expired_key = KeyPair::generate().expect("expired key");
    let expired = write_leaf(
        dir,
        "client_expired",
        &leaf_params(
            "quervant-d01-client-expired",
            &[],
            ExtendedKeyUsagePurpose::ClientAuth,
            42,
            true,
        ),
        &expired_key,
        Some(&issuer_a),
    );

    let mismatched_key = KeyPair::generate().expect("mismatched key");
    let mismatched_cert = write_leaf(
        dir,
        "client_mismatched_cert",
        &leaf_params(
            "quervant-d01-client-mismatched",
            &[],
            ExtendedKeyUsagePurpose::ClientAuth,
            43,
            false,
        ),
        &mismatched_key,
        Some(&issuer_a),
    );
    let other_key = KeyPair::generate().expect("other key");
    let mismatched = LeafFiles {
        cert: mismatched_cert.cert.clone(),
        key: write_key(dir, "client_mismatched_wrong_key", &other_key),
        fingerprint: mismatched_cert.fingerprint,
    };

    TestPki {
        ca_a: ca_a_path,
        ca_b: ca_b_path,
        server,
        server_wrong_dns,
        clients,
        unenrolled,
        ca_b_leaf,
        expired,
        mismatched,
    }
}

impl TestPki {
    /// Returns the leaf for an enrolled principal name.
    pub fn client(&self, principal: &str) -> &LeafFiles {
        &self
            .clients
            .iter()
            .find(|(name, _, _)| name == principal)
            .unwrap_or_else(|| panic!("no enrolled client named {principal}"))
            .2
    }

    /// Returns the enrolled client leaves together with their roles.
    pub fn bindings(&self) -> Vec<(String, ServiceRole, [u8; 32])> {
        self.clients
            .iter()
            .map(|(name, role, leaf)| (name.clone(), *role, leaf.fingerprint))
            .collect()
    }

    /// Returns the CA-A certificate as PEM.
    pub fn ca_a_pem(&self) -> Vec<u8> {
        fs::read(&self.ca_a).expect("read ca a")
    }

    /// Returns the CA-B certificate as PEM.
    pub fn ca_b_pem(&self) -> Vec<u8> {
        fs::read(&self.ca_b).expect("read ca b")
    }
}

/// Formats a fingerprint as lowercase hexadecimal.
pub fn hex(fingerprint: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in fingerprint {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_pki_is_consistent_and_unique() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pki = generate(dir.path());
        assert_eq!(pki.clients.len(), 5);
        let fingerprints: Vec<[u8; 32]> = pki.bindings().iter().map(|(_, _, f)| *f).collect();
        let mut unique = fingerprints.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            fingerprints.len(),
            "fingerprints must be unique"
        );
        assert_ne!(pki.server.fingerprint, pki.server_wrong_dns.fingerprint);
        assert_ne!(pki.ca_a_pem(), pki.ca_b_pem());
        assert_eq!(hex(&pki.server.fingerprint).len(), 64);
        assert!(
            pki.server
                .cert_pem()
                .starts_with(b"-----BEGIN CERTIFICATE-----")
        );
        assert!(
            pki.server
                .key_pem()
                .starts_with(b"-----BEGIN PRIVATE KEY-----")
        );
        assert_ne!(pki.ca_b_leaf.fingerprint, pki.unenrolled.fingerprint);
    }
}
