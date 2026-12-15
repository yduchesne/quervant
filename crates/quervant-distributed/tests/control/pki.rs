//! Runtime-generated PKI for the D03 real three-member etcd fixture.
//!
//! No key material is committed and no cryptographic primitive is implemented
//! here; certificates are produced by `rcgen` (ring backend), mirroring the D02
//! fixture design.

use std::fs;
use std::path::{Path, PathBuf};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SerialNumber, date_time_ymd,
};
use sha2::{Digest, Sha256};

/// One leaf certificate and private key on disk.
#[derive(Clone, Debug)]
pub struct Leaf {
    pub cert: PathBuf,
    pub key: PathBuf,
    /// DER leaf certificate, as presented by a real mTLS caller.
    #[allow(dead_code)]
    pub der: PathBuf,
    /// SHA-256 fingerprint of the DER leaf certificate (the D01 identity).
    pub fingerprint: [u8; 32],
}

/// The D03 test PKI.
#[derive(Clone, Debug)]
pub struct ControlPki {
    pub ca: PathBuf,
    pub untrusted_ca: PathBuf,
    pub members: [Leaf; 3],
    pub root: Leaf,
    pub catalog_bootstrap: Leaf,
    pub catalog_writer: Leaf,
    pub bootstrap: Leaf,
    pub coord_a: Leaf,
    pub coord_b: Leaf,
    pub observer: Leaf,
    pub nodes: [Leaf; 4],
    pub outsider: Leaf,
    pub untrusted_dup: Leaf,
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

fn leaf_params(name: &str, san: &[&str], serial: u8) -> CertificateParams {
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
    // Peer mTLS needs both EKUs on member leaves.
    params.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    params.serial_number = Some(SerialNumber::from(vec![serial, 0x0d, 0x03, 0x01]));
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
    let der_path = dir.join(format!("{name}.der"));
    fs::write(&der_path, cert.der()).expect("write der");
    let key_path = dir.join(format!("{name}.key"));
    fs::write(&key_path, key.serialize_pem()).expect("write key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600)).expect("key perms");
    }
    let digest = Sha256::digest(cert.der());
    let mut fingerprint = [0u8; 32];
    fingerprint.copy_from_slice(&digest);
    Leaf {
        cert: cert_path,
        key: key_path,
        der: der_path,
        fingerprint,
    }
}

/// Generate the D03 PKI into `dir`.
pub fn generate(dir: &Path) -> ControlPki {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).expect("dir perms");
    }
    let ca_key = KeyPair::generate().expect("ca key");
    let ca_cert_params = ca_params("Quervant D03 Test CA", 1);
    let ca_cert = ca_cert_params.self_signed(&ca_key).expect("ca");
    let ca_path = dir.join("ca.pem");
    fs::write(&ca_path, ca_cert.pem()).expect("write ca");
    let issuer = Issuer::from_params(&ca_cert_params, &ca_key);

    let member = |index: usize| {
        let key = KeyPair::generate().expect("member key");
        write_leaf(
            dir,
            &format!("member{}", index + 1),
            &leaf_params(
                &format!("quervant-d03-member{}", index + 1),
                &["localhost", "127.0.0.1"],
                10 + index as u8,
            ),
            &key,
            &issuer,
        )
    };
    let members = [member(0), member(1), member(2)];

    let client = |name: &str, cn: &str, serial: u8| {
        let key = KeyPair::generate().expect("client key");
        write_leaf(dir, name, &leaf_params(cn, &[], serial), &key, &issuer)
    };
    let server_and_client = |name: &str, cn: &str, serial: u8| {
        let key = KeyPair::generate().expect("node key");
        write_leaf(
            dir,
            name,
            &leaf_params(cn, &["localhost", "127.0.0.1"], serial),
            &key,
            &issuer,
        )
    };
    let root = client("root", "root", 20);
    let catalog_bootstrap = client("catalog-bootstrap", "d03-catalog-bootstrap", 21);
    let catalog_writer = client("catalog-writer", "d03-catalog-writer", 22);
    let bootstrap = client("bootstrap", "d03-bootstrap", 23);
    let coord_a = client("coord-a", "d03-coord-a", 24);
    let coord_b = client("coord-b", "d03-coord-b", 25);
    let observer = client("observer", "d03-observer", 26);
    let nodes = [
        server_and_client("node-1", "d03-node-0000000000000001", 27),
        server_and_client("node-2", "d03-node-0000000000000002", 28),
        server_and_client("node-3", "d03-node-0000000000000003", 29),
        server_and_client("node-4", "d03-node-0000000000000004", 30),
    ];
    let outsider = client("outsider", "d03-outsider", 31);

    let untrusted_key = KeyPair::generate().expect("untrusted ca key");
    let untrusted_params = ca_params("Quervant D03 Untrusted CA", 2);
    let untrusted_cert = untrusted_params
        .self_signed(&untrusted_key)
        .expect("untrusted ca");
    let untrusted_ca = dir.join("untrusted-ca.pem");
    fs::write(&untrusted_ca, untrusted_cert.pem()).expect("write untrusted ca");
    let untrusted_issuer = Issuer::from_params(&untrusted_params, &untrusted_key);
    let untrusted_leaf_key = KeyPair::generate().expect("untrusted client key");
    // Claim the trusted coordinator CN but sign with the untrusted CA, so a TLS
    // trust failure cannot be mistaken for a missing RBAC role.
    let untrusted_dup = write_leaf(
        dir,
        "untrusted-coord-a",
        &leaf_params("d03-coord-a", &[], 32),
        &untrusted_leaf_key,
        &untrusted_issuer,
    );

    ControlPki {
        ca: ca_path,
        untrusted_ca,
        members,
        root,
        catalog_bootstrap,
        catalog_writer,
        bootstrap,
        coord_a,
        coord_b,
        observer,
        nodes,
        outsider,
        untrusted_dup,
    }
}

impl Leaf {
    pub fn cert_pem(&self) -> Vec<u8> {
        fs::read(&self.cert).expect("read cert")
    }

    pub fn key_pem(&self) -> Vec<u8> {
        fs::read(&self.key).expect("read key")
    }
}
