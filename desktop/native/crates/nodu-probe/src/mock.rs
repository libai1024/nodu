// SPDX-License-Identifier: MIT
//! A fake OpenOCD for tests: the Tcl protocol over TCP in front of a fake memory,
//! plus RTT servers. Enabled for this crate's tests and by the `mock` feature.
//!
//! [`fake_openocd_main`] turns a process into a stand-in OpenOCD executable that
//! accepts the arguments [`crate::Launch::session_args`] produces.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::rtt::{MAX_RTT_CHANNELS, RTT_DESCRIPTOR, RTT_HEADER};
use crate::tcl::{self, TERMINATOR};

/// Misbehaviour to inject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Wait before answering commands that start with `prefix`.
    Delay { prefix: String, delay: Duration },
    /// Close the connection instead of answering commands that start with `prefix`.
    Drop { prefix: String },
    /// `read_memory` touching `[start, end)` fails like a target that stopped answering.
    ReadError { start: u32, end: u32 },
    /// Keep running after `shutdown`.
    IgnoreShutdown,
}

#[derive(Default)]
struct State {
    regions: Vec<(u32, Vec<u8>)>,
    commands: Vec<String>,
    faults: Vec<Fault>,
    rtt_setup: Option<(u32, u32)>,
    rtt_block: Option<u32>,
    rtt_servers: Vec<u16>,
    rtt_up: VecDeque<Vec<u8>>,
    rtt_down: Vec<u8>,
    shutdown: bool,
}

impl State {
    fn byte(&self, address: u64) -> Option<u8> {
        self.regions.iter().find_map(|(start, data)| {
            let offset = address.checked_sub(u64::from(*start))?;
            data.get(usize::try_from(offset).ok()?).copied()
        })
    }

    fn word(&self, address: u64) -> Option<u32> {
        Some(u32::from_le_bytes([
            self.byte(address)?,
            self.byte(address + 1)?,
            self.byte(address + 2)?,
            self.byte(address + 3)?,
        ]))
    }

    fn c_string(&self, address: u32) -> Option<String> {
        if address == 0 {
            return None;
        }
        let mut bytes = Vec::new();
        for offset in 0..32u64 {
            let b = self.byte(u64::from(address) + offset)?;
            if b == 0 {
                break;
            }
            if !b.is_ascii_graphic() && b != b' ' {
                return None;
            }
            bytes.push(b);
        }
        (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned())
    }

    fn format_rtt_channels(&self, block: u32) -> String {
        let base = u64::from(block);
        let (Some(up), Some(down)) = (self.word(base + 16), self.word(base + 20)) else {
            return "Channels: up=1, down=1\nUp-channels:\n0: Terminal 1024 0\nDown-channels:\n0: Terminal 16 0\n".into();
        };
        if up == 0 && down == 0 {
            return "Channels: up=1, down=1\nUp-channels:\n0: Terminal 1024 0\nDown-channels:\n0: Terminal 16 0\n".into();
        }
        if up > MAX_RTT_CHANNELS || down > MAX_RTT_CHANNELS {
            return "rtt: Control block not available".into();
        }
        let mut out = format!("Channels: up={up}, down={down}\nUp-channels:\n");
        for index in 0..up {
            let at = base + u64::from(RTT_HEADER + index * RTT_DESCRIPTOR);
            let (Some(name_ptr), Some(size), Some(flags)) =
                (self.word(at), self.word(at + 8), self.word(at + 20))
            else {
                return "rtt: Control block not available".into();
            };
            let name = self
                .c_string(name_ptr)
                .unwrap_or_else(|| "Terminal".to_string());
            let _ = writeln!(out, "{index}: {name} {size} {flags}");
        }
        out.push_str("Down-channels:\n");
        for index in 0..down {
            let at = base + u64::from(RTT_HEADER + (up + index) * RTT_DESCRIPTOR);
            let (Some(name_ptr), Some(size), Some(flags)) =
                (self.word(at), self.word(at + 8), self.word(at + 20))
            else {
                return "rtt: Control block not available".into();
            };
            let name = self
                .c_string(name_ptr)
                .unwrap_or_else(|| "Terminal".to_string());
            let _ = writeln!(out, "{index}: {name} {size} {flags}");
        }
        out
    }

    fn set(&mut self, address: u64, value: u8) -> bool {
        for (start, data) in &mut self.regions {
            if let Some(slot) = address
                .checked_sub(u64::from(*start))
                .and_then(|o| data.get_mut(usize::try_from(o).ok()?))
            {
                *slot = value;
                return true;
            }
        }
        false
    }

    fn read_error(&self, start: u64, end: u64) -> bool {
        self.faults.iter().any(|f| matches!(f, Fault::ReadError { start: s, end: e } if start < u64::from(*e) && end > u64::from(*s)))
    }
}

enum Reply {
    Text(String),
    Close,
}

/// A fake OpenOCD Tcl server running on background threads.
#[derive(Debug)]
pub struct MockOpenOcd {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("commands", &self.commands.len())
            .finish_non_exhaustive()
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().expect("mock openocd state lock poisoned")
}

impl MockOpenOcd {
    /// Serve on a free local port. `regions` are `(start address, initial bytes)`.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if binding a localhost port fails.
    pub fn start(regions: Vec<(u32, Vec<u8>)>) -> std::io::Result<Self> {
        Self::bind(SocketAddr::from(([127, 0, 0, 1], 0)), regions)
    }

    /// Serve on `address` with initial memory `regions`.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if binding `address` fails.
    pub fn bind(address: SocketAddr, regions: Vec<(u32, Vec<u8>)>) -> std::io::Result<Self> {
        Self::bind_with_faults(address, regions, Vec::new())
    }

    /// Like [`MockOpenOcd::bind`], with faults active before the first connection.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if binding `address` fails.
    pub fn bind_with_faults(
        address: SocketAddr,
        regions: Vec<(u32, Vec<u8>)>,
        faults: Vec<Fault>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let state = Arc::new(Mutex::new(State {
            regions,
            faults,
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (state, stop) = (state.clone(), stop.clone());
            thread::spawn(move || accept_loop(&listener, &state, &stop))
        };
        Ok(Self {
            address,
            state,
            stop,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Every command received, in order.
    #[must_use]
    pub fn commands(&self) -> Vec<String> {
        lock(&self.state).commands.clone()
    }

    pub fn add_fault(&self, fault: Fault) {
        lock(&self.state).faults.push(fault);
    }

    pub fn clear_faults(&self) {
        lock(&self.state).faults.clear();
    }

    #[must_use]
    pub fn peek(&self, address: u32, len: usize) -> Option<Vec<u8>> {
        let state = lock(&self.state);
        (0..len as u64)
            .map(|i| state.byte(u64::from(address) + i))
            .collect()
    }

    pub fn poke(&self, address: u32, bytes: &[u8]) {
        let mut state = lock(&self.state);
        for (i, b) in bytes.iter().enumerate() {
            state.set(u64::from(address) + i as u64, *b);
        }
    }

    /// Queue target output for the RTT client; each chunk is sent with a separate write.
    pub fn rtt_send(&self, chunk: &[u8]) {
        lock(&self.state).rtt_up.push_back(chunk.to_vec());
    }

    /// Bytes the RTT client sent towards the target.
    #[must_use]
    pub fn rtt_received(&self) -> Vec<u8> {
        lock(&self.state).rtt_down.clone()
    }

    #[must_use]
    pub fn rtt_servers(&self) -> Vec<u16> {
        lock(&self.state).rtt_servers.clone()
    }

    #[must_use]
    pub fn is_shutdown(&self) -> bool {
        lock(&self.state).shutdown
    }

    /// Block until `shutdown` arrives or `timeout` passes.
    #[must_use]
    pub fn wait_shutdown(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.is_shutdown() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        self.is_shutdown()
    }
}

impl Drop for MockOpenOcd {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn accept_loop(listener: &TcpListener, state: &Arc<Mutex<State>>, stop: &Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) && !lock(state).shutdown {
        match listener.accept() {
            Ok((stream, _)) => {
                let (state, stop) = (state.clone(), stop.clone());
                thread::spawn(move || serve(stream, &state, &stop));
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
            Err(_) => break,
        }
    }
}

fn serve(mut stream: TcpStream, state: &Arc<Mutex<State>>, stop: &Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
    let mut pending = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        while let Some(at) = pending.iter().position(|b| *b == TERMINATOR) {
            let frame: Vec<u8> = pending.drain(..=at).collect();
            let command = String::from_utf8_lossy(&frame[..at]).into_owned();
            let (delay, drop) = {
                let mut s = lock(state);
                s.commands.push(command.clone());
                let delay = s.faults.iter().find_map(|f| match f {
                    Fault::Delay { prefix, delay } if command.starts_with(prefix.as_str()) => {
                        Some(*delay)
                    }
                    _ => None,
                });
                let drop = s.faults.iter().any(
                    |f| matches!(f, Fault::Drop { prefix } if command.starts_with(prefix.as_str())),
                );
                (delay, drop)
            };
            if drop {
                return;
            }
            if let Some(delay) = delay {
                thread::sleep(delay);
            }
            let reply = handle(state, stop, &command);
            match reply {
                Reply::Text(text) => {
                    let mut out = text.into_bytes();
                    out.push(TERMINATOR);
                    if stream.write_all(&out).is_err() {
                        return;
                    }
                }
                Reply::Close => return,
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => pending.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(_) => return,
        }
    }
}

fn handle(state: &Arc<Mutex<State>>, stop: &Arc<AtomicBool>, command: &str) -> Reply {
    let mut s = lock(state);
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let text = match tokens.as_slice() {
        ["read_memory", address, width, count] => {
            let (Some(address), Some(width), Some(count)) =
                (tcl::number(address), tcl::number(width), tcl::number(count))
            else {
                return Reply::Text("read_memory: invalid arguments".into());
            };
            let size = width / 8;
            if !matches!(width, 8 | 16 | 32 | 64) {
                return Reply::Text("invalid width, must be 8, 16, 32 or 64".into());
            }
            if count > 65536 {
                return Reply::Text(
                    "read_memory: too large read request, exeeds 64K elements".into(),
                );
            }
            let Some(end) = address.checked_add(count * size) else {
                return Reply::Text("read_memory: addr + count wraps to zero".into());
            };
            if s.read_error(address, end) {
                return Reply::Text("read_memory: failed to read memory".into());
            }
            let mut values = Vec::new();
            for i in 0..count {
                let at = address + i * size;
                let bytes: Option<Vec<u8>> = (0..size).map(|b| s.byte(at + b)).collect();
                let Some(bytes) = bytes else {
                    return Reply::Text("read_memory: failed to read memory".into());
                };
                let value = bytes
                    .iter()
                    .rev()
                    .fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
                values.push(format!("0x{value:x}"));
            }
            values.join(" ")
        }
        ["write_memory", address, width, ..] => {
            let (Some(address), Some(width)) = (tcl::number(address), tcl::number(width)) else {
                return Reply::Text("write_memory: invalid arguments".into());
            };
            let list = command
                .split_once('{')
                .and_then(|(_, rest)| rest.strip_suffix('}'))
                .unwrap_or("");
            let size = width / 8;
            for (i, token) in list.split_whitespace().enumerate() {
                let Some(value) = tcl::number(token) else {
                    return Reply::Text("write_memory: invalid value".into());
                };
                for b in 0..size {
                    let at = (i as u64)
                        .checked_mul(size)
                        .and_then(|o| address.checked_add(o + b));
                    if !at.is_some_and(|at| s.set(at, (value >> (8 * b)).to_le_bytes()[0])) {
                        return Reply::Text("write_memory: failed to write memory".into());
                    }
                }
            }
            String::new()
        }
        ["rtt", "setup", address, size, ..] => {
            let address = tcl::number(address).and_then(|a| u32::try_from(a).ok());
            let size = tcl::number(size).and_then(|n| u32::try_from(n).ok());
            s.rtt_setup = address.zip(size);
            s.rtt_block = None;
            String::new()
        }
        ["rtt", "start"] => {
            s.rtt_block = None;
            if let Some((address, size)) = s.rtt_setup {
                let id = tcl::RTT_ID.as_bytes();
                let end =
                    (u64::from(address) + u64::from(size)).saturating_sub(id.len() as u64 - 1);
                s.rtt_block = (u64::from(address)..end)
                    .find(|at| {
                        id.iter()
                            .enumerate()
                            .all(|(i, &b)| s.byte(at + i as u64) == Some(b))
                    })
                    .and_then(|at| u32::try_from(at).ok());
            }
            String::new()
        }
        ["rtt", "channels"] => match s.rtt_block {
            Some(block) => s.format_rtt_channels(block),
            None => "rtt: Control block not available".into(),
        },
        ["rtt", "server", "start", port, _channel] => {
            let Some(port) = tcl::number(port).and_then(|p| u16::try_from(p).ok()) else {
                return Reply::Text("invalid port".into());
            };
            match TcpListener::bind(("127.0.0.1", port)) {
                Ok(listener) => {
                    s.rtt_servers.push(port);
                    let (state, stop) = (state.clone(), stop.clone());
                    thread::spawn(move || rtt_server(&listener, port, &state, &stop));
                    String::new()
                }
                Err(e) => format!("couldn't bind rtt to socket on port {port}: {e}"),
            }
        }
        ["rtt", "server", "stop", port] => {
            let port = tcl::number(port).unwrap_or(0);
            s.rtt_servers.retain(|p| u64::from(*p) != port);
            String::new()
        }
        ["rtt", "stop" | "polling_interval", ..] | [] => String::new(),
        ["shutdown"] => {
            if s.faults.contains(&Fault::IgnoreShutdown) {
                return Reply::Text(String::new());
            }
            s.shutdown = true;
            return Reply::Close;
        }
        [name, ..] => format!("invalid command name \"{name}\""),
    };
    Reply::Text(text)
}

fn rtt_server(
    listener: &TcpListener,
    port: u16,
    state: &Arc<Mutex<State>>,
    stop: &Arc<AtomicBool>,
) {
    let _ = listener.set_nonblocking(true);
    let active = |s: &State| s.rtt_servers.contains(&port) && !s.shutdown;
    let mut client: Option<TcpStream> = None;
    let mut chunk = [0u8; 1024];
    while !stop.load(Ordering::Relaxed) && active(&lock(state)) {
        if client.is_none() {
            if let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_millis(5)));
                client = Some(stream);
            } else {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
        }
        let Some(stream) = client.as_mut() else {
            continue;
        };
        let next = lock(state).rtt_up.pop_front();
        if let Some(bytes) = next {
            if stream.write_all(&bytes).is_err() {
                client = None;
                continue;
            }
            let _ = stream.flush();
            thread::sleep(Duration::from_millis(5));
        }
        match stream.read(&mut chunk) {
            Ok(0) => client = None,
            Ok(n) => lock(state).rtt_down.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(_) => client = None,
        }
    }
}

/// Default fake RAM content: byte `i` of RAM is `i * 7 mod 256`.
#[must_use]
pub fn fake_ram_byte(offset: usize) -> u8 {
    offset.to_le_bytes()[0].wrapping_mul(7)
}

/// Run as a stand-in OpenOCD executable until `shutdown`; returns the exit code.
///
/// Reads `-c "tcl_port N"` and requires `-c init`. Memory: RAM `0x2000_0000`
/// (20 `KiB`, [`fake_ram_byte`]) and Flash `0x0800_0000` (64 `KiB` of `0xff`).
/// Environment: `NODU_FAKE_OPENOCD_FAIL` = `target` | `probe` | `port` exits like a
/// failed `init`; `NODU_FAKE_OPENOCD_CHILD_PID` = path starts `/bin/sleep 30` in the
/// same process group and writes its pid there; `NODU_FAKE_OPENOCD_IGNORE_SHUTDOWN=1`;
/// `NODU_FAKE_OPENOCD_LOG` = path receives the arguments and every Tcl command.
#[must_use]
pub fn fake_openocd_main(args: &[String]) -> i32 {
    let commands: Vec<&str> = args
        .windows(2)
        .filter(|w| w[0] == "-c")
        .map(|w| w[1].as_str())
        .collect();
    let port = commands
        .iter()
        .find_map(|c| c.strip_prefix("tcl_port "))
        .and_then(|p| p.trim().parse::<u16>().ok());
    let (Some(port), true) = (port, commands.contains(&"init")) else {
        eprintln!("Error: fake openocd needs -c \"tcl_port N\" and -c init");
        return 2;
    };
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    match env("NODU_FAKE_OPENOCD_FAIL").as_deref() {
        Some("target") => {
            eprintln!(
                "Info : Target voltage: 3.245\nError: init mode failed (unable to connect to the target)"
            );
            return 1;
        }
        Some("probe") => {
            eprintln!("Error: open failed");
            return 1;
        }
        Some("port") => {
            eprintln!("Error: couldn't bind tcl to socket on port {port}: Address already in use");
            return 1;
        }
        _ => {}
    }
    let _child = env("NODU_FAKE_OPENOCD_CHILD_PID").and_then(|path| {
        let child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .ok()?;
        std::fs::write(path, child.id().to_string()).ok()?;
        Some(child)
    });
    let faults = if env("NODU_FAKE_OPENOCD_IGNORE_SHUTDOWN").is_some() {
        vec![Fault::IgnoreShutdown]
    } else {
        Vec::new()
    };
    let ram: Vec<u8> = (0..20 * 1024).map(fake_ram_byte).collect();
    let mock = match MockOpenOcd::bind_with_faults(
        SocketAddr::from(([127, 0, 0, 1], port)),
        vec![(0x2000_0000, ram), (0x0800_0000, vec![0xff; 64 * 1024])],
        faults,
    ) {
        Ok(mock) => mock,
        Err(e) => {
            eprintln!("Error: couldn't bind tcl to socket on port {port}: {e}");
            return 1;
        }
    };
    eprintln!("Info : Listening on port {port} for tcl connections");
    let log = env("NODU_FAKE_OPENOCD_LOG");
    let write_log = |mock: &MockOpenOcd| {
        if let Some(path) = &log {
            let mut text = format!("ARGS {}\n", args.join("\u{1f}"));
            for command in mock.commands() {
                let _ = writeln!(text, "CMD {command}");
            }
            let _ = std::fs::write(path, text);
        }
    };
    while !mock.wait_shutdown(Duration::from_millis(100)) {
        write_log(&mock);
    }
    write_log(&mock);
    eprintln!("shutdown command invoked");
    0
}
