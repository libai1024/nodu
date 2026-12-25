// SPDX-License-Identifier: MIT
//! Side-effect-free update readiness introspection and busy-refusal formatting.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::RpcFailure;

/// Active condition preventing the coordinator or sidecar from draining for an out-of-process update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UpdateBlocker {
    /// An exclusive halting OpenOCD debug lease (`debugAcquire`) is active.
    DebugActive,
    /// A firmware flash, restore, reset, symbol write, serial/RTT transmit, or journaled device write is active.
    DeviceWriteActive,
    /// A non-write probe or device queue operation (such as `identify` or `readMemory`) is in flight.
    DeviceOperationActive,
    /// A project toolkit switch or exclusive `toolkitMaintenance` lease is active.
    ToolkitSwitching,
    /// A project build, configuration, or linked snapshot compilation is active.
    BuildActive,
    /// Another background sidecar RPC is currently in flight.
    SidecarBusy,
}

impl UpdateBlocker {
    /// Stable wire identifier serialized in `updateReadiness.blockers`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DebugActive => "debug_active",
            Self::DeviceWriteActive => "device_write_active",
            Self::DeviceOperationActive => "device_operation_active",
            Self::ToolkitSwitching => "toolkit_switching",
            Self::BuildActive => "build_active",
            Self::SidecarBusy => "sidecar_busy",
        }
    }

    #[must_use]
    const fn describe_zh(self) -> &'static str {
        match self {
            Self::DebugActive => "在线调试（停核）正在进行",
            Self::DeviceWriteActive => "固件烧写或设备写操作正在进行",
            Self::DeviceOperationActive => "设备识别或探针操作正在进行",
            Self::ToolkitSwitching => "工具包切换或维护正在进行",
            Self::BuildActive => "工程编译或配置正在进行",
            Self::SidecarBusy => "后台原生任务正在执行",
        }
    }
}

impl fmt::Display for UpdateBlocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Informational session and activity counts attached to [`UpdateReadiness`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateReadinessCounts {
    /// Number of active or in-flight device, serial-transmit, or journaled hardware operations.
    pub active_device_operations: usize,
    /// Number of IPC clients currently connected to the coordinator.
    pub connected_clients: usize,
    /// Number of active non-halting SWD watch or RTT observation sessions.
    pub observe_sessions: usize,
    /// Number of active shared serial monitor sessions.
    pub serial_sessions: usize,
    /// Number of unexpired project edit-protection leases (`reserveEditors`).
    pub editor_leases: usize,
}

/// Point-in-time, side-effect-free readiness snapshot returned by `updateReadiness`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct UpdateReadiness {
    ready: bool,
    busy: bool,
    blockers: Vec<UpdateBlocker>,
    active_debug: bool,
    active_device_operations: usize,
    connected_clients: usize,
    observe_sessions: usize,
    serial_sessions: usize,
    editor_leases: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    coordinator_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lock_path: Option<PathBuf>,
}

impl UpdateReadiness {
    /// Constructs a consistent [`UpdateReadiness`] snapshot from active `blockers` and `counts`.
    ///
    /// Deduplicates `blockers` while preserving order and derives `ready`, `busy`, and
    /// `active_debug` directly from `blockers` so contradictory states cannot be represented.
    pub fn from_blockers(blockers: Vec<UpdateBlocker>, counts: UpdateReadinessCounts) -> Self {
        let mut unique = Vec::with_capacity(blockers.len());
        for blocker in blockers {
            if !unique.contains(&blocker) {
                unique.push(blocker);
            }
        }
        let ready = unique.is_empty();
        let active_debug = unique.contains(&UpdateBlocker::DebugActive);
        Self {
            ready,
            busy: !ready,
            blockers: unique,
            active_debug,
            active_device_operations: counts.active_device_operations,
            connected_clients: counts.connected_clients,
            observe_sessions: counts.observe_sessions,
            serial_sessions: counts.serial_sessions,
            editor_leases: counts.editor_leases,
            coordinator_pid: None,
            lock_path: None,
        }
    }

    /// Attaches the owning coordinator process ID and exclusive `fs2` lifetime lock file path
    /// when this snapshot is produced by a running [`crate::Coordinator`] server.
    pub fn with_coordinator_identity(mut self, pid: u32, lock_path: PathBuf) -> Self {
        self.coordinator_pid = Some(pid);
        self.lock_path = Some(lock_path);
        self
    }

    /// Returns `true` when no [`UpdateBlocker`] is active and `shutdownIfIdle` can safely drain.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.ready
    }

    /// Returns `true` when at least one [`UpdateBlocker`] prevents draining (`!self.is_ready()`).
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        self.busy
    }

    /// Active reasons blocking an out-of-process binary or backend update.
    #[must_use]
    pub fn blockers(&self) -> &[UpdateBlocker] {
        &self.blockers
    }

    /// Whether an exclusive halting OpenOCD debug lease (`debugAcquire`) is currently active.
    #[must_use]
    pub const fn active_debug(&self) -> bool {
        self.active_debug
    }

    /// Number of active or in-flight device, serial-transmit, or journaled hardware operations.
    #[must_use]
    pub const fn active_device_operations(&self) -> usize {
        self.active_device_operations
    }

    /// Number of IPC clients currently connected to the coordinator.
    #[must_use]
    pub const fn connected_clients(&self) -> usize {
        self.connected_clients
    }

    /// Number of active non-halting SWD watch or RTT observation sessions.
    #[must_use]
    pub const fn observe_sessions(&self) -> usize {
        self.observe_sessions
    }

    /// Number of active shared serial monitor sessions.
    #[must_use]
    pub const fn serial_sessions(&self) -> usize {
        self.serial_sessions
    }

    /// Number of unexpired project edit-protection leases (`reserveEditors`).
    #[must_use]
    pub const fn editor_leases(&self) -> usize {
        self.editor_leases
    }

    /// Owning coordinator process ID when reported by a running [`crate::Coordinator`] server.
    #[must_use]
    pub const fn coordinator_pid(&self) -> Option<u32> {
        self.coordinator_pid
    }

    /// Exclusive `fs2` lifetime lock file path when reported by a running [`crate::Coordinator`] server.
    #[must_use]
    pub fn lock_path(&self) -> Option<&Path> {
        self.lock_path.as_deref()
    }

    /// Localized human-readable message explaining why `shutdownIfIdle` was refused.
    #[must_use]
    pub fn busy_message(&self) -> String {
        if self.blockers.is_empty() {
            return "协调服务当前空闲。".to_owned();
        }
        let reasons: Vec<&str> = self
            .blockers
            .iter()
            .copied()
            .map(UpdateBlocker::describe_zh)
            .collect();
        format!(
            "协调服务正忙（{}），请等待当前操作完成后再更新。",
            reasons.join("、")
        )
    }

    /// Structured diagnostic detail payload attached to `coordinatorBusy` RPC failures.
    #[must_use]
    pub fn to_busy_detail_value(&self) -> Value {
        let mut detail = json!({
            "accepted": false,
            "draining": false,
            "ready": self.ready,
            "busy": self.busy,
            "blockers": self.blockers,
            "activeDebug": self.active_debug,
            "activeDeviceOperations": self.active_device_operations,
            "connectedClients": self.connected_clients,
            "observeSessions": self.observe_sessions,
            "serialSessions": self.serial_sessions,
            "editorLeases": self.editor_leases,
        });
        if let Some(obj) = detail.as_object_mut() {
            if let Some(pid) = self.coordinator_pid {
                obj.insert("coordinatorPid".to_owned(), json!(pid));
            }
            if let Some(lock_path) = &self.lock_path {
                obj.insert("lockPath".to_owned(), json!(lock_path));
            }
        }
        detail
    }

    /// Builds the deterministic `coordinatorBusy` [`RpcFailure`] returned by `shutdownIfIdle` when `!self.is_ready()`.
    pub fn to_busy_failure(&self) -> RpcFailure {
        RpcFailure::with_detail(
            "coordinatorBusy",
            self.busy_message(),
            self.to_busy_detail_value(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_blockers_derives_consistent_flags_deduplicates_and_serializes_camel_case() {
        let idle = UpdateReadiness::from_blockers(
            Vec::new(),
            UpdateReadinessCounts {
                active_device_operations: 0,
                connected_clients: 2,
                observe_sessions: 1,
                serial_sessions: 1,
                editor_leases: 1,
            },
        );
        assert!(idle.is_ready());
        assert!(!idle.is_busy());
        assert!(!idle.active_debug());
        assert!(idle.blockers().is_empty());

        let idle_json = serde_json::to_value(&idle).expect("serialize idle readiness");
        assert_eq!(
            idle_json,
            json!({
                "ready": true,
                "busy": false,
                "blockers": [],
                "activeDebug": false,
                "activeDeviceOperations": 0,
                "connectedClients": 2,
                "observeSessions": 1,
                "serialSessions": 1,
                "editorLeases": 1,
            })
        );

        let busy = UpdateReadiness::from_blockers(
            vec![
                UpdateBlocker::DebugActive,
                UpdateBlocker::DeviceWriteActive,
                UpdateBlocker::DebugActive,
            ],
            UpdateReadinessCounts {
                active_device_operations: 1,
                connected_clients: 1,
                observe_sessions: 0,
                serial_sessions: 0,
                editor_leases: 0,
            },
        );
        assert!(!busy.is_ready());
        assert!(busy.is_busy());
        assert!(busy.active_debug());
        assert_eq!(
            busy.blockers(),
            &[UpdateBlocker::DebugActive, UpdateBlocker::DeviceWriteActive]
        );

        let failure = busy.to_busy_failure();
        assert_eq!(failure.code(), "coordinatorBusy");
        assert!(failure.message().contains("在线调试"));
        assert!(failure.message().contains("固件烧写"));
        let detail = failure.detail().expect("busy detail attached");
        assert_eq!(detail["accepted"], false);
        assert_eq!(detail["draining"], false);
        assert_eq!(detail["ready"], false);
        assert_eq!(detail["busy"], true);
        assert_eq!(
            detail["blockers"],
            json!(["debug_active", "device_write_active"])
        );

        let with_id = idle
            .clone()
            .with_coordinator_identity(4242, PathBuf::from("/tmp/nodu-home/coordinator.lock"));
        assert_eq!(with_id.coordinator_pid(), Some(4242));
        assert_eq!(
            with_id.lock_path(),
            Some(Path::new("/tmp/nodu-home/coordinator.lock"))
        );
        let with_id_json = serde_json::to_value(&with_id).expect("serialize coordinator readiness");
        assert_eq!(with_id_json["coordinatorPid"], 4242);
        assert_eq!(with_id_json["lockPath"], "/tmp/nodu-home/coordinator.lock");
    }
}
