// SPDX-License-Identifier: MIT
//! Multi-window editor presence tracking and save-protection leases (`service.cjs:368-382, 548-574`).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::digest::now_ms;
use crate::error::RpcFailure;

const EDITOR_FRESHNESS_MS: u64 = 5_000;
const MAX_EDIT_LEASE_MS: u64 = 10_000;
const MAX_DIRTY_ENTRIES: usize = 4_096;

/// Live editor window presence reported via `editorPulse`.
#[derive(Debug, Clone)]
pub(crate) struct EditorPresence {
    pub(crate) path: PathBuf,
    pub(crate) app: String,
    pub(crate) dirty: Vec<String>,
    pub(crate) client_id: Option<String>,
    pub(crate) generation: u64,
    pub(crate) owner: String,
    pub(crate) seen_ms: u64,
    pub(crate) closed: bool,
    pub(crate) ack_lease_id: Option<String>,
}

/// Short-lived exclusive configuration save lease created via `reserveEditors`.
#[derive(Debug, Clone)]
pub(crate) struct EditorLease {
    pub(crate) id: String,
    pub(crate) owner: String,
    pub(crate) expires_at_ms: u64,
}

/// Registry of active editor windows and project edit protection leases.
#[derive(Debug, Default)]
pub(crate) struct EditorRegistry {
    presences: HashMap<String, EditorPresence>,
    leases: HashMap<PathBuf, EditorLease>,
}

impl EditorRegistry {
    /// Returns `true` if any project currently holds an unexpired edit protection lease.
    #[must_use]
    pub(crate) fn has_any_active_lease(&self, now: u64) -> bool {
        self.leases.values().any(|l| l.expires_at_ms > now)
    }

    /// Counts how many projects currently hold an unexpired edit protection lease.
    #[must_use]
    pub(crate) fn active_lease_count(&self, now: u64) -> usize {
        self.leases
            .values()
            .filter(|l| l.expires_at_ms > now)
            .count()
    }

    /// Returns the active edit lease for `project` if present and unexpired.
    #[must_use]
    pub(crate) fn active_lease(&self, project: &Path, now: u64) -> Option<&EditorLease> {
        self.leases.get(project).filter(|l| l.expires_at_ms > now)
    }

    /// Selects the freshest clean desktop editor belonging to `peer_ids` for `linkOpen` (`service.cjs:499`).
    #[must_use]
    pub(crate) fn best_peer_editor_client_id(
        &self,
        peer_ids: &BTreeSet<String>,
        project: &Path,
        now: u64,
    ) -> Option<String> {
        let mut candidates: Vec<&EditorPresence> = self
            .presences
            .values()
            .filter(|e| {
                peer_ids.contains(&e.owner)
                    && !e.closed
                    && now.saturating_sub(e.seen_ms) < EDITOR_FRESHNESS_MS
            })
            .collect();
        candidates.sort_by(|a, b| {
            let a_match = u8::from(a.path == project);
            let b_match = u8::from(b.path == project);
            b_match
                .cmp(&a_match)
                .then_with(|| b.seen_ms.cmp(&a.seen_ms))
        });
        candidates.first().and_then(|e| e.client_id.clone())
    }

    /// Returns `true` if any open fresh editor exists for `owner_id` (`service.cjs:502` `peerReady`).
    #[must_use]
    pub(crate) fn has_fresh_editor_for_owner(&self, owner_id: &str, now: u64) -> bool {
        self.presences.values().any(|e| {
            e.owner == owner_id && !e.closed && now.saturating_sub(e.seen_ms) < EDITOR_FRESHNESS_MS
        })
    }

    /// Verifies that at least one editor is open for `project`, all are fresh (< 5s), and none are dirty
    /// (`service.cjs:368-371` `checkEditors`).
    pub(crate) fn check_editors(&self, project: &Path) -> Result<(), RpcFailure> {
        let now = now_ms();
        let matching: Vec<&EditorPresence> = self
            .presences
            .values()
            .filter(|e| e.path == project)
            .collect();
        let invalid = matching.is_empty()
            || matching.iter().any(|e| {
                now.saturating_sub(e.seen_ms) > EDITOR_FRESHNESS_MS || !e.dirty.is_empty()
            });
        if invalid {
            let detail_editors: Vec<Value> = matching
                .iter()
                .map(|e| {
                    json!({
                        "app": e.app,
                        "clientId": e.client_id,
                        "generation": e.generation,
                        "ageMs": now.saturating_sub(e.seen_ms),
                        "dirty": e.dirty,
                        "closed": e.closed,
                    })
                })
                .collect();
            return Err(RpcFailure::with_detail(
                "editorDirty",
                "请让两端工程编辑器保持打开并保存全部修改。",
                json!({ "editors": detail_editors }),
            ));
        }
        Ok(())
    }

    /// Handles `reserveEditors` (`service.cjs:548-554`).
    pub(crate) fn reserve_editors(
        &mut self,
        client_id: &str,
        project: PathBuf,
        args: &Value,
        project_busy: bool,
    ) -> Result<Value, RpcFailure> {
        if project_busy {
            return Err(RpcFailure::new(
                "editorBusy",
                "工程正在构建或调试，请稍后保存配置。",
            ));
        }
        let now = now_ms();
        let requested_id = args.get("leaseId").and_then(Value::as_str);
        if let Some(prev) = self.leases.get(&project)
            && prev.expires_at_ms > now
            && Some(prev.id.as_str()) != requested_id
        {
            return Err(RpcFailure::new("editorBusy", "另一会话正在保护工程编辑。"));
        }
        let Some(lease_id) = requested_id else {
            return Err(RpcFailure::new("badLease", "编辑租约无效。"));
        };
        let Some(expires_at) = args.get("expiresAt").and_then(Value::as_u64) else {
            return Err(RpcFailure::new("badLease", "编辑租约无效。"));
        };
        if expires_at <= now || expires_at > now.saturating_add(MAX_EDIT_LEASE_MS) {
            return Err(RpcFailure::new("badLease", "编辑租约无效。"));
        }
        self.leases.insert(
            project,
            EditorLease {
                id: lease_id.to_owned(),
                owner: client_id.to_owned(),
                expires_at_ms: expires_at,
            },
        );
        Ok(json!({ "reserved": true }))
    }

    /// Handles `releaseEditors` (`service.cjs:555`).
    pub(crate) fn release_editors(
        &mut self,
        client_id: &str,
        project: &Path,
        args: &Value,
    ) -> Value {
        let req_lease_id = args.get("leaseId").and_then(Value::as_str);
        let matches = self.leases.get(project).is_some_and(|lease| {
            Some(lease.id.as_str()) == req_lease_id && lease.owner == client_id
        });
        if matches {
            self.leases.remove(project);
            self.presences
                .retain(|_, e| !(e.path == project && e.closed && e.dirty.is_empty()));
        }
        json!({ "released": true })
    }

    /// Handles `editorProtection` and `assertEditorLease` (`service.cjs:556-561`).
    pub(crate) fn editor_protection(
        &self,
        project: &Path,
        args: &Value,
        require_ready: bool,
    ) -> Result<Value, RpcFailure> {
        let now = now_ms();
        let req_lease_id = args.get("leaseId").and_then(Value::as_str);
        let matching: Vec<&EditorPresence> = self
            .presences
            .values()
            .filter(|e| e.path == project)
            .collect();
        let ready = self.leases.get(project).is_some_and(|lease| {
            Some(lease.id.as_str()) == req_lease_id
                && lease.expires_at_ms > now
                && !matching.is_empty()
                && matching.iter().all(|e| {
                    e.dirty.is_empty()
                        && e.ack_lease_id.as_deref() == Some(lease.id.as_str())
                        && now.saturating_sub(e.seen_ms) < EDITOR_FRESHNESS_MS
                })
        });
        if require_ready && !ready {
            return Err(RpcFailure::new(
                "editorLeaseExpired",
                "共同编辑保护未确认或已失效。",
            ));
        }
        let dirty = matching.iter().any(|e| !e.dirty.is_empty());
        let unknown = matching
            .iter()
            .any(|e| now.saturating_sub(e.seen_ms) >= EDITOR_FRESHNESS_MS);
        let editors_json: Vec<Value> = matching
            .iter()
            .map(|e| {
                json!({
                    "app": e.app,
                    "clientId": e.client_id,
                    "ageMs": now.saturating_sub(e.seen_ms),
                    "dirty": e.dirty,
                    "closed": e.closed,
                })
            })
            .collect();
        Ok(json!({
            "ready": ready,
            "registered": matching.len(),
            "dirty": dirty,
            "unknown": unknown,
            "editors": editors_json,
        }))
    }

    /// Handles `editorClose` (`service.cjs:562-569`).
    pub(crate) fn editor_close(&mut self, client_id: &str, project: &Path, args: &Value) -> Value {
        let sub_id = args
            .get("clientId")
            .and_then(Value::as_str)
            .unwrap_or(client_id);
        let key = format!("{}::{sub_id}", project.display());
        let req_gen = args.get("generation").and_then(Value::as_u64);
        let now = now_ms();
        let active_lease = self
            .leases
            .get(project)
            .is_some_and(|l| l.expires_at_ms > now);
        if let Some(editor) = self.presences.get_mut(&key)
            && editor.owner == client_id
            && Some(editor.generation) == req_gen
        {
            let mut merged = BTreeSet::new();
            for d in &editor.dirty {
                merged.insert(d.clone());
            }
            if let Some(arr) = args.get("dirty").and_then(Value::as_array) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        merged.insert(s.to_owned());
                    }
                }
            } else {
                merged.insert("*".to_owned());
            }
            editor.dirty = merged.into_iter().collect();
            if editor.dirty.is_empty() && !active_lease {
                self.presences.remove(&key);
            } else {
                editor.closed = true;
                if !editor.dirty.is_empty() {
                    editor.seen_ms = 0;
                }
            }
        }
        json!({ "closed": true })
    }

    /// Handles `editorPulse` (`service.cjs:570-574`).
    pub(crate) fn editor_pulse(
        &mut self,
        client_id: &str,
        client_app: &str,
        project: PathBuf,
        args: &Value,
        has_build_reservation: bool,
    ) -> Result<Value, RpcFailure> {
        let Some(dirty_arr) = args.get("dirty").and_then(Value::as_array) else {
            return Err(RpcFailure::new("badRequest", "草稿状态无效。"));
        };
        if dirty_arr.len() > MAX_DIRTY_ENTRIES {
            return Err(RpcFailure::new("badRequest", "草稿状态无效。"));
        }
        let dirty: Vec<String> = dirty_arr
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), ToOwned::to_owned))
            .collect();
        let editor_client_id = args
            .get("clientId")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let key = format!(
            "{}::{}",
            project.display(),
            editor_client_id.as_deref().unwrap_or(client_id)
        );
        let generation = args.get("generation").and_then(Value::as_u64).unwrap_or(0);
        if let Some(prev) = self.presences.get(&key)
            && generation < prev.generation
        {
            return Err(RpcFailure::new("staleEditor", "编辑器状态已过期。"));
        }
        let now = now_ms();
        let active = self.leases.get(&project).filter(|l| l.expires_at_ms > now);
        let ready_flag = args.get("ready").and_then(Value::as_bool) == Some(true);
        let req_lease_id = args.get("leaseId").and_then(Value::as_str);
        let ack_lease_id = active.and_then(|lease| {
            if ready_flag && req_lease_id == Some(lease.id.as_str()) && dirty.is_empty() {
                Some(lease.id.clone())
            } else {
                None
            }
        });
        let resp = json!({
            "reserved": has_build_reservation,
            "requestedLeaseId": active.map(|l| l.id.clone()),
            "expiresAt": active.map(|l| l.expires_at_ms),
        });
        self.presences.insert(
            key,
            EditorPresence {
                path: project,
                app: client_app.to_owned(),
                dirty,
                client_id: editor_client_id,
                generation,
                owner: client_id.to_owned(),
                seen_ms: now,
                closed: false,
                ack_lease_id,
            },
        );
        Ok(resp)
    }

    /// Cleans up or marks stale editor presences when `client_id` disconnects (`service.cjs:842`).
    pub(crate) fn on_client_disconnect(&mut self, client_id: &str) {
        self.presences.retain(|_, editor| {
            if editor.owner != client_id {
                return true;
            }
            if editor.dirty.is_empty() {
                false
            } else {
                editor.seen_ms = 0;
                true
            }
        });
    }
}
