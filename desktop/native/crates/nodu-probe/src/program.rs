// SPDX-License-Identifier: MIT
//! Variables with static storage and their types.

use std::fmt::Write as _;

use crate::error::{ProbeError, Result, code};
use crate::types::{TypeId, TypeTable};

/// A variable with a fixed address: a global, a file `static`, or a function `static`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub address: u32,
    pub ty: TypeId,
    /// Name of the compile unit as recorded by the compiler, for example `App/main.c`.
    pub file: Option<String>,
    /// Enclosing function for function-scope `static` variables.
    pub function: Option<String>,
    pub external: bool,
}

/// Types and variables of one firmware image.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Program {
    pub types: TypeTable,
    pub variables: Vec<Variable>,
}

/// `wanted` names `unit` if equal or a trailing path of it (`main.c` matches `App/main.c`).
#[must_use]
pub fn file_matches(unit: &str, wanted: &str) -> bool {
    let unit = unit.replace('\\', "/");
    let wanted = wanted.replace('\\', "/");
    unit == wanted || unit.ends_with(&format!("/{wanted}"))
}

impl Program {
    #[must_use]
    pub fn new(types: TypeTable, variables: Vec<Variable>) -> Self {
        Self { types, variables }
    }

    /// Resolve `name`, optionally qualified by compile unit and function.
    ///
    /// Without `function` only file-scope variables match. Several matches are
    /// accepted only when exactly one of them is external (a global wins over
    /// same-named `static`s in other files).
    ///
    /// # Errors
    ///
    /// Returns [`code::NO_SYMBOL`] when no matching variable exists, or [`code::BAD_EXPRESSION`]
    /// when multiple static variables match ambiguously.
    pub fn find(
        &self,
        file: Option<&str>,
        function: Option<&str>,
        name: &str,
    ) -> Result<&Variable> {
        let candidates: Vec<&Variable> = self
            .variables
            .iter()
            .filter(|v| v.name == name)
            .filter(|v| {
                file.is_none_or(|f| v.file.as_deref().is_some_and(|unit| file_matches(unit, f)))
            })
            .filter(|v| v.function.as_deref() == function)
            .collect();
        match candidates.as_slice() {
            [only] => Ok(only),
            [] => {
                let scoped: Vec<String> = self
                    .variables
                    .iter()
                    .filter(|v| v.name == name && v.function.is_some() && function.is_none())
                    .map(|v| self.qualified(v))
                    .collect();
                let mut message = format!("固件里没有变量 {name}");
                if let Some(f) = file {
                    let _ = write!(message, "（在 {f} 中）");
                }
                if scoped.is_empty() {
                    message.push_str("。它可能未被使用而被编译器优化掉，或工程尚未重新编译。");
                } else {
                    let _ = write!(message, "。函数内的静态变量请写成 {}。", scoped.join("、"));
                }
                Err(ProbeError::new(code::NO_SYMBOL, message))
            }
            many => {
                let external: Vec<&&Variable> = many.iter().filter(|v| v.external).collect();
                if let [only] = external.as_slice() {
                    return Ok(only);
                }
                let options: Vec<String> = many.iter().map(|v| self.qualified(v)).collect();
                Err(ProbeError::expression(format!(
                    "有多个名为 {name} 的变量，请写成 {} 之一。",
                    options.join("、")
                )))
            }
        }
    }

    /// The shortest expression that names `variable` unambiguously.
    #[must_use]
    pub fn expression_for(&self, variable: &Variable) -> String {
        let plain = match &variable.function {
            Some(function) => format!("{function}::{}", variable.name),
            None => variable.name.clone(),
        };
        let unique = self
            .find(None, variable.function.as_deref(), &variable.name)
            .is_ok_and(|found| found == variable);
        if unique {
            plain
        } else {
            self.qualified(variable)
        }
    }

    /// `file::[function::]name`, with the file's base name when that is unambiguous.
    fn qualified(&self, variable: &Variable) -> String {
        let scope = |file: &str| {
            let mut text = format!("{file}::");
            if let Some(function) = &variable.function {
                text.push_str(function);
                text.push_str("::");
            }
            text.push_str(&variable.name);
            text
        };
        let Some(file) = &variable.file else {
            return scope("").trim_start_matches("::").to_string();
        };
        let normalized = file.replace('\\', "/");
        let base = normalized.rsplit('/').next().unwrap_or(&normalized);
        let unique = self
            .variables
            .iter()
            .filter(|v| {
                v.name == variable.name
                    && v.function == variable.function
                    && v.file
                        .as_deref()
                        .is_some_and(|unit| file_matches(unit, base))
            })
            .count()
            == 1;
        scope(if unique { base } else { file })
    }
}
