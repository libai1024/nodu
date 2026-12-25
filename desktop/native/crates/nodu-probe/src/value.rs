// SPDX-License-Identifier: MIT
//! Raw target bytes to JSON (contracts §3.2 `value`) and scalar JSON to bytes.

use serde_json::{Map, Number, Value, json};

use crate::error::{ProbeError, Result, code};
use crate::expr::Target;
use crate::types::{BitField, Encoding, Type, TypeId, TypeTable};

const MAX_SAFE: u64 = (1 << 53) - 1;
const MAX_DEPTH: usize = 32;

fn le(bytes: &[u8]) -> u128 {
    bytes
        .iter()
        .rev()
        .fold(0u128, |acc, b| (acc << 8) | u128::from(*b))
}

fn mask(bits: u32) -> u128 {
    if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    }
}

fn sign_extend(raw: u128, bits: u32) -> i128 {
    if bits == 0 || bits >= 128 {
        return raw.cast_signed();
    }
    let shift = 128 - bits;
    (raw << shift).cast_signed() >> shift
}

fn unsigned_json(value: u128) -> Value {
    match u64::try_from(value) {
        Ok(v) if v <= MAX_SAFE => json!(v),
        _ => Value::String(value.to_string()),
    }
}

fn signed_json(value: i128) -> Value {
    match i64::try_from(value) {
        Ok(v) if v.unsigned_abs() <= MAX_SAFE => json!(v),
        _ => Value::String(value.to_string()),
    }
}

fn float_json(value: f64) -> Value {
    if value.is_nan() {
        Value::String("NaN".into())
    } else if value.is_infinite() {
        Value::String(if value > 0.0 { "Infinity" } else { "-Infinity" }.into())
    } else {
        Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

fn enum_json(values: &[(String, i64)], raw: u128, bits: u32, signed: bool) -> Value {
    let m = mask(bits);
    let name = values
        .iter()
        .find(|(_, v)| i128::from(*v).cast_unsigned() & m == raw & m)
        .map(|(n, _)| n.clone());
    let number = if signed {
        signed_json(sign_extend(raw, bits))
    } else {
        unsigned_json(raw & m)
    };
    json!({"enum": name, "value": number})
}

/// Interpret an integer held in `bits` bits as `ty` (base, enum or pointer).
fn integer_json(types: &TypeTable, ty: TypeId, raw: u128, bits: u32) -> Value {
    match types.resolved(ty) {
        Type::Base {
            encoding: Encoding::Signed,
            ..
        } => signed_json(sign_extend(raw, bits)),
        Type::Base {
            encoding: Encoding::Bool,
            ..
        } => Value::Bool(raw != 0),
        Type::Enum { values, signed, .. } => enum_json(values, raw, bits, *signed),
        Type::Pointer { .. } => Value::String(format!("0x{:08x}", raw & mask(bits))),
        _ => unsigned_json(raw & mask(bits)),
    }
}

/// Decode a bit-field from the bytes of its window.
#[must_use]
pub fn decode_bits(types: &TypeTable, ty: TypeId, bytes: &[u8], bits: BitField) -> Value {
    if bits.size == 0 || bits.size > 64 || bits.offset > 7 || bytes.len() < bits.window() as usize {
        return Value::Null;
    }
    let raw = (le(&bytes[..bits.window() as usize]) >> bits.offset) & mask(bits.size);
    integer_json(types, ty, raw, bits.size)
}

/// Decode `bytes` (at least the type's size) as `ty`.
#[must_use]
pub fn decode(types: &TypeTable, ty: TypeId, bytes: &[u8]) -> Value {
    decode_inner(types, ty, bytes, 0)
}

/// Decode a resolved [`Target`] from exactly the bytes read for it.
#[must_use]
pub fn decode_target(types: &TypeTable, target: &Target, bytes: &[u8]) -> Value {
    match target.bits {
        Some(bits) => decode_bits(types, target.ty, bytes, bits),
        None => decode(types, target.ty, bytes),
    }
}

/// The `text` rendering of a `char` array: bytes up to the first NUL, UTF-8 with replacement.
#[must_use]
pub fn char_text(types: &TypeTable, ty: TypeId, bytes: &[u8]) -> Option<String> {
    let Type::Array { element, .. } = types.resolved(ty) else {
        return None;
    };
    if !types.is_text_char(*element) {
        return None;
    }
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

fn decode_inner(types: &TypeTable, ty: TypeId, bytes: &[u8], depth: usize) -> Value {
    if depth > MAX_DEPTH {
        return Value::Null;
    }
    let id = types.resolve(ty);
    let Some(raw_size) = types.size_of(id) else {
        return match types.get(id) {
            Type::Array { .. } => Value::Array(Vec::new()),
            _ => Value::Null,
        };
    };
    let Ok(size) = usize::try_from(raw_size) else {
        return Value::Null;
    };
    if bytes.len() < size {
        return Value::Null;
    }
    let bytes = &bytes[..size];
    match types.get(id) {
        Type::Base {
            encoding: Encoding::Float,
            size: 4,
            ..
        } => {
            let v = f32::from_le_bytes(bytes.try_into().unwrap_or([0; 4]));
            if v.is_finite() {
                float_json(v.to_string().parse::<f64>().unwrap_or(f64::from(v)))
            } else {
                float_json(f64::from(v))
            }
        }
        Type::Base {
            encoding: Encoding::Float,
            size: 8,
            ..
        } => float_json(f64::from_le_bytes(bytes.try_into().unwrap_or([0; 8]))),
        Type::Base { size, .. } | Type::Enum { size, .. } | Type::Pointer { size, .. }
            if *size <= 16 =>
        {
            integer_json(types, id, le(bytes), size * 8)
        }
        Type::Array { element, count } => {
            let stride =
                usize::try_from(types.size_of(*element).unwrap_or(0)).unwrap_or(usize::MAX);
            let count = usize::try_from(count.unwrap_or(0)).unwrap_or(usize::MAX);
            if stride == 0 {
                return Value::Array(vec![Value::Null; count.min(4096)]);
            }
            Value::Array(
                (0..count)
                    .map(|i| decode_inner(types, *element, &bytes[i * stride..], depth + 1))
                    .collect(),
            )
        }
        Type::Aggregate { .. } => {
            let mut object = Map::new();
            fill_object(types, id, bytes, &mut object, depth + 1);
            Value::Object(object)
        }
        _ => Value::Null,
    }
}

fn fill_object(
    types: &TypeTable,
    ty: TypeId,
    bytes: &[u8],
    object: &mut Map<String, Value>,
    depth: usize,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let Type::Aggregate { members, .. } = types.resolved(ty) else {
        return;
    };
    for member in members {
        let Some(rest) = usize::try_from(member.offset)
            .ok()
            .and_then(|off| bytes.get(off..))
        else {
            continue;
        };
        match (&member.name, member.bits) {
            (None, None) => {
                if matches!(types.resolved(member.ty), Type::Aggregate { .. }) {
                    fill_object(types, member.ty, rest, object, depth + 1);
                }
            }
            (None, Some(_)) => {}
            (Some(name), Some(bits)) => {
                object.insert(name.clone(), decode_bits(types, member.ty, rest, bits));
            }
            (Some(name), None) => {
                object.insert(
                    name.clone(),
                    decode_inner(types, member.ty, rest, depth + 1),
                );
            }
        }
    }
}

fn bad_value(message: impl Into<String>) -> ProbeError {
    ProbeError::new(code::BAD_VALUE, message)
}

enum Input {
    Int(i128),
    Float(f64),
    Name(String),
}

fn parse_integer(text: &str) -> Option<i128> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let magnitude = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        u128::from_str_radix(&hex.replace('_', ""), 16).ok()?
    } else if let Some(bin) = digits
        .strip_prefix("0b")
        .or_else(|| digits.strip_prefix("0B"))
    {
        u128::from_str_radix(&bin.replace('_', ""), 2).ok()?
    } else if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit() || c == '_') {
        digits.replace('_', "").parse::<u128>().ok()?
    } else {
        return None;
    };
    let value = i128::try_from(magnitude).ok()?;
    Some(if negative { -value } else { value })
}

fn input(value: &Value) -> Result<Input> {
    match value {
        Value::Bool(b) => Ok(Input::Int(i128::from(*b))),
        Value::Number(n) => {
            if let Some(v) = n.as_i64() {
                Ok(Input::Int(i128::from(v)))
            } else if let Some(v) = n.as_u64() {
                Ok(Input::Int(i128::from(v)))
            } else {
                Ok(Input::Float(n.as_f64().unwrap_or(f64::NAN)))
            }
        }
        Value::String(text) => {
            let text = text.trim();
            match text {
                "true" => return Ok(Input::Int(1)),
                "false" => return Ok(Input::Int(0)),
                _ => {}
            }
            if let Some(v) = parse_integer(text) {
                return Ok(Input::Int(v));
            }
            if let Ok(v) = text.parse::<f64>()
                && text
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit() || c == '-' || c == '+' || c == '.')
            {
                return Ok(Input::Float(v));
            }
            if text
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            {
                return Ok(Input::Name(text.to_string()));
            }
            Err(bad_value(format!("无法识别的值：{text}")))
        }
        Value::Object(map) => match (map.get("enum"), map.get("value")) {
            (Some(Value::String(name)), _) => Ok(Input::Name(name.clone())),
            (_, Some(inner)) => input(inner),
            _ => Err(bad_value("对象形式的值需要 enum 或 value 字段。")),
        },
        _ => Err(bad_value("只能写入数字、布尔值或枚举名。")),
    }
}

fn int_of(input: Input, what: &str) -> Result<i128> {
    match input {
        Input::Int(v) => Ok(v),
        Input::Float(f) if f.fract() == 0.0 && f.abs() < 1e30 => {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "guard ensures f is finite, integral, and |f| < 1e30 < i128::MAX"
            )]
            let int_val = f as i128;
            Ok(int_val)
        }
        Input::Float(f) => Err(bad_value(format!("{what} 只能写入整数，收到 {f}。"))),
        Input::Name(name) => Err(bad_value(format!("{what} 不认识 {name}。"))),
    }
}

fn fits(value: i128, bits: u32, signed: bool) -> bool {
    if bits == 0 || bits > 64 {
        return false;
    }
    if signed {
        let max = (1i128 << (bits - 1)) - 1;
        value >= -max - 1 && value <= max
    } else {
        value >= 0 && value <= ((1i128 << bits) - 1)
    }
}

/// The bytes to write for `value` at `target`.
///
/// `current` holds the bytes now at the target; bit-fields keep the other
/// bits of their window. Only integers, booleans, floats and enums are writable.
///
/// # Errors
///
/// Returns [`code::BAD_VALUE`] when `target` is not a writable scalar, `value` cannot be
/// parsed, or `value` falls outside the scalar/bit-field range.
pub fn encode_scalar(
    types: &TypeTable,
    target: &Target,
    value: &Value,
    current: &[u8],
) -> Result<Vec<u8>> {
    let name = types.name(target.ty);
    let size = target.size as usize;
    if size == 0 || size > 16 {
        return Err(bad_value(format!(
            "{name} 占 {size} 字节，不能作为标量写入。"
        )));
    }
    if let Some(field) = target.bits
        && (field.size == 0
            || field.size > 64
            || field.offset > 7
            || field.window() as usize != size)
    {
        return Err(bad_value(format!("{name} 的位域布局无效，不能写入。")));
    }
    let given = input(value)?;
    let (raw, bits): (u128, u32) = match types.resolved(target.ty) {
        Type::Base {
            encoding: Encoding::Float,
            size: fsize,
            ..
        } if target.bits.is_none() => {
            let v = match given {
                Input::Int(v) => v as f64,
                Input::Float(v) => v,
                Input::Name(n) => return Err(bad_value(format!("{name} 需要数字，收到 {n}。"))),
            };
            if !v.is_finite() {
                return Err(bad_value("只能写入有限的浮点数。"));
            }
            return match fsize {
                4 if v.abs() <= f64::from(f32::MAX) => {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "v is finite and within f32::MIN..=f32::MAX; IEEE-754 rounding to target f32 is intended"
                    )]
                    let narrow = v as f32;
                    Ok(narrow.to_le_bytes().to_vec())
                }
                4 => Err(bad_value(format!("{v} 超出 float 范围。"))),
                8 => Ok(v.to_le_bytes().to_vec()),
                _ => Err(bad_value(format!("不支持 {fsize} 字节的浮点类型。"))),
            };
        }
        Type::Base {
            encoding: Encoding::Bool,
            size: bsize,
            ..
        } => {
            let v = int_of(given, &name)?;
            if v != 0 && v != 1 {
                return Err(bad_value(format!("{name} 只能写入 true/false 或 0/1。")));
            }
            (v.cast_unsigned(), target.bits.map_or(bsize * 8, |b| b.size))
        }
        Type::Base {
            encoding: encoding @ (Encoding::Signed | Encoding::Unsigned),
            size: width,
            ..
        } => {
            let bits = target.bits.map_or(width * 8, |b| b.size);
            let v = int_of(given, &name)?;
            if !fits(v, bits, *encoding == Encoding::Signed) {
                return Err(bad_value(format!(
                    "{v} 超出 {name}{} 的范围。",
                    target
                        .bits
                        .map_or(String::new(), |b| format!("（{} 位）", b.size))
                )));
            }
            (v.cast_unsigned() & mask(bits), bits)
        }
        Type::Enum {
            values,
            size: esize,
            signed,
            ..
        } => {
            let bits = target.bits.map_or(esize * 8, |b| b.size);
            let v = match given {
                Input::Name(n) => {
                    if let Some((_, v)) = values.iter().find(|(name, _)| *name == n) {
                        i128::from(*v)
                    } else {
                        let names: Vec<&str> = values.iter().map(|(n, _)| n.as_str()).collect();
                        return Err(bad_value(format!(
                            "{name} 没有枚举值 {n}（可用：{}）。",
                            names.join("、")
                        )));
                    }
                }
                other => int_of(other, &name)?,
            };
            if !fits(v, bits, *signed || v < 0) {
                return Err(bad_value(format!("{v} 超出 {name} 的范围。")));
            }
            (v.cast_unsigned() & mask(bits), bits)
        }
        _ => {
            return Err(bad_value(format!(
                "{name} 不能直接写入；只支持整数、浮点、布尔与枚举。"
            )));
        }
    };
    match target.bits {
        Some(field) => {
            if current.len() < size {
                return Err(bad_value("缺少位域当前的字节。"));
            }
            let window = le(&current[..size]);
            let cleared = window & !(mask(field.size) << field.offset);
            let merged = cleared | ((raw & mask(bits)) << field.offset);
            Ok(merged.to_le_bytes()[..size].to_vec())
        }
        None => Ok(raw.to_le_bytes()[..size].to_vec()),
    }
}

/// True when `ty` can be written by [`encode_scalar`].
#[must_use]
pub fn is_writable_scalar(types: &TypeTable, ty: TypeId) -> bool {
    matches!(
        types.resolved(ty),
        Type::Base {
            encoding: Encoding::Signed | Encoding::Unsigned | Encoding::Bool | Encoding::Float,
            ..
        } | Type::Enum { .. }
    )
}
