// SPDX-License-Identifier: MIT
//! An observation session: OpenOCD process, Tcl connection and optional RTT bridge.
//!
//! Nothing here halts, resets or programs the target. Memory is read with
//! `read_memory` while the core runs; writes go only to RAM scalars.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::elf::Firmware;
use crate::error::{ProbeError, Result, code};
use crate::expr::{self, Plan, Target};
use crate::framebuffer::{Format, Frame, FramebufferSpec};
use crate::memory::{MemoryMap, Region};
use crate::openocd::{Launch, OpenOcd};
use crate::program::Program;
use crate::rtt::{self, DownAccess, RttChannel, RttControlBlock, RttOptions};
use crate::tcl::TclClient;
use crate::types::{Type, TypeId, TypeTable};
use crate::value;

/// Bytes per read command and per merged batch.
pub const READ_CHUNK: u32 = 4096;
const MERGE_GAP: u64 = 32;
/// Maximum attempts when a transiently allocated localhost port is snatched before OpenOCD binds it.
const PORT_BIND_ATTEMPTS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOptions {
    pub launch: Launch,
    pub memory: MemoryMap,
    /// Per Tcl command.
    pub command_timeout: Duration,
    /// From process start until the Tcl port accepts a connection.
    pub connect_timeout: Duration,
}

impl SessionOptions {
    #[must_use]
    pub fn new(launch: Launch, memory: MemoryMap) -> Self {
        Self {
            launch,
            memory,
            command_timeout: Duration::from_secs(3),
            connect_timeout: Duration::from_secs(15),
        }
    }
}

/// One evaluated expression (contracts §3.2 `readSymbols.values[]`).
#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionValue {
    pub expression: String,
    pub address: Option<u32>,
    pub size: Option<u32>,
    pub type_name: Option<String>,
    pub value: Value,
    /// `char` arrays: the bytes up to the first NUL as UTF-8.
    pub text: Option<String>,
    pub error: Option<ProbeError>,
}

impl ExpressionValue {
    fn failed(expression: &str, error: ProbeError) -> Self {
        Self {
            expression: expression.to_string(),
            address: None,
            size: None,
            type_name: None,
            value: Value::Null,
            text: None,
            error: Some(error),
        }
    }

    /// `{expression, address, size, type, value, text?, error?: {code, message}}`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut out = json!({
            "expression": self.expression,
            "address": self.address,
            "size": self.size,
            "type": self.type_name,
            "value": self.value,
        });
        if let Some(text) = &self.text {
            out["text"] = json!(text);
        }
        if let Some(error) = &self.error {
            out["error"] = json!({"code": error.code, "message": error.message});
        }
        out
    }
}

/// Result of [`Session::write_scalar`] (contracts §3.2 `writeSymbol`).
#[derive(Debug, Clone, PartialEq)]
pub struct WriteOutcome {
    pub expression: String,
    pub address: u32,
    pub previous: Value,
    /// Value read back after the write (the firmware may already have changed it).
    pub written: Value,
}

/// Outcome of comparing target Flash with an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verification {
    pub matched: bool,
    pub compared: u64,
    pub mismatch: Option<u32>,
}

#[derive(Debug)]
pub struct Session {
    client: TclClient,
    process: Option<OpenOcd>,
    memory: MemoryMap,
    rtt_port: Option<u16>,
    closed: bool,
}

fn free_port() -> Result<u16> {
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|e| ProbeError::io("分配本地端口", &e))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| ProbeError::io("分配本地端口", &e))
}

fn suppresses_info_log(launch: &Launch) -> bool {
    launch
        .args
        .iter()
        .any(|a| a == "-d0" || a == "debug_level 0")
}

fn connect(process: &mut OpenOcd, port: u16, options: &SessionOptions) -> Result<TclClient> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let ready_marker = format!("Listening on port {port} for tcl connections");
    let wait_for_log = !suppresses_info_log(&options.launch);
    let deadline = Instant::now() + options.connect_timeout;
    loop {
        if process.exited().is_some() {
            return Err(process.exit_error());
        }
        if (!wait_for_log || process.log().contains(&ready_marker))
            && let Ok(stream) = TcpStream::connect_timeout(&address, Duration::from_millis(200))
        {
            return Ok(TclClient::from_stream(
                stream,
                options.memory.clone(),
                options.command_timeout,
            ));
        }
        if Instant::now() >= deadline {
            let log = process.log();
            process.kill();
            return Err(ProbeError::new(
                code::TIMEOUT,
                format!(
                    "OpenOCD 在 {} 秒内没有就绪。",
                    options.connect_timeout.as_secs()
                ),
            )
            .with_detail(json!({"output": log})));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn text_mentions_port_conflict(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("couldn't bind")
        || lower.contains("address already in use")
        || lower.contains("address in use")
}

fn port_in_use(error: &ProbeError) -> bool {
    text_mentions_port_conflict(&error.message)
        || error
            .detail
            .as_ref()
            .and_then(|d| d["output"].as_str())
            .is_some_and(text_mentions_port_conflict)
}

fn bind_with_port_retry<T>(
    mut next_port: impl FnMut() -> Result<u16>,
    mut bind_with_port: impl FnMut(u16) -> Result<T>,
) -> Result<(u16, T)> {
    let mut attempt = 0;
    loop {
        let port = next_port()?;
        match bind_with_port(port) {
            Ok(value) => return Ok((port, value)),
            Err(error) if attempt + 1 < PORT_BIND_ATTEMPTS && port_in_use(&error) => {
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// A two-dimensional array must hold exactly one frame; for the SSD1306 layouts its
/// dimensions must also match: `[width][pages]` for `ssd1306-col`, `[pages][width]` for `ssd1306`.
fn check_array_shape(
    types: &TypeTable,
    ty: TypeId,
    size: u32,
    spec: &FramebufferSpec,
    expression: &str,
) -> Result<()> {
    let Type::Array {
        element: row,
        count: Some(outer),
    } = types.resolved(ty)
    else {
        return Ok(());
    };
    let Type::Array {
        element: cell,
        count: Some(inner),
    } = types.resolved(*row)
    else {
        return Ok(());
    };
    let need = spec.byte_len()?;
    let shape = format!("{expression}（{}）", types.name(ty));
    let (width, pages) = (u64::from(spec.width), u64::from(spec.height / 8));
    let geometry = format!("{}×{} 的 {}", spec.width, spec.height, spec.format);
    if size != need {
        return Err(ProbeError::new(
            code::BAD_FRAMEBUFFER,
            format!(
                "{shape}有 {size} 字节，与 {geometry} 显存（{need} 字节）不一致；二维数组请按数组尺寸填写宽高。"
            ),
        ));
    }
    if types.size_of(*cell) != Some(1) {
        return Ok(());
    }
    let (outer, inner) = (*outer, *inner);
    let mismatch = match spec.format {
        Format::Ssd1306Col if (outer, inner) != (width, pages) => {
            Some(if (outer, inner) == (pages, width) {
                "是页优先布局 [页][列]，请改用 ssd1306".to_string()
            } else {
                format!("按 [列][页] 应填宽 {outer}、高 {}", inner * 8)
            })
        }
        Format::Ssd1306 if (outer, inner) != (pages, width) => {
            Some(if (outer, inner) == (width, pages) {
                "是列优先布局 [列][页]，请改用 ssd1306-col".to_string()
            } else {
                format!("按 [页][列] 应填宽 {inner}、高 {}", outer * 8)
            })
        }
        _ => None,
    };
    match mismatch {
        Some(hint) => Err(ProbeError::new(
            code::BAD_FRAMEBUFFER,
            format!("{shape}与 {geometry} 显存的排列不符：{hint}。"),
        )),
        None => Ok(()),
    }
}

impl Session {
    /// [`Session::open`] after [`Launch::validate_strict`]: OpenOCD may load only
    /// `interface/`, `target/` and `board/` configuration from the toolkit's `scripts`.
    ///
    /// # Errors
    ///
    /// Returns [`code::COMMAND_REJECTED`] if `options.launch` fails strict script checks,
    /// or propagates [`Session::open`] errors.
    pub fn open_strict(options: SessionOptions, scripts: &std::path::Path) -> Result<Self> {
        options.launch.validate_strict(scripts)?;
        Self::open(options)
    }

    /// Start OpenOCD with `options.launch` and connect to its Tcl port.
    ///
    /// # Errors
    ///
    /// Returns launch validation, process spawn, port allocation, classified probe/target exit,
    /// or startup timeout errors.
    pub fn open(options: SessionOptions) -> Result<Self> {
        Self::open_with_ports(options, free_port)
    }

    pub(crate) fn open_with_ports(
        options: SessionOptions,
        next_port: impl FnMut() -> Result<u16>,
    ) -> Result<Self> {
        options.launch.validate()?;
        let (_, (process, client)) = bind_with_port_retry(next_port, |port| {
            let mut process = OpenOcd::spawn(&options.launch, port)?;
            let client = connect(&mut process, port, &options)?;
            Ok((process, client))
        })?;
        Ok(Self {
            client,
            process: Some(process),
            memory: options.memory,
            rtt_port: None,
            closed: false,
        })
    }

    /// Use an already running Tcl server (tests, or an OpenOCD managed elsewhere).
    /// `close` still sends `shutdown`.
    ///
    /// # Errors
    ///
    /// Returns [`code::DISCONNECTED`] if `address` cannot be reached within `timeout`.
    pub fn attach(address: SocketAddr, memory: MemoryMap, timeout: Duration) -> Result<Self> {
        let client = TclClient::connect(address, memory.clone(), timeout)?;
        Ok(Self {
            client,
            process: None,
            memory,
            rtt_port: None,
            closed: false,
        })
    }

    #[must_use]
    pub fn memory(&self) -> &MemoryMap {
        &self.memory
    }

    /// OpenOCD's process id (also its process group id on Unix).
    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        self.process.as_ref().map(OpenOcd::pid)
    }

    /// Recent OpenOCD output.
    #[must_use]
    pub fn log(&self) -> String {
        self.process.as_ref().map(OpenOcd::log).unwrap_or_default()
    }

    /// Why this session can no longer be used (connection lost, timeout or OpenOCD exited).
    /// Callers reopen a new session after such an error.
    pub fn broken(&mut self) -> Option<ProbeError> {
        if let Some(process) = &mut self.process
            && process.exited().is_some()
        {
            return Some(process.exit_error());
        }
        self.client.broken().cloned()
    }

    pub fn set_command_timeout(&mut self, timeout: Duration) {
        self.client.set_timeout(timeout);
    }

    /// Run a client call; when the connection fails because OpenOCD exited, report the exit.
    fn tcl<T>(&mut self, call: impl FnOnce(&mut TclClient) -> Result<T>) -> Result<T> {
        let result = call(&mut self.client);
        match result {
            Err(error) if matches!(error.code, code::DISCONNECTED | code::TIMEOUT) => {
                if let Some(process) = &mut self.process
                    && (process.exited().is_some()
                        || (error.code == code::DISCONNECTED
                            && process.wait_exit(Duration::from_millis(300))))
                {
                    let exit = process.exit_error();
                    let output = exit.detail.clone().unwrap_or(Value::Null);
                    return Err(ProbeError::new(
                        code::PROCESS_EXITED,
                        format!("{} {}", error.message, exit.message),
                    )
                    .with_detail(json!({"cause": exit.code, "output": output["output"]})));
                }
                Err(error)
            }
            other => other,
        }
    }

    /// Read `len` bytes. The range must lie in RAM, Flash or an extra readable region.
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] outside readable regions, or target/connection errors.
    pub fn read_memory(&mut self, address: u32, len: u32) -> Result<Vec<u8>> {
        let start = u64::from(address);
        if len == 0 {
            return Ok(Vec::new());
        }
        if !self.memory.can_read(start, u64::from(len)) {
            return Err(ProbeError::new(
                code::NOT_IN_RAM,
                format!(
                    "0x{address:08x}..0x{:08x} 不在可读取的 RAM/Flash 范围内，没有读取。",
                    start + u64::from(len)
                ),
            ));
        }
        let aligned_address = address & !3;
        let aligned_start = u64::from(aligned_address);
        let aligned_end = (start + u64::from(len) + 3) & !3;
        let aligned_len = aligned_end - aligned_start;
        let ram_or_flash = self.memory.in_ram(aligned_start, aligned_len)
            || self.memory.in_flash(aligned_start, aligned_len);
        if aligned_len != u64::from(len)
            && ram_or_flash
            && let Ok(aligned_len) = u32::try_from(aligned_len)
        {
            let bytes = self.tcl(|c| c.read_bytes(aligned_address, aligned_len))?;
            let offset = (address & 3) as usize;
            return Ok(bytes[offset..offset + len as usize].to_vec());
        }
        self.tcl(|c| c.read_bytes(address, len))
    }

    /// Read several ranges, merging neighbours (gap ≤ 32 bytes, batch ≤ 4 `KiB`) into one command.
    pub fn read_ranges(&mut self, ranges: &[(u32, u32)]) -> Vec<Result<Vec<u8>>> {
        let mut order: Vec<usize> = (0..ranges.len()).filter(|i| ranges[*i].1 > 0).collect();
        order.sort_by_key(|i| ranges[*i].0);
        let mut results: Vec<Option<Result<Vec<u8>>>> = ranges
            .iter()
            .map(|r| (r.1 == 0).then(|| Ok(Vec::new())))
            .collect();
        let mut batches: Vec<(u32, u64, Vec<usize>)> = Vec::new();
        for index in order {
            let (address, len) = (u64::from(ranges[index].0), u64::from(ranges[index].1));
            if let Some((start, end, members)) = batches.last_mut() {
                let start_u64 = u64::from(*start);
                let merged_end = (*end).max(address + len);
                if address <= *end + MERGE_GAP
                    && merged_end - start_u64 <= u64::from(READ_CHUNK)
                    && self.memory.can_read(start_u64, merged_end - start_u64)
                {
                    *end = merged_end;
                    members.push(index);
                    continue;
                }
            }
            batches.push((ranges[index].0, address + len, vec![index]));
        }
        for (start, end, members) in batches {
            let batch_len = u32::try_from(end - u64::from(start)).unwrap_or(u32::MAX);
            let read = self.read_memory(start, batch_len);
            for index in members {
                let (address, len) = (ranges[index].0, ranges[index].1 as usize);
                results[index] = Some(match &read {
                    Ok(bytes) => {
                        let offset = (address - start) as usize;
                        Ok(bytes[offset..offset + len].to_vec())
                    }
                    Err(error) => Err(error.clone()),
                });
            }
        }
        results
            .into_iter()
            .map(|r| r.unwrap_or_else(|| Ok(Vec::new())))
            .collect()
    }

    /// Evaluate expressions in at most two batched passes (pointers, then values).
    /// Each entry carries its own error; one bad expression does not fail the rest.
    pub fn read_expressions(
        &mut self,
        program: &Program,
        expressions: &[String],
    ) -> Vec<ExpressionValue> {
        let plans: Vec<Result<Plan>> = expressions
            .iter()
            .map(|e| expr::plan_text(program, e))
            .collect();
        let pointer_ranges: Vec<(u32, u32)> = plans
            .iter()
            .map(|p| {
                p.as_ref()
                    .ok()
                    .and_then(Plan::pointer)
                    .map_or((0, 0), |a| (a, 4))
            })
            .collect();
        let pointer_values = self.read_ranges(&pointer_ranges);
        let targets: Vec<Result<Target>> = plans
            .iter()
            .zip(pointer_values)
            .map(|(plan, pointer)| {
                let plan = plan.as_ref().map_err(Clone::clone)?;
                let value = match plan.pointer() {
                    Some(_) => {
                        let bytes = pointer?;
                        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                    }
                    None => None,
                };
                plan.resolve(value, &self.memory)
            })
            .collect();
        let ranges: Vec<(u32, u32)> = targets
            .iter()
            .map(|t| t.as_ref().map_or((0, 0), |t| (t.address, t.size)))
            .collect();
        let data = self.read_ranges(&ranges);
        let types = &program.types;
        expressions
            .iter()
            .zip(targets)
            .zip(data)
            .map(|((expression, target), bytes)| match (target, bytes) {
                (Err(error), _) | (Ok(_), Err(error)) => ExpressionValue::failed(expression, error),
                (Ok(target), Ok(bytes)) => ExpressionValue {
                    expression: expression.clone(),
                    address: Some(target.address),
                    size: Some(target.size),
                    type_name: Some(types.name(target.ty)),
                    value: value::decode_target(types, &target, &bytes),
                    text: target
                        .bits
                        .is_none()
                        .then(|| value::char_text(types, target.ty, &bytes))
                        .flatten(),
                    error: None,
                },
            })
            .collect()
    }

    fn resolve(&mut self, program: &Program, expression: &str) -> Result<Target> {
        let plan = expr::plan_text(program, expression)?;
        let pointer = match plan.pointer() {
            Some(address) => {
                let bytes = self.read_memory(address, 4)?;
                Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            None => None,
        };
        plan.resolve(pointer, &self.memory)
    }

    /// Write one RAM scalar (integer, float, bool, enum or bit-field) and read it back.
    ///
    /// # Errors
    ///
    /// Returns [`code::NO_SYMBOL`], [`code::BAD_EXPRESSION`], [`code::BAD_VALUE`],
    /// [`code::NOT_IN_RAM`], or target read/write errors.
    pub fn write_scalar(
        &mut self,
        program: &Program,
        expression: &str,
        value: &Value,
    ) -> Result<WriteOutcome> {
        let types = &program.types;
        let target = self.resolve(program, expression)?;
        if !value::is_writable_scalar(types, target.ty) {
            return Err(ProbeError::new(
                code::BAD_VALUE,
                format!(
                    "{expression} 的类型是 {}，只能写入整数、浮点、布尔和枚举。",
                    types.name(target.ty)
                ),
            ));
        }
        if !self
            .memory
            .in_ram(u64::from(target.address), u64::from(target.size))
        {
            return Err(ProbeError::new(
                code::NOT_IN_RAM,
                format!(
                    "{expression} 位于 0x{:08x}，不在 RAM 内，不能写入。",
                    target.address
                ),
            ));
        }
        let current = self.read_memory(target.address, target.size)?;
        let previous = value::decode_target(types, &target, &current);
        let bytes = value::encode_scalar(types, &target, value, &current)?;
        self.tcl(|c| c.write_bytes(target.address, &bytes))?;
        let after = self.read_memory(target.address, target.size)?;
        Ok(WriteOutcome {
            expression: expression.to_string(),
            address: target.address,
            previous,
            written: value::decode_target(types, &target, &after),
        })
    }

    /// Read back `bytes.len()` bytes at `base` in 4 `KiB` chunks and compare. Stops at the first difference.
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] if `[base, base + bytes.len())` is outside readable memory,
    /// or target read errors.
    pub fn verify_image(&mut self, base: u32, bytes: &[u8]) -> Result<Verification> {
        let mut compared = 0u64;
        for (index, chunk) in bytes.chunks(READ_CHUNK as usize).enumerate() {
            let address = u64::from(base) + (index * READ_CHUNK as usize) as u64;
            let address = u32::try_from(address)
                .map_err(|_| ProbeError::new(code::NOT_IN_RAM, "校验范围超出 32 位地址。"))?;
            let chunk_len = u32::try_from(chunk.len()).unwrap_or(READ_CHUNK);
            let actual = self.read_memory(address, chunk_len)?;
            if let Some(at) = actual.iter().zip(chunk).position(|(a, b)| a != b) {
                let at_u32 = u32::try_from(at).unwrap_or(READ_CHUNK);
                return Ok(Verification {
                    matched: false,
                    compared: compared + at as u64,
                    mismatch: Some(address + at_u32),
                });
            }
            compared += chunk.len() as u64;
        }
        Ok(Verification {
            matched: true,
            compared,
            mismatch: None,
        })
    }

    /// Compare every load segment of `firmware` that lies in Flash. `None` when there is none.
    ///
    /// # Errors
    ///
    /// Propagates errors from [`Session::verify_image`].
    pub fn verify_firmware(&mut self, firmware: &Firmware) -> Result<Option<Verification>> {
        let segments: Vec<(u32, Vec<u8>)> = firmware
            .flash_image(&self.memory.flash)
            .into_iter()
            .map(|(a, d)| (a, d.to_vec()))
            .collect();
        if segments.is_empty() {
            return Ok(None);
        }
        let mut total = 0;
        for (address, data) in segments {
            let result = self.verify_image(address, &data)?;
            if !result.matched {
                return Ok(Some(Verification {
                    compared: total + result.compared,
                    ..result
                }));
            }
            total += result.compared;
        }
        Ok(Some(Verification {
            matched: true,
            compared: total,
            mismatch: None,
        }))
    }

    /// Capture a framebuffer named by an expression: an array in RAM whose storage is the frame
    /// (at least `spec.byte_len()` bytes; a two-dimensional array such as
    /// `uint8_t OLED_GRAM[128][8]` must match exactly), or a pointer into RAM (the frame
    /// starts at the pointer's value).
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] when a direct array symbol or dereferenced pointer target
    /// lies outside RAM, [`code::BAD_FRAMEBUFFER`] on geometry/layout mismatch, or read errors.
    pub fn read_framebuffer(
        &mut self,
        program: &Program,
        expression: &str,
        spec: &FramebufferSpec,
    ) -> Result<Frame> {
        let need = spec.byte_len()?;
        let plan = expr::plan_unbounded(program, &expression.parse()?)?;
        let pointer = match plan.pointer() {
            Some(address) => {
                let bytes = self.read_memory(address, 4)?;
                Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            None => None,
        };
        let target = plan.resolve(pointer, &self.memory)?;
        let types = &program.types;
        let address = if matches!(types.resolved(target.ty), Type::Pointer { .. }) {
            let bytes = self.read_memory(target.address, 4)?;
            let address = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if !self.memory.in_ram(u64::from(address), u64::from(need)) {
                return Err(ProbeError::new(
                    code::NOT_IN_RAM,
                    format!("{expression} 指向的 0x{address:08x} 起 {need} 字节不在 RAM 内。"),
                ));
            }
            address
        } else {
            if !self
                .memory
                .in_ram(u64::from(target.address), u64::from(target.size.max(1)))
            {
                return Err(ProbeError::new(
                    code::NOT_IN_RAM,
                    format!(
                        "{expression} 位于 0x{:08x}，不在 RAM 内，不能作为实时显存读取。",
                        target.address
                    ),
                ));
            }
            check_array_shape(types, target.ty, target.size, spec, expression)?;
            if target.size > 0 && target.size < need {
                return Err(ProbeError::new(
                    code::BAD_FRAMEBUFFER,
                    format!(
                        "{expression}（{}）只有 {} 字节，{}×{} 的 {} 显存需要 {need} 字节。",
                        types.name(target.ty),
                        target.size,
                        spec.width,
                        spec.height,
                        spec.format
                    ),
                ));
            }
            if !self
                .memory
                .in_ram(u64::from(target.address), u64::from(need))
            {
                return Err(ProbeError::new(
                    code::NOT_IN_RAM,
                    format!(
                        "{expression} 从 0x{:08x} 起 {need} 字节超出 RAM 范围，不能作为实时显存读取。",
                        target.address
                    ),
                ));
            }
            target.address
        };
        self.read_framebuffer_at(address, spec)
    }

    /// Capture a framebuffer at a fixed address.
    ///
    /// # Errors
    ///
    /// Returns [`code::BAD_FRAMEBUFFER`] on invalid `spec`, [`code::NOT_IN_RAM`] outside readable
    /// memory, or target read errors.
    pub fn read_framebuffer_at(&mut self, address: u32, spec: &FramebufferSpec) -> Result<Frame> {
        let need = spec.byte_len()?;
        let mut bytes = Vec::with_capacity(need as usize);
        let mut offset = 0;
        while offset < need {
            let len = (need - offset).min(READ_CHUNK);
            let at = address
                .checked_add(offset)
                .ok_or_else(|| ProbeError::new(code::NOT_IN_RAM, "显存范围超出 32 位地址。"))?;
            bytes.extend(self.read_memory(at, len)?);
            offset += len;
        }
        Frame::from_bytes(spec, address, &bytes)
    }

    /// Start RTT and bridge one channel to a local TCP stream. OpenOCD searches
    /// `options.search`; the control block is not checked beforehand (see [`Session::rtt_open_at`]).
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] when `options.search` lies outside RAM,
    /// [`code::RTT_NOT_FOUND`] when no control block or active up-channel exists, or Tcl/port errors.
    pub fn rtt_open(&mut self, options: &RttOptions) -> Result<RttChannel> {
        self.rtt_open_with_ports(options, free_port)
    }

    pub(crate) fn rtt_open_with_ports(
        &mut self,
        options: &RttOptions,
        next_port: impl FnMut() -> Result<u16>,
    ) -> Result<RttChannel> {
        if !self.memory.in_ram(
            u64::from(options.search.start),
            u64::from(options.search.size),
        ) {
            return Err(ProbeError::new(
                code::NOT_IN_RAM,
                "RTT 搜索范围必须在 RAM 内。",
            ));
        }
        self.start_rtt_with_ports(options.search, options, None, next_port)
    }

    /// Read the RTT control block at `address` without halting and check it
    /// ([`rtt::check_control_block`]).
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] when the block or its active buffers lie outside RAM,
    /// [`code::RTT_NOT_FOUND`] on invalid signature/layout, or target read errors.
    pub fn rtt_control_block(&mut self, address: u32) -> Result<RttControlBlock> {
        if !self
            .memory
            .in_ram(u64::from(address), u64::from(rtt::RTT_HEADER))
        {
            return Err(ProbeError::new(
                code::NOT_IN_RAM,
                format!("RTT 控制块地址 0x{address:08x} 不在 RAM 内，没有启动 RTT。"),
            ));
        }
        let header = self.read_memory(address, rtt::RTT_HEADER)?;
        let (up, down) = rtt::control_block_channels(address, &header)?;
        let size = rtt::RTT_HEADER + rtt::RTT_DESCRIPTOR * (up + down);
        if !self.memory.in_ram(u64::from(address), u64::from(size)) {
            return Err(ProbeError::new(
                code::NOT_IN_RAM,
                format!("RTT 控制块 0x{address:08x}（{size} 字节）不在 RAM 内，没有启动 RTT。"),
            ));
        }
        let bytes = self.read_memory(address, size)?;
        rtt::check_control_block(address, &bytes, &self.memory)
    }

    /// Start RTT with the control block at a known address (for example
    /// [`Firmware::rtt_control_block`]). The block is read and checked before `rtt start`,
    /// and OpenOCD searches exactly that block; `options.search` is not used.
    ///
    /// # Errors
    ///
    /// Returns [`code::RTT_NOT_FOUND`] when the control block is invalid or its up-channel
    /// `options.channel` is missing or has `size == 0`, [`code::NOT_IN_RAM`] when buffers
    /// lie outside RAM, or Tcl/port errors.
    pub fn rtt_open_at(&mut self, options: &RttOptions, control_block: u32) -> Result<RttChannel> {
        let block = self.rtt_control_block(control_block)?;
        if !block.has_active_up(options.channel) {
            return Err(ProbeError::new(
                code::RTT_NOT_FOUND,
                format!(
                    "RTT 控制块中上行通道 {} 没有启用，没有启动 RTT。",
                    options.channel
                ),
            ));
        }
        let down = if block.has_active_down(options.channel) {
            DownAccess::Active
        } else {
            DownAccess::Inactive
        };
        self.start_rtt_with_ports(
            Region::new(control_block, block.size),
            options,
            Some(down),
            free_port,
        )
    }

    fn start_rtt_with_ports(
        &mut self,
        search: Region,
        options: &RttOptions,
        known_down: Option<DownAccess>,
        next_port: impl FnMut() -> Result<u16>,
    ) -> Result<RttChannel> {
        self.rtt_close();
        self.tcl(|c| c.rtt_setup(search))?;
        if let Some(ms) = options.polling_ms {
            self.tcl(|c| c.rtt_polling_interval(ms))?;
        }
        let timeout = options.start_timeout;
        let channels = self.tcl(|c| c.rtt_start(timeout))?;
        if !channels.has_active_up(options.channel) {
            let _ = self.tcl(TclClient::rtt_stop);
            return Err(ProbeError::new(
                code::RTT_NOT_FOUND,
                format!("RTT 控制块中上行通道 {} 没有启用。", options.channel),
            ));
        }
        let channel = options.channel;
        let port = match bind_with_port_retry(next_port, |port| {
            self.tcl(|c| c.rtt_server_start(port, channel))
        }) {
            Ok((port, ())) => port,
            Err(error) => {
                let _ = self.tcl(TclClient::rtt_stop);
                return Err(error);
            }
        };
        self.rtt_port = Some(port);
        let down_access = match known_down {
            Some(DownAccess::Inactive) => DownAccess::Inactive,
            Some(DownAccess::Active) | None => {
                if channels.has_active_down(channel) {
                    DownAccess::Active
                } else {
                    DownAccess::Inactive
                }
            }
        };
        RttChannel::connect(port, channel, channels, down_access, Duration::from_secs(2))
    }

    /// Stop the RTT server and RTT polling, if started.
    pub fn rtt_close(&mut self) {
        if let Some(port) = self.rtt_port.take() {
            let _ = self.tcl(|c| c.rtt_server_stop(port));
            let _ = self.tcl(TclClient::rtt_stop);
        }
    }

    /// Stop RTT, send `shutdown` and end the OpenOCD process group gracefully.
    /// Returns true when OpenOCD exited by itself after `shutdown`.
    #[expect(
        clippy::must_use_candidate,
        reason = "close is called for teardown side effects; the graceful-exit flag is optional"
    )]
    pub fn close(mut self) -> bool {
        self.closed = true;
        self.rtt_close();
        self.client.shutdown();
        match self.process.take() {
            Some(mut process) => {
                let graceful = process.wait_exit(Duration::from_secs(2));
                process.kill();
                graceful
            }
            None => true,
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.rtt_port = None;
        self.client.abort();
        if let Some(mut process) = self.process.take() {
            process.terminate_nonblocking();
        }
    }
}
