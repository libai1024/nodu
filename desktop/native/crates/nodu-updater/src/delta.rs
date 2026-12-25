// SPDX-License-Identifier: MIT
//! `NoduPatch v1` (`NDP1`) pure-safe-Rust rolling-hash binary delta codec and `.pak` multi-file archive.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::crypto::encode_hex_lower;
use crate::error::UpdateError;
use crate::manifest::sha256_bytes;
use crate::paths::validate_relative_path;

/// Maximum permitted uncompressed size of any single managed file or delta target (`512 MiB`).
pub const MAX_SINGLE_FILE_BYTES: u64 = 512 * 1024 * 1024;

/// Maximum permitted uncompressed size of a multi-file `.pak` archive stream (`1 GiB`).
pub const MAX_PATCH_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;

/// 4-byte magic header identifying a single-file `NoduPatch v1` delta stream.
pub const NDP1_MAGIC: &[u8; 4] = b"NDP1";

/// Binary format version of `NoduPatch v1`.
pub const NDP1_VERSION: u8 = 1;

const NDP1_HEADER_BYTES: usize = 4 + 1 + 8 + 8 + 32 + 32;

const PAK_MAGIC: &[u8; 4] = b"NPAK";
const PAK_VERSION: u8 = 1;
const PAK_HEADER_BYTES: usize = 4 + 1 + 8;

const OP_END: u8 = 0x00;
const OP_COPY: u8 = 0x01;
const OP_INSERT: u8 = 0x02;

const PAK_ENTRY_DELTA: u8 = 0x01;
const PAK_ENTRY_FULL_ZLIB: u8 = 0x02;

const WINDOW_LEN: usize = 32;
const ANCHOR_STRIDE: usize = 16;
const MIN_EDGE_COPY: usize = 16;
const BUCKET_WAYS: usize = 4;
const MAX_BUCKETS_LOG2: u32 = 18; // 256K buckets * 16B = 4 MiB L3-friendly table
const INITIAL_ALLOC_CAP: usize = 4 * 1024 * 1024;

static BUZ_TABLE: [u64; 256] = build_buz_table();
static BUZ_ROT16: [[u64; 256]; ANCHOR_STRIDE] = [
    build_buz_rot_row(15),
    build_buz_rot_row(14),
    build_buz_rot_row(13),
    build_buz_rot_row(12),
    build_buz_rot_row(11),
    build_buz_rot_row(10),
    build_buz_rot_row(9),
    build_buz_rot_row(8),
    build_buz_rot_row(7),
    build_buz_rot_row(6),
    build_buz_rot_row(5),
    build_buz_rot_row(4),
    build_buz_rot_row(3),
    build_buz_rot_row(2),
    build_buz_rot_row(1),
    build_buz_rot_row(0),
];
static BUZ_ROT32: [u64; 256] = build_buz_rot_row(32);

const fn build_buz_table() -> [u64; 256] {
    let mut table = [0u64; 256];
    let mut state: u64 = 0x4E4F_4455_5041_5443; // "NODUPATC"
    let mut idx = 0;
    while idx < 256 {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        table[idx] = z ^ (z >> 31);
        idx += 1;
    }
    table
}

const fn build_buz_rot_row(shift: u32) -> [u64; 256] {
    let base = build_buz_table();
    let mut row = [0u64; 256];
    let mut b = 0;
    while b < 256 {
        row[b] = base[b].rotate_left(shift);
        b += 1;
    }
    row
}

/// Parsed 85-byte uncompressed header of a `NoduPatch v1` delta file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaHeader {
    /// Expected byte length of the base input.
    pub base_size: u64,
    /// Expected byte length of the reconstructed target output.
    pub target_size: u64,
    /// Raw 32-byte SHA-256 digest of the base input.
    pub base_sha256: [u8; 32],
    /// Raw 32-byte SHA-256 digest of the target output.
    pub target_sha256: [u8; 32],
}

impl DeltaHeader {
    /// Parses the 85-byte `NDP1` header prefix without decompressing the op stream.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::DeltaCorrupt`] on bad magic/version/truncation or
    /// [`UpdateError::SizeLimitExceeded`] if declared sizes exceed [`MAX_SINGLE_FILE_BYTES`].
    pub fn parse(patch: &[u8]) -> Result<Self, UpdateError> {
        if patch.len() < NDP1_HEADER_BYTES {
            return Err(UpdateError::DeltaCorrupt {
                reason: format!(
                    "patch too short for NDP1 header: {} bytes < {NDP1_HEADER_BYTES}",
                    patch.len()
                ),
            });
        }
        if &patch[..4] != NDP1_MAGIC {
            return Err(UpdateError::DeltaCorrupt {
                reason: "missing NDP1 magic header".to_owned(),
            });
        }
        let version = patch[4];
        if version != NDP1_VERSION {
            return Err(UpdateError::DeltaCorrupt {
                reason: format!("unsupported NDP1 version {version}"),
            });
        }
        let mut base_size_bytes = [0u8; 8];
        base_size_bytes.copy_from_slice(&patch[5..13]);
        let base_size = u64::from_le_bytes(base_size_bytes);

        let mut target_size_bytes = [0u8; 8];
        target_size_bytes.copy_from_slice(&patch[13..21]);
        let target_size = u64::from_le_bytes(target_size_bytes);

        if base_size > MAX_SINGLE_FILE_BYTES {
            return Err(UpdateError::SizeLimitExceeded {
                context: "ndp1.base_size".to_owned(),
                size: base_size,
                max: MAX_SINGLE_FILE_BYTES,
            });
        }
        if target_size > MAX_SINGLE_FILE_BYTES {
            return Err(UpdateError::SizeLimitExceeded {
                context: "ndp1.target_size".to_owned(),
                size: target_size,
                max: MAX_SINGLE_FILE_BYTES,
            });
        }
        let mut base_sha256 = [0u8; 32];
        base_sha256.copy_from_slice(&patch[21..53]);
        let mut target_sha256 = [0u8; 32];
        target_sha256.copy_from_slice(&patch[53..85]);
        Ok(Self {
            base_size,
            target_size,
            base_sha256,
            target_sha256,
        })
    }
}

#[derive(Debug)]
enum RawOp<'a> {
    Copy { offset: u64, len: u64 },
    Insert(&'a [u8]),
}

/// Encodes a binary delta transforming `base` into `target` in `NoduPatch v1` (`NDP1`) format.
///
/// Indexes 32-byte anchors in `base` every 16 bytes with fixed-way buckets (preventing degenerate
/// hash-flood slowdowns) and scans `target` with a 1-byte-step cyclic Buzhash rolling window plus
/// bidirectional match extension so shifted spans after variable-length edits compress cleanly.
///
/// # Errors
///
/// Returns [`UpdateError::SizeLimitExceeded`] if `base` or `target` exceeds [`MAX_SINGLE_FILE_BYTES`],
/// or [`UpdateError::DeltaCorrupt`] if zlib compression fails.
pub fn pack_delta(base: &[u8], target: &[u8]) -> Result<Vec<u8>, UpdateError> {
    let base_size = base.len() as u64;
    let target_size = target.len() as u64;
    if base_size > MAX_SINGLE_FILE_BYTES {
        return Err(UpdateError::SizeLimitExceeded {
            context: "pack_delta.base".to_owned(),
            size: base_size,
            max: MAX_SINGLE_FILE_BYTES,
        });
    }
    if target_size > MAX_SINGLE_FILE_BYTES {
        return Err(UpdateError::SizeLimitExceeded {
            context: "pack_delta.target".to_owned(),
            size: target_size,
            max: MAX_SINGLE_FILE_BYTES,
        });
    }

    let base_sha256 = sha256_bytes(base);
    let target_sha256 = sha256_bytes(target);

    let mut out = Vec::with_capacity(NDP1_HEADER_BYTES + 128);
    out.extend_from_slice(NDP1_MAGIC);
    out.push(NDP1_VERSION);
    out.extend_from_slice(&base_size.to_le_bytes());
    out.extend_from_slice(&target_size.to_le_bytes());
    out.extend_from_slice(&base_sha256);
    out.extend_from_slice(&target_sha256);

    let ops = compute_delta_ops(base, target);

    let mut encoder = ZlibEncoder::new(&mut out, Compression::best());
    for op in ops {
        match op {
            RawOp::Copy { offset, len } => {
                if len > 0 {
                    write_op_copy(&mut encoder, offset, len)?;
                }
            }
            RawOp::Insert(bytes) => {
                if !bytes.is_empty() {
                    write_op_insert(&mut encoder, bytes)?;
                }
            }
        }
    }
    encoder
        .write_all(&[OP_END])
        .map_err(|err| UpdateError::DeltaCorrupt {
            reason: format!("failed writing NDP1 end marker: {err}"),
        })?;
    encoder.finish().map_err(|err| UpdateError::DeltaCorrupt {
        reason: format!("failed finalizing NDP1 zlib stream: {err}"),
    })?;

    Ok(out)
}

fn compute_delta_ops<'a>(base: &[u8], target: &'a [u8]) -> Vec<RawOp<'a>> {
    if target.is_empty() {
        return Vec::new();
    }
    if base.is_empty() {
        return vec![RawOp::Insert(target)];
    }

    let raw_prefix = common_prefix_len(base, target);
    if raw_prefix == target.len() {
        return vec![RawOp::Copy {
            offset: 0,
            len: target.len() as u64,
        }];
    }
    let prefix_len = if raw_prefix >= MIN_EDGE_COPY {
        raw_prefix
    } else {
        0
    };

    let raw_suffix = common_suffix_len(&base[prefix_len..], &target[prefix_len..]);
    let suffix_len = if raw_suffix >= MIN_EDGE_COPY {
        raw_suffix
    } else {
        0
    };

    let mid_start = prefix_len;
    let mid_end = target.len() - suffix_len;

    let mut ops = Vec::new();
    if prefix_len > 0 {
        push_coalesced(
            &mut ops,
            RawOp::Copy {
                offset: 0,
                len: prefix_len as u64,
            },
        );
    }

    if mid_start < mid_end {
        if mid_end - mid_start < WINDOW_LEN || base.len() < WINDOW_LEN {
            push_coalesced(&mut ops, RawOp::Insert(&target[mid_start..mid_end]));
        } else {
            let base_idx_start = prefix_len.saturating_sub(64) & !(ANCHOR_STRIDE - 1);
            let base_idx_end = (base.len() - suffix_len).saturating_add(64).min(base.len());
            encode_middle_rolling(
                base,
                base_idx_start,
                base_idx_end,
                target,
                mid_start,
                mid_end,
                &mut ops,
            );
        }
    }

    if suffix_len > 0 {
        push_coalesced(
            &mut ops,
            RawOp::Copy {
                offset: (base.len() - suffix_len) as u64,
                len: suffix_len as u64,
            },
        );
    }

    ops
}

fn push_coalesced<'a>(ops: &mut Vec<RawOp<'a>>, next: RawOp<'a>) {
    if let (
        Some(RawOp::Copy {
            offset: prev_off,
            len: prev_len,
        }),
        RawOp::Copy {
            offset: next_off,
            len: next_len,
        },
    ) = (ops.last_mut(), &next)
        && prev_off.saturating_add(*prev_len) == *next_off
    {
        *prev_len = prev_len.saturating_add(*next_len);
        return;
    }
    ops.push(next);
}

fn encode_middle_rolling<'a>(
    base: &[u8],
    base_idx_start: usize,
    base_idx_end: usize,
    target: &'a [u8],
    mid_start: usize,
    mid_end: usize,
    ops: &mut Vec<RawOp<'a>>,
) {
    let table = AnchorTable::build(base, base_idx_start, base_idx_end);
    let mut emitted = mid_start;
    let mut scan = mid_start;
    let mut rolling_hash: Option<u64> = None;

    while scan + WINDOW_LEN <= mid_end {
        let h = rolling_hash.unwrap_or_else(|| buzhash32(&target[scan..scan + WINDOW_LEN]));
        let candidates = table.lookup(h);

        let mut best: Option<(usize, usize, usize)> = None; // (t_start, b_start, total_len)
        let target_win = &target[scan..scan + WINDOW_LEN];

        for cand in candidates {
            if cand == u32::MAX {
                break;
            }
            let b_pos = cand as usize;
            if &base[b_pos..b_pos + WINDOW_LEN] != target_win {
                continue;
            }
            let max_back = (scan - emitted).min(b_pos);
            let back = if max_back > 0 {
                common_suffix_len(
                    &base[b_pos - max_back..b_pos],
                    &target[scan - max_back..scan],
                )
            } else {
                0
            };
            let fwd = common_prefix_len(
                &base[b_pos + WINDOW_LEN..],
                &target[scan + WINDOW_LEN..mid_end],
            );
            let total_len = back + WINDOW_LEN + fwd;
            let is_better = match best {
                None => true,
                Some((_, _, prev_best_len)) => total_len > prev_best_len,
            };
            if is_better {
                best = Some((scan - back, b_pos - back, total_len));
            }
        }

        if let Some((match_t_start, match_b_start, match_len)) = best {
            if match_t_start > emitted {
                push_coalesced(ops, RawOp::Insert(&target[emitted..match_t_start]));
            }
            push_coalesced(
                ops,
                RawOp::Copy {
                    offset: match_b_start as u64,
                    len: match_len as u64,
                },
            );
            emitted = match_t_start + match_len;
            scan = emitted;
            rolling_hash = None;
        } else {
            if scan + WINDOW_LEN < mid_end {
                rolling_hash = Some(roll_buzhash32(h, target[scan], target[scan + WINDOW_LEN]));
            } else {
                rolling_hash = None;
            }
            scan += 1;
        }
    }

    if emitted < mid_end {
        push_coalesced(ops, RawOp::Insert(&target[emitted..mid_end]));
    }
}

struct AnchorTable {
    buckets: Vec<[u32; BUCKET_WAYS]>,
    shift: u32,
}

impl AnchorTable {
    fn build(base: &[u8], start_offset: usize, end_offset: usize) -> Self {
        let (slice, base_off_start) = if start_offset < end_offset && end_offset <= base.len() {
            (&base[start_offset..end_offset], start_offset)
        } else {
            (base, 0)
        };
        let n16 = slice.len() / ANCHOR_STRIDE;
        let anchor_count = n16.saturating_sub(1).max(1);
        let desired_buckets = anchor_count.next_power_of_two();
        let log2 = desired_buckets.trailing_zeros().clamp(4, MAX_BUCKETS_LOG2);
        let num_buckets = 1usize << log2;
        let shift = 64 - log2;

        let mut buckets = vec![[u32::MAX; BUCKET_WAYS]; num_buckets];
        let (chunks, _) = slice.as_chunks::<ANCHOR_STRIDE>();
        if let Some((first_chunk, tail_chunks)) = chunks.split_first() {
            let mut prev_h16 = buzhash16(first_chunk);
            let mut byte_offset = u32::try_from(base_off_start).unwrap_or(0);

            for chunk in tail_chunks {
                let cur_h16 = buzhash16(chunk);
                let h32 = prev_h16.rotate_left(16) ^ cur_h16;
                let bucket_idx = mix_bucket(h32, shift);
                let slot = &mut buckets[bucket_idx];
                *slot = [byte_offset, slot[0], slot[1], slot[2]];
                prev_h16 = cur_h16;
                byte_offset = byte_offset.saturating_add(16);
            }
        }

        Self { buckets, shift }
    }

    #[inline]
    fn lookup(&self, h32: u64) -> [u32; BUCKET_WAYS] {
        self.buckets[mix_bucket(h32, self.shift)]
    }
}

#[inline]
#[expect(
    clippy::cast_possible_truncation,
    reason = "shift >= 46 bounds (mixed >> shift) to < 2^18, fitting in usize on all platforms"
)]
const fn mix_bucket(hash: u64, shift: u32) -> usize {
    let mixed = hash.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed >> shift) as usize
}

#[inline]
fn buzhash16(c: &[u8; ANCHOR_STRIDE]) -> u64 {
    BUZ_ROT16[0][c[0] as usize]
        ^ BUZ_ROT16[1][c[1] as usize]
        ^ BUZ_ROT16[2][c[2] as usize]
        ^ BUZ_ROT16[3][c[3] as usize]
        ^ BUZ_ROT16[4][c[4] as usize]
        ^ BUZ_ROT16[5][c[5] as usize]
        ^ BUZ_ROT16[6][c[6] as usize]
        ^ BUZ_ROT16[7][c[7] as usize]
        ^ BUZ_ROT16[8][c[8] as usize]
        ^ BUZ_ROT16[9][c[9] as usize]
        ^ BUZ_ROT16[10][c[10] as usize]
        ^ BUZ_ROT16[11][c[11] as usize]
        ^ BUZ_ROT16[12][c[12] as usize]
        ^ BUZ_ROT16[13][c[13] as usize]
        ^ BUZ_ROT16[14][c[14] as usize]
        ^ BUZ_ROT16[15][c[15] as usize]
}

#[inline]
fn buzhash32(window: &[u8]) -> u64 {
    let (halves, _) = window.as_chunks::<ANCHOR_STRIDE>();
    buzhash16(&halves[0]).rotate_left(16) ^ buzhash16(&halves[1])
}

#[inline]
fn roll_buzhash32(prev: u64, out_byte: u8, in_byte: u8) -> u64 {
    prev.rotate_left(1) ^ BUZ_ROT32[out_byte as usize] ^ BUZ_TABLE[in_byte as usize]
}

fn common_prefix_len(lhs: &[u8], rhs: &[u8]) -> usize {
    let limit = lhs.len().min(rhs.len());
    let lhs = &lhs[..limit];
    let rhs = &rhs[..limit];
    let mut matched = 0usize;
    let (lhs_chunks, lhs_rem) = lhs.as_chunks::<64>();
    let (rhs_chunks, rhs_rem) = rhs.as_chunks::<64>();
    for (lc, rc) in lhs_chunks.iter().zip(rhs_chunks.iter()) {
        if lc == rc {
            matched += 64;
        } else {
            for (&lb, &rb) in lc.iter().zip(rc.iter()) {
                if lb == rb {
                    matched += 1;
                } else {
                    return matched;
                }
            }
        }
    }
    for (&lb, &rb) in lhs_rem.iter().zip(rhs_rem.iter()) {
        if lb == rb {
            matched += 1;
        } else {
            break;
        }
    }
    matched
}

fn common_suffix_len(lhs: &[u8], rhs: &[u8]) -> usize {
    let limit = lhs.len().min(rhs.len());
    let lhs = &lhs[lhs.len() - limit..];
    let rhs = &rhs[rhs.len() - limit..];
    let mut matched = 0usize;
    let (lhs_rem, lhs_chunks) = lhs.as_rchunks::<64>();
    let (rhs_rem, rhs_chunks) = rhs.as_rchunks::<64>();
    for (lc, rc) in lhs_chunks.iter().rev().zip(rhs_chunks.iter().rev()) {
        if lc == rc {
            matched += 64;
        } else {
            for (&lb, &rb) in lc.iter().rev().zip(rc.iter().rev()) {
                if lb == rb {
                    matched += 1;
                } else {
                    return matched;
                }
            }
        }
    }
    for (&lb, &rb) in lhs_rem.iter().rev().zip(rhs_rem.iter().rev()) {
        if lb == rb {
            matched += 1;
        } else {
            break;
        }
    }
    matched
}

/// Reconstructs `target` by applying a `NoduPatch v1` (`NDP1`) delta stream against `base`.
///
/// Enforces [`MAX_SINGLE_FILE_BYTES`], authenticates `sha256(base) == base_sha256` before
/// decompression, bounds the decompressed op stream with `Read::take` against zip-bombs, checks
/// every `Copy` range against `base.len()`, verifies exact `target_size`, and verifies
/// `sha256(output) == target_sha256`.
///
/// # Errors
///
/// Returns [`UpdateError::SizeLimitExceeded`], [`UpdateError::DigestMismatch`], or
/// [`UpdateError::DeltaCorrupt`].
pub fn unpack_delta(base: &[u8], patch: &[u8]) -> Result<Vec<u8>, UpdateError> {
    let header = DeltaHeader::parse(patch)?;

    if base.len() as u64 != header.base_size {
        return Err(UpdateError::DigestMismatch {
            context: "ndp1.base_size".to_owned(),
            expected: header.base_size.to_string(),
            actual: base.len().to_string(),
        });
    }
    let actual_base_sha256 = sha256_bytes(base);
    if actual_base_sha256 != header.base_sha256 {
        return Err(UpdateError::DigestMismatch {
            context: "ndp1.base_sha256".to_owned(),
            expected: encode_hex_lower(&header.base_sha256),
            actual: encode_hex_lower(&actual_base_sha256),
        });
    }

    let target_len =
        usize::try_from(header.target_size).map_err(|_| UpdateError::SizeLimitExceeded {
            context: "ndp1.target_size".to_owned(),
            size: header.target_size,
            max: MAX_SINGLE_FILE_BYTES,
        })?;

    // Bound decompressed op-stream bytes strictly to defeat zip-bombs while accommodating
    // fragmented Copy streams (up to 1 opcode + two 10-byte varints per target byte).
    let max_op_stream_bytes = header
        .target_size
        .saturating_mul(24)
        .saturating_add(65_536)
        .min(
            MAX_SINGLE_FILE_BYTES
                .saturating_mul(2)
                .saturating_add(65_536),
        );
    let mut decoder = ZlibDecoder::new(&patch[NDP1_HEADER_BYTES..]).take(max_op_stream_bytes + 1);

    let mut out = Vec::with_capacity(target_len.min(INITIAL_ALLOC_CAP));
    let mut saw_end = false;

    loop {
        let Some(tag) = read_optional_byte(&mut decoder)? else {
            break;
        };
        match tag {
            OP_END => {
                saw_end = true;
                // Ensure no unexpected trailing decompressed bytes follow OP_END.
                if read_optional_byte(&mut decoder)?.is_some() {
                    return Err(UpdateError::DeltaCorrupt {
                        reason: "unexpected trailing bytes after NDP1 end marker".to_owned(),
                    });
                }
                break;
            }
            OP_COPY => {
                let offset = read_varint_u64(&mut decoder)?;
                let len = read_varint_u64(&mut decoder)?;
                if len == 0 {
                    return Err(UpdateError::DeltaCorrupt {
                        reason: "zero-length Copy op is forbidden".to_owned(),
                    });
                }
                let copy_end =
                    offset
                        .checked_add(len)
                        .ok_or_else(|| UpdateError::DeltaCorrupt {
                            reason: "Copy op offset + len overflowed u64".to_owned(),
                        })?;
                if copy_end > header.base_size {
                    return Err(UpdateError::DeltaCorrupt {
                        reason: format!(
                            "Copy range [{offset}..{copy_end}) exceeds base size {}",
                            header.base_size
                        ),
                    });
                }
                let new_out_len = (out.len() as u64).checked_add(len).ok_or_else(|| {
                    UpdateError::DeltaCorrupt {
                        reason: "output size overflowed u64".to_owned(),
                    }
                })?;
                if new_out_len > header.target_size {
                    return Err(UpdateError::DeltaCorrupt {
                        reason: format!(
                            "Copy output length {new_out_len} exceeds declared target_size {}",
                            header.target_size
                        ),
                    });
                }
                let start_idx = usize::try_from(offset).map_err(|_| UpdateError::DeltaCorrupt {
                    reason: "Copy offset overflowed usize".to_owned(),
                })?;
                let end_idx = usize::try_from(copy_end).map_err(|_| UpdateError::DeltaCorrupt {
                    reason: "Copy end offset overflowed usize".to_owned(),
                })?;
                out.extend_from_slice(&base[start_idx..end_idx]);
            }
            OP_INSERT => {
                let len = read_varint_u64(&mut decoder)?;
                if len == 0 {
                    return Err(UpdateError::DeltaCorrupt {
                        reason: "zero-length Insert op is forbidden".to_owned(),
                    });
                }
                let new_out_len = (out.len() as u64).checked_add(len).ok_or_else(|| {
                    UpdateError::DeltaCorrupt {
                        reason: "output size overflowed u64".to_owned(),
                    }
                })?;
                if new_out_len > header.target_size {
                    return Err(UpdateError::DeltaCorrupt {
                        reason: format!(
                            "Insert output length {new_out_len} exceeds declared target_size {}",
                            header.target_size
                        ),
                    });
                }
                let chunk_len = usize::try_from(len).map_err(|_| UpdateError::DeltaCorrupt {
                    reason: "Insert length overflowed usize".to_owned(),
                })?;
                read_exact_bounded(&mut decoder, &mut out, chunk_len)?;
            }
            other => {
                return Err(UpdateError::DeltaCorrupt {
                    reason: format!("unknown NDP1 opcode 0x{other:02x}"),
                });
            }
        }
    }

    if !saw_end {
        return Err(UpdateError::DeltaCorrupt {
            reason: "truncated NDP1 op stream (missing end marker or exceeded stream limit)"
                .to_owned(),
        });
    }
    if out.len() != target_len {
        return Err(UpdateError::DeltaCorrupt {
            reason: format!(
                "reconstructed output size {} does not match declared target_size {target_len}",
                out.len()
            ),
        });
    }

    let actual_target_sha256 = sha256_bytes(&out);
    if actual_target_sha256 != header.target_sha256 {
        return Err(UpdateError::DigestMismatch {
            context: "ndp1.target_sha256".to_owned(),
            expected: encode_hex_lower(&header.target_sha256),
            actual: encode_hex_lower(&actual_target_sha256),
        });
    }

    Ok(out)
}

/// Compresses `raw` bytes into a `.zblob` payload using zlib (`Compression::best()`).
///
/// # Errors
///
/// Returns [`UpdateError::SizeLimitExceeded`] if `raw` exceeds [`MAX_SINGLE_FILE_BYTES`] or
/// [`UpdateError::DeltaCorrupt`] if compression fails.
pub fn compress_zblob(raw: &[u8]) -> Result<Vec<u8>, UpdateError> {
    if raw.len() as u64 > MAX_SINGLE_FILE_BYTES {
        return Err(UpdateError::SizeLimitExceeded {
            context: "compress_zblob".to_owned(),
            size: raw.len() as u64,
            max: MAX_SINGLE_FILE_BYTES,
        });
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(raw)
        .map_err(|err| UpdateError::DeltaCorrupt {
            reason: format!("zblob compression failed: {err}"),
        })?;
    encoder.finish().map_err(|err| UpdateError::DeltaCorrupt {
        reason: format!("zblob finalization failed: {err}"),
    })
}

/// Decompresses a `.zblob` payload with strict `expected_size` and `expected_sha256` verification.
///
/// # Errors
///
/// Returns [`UpdateError::SizeLimitExceeded`], [`UpdateError::DeltaCorrupt`], or
/// [`UpdateError::DigestMismatch`].
pub fn decompress_zblob(
    compressed: &[u8],
    expected_size: u64,
    expected_sha256_hex: &str,
    context: &str,
) -> Result<Vec<u8>, UpdateError> {
    if expected_size > MAX_SINGLE_FILE_BYTES {
        return Err(UpdateError::SizeLimitExceeded {
            context: context.to_owned(),
            size: expected_size,
            max: MAX_SINGLE_FILE_BYTES,
        });
    }
    let cap = usize::try_from(expected_size)
        .unwrap_or(0)
        .min(INITIAL_ALLOC_CAP);
    let mut out = Vec::with_capacity(cap);
    let mut bounded = ZlibDecoder::new(compressed).take(expected_size + 1);
    bounded
        .read_to_end(&mut out)
        .map_err(|err| UpdateError::DeltaCorrupt {
            reason: format!("corrupt zblob stream for '{context}': {err}"),
        })?;
    if out.len() as u64 > expected_size {
        return Err(UpdateError::SizeLimitExceeded {
            context: context.to_owned(),
            size: out.len() as u64,
            max: expected_size,
        });
    }
    if out.len() as u64 != expected_size {
        return Err(UpdateError::DeltaCorrupt {
            reason: format!(
                "zblob size mismatch for '{context}': expected {expected_size}, got {}",
                out.len()
            ),
        });
    }
    let actual_hex = encode_hex_lower(&sha256_bytes(&out));
    if !actual_hex.eq_ignore_ascii_case(expected_sha256_hex) {
        return Err(UpdateError::DigestMismatch {
            context: context.to_owned(),
            expected: expected_sha256_hex.to_ascii_lowercase(),
            actual: actual_hex,
        });
    }
    Ok(out)
}

/// Per-file payload inside a multi-file `.pak` [`PatchArchive`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchEntry {
    /// `NoduPatch v1` delta entry keyed to a specific base file digest.
    Delta {
        /// Normalized forward-slash relative path.
        path: String,
        /// Raw `NDP1` delta stream (self-describing base/target sizes and SHA-256 digests).
        ndp1_bytes: Vec<u8>,
    },
    /// Full zlib-compressed file payload (used for newly added files or tiny files smaller than an `NDP1` header).
    FullZlib {
        /// Normalized forward-slash relative path.
        path: String,
        /// Zlib-compressed raw file bytes.
        zlib_bytes: Vec<u8>,
    },
}

impl PatchEntry {
    /// Relative path of this entry inside `app_root`.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Delta { path, .. } | Self::FullZlib { path, .. } => path,
        }
    }
}

/// Multi-file `.pak` patch bundle delivering all changed/added files for `from_ver -> to_ver` in one HTTP fetch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatchArchive {
    entries: BTreeMap<String, PatchEntry>,
}

impl PatchArchive {
    /// Creates an empty [`PatchArchive`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of per-file entries stored in this archive.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the archive holds zero entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Inserts a validated [`PatchEntry`] into the archive.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::PathEscape`] if the entry's path is unsafe.
    pub fn insert(&mut self, entry: PatchEntry) -> Result<(), UpdateError> {
        validate_relative_path(entry.path())?;
        self.entries.insert(entry.path().to_owned(), entry);
        Ok(())
    }

    /// Looks up the patch entry for `rel_path`.
    #[must_use]
    pub fn get(&self, rel_path: &str) -> Option<&PatchEntry> {
        self.entries.get(rel_path)
    }

    /// Iterates over `(path, PatchEntry)` pairs in deterministic sorted order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &PatchEntry)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Serializes this archive into the binary+zlib `.pak` (`NPAK` v1) wire format.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::SizeLimitExceeded`] or [`UpdateError::DeltaCorrupt`].
    pub fn to_bytes(&self) -> Result<Vec<u8>, UpdateError> {
        let mut body = Vec::new();
        let count =
            u32::try_from(self.entries.len()).map_err(|_| UpdateError::SizeLimitExceeded {
                context: "pak.entry_count".to_owned(),
                size: self.entries.len() as u64,
                max: u64::from(u32::MAX),
            })?;
        write_varint_u64(&mut body, u64::from(count))?;

        for entry in self.entries.values() {
            validate_relative_path(entry.path())?;
            let (kind, path, payload) = match entry {
                PatchEntry::Delta { path, ndp1_bytes } => {
                    (PAK_ENTRY_DELTA, path.as_bytes(), ndp1_bytes.as_slice())
                }
                PatchEntry::FullZlib { path, zlib_bytes } => {
                    (PAK_ENTRY_FULL_ZLIB, path.as_bytes(), zlib_bytes.as_slice())
                }
            };
            body.push(kind);
            write_varint_u64(&mut body, path.len() as u64)?;
            body.extend_from_slice(path);
            write_varint_u64(&mut body, payload.len() as u64)?;
            body.extend_from_slice(payload);
        }

        let uncompressed_len = body.len() as u64;
        if uncompressed_len > MAX_PATCH_ARCHIVE_BYTES {
            return Err(UpdateError::SizeLimitExceeded {
                context: "pak.uncompressed_len".to_owned(),
                size: uncompressed_len,
                max: MAX_PATCH_ARCHIVE_BYTES,
            });
        }

        let mut out = Vec::with_capacity(PAK_HEADER_BYTES + body.len());
        out.extend_from_slice(PAK_MAGIC);
        out.push(PAK_VERSION);
        out.extend_from_slice(&uncompressed_len.to_le_bytes());

        let mut encoder = ZlibEncoder::new(&mut out, Compression::default());
        encoder
            .write_all(&body)
            .map_err(|err| UpdateError::DeltaCorrupt {
                reason: format!("failed compressing .pak body: {err}"),
            })?;
        encoder.finish().map_err(|err| UpdateError::DeltaCorrupt {
            reason: format!("failed finalizing .pak zlib stream: {err}"),
        })?;
        Ok(out)
    }

    /// Decodes and validates a `.pak` (`NPAK` v1) archive from bytes.
    ///
    /// Bounds decompression against [`MAX_PATCH_ARCHIVE_BYTES`] and validates every entry path with
    /// [`validate_relative_path`].
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::DeltaCorrupt`], [`UpdateError::SizeLimitExceeded`], or [`UpdateError::PathEscape`].
    pub fn from_bytes(raw: &[u8]) -> Result<Self, UpdateError> {
        let mut entries = BTreeMap::new();
        stream_pak_entries(raw, |entry| {
            entries.insert(entry.path().to_owned(), entry);
            Ok(())
        })?;
        Ok(Self { entries })
    }
}

const MAX_PAK_PATH_BYTES: u64 = 4096;

struct CountingReader<R> {
    inner: R,
    bytes_read: u64,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read = self.bytes_read.saturating_add(n as u64);
        Ok(n)
    }
}

fn check_pak_stream_limit(bytes_read: u64, uncompressed_len: u64) -> Result<(), UpdateError> {
    if bytes_read > uncompressed_len {
        return Err(UpdateError::SizeLimitExceeded {
            context: "pak.body".to_owned(),
            size: bytes_read,
            max: uncompressed_len,
        });
    }
    Ok(())
}

/// Streams and validates a `.pak` (`NPAK` v1) archive one entry at a time from `reader`.
///
/// Decompresses incrementally without allocating a whole-archive buffer, bounding total
/// decompressed bytes against [`MAX_PATCH_ARCHIVE_BYTES`] and invoking `on_entry` sequentially so
/// each [`PatchEntry`] can be reconstructed to disk and dropped before the next entry is read.
pub(crate) fn stream_pak_entries<R, F>(mut reader: R, mut on_entry: F) -> Result<(), UpdateError>
where
    R: Read,
    F: FnMut(PatchEntry) -> Result<(), UpdateError>,
{
    let mut header = [0u8; PAK_HEADER_BYTES];
    let mut hdr_filled = 0usize;
    while hdr_filled < PAK_HEADER_BYTES {
        let n =
            reader
                .read(&mut header[hdr_filled..])
                .map_err(|err| UpdateError::DeltaCorrupt {
                    reason: format!("failed reading .pak header: {err}"),
                })?;
        if n == 0 {
            return Err(UpdateError::DeltaCorrupt {
                reason: format!(".pak archive too short: {hdr_filled} bytes < {PAK_HEADER_BYTES}"),
            });
        }
        hdr_filled += n;
    }

    if &header[..4] != PAK_MAGIC {
        return Err(UpdateError::DeltaCorrupt {
            reason: "missing NPAK magic header".to_owned(),
        });
    }
    let version = header[4];
    if version != PAK_VERSION {
        return Err(UpdateError::DeltaCorrupt {
            reason: format!("unsupported NPAK version {version}"),
        });
    }
    let mut uncompressed_bytes = [0u8; 8];
    uncompressed_bytes.copy_from_slice(&header[5..13]);
    let uncompressed_len = u64::from_le_bytes(uncompressed_bytes);
    if uncompressed_len > MAX_PATCH_ARCHIVE_BYTES {
        return Err(UpdateError::SizeLimitExceeded {
            context: "pak.uncompressed_len".to_owned(),
            size: uncompressed_len,
            max: MAX_PATCH_ARCHIVE_BYTES,
        });
    }
    let _ = usize::try_from(uncompressed_len).map_err(|_| UpdateError::SizeLimitExceeded {
        context: "pak.uncompressed_len".to_owned(),
        size: uncompressed_len,
        max: MAX_PATCH_ARCHIVE_BYTES,
    })?;

    let mut stream = CountingReader {
        inner: ZlibDecoder::new(reader).take(uncompressed_len + 1),
        bytes_read: 0,
    };

    let entry_count = read_varint_u64(&mut stream)?;
    check_pak_stream_limit(stream.bytes_read, uncompressed_len)?;
    let remaining_after_count = uncompressed_len.saturating_sub(stream.bytes_read);
    if entry_count > remaining_after_count / 4 {
        return Err(UpdateError::DeltaCorrupt {
            reason: format!(
                ".pak entry_count {entry_count} exceeds remaining archive capacity ({remaining_after_count} bytes)"
            ),
        });
    }

    let mut seen_paths = BTreeSet::new();

    for _ in 0..entry_count {
        let kind = read_optional_byte(&mut stream)?.ok_or_else(|| UpdateError::DeltaCorrupt {
            reason: "truncated .pak entry kind".to_owned(),
        })?;
        check_pak_stream_limit(stream.bytes_read, uncompressed_len)?;

        let path_len_u64 = read_varint_u64(&mut stream)?;
        check_pak_stream_limit(stream.bytes_read, uncompressed_len)?;
        if path_len_u64 > MAX_PAK_PATH_BYTES {
            return Err(UpdateError::DeltaCorrupt {
                reason: format!(
                    ".pak entry path length {path_len_u64} exceeds {MAX_PAK_PATH_BYTES} bytes"
                ),
            });
        }
        let max_rem_for_path = uncompressed_len.saturating_sub(stream.bytes_read);
        if path_len_u64 > max_rem_for_path {
            return Err(UpdateError::DeltaCorrupt {
                reason: "truncated .pak entry path".to_owned(),
            });
        }
        let path_len = usize::try_from(path_len_u64).map_err(|_| UpdateError::DeltaCorrupt {
            reason: ".pak path length overflow".to_owned(),
        })?;
        let mut path_bytes = Vec::with_capacity(path_len);
        read_exact_bounded(&mut stream, &mut path_bytes, path_len).map_err(|_| {
            UpdateError::DeltaCorrupt {
                reason: "truncated .pak entry path".to_owned(),
            }
        })?;
        check_pak_stream_limit(stream.bytes_read, uncompressed_len)?;

        let path_str = std::str::from_utf8(&path_bytes).map_err(|_| UpdateError::DeltaCorrupt {
            reason: ".pak entry path is not valid UTF-8".to_owned(),
        })?;
        validate_relative_path(path_str)?;
        let path = path_str.to_owned();

        if !seen_paths.insert(path.clone()) {
            return Err(UpdateError::DeltaCorrupt {
                reason: format!("duplicate .pak entry for '{path}'"),
            });
        }

        let payload_len_u64 = read_varint_u64(&mut stream)?;
        check_pak_stream_limit(stream.bytes_read, uncompressed_len)?;
        let max_rem_for_payload = uncompressed_len.saturating_sub(stream.bytes_read);
        if payload_len_u64 > max_rem_for_payload {
            // Drain up to max_rem_for_payload + 1 bytes without unbounded allocation to detect zip-bombs.
            let mut sink_buf = [0u8; 8 * 1024];
            let mut left = max_rem_for_payload.saturating_add(1);
            while left > 0 {
                let step =
                    usize::try_from(left.min(sink_buf.len() as u64)).unwrap_or(sink_buf.len());
                let n = stream.read(&mut sink_buf[..step]).map_err(|err| {
                    UpdateError::DeltaCorrupt {
                        reason: format!("corrupt .pak zlib body: {err}"),
                    }
                })?;
                if n == 0 {
                    break;
                }
                left = left.saturating_sub(n as u64);
            }
            check_pak_stream_limit(stream.bytes_read, uncompressed_len)?;
            return Err(UpdateError::DeltaCorrupt {
                reason: format!("truncated .pak payload for '{path}'"),
            });
        }
        let payload_len =
            usize::try_from(payload_len_u64).map_err(|_| UpdateError::DeltaCorrupt {
                reason: ".pak payload length overflow".to_owned(),
            })?;
        let mut payload = Vec::with_capacity(payload_len.min(INITIAL_ALLOC_CAP));
        read_exact_bounded(&mut stream, &mut payload, payload_len).map_err(|_| {
            UpdateError::DeltaCorrupt {
                reason: format!("truncated .pak payload for '{path}'"),
            }
        })?;
        check_pak_stream_limit(stream.bytes_read, uncompressed_len)?;

        let item = match kind {
            PAK_ENTRY_DELTA => {
                let _ = DeltaHeader::parse(&payload)?;
                PatchEntry::Delta {
                    path,
                    ndp1_bytes: payload,
                }
            }
            PAK_ENTRY_FULL_ZLIB => PatchEntry::FullZlib {
                path,
                zlib_bytes: payload,
            },
            other => {
                return Err(UpdateError::DeltaCorrupt {
                    reason: format!("unknown .pak entry kind 0x{other:02x}"),
                });
            }
        };
        on_entry(item)?;
    }

    if read_optional_byte(&mut stream)?.is_some() {
        check_pak_stream_limit(stream.bytes_read, uncompressed_len)?;
        return Err(UpdateError::DeltaCorrupt {
            reason: "unexpected trailing bytes in .pak archive body".to_owned(),
        });
    }
    if stream.bytes_read != uncompressed_len {
        return Err(UpdateError::DeltaCorrupt {
            reason: format!(
                ".pak uncompressed length mismatch: expected {uncompressed_len}, got {}",
                stream.bytes_read
            ),
        });
    }

    Ok(())
}

fn write_op_copy<W: Write>(writer: &mut W, offset: u64, len: u64) -> Result<(), UpdateError> {
    writer
        .write_all(&[OP_COPY])
        .map_err(|err| UpdateError::DeltaCorrupt {
            reason: format!("failed writing Copy tag: {err}"),
        })?;
    write_varint_u64(writer, offset)?;
    write_varint_u64(writer, len)
}

fn write_op_insert<W: Write>(writer: &mut W, bytes: &[u8]) -> Result<(), UpdateError> {
    writer
        .write_all(&[OP_INSERT])
        .map_err(|err| UpdateError::DeltaCorrupt {
            reason: format!("failed writing Insert tag: {err}"),
        })?;
    write_varint_u64(writer, bytes.len() as u64)?;
    writer
        .write_all(bytes)
        .map_err(|err| UpdateError::DeltaCorrupt {
            reason: format!("failed writing Insert bytes: {err}"),
        })
}

fn write_varint_u64<W: Write>(writer: &mut W, mut val: u64) -> Result<(), UpdateError> {
    let mut buf = [0u8; 10];
    let mut idx = 0;
    loop {
        let low = u8::try_from(val & 0x7f).unwrap_or(0);
        val >>= 7;
        if val == 0 {
            buf[idx] = low;
            idx += 1;
            break;
        }
        buf[idx] = low | 0x80;
        idx += 1;
    }
    writer
        .write_all(&buf[..idx])
        .map_err(|err| UpdateError::DeltaCorrupt {
            reason: format!("failed writing varint: {err}"),
        })
}

fn read_optional_byte<R: Read>(reader: &mut R) -> Result<Option<u8>, UpdateError> {
    let mut byte = [0u8; 1];
    match reader.read(&mut byte) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(byte[0])),
        Err(err) => Err(UpdateError::DeltaCorrupt {
            reason: format!("failed reading delta stream byte: {err}"),
        }),
    }
}

fn read_varint_u64<R: Read>(reader: &mut R) -> Result<u64, UpdateError> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = read_optional_byte(reader)?.ok_or_else(|| UpdateError::DeltaCorrupt {
            reason: "unexpected EOF while decoding varint".to_owned(),
        })?;
        let low = u64::from(byte & 0x7f);
        if shift == 63 && low > 1 {
            return Err(UpdateError::DeltaCorrupt {
                reason: "varint u64 overflow".to_owned(),
            });
        }
        result |= low << shift;
        if byte & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift > 63 {
            return Err(UpdateError::DeltaCorrupt {
                reason: "varint exceeded 10 bytes".to_owned(),
            });
        }
    }
}

fn read_exact_bounded<R: Read>(
    reader: &mut R,
    out: &mut Vec<u8>,
    mut remaining: usize,
) -> Result<(), UpdateError> {
    let mut scratch = [0u8; 8 * 1024];
    while remaining > 0 {
        let to_read = remaining.min(scratch.len());
        let n = reader
            .read(&mut scratch[..to_read])
            .map_err(|err| UpdateError::DeltaCorrupt {
                reason: format!("failed reading Insert payload: {err}"),
            })?;
        if n == 0 {
            return Err(UpdateError::DeltaCorrupt {
                reason: "unexpected EOF inside Insert payload".to_owned(),
            });
        }
        out.extend_from_slice(&scratch[..n]);
        remaining -= n;
    }
    Ok(())
}
