// SPDX-License-Identifier: MIT
//! Capability-scoped hardware operation classes and interactive approval policy traits.

use std::collections::{BTreeSet, btree_set};
use std::fmt;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Hardware risk and side-effect classification bound to every [`crate::ToolBus`] tool.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OperationClass {
    /// Side-effect-free inspection of project metadata, C ASTs, ELF symbols, or non-halting memory/RTT reads.
    ReadOnly,
    /// Host-side project compilation or unit-test execution (runs CMake/compiler/build hooks, never flashes hardware).
    Compile,
    /// Target hardware state mutation: Flash programming, MCU reset, RAM scalar write, or serial/RTT transmission.
    DeviceWrite,
    /// Exclusive halting debug control (breakpoints, single-stepping, CPU halt/resume).
    DebugHalt,
    /// Local toolchain or SDK pack installation, switching, and cache maintenance.
    ToolingMaintenance,
}

impl OperationClass {
    /// Stable lowercase identifier used in diagnostics and wire metadata.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Compile => "compile",
            Self::DeviceWrite => "device_write",
            Self::DebugHalt => "debug_halt",
            Self::ToolingMaintenance => "tooling_maintenance",
        }
    }

    /// Returns `true` only for [`OperationClass::ReadOnly`].
    #[must_use]
    pub const fn is_read_only(self) -> bool {
        matches!(self, Self::ReadOnly)
    }

    /// Returns `true` when the operation mutates or halts physical target hardware.
    #[must_use]
    pub const fn touches_target_state(self) -> bool {
        matches!(self, Self::DeviceWrite | Self::DebugHalt)
    }
}

impl fmt::Display for OperationClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Set of [`OperationClass`] capabilities granted to an MCP session or AI agent run.
///
/// Defaults to an empty (deny-all) capability set so unconfigured sessions fail closed.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
#[must_use]
pub struct CapabilitySet {
    allowed: BTreeSet<OperationClass>,
}

impl CapabilitySet {
    /// Creates an empty capability set that denies every [`OperationClass`].
    pub const fn new() -> Self {
        Self {
            allowed: BTreeSet::new(),
        }
    }

    /// Grants only [`OperationClass::ReadOnly`].
    pub fn read_only() -> Self {
        Self::from_classes([OperationClass::ReadOnly])
    }

    /// Default capability profile for `nodu mcp`: `{ReadOnly, Compile}` only.
    ///
    /// Hardware write, halting debug, and tooling maintenance tools are hidden and blocked.
    pub fn mcp_default() -> Self {
        Self::from_classes([OperationClass::ReadOnly, OperationClass::Compile])
    }

    /// Capability profile for `nodu mcp --allow-device-write`: `{ReadOnly, Compile, DeviceWrite}`.
    pub fn mcp_with_device_write() -> Self {
        Self::from_classes([
            OperationClass::ReadOnly,
            OperationClass::Compile,
            OperationClass::DeviceWrite,
        ])
    }

    /// Full desktop IDE capability profile covering all five [`OperationClass`] tiers.
    pub fn desktop_full() -> Self {
        Self::from_classes([
            OperationClass::ReadOnly,
            OperationClass::Compile,
            OperationClass::DeviceWrite,
            OperationClass::DebugHalt,
            OperationClass::ToolingMaintenance,
        ])
    }

    /// Builds a [`CapabilitySet`] from an iterator of [`OperationClass`] values.
    pub fn from_classes(classes: impl IntoIterator<Item = OperationClass>) -> Self {
        Self {
            allowed: classes.into_iter().collect(),
        }
    }

    /// Returns a copy with `class` added to the granted set.
    pub fn with_class(mut self, class: OperationClass) -> Self {
        self.allowed.insert(class);
        self
    }

    /// Returns a copy with `class` removed from the granted set.
    pub fn without_class(mut self, class: OperationClass) -> Self {
        self.allowed.remove(&class);
        self
    }

    /// Returns `true` if `class` is granted by this capability set.
    #[must_use]
    pub fn allows(&self, class: OperationClass) -> bool {
        self.allowed.contains(&class)
    }

    /// Returns the number of granted operation classes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.allowed.len()
    }

    /// Returns `true` when no operation classes are granted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.allowed.is_empty()
    }

    /// Iterates over granted [`OperationClass`] values in deterministic order.
    pub fn iter(&self) -> btree_set::Iter<'_, OperationClass> {
        self.allowed.iter()
    }
}

impl FromIterator<OperationClass> for CapabilitySet {
    fn from_iter<T: IntoIterator<Item = OperationClass>>(iter: T) -> Self {
        Self::from_classes(iter)
    }
}

impl Extend<OperationClass> for CapabilitySet {
    fn extend<T: IntoIterator<Item = OperationClass>>(&mut self, iter: T) {
        self.allowed.extend(iter);
    }
}

impl IntoIterator for CapabilitySet {
    type Item = OperationClass;
    type IntoIter = btree_set::IntoIter<OperationClass>;

    fn into_iter(self) -> Self::IntoIter {
        self.allowed.into_iter()
    }
}

impl<'a> IntoIterator for &'a CapabilitySet {
    type Item = &'a OperationClass;
    type IntoIter = btree_set::Iter<'a, OperationClass>;

    fn into_iter(self) -> Self::IntoIter {
        self.allowed.iter()
    }
}

/// Outcome returned by an [`ApprovalPolicy`] before a tool executes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
#[must_use]
pub enum ApprovalDecision {
    /// Tool execution may proceed immediately.
    Allowed,
    /// Tool execution is rejected by policy.
    Denied {
        /// Human- and model-readable explanation for why execution was blocked.
        reason: String,
    },
    /// Tool execution pauses until an interactive operator approves `request_id`.
    RequiresInteractiveApproval {
        /// Unique identifier for the pending approval prompt.
        request_id: String,
        /// Summary of the hardware action presented to the user.
        summary: String,
    },
}

/// Invocation facts inspected by an [`ApprovalPolicy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest<'a> {
    /// Canonical tool name requested by the caller.
    pub tool_name: &'a str,
    /// Hardware operation class bound to the tool.
    pub operation_class: OperationClass,
    /// Session capability set active for this call.
    pub capabilities: &'a CapabilitySet,
    /// Raw JSON arguments supplied to the tool.
    pub arguments: &'a serde_json::Value,
    /// Optional controlled project directory associated with the session.
    pub project_root: Option<&'a Path>,
}

/// Object-safe hardware authorization hook consulted on every [`crate::ToolBus::call_tool`] invocation.
pub trait ApprovalPolicy: Send + Sync + fmt::Debug {
    /// Evaluates whether `request` is allowed, denied, or gated behind interactive approval.
    fn evaluate(&self, request: &ApprovalRequest<'_>) -> ApprovalDecision;
}

/// Default stateless [`ApprovalPolicy`] backed by [`CapabilitySet`] and optional interactive gates.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StaticCapabilityPolicy {
    interactive_classes: CapabilitySet,
}

impl StaticCapabilityPolicy {
    /// Creates a policy that allows any operation permitted by the session's [`CapabilitySet`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            interactive_classes: CapabilitySet::new(),
        }
    }

    /// Creates a policy that demands interactive confirmation for operations in `interactive_classes`
    /// even when the session's [`CapabilitySet`] includes them.
    #[must_use]
    pub const fn requiring_interactive_approval(interactive_classes: CapabilitySet) -> Self {
        Self {
            interactive_classes,
        }
    }
}

impl ApprovalPolicy for StaticCapabilityPolicy {
    fn evaluate(&self, request: &ApprovalRequest<'_>) -> ApprovalDecision {
        if !request.capabilities.allows(request.operation_class) {
            return ApprovalDecision::Denied {
                reason: format!(
                    "session capability set does not grant `{}`",
                    request.operation_class
                ),
            };
        }
        if self.interactive_classes.allows(request.operation_class) {
            return ApprovalDecision::RequiresInteractiveApproval {
                request_id: format!("approval:{}:{}", request.operation_class, request.tool_name),
                summary: format!(
                    "confirm `{}` ({}) hardware operation",
                    request.tool_name, request.operation_class
                ),
            };
        }
        ApprovalDecision::Allowed
    }
}

const _: fn(&dyn ApprovalPolicy) = |_| {};
