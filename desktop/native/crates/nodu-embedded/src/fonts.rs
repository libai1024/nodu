// SPDX-License-Identifier: MIT
//! `fonts` in `nodu.json` (contracts §1, §3.3) through `nodu-font`: generated glyph tables.
//! Runs in the preparation phase after the hooks; a project without `fonts` costs nothing.
//! Warnings (missing glyphs, skipped sources) become build diagnostics and never fail the build.

use std::path::Path;

use serde_json::{Value, json};

use crate::project::Project;
use crate::proto::{Failure, Outcome};

pub fn failure(error: nodu_font::FontError) -> Failure {
    Failure::new(error.code, error.message)
}

/// `fonts` replaced through `setProjectOptions` or found in the manifest: the generator's own rules.
///
/// # Errors
///
/// Returns `badManifest` if `value` cannot be parsed as font configurations, exceeds 16 entries,
/// or fails `nodu-font` validation rules.
pub fn validate(value: Option<&Value>) -> Outcome<()> {
    let configs = nodu_font::parse_value(value.unwrap_or(&Value::Null)).map_err(failure)?;
    if configs.len() > 16 {
        return Err(Failure::new("badManifest", "nodu.json：fonts 最多 16 项。"));
    }
    nodu_font::validate_all(&configs).map_err(failure)
}

pub fn configured(project: &Project) -> bool {
    project
        .manifest
        .get("fonts")
        .and_then(Value::as_array)
        .is_some_and(|fonts| !fonts.is_empty())
}

/// Generate every configured font table; `[]` when the manifest has none.
///
/// # Errors
///
/// Returns an error if parsing the `fonts` manifest block fails, if `nodu-font` table
/// generation fails, or if serializing generation outcomes fails.
pub fn generate(project: &Project, fonts_dir: &Path) -> Outcome<Vec<Value>> {
    if !configured(project) {
        return Ok(Vec::new());
    }
    let configs = nodu_font::parse_manifest(&project.manifest).map_err(failure)?;
    let outcomes =
        nodu_font::generate_fonts(&project.root, fonts_dir, &configs).map_err(failure)?;
    outcomes
        .iter()
        .map(|o| {
            serde_json::to_value(o)
                .map_err(|e| Failure::new("internal", format!("字模结果无法序列化：{e}")))
        })
        .collect()
}

/// One warning diagnostic per font warning.
pub fn diagnostics(fonts: &[Value]) -> Vec<Value> {
    fonts.iter().flat_map(|font| {
        let name = font["name"].as_str().unwrap_or_default().to_string();
        let output = font["output"].clone();
        font["warnings"].as_array().cloned().unwrap_or_default().into_iter().map(move |warning| {
            let mut message = warning["message"].as_str().unwrap_or_default().to_string();
            if let Some(chars) = warning["chars"].as_array().filter(|c| !c.is_empty()) {
                let listed: String = chars.iter().filter_map(Value::as_str).take(40).collect();
                if !message.contains(&listed) {
                    message = format!("{message}（{listed}{}）", if chars.len() > 40 { "…" } else { "" });
                }
            }
            json!({"source": "font", "severity": "warning", "file": warning.get("file").cloned().unwrap_or_else(|| output.clone()),
                "font": name, "code": warning["code"], "message": message})
        })
    }).collect()
}
