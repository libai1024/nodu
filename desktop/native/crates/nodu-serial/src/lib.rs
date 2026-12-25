// SPDX-License-Identifier: MIT
//! Serial transport for the nodu device service.
//!
//! `Transport` is the byte-level contract `nodu-repl` works against; tests plug
//! `MemoryTransport` (or `nodu-mockboard`) in behind it. `SerialTransport`
//! adapts a `serialport` handle and mirrors the Python worker's
//! `BufferedSerial` (an `unread` byte that is returned before real reads).

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nodu_protocol::SerialPortInfo;

/// Byte-level serial contract used by `nodu-repl`.
pub trait Transport: Send {
    /// Bytes currently buffered without blocking.
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if querying the underlying port's readable byte count fails.
    fn in_waiting(&mut self) -> io::Result<usize>;
    /// Read up to `buf.len()` bytes; may return fewer, never blocks past the
    /// transport timeout.
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if reading from the transport fails for a non-timeout reason.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    /// Writes every byte in `buf` to the transport.
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if the transport cannot write the entire buffer.
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()>;
    /// Flushes any buffered outbound bytes to the device.
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if flushing the underlying port fails.
    fn flush(&mut self) -> io::Result<()>;
    /// Drop any buffered input (used after Ctrl-C so the raw-REPL banner is
    /// found cleanly).
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if clearing the underlying port's input buffer fails.
    fn reset_input_buffer(&mut self) -> io::Result<()>;
    /// Reconfigures the transport's baud rate to `baud`.
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if the port rejects `baud` or reconfiguration fails.
    fn set_baud_rate(&mut self, baud: u32) -> io::Result<()>;
    /// Push `data` back so the next reads return it first (used to put back
    /// bytes consumed past an end marker).
    ///
    /// Infallible by design: implementations only prepend already-received
    /// bytes into an in-memory pushback buffer without performing device I/O.
    fn unread(&mut self, data: &[u8]);
    /// Sets the DTR control line state (`true` asserts the line).
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if driving DTR on the underlying port fails.
    fn set_dtr(&mut self, level: bool) -> io::Result<()>;
    /// Sets the RTS control line state (`true` asserts the line).
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if driving RTS on the underlying port fails.
    fn set_rts(&mut self, level: bool) -> io::Result<()>;
}

/// `serialport`-backed transport with an `unread` pushback buffer.
#[derive(Debug)]
pub struct SerialTransport {
    inner: Box<dyn serialport::SerialPort>,
    pushback: VecDeque<u8>,
}

impl SerialTransport {
    /// Open `path` at `baud` with exclusive access (POSIX) and a short read
    /// timeout; REPL code layers its own deadlines on top.
    ///
    /// # Errors
    ///
    /// Returns [`io::Error`] if `path` cannot be opened or configured at `baud`.
    pub fn open(path: &str, baud: u32) -> io::Result<Self> {
        let port = serialport::new(path, baud)
            .timeout(Duration::from_millis(50))
            .open()
            .map_err(io::Error::other)?;
        Ok(Self {
            inner: port,
            pushback: VecDeque::new(),
        })
    }

    pub fn into_inner(self) -> Box<dyn serialport::SerialPort> {
        self.inner
    }
}

impl Transport for SerialTransport {
    fn in_waiting(&mut self) -> io::Result<usize> {
        Ok(self.pushback.len() + self.inner.bytes_to_read().map_err(io::Error::other)? as usize)
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if !self.pushback.is_empty() {
            let n = buf.len().min(self.pushback.len());
            for slot in &mut buf[..n] {
                *slot = self.pushback.pop_front().unwrap_or_default();
            }
            return Ok(n);
        }
        match self.inner.read(buf) {
            // pyserial parity: a read timeout yields 0 bytes, not an error.
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(0),
            other => other,
        }
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        self.inner.write_all(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }

    fn reset_input_buffer(&mut self) -> io::Result<()> {
        self.pushback.clear();
        self.inner
            .clear(serialport::ClearBuffer::Input)
            .map_err(io::Error::other)
    }

    fn set_baud_rate(&mut self, baud: u32) -> io::Result<()> {
        self.inner.set_baud_rate(baud).map_err(io::Error::other)
    }

    fn unread(&mut self, data: &[u8]) {
        for &b in data.iter().rev() {
            self.pushback.push_front(b);
        }
    }

    fn set_dtr(&mut self, level: bool) -> io::Result<()> {
        self.inner
            .write_data_terminal_ready(level)
            .map_err(io::Error::other)
    }

    fn set_rts(&mut self, level: bool) -> io::Result<()> {
        self.inner
            .write_request_to_send(level)
            .map_err(io::Error::other)
    }
}

fn to_port_info(p: serialport::SerialPortInfo) -> SerialPortInfo {
    let (description, vid, pid, serial_number) = match &p.port_type {
        serialport::SerialPortType::UsbPort(usb) => (
            usb.product.clone().unwrap_or_else(|| p.port_name.clone()),
            Some(usb.vid),
            Some(usb.pid),
            usb.serial_number.clone(),
        ),
        other => (format!("{other:?}"), None, None, None),
    };
    SerialPortInfo {
        path: p.port_name,
        description,
        vid,
        pid,
        serial_number,
    }
}

/// Enumerate serial ports with USB VID/PID/serial where the OS reports them,
/// preserving OS enumeration errors instead of swallowing them.
///
/// # Errors
///
/// Returns [`io::Error`] if the OS serial-port enumeration call fails.
pub fn try_list_ports() -> io::Result<Vec<SerialPortInfo>> {
    let ports = serialport::available_ports().map_err(io::Error::other)?;
    Ok(ports.into_iter().map(to_port_info).collect())
}

/// List serial ports with USB VID/PID/serial where the OS reports them.
///
/// Retained as an infallible wrapper around [`try_list_ports`] for cross-crate
/// callers that degrade gracefully to an empty port list.
pub fn list_ports() -> Vec<SerialPortInfo> {
    try_list_ports().unwrap_or_default()
}

/// In-memory transport for tests: a script of chunks fed to reads, writes
/// recorded for inspection.
#[derive(Debug, Default, Clone)]
pub struct MemoryTransport {
    inner: Arc<Mutex<MemoryState>>,
}

#[derive(Debug, Default)]
struct MemoryState {
    rx: VecDeque<u8>,
    tx: Vec<u8>,
    pushback: VecDeque<u8>,
    closed: bool,
}

impl MemoryTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue bytes the next reads will return.
    pub fn feed(&self, data: &[u8]) {
        self.inner
            .lock()
            .expect("memory transport poisoned")
            .rx
            .extend(data.iter().copied());
    }

    /// Bytes the peer wrote so far.
    pub fn written(&self) -> Vec<u8> {
        self.inner
            .lock()
            .expect("memory transport poisoned")
            .tx
            .clone()
    }

    /// Drop everything written so far.
    pub fn clear_written(&self) {
        self.inner
            .lock()
            .expect("memory transport poisoned")
            .tx
            .clear();
    }
}

impl Transport for MemoryTransport {
    fn in_waiting(&mut self) -> io::Result<usize> {
        let s = self.inner.lock().expect("memory transport poisoned");
        Ok(s.pushback.len() + s.rx.len())
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut s = self.inner.lock().expect("memory transport poisoned");
        if s.closed {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"));
        }
        let mut n = 0;
        while n < buf.len() {
            if let Some(b) = s.pushback.pop_front().or_else(|| s.rx.pop_front()) {
                buf[n] = b;
                n += 1;
            } else {
                break;
            }
        }
        Ok(n)
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        let mut s = self.inner.lock().expect("memory transport poisoned");
        if s.closed {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"));
        }
        s.tx.extend_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn reset_input_buffer(&mut self) -> io::Result<()> {
        let mut s = self.inner.lock().expect("memory transport poisoned");
        s.pushback.clear();
        s.rx.clear();
        Ok(())
    }

    fn set_baud_rate(&mut self, _baud: u32) -> io::Result<()> {
        Ok(())
    }

    fn unread(&mut self, data: &[u8]) {
        let mut s = self.inner.lock().expect("memory transport poisoned");
        for &b in data.iter().rev() {
            s.pushback.push_front(b);
        }
    }

    fn set_dtr(&mut self, _level: bool) -> io::Result<()> {
        Ok(())
    }

    fn set_rts(&mut self, _level: bool) -> io::Result<()> {
        Ok(())
    }
}
