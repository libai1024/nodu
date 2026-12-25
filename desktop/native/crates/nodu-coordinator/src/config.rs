// SPDX-License-Identifier: MIT
//! Configuration model for launching a [`crate::Coordinator`] instance.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;

use crate::error::CoordinatorError;

/// Default idle timeout before the daemon exits when no clients or leases remain (`service.cjs:848`).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Default halting-debug heartbeat lease TTL (`service.cjs:167, 482`).
pub const DEFAULT_DEBUG_LEASE_TTL: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
struct WireConfigPayload {
    binary: PathBuf,
    toolkit: PathBuf,
    resources: PathBuf,
    #[serde(default)]
    fonts: Option<PathBuf>,
}

/// Startup configuration for a [`crate::Coordinator`] instance.
#[derive(Debug, Clone)]
#[must_use]
pub struct CoordinatorConfig {
    pub(crate) core_root: PathBuf,
    pub(crate) binary: PathBuf,
    pub(crate) toolkit: PathBuf,
    pub(crate) resources: PathBuf,
    pub(crate) fonts: Option<PathBuf>,
    pub(crate) home_dir: Option<PathBuf>,
    pub(crate) idle_timeout: Duration,
    pub(crate) debug_lease_ttl: Duration,
}

impl CoordinatorConfig {
    /// Creates a new configuration using the given `core_root` (`embedded-core` directory),
    /// sidecar `binary`, seed `toolkit`, and STM32 `resources` directory.
    pub fn new(
        core_root: impl Into<PathBuf>,
        binary: impl Into<PathBuf>,
        toolkit: impl Into<PathBuf>,
        resources: impl Into<PathBuf>,
    ) -> Self {
        Self {
            core_root: core_root.into(),
            binary: binary.into(),
            toolkit: toolkit.into(),
            resources: resources.into(),
            fonts: None,
            home_dir: None,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            debug_lease_ttl: DEFAULT_DEBUG_LEASE_TTL,
        }
    }

    /// Decodes the Base64-encoded JSON configuration payload produced by `client.cjs`.
    ///
    /// # Errors
    ///
    /// Returns [`CoordinatorError::InvalidConfigBase64`] if `config_base64` is not valid Base64,
    /// or [`CoordinatorError::InvalidConfigJson`] if required fields (`binary`, `toolkit`,
    /// `resources`) are missing or invalid.
    pub fn from_base64(core_root: &Path, config_base64: &str) -> Result<Self, CoordinatorError> {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(config_base64.trim())
            .map_err(CoordinatorError::InvalidConfigBase64)?;
        let wire: WireConfigPayload =
            serde_json::from_slice(&decoded).map_err(CoordinatorError::InvalidConfigJson)?;
        let mut cfg = Self::new(core_root, wire.binary, wire.toolkit, wire.resources);
        cfg.fonts = wire.fonts;
        Ok(cfg)
    }

    /// Overrides the bundled bitmap fonts source directory (defaults to `<resources>/../fonts`).
    pub fn with_fonts(mut self, fonts: impl Into<PathBuf>) -> Self {
        self.fonts = Some(fonts.into());
        self
    }

    /// Overrides the coordinator state directory (defaults to `NODU_DACIR_HOME` or `~/.nodu-dacir`).
    pub fn with_home_dir(mut self, home_dir: impl Into<PathBuf>) -> Self {
        self.home_dir = Some(home_dir.into());
        self
    }

    /// Overrides the idle auto-shutdown interval (defaults to [`DEFAULT_IDLE_TIMEOUT`]).
    pub fn with_idle_timeout(mut self, idle_timeout: Duration) -> Self {
        self.idle_timeout = idle_timeout;
        self
    }

    /// Overrides the halting-debug lease heartbeat TTL (defaults to [`DEFAULT_DEBUG_LEASE_TTL`]).
    pub fn with_debug_lease_ttl(mut self, ttl: Duration) -> Self {
        self.debug_lease_ttl = ttl;
        self
    }

    /// Path to the `embedded-core` directory used for `coreDigest` and `profiles.json`.
    #[must_use]
    pub fn core_root(&self) -> &Path {
        &self.core_root
    }

    /// Seed sidecar executable path.
    #[must_use]
    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// Seed STM32 toolkit root directory.
    #[must_use]
    pub fn toolkit(&self) -> &Path {
        &self.toolkit
    }

    /// Seed STM32 resources directory.
    #[must_use]
    pub fn resources(&self) -> &Path {
        &self.resources
    }
}
