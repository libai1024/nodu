// SPDX-License-Identifier: MIT
//! Strict UTF-8 and WHATWG GBK text encoding (`encoding.cjs` parity).

use std::fmt;
use std::str::FromStr;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::error::{CoordinatorError, RpcFailure};

/// Precomputed WHATWG `TextDecoder('gbk', { fatal: true })` reverse table:
/// 24,067 sorted 6-byte records `(u32 codepoint_le, u8 b0, u8 b1)`.
const GBK_TABLE: &[u8] = include_bytes!("gbk_table.bin");
const RECORD_LEN: usize = 6;
const MAX_TEXT_UTF16_UNITS: usize = 65_536;
const MAX_WIRE_BYTES: usize = 65_536;

/// Supported serial wire text encodings (`protocol.json` `serial.encodings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// Standard UTF-8 (`"utf-8"`).
    Utf8,
    /// Strict GBK without lossy `'?'` substitution (`"gbk"`).
    Gbk,
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Utf8 => f.write_str("utf-8"),
            Self::Gbk => f.write_str("gbk"),
        }
    }
}

impl FromStr for Encoding {
    type Err = CoordinatorError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "utf-8" => Ok(Self::Utf8),
            "gbk" => Ok(Self::Gbk),
            other => Err(CoordinatorError::UnsupportedEncoding {
                encoding: other.to_owned(),
            }),
        }
    }
}

/// Looks up a Unicode scalar value in the sorted GBK table via binary search.
fn lookup_gbk(ch: char) -> Option<(u8, u8)> {
    let target = u32::from(ch);
    let count = GBK_TABLE.len() / RECORD_LEN;
    let mut low = 0_usize;
    let mut high = count;
    while low < high {
        let mid = low + (high - low) / 2;
        let offset = mid * RECORD_LEN;
        let cp = u32::from_le_bytes([
            GBK_TABLE[offset],
            GBK_TABLE[offset + 1],
            GBK_TABLE[offset + 2],
            GBK_TABLE[offset + 3],
        ]);
        match cp.cmp(&target) {
            std::cmp::Ordering::Less => low = mid + 1,
            std::cmp::Ordering::Greater => high = mid,
            std::cmp::Ordering::Equal => {
                return Some((GBK_TABLE[offset + 4], GBK_TABLE[offset + 5]));
            }
        }
    }
    None
}

/// Encodes `text` using `encoding`, strictly rejecting unrepresentable GBK characters
/// and inputs exceeding 65,536 UTF-16 code units (`encoding.cjs:4-19`).
///
/// # Errors
///
/// Returns [`CoordinatorError::TextTooLarge`] if `text` exceeds 65,536 UTF-16 code units,
/// or [`CoordinatorError::UnrepresentableGbk`] if `encoding` is [`Encoding::Gbk`] and `text`
/// contains a character outside the GBK repertoire.
pub fn encode_text(text: &str, encoding: Encoding) -> Result<Vec<u8>, CoordinatorError> {
    if text.encode_utf16().count() > MAX_TEXT_UTF16_UNITS {
        return Err(CoordinatorError::TextTooLarge);
    }
    match encoding {
        Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
        Encoding::Gbk => {
            let mut out = Vec::with_capacity(text.len());
            for ch in text.chars() {
                let Some((b0, b1)) = lookup_gbk(ch) else {
                    return Err(CoordinatorError::UnrepresentableGbk { character: ch });
                };
                out.push(b0);
                // Every two-byte GBK sequence has a trail byte in 0x40..=0xFE (`b1 != 0`),
                // whereas all single-byte entries (`0x00..=0x7F` and `U+20AC -> 0x80`) store `b1 == 0`.
                if b1 != 0 {
                    out.push(b1);
                }
            }
            Ok(out)
        }
    }
}

/// Handles the coordinator `encodeText` RPC method (`service.cjs:485`).
pub(crate) fn handle_encode_text_rpc(args: &Value) -> Result<Value, RpcFailure> {
    let Some(text) = args.get("text").and_then(Value::as_str) else {
        return Err(RpcFailure::internal("发送文本过大或无效。"));
    };
    let encoding_str = args.get("encoding").and_then(Value::as_str).unwrap_or("");
    let encoding = Encoding::from_str(encoding_str).map_err(RpcFailure::from)?;
    let bytes = encode_text(text, encoding).map_err(RpcFailure::from)?;
    if bytes.len() > MAX_WIRE_BYTES {
        return Err(RpcFailure::new("badRequest", "一次最多发送 64 KiB。"));
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(json!({
        "data": encoded,
        "bytes": bytes.len(),
    }))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn gbk_table_is_strictly_sorted_and_has_expected_size() {
        assert_eq!(GBK_TABLE.len(), 24_067 * RECORD_LEN);
        let count = GBK_TABLE.len() / RECORD_LEN;
        let mut prev = None;
        for idx in 0..count {
            let off = idx * RECORD_LEN;
            let cp = u32::from_le_bytes([
                GBK_TABLE[off],
                GBK_TABLE[off + 1],
                GBK_TABLE[off + 2],
                GBK_TABLE[off + 3],
            ]);
            if let Some(p) = prev {
                assert!(cp > p, "table not strictly ascending at index {idx}");
            }
            prev = Some(cp);
        }
    }

    proptest! {
        #[test]
        fn ascii_strings_encode_identically_in_gbk_and_utf8(s in "[\\x00-\\x7f]{0,256}") {
            let gbk = encode_text(&s, Encoding::Gbk).expect("ascii is valid GBK");
            let utf8 = encode_text(&s, Encoding::Utf8).expect("ascii is valid UTF-8");
            prop_assert_eq!(gbk.as_slice(), s.as_bytes());
            prop_assert_eq!(utf8.as_slice(), s.as_bytes());
        }
    }
}
