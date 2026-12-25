// SPDX-License-Identifier: MIT
//! Deterministic in-memory [`TargetRegistry`] indexing validated STM32, GD32, and built-in K210 targets.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::builtin::{K210_ALIAS_ID, K210_TARGET_ID, kendryte_k210};
use crate::error::TargetError;
use crate::spec::{TargetFamily, TargetId, TargetSpec, Vendor};

/// Validated, deterministically ordered collection of [`TargetSpec`] definitions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetRegistry {
    targets: BTreeMap<TargetId, TargetSpec>,
}

impl TargetRegistry {
    /// Creates an empty [`TargetRegistry`] with no targets registered.
    #[must_use]
    pub fn new() -> Self {
        Self {
            targets: BTreeMap::new(),
        }
    }

    /// Creates a [`TargetRegistry`] pre-populated with built-in targets (`Kendryte K210`).
    #[must_use]
    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        let k210 = kendryte_k210();
        registry.targets.insert(k210.id().clone(), k210);
        registry
    }

    /// Loads and validates every `chips/*.json` file under `resources_dir` and registers the
    /// built-in `KendryteK210` target specification.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError`] if `resources_dir/chips` cannot be read, contains no `.json` definitions,
    /// any chip definition fails JSON or domain invariant validation, or duplicate target IDs occur.
    pub fn from_stm32_resources(resources_dir: &Path) -> Result<Self, TargetError> {
        let chips_dir = resources_dir.join("chips");
        let entries = fs::read_dir(&chips_dir).map_err(|source| TargetError::Io {
            path: chips_dir.clone(),
            source,
        })?;

        let mut files: Vec<PathBuf> = Vec::new();
        for entry_res in entries {
            let entry = entry_res.map_err(|source| TargetError::Io {
                path: chips_dir.clone(),
                source,
            })?;
            let path = entry.path();
            let is_hidden = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'));
            if !is_hidden
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            {
                files.push(path);
            }
        }
        files.sort();

        if files.is_empty() {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "chips",
                detail: format!("no chip JSON files found in `{}`", chips_dir.display()),
            });
        }

        let mut registry = Self::with_builtins();
        for file_path in files {
            let spec = TargetSpec::from_chip_json_file(&file_path)?;
            if let Some(stem) = file_path.file_stem().and_then(|s| s.to_str())
                && stem != spec.id().as_str()
            {
                return Err(TargetError::InvalidFieldValue {
                    target: Some(spec.id().to_string()),
                    field: "id",
                    detail: format!(
                        "chip filename stem `{stem}` does not match declared id `{}`",
                        spec.id()
                    ),
                });
            }
            registry.register(spec)?;
        }

        Ok(registry)
    }

    /// Inserts a validated [`TargetSpec`] into the registry, rejecting duplicate IDs.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::DuplicateTarget`] if a target with the same [`TargetId`] already exists.
    pub fn register(&mut self, spec: TargetSpec) -> Result<(), TargetError> {
        let id = spec.id().clone();
        if self.targets.contains_key(&id) {
            return Err(TargetError::DuplicateTarget { id });
        }
        self.targets.insert(id, spec);
        Ok(())
    }

    /// Returns the number of registered targets.
    #[must_use]
    pub fn len(&self) -> usize {
        self.targets.len()
    }

    /// Returns `true` if no targets are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    /// Looks up a target by its validated [`TargetId`].
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::UnknownTarget`] if `id` is not present.
    pub fn target(&self, id: &TargetId) -> Result<&TargetSpec, TargetError> {
        self.get_by_key(id.as_str())
    }

    /// Validates `id` and looks up the corresponding [`TargetSpec`].
    ///
    /// Accepts `"KendryteK210"` as an alias for the built-in `"K210"` target.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidTargetId`] if `id` is syntactically unsafe (such as path traversal),
    /// or [`TargetError::UnknownTarget`] if no matching target is registered.
    pub fn get(&self, id: &str) -> Result<&TargetSpec, TargetError> {
        let _validated = TargetId::try_new(id)?;
        self.get_by_key(id)
    }

    /// Returns `true` if `id` is a valid identifier present in the registry.
    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_ok()
    }

    /// Iterates over all registered [`TargetSpec`] entries in deterministic [`TargetId`] order.
    pub fn iter(&self) -> std::collections::btree_map::Values<'_, TargetId, TargetSpec> {
        self.targets.values()
    }

    /// Iterates over all registered [`TargetId`] keys in ascending lexicographical order.
    pub fn ids(&self) -> std::collections::btree_map::Keys<'_, TargetId, TargetSpec> {
        self.targets.keys()
    }

    /// Iterates over all targets belonging to `family`.
    pub fn by_family(&self, family: TargetFamily) -> impl Iterator<Item = &TargetSpec> {
        self.targets.values().filter(move |t| t.family() == family)
    }

    /// Iterates over all targets manufactured by `vendor`.
    pub fn by_vendor(&self, vendor: Vendor) -> impl Iterator<Item = &TargetSpec> {
        self.targets.values().filter(move |t| t.vendor() == vendor)
    }

    fn get_by_key(&self, key: &str) -> Result<&TargetSpec, TargetError> {
        if let Some(spec) = self.targets.get(key) {
            return Ok(spec);
        }
        if key == K210_ALIAS_ID
            && let Some(spec) = self.targets.get(K210_TARGET_ID)
        {
            return Ok(spec);
        }
        Err(TargetError::UnknownTarget {
            id: key.to_string(),
        })
    }
}

impl<'a> IntoIterator for &'a TargetRegistry {
    type Item = &'a TargetSpec;
    type IntoIter = std::collections::btree_map::Values<'a, TargetId, TargetSpec>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for TargetRegistry {
    type Item = TargetSpec;
    type IntoIter = std::collections::btree_map::IntoValues<TargetId, TargetSpec>;

    fn into_iter(self) -> Self::IntoIter {
        self.targets.into_values()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<TargetRegistry>();
};
