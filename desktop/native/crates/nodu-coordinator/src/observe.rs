// SPDX-License-Identifier: MIT
//! Non-halting SWD observation & RTT subscription hub with bounded orphan event replay.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::error::RpcFailure;

const MAX_ORPHAN_EVENTS: usize = 400;
const ORPHAN_TTL: Duration = Duration::from_secs(10);

/// Distinguishes watch expression sampling sessions (`o-*`) from SEGGER RTT sessions (`r-*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObserverKind {
    Watch,
    Rtt,
}

/// Returns `true` if `method` belongs to `OBSERVE_METHODS` (`service.cjs:710`).
#[must_use]
pub(crate) fn is_observe_method(method: &str) -> bool {
    matches!(
        method,
        "listSymbols"
            | "readMemory"
            | "readSymbols"
            | "writeSymbol"
            | "readFramebuffer"
            | "observeOpen"
            | "observeUpdate"
            | "observeClose"
            | "observeStatus"
            | "rttOpen"
            | "rttWrite"
            | "rttClose"
            | "rttStatus"
    )
}

/// Returns `true` if `method` touches the live SWD probe (`PROBE_METHODS`, `service.cjs:711`).
#[must_use]
pub(crate) fn is_probe_method(method: &str) -> bool {
    matches!(
        method,
        "readMemory"
            | "readSymbols"
            | "writeSymbol"
            | "readFramebuffer"
            | "observeOpen"
            | "rttOpen"
    )
}

/// Tracked multi-subscriber observation or RTT session (`service.cjs:51, 720-737`).
#[derive(Debug, Clone)]
pub(crate) struct ObserverEntry {
    pub(crate) kind: ObserverKind,
    pub(crate) port: Option<String>,
    pub(crate) subscribers: BTreeSet<String>,
    pub(crate) pending_replay: bool,
}

/// Buffered sidecar event that arrived before its session registration reply was flushed (`service.cjs:53, 252`).
#[derive(Debug, Clone)]
pub(crate) struct OrphanEvent {
    pub(crate) arrived_at: Instant,
    pub(crate) session: String,
    pub(crate) event: String,
    pub(crate) data: Value,
}

/// Outbound event publication target list produced by [`ObserverHub`].
#[derive(Debug)]
pub(crate) struct TargetedEvent {
    pub(crate) event: String,
    pub(crate) data: Value,
    pub(crate) recipients: BTreeSet<String>,
}

/// Manages active `watch` and `rtt` sessions, subscriber sets, and orphan replay.
#[derive(Debug, Default)]
pub(crate) struct ObserverHub {
    sessions: HashMap<String, ObserverEntry>,
    orphans: VecDeque<OrphanEvent>,
}

impl ObserverHub {
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.sessions.len()
    }

    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Drains all sessions when the sidecar exits unexpectedly, returning synthetic closed events
    /// for each subscriber (`service.cjs:273`).
    pub(crate) fn drain_on_sidecar_lost(&mut self) -> Vec<TargetedEvent> {
        let mut out = Vec::with_capacity(self.sessions.len());
        for (session, entry) in self.sessions.drain() {
            let event_name = match entry.kind {
                ObserverKind::Rtt => "monitor.state",
                ObserverKind::Watch => "observe.state",
            };
            out.push(TargetedEvent {
                event: event_name.to_owned(),
                data: json!({
                    "session": session,
                    "sessionId": session,
                    "port": entry.port,
                    "state": "closed",
                    "reason": "原生服务已退出",
                }),
                recipients: entry.subscribers,
            });
        }
        out
    }

    /// Routes an incoming `observe.*` or RTT `monitor.*` sidecar event (`service.cjs:248-254`).
    pub(crate) fn route_sidecar_event(
        &mut self,
        event: &str,
        data: &Value,
    ) -> Option<TargetedEvent> {
        let session = data.get("session").and_then(Value::as_str);
        let mut publish_target = None;
        if let Some(sess_id) = session {
            let existing = self
                .sessions
                .get(sess_id)
                .map(|entry| (entry.pending_replay, entry.subscribers.clone()));
            if let Some((pending_replay, subscribers)) = existing {
                if pending_replay {
                    self.push_orphan(sess_id.to_owned(), event.to_owned(), data.clone());
                } else {
                    publish_target = Some(TargetedEvent {
                        event: event.to_owned(),
                        data: data.clone(),
                        recipients: subscribers,
                    });
                }
                let is_closed = data.get("state").and_then(Value::as_str) == Some("closed")
                    && (event == "observe.state" || event == "monitor.state");
                if is_closed && !pending_replay {
                    self.sessions.remove(sess_id);
                }
            } else {
                self.push_orphan(sess_id.to_owned(), event.to_owned(), data.clone());
            }
        }
        publish_target
    }

    fn push_orphan(&mut self, session: String, event: String, data: Value) {
        self.orphans.push_back(OrphanEvent {
            arrived_at: Instant::now(),
            session,
            event,
            data,
        });
        while self.orphans.len() > MAX_ORPHAN_EVENTS {
            self.orphans.pop_front();
        }
    }

    /// Registers `client_id` on `session` (`service.cjs:720-737`).
    /// Returns `(subscriber_count, needs_orphan_flush)`.
    pub(crate) fn register(
        &mut self,
        session: &str,
        kind: ObserverKind,
        port: Option<String>,
        client_id: &str,
    ) -> (usize, bool) {
        let mut newly_created = false;
        let entry = self.sessions.entry(session.to_owned()).or_insert_with(|| {
            newly_created = true;
            ObserverEntry {
                kind,
                port,
                subscribers: BTreeSet::new(),
                pending_replay: true,
            }
        });
        entry.subscribers.insert(client_id.to_owned());
        (entry.subscribers.len(), newly_created)
    }

    /// Replays buffered `< 10s` orphan events in FIFO order after the registration RPC reply
    /// has been written to the client socket (`service.cjs:724-733`).
    pub(crate) fn flush_pending_session(&mut self, session: &str) -> Vec<TargetedEvent> {
        let Some(subscribers) = self
            .sessions
            .get(session)
            .map(|entry| entry.subscribers.clone())
        else {
            return Vec::new();
        };
        let now = Instant::now();
        let mut replayed = Vec::new();
        let mut closed_seen = false;
        let mut remaining = VecDeque::with_capacity(self.orphans.len());
        while let Some(orphan) = self.orphans.pop_front() {
            if orphan.session != session {
                remaining.push_back(orphan);
                continue;
            }
            if now.duration_since(orphan.arrived_at) < ORPHAN_TTL {
                replayed.push(TargetedEvent {
                    event: orphan.event.clone(),
                    data: orphan.data.clone(),
                    recipients: subscribers.clone(),
                });
            }
            if orphan.data.get("state").and_then(Value::as_str) == Some("closed")
                && matches!(orphan.event.as_str(), "observe.state" | "monitor.state")
            {
                closed_seen = true;
            }
        }
        self.orphans = remaining;
        if closed_seen {
            self.sessions.remove(session);
        } else if let Some(entry) = self.sessions.get_mut(session) {
            entry.pending_replay = false;
        }
        replayed
    }

    /// Checks whether `client_id` is subscribed to `session`.
    #[must_use]
    pub(crate) fn is_subscribed(&self, session: &str, client_id: &str) -> bool {
        self.sessions
            .get(session)
            .is_some_and(|e| e.subscribers.contains(client_id))
    }

    /// Finds an RTT session to which `client_id` is subscribed (`service.cjs:738` `rttEntry`).
    #[must_use]
    pub(crate) fn find_rtt_session(
        &self,
        client_id: &str,
        requested: Option<&str>,
    ) -> Option<String> {
        self.sessions
            .iter()
            .find(|(id, entry)| {
                entry.kind == ObserverKind::Rtt
                    && requested.is_none_or(|req| id.as_str() == req)
                    && entry.subscribers.contains(client_id)
            })
            .map(|(id, _)| id.clone())
    }

    /// Filters raw `rttStatus` for `client_id`, masking unsubscribed active sessions with
    /// `busyElsewhere: true` (`service.cjs:739-755` `clientRttStatus`).
    #[must_use]
    pub(crate) fn filter_rtt_status(&self, client_id: &str, raw_status: Value) -> Value {
        let is_open = raw_status.get("open").and_then(Value::as_bool) == Some(true);
        let Some(session) = raw_status.get("session").and_then(Value::as_str) else {
            return raw_status;
        };
        if !is_open {
            return raw_status;
        }
        if self.is_subscribed(session, client_id) {
            return raw_status;
        }
        let port = raw_status
            .get("port")
            .and_then(Value::as_str)
            .unwrap_or("rtt:0");
        let channel = raw_status
            .get("channel")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let mut masked = serde_json::Map::new();
        masked.insert("open".to_owned(), Value::Bool(false));
        masked.insert("state".to_owned(), Value::String("closed".to_owned()));
        masked.insert("port".to_owned(), Value::String(port.to_owned()));
        masked.insert("channel".to_owned(), json!(channel));
        masked.insert("session".to_owned(), Value::Null);
        masked.insert("sessionId".to_owned(), Value::Null);
        if let Some(path) = raw_status.get("path") {
            masked.insert("path".to_owned(), path.clone());
        }
        masked.insert("busyElsewhere".to_owned(), Value::Bool(true));
        Value::Object(masked)
    }

    /// Checks multi-window watch `attach` and cross-channel RTT conflict rules (`service.cjs:783-793`).
    pub(crate) fn check_open_conflicts(
        &self,
        client_id: &str,
        method: &str,
        args: &Value,
    ) -> Result<(), RpcFailure> {
        if method == "observeOpen" {
            let attach = args.get("attach").and_then(Value::as_bool) == Some(true);
            let other_watch = self.sessions.values().any(|entry| {
                entry.kind == ObserverKind::Watch
                    && !entry.subscribers.is_empty()
                    && !entry.subscribers.contains(client_id)
            });
            if other_watch && !attach {
                return Err(RpcFailure::new(
                    "observeBusy",
                    "另一窗口正在实时观测这个开发板；可以加入它的观测（attach），或等它关闭。",
                ));
            }
        }
        let rtt_arg = args.get("rtt");
        let wants_rtt = method == "rttOpen"
            || (method == "observeOpen"
                && (rtt_arg.and_then(Value::as_bool) == Some(true)
                    || rtt_arg.is_some_and(Value::is_object)));
        if wants_rtt {
            let requested_channel = if method == "rttOpen" {
                args.get("channel").and_then(Value::as_i64).unwrap_or(0)
            } else {
                rtt_arg
                    .and_then(Value::as_object)
                    .and_then(|o| o.get("channel"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
            };
            if (0..16).contains(&requested_channel) {
                let target_port = format!("rtt:{requested_channel}");
                if let Some(conflict) = self.sessions.values().find(|entry| {
                    entry.kind == ObserverKind::Rtt
                        && entry.subscribers.iter().any(|peer| peer != client_id)
                        && entry.port.as_deref() != Some(target_port.as_str())
                }) {
                    let port_label = conflict.port.as_deref().unwrap_or("rtt:0");
                    return Err(RpcFailure::new(
                        "observeBusy",
                        format!("另一会话正在使用 {port_label}，请先关闭后再切换 RTT 通道。"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Prepares to close or unsubscribe `client_id` from an `observe` or `rtt` session (`service.cjs:766-780`).
    pub(crate) fn begin_close(
        &mut self,
        client_id: &str,
        is_rtt: bool,
        requested_session: Option<&str>,
    ) -> CloseDisposition {
        let found_session = if is_rtt {
            self.find_rtt_session(client_id, requested_session)
        } else {
            requested_session
                .filter(|s| self.is_subscribed(s, client_id))
                .map(ToOwned::to_owned)
        };
        let Some(session) = found_session else {
            return CloseDisposition::NotSubscribed;
        };
        let Some(entry) = self.sessions.get_mut(&session) else {
            return CloseDisposition::NotSubscribed;
        };
        if entry.subscribers.len() > 1 {
            entry.subscribers.remove(client_id);
            CloseDisposition::UnsubscribedShared { session }
        } else {
            // Keep last subscriber in `entry.subscribers` while the native RPC executes so
            // any closing event emitted by the sidecar still reaches them.
            CloseDisposition::CloseNative { session }
        }
    }

    /// Finalizes last-subscriber close after native `observeClose`/`rttClose` completes (`service.cjs:774-779`).
    pub(crate) fn finish_native_close(
        &mut self,
        session: &str,
        client_id: &str,
        native_reported_closed: bool,
    ) {
        let mut remove_entry = false;
        if let Some(entry) = self.sessions.get_mut(session) {
            entry.subscribers.remove(client_id);
            if native_reported_closed && entry.subscribers.is_empty() {
                remove_entry = true;
            }
        }
        if remove_entry {
            self.sessions.remove(session);
        }
    }

    /// Detaches `client_id` on socket disconnect and returns `Vec<(session, kind)>` where
    /// `client_id` was the sole remaining subscriber (`service.cjs:809-815`).
    pub(crate) fn detach_disconnected_client(
        &mut self,
        client_id: &str,
    ) -> Vec<(String, ObserverKind)> {
        let mut to_close = Vec::new();
        for (session, entry) in &mut self.sessions {
            if entry.subscribers.remove(client_id) && entry.subscribers.is_empty() {
                to_close.push((session.clone(), entry.kind));
            }
        }
        to_close
    }

    /// Removes an empty session after disconnect cleanup RPC completes (`service.cjs:813`).
    pub(crate) fn cleanup_empty_session(&mut self, session: &str) {
        if self
            .sessions
            .get(session)
            .is_some_and(|e| e.subscribers.is_empty())
        {
            self.sessions.remove(session);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CloseDisposition {
    NotSubscribed,
    UnsubscribedShared { session: String },
    CloseNative { session: String },
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn orphan_queue_caps_at_400_and_preserves_fifo_order(total in 1_usize..650) {
            let mut hub = ObserverHub::default();
            for seq in 0..total {
                let none = hub.route_sidecar_event(
                    "observe.data",
                    &json!({ "session": "o-prop", "seq": seq }),
                );
                prop_assert!(none.is_none());
            }
            let (_, created) = hub.register("o-prop", ObserverKind::Watch, None, "client-1");
            prop_assert!(created);
            let replayed = hub.flush_pending_session("o-prop");
            let expected_len = total.min(MAX_ORPHAN_EVENTS);
            prop_assert_eq!(replayed.len(), expected_len);
            let start_seq = total.saturating_sub(MAX_ORPHAN_EVENTS);
            for (idx, ev) in replayed.iter().enumerate() {
                let got_seq = ev.data["seq"].as_u64().expect("seq number");
                prop_assert_eq!(usize::try_from(got_seq).unwrap(), start_seq + idx);
            }
        }
    }
}
