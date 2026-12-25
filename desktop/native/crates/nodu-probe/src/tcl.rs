// SPDX-License-Identifier: MIT
//! OpenOCD Tcl-port client. Each command and each reply ends with `0x1a`.
//!
//! Every outgoing command passes [`check_command`]: only non-halting memory
//! access, RTT control and `shutdown` leave this module (contracts §6.1).

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::error::{ProbeError, Result, code};
use crate::expr::ADDRESS_SPACE;
use crate::memory::{MemoryMap, Region, covers};

/// Frame terminator of the OpenOCD Tcl protocol.
pub const TERMINATOR: u8 = 0x1a;
/// Words per `read_memory` command (4 `KiB`).
pub const MAX_READ_WORDS: u32 = 1024;
const MAX_WRITE_VALUES: usize = 128;
const MAX_REPLY: usize = 8 << 20;
const MAX_COMMAND: usize = 3000;
/// The only control-block ID this crate asks OpenOCD to search for.
pub const RTT_ID: &str = "SEGGER RTT";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    W8,
    W16,
    W32,
}

impl Width {
    #[must_use]
    pub fn bits(self) -> u32 {
        match self {
            Self::W8 => 8,
            Self::W16 => 16,
            Self::W32 => 32,
        }
    }

    #[must_use]
    pub fn bytes(self) -> u32 {
        self.bits() / 8
    }

    fn from_bits(bits: u64) -> Option<Self> {
        match bits {
            8 => Some(Self::W8),
            16 => Some(Self::W16),
            32 => Some(Self::W32),
            _ => None,
        }
    }

    fn max(self) -> u64 {
        (1u64 << self.bits()) - 1
    }
}

pub(crate) fn number(token: &str) -> Option<u64> {
    match token.strip_prefix("0x") {
        Some(hex) if !hex.is_empty() && hex.len() <= 16 => u64::from_str_radix(hex, 16).ok(),
        None if !token.is_empty()
            && token.len() <= 20
            && token.bytes().all(|b| b.is_ascii_digit()) =>
        {
            token.parse().ok()
        }
        Some(_) | None => None,
    }
}

fn rejected(command: &str) -> ProbeError {
    let shown: String = command.chars().take(120).collect();
    ProbeError::new(
        code::COMMAND_REJECTED,
        format!("观测通道只允许不停机的内存访问与 RTT 命令，已拒绝：{shown}"),
    )
}

fn check_write(command: &str, rest: &str, ram: &[Region]) -> Result<()> {
    let mut parts = rest.splitn(3, ' ');
    let (Some(address), Some(width), Some(list)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(rejected(command));
    };
    let (Some(address), Some(width)) = (number(address), number(width).and_then(Width::from_bits))
    else {
        return Err(rejected(command));
    };
    let Some(inner) = list.strip_prefix('{').and_then(|l| l.strip_suffix('}')) else {
        return Err(rejected(command));
    };
    let values: Vec<&str> = inner.split(' ').collect();
    if values.is_empty()
        || values
            .iter()
            .any(|v| number(v).is_none_or(|n| n > width.max()))
    {
        return Err(rejected(command));
    }
    let len = values.len() as u64 * u64::from(width.bytes());
    if !covers(ram, address, len) {
        return Err(ProbeError::new(
            code::NOT_IN_RAM,
            format!(
                "写入范围 0x{address:08x}..0x{:08x} 不在 RAM 内，已拒绝。",
                address.saturating_add(len)
            ),
        ));
    }
    Ok(())
}

/// The observation whitelist (contracts §6.1).
///
/// `read_memory` must stay inside [`MemoryMap::can_read`]; `write_memory` and
/// `rtt setup` must stay inside [`MemoryMap::ram`].
///
/// # Errors
///
/// Returns [`code::COMMAND_REJECTED`] when `command` is outside the non-halting
/// whitelist or malformed, or [`code::NOT_IN_RAM`] when a memory range lies
/// outside the permitted regions in `memory`.
pub fn check_command(command: &str, memory: &MemoryMap) -> Result<()> {
    if command.len() > MAX_COMMAND
        || command
            .chars()
            .any(|c| c.is_control() || matches!(c, '[' | ']' | '$' | ';' | '\\'))
    {
        return Err(rejected(command));
    }
    if let Some(rest) = command.strip_prefix("write_memory ") {
        return check_write(command, rest, &memory.ram);
    }
    let tokens: Vec<&str> = command.split(' ').collect();
    let allowed = match tokens.as_slice() {
        ["read_memory", address, width, count] => match (
            number(address),
            number(width).and_then(Width::from_bits),
            number(count),
        ) {
            (Some(address), Some(width), Some(count)) if (1..=65536).contains(&count) => {
                let total_bytes = count * u64::from(width.bytes());
                match address.checked_add(total_bytes) {
                    Some(end) if end <= ADDRESS_SPACE => {
                        if !memory.can_read(address, total_bytes) {
                            return Err(ProbeError::new(
                                code::NOT_IN_RAM,
                                format!(
                                    "读取范围 0x{address:08x}..0x{end:08x} 不在可读取的 RAM/Flash 范围内，已拒绝。"
                                ),
                            ));
                        }
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        },
        ["rtt", "setup", address, size, "\"SEGGER", "RTT\""] => {
            match (number(address), number(size)) {
                (Some(address), Some(size)) if size > 0 => {
                    if !memory.in_ram(address, size) {
                        return Err(ProbeError::new(
                            code::NOT_IN_RAM,
                            format!(
                                "RTT 搜索范围 0x{address:08x}（{size} 字节）不在 RAM 内，已拒绝。"
                            ),
                        ));
                    }
                    true
                }
                _ => false,
            }
        }
        ["rtt", "start" | "stop" | "channels"] | ["shutdown"] => true,
        ["rtt", "polling_interval", ms] => number(ms).is_some_and(|v| (1..=10_000).contains(&v)),
        ["rtt", "server", "start", port, channel] => {
            number(port).is_some_and(|p| (1..=65535).contains(&p))
                && number(channel).is_some_and(|c| c < 256)
        }
        ["rtt", "server", "stop", port] => number(port).is_some_and(|p| (1..=65535).contains(&p)),
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(rejected(command))
    }
}

/// One up or down channel listed by `rtt channels`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RttChannelInfo {
    pub index: u32,
    pub name: String,
    pub size: u32,
    pub flags: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RttChannels {
    pub up: Vec<RttChannelInfo>,
    pub down: Vec<RttChannelInfo>,
}

impl RttChannels {
    /// True when up-channel `channel` (target-to-host) is present with a non-zero buffer.
    #[must_use]
    pub fn has_active_up(&self, channel: u32) -> bool {
        self.up.iter().any(|c| c.index == channel && c.size > 0)
    }

    /// True when down-channel `channel` (host-to-target) is present with a non-zero buffer.
    #[must_use]
    pub fn has_active_down(&self, channel: u32) -> bool {
        self.down.iter().any(|c| c.index == channel && c.size > 0)
    }
}

/// Parse the reply of `rtt channels`; `None` when no control block was found.
#[must_use]
pub fn parse_rtt_channels(reply: &str) -> Option<RttChannels> {
    if !reply.contains("Channels:") {
        return None;
    }
    let mut channels = RttChannels::default();
    let mut section: Option<bool> = None;
    for line in reply.lines().map(str::trim) {
        if line.starts_with("Up-channels") {
            section = Some(true);
        } else if line.starts_with("Down-channels") {
            section = Some(false);
        } else if let (Some(up), Some((index, rest))) = (section, line.split_once(':')) {
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            let (Ok(index), [name @ .., size, flags]) =
                (index.trim().parse::<u32>(), tokens.as_slice())
            else {
                continue;
            };
            let (Ok(size), Ok(flags)) = (size.parse::<u32>(), flags.parse::<u32>()) else {
                continue;
            };
            let info = RttChannelInfo {
                index,
                name: name.join(" "),
                size,
                flags,
            };
            if up {
                channels.up.push(info);
            } else {
                channels.down.push(info);
            }
        }
    }
    Some(channels)
}

fn short(reply: &str) -> String {
    let trimmed = reply.trim();
    if trimmed.is_empty() {
        return "（无回应内容）".into();
    }
    trimmed.chars().take(300).collect()
}

/// Parse `read_memory` output: exactly `count` hexadecimal values of at most `width` bits.
#[must_use]
pub fn parse_values(reply: &str, count: u32, width: Width) -> Option<Vec<u64>> {
    let values: Vec<u64> = reply
        .split_whitespace()
        .map(|t| {
            t.strip_prefix("0x")
                .and_then(|h| u64::from_str_radix(h, 16).ok())
                .filter(|v| *v <= width.max())
        })
        .collect::<Option<_>>()?;
    (values.len() == count as usize).then_some(values)
}

/// A connection to OpenOCD's Tcl server.
#[derive(Debug)]
pub struct TclClient {
    stream: TcpStream,
    pending: Vec<u8>,
    memory: MemoryMap,
    timeout: Duration,
    broken: Option<ProbeError>,
}

impl TclClient {
    /// Connect to OpenOCD's Tcl server at `address` and enforce `memory` bounds on every command.
    ///
    /// # Errors
    ///
    /// Returns [`code::DISCONNECTED`] when the TCP connection cannot be established within `timeout`.
    pub fn connect(address: SocketAddr, memory: MemoryMap, timeout: Duration) -> Result<Self> {
        let stream = TcpStream::connect_timeout(&address, timeout).map_err(|e| {
            ProbeError::new(
                code::DISCONNECTED,
                format!("无法连接 OpenOCD 的 Tcl 端口 {address}：{e}"),
            )
        })?;
        Ok(Self::from_stream(stream, memory, timeout))
    }

    #[must_use]
    pub fn from_stream(stream: TcpStream, memory: MemoryMap, timeout: Duration) -> Self {
        let _ = stream.set_nodelay(true);
        Self {
            stream,
            pending: Vec::new(),
            memory,
            timeout,
            broken: None,
        }
    }

    #[must_use]
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    #[must_use]
    pub fn memory(&self) -> &MemoryMap {
        &self.memory
    }

    #[must_use]
    pub fn ram(&self) -> &[Region] {
        &self.memory.ram
    }

    /// The error that ended this connection, if any. A broken client refuses further commands.
    #[must_use]
    pub fn broken(&self) -> Option<&ProbeError> {
        self.broken.as_ref()
    }

    fn fail(&mut self, code: &'static str, message: String) -> ProbeError {
        let error = ProbeError::new(code, message);
        self.broken = Some(error.clone());
        let _ = self.stream.shutdown(Shutdown::Both);
        error
    }

    pub(crate) fn command(&mut self, command: &str) -> Result<String> {
        self.command_with_timeout(command, self.timeout)
    }

    /// Send one whitelisted command and return OpenOCD's reply text.
    pub(crate) fn command_with_timeout(
        &mut self,
        command: &str,
        timeout: Duration,
    ) -> Result<String> {
        check_command(command, &self.memory)?;
        if let Some(error) = &self.broken {
            return Err(ProbeError::new(
                code::DISCONNECTED,
                format!("与 OpenOCD 的连接已中断（{}）。", error.message),
            ));
        }
        let verb: String = command.split(' ').take(2).collect::<Vec<_>>().join(" ");
        let mut frame = command.as_bytes().to_vec();
        frame.push(TERMINATOR);
        let _ = self
            .stream
            .set_write_timeout(Some(timeout.max(Duration::from_millis(1))));
        if let Err(e) = self.stream.write_all(&frame) {
            return Err(self.fail(
                code::DISCONNECTED,
                format!("向 OpenOCD 发送 {verb} 失败：{e}"),
            ));
        }
        let deadline = Instant::now() + timeout;
        let mut chunk = [0u8; 16 * 1024];
        loop {
            if let Some(at) = self.pending.iter().position(|b| *b == TERMINATOR) {
                let reply: Vec<u8> = self.pending.drain(..=at).collect();
                return Ok(String::from_utf8_lossy(&reply[..at]).into_owned());
            }
            if self.pending.len() > MAX_REPLY {
                return Err(self.fail(code::BAD_REPLY, format!("OpenOCD 对 {verb} 的回应过长。")));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let seconds = timeout.as_secs_f32();
                return Err(self.fail(
                    code::TIMEOUT,
                    format!(
                        "OpenOCD 在 {seconds:.1} 秒内没有回应 {verb}，目标可能已断开或无响应。"
                    ),
                ));
            }
            let _ = self
                .stream
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))));
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(self.fail(
                        code::DISCONNECTED,
                        format!("OpenOCD 在回应 {verb} 之前关闭了连接。"),
                    ));
                }
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(e) => {
                    return Err(
                        self.fail(code::DISCONNECTED, format!("与 OpenOCD 的连接中断：{e}"))
                    );
                }
            }
        }
    }

    /// `read_memory <address> <width> <count>`; values as OpenOCD reports them.
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] when the range is outside readable target memory,
    /// [`code::READ_FAILED`] when OpenOCD cannot read the target, or connection/timeout errors.
    pub fn read_memory(&mut self, address: u32, width: Width, count: u32) -> Result<Vec<u64>> {
        let reply = self.command(&format!(
            "read_memory 0x{address:08x} {} {count}",
            width.bits()
        ))?;
        parse_values(&reply, count, width).ok_or_else(|| {
            ProbeError::new(
                code::READ_FAILED,
                format!(
                    "读取 0x{address:08x}（{count}×{} 位）失败：{}。检查开发板供电与 SWD 连线。",
                    width.bits(),
                    short(&reply)
                ),
            )
        })
    }

    /// Read exactly `[address, address + len)` using the widest aligned accesses.
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] when `[address, address + len)` lies outside readable
    /// target memory, or propagates [`TclClient::read_memory`] errors.
    pub fn read_bytes(&mut self, address: u32, len: u32) -> Result<Vec<u8>> {
        let Some(end) = u64::from(address)
            .checked_add(u64::from(len))
            .filter(|end| *end <= ADDRESS_SPACE)
        else {
            return Err(ProbeError::new(
                code::NOT_IN_RAM,
                format!("读取范围从 0x{address:08x} 起 {len} 字节超出 32 位地址空间，已拒绝。"),
            ));
        };
        if len > 0 && !self.memory.can_read(u64::from(address), u64::from(len)) {
            return Err(ProbeError::new(
                code::NOT_IN_RAM,
                format!(
                    "读取范围 0x{address:08x}..0x{end:08x} 不在可读取的 RAM/Flash 范围内，已拒绝。"
                ),
            ));
        }
        let mut cursor = u64::from(address);
        let mut out = Vec::with_capacity(len as usize);
        while cursor < end {
            let remaining = end - cursor;
            let Ok(at) = u32::try_from(cursor) else {
                break;
            };
            if cursor.is_multiple_of(4) && remaining >= 4 {
                let words = u32::try_from(remaining / 4)
                    .unwrap_or(MAX_READ_WORDS)
                    .min(MAX_READ_WORDS);
                for value in self.read_memory(at, Width::W32, words)? {
                    out.extend_from_slice(&value.to_le_bytes()[..4]);
                }
                cursor += u64::from(words) * 4;
            } else if cursor.is_multiple_of(2) && remaining >= 2 {
                let value = self.read_memory(at, Width::W16, 1)?[0];
                out.extend_from_slice(&value.to_le_bytes()[..2]);
                cursor += 2;
            } else {
                out.push(self.read_memory(at, Width::W8, 1)?[0].to_le_bytes()[0]);
                cursor += 1;
            }
        }
        Ok(out)
    }

    /// `write_memory <address> <width> {values}`; the range must lie in RAM.
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] outside RAM, [`code::WRITE_FAILED`] on target write
    /// rejection, or connection/timeout errors.
    pub fn write_memory(&mut self, address: u32, width: Width, values: &[u64]) -> Result<()> {
        for (index, chunk) in values.chunks(MAX_WRITE_VALUES).enumerate() {
            let at =
                u64::from(address) + (index * MAX_WRITE_VALUES) as u64 * u64::from(width.bytes());
            let list: Vec<String> = chunk.iter().map(|v| format!("0x{v:x}")).collect();
            let reply = self.command(&format!(
                "write_memory 0x{at:08x} {} {{{}}}",
                width.bits(),
                list.join(" ")
            ))?;
            if !reply.trim().is_empty() {
                return Err(ProbeError::new(
                    code::WRITE_FAILED,
                    format!(
                        "写入 0x{at:08x} 失败：{}。检查开发板供电与 SWD 连线。",
                        short(&reply)
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Write `bytes` with one access when size and alignment allow (1, 2, 4 bytes), else words or bytes.
    ///
    /// # Errors
    ///
    /// Propagates errors from [`TclClient::write_memory`].
    pub fn write_bytes(&mut self, address: u32, bytes: &[u8]) -> Result<()> {
        let len = bytes.len();
        if len == 2 && address.is_multiple_of(2) {
            return self.write_memory(
                address,
                Width::W16,
                &[u64::from(u16::from_le_bytes([bytes[0], bytes[1]]))],
            );
        }
        if len > 0 && len.is_multiple_of(4) && address.is_multiple_of(4) {
            let words: Vec<u64> = bytes
                .chunks(4)
                .map(|c| u64::from(u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
                .collect();
            return self.write_memory(address, Width::W32, &words);
        }
        let values: Vec<u64> = bytes.iter().map(|b| u64::from(*b)).collect();
        self.write_memory(address, Width::W8, &values)
    }

    fn expect_empty(&mut self, command: &str, timeout: Duration) -> Result<()> {
        let reply = self.command_with_timeout(command, timeout)?;
        if reply.trim().is_empty() {
            Ok(())
        } else {
            let excerpt = short(&reply);
            Err(ProbeError::new(
                code::BAD_REPLY,
                format!("OpenOCD 执行 {command} 失败：{excerpt}"),
            )
            .with_detail(serde_json::json!({"output": excerpt})))
        }
    }

    /// Configure OpenOCD's RTT control-block search region inside RAM.
    ///
    /// # Errors
    ///
    /// Returns [`code::NOT_IN_RAM`] when `search` lies outside RAM, or Tcl protocol errors.
    pub fn rtt_setup(&mut self, search: Region) -> Result<()> {
        let command = format!(
            "rtt setup 0x{:08x} {} \"{RTT_ID}\"",
            search.start, search.size
        );
        self.expect_empty(&command, self.timeout)
    }

    /// `rtt start` (searches RAM for the control block), then `rtt channels`.
    ///
    /// # Errors
    ///
    /// Returns [`code::RTT_NOT_FOUND`] when OpenOCD finds no control block, or Tcl protocol errors.
    pub fn rtt_start(&mut self, timeout: Duration) -> Result<RttChannels> {
        self.command_with_timeout("rtt start", timeout)?;
        let reply = self.command("rtt channels")?;
        parse_rtt_channels(&reply).ok_or_else(|| {
            ProbeError::new(
                code::RTT_NOT_FOUND,
                "RAM 中没有找到 RTT 控制块（\"SEGGER RTT\"）。确认固件已初始化 RTT 并在运行。",
            )
            .with_detail(serde_json::json!({"output": short(&reply)}))
        })
    }

    /// Set OpenOCD's RTT polling interval in milliseconds (`1..=10_000`).
    ///
    /// # Errors
    ///
    /// Returns [`code::COMMAND_REJECTED`] if `ms` is out of bounds, or Tcl protocol errors.
    pub fn rtt_polling_interval(&mut self, ms: u32) -> Result<()> {
        self.command(&format!("rtt polling_interval {ms}"))
            .map(|_| ())
    }

    /// Start OpenOCD's RTT TCP server for `channel` on `127.0.0.1:port`.
    ///
    /// # Errors
    ///
    /// Returns [`code::BAD_REPLY`] when OpenOCD cannot bind `port`, or Tcl protocol errors.
    pub fn rtt_server_start(&mut self, port: u16, channel: u32) -> Result<()> {
        self.expect_empty(&format!("rtt server start {port} {channel}"), self.timeout)
    }

    /// Stop OpenOCD's RTT TCP server on `port`.
    ///
    /// # Errors
    ///
    /// Returns [`code::COMMAND_REJECTED`] for port `0`, or Tcl protocol errors.
    pub fn rtt_server_stop(&mut self, port: u16) -> Result<()> {
        self.command(&format!("rtt server stop {port}")).map(|_| ())
    }

    /// Stop OpenOCD RTT polling.
    ///
    /// # Errors
    ///
    /// Propagates Tcl connection or timeout errors.
    pub fn rtt_stop(&mut self) -> Result<()> {
        self.command("rtt stop").map(|_| ())
    }

    /// Close the local TCP socket without sending Tcl commands or blocking on replies.
    pub(crate) fn abort(&mut self) {
        self.broken
            .get_or_insert_with(|| ProbeError::new(code::DISCONNECTED, "会话已关闭。"));
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Ask OpenOCD to exit. The reply may never come; errors are ignored.
    pub fn shutdown(&mut self) {
        if self.broken.is_none() {
            let _ = self.command_with_timeout("shutdown", Duration::from_millis(800));
        }
        self.abort();
    }
}
