// SPDX-License-Identifier: MIT
// Raw (headerless) DEFLATE via the system zlib — the same library and
// defaults CPython's zlib module uses on macOS (libz 1.2.12), so compressed
// member streams are byte-identical to Python zipfile output.

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};

/// Hard cap for `Inflater::inflate_all` so untrusted streams cannot trigger
/// unbounded memory growth.
pub const MAX_INFLATE_BYTES: usize = 64 * 1024 * 1024;
const SCRATCH_BYTES: usize = 16 * 1024;

/// Errors here map to Python's `zlib.error` in the restore-package wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZlibError;

impl std::fmt::Display for ZlibError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("zlib error")
    }
}

impl std::error::Error for ZlibError {}

/// `zlib.compressobj(-1, DEFLATED, -15).compress(data) + flush()` in one shot:
/// level 6, default memLevel/strategy, raw stream.
///
/// # Errors
///
/// Returns `ZlibError` if the underlying zlib compressor reports an error or
/// stalls without progress.
pub fn deflate(data: &[u8]) -> std::result::Result<Vec<u8>, ZlibError> {
    let mut c = Compress::new(Compression::new(6), false);
    // Worst case fits comfortably inside input + slack; grow on demand.
    let mut out = Vec::with_capacity(data.len() / 4 + 256);
    let mut fed = 0usize;
    loop {
        let before_in = c.total_in();
        let before_out = c.total_out();
        if out.capacity() == out.len() {
            out.reserve(out.len().max(1024) * 2);
        }
        let status = c
            .compress_vec(&data[fed..], &mut out, FlushCompress::None)
            .map_err(|_| ZlibError)?;
        let produced = usize::try_from(c.total_out() - before_out).map_err(|_| ZlibError)?;
        fed += usize::try_from(c.total_in() - before_in).map_err(|_| ZlibError)?;
        if fed == data.len() {
            break;
        }
        if matches!(status, Status::BufError) && produced == 0 {
            return Err(ZlibError);
        }
    }
    loop {
        let before_out = c.total_out();
        if out.capacity() == out.len() {
            out.reserve(64 * 1024);
        }
        let status = c
            .compress_vec(&[], &mut out, FlushCompress::Finish)
            .map_err(|_| ZlibError)?;
        let produced = usize::try_from(c.total_out() - before_out).map_err(|_| ZlibError)?;
        if status == Status::StreamEnd {
            break;
        }
        if matches!(status, Status::BufError) && produced == 0 {
            out.reserve(64 * 1024);
        }
    }
    Ok(out)
}

/// Streaming inflater equivalent to `zipfile`'s member reader: feed packed
/// bytes, take inflated output; `finished` reports end-of-stream so callers
/// can enforce the expected uncompressed length.
#[derive(Debug)]
pub struct Inflater {
    inner: Decompress,
    done: bool,
}

impl Inflater {
    pub fn new() -> Self {
        Self {
            inner: Decompress::new(false),
            done: false,
        }
    }

    /// Inflate `chunk`, appending produced bytes to `out` up to `limit` total
    /// bytes in `out`. Immediately errors if output exceeds `limit` or if the
    /// stream is corrupt.
    ///
    /// # Errors
    ///
    /// Returns `ZlibError` if `out` exceeds `limit`, trailing bytes follow
    /// stream end, or the DEFLATE stream is corrupt.
    pub fn feed_limited(
        &mut self,
        chunk: &[u8],
        out: &mut Vec<u8>,
        limit: usize,
    ) -> std::result::Result<(), ZlibError> {
        if out.len() > limit {
            return Err(ZlibError);
        }
        if self.done {
            if !chunk.is_empty() {
                // Bytes past stream end — our reader slices members exactly,
                // so trailing bytes mean a malformed container.
                return Err(ZlibError);
            }
            return Ok(());
        }
        let mut scratch = [0u8; SCRATCH_BYTES];
        let mut pos = 0usize;
        loop {
            let before_in = self.inner.total_in();
            let before_out = self.inner.total_out();
            let remaining = limit - out.len();
            let cap = remaining.min(SCRATCH_BYTES - 1) + 1;
            let status = self
                .inner
                .decompress(&chunk[pos..], &mut scratch[..cap], FlushDecompress::None)
                .map_err(|_| ZlibError)?;
            let consumed =
                usize::try_from(self.inner.total_in() - before_in).map_err(|_| ZlibError)?;
            let produced =
                usize::try_from(self.inner.total_out() - before_out).map_err(|_| ZlibError)?;
            if out.len() + produced > limit {
                return Err(ZlibError);
            }
            out.extend_from_slice(&scratch[..produced]);
            pos += consumed;
            match status {
                Status::StreamEnd => {
                    self.done = true;
                    if pos != chunk.len() {
                        return Err(ZlibError);
                    }
                    return Ok(());
                }
                Status::Ok | Status::BufError => {
                    if consumed == 0 && produced == 0 {
                        return Ok(());
                    }
                    if pos == chunk.len() && produced < cap {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Inflate `chunk`, appending produced bytes to `out` (bounded by
    /// [`MAX_INFLATE_BYTES`]).
    ///
    /// # Errors
    ///
    /// Returns `ZlibError` if output exceeds [`MAX_INFLATE_BYTES`], trailing
    /// bytes follow stream end, or the DEFLATE stream is corrupt.
    pub fn feed(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> std::result::Result<(), ZlibError> {
        self.feed_limited(chunk, out, MAX_INFLATE_BYTES)
    }

    /// True once the DEFLATE stream end marker was consumed.
    pub fn finished(&self) -> bool {
        self.done
    }

    /// Inflate `packed` fully with an explicit hard output cap `limit`.
    ///
    /// # Errors
    ///
    /// Returns `ZlibError` if output exceeds `limit`, the stream is truncated
    /// or has trailing bytes, or the DEFLATE data is corrupt.
    pub fn inflate_limited(packed: &[u8], limit: usize) -> std::result::Result<Vec<u8>, ZlibError> {
        let mut inf = Self::new();
        let mut out = Vec::with_capacity(limit.min(64 * 1024));
        inf.feed_limited(packed, &mut out, limit)?;
        if !inf.done {
            return Err(ZlibError);
        }
        Ok(out)
    }

    /// Inflate `packed` fully in one call (bounded by [`MAX_INFLATE_BYTES`]).
    ///
    /// # Errors
    ///
    /// Returns `ZlibError` if output exceeds [`MAX_INFLATE_BYTES`], the stream
    /// is truncated or has trailing bytes, or the DEFLATE data is corrupt.
    pub fn inflate_all(packed: &[u8]) -> std::result::Result<Vec<u8>, ZlibError> {
        Self::inflate_limited(packed, MAX_INFLATE_BYTES)
    }
}

impl Default for Inflater {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let data = b"hello hello hello deflate";
        let packed = deflate(data).expect("deflate");
        let out = Inflater::inflate_all(&packed).expect("inflate");
        assert_eq!(out, data);
    }

    #[test]
    fn known_stream_matches_python_zlib() {
        // python3 -c 'zlib.compressobj(-1, zlib.DEFLATED, -15).compress(b"abc"*8)+flush()'
        let expected: [u8; 7] = [0x4b, 0x4c, 0x4a, 0x4e, 0xc4, 0x86, 0x00];
        assert_eq!(deflate(&b"abc".repeat(8)).expect("deflate"), expected);
    }

    #[test]
    fn inflate_limited_aborts_immediately_past_cap() {
        let bomb = deflate(&vec![0u8; 256 * 1024]).expect("deflate");
        assert!(Inflater::inflate_limited(&bomb, 1024).is_err());
    }
}
