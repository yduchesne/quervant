//! Runtime-generated test PKI for the D02 real-etcd fixture.
//!
//! No private key material is committed and no cryptographic primitive is
//! implemented here: certificates are produced by `rcgen` (ring backend),
//! reusing the same API the D01 fixture uses.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SerialNumber, date_time_ymd,
};

/// One leaf certificate and private key on disk, plus in-memory PEM.
#[derive(Clone, Debug)]
pub struct Leaf {
    /// PEM certificate path.
    pub cert: PathBuf,
    /// PEM private key path (mode 0600 on unix).
    pub key: PathBuf,
}

/// The catalog test PKI: one trusted CA, one untrusted CA, and named leaves.
#[derive(Clone, Debug)]
pub struct CatalogPki {
    /// PKI root directory.
    pub dir: PathBuf,
    /// Trusted CA certificate PEM path.
    pub ca: PathBuf,
    /// `localhost`/`127.0.0.1` server leaf.
    pub server: Leaf,
    /// Fixture administrator (CN `root`).
    pub root: Leaf,
    /// Bootstrap-role leaf (CN `d02-bootstrap`).
    pub bootstrap: Leaf,
    /// Catalog-prefix writer leaf (CN `d02-writer`).
    pub writer: Leaf,
    /// Catalog-prefix reader leaf (CN `d02-reader`).
    pub reader: Leaf,
    /// CA-valid but unauthorized leaf (CN `d02-outsider`).
    pub outsider: Leaf,
    /// Leaf signed by an untrusted CA (CN `d02-untrusted`).
    pub untrusted: Leaf,
    /// Untrusted CA certificate path.
    pub untrusted_ca: PathBuf,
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
    params.serial_number = Some(SerialNumber::from(vec![serial, 0x0d, 0x02, 0x01]));
    params.not_before = date_time_ymd(2020, 1, 1);
    params.not_after = date_time_ymd(2040, 1, 1);
    params
}

fn write_leaf(
    dir: &Path,
    name: &str,
    params: &CertificateParams,
    key: &KeyPair,
    issuer: &Issuer<'_, &KeyPair>,
) -> Leaf {
    let cert = params.signed_by(key, issuer).expect("signed leaf");
    let cert_path = dir.join(format!("{name}.pem"));
    fs::write(&cert_path, cert.pem()).expect("write cert");
    let key_path = dir.join(format!("{name}.key"));
    fs::write(&key_path, key.serialize_pem()).expect("write key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600)).expect("key perms");
    }
    Leaf {
        cert: cert_path,
        key: key_path,
    }
}

/// Generate the catalog PKI into `dir`.
pub fn generate(dir: &Path) -> CatalogPki {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).expect("dir perms");
    }

    let ca_key = KeyPair::generate().expect("ca key");
    let ca_cert_params = ca_params("Quervant D02 Test CA", 1);
    let ca_cert = ca_cert_params.self_signed(&ca_key).expect("ca");
    let ca_path = dir.join("ca.pem");
    fs::write(&ca_path, ca_cert.pem()).expect("write ca");
    let issuer = Issuer::from_params(&ca_cert_params, &ca_key);

    let server_key = KeyPair::generate().expect("server key");
    let server = write_leaf(
        dir,
        "server",
        &leaf_params(
            "quervant-d02-server",
            &["localhost", "127.0.0.1"],
            ExtendedKeyUsagePurpose::ServerAuth,
            10,
        ),
        &server_key,
        &issuer,
    );

    let client_leaf = |name: &str, cn: &str, serial: u8| {
        let key = KeyPair::generate().expect("client key");
        write_leaf(
            dir,
            name,
            &leaf_params(cn, &[], ExtendedKeyUsagePurpose::ClientAuth, serial),
            &key,
            &issuer,
        )
    };
    let root = client_leaf("root", "root", 20);
    let bootstrap = client_leaf("bootstrap", "d02-bootstrap", 21);
    let writer = client_leaf("writer", "d02-writer", 22);
    let reader = client_leaf("reader", "d02-reader", 23);
    let outsider = client_leaf("outsider", "d02-outsider", 24);

    // A second, untrusted CA and a client it signs.
    let untrusted_key = KeyPair::generate().expect("untrusted ca key");
    let untrusted_params = ca_params("Quervant D02 Untrusted CA", 2);
    let untrusted_cert = untrusted_params
        .self_signed(&untrusted_key)
        .expect("untrusted ca");
    let untrusted_ca = dir.join("untrusted-ca.pem");
    fs::write(&untrusted_ca, untrusted_cert.pem()).expect("write untrusted ca");
    let untrusted_issuer = Issuer::from_params(&untrusted_params, &untrusted_key);
    let untrusted_key_leaf = KeyPair::generate().expect("untrusted client key");
    let untrusted = write_leaf(
        dir,
        "untrusted",
        &leaf_params(
            "d02-untrusted",
            &[],
            ExtendedKeyUsagePurpose::ClientAuth,
            25,
        ),
        &untrusted_key_leaf,
        &untrusted_issuer,
    );

    CatalogPki {
        dir: dir.to_path_buf(),
        ca: ca_path,
        server,
        root,
        bootstrap,
        writer,
        reader,
        outsider,
        untrusted,
        untrusted_ca,
    }
}

impl Leaf {
    /// Certificate PEM bytes.
    pub fn cert_pem(&self) -> Vec<u8> {
        fs::read(&self.cert).expect("read cert")
    }

    /// Private-key PEM bytes.
    pub fn key_pem(&self) -> Vec<u8> {
        fs::read(&self.key).expect("read key")
    }
}
