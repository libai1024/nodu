// SPDX-License-Identifier: MIT
//! Type layouts recovered from DWARF: a flat table indexed by [`TypeId`].

use std::fmt::Write as _;

/// Index into a [`TypeTable`].
pub type TypeId = usize;

/// `void`; always present at index 0.
pub const VOID: TypeId = 0;

const MAX_DEPTH: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Signed,
    Unsigned,
    Bool,
    Float,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Qualifier {
    Const,
    Volatile,
    Restrict,
    Atomic,
}

impl Qualifier {
    fn word(self) -> &'static str {
        match self {
            Self::Const => "const",
            Self::Volatile => "volatile",
            Self::Restrict => "restrict",
            Self::Atomic => "_Atomic",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Aggregate {
    Struct,
    Union,
}

impl Aggregate {
    fn word(self) -> &'static str {
        match self {
            Self::Struct => "struct",
            Self::Union => "union",
        }
    }
}

/// Bit-field placement relative to [`Member::offset`]: `offset` counts bits
/// from the least significant bit of that byte (little-endian numbering).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitField {
    pub offset: u32,
    pub size: u32,
}

impl BitField {
    /// Bytes that hold the field, starting at the member's byte offset.
    #[must_use]
    pub fn window(&self) -> u32 {
        self.offset.saturating_add(self.size).div_ceil(8)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// `None` for anonymous struct or union members; their fields are reachable from the parent.
    pub name: Option<String>,
    pub ty: TypeId,
    /// Byte offset from the start of the enclosing aggregate.
    pub offset: u64,
    pub bits: Option<BitField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Void,
    Base {
        name: String,
        encoding: Encoding,
        size: u32,
    },
    Typedef {
        name: String,
        target: TypeId,
    },
    Qualified {
        qualifier: Qualifier,
        target: TypeId,
    },
    Pointer {
        target: TypeId,
        size: u32,
    },
    Enum {
        name: Option<String>,
        size: u32,
        signed: bool,
        values: Vec<(String, i64)>,
    },
    /// One dimension; `int a[3][4]` is an array of 3 arrays of 4.
    Array {
        element: TypeId,
        count: Option<u64>,
    },
    Aggregate {
        kind: Aggregate,
        name: Option<String>,
        size: u32,
        members: Vec<Member>,
    },
    Function {
        result: TypeId,
    },
    /// A declaration without a definition anywhere in the program.
    Opaque {
        name: Option<String>,
        kind: Option<Aggregate>,
    },
}

/// All types of one program. Build with [`TypeTable::add`]; ids are stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeTable {
    types: Vec<Type>,
}

impl Default for TypeTable {
    fn default() -> Self {
        Self {
            types: vec![Type::Void],
        }
    }
}

impl TypeTable {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, ty: Type) -> TypeId {
        self.types.push(ty);
        self.types.len() - 1
    }

    pub(crate) fn set(&mut self, id: TypeId, ty: Type) {
        self.types[id] = ty;
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.types.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.types.len() <= 1
    }

    #[must_use]
    pub fn get(&self, id: TypeId) -> &Type {
        self.types.get(id).unwrap_or(&Type::Void)
    }

    /// Strip typedefs and qualifiers.
    #[must_use]
    pub fn resolve(&self, mut id: TypeId) -> TypeId {
        for _ in 0..MAX_DEPTH {
            match self.get(id) {
                Type::Typedef { target, .. } | Type::Qualified { target, .. } => id = *target,
                _ => return id,
            }
        }
        VOID
    }

    #[must_use]
    pub fn resolved(&self, id: TypeId) -> &Type {
        self.get(self.resolve(id))
    }

    /// Size in bytes; `None` for `void`, functions, incomplete types and unbounded arrays.
    #[must_use]
    pub fn size_of(&self, id: TypeId) -> Option<u64> {
        self.size_inner(id, 0)
    }

    fn size_inner(&self, id: TypeId, depth: usize) -> Option<u64> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.get(id) {
            Type::Base { size, .. }
            | Type::Pointer { size, .. }
            | Type::Enum { size, .. }
            | Type::Aggregate { size, .. } => Some(u64::from(*size)),
            Type::Typedef { target, .. } | Type::Qualified { target, .. } => {
                self.size_inner(*target, depth + 1)
            }
            Type::Array { element, count } => {
                count.and_then(|n| self.size_inner(*element, depth + 1)?.checked_mul(n))
            }
            Type::Void | Type::Function { .. } | Type::Opaque { .. } => None,
        }
    }

    /// C-like spelling, for example `uint8_t[16]`, `struct scale *`, `const char *`.
    #[must_use]
    pub fn name(&self, id: TypeId) -> String {
        self.name_inner(id, 0)
    }

    fn name_inner(&self, id: TypeId, depth: usize) -> String {
        if depth > MAX_DEPTH {
            return "…".into();
        }
        let next = depth + 1;
        match self.get(id) {
            Type::Void => "void".into(),
            Type::Base { name, .. } | Type::Typedef { name, .. } => name.clone(),
            Type::Qualified { qualifier, target } => {
                let inner = self.name_inner(*target, next);
                match self.get(*target) {
                    Type::Pointer { .. } => format!("{inner} {}", qualifier.word()),
                    Type::Array { .. } if inner.starts_with(qualifier.word()) => inner,
                    _ => format!("{} {inner}", qualifier.word()),
                }
            }
            Type::Pointer { target, .. } => {
                if let Type::Function { result } = self.get(*target) {
                    format!("{} (*)()", self.name_inner(*result, next))
                } else {
                    let inner = self.name_inner(*target, next);
                    if inner.ends_with('*') {
                        format!("{inner}*")
                    } else {
                        format!("{inner} *")
                    }
                }
            }
            Type::Enum { name, .. } => format!("enum {}", name.as_deref().unwrap_or("{…}")),
            Type::Array { .. } => {
                let mut dims = String::new();
                let mut current = id;
                let mut guard = 0;
                while let Type::Array { element, count } = self.get(current) {
                    match count {
                        Some(n) => {
                            let _ = write!(dims, "[{n}]");
                        }
                        None => dims.push_str("[]"),
                    }
                    current = *element;
                    guard += 1;
                    if guard > MAX_DEPTH {
                        break;
                    }
                }
                format!("{}{dims}", self.name_inner(current, next))
            }
            Type::Aggregate { kind, name, .. } => {
                format!("{} {}", kind.word(), name.as_deref().unwrap_or("{…}"))
            }
            Type::Function { result } => format!("{} ()", self.name_inner(*result, next)),
            Type::Opaque { name, kind } => {
                let word = kind.map_or("struct", Aggregate::word);
                format!("{word} {}", name.as_deref().unwrap_or("{…}"))
            }
        }
    }

    /// Find a member by name, looking through anonymous struct and union members.
    /// The returned member's `offset` is relative to the start of `id`.
    #[must_use]
    pub fn find_member(&self, id: TypeId, name: &str) -> Option<Member> {
        self.find_member_inner(id, name, 0)
    }

    fn find_member_inner(&self, id: TypeId, name: &str, depth: usize) -> Option<Member> {
        if depth > MAX_DEPTH {
            return None;
        }
        let Type::Aggregate { members, .. } = self.resolved(id) else {
            return None;
        };
        for member in members {
            match &member.name {
                Some(own) if own == name => return Some(member.clone()),
                None => {
                    if let Some(inner) = self.find_member_inner(member.ty, name, depth + 1) {
                        return Some(Member {
                            offset: member.offset + inner.offset,
                            ..inner
                        });
                    }
                }
                Some(_) => {}
            }
        }
        None
    }

    /// Member names reachable with `.name` (anonymous members flattened), for diagnostics.
    #[must_use]
    pub fn member_names(&self, id: TypeId) -> Vec<String> {
        let mut names = Vec::new();
        self.collect_names(id, &mut names, 0);
        names
    }

    fn collect_names(&self, id: TypeId, names: &mut Vec<String>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        if let Type::Aggregate { members, .. } = self.resolved(id) {
            for member in members {
                match &member.name {
                    Some(name) => names.push(name.clone()),
                    None => self.collect_names(member.ty, names, depth + 1),
                }
            }
        }
    }

    /// True for `char`, `signed char` and `unsigned char` written directly (not via a
    /// typedef such as `uint8_t`): such arrays also get a `text` rendering.
    #[must_use]
    pub fn is_text_char(&self, mut id: TypeId) -> bool {
        for _ in 0..MAX_DEPTH {
            match self.get(id) {
                Type::Qualified { target, .. } => id = *target,
                Type::Base { name, size: 1, .. } => {
                    return matches!(name.as_str(), "char" | "signed char" | "unsigned char");
                }
                _ => return false,
            }
        }
        false
    }
}
