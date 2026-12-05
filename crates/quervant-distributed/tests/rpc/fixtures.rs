//! Child-process fixture layout and typed environment configuration.
//!
//! Authored fixtures are ordinary files inside a parent-owned temporary
//! directory. The child parses them strictly; nothing in an RPC request can
//! select a fixture path, a certificate or a role.

use std::fs;
use std::path::{Path, PathBuf};

use quervant_distributed::service::{ConfigError, PeerBinding, RpcLimits, ServiceRole};
use tempfile::TempDir;

use super::pki::{self, TestPki};

/// Environment variable naming the child fixture root.
pub const ENV_CHILD_DIR: &str = "QUERVANT_D01_CHILD_DIR";
/// Environment variable for the counted-connection limit.
pub const ENV_MAX_CONNECTIONS: &str = "QUERVANT_D01_MAX_CONNECTIONS";
/// Environment variable for the global active-work limit.
pub const ENV_MAX_ACTIVE: &str = "QUERVANT_D01_MAX_ACTIVE";
/// Environment variable for the per-principal active-work limit.
pub const ENV_PER_PRINCIPAL: &str = "QUERVANT_D01_PER_PRINCIPAL";
/// Environment variable for the maximum application work budget.
pub const ENV_MAX_TIMEOUT_MS: &str = "QUERVANT_D01_MAX_TIMEOUT_MS";
/// Environment variable for the maximum total diagnostic payload.
pub const ENV_MAX_PROBE_PAYLOAD: &str = "QUERVANT_D01_MAX_PROBE_PAYLOAD_BYTES";
/// Environment variable selecting the server fixture variant.
pub const ENV_SERVER_VARIANT: &str = "QUERVANT_D01_SERVER_VARIANT";

/// Test-only server variants.
pub const VARIANT_OK: &str = "ok";
/// A server whose leaf only carries an unrelated DNS SAN.
pub const VARIANT_WRONG_DNS: &str = "wrong_dns";

/// Child limits supplied through typed test-only environment values.
#[derive(Clone, Copy, Debug)]
pub struct ChildLimits {
    /// Counted TCP connections.
    pub max_connections: u32,
    /// Globally active application work units.
    pub max_active: u32,
    /// Per-principal active application work units.
    pub per_principal: u32,
    /// Maximum application work budget in milliseconds.
    pub max_timeout_ms: u32,
    /// Maximum total diagnostic payload in bytes.
    pub max_probe_payload_bytes: u32,
}

impl Default for ChildLimits {
    fn default() -> Self {
        Self {
            max_connections: 16,
            max_active: 16,
            per_principal: 4,
            max_timeout_ms: 10_000,
            max_probe_payload_bytes: 1_048_576,
        }
    }
}

impl ChildLimits {
    /// Returns the typed limits the child will use.
    pub fn to_rpc_limits(self) -> RpcLimits {
        RpcLimits::default()
            .with_max_connections(self.max_connections)
            .with_max_active_work(self.max_active)
            .with_max_active_work_per_principal(self.per_principal)
            .with_max_timeout_ms(self.max_timeout_ms)
            .with_max_probe_payload_bytes(self.max_probe_payload_bytes)
    }

    /// Returns the environment pairs passed to the child.
    pub fn env_pairs(self) -> Vec<(&'static str, String)> {
        vec![
            (ENV_MAX_CONNECTIONS, self.max_connections.to_string()),
            (ENV_MAX_ACTIVE, self.max_active.to_string()),
            (ENV_PER_PRINCIPAL, self.per_principal.to_string()),
            (ENV_MAX_TIMEOUT_MS, self.max_timeout_ms.to_string()),
            (
                ENV_MAX_PROBE_PAYLOAD,
                self.max_probe_payload_bytes.to_string(),
            ),
        ]
    }

    /// Parses the child environment back into typed limits.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when a value is missing or invalid.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        fn parse(
            get: &impl Fn(&str) -> Option<String>,
            name: &'static str,
        ) -> Result<u32, ConfigError> {
            get(name)
                .ok_or(ConfigError::InvalidLimit(name))?
                .parse::<u32>()
                .map_err(|_| ConfigError::InvalidLimit(name))
        }
        Ok(Self {
            max_connections: parse(&get, ENV_MAX_CONNECTIONS)?,
            max_active: parse(&get, ENV_MAX_ACTIVE)?,
            per_principal: parse(&get, ENV_PER_PRINCIPAL)?,
            max_timeout_ms: parse(&get, ENV_MAX_TIMEOUT_MS)?,
            max_probe_payload_bytes: parse(&get, ENV_MAX_PROBE_PAYLOAD)?,
        })
    }
}

/// A parent-owned fixture directory containing PKI and bindings.
pub struct ChildFixture {
    dir: TempDir,
    pki: TestPki,
}

impl ChildFixture {
    /// Generates PKI and writes default bindings for every enrolled role.
    pub fn create() -> Self {
        let dir = tempfile::tempdir().expect("fixture temp dir");
        let pki = pki::generate(dir.path());
        let fixture = Self { dir, pki };
        fixture.write_bindings(&fixture.pki.bindings());
        fixture
    }

    /// Returns the fixture root.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Returns the generated PKI.
    pub fn pki(&self) -> &TestPki {
        &self.pki
    }

    /// Writes the binding inventory the child loads.
    pub fn write_bindings(&self, entries: &[(String, ServiceRole, [u8; 32])]) {
        let mut text = String::new();
        for (principal, role, fingerprint) in entries {
            text.push_str(&pki::hex(fingerprint));
            text.push(' ');
            text.push_str(principal);
            text.push(' ');
            text.push_str(&role.as_u32().to_string());
            text.push('\n');
        }
        fs::write(self.path().join("bindings.txt"), text).expect("write bindings");
    }

    /// Returns the server certificate path for a variant.
    pub fn server_cert(&self, variant: &str) -> PathBuf {
        match variant {
            VARIANT_WRONG_DNS => self.pki.server_wrong_dns.cert.clone(),
            _ => self.pki.server.cert.clone(),
        }
    }

    /// Returns the server key path for a variant.
    pub fn server_key(&self, variant: &str) -> PathBuf {
        match variant {
            VARIANT_WRONG_DNS => self.pki.server_wrong_dns.key.clone(),
            _ => self.pki.server.key.clone(),
        }
    }
}

/// Parses a hex fingerprint strictly.
///
/// # Errors
///
/// Returns [`ConfigError::ZeroFingerprint`] for invalid input.
pub fn parse_fingerprint(text: &str) -> Result<[u8; 32], ConfigError> {
    if text.len() != 64 {
        return Err(ConfigError::ZeroFingerprint);
    }
    let mut out = [0u8; 32];
    for (index, chunk) in text.as_bytes().chunks(2).enumerate() {
        let byte = u8::from_str_radix(
            std::str::from_utf8(chunk).map_err(|_| ConfigError::ZeroFingerprint)?,
            16,
        )
        .map_err(|_| ConfigError::ZeroFingerprint)?;
        out[index] = byte;
    }
    Ok(out)
}

/// Loads the child's binding inventory.
///
/// # Errors
///
/// Returns [`ConfigError`] for a malformed inventory.
pub fn load_bindings(path: &Path) -> Result<Vec<PeerBinding>, ConfigError> {
    let text = fs::read_to_string(path).map_err(|_| ConfigError::NoPeerBindings)?;
    let mut bindings = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split(' ');
        let fingerprint = parts.next().ok_or(ConfigError::ZeroFingerprint)?;
        let principal = parts.next().ok_or(ConfigError::InvalidPrincipalId)?;
        let role = parts.next().ok_or(ConfigError::InvalidPrincipalId)?;
        if parts.next().is_some() {
            return Err(ConfigError::InvalidPrincipalId);
        }
        let role = role
            .parse::<u32>()
            .ok()
            .and_then(ServiceRole::from_u32)
            .ok_or(ConfigError::InvalidPrincipalId)?;
        bindings.push(PeerBinding::new(
            parse_fingerprint(fingerprint)?,
            principal,
            role,
        )?);
    }
    Ok(bindings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quervant_distributed::service::ConfigError;

    #[test]
    fn bindings_round_trip_through_the_fixture_file() {
        let fixture = ChildFixture::create();
        let loaded = load_bindings(&fixture.path().join("bindings.txt")).expect("bindings");
        assert_eq!(loaded.len(), 5);
        assert!(
            loaded
                .iter()
                .any(|binding| binding.role() == ServiceRole::Coordinator)
        );
    }

    #[test]
    fn malformed_bindings_are_rejected() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("bad.txt");
        fs::write(&path, "zzz principal 1\n").expect("write");
        assert!(load_bindings(&path).is_err());
        fs::write(&path, format!("{} principal 9\n", "ab".repeat(32))).expect("write");
        assert!(load_bindings(&path).is_err());
        fs::write(&path, format!("{} principal 1 extra\n", "ab".repeat(32))).expect("write");
        assert!(load_bindings(&path).is_err());
        assert!(load_bindings(&dir.path().join("missing.txt")).is_err());
        assert_eq!(
            parse_fingerprint("nothex").err(),
            Some(ConfigError::ZeroFingerprint)
        );
    }

    #[test]
    fn limits_round_trip_through_env_pairs() {
        let limits = ChildLimits {
            max_connections: 2,
            max_active: 3,
            per_principal: 1,
            max_timeout_ms: 500,
            max_probe_payload_bytes: 1024,
        };
        let pairs = limits.env_pairs();
        let typed = ChildLimits::from_env(|name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone())
        })
        .expect("from env");
        assert_eq!(typed.max_connections, 2);
        assert_eq!(typed.max_active, 3);
        assert_eq!(typed.per_principal, 1);
        assert_eq!(typed.max_timeout_ms, 500);
        assert_eq!(typed.max_probe_payload_bytes, 1024);
        assert!(ChildLimits::from_env(|_| None).is_err());
        assert!(
            ChildLimits::from_env(|name| (name == ENV_MAX_CONNECTIONS).then(|| "x".to_owned()))
                .is_err()
        );
    }

    #[test]
    fn variant_paths_select_the_expected_leaves() {
        let fixture = ChildFixture::create();
        assert_eq!(fixture.server_cert(VARIANT_OK), fixture.pki().server.cert);
        assert_eq!(
            fixture.server_cert(VARIANT_WRONG_DNS),
            fixture.pki().server_wrong_dns.cert
        );
        assert_eq!(fixture.server_key(VARIANT_OK), fixture.pki().server.key);
        assert_eq!(
            fixture.server_key(VARIANT_WRONG_DNS),
            fixture.pki().server_wrong_dns.key
        );
    }
}
