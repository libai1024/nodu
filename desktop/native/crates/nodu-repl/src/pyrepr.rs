// SPDX-License-Identifier: MIT
//! Minimal `repr`/`ast.literal_eval` subset used to decode values the board
//! prints back (`print(repr(...))`): tuples, lists, ints, bools, `None`,
//! strings and byte strings. Anything outside this subset is a parse error.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PyValue {
    None,
    Bool(bool),
    Int(i64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<PyValue>),
    Tuple(Vec<PyValue>),
}

impl PyValue {
    pub fn as_bytes(&self) -> Option<&[u8]> {
        if let Self::Bytes(b) = self {
            Some(b)
        } else {
            None
        }
    }
    pub fn as_tuple(&self) -> Option<&[PyValue]> {
        if let Self::Tuple(t) = self {
            Some(t)
        } else {
            None
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        if let Self::Int(i) = self {
            Some(*i)
        } else {
            None
        }
    }
}

/// Specific reason a `repr` payload failed to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseErrorKind {
    UnexpectedByte(Option<u8>),
    TrailingData,
    BadLiteral,
    BadInteger,
    SequenceTooDeep,
    UnterminatedSequence,
    EmptySequenceItem,
    MissingComma,
    UnterminatedString,
    UnterminatedEscape,
    InvalidEscape(u8),
    InvalidHexEscape,
    InvalidUnicodeEscape,
    NonAsciiInBytesLiteral(u8),
}

/// Structured error returned by [`parse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    kind: ParseErrorKind,
    offset: usize,
}

impl ParseError {
    fn new(kind: ParseErrorKind, offset: usize) -> Self {
        Self { kind, offset }
    }

    pub fn kind(&self) -> &ParseErrorKind {
        &self.kind
    }

    pub fn offset(&self) -> usize {
        self.offset
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let offset = self.offset;
        match &self.kind {
            ParseErrorKind::UnexpectedByte(other) => {
                write!(f, "unexpected character {other:?} at offset {offset}")
            }
            ParseErrorKind::TrailingData => write!(f, "trailing data at offset {offset}"),
            ParseErrorKind::BadLiteral => write!(f, "bad literal at offset {offset}"),
            ParseErrorKind::BadInteger => write!(f, "bad integer at offset {offset}"),
            ParseErrorKind::SequenceTooDeep => write!(f, "sequence nested too deeply"),
            ParseErrorKind::UnterminatedSequence => write!(f, "unterminated sequence"),
            ParseErrorKind::EmptySequenceItem => write!(f, "empty item in sequence"),
            ParseErrorKind::MissingComma => write!(f, "missing comma in sequence"),
            ParseErrorKind::UnterminatedString => {
                write!(f, "unterminated string at offset {offset}")
            }
            ParseErrorKind::UnterminatedEscape => {
                write!(f, "unterminated escape at offset {offset}")
            }
            ParseErrorKind::InvalidEscape(esc) => {
                write!(f, "unsupported escape byte 0x{esc:02x} at offset {offset}")
            }
            ParseErrorKind::InvalidHexEscape => write!(f, "bad hex escape at offset {offset}"),
            ParseErrorKind::InvalidUnicodeEscape => {
                write!(f, "bad unicode escape at offset {offset}")
            }
            ParseErrorKind::NonAsciiInBytesLiteral(byte) => {
                write!(
                    f,
                    "non-ASCII byte 0x{byte:02x} in bytes literal at offset {offset}"
                )
            }
        }
    }
}

impl std::error::Error for ParseError {}

/// Parses a Python `repr` literal into a [`PyValue`].
///
/// # Errors
///
/// Returns [`ParseError`] if `text` contains unsupported syntax, malformed escapes or
/// integers, nesting deeper than 64 levels, or trailing characters.
pub fn parse(text: &str) -> Result<PyValue, ParseError> {
    let mut p = Parser {
        text,
        chars: text.as_bytes(),
        pos: 0,
        depth: 0,
    };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.pos != p.chars.len() {
        return Err(p.err(ParseErrorKind::TrailingData));
    }
    Ok(v)
}

struct Parser<'a> {
    text: &'a str,
    chars: &'a [u8],
    pos: usize,
    depth: usize,
}

const MAX_DEPTH: usize = 64;

impl Parser<'_> {
    fn err(&self, kind: ParseErrorKind) -> ParseError {
        ParseError::new(kind, self.pos)
    }

    fn err_at(offset: usize, kind: ParseErrorKind) -> ParseError {
        ParseError::new(kind, offset)
    }

    fn ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.chars.get(self.pos).copied()
    }

    fn value(&mut self) -> Result<PyValue, ParseError> {
        self.ws();
        match self.peek() {
            Some(b'(') => self.seq(b'(', b')').map(PyValue::Tuple),
            Some(b'[') => self.seq(b'[', b']').map(PyValue::List),
            Some(b'\'' | b'"') => self.str_literal().map(PyValue::Str),
            Some(b'b') if matches!(self.chars.get(self.pos + 1), Some(b'\'' | b'"')) => {
                self.pos += 1;
                self.bytes_literal().map(PyValue::Bytes)
            }
            Some(b'T') => self.keyword(b"True").map(|()| PyValue::Bool(true)),
            Some(b'F') => self.keyword(b"False").map(|()| PyValue::Bool(false)),
            Some(b'N') => self.keyword(b"None").map(|()| PyValue::None),
            Some(b'-' | b'0'..=b'9') => self.int().map(PyValue::Int),
            other => Err(self.err(ParseErrorKind::UnexpectedByte(other))),
        }
    }

    fn keyword(&mut self, kw: &[u8]) -> Result<(), ParseError> {
        if self
            .chars
            .get(self.pos..)
            .is_some_and(|s| s.starts_with(kw))
        {
            self.pos += kw.len();
            Ok(())
        } else {
            Err(self.err(ParseErrorKind::BadLiteral))
        }
    }

    fn int(&mut self) -> Result<i64, ParseError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        let slice = self
            .text
            .get(start..self.pos)
            .ok_or_else(|| Self::err_at(start, ParseErrorKind::BadInteger))?;
        slice
            .parse()
            .map_err(|_| Self::err_at(start, ParseErrorKind::BadInteger))
    }

    fn seq(&mut self, open: u8, close: u8) -> Result<Vec<PyValue>, ParseError> {
        debug_assert_eq!(self.peek(), Some(open));
        if self.depth >= MAX_DEPTH {
            return Err(self.err(ParseErrorKind::SequenceTooDeep));
        }
        self.depth += 1;
        let result = self.seq_inner(close);
        if result.is_ok() {
            self.depth -= 1;
        }
        result
    }

    fn seq_inner(&mut self, close: u8) -> Result<Vec<PyValue>, ParseError> {
        self.pos += 1;
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(close) {
            self.pos += 1;
            return Ok(items);
        }
        // First item; a leading comma rejects below in value().
        items.push(self.value()?);
        loop {
            self.ws();
            match self.peek() {
                None => return Err(self.err(ParseErrorKind::UnterminatedSequence)),
                Some(c) if c == close => {
                    self.pos += 1;
                    return Ok(items);
                }
                Some(b',') => {
                    // A comma must be followed by another value or the close.
                    // `[,,]`, `(1,,)` and `(1 2)` all reject.
                    self.pos += 1;
                    self.ws();
                    match self.peek() {
                        None => return Err(self.err(ParseErrorKind::UnterminatedSequence)),
                        Some(c) if c == close => {
                            self.pos += 1;
                            return Ok(items);
                        }
                        Some(b',') => return Err(self.err(ParseErrorKind::EmptySequenceItem)),
                        _ => items.push(self.value()?),
                    }
                }
                // Adjacent values without a comma are malformed.
                _ => return Err(self.err(ParseErrorKind::MissingComma)),
            }
        }
    }

    fn hex_digits(&mut self, count: usize, kind: ParseErrorKind) -> Result<u32, ParseError> {
        let start = self.pos;
        let bytes = self
            .chars
            .get(start..start.saturating_add(count))
            .ok_or_else(|| Self::err_at(start, kind.clone()))?;
        if bytes.len() != count || !bytes.iter().all(u8::is_ascii_hexdigit) {
            return Err(Self::err_at(start, kind));
        }
        let mut value = 0u32;
        for &b in bytes {
            let digit = match b {
                b'0'..=b'9' => u32::from(b - b'0'),
                b'a'..=b'f' => u32::from(b - b'a' + 10),
                b'A'..=b'F' => u32::from(b - b'A' + 10),
                _ => unreachable!("checked by is_ascii_hexdigit"),
            };
            value = (value << 4) | digit;
        }
        self.pos += count;
        Ok(value)
    }

    fn hex_byte(&mut self) -> Result<u8, ParseError> {
        let code = self.hex_digits(2, ParseErrorKind::InvalidHexEscape)?;
        Ok(u8::try_from(code).expect("two hex digits always fit in u8"))
    }

    fn octal_escape(&mut self, first: u8, esc_offset: usize) -> Result<u8, ParseError> {
        let mut value = u32::from(first - b'0');
        for _ in 0..2 {
            if let Some(d @ b'0'..=b'7') = self.peek() {
                self.pos += 1;
                value = (value << 3) | u32::from(d - b'0');
            } else {
                break;
            }
        }
        u8::try_from(value)
            .map_err(|_| Self::err_at(esc_offset, ParseErrorKind::InvalidEscape(first)))
    }

    fn str_literal(&mut self) -> Result<String, ParseError> {
        let quote_byte = self
            .peek()
            .ok_or_else(|| self.err(ParseErrorKind::UnterminatedString))?;
        let quote = char::from(quote_byte);
        self.pos += 1;
        let mut out = String::new();
        loop {
            let rest = self
                .text
                .get(self.pos..)
                .ok_or_else(|| self.err(ParseErrorKind::UnterminatedString))?;
            let ch = rest
                .chars()
                .next()
                .ok_or_else(|| self.err(ParseErrorKind::UnterminatedString))?;
            self.pos += ch.len_utf8();
            if ch == quote {
                return Ok(out);
            }
            if ch != '\\' {
                out.push(ch);
                continue;
            }
            let esc_offset = self.pos - 1;
            let e = self
                .peek()
                .ok_or_else(|| Self::err_at(esc_offset, ParseErrorKind::UnterminatedEscape))?;
            if !e.is_ascii() {
                return Err(Self::err_at(esc_offset, ParseErrorKind::InvalidEscape(e)));
            }
            self.pos += 1;
            match e {
                b'\\' => out.push('\\'),
                b'\'' => out.push('\''),
                b'"' => out.push('"'),
                b'a' => out.push('\x07'),
                b'b' => out.push('\x08'),
                b'f' => out.push('\x0c'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'v' => out.push('\x0b'),
                d @ b'0'..=b'7' => {
                    let byte = self.octal_escape(d, esc_offset)?;
                    out.push(char::from(byte));
                }
                b'x' => {
                    out.push(char::from(self.hex_byte()?));
                }
                b'u' => {
                    let code = self.hex_digits(4, ParseErrorKind::InvalidUnicodeEscape)?;
                    let scalar = char::from_u32(code).ok_or_else(|| {
                        Self::err_at(esc_offset, ParseErrorKind::InvalidUnicodeEscape)
                    })?;
                    out.push(scalar);
                }
                b'U' => {
                    let code = self.hex_digits(8, ParseErrorKind::InvalidUnicodeEscape)?;
                    let scalar = char::from_u32(code).ok_or_else(|| {
                        Self::err_at(esc_offset, ParseErrorKind::InvalidUnicodeEscape)
                    })?;
                    out.push(scalar);
                }
                other => {
                    return Err(Self::err_at(
                        esc_offset,
                        ParseErrorKind::InvalidEscape(other),
                    ));
                }
            }
        }
    }

    fn bytes_literal(&mut self) -> Result<Vec<u8>, ParseError> {
        let quote = self
            .peek()
            .ok_or_else(|| self.err(ParseErrorKind::UnterminatedString))?;
        self.pos += 1;
        let mut out = Vec::new();
        loop {
            let c = self
                .peek()
                .ok_or_else(|| self.err(ParseErrorKind::UnterminatedString))?;
            if !c.is_ascii() {
                return Err(self.err(ParseErrorKind::NonAsciiInBytesLiteral(c)));
            }
            self.pos += 1;
            match c {
                c if c == quote => return Ok(out),
                b'\\' => {
                    let esc_offset = self.pos - 1;
                    let e = self.peek().ok_or_else(|| {
                        Self::err_at(esc_offset, ParseErrorKind::UnterminatedEscape)
                    })?;
                    if !e.is_ascii() {
                        return Err(Self::err_at(esc_offset, ParseErrorKind::InvalidEscape(e)));
                    }
                    self.pos += 1;
                    match e {
                        b'\\' => out.push(b'\\'),
                        b'\'' => out.push(b'\''),
                        b'"' => out.push(b'"'),
                        b'a' => out.push(0x07),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'v' => out.push(0x0b),
                        d @ b'0'..=b'7' => out.push(self.octal_escape(d, esc_offset)?),
                        b'x' => {
                            out.push(self.hex_byte()?);
                        }
                        other => {
                            return Err(Self::err_at(
                                esc_offset,
                                ParseErrorKind::InvalidEscape(other),
                            ));
                        }
                    }
                }
                c => out.push(c),
            }
        }
    }
}

#[cfg(test)]
mod strictness_tests {
    use super::*;

    #[test]
    fn nested_over_64_fails() {
        let deep = "[".repeat(70) + "1" + &"]".repeat(70);
        let err = parse(&deep).unwrap_err();
        assert_eq!(err.kind(), &ParseErrorKind::SequenceTooDeep);
    }

    #[test]
    fn malformed_lists_fail() {
        for bad in ["(1 2)", "[,,]", "[1,,2]", "[,]", "[1,2", "[]extra"] {
            assert!(parse(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn nested_normal_ok() {
        let PyValue::List(items) = parse("[1,(2,[3]),(4,5)]").unwrap() else {
            panic!("expected list")
        };
        assert_eq!(items.len(), 3);
        let PyValue::Tuple(pair) = parse("(1,2,)").unwrap() else {
            panic!("expected tuple")
        };
        assert_eq!(pair.len(), 2); // trailing comma ok
    }

    #[test]
    fn string_and_bytes_escapes_follow_python_semantics() {
        // \x80 in str is U+0080 (not replacement char), whereas in bytes it is 0x80.
        assert_eq!(
            parse("'a\\x80\\u4e2d\\U0001f600\\0\\101'").unwrap(),
            PyValue::Str("a\u{80}中😀\0A".into())
        );
        assert_eq!(
            parse("b'\\x00\\xff\\0\\101\\a\\b\\f\\v'").unwrap(),
            PyValue::Bytes(vec![0x00, 0xff, 0x00, b'A', 0x07, 0x08, 0x0c, 0x0b])
        );
    }

    #[test]
    fn rejects_unknown_and_malformed_escapes() {
        for bad in [
            "'\\q'",
            "b'\\q'",
            "b'\\u1234'",
            "'\\x+a'",
            "b'\\x+a'",
            "'\\x1'",
            "'\\u12'",
            "'\\ud800'",
            "'\\400'",
            "b'\\400'",
        ] {
            let err = parse(bad).expect_err(bad);
            let _: &dyn std::error::Error = &err;
            assert!(!err.to_string().is_empty());
        }
    }
}
