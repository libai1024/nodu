// SPDX-License-Identifier: MIT
//! RTT through OpenOCD's RTT TCP server: raw bytes in both directions.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::error::{ProbeError, Result, code};
use crate::memory::{MemoryMap, Region};
use crate::tcl::{RTT_ID, RttChannels};

/// Parameters for [`crate::Session::rtt_open`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RttOptions {
    /// RAM range OpenOCD searches for the `"SEGGER RTT"` control block.
    pub search: Region,
    /// Up/down channel pair bridged to the TCP stream.
    pub channel: u32,
    /// `rtt polling_interval` in milliseconds; `None` keeps OpenOCD's default (100 ms).
    pub polling_ms: Option<u32>,
    /// Time allowed for `rtt start` to scan `search`.
    pub start_timeout: Duration,
}

impl RttOptions {
    #[must_use]
    pub fn new(search: Region) -> Self {
        Self {
            search,
            channel: 0,
            polling_ms: Some(20),
            start_timeout: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownAccess {
    Active,
    Inactive,
}

/// One RTT channel. Bytes pass through unchanged: decoding (UTF-8, GBK) is the caller's job,
/// and a multi-byte character split across reads arrives intact once both reads are joined.
#[derive(Debug)]
pub struct RttChannel {
    stream: TcpStream,
    port: u16,
    channel: u32,
    channels: RttChannels,
    down_access: DownAccess,
}

impl RttChannel {
    pub(crate) fn connect(
        port: u16,
        channel: u32,
        channels: RttChannels,
        down_access: DownAccess,
        timeout: Duration,
    ) -> Result<Self> {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let deadline = Instant::now() + timeout;
        loop {
            match TcpStream::connect_timeout(&address, Duration::from_millis(300)) {
                Ok(stream) => {
                    let _ = stream.set_nodelay(true);
                    return Ok(Self {
                        stream,
                        port,
                        channel,
                        channels,
                        down_access,
                    });
                }
                Err(e) if Instant::now() >= deadline => {
                    return Err(ProbeError::new(
                        code::DISCONNECTED,
                        format!("无法连接 OpenOCD 的 RTT 端口 {port}：{e}"),
                    ));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(30)),
            }
        }
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn channel(&self) -> u32 {
        self.channel
    }

    /// Channels listed by `rtt channels` when the stream was opened.
    #[must_use]
    pub fn channels(&self) -> &RttChannels {
        &self.channels
    }

    /// True when the target configured a non-zero down (host-to-target) buffer for this channel.
    #[must_use]
    pub fn can_write(&self) -> bool {
        self.down_access == DownAccess::Active
    }

    /// Read target output. `Ok(0)` means nothing arrived within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns [`code::DISCONNECTED`] when the RTT TCP bridge closes or fails.
    pub fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> Result<usize> {
        let _ = self
            .stream
            .set_read_timeout(Some(timeout.max(Duration::from_millis(1))));
        match self.stream.read(buffer) {
            Ok(0) if !buffer.is_empty() => {
                Err(ProbeError::new(code::DISCONNECTED, "RTT 连接已关闭。"))
            }
            Ok(n) => Ok(n),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                Ok(0)
            }
            Err(e) => Err(ProbeError::new(
                code::DISCONNECTED,
                format!("RTT 连接中断：{e}"),
            )),
        }
    }

    /// Send bytes to the target's down buffer. OpenOCD drops what does not fit.
    ///
    /// # Errors
    ///
    /// Returns [`code::WRITE_FAILED`] when the channel has no active down buffer (`size == 0`),
    /// or [`code::DISCONNECTED`] on TCP write failure.
    pub fn write_all(&mut self, data: &[u8]) -> Result<()> {
        if !self.can_write() {
            return Err(ProbeError::new(
                code::WRITE_FAILED,
                format!(
                    "RTT 下行通道 {} 未启用（缓冲区未配置或大小为 0），无法向目标发送数据。",
                    self.channel
                ),
            ));
        }
        let _ = self.stream.set_write_timeout(Some(Duration::from_secs(2)));
        self.stream
            .write_all(data)
            .map_err(|e| ProbeError::new(code::DISCONNECTED, format!("RTT 发送失败：{e}")))
    }

    /// A second handle on the same stream, for a reader thread.
    ///
    /// # Errors
    ///
    /// Returns [`code::IO`] if cloning the underlying TCP socket fails.
    pub fn try_clone(&self) -> Result<Self> {
        let stream = self
            .stream
            .try_clone()
            .map_err(|e| ProbeError::io("复制 RTT 连接", &e))?;
        Ok(Self {
            stream,
            port: self.port,
            channel: self.channel,
            channels: self.channels.clone(),
            down_access: self.down_access,
        })
    }

    pub fn close(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Bytes before the first buffer descriptor: `acID[16]`, `MaxNumUpBuffers`, `MaxNumDownBuffers`.
pub const RTT_HEADER: u32 = 24;
/// Bytes per buffer descriptor on a 32-bit target.
pub const RTT_DESCRIPTOR: u32 = 24;
/// Channel counts above this are treated as a corrupt control block.
pub const MAX_RTT_CHANNELS: u32 = 32;

/// One buffer descriptor of a SEGGER-compatible control block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RttBuffer {
    pub index: u32,
    pub name: u32,
    pub buffer: u32,
    pub size: u32,
    pub write_offset: u32,
    pub read_offset: u32,
    pub flags: u32,
}

impl RttBuffer {
    /// OpenOCD treats a channel with a zero-size buffer as inactive.
    #[must_use]
    pub fn active(&self) -> bool {
        self.size > 0
    }
}

/// A control block read from the target and checked by [`check_control_block`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RttControlBlock {
    pub address: u32,
    /// Bytes from the ID to the end of the last descriptor.
    pub size: u32,
    pub up: Vec<RttBuffer>,
    pub down: Vec<RttBuffer>,
}

impl RttControlBlock {
    /// True when up-channel `channel` (target-to-host) exists and has `size > 0`.
    #[must_use]
    pub fn has_active_up(&self, channel: u32) -> bool {
        self.up.iter().any(|b| b.index == channel && b.active())
    }

    /// True when down-channel `channel` (host-to-target) exists and has `size > 0`.
    #[must_use]
    pub fn has_active_down(&self, channel: u32) -> bool {
        self.down.iter().any(|b| b.index == channel && b.active())
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn not_found(address: u32, why: &str) -> ProbeError {
    ProbeError::new(
        code::RTT_NOT_FOUND,
        format!("0x{address:08x} 处的 RTT 控制块无效：{why}，没有启动 RTT。"),
    )
}

/// Check the 24-byte header (ID and channel counts); returns `(up, down)`.
///
/// # Errors
///
/// Returns [`code::RTT_NOT_FOUND`] when the `"SEGGER RTT"` signature is missing or channel
/// counts are zero or exceed [`MAX_RTT_CHANNELS`].
pub fn control_block_channels(address: u32, header: &[u8]) -> Result<(u32, u32)> {
    if header.len() < RTT_HEADER as usize || &header[..RTT_ID.len()] != RTT_ID.as_bytes() {
        return Err(not_found(
            address,
            "标识不是 \"SEGGER RTT\"（固件可能尚未初始化 RTT）",
        ));
    }
    let (up, down) = (word(header, 16), word(header, 20));
    if up > MAX_RTT_CHANNELS || down > MAX_RTT_CHANNELS || up + down == 0 {
        return Err(not_found(
            address,
            &format!("通道数异常（上行 {up}、下行 {down}）"),
        ));
    }
    Ok((up, down))
}

/// Parse a whole control block and require every active buffer, with its read and
/// write offsets, to lie in `memory.ram` outside the control block itself.
///
/// # Errors
///
/// Returns [`code::RTT_NOT_FOUND`] when the header, offsets or overlap checks fail,
/// or [`code::NOT_IN_RAM`] when the block or any active buffer lies outside `memory.ram`.
pub fn check_control_block(
    address: u32,
    bytes: &[u8],
    memory: &MemoryMap,
) -> Result<RttControlBlock> {
    let (up, down) = control_block_channels(address, bytes)?;
    let size = RTT_HEADER + RTT_DESCRIPTOR * (up + down);
    if bytes.len() < size as usize {
        return Err(not_found(address, "数据不完整"));
    }
    if !memory.in_ram(u64::from(address), u64::from(size)) {
        return Err(ProbeError::new(
            code::NOT_IN_RAM,
            format!("RTT 控制块 0x{address:08x}（{size} 字节）不在 RAM 内，没有启动 RTT。"),
        ));
    }
    let block = (u64::from(address), u64::from(address) + u64::from(size));
    let mut parsed = (Vec::new(), Vec::new());
    for slot in 0..up + down {
        let at = (RTT_HEADER + RTT_DESCRIPTOR * slot) as usize;
        let (direction, index) = if slot < up {
            ("上行", slot)
        } else {
            ("下行", slot - up)
        };
        let buffer = RttBuffer {
            index,
            name: word(bytes, at),
            buffer: word(bytes, at + 4),
            size: word(bytes, at + 8),
            write_offset: word(bytes, at + 12),
            read_offset: word(bytes, at + 16),
            flags: word(bytes, at + 20),
        };
        if buffer.active() {
            let (start, end) = (
                u64::from(buffer.buffer),
                u64::from(buffer.buffer) + u64::from(buffer.size),
            );
            if !memory.in_ram(start, u64::from(buffer.size)) {
                return Err(ProbeError::new(
                    code::NOT_IN_RAM,
                    format!(
                        "RTT {direction}通道 {index} 的缓冲区 0x{:08x}（{} 字节）不在 RAM 内，没有启动 RTT。",
                        buffer.buffer, buffer.size
                    ),
                ));
            }
            if start < block.1 && end > block.0 {
                return Err(not_found(
                    address,
                    &format!("{direction}通道 {index} 的缓冲区与控制块重叠"),
                ));
            }
            if buffer.write_offset >= buffer.size || buffer.read_offset >= buffer.size {
                return Err(not_found(
                    address,
                    &format!("{direction}通道 {index} 的读写位置超出缓冲区"),
                ));
            }
        }
        if slot < up {
            parsed.0.push(buffer);
        } else {
            parsed.1.push(buffer);
        }
    }
    Ok(RttControlBlock {
        address,
        size,
        up: parsed.0,
        down: parsed.1,
    })
}
