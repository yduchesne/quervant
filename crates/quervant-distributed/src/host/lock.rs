//! One locked persistent Search Node workspace root.

use std::fs::File;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, Mode, OFlags};

use super::config::{HostError, validate_private_directory};

const LOCK_FILE_NAME: &str = ".quervant-node.lock";
const MAX_RESIDUE_DEPTH: usize = 8;
const MAX_RESIDUE_ENTRIES: usize = 16_384;

/// Bounded residue observation. Counts are diagnostics, never an assertion of
/// ownership or a permission to delete instead of safe reconciliation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResidueReport {
    pub(crate) entries: usize,
    pub(crate) bytes: u64,
    pub(crate) bounded: bool,
}

/// Owned nonblocking exclusive lock over the node's persistent root.
pub(crate) struct NodeRootLock {
    root: PathBuf,
    lock_path: PathBuf,
    file: File,
    residue: ResidueReport,
}

impl NodeRootLock {
    /// Validate the existing private root and acquire its persistent lock.
    pub(crate) fn acquire(root: PathBuf) -> Result<Self, HostError> {
        validate_private_directory(&root)?;
        let lock_path = root.join(LOCK_FILE_NAME);
        let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = rustix::fs::open(&lock_path, flags, Mode::from(0o600u32))
            .map_err(|_| HostError::LockFailed)?;
        let file = File::from(fd);
        let opened = file.metadata().map_err(|_| HostError::LockFailed)?;
        validate_lock_metadata(&opened)?;
        match rustix::fs::flock(file.as_fd(), FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(error) if error == rustix::io::Errno::WOULDBLOCK => {
                return Err(HostError::LockBusy);
            }
            Err(_) => return Err(HostError::LockFailed),
        }
        let path_meta = std::fs::symlink_metadata(&lock_path).map_err(|_| HostError::LockFailed)?;
        validate_same_regular_inode(&opened, &path_meta)?;
        let residue = scan_residue(&root);
        Ok(Self {
            root,
            lock_path,
            file,
            residue,
        })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn residue(&self) -> ResidueReport {
        self.residue
    }

    /// Re-verify that the locked path still names the exact held inode before
    /// registration begins. Replacing or removing the lock file is refused; the
    /// root itself is never renamed, replaced or removed.
    pub(crate) fn verify_identity(&self) -> Result<(), HostError> {
        let held = self.file.metadata().map_err(|_| HostError::LockFailed)?;
        validate_lock_metadata(&held)?;
        let path_meta =
            std::fs::symlink_metadata(&self.lock_path).map_err(|_| HostError::UnsafeFile)?;
        validate_same_regular_inode(&held, &path_meta)
    }
}

fn validate_lock_metadata(metadata: &std::fs::Metadata) -> Result<(), HostError> {
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(HostError::UnsafeFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.nlink() != 1
            || metadata.permissions().mode() & 0o777 != 0o600
        {
            return Err(HostError::UnsafeFile);
        }
    }
    Ok(())
}

fn validate_same_regular_inode(
    held: &std::fs::Metadata,
    path_meta: &std::fs::Metadata,
) -> Result<(), HostError> {
    if path_meta.file_type().is_symlink() || !path_meta.file_type().is_file() {
        return Err(HostError::UnsafeFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if held.dev() != path_meta.dev() || held.ino() != path_meta.ino() {
            return Err(HostError::UnsafeFile);
        }
    }
    Ok(())
}

/// Bounded, symlink-safe accounting of existing owned/foreign residue under the
/// root. It never opens, deletes, renames or follows entries.
pub(crate) fn scan_residue(root: &Path) -> ResidueReport {
    let mut report = ResidueReport::default();
    scan_dir(root, 0, &mut report);
    report
}

fn scan_dir(dir: &Path, depth: usize, report: &mut ResidueReport) {
    if report.bounded || depth > MAX_RESIDUE_DEPTH {
        report.bounded = true;
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        report.bounded = true;
        return;
    };
    for entry in entries {
        if report.entries >= MAX_RESIDUE_ENTRIES {
            report.bounded = true;
            return;
        }
        let Ok(entry) = entry else {
            report.bounded = true;
            return;
        };
        let name = entry.file_name();
        if depth == 0 && name == LOCK_FILE_NAME {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            report.bounded = true;
            return;
        };
        report.entries = report.entries.saturating_add(1);
        if metadata.file_type().is_file() {
            report.bytes = report.bytes.saturating_add(metadata.len());
        } else if metadata.file_type().is_dir() {
            scan_dir(&path, depth + 1, report);
        }
    }
}
