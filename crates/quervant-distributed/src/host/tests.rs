#![allow(clippy::duplicate_mod)]
//! Deterministic native tests for host configuration, root locking, backoff
//! and sanitized failures. Real service/process cases live in the host runner.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::backoff::{RetryBackoff, is_fatal_control, is_recoverable_transport};
use super::config::{CoordinatorConfig, HostError, NodeConfig, validate_environment_entries};
use super::lock::{NodeRootLock, scan_residue};

#[allow(dead_code)]
#[path = "../../tests/control/pki.rs"]
mod pki;

fn temp_dir(label: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix(&format!("quervant-host-{label}-"))
        .tempdir()
        .expect("temp dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_private(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::write(path, bytes).expect("write private file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    path.to_path_buf()
}

fn write_json(path: &Path, value: &Value) -> PathBuf {
    write_private(path, serde_json::to_string(value).unwrap().as_bytes())
}

fn share_json() -> Value {
    json!({
        "readers": 4, "writers": 2, "materializations": 2,
        "queue_items": 32, "memory_mib": 8192, "workspace_mib": 16384,
        "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
    })
}

fn capacity_entry(node_id: u64, workspace_root: &Path) -> Value {
    json!({
        "node_id": node_id,
        "failure_domain": 1,
        "roles": "both",
        "reader_slots": 2,
        "writer_slots": 2,
        "bootstrap_slots": 2,
        "memory_units": 12,
        "disk_units": 16,
        "host_id": 1,
        "workspace_root": workspace_root.display().to_string(),
        "share": share_json()
    })
}

fn base_node_json(root: &Path, pki: &pki::ControlPki, workspace: &Path) -> Value {
    json!({
        "version": 1,
        "kind": "search_node",
        "cluster_id": hex(&[0x21u8; 16]),
        "native_cluster_id": 0x0102_0304_0506_0708u64,
        "node_id": 1,
        "incarnation": 1,
        "principal_id": "node-1",
        "enrollment_fingerprint": hex(&pki.nodes[0].fingerprint),
        "workspace_root": workspace.display().to_string(),
        "etcd_endpoints": [{
            "endpoint": "https://127.0.0.1:2379",
            "dns_name": "localhost",
            "ca_file": pki.ca.display().to_string(),
            "cert_file": pki.nodes[0].cert.display().to_string(),
            "key_file": pki.nodes[0].key.display().to_string()
        }],
        "capacity_roster": [capacity_entry(1, workspace)],
        "s3_endpoint": "http://127.0.0.1:9000",
        "s3_region": "us-east-1",
        "s3_bucket": "bucket",
        "s3_prefix": "",
        "reader_credentials": {"access_key": "reader-key", "secret_key": "reader-secret"},
        "writer_credentials": {"access_key": "writer-key", "secret_key": "writer-secret"},
        "lifecycle_bind": "127.0.0.1:34443",
        "lifecycle_server": {
            "cert_file": pki.nodes[0].cert.display().to_string(),
            "key_file": pki.nodes[0].key.display().to_string(),
            "ca_file": pki.ca.display().to_string()
        },
        "peer_bindings": [{
            "principal_id": "coord-1",
            "fingerprint": hex(&pki.coord_a.fingerprint),
            "role": "coordinator"
        }],
        "authority_endpoint": "https://127.0.0.1:34444",
        "authority_pinned_leaf": hex(&pki.coord_a.fingerprint),
        "authority_dns_name": "localhost",
        "authority_ca_file": pki.ca.display().to_string(),
        "authority_cert_file": pki.nodes[0].cert.display().to_string(),
        "authority_key_file": pki.nodes[0].key.display().to_string(),
        "_root": root.display().to_string()
    })
}

fn base_coordinator_json(pki: &pki::ControlPki, workspace: &Path, verification: &Path) -> Value {
    json!({
        "version": 1,
        "kind": "coordinator",
        "cluster_id": hex(&[0x21u8; 16]),
        "native_cluster_id": 0x0102_0304_0506_0708u64,
        "coordinator_id": 1,
        "etcd_endpoints": [{
            "endpoint": "https://127.0.0.1:2379",
            "dns_name": "localhost",
            "ca_file": pki.ca.display().to_string(),
            "cert_file": pki.coord_a.cert.display().to_string(),
            "key_file": pki.coord_a.key.display().to_string()
        }],
        "enrollment_roster": [{
            "principal_id": "node-1",
            "fingerprint": hex(&pki.nodes[0].fingerprint),
            "node_id": 1,
            "incarnation": 1,
            "role": "search_node"
        }],
        "capacity_roster": [capacity_entry(1, workspace)],
        "s3_endpoint": "http://127.0.0.1:9000",
        "s3_region": "us-east-1",
        "s3_bucket": "bucket",
        "s3_prefix": "",
        "authority_credentials": {"access_key": "authority-key", "secret_key": "authority-secret"},
        "authority_bind": "127.0.0.1:34444",
        "authority_server": {
            "cert_file": pki.nodes[0].cert.display().to_string(),
            "key_file": pki.nodes[0].key.display().to_string(),
            "ca_file": pki.ca.display().to_string()
        },
        "lifecycle_endpoints": [{
            "node_id": 1,
            "incarnation": 1,
            "endpoint": "https://127.0.0.1:34443",
            "pinned_leaf": hex(&pki.nodes[0].fingerprint),
            "dns_name": "localhost",
            "ca_file": pki.ca.display().to_string(),
            "cert_file": pki.coord_a.cert.display().to_string(),
            "key_file": pki.coord_a.key.display().to_string()
        }],
        "verification_workspace": verification.display().to_string(),
        "authority_scope": {"index_id": 1, "shard": 0, "shard_count": 2},
        "local_instructions": [
            {"kind": "bootstrap_enrollment"},
            {"kind": "enrol_node", "node_id": 1, "incarnation": 1},
            {"kind": "allocate_grant", "index_id": 1, "shard": 0},
            {"kind": "install_owner", "index_id": 1, "shard": 0}
        ]
    })
}

fn stable_node_json(pki: &pki::ControlPki, workspace: &Path) -> Value {
    let mut value = base_node_json(workspace, pki, workspace);
    value.as_object_mut().unwrap().remove("_root");
    value
}

#[test]
fn host_error_codes_are_fixed_and_non_secret() {
    for error in [
        HostError::EnvironmentRejected,
        HostError::InvalidArguments,
        HostError::ConfigUnavailable,
        HostError::InvalidConfig,
        HostError::UnsafeFile,
        HostError::LockBusy,
        HostError::LockFailed,
        HostError::TlsConfig,
        HostError::StoreConfig,
        HostError::ListenerBind,
        HostError::ControlFatal,
        HostError::ServerFailed,
        HostError::TaskFailed,
    ] {
        let code = error.code();
        assert!(code.starts_with("HOST_"));
        assert_eq!(error.to_string(), code);
    }
}

#[test]
fn environment_name_allowlist_is_strict_without_reading_values() {
    let allowed = vec![
        OsString::from("QUERVANT_HOST_RUNTIME_THREADS"),
        OsString::from("__LLVM_PROFILE_RT_INIT_ONCE"),
    ];
    assert_eq!(
        validate_environment_entries(allowed, Some(OsString::from("4"))),
        Ok(())
    );
    assert_eq!(validate_environment_entries(Vec::new(), None), Ok(()));
    assert_eq!(
        validate_environment_entries(vec![OsString::from("PATH")], None),
        Err(HostError::EnvironmentRejected)
    );
    assert_eq!(
        validate_environment_entries(
            vec![OsString::from("QUERVANT_HOST_RUNTIME_THREADS")],
            Some(OsString::from("0"))
        ),
        Err(HostError::EnvironmentRejected)
    );
    assert_eq!(
        validate_environment_entries(
            vec![OsString::from("QUERVANT_HOST_RUNTIME_THREADS")],
            Some(OsString::from("not-a-number"))
        ),
        Err(HostError::EnvironmentRejected)
    );
    assert_eq!(
        validate_environment_entries(
            vec![OsString::from("QUERVANT_HOST_RUNTIME_THREADS")],
            Some(OsString::from("65"))
        ),
        Err(HostError::EnvironmentRejected)
    );
}

#[test]
fn retry_backoff_is_exactly_capped_and_resets() {
    let mut backoff = RetryBackoff::new();
    let delays: Vec<u64> = (0..6).map(|_| backoff.next_delay().as_secs()).collect();
    assert_eq!(delays, vec![1, 2, 4, 5, 5, 5]);
    assert_eq!(backoff.steady_delay().as_secs(), 1);
    backoff.reset();
    assert_eq!(backoff.next_delay().as_secs(), 1);
    assert!(is_recoverable_transport(
        crate::control::ControlError::Unavailable
    ));
    assert!(is_fatal_control(crate::control::ControlError::LeaseLost));
    assert!(!is_fatal_control(crate::control::ControlError::Unavailable));
}

#[test]
fn root_lock_is_exclusive_persistent_and_release_on_drop() {
    let dir = temp_dir("lock");
    let root = dir.path().to_path_buf();
    let first = NodeRootLock::acquire(root.clone()).expect("first lock");
    assert_eq!(first.root(), root.as_path());
    assert_eq!(
        NodeRootLock::acquire(root.clone()).err(),
        Some(HostError::LockBusy)
    );
    first.verify_identity().expect("stable inode");
    let lock_path = root.join(".quervant-node.lock");
    assert!(lock_path.is_file());
    // The applied lock file mode is private and remains on disk after release.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&lock_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop(first);
    assert!(
        lock_path.is_file(),
        "lock file is persistent, never removed"
    );
    let _second = NodeRootLock::acquire(root).expect("second lock after drop");
}

#[test]
fn root_lock_rejects_symlink_and_unsafe_replacement() {
    let dir = temp_dir("lock-unsafe");
    let root = dir.path().to_path_buf();
    let target = dir.path().join("elsewhere");
    std::fs::write(&target, b"sentinel").unwrap();
    std::os::unix::fs::symlink(&target, root.join(".quervant-node.lock")).unwrap();
    let symlink_error = NodeRootLock::acquire(root.clone())
        .err()
        .expect("symlink refused");
    assert!(
        symlink_error == HostError::UnsafeFile || symlink_error == HostError::LockFailed,
        "{symlink_error:?}"
    );
    std::fs::remove_file(root.join(".quervant-node.lock")).unwrap();
    let lock = NodeRootLock::acquire(root.clone()).expect("lock");
    // Replacing the path with a new inode is refused before registration and
    // the original held lock file is never deleted by the check.
    std::fs::remove_file(root.join(".quervant-node.lock")).unwrap();
    std::fs::write(root.join(".quervant-node.lock"), b"replacement").unwrap();
    assert_eq!(lock.verify_identity(), Err(HostError::UnsafeFile));
    assert_eq!(std::fs::read(&target).unwrap(), b"sentinel");
}

#[test]
fn root_lock_rejects_public_root_and_wrong_lock_mode() {
    let dir = temp_dir("lock-mode");
    let root = dir.path().to_path_buf();
    let lock_path = root.join(".quervant-node.lock");
    std::fs::write(&lock_path, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    assert_eq!(
        NodeRootLock::acquire(root.clone()).err(),
        Some(HostError::UnsafeFile)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        NodeRootLock::acquire(root).err(),
        Some(HostError::UnsafeFile)
    );
}

#[test]
fn residue_scan_is_bounded_and_does_not_follow_symlinks() {
    let dir = temp_dir("residue");
    let root = dir.path().to_path_buf();
    let own = write_private(&root.join("data.bin"), b"12345");
    let outside = temp_dir("residue-outside");
    let external = write_private(&outside.path().join("external.bin"), b"external");
    std::os::unix::fs::symlink(&external, root.join("link")).unwrap();
    let report = scan_residue(&root);
    assert_eq!(report.entries, 2);
    assert_eq!(report.bytes, 5, "symlink target bytes are never followed");
    assert_eq!(std::fs::read(&own).unwrap(), b"12345");
    assert_eq!(std::fs::read(&external).unwrap(), b"external");
}

#[test]
fn node_config_loads_exact_valid_identity_and_rejects_unknown_or_unsafe_input() {
    let dir = temp_dir("node-config");
    let pki_dir = temp_dir("node-pki");
    let pki = pki::generate(pki_dir.path());
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::set_permissions(
        &workspace,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let valid = stable_node_json(&pki, &workspace);
    let path = write_json(&dir.path().join("node.json"), &valid);
    let config = NodeConfig::load(path.to_str().unwrap()).expect("valid node config");
    assert_eq!(config.node.get(), 1);
    assert_eq!(config.incarnation.get(), 1);
    assert_eq!(config.reader_access, "reader-key");
    assert!(!format!("{config:?}").contains("reader-secret"));

    let mut unknown = valid.clone();
    unknown["unexpected"] = json!(true);
    let unknown_path = write_json(&dir.path().join("unknown.json"), &unknown);
    assert_eq!(
        NodeConfig::load(unknown_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut bad_version = valid.clone();
    bad_version["version"] = json!(2);
    let version_path = write_json(&dir.path().join("version.json"), &bad_version);
    assert_eq!(
        NodeConfig::load(version_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut bad_kind = valid.clone();
    bad_kind["kind"] = json!("coordinator");
    let kind_path = write_json(&dir.path().join("kind.json"), &bad_kind);
    assert_eq!(
        NodeConfig::load(kind_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut same_creds = valid.clone();
    same_creds["writer_credentials"] = valid["reader_credentials"].clone();
    let same_path = write_json(&dir.path().join("same.json"), &same_creds);
    assert_eq!(
        NodeConfig::load(same_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut wrong_binding = valid.clone();
    wrong_binding["peer_bindings"][0]["role"] = json!("search_node");
    let binding_path = write_json(&dir.path().join("binding.json"), &wrong_binding);
    assert_eq!(
        NodeConfig::load(binding_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut bad_fingerprint = valid.clone();
    bad_fingerprint["authority_pinned_leaf"] = json!(hex(&[0u8; 32]));
    let pin_path = write_json(&dir.path().join("pin.json"), &bad_fingerprint);
    assert_eq!(
        NodeConfig::load(pin_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );

    // Relative, symlinked and non-private configuration paths fail closed.
    assert_eq!(
        NodeConfig::load("relative/node.json").err(),
        Some(HostError::InvalidConfig)
    );
    let link = dir.path().join("node-link.json");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert_eq!(
        NodeConfig::load(link.to_str().unwrap()).err(),
        Some(HostError::UnsafeFile)
    );
    let public = write_private(
        &dir.path().join("public.json"),
        serde_json::to_string(&valid).unwrap().as_bytes(),
    );
    std::fs::set_permissions(&public, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    assert_eq!(
        NodeConfig::load(public.to_str().unwrap()).err(),
        Some(HostError::UnsafeFile)
    );
}

#[test]
fn coordinator_config_validates_rosters_pins_scope_and_instructions() {
    let dir = temp_dir("coord-config");
    let pki_dir = temp_dir("coord-pki");
    let pki = pki::generate(pki_dir.path());
    let workspace = dir.path().join("workspace");
    let verification = dir.path().join("verify");
    for path in [&workspace, &verification] {
        std::fs::create_dir(path).unwrap();
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
    }
    let valid = base_coordinator_json(&pki, &workspace, &verification);
    let path = write_json(&dir.path().join("coord.json"), &valid);
    let config = CoordinatorConfig::load(path.to_str().unwrap()).expect("valid coordinator");
    assert_eq!(config.coordinator_id.get(), 1);
    assert_eq!(config.instructions.len(), 4);
    assert_eq!(config.authority_access, "authority-key");

    let mut extra = valid.clone();
    extra["extra"] = json!(1);
    let extra_path = write_json(&dir.path().join("extra.json"), &extra);
    assert_eq!(
        CoordinatorConfig::load(extra_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut wrong_role = valid.clone();
    wrong_role["enrollment_roster"][0]["role"] = json!("coordinator");
    let role_path = write_json(&dir.path().join("role.json"), &wrong_role);
    assert_eq!(
        CoordinatorConfig::load(role_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut wrong_pin = valid.clone();
    wrong_pin["lifecycle_endpoints"][0]["pinned_leaf"] = json!(hex(&pki.nodes[1].fingerprint));
    let pin_path = write_json(&dir.path().join("pin.json"), &wrong_pin);
    assert_eq!(
        CoordinatorConfig::load(pin_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut out_of_scope = valid.clone();
    out_of_scope["local_instructions"] = json!([
        {"kind": "allocate_grant", "index_id": 1, "shard": 1}
    ]);
    let scope_path = write_json(&dir.path().join("scope.json"), &out_of_scope);
    assert_eq!(
        CoordinatorConfig::load(scope_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut unknown_instruction = valid.clone();
    unknown_instruction["local_instructions"] = json!([{"kind": "recover_generation"}]);
    let instruction_path = write_json(&dir.path().join("instruction.json"), &unknown_instruction);
    assert_eq!(
        CoordinatorConfig::load(instruction_path.to_str().unwrap()).err(),
        Some(HostError::InvalidConfig)
    );
    let mut bad_verification = valid.clone();
    bad_verification["verification_workspace"] =
        json!(dir.path().join("missing").display().to_string());
    let verification_path = write_json(&dir.path().join("verify.json"), &bad_verification);
    assert_eq!(
        CoordinatorConfig::load(verification_path.to_str().unwrap()).err(),
        Some(HostError::UnsafeFile)
    );
}

#[test]
fn coordinator_config_validates_activation_instruction_identity_and_shape() {
    use crate::host::LocalInstruction;
    let dir = temp_dir("activation-instruction");
    let pki_dir = temp_dir("activation-instruction-pki");
    let pki = pki::generate(pki_dir.path());
    let workspace = dir.path().join("workspace");
    let verification = dir.path().join("verify");
    for path in [&workspace, &verification] {
        std::fs::create_dir(path).unwrap();
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
    }
    let provisioning = "51".repeat(16);
    let activation = "61".repeat(16);
    let mut valid = base_coordinator_json(&pki, &workspace, &verification);
    valid["local_instructions"] = json!([{
        "kind": "activate_index",
        "index_id": 1,
        "provisioning_operation": provisioning,
        "activation_operation": activation,
    }]);
    let path = write_json(&dir.path().join("activate.json"), &valid);
    let config = CoordinatorConfig::load(path.to_str().unwrap()).expect("valid activation config");
    assert_eq!(config.instructions.len(), 1);
    assert!(matches!(
        config.instructions[0],
        LocalInstruction::ActivateIndex {
            index,
            provisioning_operation,
            activation_operation,
        } if index.get() == 1
            && provisioning_operation.operation_id().as_bytes() == &[0x51; 16]
            && activation_operation.as_bytes() == &[0x61; 16]
    ));

    for (label, mutate) in [
        (
            "out-of-scope index",
            Box::new(|value: &mut Value| {
                value["local_instructions"][0]["index_id"] = json!(2);
            }) as Box<dyn FnOnce(&mut Value)>,
        ),
        (
            "malformed provisioning id",
            Box::new(|value: &mut Value| {
                value["local_instructions"][0]["provisioning_operation"] = json!("short");
            }),
        ),
        (
            "uppercase activation id",
            Box::new(|value: &mut Value| {
                value["local_instructions"][0]["activation_operation"] = json!("AB".repeat(16));
            }),
        ),
        (
            "zero activation id",
            Box::new(|value: &mut Value| {
                value["local_instructions"][0]["activation_operation"] = json!("00".repeat(16));
            }),
        ),
        (
            "extra instruction field",
            Box::new(|value: &mut Value| {
                value["local_instructions"][0]["cluster_id"] = json!("ignored");
            }),
        ),
        (
            "missing lifecycle endpoints",
            Box::new(|value: &mut Value| {
                value["lifecycle_endpoints"] = json!([]);
            }),
        ),
    ] {
        let mut candidate = valid.clone();
        mutate(&mut candidate);
        let path = write_json(&dir.path().join(format!("{label}.json")), &candidate);
        let path_text = path.to_str().unwrap();
        assert_eq!(
            CoordinatorConfig::load(path_text).err(),
            Some(HostError::InvalidConfig),
            "{label}"
        );
    }
}

#[test]
fn node_config_binds_every_tls_leaf_to_exact_enrollment_fingerprint() {
    let dir = temp_dir("node-leaf-binding");
    let pki_dir = temp_dir("node-leaf-pki");
    let pki = pki::generate(pki_dir.path());
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::set_permissions(
        &workspace,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let valid = stable_node_json(&pki, &workspace);
    let valid_path = write_json(&dir.path().join("valid.json"), &valid);
    let config = NodeConfig::load(valid_path.to_str().unwrap()).expect("valid node leaf binding");
    assert_eq!(config.node.get(), 1);

    // Independently substitute a valid Coordinator/other-role leaf at each
    // node TLS use: config fails closed with a fixed sanitized error before
    // any listener, registration or provider work.
    let wrong_role = pki.coord_a.cert.display().to_string();
    let mut etcd_wrong = valid.clone();
    etcd_wrong["etcd_endpoints"][0]["cert_file"] = json!(wrong_role);
    let mut lifecycle_wrong = valid.clone();
    lifecycle_wrong["lifecycle_server"]["cert_file"] = json!(wrong_role);
    let mut authority_wrong = valid.clone();
    authority_wrong["authority_cert_file"] = json!(wrong_role);
    for (label, value) in [
        ("etcd", etcd_wrong),
        ("lifecycle", lifecycle_wrong),
        ("authority", authority_wrong),
    ] {
        let path = write_json(&dir.path().join(format!("{label}.json")), &value);
        assert_eq!(
            NodeConfig::load(path.to_str().unwrap()).err(),
            Some(HostError::TlsConfig),
            "{label} wrong-role leaf must be refused"
        );
    }

    // Malformed and empty node certificate material is refused by the shared
    // actual-certificate parser.
    let malformed = write_private(
        &dir.path().join("malformed.pem"),
        b"-----BEGIN CERTIFICATE-----\nnot-der\n-----END CERTIFICATE-----\n",
    );
    let mut malformed_value = valid.clone();
    malformed_value["authority_cert_file"] = json!(malformed.display().to_string());
    let malformed_path = write_json(&dir.path().join("malformed.json"), &malformed_value);
    assert_eq!(
        NodeConfig::load(malformed_path.to_str().unwrap()).err(),
        Some(HostError::TlsConfig)
    );
    let empty = write_private(&dir.path().join("empty.pem"), b"");
    let mut empty_value = valid.clone();
    empty_value["etcd_endpoints"][0]["cert_file"] = json!(empty.display().to_string());
    let empty_path = write_json(&dir.path().join("empty.json"), &empty_value);
    assert_eq!(
        NodeConfig::load(empty_path.to_str().unwrap()).err(),
        Some(HostError::TlsConfig)
    );
}

#[test]
fn shutdown_settlement_requires_every_owner_counter_and_workspace_clean() {
    use crate::local::OwnerSnapshot;
    assert!(super::node::owner_physically_settled(
        &OwnerSnapshot::default()
    ));
    for field in [
        |s: &mut OwnerSnapshot| s.records = 1,
        |s: &mut OwnerSnapshot| s.queued = 1,
        |s: &mut OwnerSnapshot| s.unsettled_tasks = 1,
        |s: &mut OwnerSnapshot| s.pins = 1,
        |s: &mut OwnerSnapshot| s.predispatch_calls = 1,
        |s: &mut OwnerSnapshot| s.active_calls = 1,
        |s: &mut OwnerSnapshot| s.cleanup_pending = true,
    ] {
        let mut candidate = OwnerSnapshot::default();
        field(&mut candidate);
        assert!(
            !super::node::owner_physically_settled(&candidate),
            "unsettled owner snapshot must fail closed"
        );
    }
    let closed = OwnerSnapshot {
        admission_closed: true,
        ..OwnerSnapshot::default()
    };
    assert!(super::node::owner_physically_settled(&closed));
}

#[tokio::test]
async fn host_cycle_snapshot_frame_and_test_hooks_are_bounded() {
    use super::test_support::{
        BlockPoint, HostCycleSnapshot, HostTestHooks, active, block_if_configured, clear, install,
        record_authority_channel,
    };

    let hooks = HostTestHooks::new(None, None);
    let mut updates = hooks.subscribe();
    let snapshot = HostCycleSnapshot {
        cycles: 7,
        report_attempts: 3,
        records: 2,
        queued: 0,
        unsettled_tasks: 0,
        pins: 0,
        predispatch_calls: 0,
        active_calls: 0,
        tasks_started: 4,
        released: 1,
        peak_reader_slots: 1,
        peak_writer_slots: 1,
        peak_materialization_slots: 1,
        peak_memory_mib: 4096,
        peak_workspace_mib: 4096,
        reader_core_opens: 1,
        reader_qpub_reads: 8,
        reader_evidence_observations: 8,
        writer_core_opens: 1,
        writer_qpub_reads: 8,
        writer_evidence_observations: 8,
        authority_channels: 0,
        control_view_attempts: 11,
        control_view_completions: 10,
        control_connect_attempts: 9,
        control_physical_dials: 4,
        membership_attempts: 5,
        membership_completions: 4,
        reconcile_attempts: 3,
        reconcile_completions: 2,
    };
    hooks.publish(snapshot);
    updates.changed().await.expect("snapshot watch update");
    assert_eq!(*updates.borrow(), Some(snapshot));
    let frame = snapshot.to_frame();
    assert!(frame.starts_with("QVCYCLE\t"));
    assert_eq!(HostCycleSnapshot::parse_frame(&frame), Some(snapshot));
    assert_eq!(HostCycleSnapshot::parse_frame("QVCYCLE\t1"), None);
    assert_eq!(HostCycleSnapshot::parse_frame("not-a-frame"), None);

    let release_dir = temp_dir("hook-release");
    let release = release_dir.path().join("release");
    std::fs::write(&release, b"ready").unwrap();
    install(std::sync::Arc::new(HostTestHooks::new(
        Some(release),
        Some(release_dir.path().join("missing-unused")),
    )));
    assert!(active().is_some());
    block_if_configured(BlockPoint::Membership);
    record_authority_channel();
    assert_eq!(active().unwrap().authority_channels(), 1);
    assert_eq!(hooks.authority_channels(), 0);
    clear();
    assert!(active().is_none());
}
