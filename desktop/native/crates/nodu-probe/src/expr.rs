// SPDX-License-Identifier: MIT
//! Watch expressions (contracts §1): `symbol`, `file.c::symbol`, `func::symbol`,
//! `.member`, `[index]`, `->member`. At most one pointer dereference.

use std::fmt;
use std::str::FromStr;

use crate::error::{ProbeError, Result, code};
use crate::memory::MemoryMap;
use crate::program::Program;
use crate::types::{BitField, Type, TypeId, TypeTable};

/// Largest value one expression may read.
pub const MAX_VALUE_BYTES: u64 = 4096;

/// Size of the 32-bit target address space: no address or offset may reach it.
pub const ADDRESS_SPACE: u64 = 1 << 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Member(String),
    Index(u64),
    Arrow(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expression {
    pub file: Option<String>,
    pub function: Option<String>,
    pub symbol: String,
    pub steps: Vec<Step>,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn valid_ident(text: &str) -> bool {
    text.chars().next().is_some_and(is_ident_start) && text.chars().all(is_ident)
}

fn bad(text: &str, why: &str) -> ProbeError {
    ProbeError::expression(format!("表达式 {text} 无效：{why}"))
}

fn parse_index(text: &str) -> Option<u64> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None if !text.is_empty() && text.chars().all(|c| c.is_ascii_digit()) => text.parse().ok(),
        None => None,
    }
}

impl FromStr for Expression {
    type Err = ProbeError;

    fn from_str(input: &str) -> Result<Self> {
        let text = input.trim();
        if text.is_empty() {
            return Err(ProbeError::expression("表达式为空。"));
        }
        if text.len() > 512 || text.chars().any(char::is_control) {
            return Err(bad(text, "过长或含有控制字符"));
        }
        let (scope, rest) = match text.rfind("::") {
            Some(at) => (Some(&text[..at]), &text[at + 2..]),
            None => (None, text),
        };
        let (mut file, mut function) = (None, None);
        if let Some(scope) = scope {
            let parts: Vec<&str> = scope.split("::").collect();
            match parts.as_slice() {
                [one] if valid_ident(one.trim()) && !one.contains('.') => {
                    function = Some(one.trim().to_string());
                }
                [one] => file = Some(one.trim().to_string()),
                [f, g] if valid_ident(g.trim()) => {
                    file = Some(f.trim().to_string());
                    function = Some(g.trim().to_string());
                }
                _ => {
                    return Err(bad(
                        text,
                        "作用域只能写成 file.c::name 或 file.c::函数::name",
                    ));
                }
            }
            if file.as_deref().is_some_and(str::is_empty) {
                return Err(bad(text, "缺少文件名"));
            }
        }
        let rest = rest.trim_start();
        let symbol_len = rest.find(|c: char| !is_ident(c)).unwrap_or(rest.len());
        let symbol = &rest[..symbol_len];
        if !valid_ident(symbol) {
            return Err(bad(text, "应以变量名开头"));
        }
        let mut steps = Vec::new();
        let mut tail = rest[symbol_len..].trim_start();
        while !tail.is_empty() {
            let (step, next) = if let Some(after) = tail.strip_prefix("->") {
                let after = after.trim_start();
                let len = after.find(|c: char| !is_ident(c)).unwrap_or(after.len());
                if !valid_ident(&after[..len]) {
                    return Err(bad(text, "-> 后应为成员名"));
                }
                (Step::Arrow(after[..len].to_string()), &after[len..])
            } else if let Some(after) = tail.strip_prefix('.') {
                let after = after.trim_start();
                let len = after.find(|c: char| !is_ident(c)).unwrap_or(after.len());
                if !valid_ident(&after[..len]) {
                    return Err(bad(text, ". 后应为成员名"));
                }
                (Step::Member(after[..len].to_string()), &after[len..])
            } else if let Some(after) = tail.strip_prefix('[') {
                let Some(close) = after.find(']') else {
                    return Err(bad(text, "缺少 ]"));
                };
                let Some(index) = parse_index(&after[..close]) else {
                    return Err(bad(text, "下标只能是非负整数常量"));
                };
                (Step::Index(index), &after[close + 1..])
            } else {
                return Err(bad(
                    text,
                    "只支持 .成员、[下标] 与 ->成员，不支持运算与函数调用",
                ));
            };
            steps.push(step);
            tail = next.trim_start();
        }
        Ok(Self {
            file,
            function,
            symbol: symbol.to_string(),
            steps,
        })
    }
}

impl fmt::Display for Expression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{file}::")?;
        }
        if let Some(function) = &self.function {
            write!(f, "{function}::")?;
        }
        f.write_str(&self.symbol)?;
        for step in &self.steps {
            match step {
                Step::Member(name) => write!(f, ".{name}")?,
                Step::Index(index) => write!(f, "[{index}]")?,
                Step::Arrow(name) => write!(f, "->{name}")?,
            }
        }
        Ok(())
    }
}

/// A resolved read: `size` bytes at `address`, decoded as `ty` (a bit-field when `bits` is set).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub address: u32,
    pub size: u32,
    pub ty: TypeId,
    pub bits: Option<BitField>,
}

/// Where an expression lives: directly, or behind one pointer whose value must be read first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Direct(Target),
    Indirect {
        pointer: u32,
        offset: u64,
        size: u32,
        ty: TypeId,
        bits: Option<BitField>,
    },
}

impl Plan {
    /// Address of the pointer to read before [`Plan::resolve`], for indirect plans.
    #[must_use]
    pub fn pointer(&self) -> Option<u32> {
        match self {
            Self::Direct(_) => None,
            Self::Indirect { pointer, .. } => Some(*pointer),
        }
    }

    /// The final target. Indirect plans need the pointer value, and the
    /// target must lie in `memory.ram` (contracts §1).
    ///
    /// # Errors
    ///
    /// Returns [`code::BAD_EXPRESSION`] if `pointer_value` is missing for an indirect plan,
    /// or [`code::NOT_IN_RAM`] if `pointer_value` is null, wraps 32-bit space, or points
    /// outside `memory.ram`.
    pub fn resolve(&self, pointer_value: Option<u32>, memory: &MemoryMap) -> Result<Target> {
        match *self {
            Self::Direct(target) => Ok(target),
            Self::Indirect {
                offset,
                size,
                ty,
                bits,
                ..
            } => {
                let Some(value) = pointer_value else {
                    return Err(ProbeError::expression("缺少指针的值。"));
                };
                if value == 0 {
                    return Err(ProbeError::new(
                        code::NOT_IN_RAM,
                        "指针为空（NULL），没有可读取的目标。",
                    ));
                }
                let Some(address) = u64::from(value)
                    .checked_add(offset)
                    .filter(|a| *a < ADDRESS_SPACE)
                else {
                    return Err(ProbeError::new(
                        code::NOT_IN_RAM,
                        format!(
                            "指针 0x{value:08x} 加偏移 0x{offset:x} 超出 32 位地址范围，没有读取。"
                        ),
                    ));
                };
                if !memory.in_ram(address, u64::from(size.max(1))) {
                    return Err(ProbeError::new(
                        code::NOT_IN_RAM,
                        format!(
                            "指针 0x{value:08x} 指向的 0x{address:08x} 不在 RAM 内，没有读取。"
                        ),
                    ));
                }
                let address = u32::try_from(address).map_err(|_| {
                    ProbeError::new(code::NOT_IN_RAM, "指针目标超出 32 位地址范围。")
                })?;
                Ok(Target {
                    address,
                    size,
                    ty,
                    bits,
                })
            }
        }
    }
}

struct Cursor {
    address: u64,
    ty: TypeId,
    bits: Option<BitField>,
    pointer: Option<u32>,
}

impl Cursor {
    /// Move by `delta` bytes; the result must stay inside the 32-bit address space.
    fn advance(&mut self, delta: u64, text: &str) -> Result<()> {
        self.address = self
            .address
            .checked_add(delta)
            .filter(|a| *a < ADDRESS_SPACE)
            .ok_or_else(|| bad(text, "地址超出 32 位范围"))?;
        Ok(())
    }
}

/// `index * stride`, refused when it cannot fit in the 32-bit address space.
fn index_offset(index: u64, stride: u64, text: &str) -> Result<u64> {
    index
        .checked_mul(stride)
        .filter(|offset| *offset < ADDRESS_SPACE)
        .ok_or_else(|| bad(text, &format!("下标 {index} 超出 32 位地址范围")))
}

fn element_size(types: &TypeTable, ty: TypeId, text: &str) -> Result<u64> {
    types
        .size_of(ty)
        .filter(|s| *s > 0)
        .ok_or_else(|| bad(text, &format!("{} 的大小未知", types.name(ty))))
}

fn deref(cursor: &mut Cursor, types: &TypeTable, text: &str) -> Result<TypeId> {
    let Type::Pointer { target, size } = types.resolved(cursor.ty).clone() else {
        return Err(bad(text, &format!("{} 不是指针", types.name(cursor.ty))));
    };
    if cursor.pointer.is_some() {
        return Err(bad(text, "最多解引用一层指针"));
    }
    if size != 4 {
        return Err(bad(text, "只支持 32 位指针"));
    }
    cursor.pointer = Some(u32::try_from(cursor.address).map_err(|_| bad(text, "地址越界"))?);
    cursor.address = 0;
    cursor.ty = target;
    Ok(target)
}

fn member(cursor: &mut Cursor, types: &TypeTable, name: &str, text: &str) -> Result<()> {
    match types.resolved(cursor.ty) {
        Type::Aggregate { .. } => {}
        Type::Pointer { .. } => {
            return Err(bad(
                text,
                &format!("{} 是指针，请用 ->{name}", types.name(cursor.ty)),
            ));
        }
        Type::Opaque { .. } => {
            return Err(bad(
                text,
                &format!("{} 没有完整定义", types.name(cursor.ty)),
            ));
        }
        _ => return Err(bad(text, &format!("{} 没有成员", types.name(cursor.ty)))),
    }
    let Some(found) = types.find_member(cursor.ty, name) else {
        let names = types.member_names(cursor.ty);
        return Err(bad(
            text,
            &format!(
                "{} 没有成员 {name}（可用：{}）",
                types.name(cursor.ty),
                names.join("、")
            ),
        ));
    };
    cursor.advance(found.offset, text)?;
    cursor.ty = found.ty;
    cursor.bits = found.bits;
    Ok(())
}

/// Resolve `expression` against the program's static layout.
///
/// # Errors
///
/// Returns [`code::NO_SYMBOL`], [`code::BAD_EXPRESSION`], or [`code::OBSERVE_UNSUPPORTED`]
/// when the resolved target exceeds [`MAX_VALUE_BYTES`].
pub fn plan(program: &Program, expression: &Expression) -> Result<Plan> {
    let plan = plan_unbounded(program, expression)?;
    let size = match plan {
        Plan::Direct(target) => target.size,
        Plan::Indirect { size, .. } => size,
    };
    if u64::from(size) > MAX_VALUE_BYTES {
        return Err(ProbeError::new(
            code::OBSERVE_UNSUPPORTED,
            format!(
                "{expression} 有 {size} 字节，超过单个表达式上限 {MAX_VALUE_BYTES} 字节；请读取其中的成员或元素。"
            ),
        ));
    }
    Ok(plan)
}

/// [`plan`] without the size limit (framebuffers).
///
/// # Errors
///
/// Returns [`code::NO_SYMBOL`] when the base variable is missing, or [`code::BAD_EXPRESSION`]
/// on invalid member/index/dereference steps.
pub fn plan_unbounded(program: &Program, expression: &Expression) -> Result<Plan> {
    let text = expression.to_string();
    let types = &program.types;
    let variable = program.find(
        expression.file.as_deref(),
        expression.function.as_deref(),
        &expression.symbol,
    )?;
    let mut cursor = Cursor {
        address: u64::from(variable.address),
        ty: variable.ty,
        bits: None,
        pointer: None,
    };
    for step in &expression.steps {
        if cursor.bits.is_some() {
            return Err(bad(&text, "位域没有成员或下标"));
        }
        match step {
            Step::Member(name) => member(&mut cursor, types, name, &text)?,
            Step::Arrow(name) => {
                deref(&mut cursor, types, &text)?;
                member(&mut cursor, types, name, &text)?;
            }
            Step::Index(index) => match types.resolved(cursor.ty).clone() {
                Type::Array { element, count } => {
                    if let Some(count) = count
                        && *index >= count
                    {
                        return Err(bad(&text, &format!("下标 {index} 越界（长度 {count}）")));
                    }
                    let stride = element_size(types, element, &text)?;
                    cursor.advance(index_offset(*index, stride, &text)?, &text)?;
                    cursor.ty = element;
                }
                Type::Pointer { .. } => {
                    let target = deref(&mut cursor, types, &text)?;
                    let stride = element_size(types, target, &text)?;
                    cursor.advance(index_offset(*index, stride, &text)?, &text)?;
                }
                _ => return Err(bad(&text, &format!("{} 不能取下标", types.name(cursor.ty)))),
            },
        }
    }
    let size = match cursor.bits {
        Some(bits) if bits.size == 0 || bits.size > 64 || bits.offset > 7 => {
            return Err(bad(&text, &format!("位域宽度 {} 无效", bits.size)));
        }
        Some(bits) => u64::from(bits.window()),
        None => match types.resolved(cursor.ty) {
            Type::Void | Type::Function { .. } | Type::Opaque { .. } => {
                return Err(bad(
                    &text,
                    &format!("{} 的值无法读取", types.name(cursor.ty)),
                ));
            }
            _ => types.size_of(cursor.ty).unwrap_or(0),
        },
    };
    let size = u32::try_from(size).map_err(|_| bad(&text, "变量过大"))?;
    match cursor.pointer {
        None => {
            let address = u32::try_from(cursor.address).map_err(|_| bad(&text, "地址越界"))?;
            Ok(Plan::Direct(Target {
                address,
                size,
                ty: cursor.ty,
                bits: cursor.bits,
            }))
        }
        Some(pointer) => Ok(Plan::Indirect {
            pointer,
            offset: cursor.address,
            size,
            ty: cursor.ty,
            bits: cursor.bits,
        }),
    }
}

/// Parse and plan in one step.
///
/// # Errors
///
/// Propagates expression parsing or [`plan`] errors.
pub fn plan_text(program: &Program, text: &str) -> Result<Plan> {
    plan(program, &text.parse()?)
}
