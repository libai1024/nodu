// SPDX-License-Identifier: MIT
//! Native `nodu-embedded` child sidecar lifecycle, staging, JSONL RPC, and crash recovery.

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::digest::{SymlinkPolicy, copy_tree, file_hash, tree_hash, uuid_v4};
use crate::error::RpcFailure;
use crate::toolkit::ServiceIdentity;

const RPC_TIMEOUT: Duration = Duration::from_mins(15);
const CLOSE_GRACE: Duration = Duration::from_secs(3);

/// Callback interface invoked by [`SidecarSupervisor`] when non-RPC events arrive or the child exits.
pub(crate) trait SidecarEventSink: Send + Sync + 'static {
    fn on_sidecar_event(&self, event: &str, data: Value);
    fn on_sidecar_lost(&self);
}

struct RunningSidecar {
    generation: u64,
    stdin: Option<ChildStdin>,
    child: Arc<Mutex<Child>>,
}

struct SidecarState {
    staged_ready: bool,
    staged_binary: PathBuf,
    staged_resources: PathBuf,
    staged_fonts: PathBuf,
    next_generation: u64,
    next_rpc_id: u64,
    running: Option<RunningSidecar>,
    inflight: HashMap<u64, SyncSender<Result<Value, RpcFailure>>>,
}

/// Manages staging and stdio JSONL RPC communication with the `nodu-embedded` child process (`service.cjs:221-279`).
pub(crate) struct SidecarSupervisor {
    root: PathBuf,
    identity: ServiceIdentity,
    state: Mutex<SidecarState>,
}

impl std::fmt::Debug for SidecarSupervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SidecarSupervisor")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl SidecarSupervisor {
    pub(crate) fn new(
        root: PathBuf,
        identity: ServiceIdentity,
        seed_binary: PathBuf,
        seed_resources: PathBuf,
        fonts_source: PathBuf,
    ) -> Self {
        Self {
            root,
            identity,
            state: Mutex::new(SidecarState {
                staged_ready: false,
                staged_binary: seed_binary,
                staged_resources: seed_resources,
                staged_fonts: fonts_source,
                next_generation: 0,
                next_rpc_id: 0,
                running: None,
                inflight: HashMap::new(),
            }),
        }
    }

    #[must_use]
    pub(crate) fn has_inflight(&self) -> bool {
        !self
            .state
            .lock()
            .expect("sidecar lock poisoned")
            .inflight
            .is_empty()
    }

    /// Gracefully closes the active sidecar before switching or maintaining toolkits (`service.cjs:65-73`).
    pub(crate) fn close_for_toolkit(&self) {
        let taken = {
            let mut guard = self.state.lock().expect("sidecar lock poisoned");
            guard.next_generation += 1;
            guard.running.take()
        };
        let Some(mut proc) = taken else {
            return;
        };
        // Drop stdin so the child sees EOF on its request loop.
        drop(proc.stdin.take());

        let deadline = Instant::now() + CLOSE_GRACE;
        loop {
            let exited = proc
                .child
                .lock()
                .expect("sidecar child lock poisoned")
                .try_wait()
                .ok()
                .flatten()
                .is_some();
            if exited {
                return;
            }
            if Instant::now() >= deadline {
                let mut child = proc.child.lock().expect("sidecar child lock poisoned");
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Closes sidecar stdin during idle shutdown (`service.cjs:848`).
    pub(crate) fn shutdown_quietly(&self) {
        let mut guard = self.state.lock().expect("sidecar lock poisoned");
        guard.next_generation += 1;
        if let Some(mut running) = guard.running.take() {
            drop(running.stdin.take());
        }
    }

    /// Sends a JSONL RPC to the sidecar, spawning it on demand if not yet running (`service.cjs:221-279`).
    pub(crate) fn rpc<S: SidecarEventSink>(
        self: &Arc<Self>,
        toolkit_root: &Path,
        sink: &Arc<S>,
        method: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let (rpc_id, rx, generation_on_error) = {
            let mut guard = self.state.lock().expect("sidecar lock poisoned");
            self.ensure_staged_locked(&mut guard)?;
            self.ensure_spawned_locked(&mut guard, toolkit_root, sink)?;
            guard.next_rpc_id += 1;
            let id = guard.next_rpc_id;
            let line = serde_json::to_string(&json!({
                "id": id,
                "method": method,
                "args": args,
            }))
            .map_err(|e| RpcFailure::internal(e.to_string()))?;
            let (tx, rx) = mpsc::sync_channel(1);
            guard.inflight.insert(id, tx);
            let running = guard
                .running
                .as_mut()
                .expect("sidecar spawned in ensure_spawned_locked");
            let current_gen = running.generation;
            let write_res = if let Some(stdin) = running.stdin.as_mut() {
                stdin
                    .write_all(line.as_bytes())
                    .and_then(|()| stdin.write_all(b"\n"))
                    .and_then(|()| stdin.flush())
            } else {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "stdin closed"))
            };
            if write_res.is_err() {
                guard.inflight.remove(&id);
                (id, rx, Some(current_gen))
            } else {
                (id, rx, None)
            }
        };

        if let Some(failed_gen) = generation_on_error {
            self.handle_lost(failed_gen, sink.as_ref());
            return Err(RpcFailure::new(
                "outcomeUnknown",
                "原生服务退出；请查询操作记录，不能自动重试。",
            ));
        }

        match rx.recv_timeout(RPC_TIMEOUT) {
            Ok(outcome) => outcome,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.state
                    .lock()
                    .expect("sidecar lock poisoned")
                    .inflight
                    .remove(&rpc_id);
                Err(RpcFailure::new("outcomeUnknown", "原生操作等待超时。"))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RpcFailure::new(
                "outcomeUnknown",
                "原生服务退出；请查询操作记录，不能自动重试。",
            )),
        }
    }

    fn ensure_staged_locked(&self, state: &mut SidecarState) -> Result<(), RpcFailure> {
        if state.staged_ready {
            return Ok(());
        }
        let exe_name = if cfg!(windows) {
            "nodu-embedded.exe"
        } else {
            "nodu-embedded"
        };
        let target_binary = self
            .root
            .join("binaries")
            .join(&self.identity.binary)
            .join(exe_name);
        if let Some(parent) = target_binary.parent() {
            fs::create_dir_all(parent).map_err(|e| RpcFailure::internal(e.to_string()))?;
        }
        if !target_binary.exists() {
            let staging_bin = target_binary.with_file_name(format!("{exe_name}.{}.tmp", uuid_v4()));
            fs::copy(&state.staged_binary, &staging_bin)
                .map_err(|e| RpcFailure::internal(e.to_string()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = fs::set_permissions(&staging_bin, fs::Permissions::from_mode(0o755));
            }
            let _ = fs::rename(&staging_bin, &target_binary);
            let _ = fs::remove_file(&staging_bin);
        }
        let actual_bin_hash = file_hash(&target_binary).map_err(RpcFailure::from)?;
        if actual_bin_hash != self.identity.binary {
            return Err(RpcFailure::internal("共同原生程序摘要不匹配。"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&target_binary, fs::Permissions::from_mode(0o755))
                .map_err(|e| RpcFailure::internal(e.to_string()))?;
        }

        let target_resources = self.root.join("resources").join(&self.identity.resources);
        if !target_resources.exists() {
            let res_parent = self.root.join("resources");
            fs::create_dir_all(&res_parent).map_err(|e| RpcFailure::internal(e.to_string()))?;
            let staging_res =
                res_parent.join(format!("{}.{}.tmp", self.identity.resources, uuid_v4()));
            if let Err(err) =
                copy_tree(&state.staged_resources, &staging_res, SymlinkPolicy::Reject).and_then(
                    |()| {
                        fs::rename(&staging_res, &target_resources).map_err(|e| {
                            crate::error::CoordinatorError::io("rename staged resources", e)
                        })
                    },
                )
            {
                let _ = fs::remove_dir_all(&staging_res);
                if !target_resources.exists() {
                    return Err(RpcFailure::from(err));
                }
            }
        }
        let actual_res_hash = tree_hash(&target_resources).map_err(RpcFailure::from)?;
        if actual_res_hash != self.identity.resources {
            return Err(RpcFailure::internal("共同资源摘要不匹配。"));
        }

        if state.staged_fonts.join("fonts.json").exists() {
            let fonts_hash = tree_hash(&state.staged_fonts).map_err(RpcFailure::from)?;
            let target_fonts = self.root.join("fonts").join(&fonts_hash);
            if !target_fonts.exists() {
                let fonts_parent = self.root.join("fonts");
                fs::create_dir_all(&fonts_parent)
                    .map_err(|e| RpcFailure::internal(e.to_string()))?;
                let staging_fonts = fonts_parent.join(format!("{fonts_hash}.{}.tmp", uuid_v4()));
                if copy_tree(&state.staged_fonts, &staging_fonts, SymlinkPolicy::Reject)
                    .and_then(|()| {
                        fs::rename(&staging_fonts, &target_fonts).map_err(|e| {
                            crate::error::CoordinatorError::io("rename staged fonts", e)
                        })
                    })
                    .is_err()
                {
                    let _ = fs::remove_dir_all(&staging_fonts);
                }
            }
            state.staged_fonts = target_fonts;
        }

        state.staged_binary = target_binary;
        state.staged_resources = target_resources;
        state.staged_ready = true;
        Ok(())
    }

    fn ensure_spawned_locked<S: SidecarEventSink>(
        self: &Arc<Self>,
        state: &mut SidecarState,
        toolkit_root: &Path,
        sink: &Arc<S>,
    ) -> Result<(), RpcFailure> {
        if state.running.is_some() {
            return Ok(());
        }
        state.next_generation += 1;
        let generation = state.next_generation;
        let native_data_dir = self.root.join("native");

        let mut cmd = Command::new(&state.staged_binary);
        cmd.arg("--resources")
            .arg(&state.staged_resources)
            .arg("--toolkit")
            .arg(toolkit_root)
            .arg("--data-dir")
            .arg(&native_data_dir)
            .env("NODU_STM32_TOOLKIT", toolkit_root)
            .env("NODU_FONTS_DIR", &state.staged_fonts)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| RpcFailure::internal(format!("启动原生服务失败：{e}")))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child_arc = Arc::new(Mutex::new(child));

        if let Some(mut err_pipe) = stderr {
            thread::spawn(move || {
                let _ = io::copy(&mut err_pipe, &mut io::sink());
            });
        }

        if let Some(out_pipe) = stdout {
            let supervisor = Arc::clone(self);
            let sink_clone = Arc::clone(sink);
            let child_wait = Arc::clone(&child_arc);
            thread::spawn(move || {
                let reader = BufReader::new(out_pipe);
                for line in reader.lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    supervisor.handle_stdout_line(generation, &line, sink_clone.as_ref());
                }
                let _ = child_wait
                    .lock()
                    .expect("sidecar child lock poisoned")
                    .wait();
                supervisor.handle_lost(generation, sink_clone.as_ref());
            });
        }

        state.running = Some(RunningSidecar {
            generation,
            stdin,
            child: child_arc,
        });
        Ok(())
    }

    fn handle_stdout_line<S: SidecarEventSink>(&self, generation: u64, line: &str, sink: &S) {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if let Some(id) = msg.get("id").and_then(Value::as_u64) {
            let responder = {
                let mut guard = self.state.lock().expect("sidecar lock poisoned");
                if guard.running.as_ref().map(|r| r.generation) != Some(generation) {
                    return;
                }
                guard.inflight.remove(&id)
            };
            if let Some(tx) = responder {
                let outcome = parse_sidecar_reply(&msg);
                let _ = tx.send(outcome);
            }
            return;
        }

        let is_current = {
            let guard = self.state.lock().expect("sidecar lock poisoned");
            guard.running.as_ref().map(|r| r.generation) == Some(generation)
        };
        if !is_current {
            return;
        }
        if let Some(event) = msg.get("event").and_then(Value::as_str)
            && !event.is_empty()
        {
            let data = msg.get("data").cloned().unwrap_or(Value::Null);
            sink.on_sidecar_event(event, data);
        }
    }

    fn handle_lost<S: SidecarEventSink>(&self, generation: u64, sink: &S) {
        let drained_inflight = {
            let mut guard = self.state.lock().expect("sidecar lock poisoned");
            if guard.running.as_ref().map(|r| r.generation) != Some(generation) {
                return;
            }
            guard.running = None;
            std::mem::take(&mut guard.inflight)
        };
        for (_id, tx) in drained_inflight {
            let _ = tx.send(Err(RpcFailure::new(
                "outcomeUnknown",
                "原生服务退出；请查询操作记录，不能自动重试。",
            )));
        }
        sink.on_sidecar_lost();
    }
}

fn parse_sidecar_reply(msg: &Value) -> Result<Value, RpcFailure> {
    match msg.get("error") {
        None | Some(Value::Null | Value::Bool(false)) => {
            Ok(msg.get("result").cloned().unwrap_or(Value::Null))
        }
        Some(Value::String(s)) if s.is_empty() => {
            Ok(msg.get("result").cloned().unwrap_or(Value::Null))
        }
        Some(err_val) => {
            let message = err_val
                .as_str()
                .map_or_else(|| err_val.to_string(), ToOwned::to_owned);
            let code = msg
                .get("code")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .unwrap_or("internal");
            if let Some(detail) = msg.get("detail").filter(|d| !d.is_null()) {
                Err(RpcFailure::with_detail(code, message, detail.clone()))
            } else {
                Err(RpcFailure::new(code, message))
            }
        }
    }
}
