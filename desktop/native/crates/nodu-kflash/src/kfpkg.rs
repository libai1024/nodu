// SPDX-License-Identifier: MIT
// Ported from k210-studio nodu_firmware.py (MIT) — the two-entry KFPKG
// writer (`zipfile.ZipFile(w, ZIP_DEFLATED)` on a seekable file) and the
// strict `_validate_restore_package` reader. The upstream kflash 1.1.6
// `extractall` path is intentionally not reproduced.
// Source: k210-studio dc0aba3 desktop/scope-extension/resources/nodu_firmware.py

use std::fmt::Write as _;
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use flate2::{Decompress, FlushDecompress, Status};
use serde_json::{Value, json};

use crate::crc32::{Crc32, crc32};
use crate::deflate;
use crate::error::{FlashError, Result};
use crate::pyjson;

/// Hard upper bound on any single restore-package member (64 MiB).
pub const MAX_RESTORE_MEMBER_BYTES: u64 = 64 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

fn fw(message: impl Into<String>) -> FlashError {
    FlashError::firmware(message)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Localtime conversion equivalent to CPython `time.localtime(st.st_mtime)`,
/// then the DOS packing `zipfile.ZipInfo` applies.
fn dos_datetime(unix_seconds: i64) -> Option<(u16, u16)> {
    let utc = time::OffsetDateTime::from_unix_timestamp(unix_seconds).ok()?;
    let offset = time::UtcOffset::current_local_offset().ok()?;
    let dt = utc.to_offset(offset);
    let year = dt.year();
    // Python strict_timestamps: ValueError for pre-1980; clamp post-2107.
    if year < 1980 {
        return None;
    }
    let (year, mon, day, hour, min, sec) = if year > 2107 {
        (2107i32, 12u8, 31u8, 23u8, 59u8, 58u8)
    } else {
        (
            year,
            dt.month() as u8,
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second(),
        )
    };
    let year_offset = u16::try_from(year - 1980).ok()?;
    let dostime = (u16::from(hour) << 11) | (u16::from(min) << 5) | (u16::from(sec) / 2);
    let dosdate = (year_offset << 9) | (u16::from(mon) << 5) | u16::from(day);
    Some((dostime, dosdate))
}

/// One member of a generated package; mirrors `ZipInfo.from_file` fields.
#[derive(Debug)]
pub struct Member {
    pub name: String,
    pub dostime: u16,
    pub dosdate: u16,
    /// `ZipInfo.external_attr` — `(st_mode & 0xFFFF) << 16` on POSIX; on
    /// non-Unix hosts it carries a canonical regular-file mode (0o444/0o644),
    /// not an inferred Windows ACL mapping.
    pub external_attr: u32,
    /// Already-raw (pre-compression) member bytes.
    pub data: Vec<u8>,
}

/// `archive.write(source, source.name)` for a regular file.
///
/// # Errors
///
/// Returns an error if reading metadata or bytes from `path` fails or if the
/// file's modification timestamp precedes 1980.
pub fn member_from_file(path: &Path) -> Result<Member> {
    let meta = fs::metadata(path).map_err(FlashError::from)?;
    #[cfg(unix)]
    let mtime = meta.mtime();
    #[cfg(not(unix))]
    let mtime = i64::try_from(
        meta.modified()
            .map_err(FlashError::from)?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| fw("zipfile does not support timestamps before 1980"))?
            .as_secs(),
    )
    .map_err(|_| fw("File modification time is out of range."))?;
    let (dostime, dosdate) =
        dos_datetime(mtime).ok_or_else(|| fw("zipfile does not support timestamps before 1980"))?;
    #[cfg(unix)]
    let mode = meta.mode() & 0xFFFF;
    #[cfg(not(unix))]
    let mode = if meta.permissions().readonly() {
        0o100_444
    } else {
        0o100_644
    };
    let data = fs::read(path).map_err(FlashError::from)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Member {
        name,
        dostime,
        dosdate,
        external_attr: mode << 16,
        data,
    })
}

/// `archive.writestr('flash-list.json', compact)` — `ZipInfo(filename,
/// date_time=time.localtime(time.time())[:6])`, external_attr `0o600<<16`.
fn member_writestr(name: &str, data: Vec<u8>) -> Result<Member> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let (dostime, dosdate) =
        dos_datetime(now).ok_or_else(|| fw("zipfile does not support timestamps before 1980"))?;
    Ok(Member {
        name: name.to_string(),
        dostime,
        dosdate,
        external_attr: 0o600 << 16,
        data,
    })
}

/// Byte-identical `zipfile.ZipFile(file, 'w', ZIP_DEFLATED)` on a seekable
/// POSIX file: local headers with real CRC/sizes rewritten in place (no data
/// descriptors), central directory with `create_system=3`, EOCD, no comment.
///
/// # Errors
///
/// Returns an error if deflating a member fails, any ZIP32 header field bound
/// is exceeded, or writing to `out` fails.
pub fn write_package(mut out: impl Write, members: &[Member]) -> Result<()> {
    struct Central {
        dostime: u16,
        dosdate: u16,
        crc: u32,
        csize: u32,
        usize_: u32,
        name: Vec<u8>,
        name_len: u16,
        external_attr: u32,
        offset: u32,
    }
    let mut central = Vec::with_capacity(members.len());
    let mut offset: u64 = 0;
    let mut written: Vec<u8> = Vec::new();
    for member in members {
        let name = member.name.as_bytes();
        let name_len = u16::try_from(name.len())
            .map_err(|_| fw("KFPKG member filename exceeds ZIP32 limit."))?;
        let crc = crc32(&member.data);
        let packed = deflate::deflate(&member.data)
            .map_err(|e| fw("Failed to deflate KFPKG member.").with_source(e))?;
        let csize = u32::try_from(packed.len())
            .map_err(|_| fw("KFPKG compressed member exceeds ZIP32 limit."))?;
        let usize_ = u32::try_from(member.data.len())
            .map_err(|_| fw("KFPKG member exceeds ZIP32 limit."))?;
        let entry_offset =
            u32::try_from(offset).map_err(|_| fw("KFPKG member offset exceeds ZIP32 limit."))?;
        let mut header = Vec::with_capacity(30 + name.len());
        header.extend_from_slice(b"PK\x03\x04");
        header.extend_from_slice(&20u16.to_le_bytes()); // version needed
        header.extend_from_slice(&0u16.to_le_bytes()); // flag_bits
        header.extend_from_slice(&8u16.to_le_bytes()); // ZIP_DEFLATED
        header.extend_from_slice(&member.dostime.to_le_bytes());
        header.extend_from_slice(&member.dosdate.to_le_bytes());
        header.extend_from_slice(&crc.to_le_bytes());
        header.extend_from_slice(&csize.to_le_bytes());
        header.extend_from_slice(&usize_.to_le_bytes());
        header.extend_from_slice(&name_len.to_le_bytes());
        header.extend_from_slice(&0u16.to_le_bytes()); // extra len
        header.extend_from_slice(name);
        written.extend_from_slice(&header);
        written.extend_from_slice(&packed);
        central.push(Central {
            dostime: member.dostime,
            dosdate: member.dosdate,
            crc,
            csize,
            usize_,
            name: name.to_vec(),
            name_len,
            external_attr: member.external_attr,
            offset: entry_offset,
        });
        offset += (30 + name.len()) as u64 + u64::from(csize);
    }
    let central_offset = u32::try_from(offset)
        .map_err(|_| fw("KFPKG central directory offset exceeds ZIP32 limit."))?;
    let mut central_bytes = Vec::new();
    for c in &central {
        central_bytes.extend_from_slice(b"PK\x01\x02");
        central_bytes.extend_from_slice(&(0x14u16 | (3 << 8)).to_le_bytes()); // made by zipfile/POSIX
        central_bytes.extend_from_slice(&20u16.to_le_bytes()); // needed
        central_bytes.extend_from_slice(&0u16.to_le_bytes()); // flags
        central_bytes.extend_from_slice(&8u16.to_le_bytes()); // deflate
        central_bytes.extend_from_slice(&c.dostime.to_le_bytes());
        central_bytes.extend_from_slice(&c.dosdate.to_le_bytes());
        central_bytes.extend_from_slice(&c.crc.to_le_bytes());
        central_bytes.extend_from_slice(&c.csize.to_le_bytes());
        central_bytes.extend_from_slice(&c.usize_.to_le_bytes());
        central_bytes.extend_from_slice(&c.name_len.to_le_bytes());
        central_bytes.extend_from_slice(&0u16.to_le_bytes()); // extra
        central_bytes.extend_from_slice(&0u16.to_le_bytes()); // comment
        central_bytes.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central_bytes.extend_from_slice(&0u16.to_le_bytes()); // internal attr
        central_bytes.extend_from_slice(&c.external_attr.to_le_bytes());
        central_bytes.extend_from_slice(&c.offset.to_le_bytes());
        central_bytes.extend_from_slice(&c.name);
    }
    let entry_count =
        u16::try_from(central.len()).map_err(|_| fw("KFPKG member count exceeds ZIP32 limit."))?;
    let central_size = u32::try_from(central_bytes.len())
        .map_err(|_| fw("KFPKG central directory exceeds ZIP32 limit."))?;
    written.extend_from_slice(&central_bytes);
    written.extend_from_slice(b"PK\x05\x06");
    written.extend_from_slice(&0u16.to_le_bytes()); // disk
    written.extend_from_slice(&0u16.to_le_bytes()); // central disk
    written.extend_from_slice(&entry_count.to_le_bytes());
    written.extend_from_slice(&entry_count.to_le_bytes());
    written.extend_from_slice(&central_size.to_le_bytes());
    written.extend_from_slice(&central_offset.to_le_bytes());
    written.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out.write_all(&written).map_err(FlashError::from)?;
    Ok(())
}

/// `make_restore_packages`' inner `with zipfile.ZipFile(...) as archive`:
/// `archive.write(source, source.name)` + the compact flash-list.json.
///
/// # Errors
///
/// Returns an error if reading `source` fails, timestamps precede 1980,
/// DEFLATE compression fails, or writing the ZIP archive to `out` fails.
pub fn write_restore_package(mut out: impl Write, source: &Path) -> Result<()> {
    let raw = member_from_file(source)?;
    let listing = member_writestr(
        "flash-list.json",
        pyjson::dumps_compact(&json!({
            "version": "0.1.0",
            "files": [{"address": "0x00000000", "bin": raw.name, "sha256Prefix": false}],
        }))
        .into_bytes(),
    )?;
    write_package(&mut out, &[raw, listing])
}

/// What the Python `except (...)` tuple wraps vs lets through.
enum InnerFail {
    /// `FirmwareError` — propagates unwrapped.
    Direct(FlashError),
    /// OSError/BadZipFile/UnicodeError/ValueError/RuntimeError/struct.error/
    /// zlib.error — wrapped as
    /// 'Restore package is unreadable or failed ZIP/JSON/CRC validation.'
    Wrapped(&'static str),
}

type InnerResult<T> = std::result::Result<T, InnerFail>;

fn direct<T>(e: FlashError) -> InnerResult<T> {
    Err(InnerFail::Direct(e))
}

fn wrapped<T>(cause: &'static str) -> InnerResult<T> {
    Err(InnerFail::Wrapped(cause))
}

struct CentralInfo {
    name: Vec<u8>,
    flags: u16,
    method: u16,
    crc: u32,
    csize: u32,
    usize_: u32,
    extra: Vec<u8>,
    comment: Vec<u8>,
    disk: u16,
    external_attr: u32,
    header_offset: u32,
}

/// Stream a ZIP member in bounded 64 KiB chunks, enforcing both the declared
/// `info.usize_` and `max_bytes`/`MAX_RESTORE_MEMBER_BYTES` *during*
/// decompression so a zip-bomb aborts on the first excess byte without growing
/// heap memory.
fn stream_member_bounded(
    raw_bytes: &[u8],
    info: &CentralInfo,
    max_bytes: u64,
    on_chunk: &mut dyn FnMut(&[u8]) -> InnerResult<()>,
) -> InnerResult<()> {
    let expected = u64::from(info.usize_);
    if expected > max_bytes || expected > MAX_RESTORE_MEMBER_BYTES {
        return wrapped("BadZipFile");
    }
    let start = info.header_offset as usize + 30 + info.name.len();
    let end = start
        .checked_add(info.csize as usize)
        .ok_or(InnerFail::Wrapped("BadZipFile"))?;
    if end > raw_bytes.len() {
        return wrapped("BadZipFile");
    }
    let packed = &raw_bytes[start..end];
    let mut crc = Crc32::new();
    let mut produced: u64 = 0;

    match info.method {
        0 => {
            if packed.len() as u64 != expected {
                return wrapped("BadZipFile");
            }
            for chunk in packed.chunks(STREAM_CHUNK_BYTES) {
                crc.update(chunk);
                produced += chunk.len() as u64;
                on_chunk(chunk)?;
            }
        }
        8 => {
            let mut dec = Decompress::new(false);
            let mut pos = 0usize;
            let mut scratch = vec![0u8; STREAM_CHUNK_BYTES];
            let mut reached_end = false;
            loop {
                let before_in = dec.total_in();
                let before_out = dec.total_out();
                let remaining = expected - produced;
                let cap = usize::try_from(remaining)
                    .ok()
                    .and_then(|r| r.checked_add(1))
                    .map_or(STREAM_CHUNK_BYTES, |r| r.min(STREAM_CHUNK_BYTES));
                let status = dec
                    .decompress(&packed[pos..], &mut scratch[..cap], FlushDecompress::None)
                    .map_err(|_| InnerFail::Wrapped("error"))?;
                let consumed = usize::try_from(dec.total_in() - before_in)
                    .map_err(|_| InnerFail::Wrapped("error"))?;
                let written = usize::try_from(dec.total_out() - before_out)
                    .map_err(|_| InnerFail::Wrapped("error"))?;
                pos += consumed;
                if written > 0 {
                    produced += written as u64;
                    if produced > expected {
                        return wrapped("BadZipFile");
                    }
                    let slice = &scratch[..written];
                    crc.update(slice);
                    on_chunk(slice)?;
                }
                match status {
                    Status::StreamEnd => {
                        reached_end = true;
                        if pos != packed.len() {
                            return wrapped("error");
                        }
                        break;
                    }
                    Status::Ok | Status::BufError => {
                        if consumed == 0 && written == 0 {
                            break;
                        }
                    }
                }
            }
            if !reached_end {
                return wrapped("error");
            }
        }
        _ => return wrapped("BadZipFile"),
    }

    if produced != expected || crc.finalize() != info.crc {
        return wrapped("BadZipFile");
    }
    Ok(())
}

fn read_bounded_member(
    raw_bytes: &[u8],
    info: &CentralInfo,
    max_bytes: u64,
) -> InnerResult<Vec<u8>> {
    let expected = u64::from(info.usize_);
    if expected > max_bytes || expected > MAX_RESTORE_MEMBER_BYTES {
        return wrapped("BadZipFile");
    }
    let capacity = usize::try_from(expected).map_err(|_| InnerFail::Wrapped("BadZipFile"))?;
    let mut out = Vec::with_capacity(capacity);
    stream_member_bounded(raw_bytes, info, max_bytes, &mut |chunk| {
        out.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(out)
}

fn inner(
    path: &Path,
    raw_name: &str,
    expected_size: u64,
    expected_sha: &str,
    check: &mut dyn FnMut() -> Result<()>,
) -> InnerResult<()> {
    if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) || !path.is_file() {
        return direct(fw(
            "A required restore package is missing or is a symbolic link.",
        ));
    }
    if expected_size > MAX_RESTORE_MEMBER_BYTES {
        return direct(fw("Restore package container exceeds its bounded size."));
    }
    let archive_size = fs::metadata(path)
        .map_err(|_| InnerFail::Wrapped("OSError"))?
        .len();
    if !(22..=expected_size + 69_632).contains(&archive_size) {
        return direct(fw("Restore package container exceeds its bounded size."));
    }
    let raw_bytes = fs::read(path).map_err(|_| InnerFail::Wrapped("OSError"))?;
    let n = raw_bytes.len();
    // struct.unpack('<4s4H2IH', last 22 bytes)
    let end = &raw_bytes[n - 22..];
    let signature = &end[0..4];
    let disk = u16::from_le_bytes([end[4], end[5]]);
    let central_disk = u16::from_le_bytes([end[6], end[7]]);
    let disk_count = u16::from_le_bytes([end[8], end[9]]);
    let count = u16::from_le_bytes([end[10], end[11]]);
    let central_size = u32::from_le_bytes([end[12], end[13], end[14], end[15]]);
    let central_offset = u64::from(u32::from_le_bytes([end[16], end[17], end[18], end[19]]));
    let comment_size = u16::from_le_bytes([end[20], end[21]]);
    if signature != b"PK\x05\x06"
        || disk != 0
        || central_disk != 0
        || disk_count != 2
        || count != 2
        || comment_size != 0
        || central_size > 1024
        || central_offset + u64::from(central_size) != archive_size - 22
    {
        return direct(fw(
            "Restore package has an unexpected ZIP directory or trailing data.",
        ));
    }
    // Central directory records (zipfile's own parse of this container).
    let mut members = Vec::new();
    let mut cursor =
        usize::try_from(central_offset).map_err(|_| InnerFail::Wrapped("BadZipFile"))?;
    let central_end = usize::try_from(central_offset + u64::from(central_size))
        .map_err(|_| InnerFail::Wrapped("BadZipFile"))?;
    while cursor < central_end {
        if cursor + 46 > central_end || raw_bytes[cursor..cursor + 4] != *b"PK\x01\x02" {
            return wrapped("BadZipFile");
        }
        let h = &raw_bytes[cursor..cursor + 46];
        let namelen = u16::from_le_bytes([h[28], h[29]]) as usize;
        let extralen = u16::from_le_bytes([h[30], h[31]]) as usize;
        let commentlen = u16::from_le_bytes([h[32], h[33]]) as usize;
        let record_end = cursor + 46 + namelen + extralen + commentlen;
        if record_end > central_end {
            return wrapped("BadZipFile");
        }
        let name = raw_bytes[cursor + 46..cursor + 46 + namelen].to_vec();
        // `info.filename.encode('ascii')` — non-ASCII member names are a
        // UnicodeEncodeError (a UnicodeError) at this exact point.
        if !name.iter().all(u8::is_ascii) {
            return wrapped("UnicodeError");
        }
        members.push(CentralInfo {
            name,
            flags: u16::from_le_bytes([h[8], h[9]]),
            method: u16::from_le_bytes([h[10], h[11]]),
            crc: u32::from_le_bytes([h[16], h[17], h[18], h[19]]),
            csize: u32::from_le_bytes([h[20], h[21], h[22], h[23]]),
            usize_: u32::from_le_bytes([h[24], h[25], h[26], h[27]]),
            extra: raw_bytes[cursor + 46 + namelen..cursor + 46 + namelen + extralen].to_vec(),
            comment: raw_bytes[record_end - commentlen..record_end].to_vec(),
            disk: u16::from_le_bytes([h[34], h[35]]),
            external_attr: u32::from_le_bytes([h[38], h[39], h[40], h[41]]),
            header_offset: u32::from_le_bytes([h[42], h[43], h[44], h[45]]),
        });
        cursor = record_end;
    }
    if members.len() != 2 {
        return direct(fw(
            "Restore package must contain exactly its known raw image and flash-list.json.",
        ));
    }
    let names: Vec<&[u8]> = members.iter().map(|m| m.name.as_slice()).collect();
    let raw_name_bytes = raw_name.as_bytes();
    let names_ok = names
        .iter()
        .all(|n| *n == raw_name_bytes || *n == b"flash-list.json")
        && names[0] != names[1];
    if !names_ok {
        return direct(fw(
            "Restore package must contain exactly its known raw image and flash-list.json.",
        ));
    }
    // Iterate in stored order (sorted by header_offset).
    members.sort_by_key(|m| m.header_offset);
    let mut offset: u64 = 0;
    for info in &members {
        let is_symlink = (info.external_attr >> 16) & 0o170_000 == 0o120_000;
        if u64::from(info.header_offset) != offset
            || info.flags != 0
            || !info.extra.is_empty()
            || !info.comment.is_empty()
            || info.disk != 0
            || is_symlink
            || !matches!(info.method, 0 | 8)
        {
            return direct(fw(
                "Restore package contains an unsupported ZIP entry or layout.",
            ));
        }
        let o = usize::try_from(offset).map_err(|_| InnerFail::Wrapped("OSError"))?;
        if o + 30 > n {
            return wrapped("OSError");
        }
        let h = &raw_bytes[o..o + 30];
        let namelen = u16::from_le_bytes([h[26], h[27]]) as usize;
        let extralen = u16::from_le_bytes([h[28], h[29]]) as usize;
        let local_crc = u32::from_le_bytes([h[14], h[15], h[16], h[17]]);
        let local_csize = u32::from_le_bytes([h[18], h[19], h[20], h[21]]);
        let local_usize = u32::from_le_bytes([h[22], h[23], h[24], h[25]]);
        let local_flags = u16::from_le_bytes([h[6], h[7]]);
        let local_method = u16::from_le_bytes([h[8], h[9]]);
        if h[0..4] != *b"PK\x03\x04"
            || local_flags != info.flags
            || local_method != info.method
            || local_crc != info.crc
            || local_csize != info.csize
            || local_usize != info.usize_
            || namelen != info.name.len()
            || extralen != 0
            || o + 30 + namelen > n
            || raw_bytes[o + 30..o + 30 + namelen] != info.name[..]
        {
            return direct(fw(
                "Restore package local ZIP header does not match its directory.",
            ));
        }
        offset += 30 + namelen as u64 + u64::from(info.csize);
    }
    if offset != central_offset
        || u64::from(central_size)
            != members
                .iter()
                .map(|m| 46 + m.name.len() as u64)
                .sum::<u64>()
    {
        return direct(fw(
            "Restore package contains unreferenced or extra ZIP data.",
        ));
    }
    let listing = members
        .iter()
        .find(|m| m.name == b"flash-list.json")
        .ok_or_else(|| {
            InnerFail::Direct(fw(
                "Restore package must contain exactly its known raw image and flash-list.json.",
            ))
        })?;
    if !(0 < listing.usize_ && listing.usize_ <= 4096) {
        return direct(fw("Restore package flash-list.json exceeds its bound."));
    }
    let data = read_bounded_member(&raw_bytes, listing, 4096)?;
    let text = std::str::from_utf8(&data).map_err(|_| InnerFail::Wrapped("UnicodeError"))?;
    let plan = match pyjson::loads_strict(text) {
        Ok(v) => v,
        Err(e) if e.cause == "FirmwareError" => {
            return direct(fw("Restore package JSON contains a duplicate key."));
        }
        Err(_) => return wrapped("ValueError"),
    };
    let schema_ok = plan.as_object().is_some_and(|o| {
        o.len() == 2
            && o.get("version") == Some(&json!("0.1.0"))
            && o.get("files")
                .and_then(Value::as_array)
                .is_some_and(|f| f.len() == 1 && f[0].is_object())
    });
    if !schema_ok {
        return direct(fw(
            "Restore package flash-list.json has an unexpected schema.",
        ));
    }
    let entry = &plan["files"][0];
    let entry_ok = entry.as_object().is_some_and(|e| {
        e.len() == 3
            && e.get("address") == Some(&json!("0x00000000"))
            && e.get("bin").and_then(Value::as_str) == Some(raw_name)
            && e.get("sha256Prefix") == Some(&Value::Bool(false))
    });
    if !entry_ok {
        return direct(fw(
            "Restore package must restore the known raw image at address zero without a new prefix.",
        ));
    }
    if data != pyjson::dumps_compact(&plan).into_bytes() {
        return direct(fw(
            "Restore package JSON is not the reviewed kflash-compatible compact format.",
        ));
    }
    let payload = members
        .iter()
        .find(|m| m.name == raw_name_bytes)
        .ok_or_else(|| {
            InnerFail::Direct(fw(
                "Restore package must contain exactly its known raw image and flash-list.json.",
            ))
        })?;
    if u64::from(payload.usize_) != expected_size {
        return direct(fw(
            "Restore package expanded image length differs from its current raw image.",
        ));
    }
    // Streamed 64 KiB decompression with check() between chunks, bounded + hashed
    // without allocating a full-image buffer.
    {
        use sha2::Digest;
        let mut digest = sha2::Sha256::new();
        let mut received = 0u64;
        stream_member_bounded(&raw_bytes, payload, expected_size, &mut |chunk| {
            check().map_err(InnerFail::Direct)?;
            received += chunk.len() as u64;
            if received > expected_size {
                return direct(fw(
                    "Restore package expanded past its fixed raw image bound.",
                ));
            }
            digest.update(chunk);
            Ok(())
        })?;
        let hexed = hex_lower(&digest.finalize());
        if received != expected_size || hexed != expected_sha {
            return direct(fw(
                "Restore package payload SHA256 differs from the current raw image.",
            ));
        }
    }
    Ok(())
}

/// `_validate_restore_package(path, raw_name, expected_size, expected_sha,
/// check)` — same FirmwareError wrapping boundary as Python.
///
/// # Errors
///
/// Returns an error if `path` is missing or a symbolic link, fails strict
/// two-member ZIP/JSON/CRC/size/SHA-256 verification against `raw_name`,
/// `expected_size`, and `expected_sha`, or `check` cancels.
pub fn validate_restore_package(
    path: &Path,
    raw_name: &str,
    expected_size: u64,
    expected_sha: &str,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    match inner(path, raw_name, expected_size, expected_sha, check) {
        Err(InnerFail::Direct(e)) => Err(e),
        Err(InnerFail::Wrapped(cause)) => Err(fw(
            "Restore package is unreadable or failed ZIP/JSON/CRC validation.",
        )
        .with_cause(cause)),
        Ok(()) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;

    /// Build a syntactically valid two-member ZIP archive where one member's
    /// local + central headers lie about `usize_` while the compressed payload
    /// is a multi-megabyte DEFLATE bomb.
    fn craft_zip_bomb_archive(
        raw_name: &str,
        raw_packed: &[u8],
        raw_claimed_usize: u32,
        raw_claimed_crc: u32,
        listing_packed: &[u8],
        listing_claimed_usize: u32,
        listing_claimed_crc: u32,
    ) -> Vec<u8> {
        let entries = [
            (
                raw_name.as_bytes(),
                raw_packed,
                raw_claimed_usize,
                raw_claimed_crc,
                0o100_600u32 << 16,
            ),
            (
                b"flash-list.json".as_slice(),
                listing_packed,
                listing_claimed_usize,
                listing_claimed_crc,
                0o600u32 << 16,
            ),
        ];
        let mut archive = Vec::new();
        let mut central = Vec::new();
        let dostime = 0u16;
        let dosdate = (1u16 << 5) | 1u16; // 1980-01-01
        for (name, packed, usize_, crc, ext_attr) in entries {
            let local_offset = u32::try_from(archive.len()).expect("test archive offset fits u32");
            let csize = u32::try_from(packed.len()).expect("test packed size fits u32");
            let name_len = u16::try_from(name.len()).expect("test member name fits u16");
            archive.extend_from_slice(b"PK\x03\x04");
            archive.extend_from_slice(&20u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&8u16.to_le_bytes());
            archive.extend_from_slice(&dostime.to_le_bytes());
            archive.extend_from_slice(&dosdate.to_le_bytes());
            archive.extend_from_slice(&crc.to_le_bytes());
            archive.extend_from_slice(&csize.to_le_bytes());
            archive.extend_from_slice(&usize_.to_le_bytes());
            archive.extend_from_slice(&name_len.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(name);
            archive.extend_from_slice(packed);

            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&(0x14u16 | (3 << 8)).to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&8u16.to_le_bytes());
            central.extend_from_slice(&dostime.to_le_bytes());
            central.extend_from_slice(&dosdate.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&csize.to_le_bytes());
            central.extend_from_slice(&usize_.to_le_bytes());
            central.extend_from_slice(&name_len.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&ext_attr.to_le_bytes());
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(name);
        }
        let central_offset = u32::try_from(archive.len()).expect("test central offset fits u32");
        let central_size = u32::try_from(central.len()).expect("test central size fits u32");
        archive.extend_from_slice(&central);
        archive.extend_from_slice(b"PK\x05\x06");
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&2u16.to_le_bytes());
        archive.extend_from_slice(&2u16.to_le_bytes());
        archive.extend_from_slice(&central_size.to_le_bytes());
        archive.extend_from_slice(&central_offset.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive
    }

    #[test]
    fn restore_package_rejects_listing_zip_bomb_immediately() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("bomb-listing.kfpkg");
        let raw_name = "full-flash.raw.bin";
        let raw_plain = [0xAAu8; 64];
        let raw_packed = deflate::deflate(&raw_plain).expect("deflate");
        // 8 MiB of zeros compresses down to ~8 KiB (well under the 69 KiB container slack),
        // while claiming usize_ = 128 bytes.
        let bomb_packed = deflate::deflate(&vec![0u8; 8 * 1024 * 1024]).expect("deflate bomb");
        let archive = craft_zip_bomb_archive(
            raw_name,
            &raw_packed,
            u32::try_from(raw_plain.len()).expect("raw_plain fits u32"),
            crc32(&raw_plain),
            &bomb_packed,
            128,
            0,
        );
        fs::write(&path, archive).expect("write bomb archive");

        let sha = hex_lower(&{
            use sha2::Digest;
            sha2::Sha256::digest(raw_plain)
        });
        let err = validate_restore_package(
            &path,
            raw_name,
            raw_plain.len() as u64,
            &sha,
            &mut || Ok(()),
        )
        .expect_err("listing zip-bomb must be rejected");
        assert_eq!(err.kind(), ErrorKind::Firmware);
        assert_eq!(err.cause(), Some("BadZipFile"));
    }

    #[test]
    fn restore_package_rejects_payload_zip_bomb_without_buffering_excess() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("bomb-payload.kfpkg");
        let raw_name = "full-flash.raw.bin";
        let listing_bytes = pyjson::dumps_compact(&json!({
            "version": "0.1.0",
            "files": [{"address": "0x00000000", "bin": raw_name, "sha256Prefix": false}],
        }))
        .into_bytes();
        let listing_packed = deflate::deflate(&listing_bytes).expect("deflate listing");
        // 16 MiB DEFLATE bomb claiming to be a 1024-byte raw image.
        let bomb_packed = deflate::deflate(&vec![0u8; 16 * 1024 * 1024]).expect("deflate bomb");
        let archive = craft_zip_bomb_archive(
            raw_name,
            &bomb_packed,
            1024,
            0,
            &listing_packed,
            u32::try_from(listing_bytes.len()).expect("listing_bytes fits u32"),
            crc32(&listing_bytes),
        );
        fs::write(&path, archive).expect("write bomb archive");

        let mut check_calls = 0usize;
        let err = validate_restore_package(&path, raw_name, 1024, &"0".repeat(64), &mut || {
            check_calls += 1;
            Ok(())
        })
        .expect_err("payload zip-bomb must be rejected");
        assert_eq!(err.kind(), ErrorKind::Firmware);
        assert_eq!(err.cause(), Some("BadZipFile"));
        // Aborted before delivering even a single chunk past the 1024-byte cap!
        assert_eq!(check_calls, 0);
    }
}
