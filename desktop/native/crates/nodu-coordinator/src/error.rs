// SPDX-License-Identifier: MIT
//! Error types for coordinator startup, configuration, encoding, and wire RPC failures.

use std::fmt;
use std::path::PathBuf;

use serde_json::Value;

/// Structured wire-level failure returned to IPC clients as `{ id, error, code, detail }`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct RpcFailure {
    code: String,
    message: String,
    detail: Option<Value>,
}

impl RpcFailure {
    /// Creates an RPC failure with the given protocol error `code` and user-facing `message`.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            detail: None,
        }
    }

    /// Creates an RPC failure carrying additional structured diagnostic `detail`.
    pub fn with_detail(code: impl Into<String>, message: impl Into<String>, detail: Value) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            detail: Some(detail),
        }
    }

    /// Creates an `"internal"` RPC failure matching plain `new Error(...)` throws in `service.cjs`.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("internal", message)
    }

    /// Stable machine-readable error code (e.g. `"versionMismatch"`, `"toolkitBusy"`).
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }

    /// Localized human-readable error message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Optional structured diagnostic payload attached to the failure.
    #[must_use]
    pub fn detail(&self) -> Option<&Value> {
        self.detail.as_ref()
    }
}

impl fmt::Display for RpcFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RpcFailure {}

/// Top-level error returned by public [`crate::Coordinator`] operations and utilities.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
#[must_use]
pub enum CoordinatorError {
    /// Base64 configuration payload passed to `--config` could not be decoded.
    #[error("invalid base64 coordinator configuration")]
    InvalidConfigBase64(#[source] base64::DecodeError),

    /// Decoded JSON configuration payload is malformed.
    #[error("invalid json coordinator configuration")]
    InvalidConfigJson(#[source] serde_json::Error),

    /// Neither `NODU_DACIR_HOME` nor user home directory could be determined.
    #[error("unable to determine coordinator home directory")]
    MissingHomeDirectory,

    /// Runtime resource tree contains a symbolic link (`service.cjs` `treeHash` check).
    #[error("运行资源不能为符号链接。")]
    ResourceSymlink {
        /// Offending symbolic link path.
        path: PathBuf,
    },

    /// Text input exceeds the 65,536 UTF-16 code unit bound (`encoding.cjs`).
    #[error("发送文本过大或无效。")]
    TextTooLarge,

    /// Wire encoding name is neither `"utf-8"` nor `"gbk"`.
    #[error("不支持的发送编码。")]
    UnsupportedEncoding {
        /// Requested encoding name.
        encoding: String,
    },

    /// Input contains a Unicode scalar value that cannot be represented in GBK.
    #[error("文本包含 GBK 无法表示的字符，请选择 UTF-8 或 HEX。")]
    UnrepresentableGbk {
        /// First unrepresentable character encountered.
        character: char,
    },

    /// Filesystem or network I/O error with static operation context.
    #[error("{context}: {source}")]
    Io {
        /// Short description of the failed operation.
        context: &'static str,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// JSON parse or serialization failure on an internal metadata file.
    #[error("{context}: {source}")]
    Json {
        /// Short description of the JSON document being processed.
        context: &'static str,
        /// Underlying `serde_json` error.
        #[source]
        source: serde_json::Error,
    },

    /// Coordinator startup was refused because an out-of-process application update holds an
    /// active `update-maintenance.json` sentinel in the coordinator home directory.
    #[error("serviceUpdating: coordinator home is locked for an in-progress application update")]
    ServiceUpdating,

    /// Wire-level protocol failure surfaced directly.
    #[error("{0}")]
    Rpc(#[from] RpcFailure),
}

impl CoordinatorError {
    pub(crate) fn io(context: &'static str, source: std::io::Error) -> Self {
        Self::Io { context, source }
    }

    pub(crate) fn json(context: &'static str, source: serde_json::Error) -> Self {
        Self::Json { context, source }
    }
}

#[doc(hidden)]
impl From<CoordinatorError> for RpcFailure {
    fn from(err: CoordinatorError) -> Self {
        match err {
            CoordinatorError::Rpc(rpc) => rpc,
            CoordinatorError::ServiceUpdating => Self::new("serviceUpdating", err.to_string()),
            other => Self::internal(other.to_string()),
        }
    }
}
