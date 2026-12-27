# Porting Notes: `embedded-core` (`service.cjs` & companions) -> `nodu-coordinator`

This document records the 1:1 behavioral port of the Node.js cross-process coordinator (`desktop/scope-extension/resources/embedded-core/{service.cjs,client.cjs,hardware.cjs,encoding.cjs,legacy.cjs}`) into idiomatic, `#![forbid(unsafe_code)]` Rust in `crates/nodu-coordinator`, following the `rust-port` and `rust-best-practices` guidelines.

## 1. Module & API Mapping

| Original JavaScript Source | Original Symbol / Area | Rust Module & Equivalent |
|---|---|---|
| `client.cjs:10`, `protocol.json` | `PROTOCOL` (`2`), `coreVersion` | `lib.rs`: `PROTOCOL_VERSION` (`2`), `CORE_VERSION` (`"2.0.0"`) |
| `client.cjs:11` | `coreDigest(root)` | `digest::core_digest(core_root: &Path)` |
| `client.cjs:12-13` | `home()`, `endpoint()` | `ipc::resolve_home_dir()`, `ipc::endpoint_for_home(home: &Path)` |
| `service.cjs:11-21` | Base64 argv config, `root`, `settings.json` (`serialLogLimitBytes`) | `config::CoordinatorConfig`, `lib::run_from_base64(core_root, config_base64)` |
| `service.cjs:15-17` | `fileHash`, `treeHash`, `serviceIdentity` | `digest::{file_hash, tree_hash}`, `toolkit::ServiceIdentity` |
| `service.cjs:28-44` | `sharedToolkit()`, stamp cache & staging copy | `toolkit::ToolkitRuntime::ensure_shared_toolkit(...)` |
| `service.cjs:45-47` | `failure(code, message, detail)`, `atomic`, `read` | `error::{CoordinatorError, RpcFailure}`, `digest::{atomic_write_json, read_json}` |
| `service.cjs:60-73` | `toolkitIdle()`, `closeNativeForToolkit()` | `coordinator::CoordinatorInner::{is_toolkit_idle, close_native_for_toolkit}` |
| `service.cjs:74-125` | `validateSelectedToolkit`, `ensureProjectToolkit`, `toolkitMaintenance` | `toolkit::ToolkitManifest::prepare`, `coordinator::CoordinatorInner::ensure_project_toolkit` |
| `service.cjs:127-219` | `freeDebugPort`, `stopDebug`, `acquireDebug`, `debugHeartbeat`, `debugRelease` | `debug::{allocate_port_pair, resolve_openocd_target, DebugLease}` & `coordinator` debug handlers |
| `service.cjs:220-279` | `publish`, `native()`, `rpc()`, sidecar stdout router, `lost()` | `sidecar::SidecarHandle` & `coordinator::CoordinatorInner::{ensure_native, rpc, handle_sidecar_line, handle_sidecar_lost}` |
| `service.cjs:280-310, 633-651, 816-817` | `rotateSerial`, `portKey`, `receive`, `flushSerialIndex`, `logSerial`, `openMonitor`, `readSerial`, `writeMonitor`, `takeMonitorControl`, `resumeMonitor`, `closeMonitor` | `serial::{SerialMonitor, MonitorState, normalize_port_key}` |
| `service.cjs:312-448, 489-547, 589-600` | `canonicalJSON`, `canonicalInput`, `refuseLinkedPreparation`, `inputs`, `buildStale`, `build` (linked snapshot), `linkInbox`, `linkOpen`, `linkAcknowledge`, `linkResult` | `linked_build::{canonical_input, refuse_linked_preparation, collect_linked_inputs, is_build_stale}` & `coordinator` linked build/handoff handlers |
| `service.cjs:368-382, 548-574` | `checkEditors`, `waitForCleanEditors`, `reserveEditors`, `releaseEditors`, `editorProtection`, `assertEditorLease`, `editorClose`, `editorPulse` | `editors::{EditorRegistry, EditorPresence, EditorLease}` |
| `service.cjs:608-632, 654-686` | Device queue mutex, UART monitor suspend, `intents/<operationId>.json` idempotent journal, `boardStatus`, `boardHistory`, `cancelOperation` | `coordinator::CoordinatorInner` device & journal handlers |
| `service.cjs:710-815` | `OBSERVE_METHODS`, `PROBE_METHODS`, `linkedObservation`, `register` (orphan replay), `clientRttStatus`, `observe`, `leaveObservers` | `observe::{ObserverHub, ObserverKind, OrphanEvent, is_observe_method, is_probe_method}` |
| `service.cjs:830-848` | `daemon-start/owner.json` lock, stale Unix socket probe, `0600` mode, JSONL framing, 30s idle exit | `ipc::{StartupLock, EndpointListener}` & `coordinator::{Coordinator, CoordinatorHandle}` |
| `encoding.cjs:4-19` | `encode(text, encoding)` (`utf-8` / fatal `gbk`) | `gbk::{Encoding, encode_text, encode_wire_request}` backed by `src/gbk_table.bin` |
| `legacy.cjs:5-30` | `migrate(source, target)` (verified backups & `trusted-projects.json`) | `legacy::migrate_legacy_store(source, target_native_dir)` |
| `hardware.cjs:6-120` | `execute`, `approve`, `pending` (`agentCall`, `approveHardware`, `hardwareApprovals`) | `hardware_auth::HardwareAuthorizer` |

## 2. Test Mapping

| Original Node Test / Behavior | Rust Test Coverage (`crates/nodu-coordinator/tests/`) |
|---|---|
| `client.cjs` / `service.cjs` `hello`, `coreDigest`, `treeHash`, `versionMismatch`, sidecar crash `outcomeUnknown`, legacy store migration, editor lease ACK, idle auto-shutdown | `tests/handshake_and_digest.rs`: `core_digest_matches_embedded_core_layout_and_detects_mutations`, `tree_hash_matches_node_hex_concatenation_and_rejects_symlinks`, `hello_validates_digests_enforces_auth_and_migrates_verified_legacy_records`, `single_instance_recovers_stale_socket_sets_0600_and_preserves_live_owner`, `sidecar_crash_fails_inflight_requests_with_outcome_unknown`, `editor_lease_ack_stale_generation_base64_config_and_idle_shutdown` |
| `test/workbench-debug-shared.cjs` — shared debug exclusivity, `deviceBusy`/`debugBusy`/`editorBusy`/`debugSession`, heartbeat, disconnect auto-release, editor lease exclusion | `tests/debug_shared.rs`: `shared_debug_owns_openocd_excludes_other_clients_and_releases_on_disconnect`, `debug_resolves_multichip_targets_and_retries_port_conflicts`, `debug_heartbeat_expiration_resumes_and_closes_session` |
| `test/workbench-integration-toolkit.cjs` — project toolkit switch, seed handshake stability, build/monitor/debug/editor exclusion, maintenance lease ownership & disconnect release, simultaneous multi-project calls, symlink/traversal rejection | `tests/toolkit_integration.rs`: `switches_native_toolkit_and_keeps_seed_handshake_stable`, `toolkit_switch_excludes_build_monitor_debug_and_editor_leases`, `toolkit_maintenance_excludes_requests_enforces_ownership_and_releases_on_disconnect`, `simultaneous_different_project_calls_never_reuse_wrong_toolkit`, `unvalidated_cached_manifests_reject_traversal_empty_files_and_symlinks` |
| `test/observe-shared.cjs` — multi-window `attach` watch sharing, last-subscriber close, concurrent `observeOpen` vs `debugAcquire` & non-owner `cancel`, silent `observeClose` map cleanup, orphan event FIFO replay, RTT `busyElsewhere` isolation | `tests/observe_shared.rs`: `watch_sessions_are_shared_between_windows_and_close_with_last_subscriber`, `inflight_observe_open_blocks_debug_acquire_and_non_owner_cancel`, `silently_closed_observe_entry_is_cleaned_up_before_debug_acquire`, `orphan_events_replay_in_order_after_registration_reply`, `rtt_status_is_isolated_per_subscriber_with_busy_elsewhere` |
| `encoding.cjs`, `service.cjs` shared serial & `operationId` idempotent journal, `hardware.cjs` host approvals | `tests/serial_gbk_and_journal.rs`: `gbk_encodes_ascii_common_and_rare_hanzi_and_rejects_emoji`, `shared_serial_cursor_gap_handover_and_sharded_log`, `device_operation_id_journal_is_idempotent_and_rejects_conflicts`, `agent_hardware_tools_require_desktop_approval` |

## 3. Deliberate Differences & Improvements

1. **`hello` `coreVersion` bumped to `"2.0.0"`**: Per the Nodu 2.0 specification, `hello` returns `coreVersion: "2.0.0"` while keeping `protocol: 2` and the exact `capabilities` list (`["sharedBuild", "sharedSerial", "sharedObserve", "journal", "leases"]`), maintaining 100% compatibility with `client.cjs`.
2. **Multi-chip OpenOCD target resolution (`acquireDebug`)**: Instead of hardcoding only `STM32F103C8Tx` and `STM32F407ZGTx`, `resolve_openocd_target` inspects `status.chip.openocdTarget` and `chips/<mcu>.json`, with a built-in fallback table covering verified STM32 families (`STM32F1*`, `STM32F4*`, `STM32G0*`, `STM32G4*`, `STM32H743*` [`stm32h7x_dual_bank.cfg`], and `STM32H7*`). Implicit `GD32F1*`/`GD32F3*` prefix fallbacks to `target/stm32f1x.cfg` are strictly prohibited; any chip or chip JSON declaring `debugUnavailableReason` (such as `GD32F303CCTx`) or lacking a valid `openocdTarget` fails closed with `code = "debugUnsupported"`.
3. **Bounded ephemeral port retry for halting debug (Audit Must-Fix #5)**: `acquireDebug` allocates distinct `127.0.0.1` ports for GDB and Tcl and retries up to 4 times if OpenOCD exits early due to an address-in-use bind race.
4. **Compile-time GBK lookup table (`src/gbk_table.bin`)**: Replaces runtime full-grid `TextDecoder('gbk', { fatal: true })` initialization with zero-allocation binary search over the precomputed 24,067-entry WHATWG GBK table, producing byte-for-byte identical output (including `U+20AC -> 0x80` and strict rejection of unrepresentable code points without `?` substitution).
5. **Safe effective-UID discovery without `unsafe`**: Under `#![forbid(unsafe_code)]`, Unix socket naming obtains the current process effective UID via `std::os::unix::fs::MetadataExt::uid` on a process-created temporary directory (`OnceLock`-cached), avoiding `libc::geteuid()`.
6. **Deterministic post-reply orphan replay**: Instead of relying on JS `Promise` microtask vs `setImmediate` macrotask scheduling, `observeOpen`/`rttOpen` holds newly created sessions in `pending` until the RPC response line is flushed to the client socket, then immediately drains matching `< 10s` orphans in strict FIFO order.
7. **Packaged STM32 runtimes**. A release with `builtinStorage` set to `in-place` and external source delivery can run from its installation. The coordinator prefers a verified snapshot for the same manifest digest after repair. Project selections always resolve within the shared cache. Untagged and development seeds still use isolated snapshots. Initial verification records file stamps while hashing, and later requests recheck the manifest, directories and changed members. The switch validates a candidate before closing the running sidecar. Tests live in `src/toolkit/tests.rs` and `tests/toolkit_integration.rs`.

## 4. Preserved Quirks

1. **`treeHash` hashes hex strings of file digests**: `service.cjs:16` calls `h.update(relative).update(fileHash(file))` where `fileHash` returns a 64-char lowercase hex string rather than 32 raw bytes. `digest::tree_hash` preserves this exact UTF-8 hex concatenation so digests match Node's `treeHash` bit-for-bit.
2. **Node platform/architecture names in `toolkit.json`**: `ToolkitManifest::validate_host` maps Rust's `target_os`/`target_arch` (`macos` -> `"darwin"`, `windows` -> `"win32"`, `aarch64` -> `"arm64"`, `x86_64` -> `"x64"`) so existing `toolkit.json` manifests validate identically.
3. **`sharedToolkit` dereferences symlinks on initial cache population while `validateSelectedToolkit` forbids symlinks in cached toolkits**: Preserves compatibility with test harnesses (`observe-harness.cjs`) that pass symlinked development toolkits as the initial seed toolkit while strictly forbidding symlinks in cached/imported toolkits.
4. **Plain `Error` vs `failure(code, ...)` wire codes**: Operations that threw plain `new Error(...)` in JS (such as GBK unrepresentable character errors and seed toolkit tamper errors) continue to serialize with `code: "internal"` on the wire, whereas structured `failure(code, ...)` errors preserve their exact `code` and Chinese messages.

## 5. Verification

Verified offline in `/Users/wangwei/Model/k210-studio/desktop/native`:
- `rustfmt --edition 2024 crates/nodu-coordinator/src/*.rs crates/nodu-coordinator/tests/*.rs`
- `cargo clippy --offline -p nodu-coordinator --all-targets -- -D warnings`
- `cargo doc --offline -p nodu-coordinator --no-deps`
- `cargo test --offline -p nodu-coordinator`

## 2.1 Arduino serial uploads

The former desktop lease in NoduEmbeddedServer and the physical serial branch in NoduArduinoServer now submit a typed job to coordinator/arduino.rs. Node still prepares sketches, performs Arduino CLI compilation, checks flash layouts and handles emulation. Rust admits one device writer, validates its pinned inputs, reserves the port, runs the CLI, records the outcome and handles monitor restoration. Losing an RPC reply can only trigger a lookup. Once the process starts, Stop cancels automatic monitor restoration.

The unit tests in coordinator/arduino.rs cover duplicate serials, strict no-serial bridge matching and interrupted processes. tests/arduino_upload.rs exercises real IPC with a simulated native service and CLI, including device contention, lease rejection, retry by ID, identity changes, cancellation and client disconnect. The desktop boundary is covered by test/arduino-serial-lease.cjs.
