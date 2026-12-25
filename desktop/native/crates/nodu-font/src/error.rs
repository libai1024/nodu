// SPDX-License-Identifier: MIT
//! Stable error codes and warnings shared with the sidecar.

use std::fmt;

use serde::Serialize;

/// A failure that stops one font from being generated. `code` is stable, `message` is Chinese text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontError {
    pub code: &'static str,
    pub message: String,
}

impl FontError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn manifest(message: impl Into<String>) -> Self {
        Self::new("badManifest", message)
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("fontInvalid", message)
    }
    pub fn io(context: &str, error: &std::io::Error) -> Self {
        Self::new("io", format!("{context}：{error}"))
    }
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FontError {}

/// A non-fatal finding returned next to a successful result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Warning {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chars: Vec<String>,
}

impl Warning {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            file: None,
            chars: Vec::new(),
        }
    }
    #[must_use]
    pub fn in_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }
    #[must_use]
    pub fn with_chars(mut self, chars: impl IntoIterator<Item = char>) -> Self {
        self.chars = chars.into_iter().map(String::from).collect();
        self
    }
}
