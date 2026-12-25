// SPDX-License-Identifier: MIT
//! Snapshot-only C structure checks and AST summaries.
//!
//! Operates strictly in memory with bounded time, byte, and node budgets—no filesystem,
//! compiler, device, or network access.

#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::needless_pass_by_value,
    clippy::struct_excessive_bools
)]

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::ops::ControlFlow;
use std::time::{Duration, Instant};
use tree_sitter::{Node, ParseOptions, Parser};

/// Maximum C source size accepted by [`inspect_c_source`] (256 KiB).
pub const MAX_INSPECT_SOURCE_BYTES: usize = 256 * 1024;

/// Maximum AST node count traversed by [`inspect_c_source`].
const SUMMARY_NODE_BUDGET: usize = 150_000;

/// Maximum syntax error line numbers retained in [`SourceStructureSummary`].
const MAX_SUMMARY_ERROR_LINES: usize = 64;

/// Maximum AST node count traversed by the course rule checker [`inspect`].
const TUTOR_NODE_BUDGET: usize = 20_000;

/// Structured error returned when [`inspect`] rejects or aborts a check request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InspectError {
    /// Request source size, UTF-16 length, NUL byte, or rule constraints exceeded limits.
    RequestLimitExceeded,
    /// Embedded C grammar could not be loaded into `tree-sitter`.
    ParserUnavailable,
    /// Parsing exceeded the wall-clock timeout budget.
    ParseTimedOut,
    /// Syntax tree exceeded the node traversal budget.
    AstBudgetExceeded,
}

impl fmt::Display for InspectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::RequestLimitExceeded => "检查请求超过限制",
            Self::ParserUnavailable => "C语法解析器不可用",
            Self::ParseTimedOut => "语法检查超时",
            Self::AstBudgetExceeded => "语法树超过检查预算",
        };
        f.write_str(message)
    }
}

impl std::error::Error for InspectError {}

/// Input payload for course-rule C structure verification.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Raw UTF-8 C translation unit text.
    pub source: String,
    /// Structural call rules to check against defined functions.
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// Whether to extract side-effect-free course algorithm functions for host testing.
    #[serde(default)]
    pub extract_pure: bool,
}

/// A structural call verification rule targeting a single C function.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    /// Stable rule identifier echoed in [`Finding`].
    pub id: String,
    /// Structural predicate kind.
    pub kind: Kind,
    /// Enclosing C function name to inspect.
    pub function: String,
    /// Direct callee identifier tested by this rule.
    pub callee: String,
}

/// Structural predicate evaluated by a [`Rule`].
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// Verifies that `function` directly calls `callee`.
    Calls,
    /// Verifies that `function` does not call `callee`.
    NoCallIn,
    /// Verifies that every call to `callee` in `function` checks `HAL_OK`.
    ChecksReturn,
}

/// Evaluation outcome of a single [`Rule`].
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// Rule predicate is syntactically satisfied.
    Verified,
    /// Rule predicate is syntactically violated.
    NeedsWork,
    /// Scope ambiguity, preprocessor macros, or indirection prevented static certainty.
    Unknown,
}

/// Evaluation result corresponding to one [`Rule`] in [`Report`].
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    /// Rule identifier copied from [`Rule::id`].
    pub id: String,
    /// Computed structural verdict.
    pub verdict: Verdict,
    /// Optional 1-based source line of the first matching call site.
    pub line: Option<usize>,
    /// Human-readable explanation of the verdict.
    pub note: String,
}

/// Output report returned by [`inspect`].
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Wire schema version (`1`).
    pub schema: u8,
    /// Hex-encoded SHA-256 digest of the input source.
    pub source_digest: String,
    /// `"valid"` when free of syntax/top-level errors, otherwise `"incomplete"`.
    pub syntax: &'static str,
    /// Up to 16 1-based line numbers containing syntax or file-scope errors.
    pub error_lines: Vec<usize>,
    /// Up to 128 safe 1-based blank line numbers outside comments and directives.
    pub insertion_lines: Vec<usize>,
    /// Per-rule structural findings in request order.
    pub findings: Vec<Finding>,
    /// Extracted pure functions when `extract_pure` was requested and syntax is valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pure: Option<PureUnit>,
}

/// Self-contained pure C snippet extracted for host-side verification.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PureUnit {
    /// Extracted pure function names.
    pub functions: Vec<String>,
    /// Sanitized C source containing only whitelisted numeric defines and pure functions.
    pub source: String,
}

/// Parse health classification returned by [`inspect_c_source`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceSyntaxStatus {
    /// Parsed completely within budget with zero syntax errors.
    Valid,
    /// Parsed within budget, with one or more syntax or missing-token errors.
    SyntaxError,
    /// Input exceeded byte, NUL, time, or AST node budgets.
    BudgetExceeded,
}

/// Line span of a function definition discovered in a C translation unit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionSpan {
    /// C identifier of the defined function.
    pub name: String,
    /// 1-based starting line of the function definition.
    pub start_line: usize,
    /// 1-based ending line of the function definition.
    pub end_line: usize,
}

/// Stateless `tree-sitter` structural and syntax summary of a C source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct SourceStructureSummary {
    /// Lowercase hex SHA-256 digest of the source bytes.
    pub source_digest: String,
    /// Length of the source buffer in bytes.
    pub byte_len: usize,
    /// Total number of lines in the source buffer.
    pub line_count: usize,
    /// Overall syntax parse status.
    pub status: SourceSyntaxStatus,
    /// `true` when syntax error nodes, missing tokens, or invalid top-level statements exist.
    pub has_syntax_errors: bool,
    /// Sorted, deduplicated 1-based line numbers where syntax errors were found.
    pub error_lines: Vec<usize>,
    /// Function names defined in the file, ordered by source appearance.
    pub functions: Vec<String>,
    /// Detailed line spans for each defined function, ordered by source appearance.
    pub function_spans: Vec<FunctionSpan>,
    /// Number of `#include` directives in the translation unit.
    pub include_count: usize,
}

// Only these course algorithms and numeric constants cross the compiler boundary.
// Headers, globals, directives, attributes and external calls are never copied.
fn pure_unit(all: &[Node<'_>], source: &str) -> Option<PureUnit> {
    let names = ["sht30_crc8", "sht30_convert"];
    let constants = ["SHT30_CRC_POLY", "SHT30_CRC_INIT", "SHT30_RAW_FULL_SCALE"];
    if all.iter().any(|n| {
        n.kind().starts_with("preproc_")
            && !["preproc_include", "preproc_def", "preproc_arg"].contains(&n.kind())
    }) {
        return None;
    }
    let mut parts = Vec::new();
    for n in all.iter().filter(|n| n.kind() == "preproc_def") {
        let name = text(n.child_by_field_name("name")?, source);
        let value = text(n.child_by_field_name("value")?, source).trim();
        if !constants.contains(&name)
            || value.is_empty()
            || value.len() > 40
            || !value
                .bytes()
                .all(|c| c.is_ascii_hexdigit() || b"xXuUlL.fF".contains(&c))
        {
            return None;
        }
        parts.push(format!("#define {name} {value}\n"));
    }
    let mut functions = Vec::new();
    for name in names {
        let matches: Vec<_> = all
            .iter()
            .filter(|n| {
                n.kind() == "function_definition"
                    && function_name(**n, source).as_deref() == Some(name)
            })
            .collect();
        if matches.len() > 1 {
            return None;
        }
        if let Some(n) = matches.first() {
            if n.parent()?.kind() != "translation_unit" {
                return None;
            }
            let body = named_nodes(**n, TUTOR_NODE_BUDGET).ok()?;
            if body.iter().any(|c| {
                c.kind().contains("attribute")
                    || c.kind().contains("asm")
                    || c.kind().starts_with("preproc_")
                    || c.kind() == "call_expression"
                    || c.kind() == "identifier"
                        && (text(*c, source).starts_with("__") || text(*c, source) == "run_tests")
            }) {
                return None;
            }
            let code = text(**n, source);
            if code.contains(['#', '\\']) || code.contains("%:") || code.contains("??") {
                return None;
            }
            parts.push(code.into());
            functions.push(name.into());
        }
    }
    (!functions.is_empty()).then(|| PureUnit {
        functions,
        source: parts.join("\n"),
    })
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.chars()
            .enumerate()
            .all(|(i, c)| c.is_ascii_alphabetic() || c == '_' || i > 0 && c.is_ascii_digit())
}

fn text<'s>(n: Node<'_>, source: &'s str) -> &'s str {
    source.get(n.byte_range()).unwrap_or("")
}

fn named_nodes(root: Node<'_>, budget: usize) -> Result<Vec<Node<'_>>, InspectError> {
    let mut stack = vec![root];
    let mut result = Vec::new();
    while let Some(n) = stack.pop() {
        if result.len() >= budget {
            return Err(InspectError::AstBudgetExceeded);
        }
        result.push(n);
        let mut cursor = n.walk();
        stack.extend(n.named_children(&mut cursor));
    }
    Ok(result)
}

fn all_nodes_in_order(root: Node<'_>, budget: usize) -> Result<Vec<Node<'_>>, InspectError> {
    let mut stack = vec![root];
    let mut result = Vec::new();
    while let Some(n) = stack.pop() {
        if result.len() >= budget {
            return Err(InspectError::AstBudgetExceeded);
        }
        result.push(n);
        let mut cursor = n.walk();
        let children: Vec<_> = n.children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    Ok(result)
}

fn function_name(node: Node<'_>, source: &str) -> Option<String> {
    let mut n = node.child_by_field_name("declarator")?;
    for _ in 0..12 {
        if n.kind() == "identifier" {
            let ident = text(n, source);
            return (!ident.is_empty()).then(|| ident.to_owned());
        }
        n = n.child_by_field_name("declarator")?;
    }
    None
}

fn comparable(n: Node<'_>, call: &str, source: &str) -> bool {
    let expression: String = text(n, source)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    [
        format!("({call}!=HAL_OK)"),
        format!("(HAL_OK!={call})"),
        format!("({call}==HAL_OK)"),
        format!("(HAL_OK=={call})"),
    ]
    .contains(&expression)
}

fn guarded(call: Node<'_>, source: &str) -> bool {
    let mut parent = call.parent();
    while let Some(n) = parent {
        if n.kind() == "if_statement" {
            let compact: String = text(call, source)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            return n
                .child_by_field_name("condition")
                .is_some_and(|c| comparable(c, &compact, source));
        }
        if [
            "expression_statement",
            "declaration",
            "compound_statement",
            "return_statement",
        ]
        .contains(&n.kind())
        {
            break;
        }
        parent = n.parent();
    }
    let Some(init) = call.parent().filter(|n| n.kind() == "init_declarator") else {
        return false;
    };
    let Some(name) = init
        .child_by_field_name("declarator")
        .filter(|n| n.kind() == "identifier")
    else {
        return false;
    };
    let Some(decl) = init
        .parent()
        .filter(|n| n.kind() == "declaration" && n.named_child_count() == 2)
    else {
        return false;
    };
    let Some(guard) = decl
        .next_named_sibling()
        .filter(|n| n.kind() == "if_statement")
    else {
        return false;
    };
    guard
        .child_by_field_name("condition")
        .is_some_and(|c| comparable(c, text(name, source), source))
}

fn header_guard(node: Node<'_>, source: &str) -> bool {
    if node.kind() != "preproc_ifdef"
        || node.parent().is_none_or(|p| p.kind() != "translation_unit")
        || node.child_by_field_name("alternative").is_some()
        || node.child(0).is_none_or(|n| text(n, source) != "#ifndef")
    {
        return false;
    }
    let Some(name) = node.child_by_field_name("name") else {
        return false;
    };
    let mut cursor = node.walk();
    let first = node
        .named_children(&mut cursor)
        .find(|n| n.id() != name.id() && n.kind() != "comment");
    first.is_some_and(|n| {
        n.kind() == "preproc_def"
            && n.child_by_field_name("value").is_none()
            && n.child_by_field_name("name")
                .is_some_and(|defined| text(defined, source) == text(name, source))
    })
}

fn file_scope(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(n) = parent {
        if !n.kind().starts_with("preproc_") {
            return n.kind() == "translation_unit";
        }
        parent = n.parent();
    }
    false
}

fn parse_with_timeout(source: &[u8], timeout: Duration) -> Result<tree_sitter::Tree, InspectError> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_c::LANGUAGE.into())
        .map_err(|_| InspectError::ParserUnavailable)?;
    let start = Instant::now();
    let mut budget = |_: &tree_sitter::ParseState| {
        if start.elapsed() > timeout {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    parser
        .parse_with_options(
            &mut |offset, _| source.get(offset..).unwrap_or(&[]),
            None,
            Some(ParseOptions::new().progress_callback(&mut budget)),
        )
        .ok_or(InspectError::ParseTimedOut)
}

/// Evaluates structural course rules and safe insertion lines on a C source snapshot.
///
/// # Errors
///
/// Returns [`InspectError`] when the input violates size/character limits, the parser is
/// unavailable, parsing exceeds 150 ms, or the AST exceeds 20,000 named nodes.
pub fn inspect(request: &Request) -> Result<Report, InspectError> {
    if request.source.len() > 96_000
        || request.source.encode_utf16().count() > 32_000
        || request.source.contains('\0')
        || request.rules.len() > 32
        || request.rules.iter().any(|r| {
            !valid_name(&r.function) || !valid_name(&r.callee) || r.id.is_empty() || r.id.len() > 80
        })
    {
        return Err(InspectError::RequestLimitExceeded);
    }
    let source = request.source.as_bytes();
    let tree = parse_with_timeout(source, Duration::from_millis(150))?;
    let all = named_nodes(tree.root_node(), TUTOR_NODE_BUDGET)?;
    // tree-sitter accepts top-level expression statements for macro-heavy C. They
    // cannot be offered as executable teaching statements outside a function.
    let invalid = |n: &&Node<'_>| {
        n.is_error() || n.is_missing() || (n.kind() == "expression_statement" && file_scope(**n))
    };
    let error_lines: Vec<_> = all
        .iter()
        .filter(invalid)
        .take(16)
        .map(|n| n.start_position().row + 1)
        .collect();
    let syntax = if tree.root_node().has_error() || !error_lines.is_empty() {
        "incomplete"
    } else {
        "valid"
    };
    let macros = all.iter().any(|n| {
        matches!(
            n.kind(),
            "preproc_def" | "preproc_function_def" | "preproc_if" | "preproc_ifdef"
        )
    });
    let mut offset = 0;
    let mut continued = false;
    let insertion_lines = request
        .source
        .split('\n')
        .enumerate()
        .filter_map(|(row, line)| {
            let position = offset;
            offset += line.len() + 1;
            let continuation = continued;
            continued = line.strip_suffix('\r').unwrap_or(line).ends_with('\\');
            if continuation || !line.trim().is_empty() {
                return None;
            }
            let protected = all.iter().any(|n| {
                n.start_byte() <= position
                    && position < n.end_byte()
                    && (n.kind() == "comment"
                        || n.kind().contains("string_literal")
                        || (n.kind().starts_with("preproc_") && !header_guard(*n, &request.source)))
            });
            (!protected).then_some(row + 1)
        })
        .take(128)
        .collect();
    let mut findings = Vec::new();
    for rule in &request.rules {
        let functions: Vec<_> = all
            .iter()
            .filter(|n| {
                n.kind() == "function_definition"
                    && function_name(**n, &request.source).as_deref() == Some(&rule.function)
            })
            .collect();
        let mut finding = Finding {
            id: rule.id.clone(),
            verdict: Verdict::Unknown,
            line: None,
            note: "作用域不唯一或依赖预处理".into(),
        };
        let [function_node] = functions.as_slice() else {
            findings.push(finding);
            continue;
        };
        if syntax != "valid" || macros {
            findings.push(finding);
            continue;
        }
        let body = named_nodes(**function_node, TUTOR_NODE_BUDGET)?;
        if body
            .iter()
            .filter(|n| n.kind() == "function_definition")
            .count()
            != 1
        {
            finding.note = "嵌套函数需要独立作用域检查".into();
            findings.push(finding);
            continue;
        }
        let calls: Vec<_> = body
            .iter()
            .filter(|n| {
                n.kind() == "call_expression"
                    && n.child_by_field_name("function").is_some_and(|f| {
                        f.kind() == "identifier" && text(f, &request.source) == rule.callee
                    })
            })
            .collect();
        finding.line = calls.first().map(|n| n.start_position().row + 1);
        let indirect = body.iter().any(|n| {
            n.kind() == "call_expression"
                && n.child_by_field_name("function")
                    .is_some_and(|f| f.kind() != "identifier")
        });
        // Syntactic occurrence only: it is not proof of runtime reachability or linked symbol identity.
        finding.verdict = match rule.kind {
            Kind::Calls if !calls.is_empty() => Verdict::Verified,
            Kind::Calls if indirect => Verdict::Unknown,
            Kind::Calls => Verdict::NeedsWork,
            Kind::NoCallIn if !calls.is_empty() => Verdict::NeedsWork,
            Kind::NoCallIn if indirect => Verdict::Unknown,
            Kind::NoCallIn => Verdict::Verified,
            Kind::ChecksReturn if calls.is_empty() => Verdict::Unknown,
            Kind::ChecksReturn if calls.iter().all(|n| guarded(**n, &request.source)) => {
                Verdict::Verified
            }
            Kind::ChecksReturn
                if calls.iter().any(|n| {
                    n.parent()
                        .is_some_and(|p| p.kind() == "expression_statement")
                }) =>
            {
                Verdict::NeedsWork
            }
            Kind::ChecksReturn => Verdict::Unknown,
        };
        finding.note = match finding.verdict {
            Verdict::Verified => "符合此项语法结构规则（不代表编译或运行）",
            Verdict::NeedsWork => "未满足此项直接调用规则",
            Verdict::Unknown => "需要更多作用域或数据流信息",
        }
        .into();
        findings.push(finding);
    }
    Ok(Report {
        schema: 1,
        source_digest: format!("{:x}", Sha256::digest(source)),
        syntax,
        error_lines,
        insertion_lines,
        findings,
        pure: if request.extract_pure && syntax == "valid" {
            pure_unit(&all, &request.source)
        } else {
            None
        },
    })
}

/// Analyzes a C source buffer with `tree-sitter` and returns its function inventory and syntax health.
///
/// Inputs larger than [`MAX_INSPECT_SOURCE_BYTES`], containing NUL bytes, or exceeding parse
/// time/node budgets return [`SourceSyntaxStatus::BudgetExceeded`] without panicking.
pub fn inspect_c_source(source: &str) -> SourceStructureSummary {
    let bytes = source.as_bytes();
    let source_digest = format!("{:x}", Sha256::digest(bytes));
    let byte_len = bytes.len();
    let line_count = if source.is_empty() {
        0
    } else {
        source.lines().count()
    };

    let budget_exceeded = || SourceStructureSummary {
        source_digest: source_digest.clone(),
        byte_len,
        line_count,
        status: SourceSyntaxStatus::BudgetExceeded,
        has_syntax_errors: false,
        error_lines: Vec::new(),
        functions: Vec::new(),
        function_spans: Vec::new(),
        include_count: 0,
    };

    if byte_len > MAX_INSPECT_SOURCE_BYTES || source.contains('\0') {
        return budget_exceeded();
    }

    let Ok(tree) = parse_with_timeout(bytes, Duration::from_millis(500)) else {
        return budget_exceeded();
    };
    let root = tree.root_node();
    let Ok(nodes) = all_nodes_in_order(root, SUMMARY_NODE_BUDGET) else {
        return budget_exceeded();
    };

    let mut error_lines = Vec::new();
    let mut functions = Vec::new();
    let mut function_spans = Vec::new();
    let mut include_count = 0usize;

    for node in &nodes {
        if node.is_error()
            || node.is_missing()
            || (node.kind() == "expression_statement" && file_scope(*node))
        {
            error_lines.push(node.start_position().row + 1);
        }
        if node.kind() == "preproc_include" {
            include_count += 1;
        } else if node.kind() == "function_definition"
            && let Some(name) = function_name(*node, source)
        {
            let start_line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;
            functions.push(name.clone());
            function_spans.push(FunctionSpan {
                name,
                start_line,
                end_line: end_line.max(start_line),
            });
        }
    }

    if root.has_error() && error_lines.is_empty() {
        error_lines.push(root.end_position().row + 1);
    }
    error_lines.sort_unstable();
    error_lines.dedup();
    error_lines.truncate(MAX_SUMMARY_ERROR_LINES);

    let has_syntax_errors = root.has_error() || !error_lines.is_empty();
    let status = if has_syntax_errors {
        SourceSyntaxStatus::SyntaxError
    } else {
        SourceSyntaxStatus::Valid
    };

    SourceStructureSummary {
        source_digest,
        byte_len,
        line_count,
        status,
        has_syntax_errors,
        error_lines,
        functions,
        function_spans,
        include_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(source: &str, kind: Kind) -> Report {
        inspect(&Request {
            source: source.into(),
            extract_pure: false,
            rules: vec![Rule {
                id: "r".into(),
                kind,
                function: "main".into(),
                callee: "receive".into(),
            }],
        })
        .unwrap()
    }

    #[test]
    fn direct_calls_ignore_comments_strings_and_other_functions() {
        assert_eq!(
            result("void main(){ receive(); }", Kind::Calls).findings[0].verdict,
            Verdict::Verified
        );
        assert_eq!(
            result(
                "void other(){receive();} void main(){/*receive();*/char*s=\"receive()\";}",
                Kind::Calls
            )
            .findings[0]
                .verdict,
            Verdict::NeedsWork
        );
    }

    #[test]
    fn incomplete_and_preprocessor_are_unknown() {
        assert_eq!(
            result("void main(){receive(", Kind::Calls).syntax,
            "incomplete"
        );
        assert_eq!(
            result(
                "#define receive() 0\nvoid main(){ receive(); }",
                Kind::Calls
            )
            .findings[0]
                .verdict,
            Verdict::Unknown
        );
    }

    #[test]
    fn guards_and_equivalent_operand_order() {
        for code in [
            "void main(){if(receive()!=HAL_OK){return;}}",
            "void main(){if(HAL_OK==receive()){return;}}",
            "void main(){int rc=receive();if(rc!=HAL_OK){return;}}",
        ] {
            assert_eq!(
                result(code, Kind::ChecksReturn).findings[0].verdict,
                Verdict::Verified,
                "{code}"
            );
        }
        assert_eq!(
            result("void main(){receive();}", Kind::ChecksReturn).findings[0].verdict,
            Verdict::NeedsWork
        );
        assert_eq!(
            result(
                "void main(){int rc=receive();rc=0;if(rc==HAL_OK){return;}}",
                Kind::ChecksReturn
            )
            .findings[0]
                .verdict,
            Verdict::Unknown
        );
    }

    #[test]
    fn restricted_scope_and_indirection() {
        assert_eq!(
            result("void main(){void nested(){receive();}}", Kind::Calls).findings[0].verdict,
            Verdict::Unknown
        );
        assert_eq!(
            result("void main(){(*fn)();}", Kind::NoCallIn).findings[0].verdict,
            Verdict::Unknown
        );
        assert_eq!(
            result("void other(){receive();} void main(){}", Kind::NoCallIn).findings[0].verdict,
            Verdict::Verified
        );
    }

    #[test]
    fn executable_statement_outside_function_is_not_a_valid_teaching_snapshot() {
        let outside = result(
            "int main(void) {}\nBoard_DebugUartInit(BOARD_DEBUG_BAUD);\n",
            Kind::Calls,
        );
        assert_eq!(outside.syntax, "incomplete");
        assert_eq!(outside.error_lines, vec![2]);
        assert_eq!(
            result(
                "int main(void) { Board_DebugUartInit(BOARD_DEBUG_BAUD); }",
                Kind::Calls
            )
            .syntax,
            "valid"
        );
    }

    #[test]
    fn insertion_sites_exclude_comments_and_directives() {
        let source = "/* comment\n\n*/\nint main(){\n\n}\n";
        assert_eq!(result(source, Kind::Calls).insertion_lines, vec![5, 7]);
    }

    #[test]
    fn header_guard_body_allows_insertion_but_not_nested_conditions_or_directives() {
        let source =
            "#ifndef BOARD_H\n#define BOARD_H\n\n/* note\n\n*/\n#if DEBUG\n\n#endif\n\n#endif\n";
        assert_eq!(result(source, Kind::Calls).insertion_lines, vec![3, 10, 12]);
        for source in [
            "#ifdef BOARD_H\n#define BOARD_H\n\n#endif",
            "#ifndef A\n#define B\n\n#endif",
            "#ifndef A\n#define A\n\n#else\n\n#endif",
        ] {
            assert!(
                result(source, Kind::Calls).insertion_lines.is_empty(),
                "{source}"
            );
        }
        let continuation = "#ifndef H\n#define H\n#define VALUE \\\n\n\n#endif";
        assert!(
            !result(continuation, Kind::Calls)
                .insertion_lines
                .contains(&4)
        );
        assert_eq!(
            result("#ifndef H\n#define H\nrun();\n#endif", Kind::Calls).syntax,
            "incomplete"
        );
        assert_eq!(
            result("#ifndef H\n#define H\nvoid run(void);\n#endif", Kind::Calls).syntax,
            "valid"
        );
    }

    #[test]
    fn pure_algorithms_exclude_host_capabilities_and_conditional_sources() {
        let extract = |s: &str| {
            inspect(&Request {
                source: s.into(),
                rules: vec![],
                extract_pure: true,
            })
            .unwrap()
            .pure
        };
        let good = "#include \"sht30.h\"\n#define SHT30_CRC_INIT 0xFFu\nuint8_t sht30_crc8(const uint8_t *p,uint8_t n){return SHT30_CRC_INIT;}";
        let unit = extract(good).unwrap();
        assert_eq!(unit.functions, vec!["sht30_crc8"]);
        assert!(!unit.source.contains("include"));
        for code in [
            "uint8_t sht30_crc8(){return system(0);}",
            "#if 0\nuint8_t sht30_crc8(){return 0;}\n#endif",
            "#define BAD 1\nuint8_t sht30_crc8(){return 0;}",
            "uint8_t sht30_crc8(){__asm__(\"nop\");return 0;}",
            "uint8_t sht30_crc8(){return 0;} uint8_t sht30_crc8(){return 1;}",
        ] {
            assert!(extract(code).is_none(), "{code}");
        }
    }

    #[test]
    fn budget_and_unicode() {
        let err = inspect(&Request {
            source: " ".repeat(32001),
            rules: vec![],
            extract_pure: false,
        })
        .unwrap_err();
        assert_eq!(err, InspectError::RequestLimitExceeded);
        assert_eq!(err.to_string(), "检查请求超过限制");

        let r = result("// 汉字😀\nvoid main(){receive();}", Kind::Calls);
        assert_eq!(r.findings[0].line, Some(2));
    }

    #[test]
    fn inspect_c_source_extracts_ordered_functions_and_clean_status() {
        let source = concat!(
            "#include <stdint.h>\n",
            "#include \"board.h\"\n",
            "static const char *driver_name(void) {\n",
            "    return \"oled\";\n",
            "}\n",
            "int main(void) {\n",
            "    return driver_name() != 0;\n",
            "}\n",
        );
        let summary = inspect_c_source(source);
        assert_eq!(summary.status, SourceSyntaxStatus::Valid);
        assert!(!summary.has_syntax_errors);
        assert!(summary.error_lines.is_empty());
        assert_eq!(summary.include_count, 2);
        assert_eq!(summary.functions, vec!["driver_name", "main"]);
        assert_eq!(summary.function_spans.len(), 2);
        assert_eq!(summary.function_spans[0].start_line, 3);
        assert_eq!(summary.function_spans[0].end_line, 5);
        assert_eq!(summary.function_spans[1].start_line, 6);
        assert_eq!(summary.function_spans[1].end_line, 8);
    }

    #[test]
    fn inspect_c_source_detects_missing_tokens_and_syntax_errors() {
        let broken = "int ok(void) { return 1; }\nvoid broken(void) {\n    int x = 42\n}\n";
        let summary = inspect_c_source(broken);
        assert_eq!(summary.status, SourceSyntaxStatus::SyntaxError);
        assert!(summary.has_syntax_errors);
        assert!(!summary.error_lines.is_empty());
        assert!(summary.functions.contains(&"ok".to_owned()));
    }

    #[test]
    fn inspect_c_source_respects_size_and_nul_budgets_without_panicking() {
        let nul_summary = inspect_c_source("int main(void) {\0 return 0; }");
        assert_eq!(nul_summary.status, SourceSyntaxStatus::BudgetExceeded);
        assert!(!nul_summary.has_syntax_errors);

        let oversized = " ".repeat(MAX_INSPECT_SOURCE_BYTES + 1);
        let oversized_summary = inspect_c_source(&oversized);
        assert_eq!(oversized_summary.status, SourceSyntaxStatus::BudgetExceeded);
    }
}
