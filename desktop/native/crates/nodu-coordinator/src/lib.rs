// SPDX-License-Identifier: MIT
//! Native cross-process coordinator for Nodu, DACIR, CLI, and MCP.
//!
//! Owns the single-instance IPC socket/pipe server, `hello` version handshake, toolkit cache and
//! switching leases, multi-window editor leases, halting OpenOCD debug exclusivity, non-halting
//! SWD/RTT multi-subscriber observation with orphan event replay, shared serial logs, DACIR
//! snapshot builds, and idempotent device operation journals.

#![warn(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::needless_pass_by_value,
    clippy::struct_excessive_bools
)]

mod config;
mod coordinator;
mod debug;
mod digest;
mod editors;
mod error;
mod gbk;
mod hardware_auth;
mod ipc;
mod legacy;
mod linked_build;
mod observe;
mod readiness;
mod serial;
mod sidecar;
mod toolkit;

pub use config::{CoordinatorConfig, DEFAULT_DEBUG_LEASE_TTL, DEFAULT_IDLE_TIMEOUT};
pub use coordinator::{Coordinator, CoordinatorHandle};
pub use digest::{CORE_DIGEST_FILES, core_digest, file_hash, sha256_hex, tree_hash};
pub use error::{CoordinatorError, RpcFailure};
pub use gbk::{Encoding, encode_text};
pub use ipc::{
    COORDINATOR_LOCK_FILE, UPDATE_MAINTENANCE_SENTINEL_FILE, endpoint_for_home, resolve_home_dir,
};
pub use readiness::{UpdateBlocker, UpdateReadiness, UpdateReadinessCounts};

/// Wire protocol version shared with `embedded-core/client.cjs` and `protocol.json`.
pub const PROTOCOL_VERSION: u32 = 2;

/// Native coordinator core version reported in `hello` responses.
pub const CORE_VERSION: &str = "2.0.0";

/// Decodes a Base64 coordinator configuration payload (`client.cjs` startup format) and serves
/// the single-instance coordinator until idle shutdown.
///
/// # Errors
///
/// Returns [`CoordinatorError`] if `config_base64` cannot be decoded, startup digests cannot be
/// read from `core_root` or configured paths, or binding the IPC socket fails.
pub fn run_from_base64(
    core_root: &std::path::Path,
    config_base64: &str,
) -> Result<(), CoordinatorError> {
    let config = CoordinatorConfig::from_base64(core_root, config_base64)?;
    Coordinator::serve(config)
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<Coordinator>();
    assert_send_sync::<CoordinatorHandle>();
    assert_send_sync::<CoordinatorConfig>();
    assert_send_sync::<CoordinatorError>();
    assert_send_sync::<RpcFailure>();
    assert_send_sync::<Encoding>();
    assert_send_sync::<UpdateBlocker>();
    assert_send_sync::<UpdateReadinessCounts>();
    assert_send_sync::<UpdateReadiness>();
};
