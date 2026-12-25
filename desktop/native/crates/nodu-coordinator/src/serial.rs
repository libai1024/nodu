// SPDX-License-Identifier: MIT
//! Shared serial monitor state, 1 MiB ring cursor, ownership handover, and sharded JSONL logs.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::Serialize;
use serde_json::{Value, json};

use crate::digest::{atomic_write_json, create_private_dir_all, now_ms, uuid_v4};
use crate::error::RpcFailure;

const RING_BUFFER_BYTES: usize = 1_048_576;
const LOG_PART_MAX_BYTES: usize = 1_048_576;
const MAX_READ_BYTES: usize = 65_536;
const MAX_WRITE_BYTES: usize = 65_536;
const MAX_WRITE_BASE64_CHARS: usize = 90_000;
const ALLOWED_BAUDS: [u64; 8] = [
    9_600, 19_200, 38_400, 57_600, 115_200, 230_400, 460_800, 921_600,
];

/// Lifecycle state of the shared serial monitor (`service.cjs:258-261, 639-641, 679`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MonitorState {
    Open,
    Suspended,
    Lent,
    Disconnected,
    Closed,
    Error,
}

impl MonitorState {
    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Suspended => "suspended",
            Self::Lent => "lent",
            Self::Disconnected => "disconnected",
            Self::Closed => "closed",
            Self::Error => "error",
        }
    }

    #[must_use]
    pub(crate) fn from_wire(state: &str) -> Self {
        match state {
            "open" => Self::Open,
            "suspended" => Self::Suspended,
            "lent" => Self::Lent,
            "disconnected" => Self::Disconnected,
            "closed" => Self::Closed,
            _ => Self::Error,
        }
    }

    #[must_use]
    pub(crate) const fn is_idle_for_toolkit(self) -> bool {
        matches!(self, Self::Closed | Self::Disconnected)
    }

    #[must_use]
    pub(crate) const fn rotates_on_reopen(self) -> bool {
        matches!(self, Self::Disconnected | Self::Lent | Self::Suspended)
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SerialPart {
    pub(crate) file: String,
    pub(crate) bytes: usize,
}

/// Canonicalizes a serial port path if present on disk and normalizes macOS `/dev/tty.` to `/dev/cu.`
/// (`service.cjs:281` `portKey`).
#[must_use]
pub(crate) fn normalize_port_key(port: &str) -> String {
    let resolved = fs::canonicalize(port)
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .unwrap_or_else(|| port.to_owned());
    if let Some(rest) = resolved.strip_prefix("/dev/tty.") {
        format!("/dev/cu.{rest}")
    } else {
        resolved
    }
}

/// Validates requested port & baud rate for `openMonitor` (`service.cjs:634`).
pub(crate) fn validate_serial_open_args(args: &Value) -> Result<(String, u64), RpcFailure> {
    let Some(port) = args.get("port").and_then(Value::as_str) else {
        return Err(RpcFailure::new("badSerialConfig", "端口或波特率无效。"));
    };
    let Some(baud) = args.get("baud").and_then(Value::as_u64) else {
        return Err(RpcFailure::new("badSerialConfig", "端口或波特率无效。"));
    };
    if !ALLOWED_BAUDS.contains(&baud) {
        return Err(RpcFailure::new("badSerialConfig", "端口或波特率无效。"));
    }
    Ok((normalize_port_key(port), baud))
}

/// Validates `writeMonitor` Base64 payload (`service.cjs:646`).
pub(crate) fn validate_serial_write_data(args: &Value) -> Result<String, RpcFailure> {
    let Some(data) = args.get("data").and_then(Value::as_str) else {
        return Err(RpcFailure::new("badRequest", "发送字节无效或超过 64 KiB。"));
    };
    if data.is_empty() || data.len() > MAX_WRITE_BASE64_CHARS || !is_strict_base64(data) {
        return Err(RpcFailure::new("badRequest", "发送字节无效或超过 64 KiB。"));
    }
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(data) else {
        return Err(RpcFailure::new("badRequest", "发送字节无效或超过 64 KiB。"));
    };
    if decoded.is_empty() || decoded.len() > MAX_WRITE_BYTES {
        return Err(RpcFailure::new("badRequest", "发送字节无效或超过 64 KiB。"));
    }
    Ok(data.to_owned())
}

fn is_strict_base64(s: &str) -> bool {
    if !s.len().is_multiple_of(4) {
        return false;
    }
    let bytes = s.as_bytes();
    let pad_count = bytes
        .iter()
        .rev()
        .take(2)
        .take_while(|&&b| b == b'=')
        .count();
    let body_len = bytes.len() - pad_count;
    bytes[..body_len]
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// Active shared serial session managed by the coordinator.
#[derive(Debug)]
pub(crate) struct SerialMonitor {
    pub(crate) id: String,
    pub(crate) port: String,
    pub(crate) baud: u64,
    pub(crate) project_path: Option<PathBuf>,
    pub(crate) state: MonitorState,
    pub(crate) owner_id: Option<String>,
    pub(crate) subscribers: BTreeSet<String>,
    buffer: Vec<u8>,
    pub(crate) start_offset: usize,
    pub(crate) end_offset: usize,
    logged_bytes: usize,
    pub(crate) log_truncated: bool,
    parts: Vec<SerialPart>,
    last_logged_rx: usize,
    pub(crate) index_dirty: bool,
    log_limit_bytes: usize,
}

impl SerialMonitor {
    pub(crate) fn new(
        root: &Path,
        port: String,
        baud: u64,
        project_path: Option<PathBuf>,
        owner_id: String,
        log_limit_bytes: usize,
    ) -> Result<Self, RpcFailure> {
        create_private_dir_all(&root.join("serial")).map_err(RpcFailure::from)?;
        let mut subscribers = BTreeSet::new();
        subscribers.insert(owner_id.clone());
        Ok(Self {
            id: uuid_v4(),
            port,
            baud,
            project_path,
            state: MonitorState::Open,
            owner_id: Some(owner_id),
            subscribers,
            buffer: Vec::new(),
            start_offset: 0,
            end_offset: 0,
            logged_bytes: 0,
            log_truncated: false,
            parts: Vec::new(),
            last_logged_rx: 0,
            index_dirty: true,
            log_limit_bytes,
        })
    }

    /// Formats `monitorStatus` for `client_id` (`service.cjs:816` `serialStatus`).
    #[must_use]
    pub(crate) fn status_for(&self, client_id: &str) -> Value {
        if !self.subscribers.contains(client_id) {
            return Self::closed_status();
        }
        let mut obj = serde_json::Map::new();
        obj.insert(
            "open".to_owned(),
            Value::Bool(self.state == MonitorState::Open),
        );
        obj.insert(
            "state".to_owned(),
            Value::String(self.state.as_str().to_owned()),
        );
        if let Some(p) = &self.project_path {
            obj.insert(
                "path".to_owned(),
                Value::String(p.to_string_lossy().into_owned()),
            );
        }
        obj.insert("port".to_owned(), Value::String(self.port.clone()));
        obj.insert("baud".to_owned(), json!(self.baud));
        obj.insert("sessionId".to_owned(), Value::String(self.id.clone()));
        obj.insert("startOffset".to_owned(), json!(self.start_offset));
        obj.insert("endOffset".to_owned(), json!(self.end_offset));
        obj.insert(
            "canWrite".to_owned(),
            Value::Bool(self.owner_id.as_deref() == Some(client_id)),
        );
        obj.insert("logTruncated".to_owned(), Value::Bool(self.log_truncated));
        obj.insert("logLimitBytes".to_owned(), json!(self.log_limit_bytes));
        Value::Object(obj)
    }

    #[must_use]
    pub(crate) fn closed_status() -> Value {
        json!({
            "open": false,
            "state": "closed",
            "sessionId": Value::Null,
        })
    }

    /// Rotates to a fresh `sessionId` and resets cursors/buffers (`service.cjs:280` `rotateSerial`).
    pub(crate) fn rotate(&mut self, root: &Path) {
        self.flush_index(root);
        self.id = uuid_v4();
        self.start_offset = 0;
        self.end_offset = 0;
        self.buffer.clear();
        self.logged_bytes = 0;
        self.log_truncated = false;
        self.parts.clear();
        self.last_logged_rx = 0;
        self.index_dirty = true;
    }

    /// Appends incoming RX bytes to the 1 MiB sliding window and sharded JSONL log (`service.cjs:282-290`).
    pub(crate) fn receive_rx(&mut self, root: &Path, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let offset = self.end_offset;
        self.end_offset += bytes.len();
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() > RING_BUFFER_BYTES {
            let excess = self.buffer.len() - RING_BUFFER_BYTES;
            self.buffer.drain(..excess);
        }
        self.start_offset = self.end_offset - self.buffer.len();
        let encoded_b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        self.append_log(
            root,
            &json!({
                "direction": "rx",
                "offset": offset,
                "data": encoded_b64,
                "at": now_ms(),
            }),
            Some(offset + bytes.len()),
        );
    }

    /// Reads up to 64 KiB starting at `offset` (`service.cjs:644` `readSerial`).
    pub(crate) fn read_cursor(&self, client_id: &str, args: &Value) -> Result<Value, RpcFailure> {
        let req_session = args.get("sessionId").and_then(Value::as_str);
        if !self.subscribers.contains(client_id) || req_session != Some(self.id.as_str()) {
            return Err(RpcFailure::new("sessionChanged", "串口会话已变化。"));
        }
        let Some(offset_u64) = args.get("offset").and_then(Value::as_u64) else {
            return Err(RpcFailure::new("badCursor", "串口游标无效。"));
        };
        let Ok(offset) = usize::try_from(offset_u64) else {
            return Err(RpcFailure::new("badCursor", "串口游标无效。"));
        };
        if offset > self.end_offset {
            return Err(RpcFailure::new("badCursor", "串口游标无效。"));
        }
        let at = offset.max(self.start_offset);
        let rel_start = at - self.start_offset;
        let rel_end = (rel_start + MAX_READ_BYTES).min(self.buffer.len());
        let slice = &self.buffer[rel_start..rel_end];
        let encoded = base64::engine::general_purpose::STANDARD.encode(slice);
        Ok(json!({
            "sessionId": self.id,
            "data": encoded,
            "nextOffset": at + slice.len(),
            "gap": offset < self.start_offset,
            "status": self.status_for(client_id),
        }))
    }

    /// Appends a JSONL record to `<root>/serial/<id>-NNNN.jsonl` (`service.cjs:298-309`).
    pub(crate) fn append_log(&mut self, root: &Path, entry: &Value, rx_end: Option<usize>) {
        let Ok(mut encoded) = serde_json::to_string(entry) else {
            self.log_truncated = true;
            return;
        };
        encoded.push('\n');
        let length = encoded.len();
        self.index_dirty = true;
        if self.logged_bytes + length > self.log_limit_bytes {
            self.log_truncated = true;
            return;
        }
        let need_new_part = self
            .parts
            .last()
            .is_none_or(|p| p.bytes + length > LOG_PART_MAX_BYTES);
        if need_new_part {
            let part_name = format!("{}-{:04}.jsonl", self.id, self.parts.len());
            self.parts.push(SerialPart {
                file: part_name,
                bytes: 0,
            });
        }
        let Some(part) = self.parts.last_mut() else {
            return;
        };
        let part_path = root.join("serial").join(&part.file);
        let write_ok = (|| -> std::io::Result<()> {
            if let Some(parent) = part_path.parent() {
                fs::create_dir_all(parent)?;
            }
            #[cfg(unix)]
            let mut file = {
                use std::os::unix::fs::OpenOptionsExt as _;
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .mode(0o600)
                    .open(&part_path)?
            };
            #[cfg(not(unix))]
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&part_path)?;
            file.write_all(encoded.as_bytes())
        })();
        if write_ok.is_ok() {
            part.bytes += length;
            self.logged_bytes += length;
            if let Some(rx) = rx_end {
                self.last_logged_rx = rx;
            }
        } else {
            self.log_truncated = true;
        }
    }

    /// Atomically writes `<root>/serial/<id>.index.json` if dirty (`service.cjs:291-297`).
    pub(crate) fn flush_index(&mut self, root: &Path) {
        if !self.index_dirty {
            return;
        }
        let index_path = root.join("serial").join(format!("{}.index.json", self.id));
        let payload = json!({
            "schema": 1,
            "sessionId": self.id,
            "port": self.port,
            "baud": self.baud,
            "endOffset": self.end_offset,
            "lastLoggedRXOffset": self.last_logged_rx,
            "bytesLogged": self.logged_bytes,
            "limitBytes": self.log_limit_bytes,
            "truncated": self.log_truncated,
            "parts": self.parts,
            "state": self.state.as_str(),
        });
        if atomic_write_json(&index_path, &payload).is_ok() {
            self.index_dirty = false;
        } else {
            self.log_truncated = true;
        }
    }
}
