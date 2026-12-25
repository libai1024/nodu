// SPDX-License-Identifier: MIT
//! Structured error types and machine-readable error codes for `nodu-updater`.

use std::io;
use std::path::PathBuf;

/// Failure returned by release building, cryptographic verification, delta coding, staging, or atomic swap.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UpdateError {
    /// Invalid CLI flag, malformed SemVer/hex input, or inconsistent caller configuration.
    #[error("invalid argument: {message}")]
    InvalidArgument {
        /// Human-readable description of the invalid argument.
        message: String,
    },

    /// Detached Ed25519 signature failed verification or was malformed.
    #[error("invalid signature for {context}")]
    SignatureInvalid {
        /// Artifact or metadata payload whose signature check failed.
        context: String,
    },

    /// Target release version is older than or equal to the installed version under [`crate::VersionPolicy::UpgradeOnly`].
    #[error("downgrade or replay rejected: installed {current}, target {target}")]
    DowngradeRejected {
        /// Currently installed SemVer string.
        current: String,
        /// Target manifest SemVer string.
        target: String,
    },

    /// Manifest or index targets a different OS/architecture tuple than requested.
    #[error("platform mismatch: expected {expected}, got {actual}")]
    PlatformMismatch {
        /// Requested client platform identifier.
        expected: String,
        /// Platform identifier found in remote metadata.
        actual: String,
    },

    /// Target release requires a newer Electron/host runtime than currently installed.
    #[error("runtime version {current} is older than required {required}; full installer required")]
    RuntimeIncompatible {
        /// Current host runtime SemVer string.
        current: String,
        /// Minimum required host runtime SemVer string.
        required: String,
    },

    /// Relative path is absolute, contains `..`, targets a protected directory, or traverses an escaping symlink.
    #[error("unsafe or protected path '{path}': {reason}")]
    PathEscape {
        /// Offending path string.
        path: String,
        /// Security invariant that rejected the path.
        reason: String,
    },

    /// Decompressed file, delta target, or metadata payload exceeded hard safety bounds.
    #[error("size limit exceeded for {context}: {size} bytes > limit {max} bytes")]
    SizeLimitExceeded {
        /// Artifact or stream context exceeding the limit.
        context: String,
        /// Observed or declared byte size.
        size: u64,
        /// Maximum permitted byte size.
        max: u64,
    },

    /// SHA-256 digest of base file, downloaded artifact, or reconstructed target did not match.
    #[error("sha256 mismatch for {context}: expected {expected}, got {actual}")]
    DigestMismatch {
        /// File or payload context whose digest failed verification.
        context: String,
        /// Expected 64-character lowercase hex SHA-256 digest.
        expected: String,
        /// Computed 64-character lowercase hex SHA-256 digest.
        actual: String,
    },

    /// `NoduPatch v1` or `.pak` binary stream had invalid framing, corrupt compressed data, or out-of-bounds copy ranges.
    #[error("corrupt delta stream: {reason}")]
    DeltaCorrupt {
        /// Diagnostic description of the binary framing violation.
        reason: String,
    },

    /// HTTP feed transport or non-2xx status failure.
    #[error("network request failed for {url}: {source}")]
    Network {
        /// Target URL that failed.
        url: String,
        /// Underlying transport or HTTP status error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },

    /// JSON serialization or deserialization failure after signature verification.
    #[error("malformed json in {context}: {source}")]
    Json {
        /// Logical name or path of the JSON document.
        context: String,
        /// Underlying `serde_json` parse/format error.
        #[source]
        source: serde_json::Error,
    },

    /// Filesystem write/rename lacked permission (for example read-only `/Applications` or locked directory).
    #[error("permission denied accessing '{}': {source}", path.display())]
    PermissionDenied {
        /// Filesystem path that rejected access.
        path: PathBuf,
        /// Underlying OS permission error.
        #[source]
        source: io::Error,
    },

    /// General local filesystem I/O failure.
    #[error("i/o error during {context}: {source}")]
    Io {
        /// High-level operation context.
        context: String,
        /// Underlying OS I/O error.
        #[source]
        source: io::Error,
    },

    /// Waiting for parent PID exit, external lock file release, or `.nodu-update/apply.lock` timed out.
    #[error("timed out after {timeout_ms}ms waiting for {target}")]
    LockTimeout {
        /// Lock file path or process identifier being awaited.
        target: String,
        /// Timeout budget in milliseconds.
        timeout_ms: u64,
    },

    /// Atomic file swap or bundle signature check failed, and all previous files were restored cleanly.
    #[error("update swap failed and was rolled back cleanly: {reason}")]
    SwapRolledBack {
        /// Cause of the aborted swap before rollback restored the previous version.
        reason: String,
    },

    /// Atomic file swap failed and at least one reverse rollback operation also failed.
    #[error(
        "update swap failed ({swap_reason}) and rollback encountered errors ({rollback_reason})"
    )]
    RollbackFailed {
        /// Primary failure that triggered rollback.
        swap_reason: String,
        /// Error observed while restoring backed-up files.
        rollback_reason: String,
    },
}

impl UpdateError {
    /// Returns a stable, machine-readable snake_case error code suitable for JSON receipts and IPC responses.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidArgument { .. } => "invalid_argument",
            Self::SignatureInvalid { .. } => "signature_invalid",
            Self::DowngradeRejected { .. } => "downgrade_rejected",
            Self::PlatformMismatch { .. } => "platform_mismatch",
            Self::RuntimeIncompatible { .. } => "runtime_incompatible",
            Self::PathEscape { .. } => "path_escape",
            Self::SizeLimitExceeded { .. } => "size_limit_exceeded",
            Self::DigestMismatch { .. } => "digest_mismatch",
            Self::DeltaCorrupt { .. } => "delta_corrupt",
            Self::Network { .. } => "network_error",
            Self::Json { .. } => "json_invalid",
            Self::PermissionDenied { .. } => "permission_denied",
            Self::Io { .. } => "io_error",
            Self::LockTimeout { .. } => "lock_timeout",
            Self::SwapRolledBack { .. } => "swap_rolled_back",
            Self::RollbackFailed { .. } => "rollback_failed",
        }
    }

    /// Classifies an [`io::Error`] associated with `path`, mapping permission and read-only errors to [`Self::PermissionDenied`].
    pub(crate) fn from_io(
        context: impl Into<String>,
        path: impl Into<PathBuf>,
        err: io::Error,
    ) -> Self {
        if matches!(
            err.kind(),
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
        ) {
            Self::PermissionDenied {
                path: path.into(),
                source: err,
            }
        } else {
            Self::Io {
                context: context.into(),
                source: err,
            }
        }
    }
}

const _: () = {
    const fn assert_error_bounds<T: std::error::Error + Send + Sync + 'static>() {}
    assert_error_bounds::<UpdateError>();
};
