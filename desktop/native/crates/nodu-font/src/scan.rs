// SPDX-License-Identifier: MIT
//! Extracts non-ASCII characters from C/C++ string and character literals.
//!
//! Works on the source after line splicing (translation phase 2). Comments and `#include`
//! header names are ignored. Escapes are decoded; adjacent narrow literals are concatenated
//! before their bytes are read as UTF-8, so `"\xe4\xb8" "\xad"` yields `中`.

/// One character found in a literal, with its 1-based source line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub ch: char,
    pub line: u32,
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || (!c.is_ascii() && c.is_alphanumeric())
}

/// Characters that are never collected: C1 controls and the byte-order mark.
pub fn ignored(c: char) -> bool {
    c.is_ascii() || ('\u{80}'..='\u{9F}').contains(&c) || c == '\u{FEFF}'
}

struct Lexer {
    s: Vec<(char, u32)>,
    i: usize,
    found: Vec<Found>,
    pending: Vec<u8>,
    pending_line: u32,
}

impl Lexer {
    fn peek(&self, k: usize) -> Option<char> {
        self.s.get(self.i + k).map(|&(c, _)| c)
    }

    fn line(&self) -> u32 {
        self.s.get(self.i).or(self.s.last()).map_or(1, |&(_, l)| l)
    }

    fn push(&mut self, ch: char, line: u32) {
        if !ignored(ch) {
            self.found.push(Found { ch, line });
        }
    }

    fn flush(&mut self) {
        let bytes = std::mem::take(&mut self.pending);
        let line = self.pending_line;
        for chunk in bytes.utf8_chunks() {
            for ch in chunk.valid().chars() {
                self.push(ch, line);
            }
        }
    }

    fn skip_line_comment(&mut self) {
        while let Some(c) = self.peek(0) {
            if c == '\n' {
                break;
            }
            self.i += 1;
        }
    }

    fn skip_block_comment(&mut self) {
        self.i += 2;
        while let Some(c) = self.peek(0) {
            if c == '*' && self.peek(1) == Some('/') {
                self.i += 2;
                return;
            }
            self.i += 1;
        }
    }

    fn prefix(&self) -> String {
        let mut start = self.i;
        while start > 0 && is_ident(self.s[start - 1].0) {
            start -= 1;
        }
        self.s[start..self.i].iter().map(|&(c, _)| c).collect()
    }

    fn in_number(&self) -> bool {
        let mut start = self.i;
        while start > 0
            && (is_ident(self.s[start - 1].0) || matches!(self.s[start - 1].0, '.' | '\''))
        {
            start -= 1;
        }
        start < self.i
            && (self.s[start].0.is_ascii_digit()
                || (self.s[start].0 == '.'
                    && self.s.get(start + 1).is_some_and(|c| c.0.is_ascii_digit())))
    }

    fn digits(&mut self, radix: u32, max: usize) -> u32 {
        let mut value = 0u32;
        let mut count = 0;
        while count < max {
            match self.peek(0).and_then(|c| c.to_digit(radix)) {
                Some(d) => {
                    value = value.saturating_mul(radix).saturating_add(d);
                    self.i += 1;
                    count += 1;
                }
                None => break,
            }
        }
        value
    }

    fn literal(&mut self, quote: char, wide: bool) {
        let line = self.line();
        self.i += 1;
        let mut wide_chars: Vec<(char, u32)> = Vec::new();
        let mut emit = |lexer: &mut Self, value: Unit| match (wide, value) {
            (false, Unit::Char(c)) => {
                let mut buf = [0u8; 4];
                lexer
                    .pending
                    .extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            (false, Unit::Raw(v)) => {
                if let Ok(byte) = u8::try_from(v) {
                    lexer.pending.push(byte);
                }
            }
            (true, Unit::Char(c)) => wide_chars.push((c, line)),
            (true, Unit::Raw(v)) => {
                if let Some(c) = char::from_u32(v) {
                    wide_chars.push((c, line));
                }
            }
        };
        while let Some(c) = self.peek(0) {
            if c == quote {
                self.i += 1;
                break;
            }
            if c == '\n' {
                break;
            }
            if c != '\\' {
                self.i += 1;
                emit(self, Unit::Char(c));
                continue;
            }
            let Some(e) = self.peek(1) else {
                self.i += 1;
                break;
            };
            self.i += 2;
            let unit = match e {
                'n' => Unit::Raw(0x0A),
                't' => Unit::Raw(0x09),
                'r' => Unit::Raw(0x0D),
                'a' => Unit::Raw(0x07),
                'b' => Unit::Raw(0x08),
                'f' => Unit::Raw(0x0C),
                'v' => Unit::Raw(0x0B),
                'e' | 'E' => Unit::Raw(0x1B),
                '0'..='7' => {
                    self.i -= 1;
                    Unit::Raw(self.digits(8, 3))
                }
                'x' => Unit::Raw(self.digits(16, usize::MAX)),
                'u' | 'U' => {
                    let want = if e == 'u' { 4 } else { 8 };
                    match char::from_u32(self.digits(16, want)) {
                        Some(c) => Unit::Char(c),
                        None => continue,
                    }
                }
                '\n' => continue,
                other => Unit::Char(other),
            };
            emit(self, unit);
        }
        for (c, l) in wide_chars {
            self.push(c, l);
        }
    }

    fn raw_string(&mut self) {
        let line = self.line();
        let start = self.i + 1;
        let mut j = start;
        while j < self.s.len()
            && j - start <= 16
            && !matches!(self.s[j].0, '(' | ')' | '\\' | '"' | ' ' | '\n')
        {
            j += 1;
        }
        if self.s.get(j).map(|c| c.0) != Some('(') {
            self.i += 1;
            return;
        }
        let delimiter: Vec<char> = self.s[start..j].iter().map(|c| c.0).collect();
        let mut k = j + 1;
        while k < self.s.len() {
            if self.s[k].0 == ')'
                && self.s[k + 1..]
                    .iter()
                    .map(|c| c.0)
                    .take(delimiter.len())
                    .eq(delimiter.iter().copied())
                && self.s.get(k + 1 + delimiter.len()).map(|c| c.0) == Some('"')
            {
                break;
            }
            let (c, l) = self.s[k];
            self.push(c, if l == 0 { line } else { l });
            k += 1;
        }
        self.i = (k + delimiter.len() + 2).min(self.s.len());
    }

    fn run(mut self) -> Vec<Found> {
        let mut line_start = true;
        while let Some(c) = self.peek(0) {
            if c == '\n' {
                line_start = true;
                self.i += 1;
                continue;
            }
            if c.is_whitespace() {
                self.i += 1;
                continue;
            }
            if c == '/' && self.peek(1) == Some('/') {
                self.skip_line_comment();
                continue;
            }
            if c == '/' && self.peek(1) == Some('*') {
                self.skip_block_comment();
                continue;
            }
            if c == '"' {
                let prefix = self.prefix();
                if prefix.ends_with('R')
                    && matches!(prefix.as_str(), "R" | "LR" | "uR" | "UR" | "u8R")
                {
                    self.flush();
                    self.raw_string();
                } else {
                    let wide = matches!(prefix.as_str(), "L" | "u" | "U");
                    if wide {
                        self.flush();
                    } else if self.pending.is_empty() {
                        self.pending_line = self.line();
                    }
                    self.literal('"', wide);
                }
                line_start = false;
                continue;
            }
            self.flush();
            if line_start && c == '#' {
                self.i += 1;
                while self.peek(0).is_some_and(|c| c != '\n' && c.is_whitespace()) {
                    self.i += 1;
                }
                let start = self.i;
                while self.peek(0).is_some_and(is_ident) {
                    self.i += 1;
                }
                let directive: String = self.s[start..self.i].iter().map(|c| c.0).collect();
                if matches!(directive.as_str(), "include" | "include_next" | "import") {
                    while self.peek(0).is_some_and(|c| c != '\n') {
                        if self.peek(0) == Some('/') && self.peek(1) == Some('*') {
                            self.skip_block_comment();
                        } else {
                            self.i += 1;
                        }
                    }
                }
                line_start = false;
                continue;
            }
            line_start = false;
            if c == '\'' {
                if self.in_number() {
                    self.i += 1;
                } else {
                    let wide = matches!(self.prefix().as_str(), "L" | "u" | "U");
                    self.pending_line = self.line();
                    self.literal('\'', wide);
                    self.flush();
                }
                continue;
            }
            self.i += 1;
        }
        self.flush();
        self.found
    }
}

enum Unit {
    Char(char),
    Raw(u32),
}

/// Scans one source text and returns the non-ASCII characters in its literals, in source order.
pub fn scan_source(text: &str) -> Vec<Found> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let raw: Vec<char> = text.chars().collect();
    let mut s = Vec::with_capacity(raw.len());
    let mut line = 1u32;
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i];
        if c == '\\' && raw.get(i + 1) == Some(&'\n') {
            i += 2;
            line += 1;
            continue;
        }
        if c == '\\' && raw.get(i + 1) == Some(&'\r') && raw.get(i + 2) == Some(&'\n') {
            i += 3;
            line += 1;
            continue;
        }
        if c == '\r' && raw.get(i + 1) == Some(&'\n') {
            i += 1;
            continue;
        }
        s.push((if c == '\r' { '\n' } else { c }, line));
        if c == '\n' || c == '\r' {
            line += 1;
        }
        i += 1;
    }
    Lexer {
        s,
        i: 0,
        found: Vec::new(),
        pending: Vec::new(),
        pending_line: 1,
    }
    .run()
}
