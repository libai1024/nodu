// SPDX-License-Identifier: MIT
//! DWARF (`.debug_info`) to [`Program`]: static-storage variables and type layouts.

use std::collections::HashMap;

use gimli::{AttributeValue, DwTag, EndianSlice, LittleEndian, Operation, Unit, constants as dw};

use crate::error::{ProbeError, Result, code};
use crate::program::{Program, Variable};
use crate::types::{
    Aggregate, BitField, Encoding, Member, Qualifier, Type, TypeId, TypeTable, VOID,
};

type Slice<'a> = EndianSlice<'a, LittleEndian>;
type Key = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    Value(i64),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tag(DwTag);

impl Default for Tag {
    fn default() -> Self {
        Self(dw::DW_TAG_null)
    }
}

#[derive(Debug, Default)]
struct Die {
    tag: Tag,
    parent: Option<Key>,
    unit: usize,
    name: Option<String>,
    ty: Option<Key>,
    byte_size: Option<u64>,
    member_location: Option<u64>,
    data_bit_offset: Option<u64>,
    bit_offset: Option<u64>,
    bit_size: Option<u64>,
    upper_bound: Option<Bound>,
    lower_bound: Option<i64>,
    count: Option<Bound>,
    const_value: Option<i64>,
    encoding: Option<u8>,
    address: Option<u64>,
    external: bool,
    declaration: bool,
    specification: Option<Key>,
    children: Vec<Key>,
}

fn interesting(tag: DwTag) -> bool {
    matches!(
        tag,
        dw::DW_TAG_compile_unit
            | dw::DW_TAG_base_type
            | dw::DW_TAG_typedef
            | dw::DW_TAG_const_type
            | dw::DW_TAG_volatile_type
            | dw::DW_TAG_restrict_type
            | dw::DW_TAG_atomic_type
            | dw::DW_TAG_pointer_type
            | dw::DW_TAG_reference_type
            | dw::DW_TAG_enumeration_type
            | dw::DW_TAG_enumerator
            | dw::DW_TAG_array_type
            | dw::DW_TAG_subrange_type
            | dw::DW_TAG_structure_type
            | dw::DW_TAG_union_type
            | dw::DW_TAG_class_type
            | dw::DW_TAG_member
            | dw::DW_TAG_variable
            | dw::DW_TAG_subprogram
            | dw::DW_TAG_subroutine_type
            | dw::DW_TAG_unspecified_type
    )
}

/// Sizes from debug information; absurd values saturate and are refused where used.
fn clamp32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn dwarf_error(error: gimli::Error) -> ProbeError {
    ProbeError::new(code::BAD_ELF, format!("调试信息无法解析：{error}"))
}

fn reference(unit: &Unit<Slice<'_>>, value: AttributeValue<Slice<'_>>) -> Option<Key> {
    match value {
        AttributeValue::UnitRef(offset) => offset.to_debug_info_offset(&unit.header).map(|o| o.0),
        AttributeValue::DebugInfoRef(offset) => Some(offset.0),
        _ => None,
    }
}

fn bound(value: &AttributeValue<Slice<'_>>) -> Bound {
    match *value {
        AttributeValue::Sdata(v) => Bound::Value(v),
        AttributeValue::Data1(_)
        | AttributeValue::Data2(_)
        | AttributeValue::Data4(_)
        | AttributeValue::Data8(_)
        | AttributeValue::Udata(_) => value
            .udata_value()
            .and_then(|v| i64::try_from(v).ok())
            .map_or(Bound::Unknown, Bound::Value),
        _ => Bound::Unknown,
    }
}

/// `DW_OP_addr` / `DW_OP_addrx` as the whole location; anything else has no fixed address.
fn static_address(
    dwarf: &gimli::Dwarf<Slice<'_>>,
    unit: &Unit<Slice<'_>>,
    value: AttributeValue<Slice<'_>>,
) -> Option<u64> {
    let expression = value.exprloc_value()?;
    let mut ops = expression.operations(unit.encoding());
    let address = match ops.next().ok()?? {
        Operation::Address { address } => address,
        Operation::AddressIndex { index } => dwarf.address(unit, index).ok()?,
        _ => return None,
    };
    match ops.next() {
        Ok(None) => Some(address),
        _ => None,
    }
}

fn member_location(unit: &Unit<Slice<'_>>, value: &AttributeValue<Slice<'_>>) -> Option<u64> {
    if let Some(v) = value.udata_value() {
        return Some(v);
    }
    let mut ops = value.exprloc_value()?.operations(unit.encoding());
    match ops.next().ok()?? {
        Operation::PlusConstant { value } => Some(value),
        _ => None,
    }
}

fn parse_die(
    dwarf: &gimli::Dwarf<Slice<'_>>,
    unit: &Unit<Slice<'_>>,
    entry: &gimli::DebuggingInformationEntry<Slice<'_>>,
) -> Die {
    let mut die = Die {
        tag: Tag(entry.tag()),
        ..Die::default()
    };
    for attr in entry.attrs() {
        let value = attr.value();
        match attr.name() {
            dw::DW_AT_name => {
                die.name = dwarf
                    .attr_string(unit, value)
                    .ok()
                    .map(|s| s.to_string_lossy().into_owned());
            }
            dw::DW_AT_type => die.ty = reference(unit, value),
            dw::DW_AT_byte_size => die.byte_size = value.udata_value(),
            dw::DW_AT_data_member_location => die.member_location = member_location(unit, &value),
            dw::DW_AT_data_bit_offset => die.data_bit_offset = value.udata_value(),
            dw::DW_AT_bit_offset => die.bit_offset = value.udata_value(),
            dw::DW_AT_bit_size => die.bit_size = value.udata_value(),
            dw::DW_AT_upper_bound => die.upper_bound = Some(bound(&value)),
            dw::DW_AT_lower_bound => die.lower_bound = value.sdata_value(),
            dw::DW_AT_count => die.count = Some(bound(&value)),
            dw::DW_AT_const_value => {
                die.const_value = match value {
                    AttributeValue::Sdata(v) => Some(v),
                    other => other.udata_value().map(u64::cast_signed),
                };
            }
            dw::DW_AT_encoding => {
                if let AttributeValue::Encoding(encoding) = value {
                    die.encoding = Some(encoding.0);
                }
            }
            dw::DW_AT_location => die.address = static_address(dwarf, unit, value),
            dw::DW_AT_external => die.external = matches!(value, AttributeValue::Flag(true)),
            dw::DW_AT_declaration => die.declaration = matches!(value, AttributeValue::Flag(true)),
            dw::DW_AT_specification | dw::DW_AT_abstract_origin => {
                die.specification = reference(unit, value);
            }
            _ => {}
        }
    }
    die
}

struct RawMember {
    name: Option<String>,
    ty: Option<Key>,
    location: u64,
    data_bit_offset: Option<u64>,
    old_bit_offset: Option<u64>,
    bit_size: Option<u64>,
    storage: Option<u64>,
}

struct Builder {
    dies: HashMap<Key, Die>,
    units: Vec<Option<String>>,
    memo: HashMap<Key, TypeId>,
    definitions: HashMap<(Aggregate, String), Key>,
    table: TypeTable,
}

impl Builder {
    fn type_ref(&mut self, key: Option<Key>) -> TypeId {
        key.map_or(VOID, |k| self.type_of(k))
    }

    fn type_of(&mut self, key: Key) -> TypeId {
        if let Some(id) = self.memo.get(&key) {
            return *id;
        }
        let id = self.table.add(Type::Void);
        self.memo.insert(key, id);
        let built = self.build(key);
        self.table.set(id, built);
        id
    }

    fn build(&mut self, key: Key) -> Type {
        let Some(die) = self.dies.get(&key) else {
            return Type::Opaque {
                name: None,
                kind: None,
            };
        };
        let name = die.name.clone();
        let ty = die.ty;
        let size = die.byte_size.map(clamp32);
        match die.tag.0 {
            dw::DW_TAG_base_type => {
                let encoding = match die.encoding.map(gimli::DwAte) {
                    Some(dw::DW_ATE_signed | dw::DW_ATE_signed_char | dw::DW_ATE_signed_fixed) => {
                        Encoding::Signed
                    }
                    Some(
                        dw::DW_ATE_unsigned
                        | dw::DW_ATE_unsigned_char
                        | dw::DW_ATE_UTF
                        | dw::DW_ATE_unsigned_fixed,
                    ) => Encoding::Unsigned,
                    Some(dw::DW_ATE_boolean) => Encoding::Bool,
                    Some(dw::DW_ATE_float) => Encoding::Float,
                    _ => Encoding::Other,
                };
                Type::Base {
                    name: name.unwrap_or_else(|| "?".into()),
                    encoding,
                    size: size.unwrap_or(0),
                }
            }
            dw::DW_TAG_typedef => Type::Typedef {
                name: name.unwrap_or_else(|| "?".into()),
                target: self.type_ref(ty),
            },
            dw::DW_TAG_const_type
            | dw::DW_TAG_volatile_type
            | dw::DW_TAG_restrict_type
            | dw::DW_TAG_atomic_type => {
                let qualifier = match die.tag.0 {
                    dw::DW_TAG_const_type => Qualifier::Const,
                    dw::DW_TAG_volatile_type => Qualifier::Volatile,
                    dw::DW_TAG_restrict_type => Qualifier::Restrict,
                    _ => Qualifier::Atomic,
                };
                Type::Qualified {
                    qualifier,
                    target: self.type_ref(ty),
                }
            }
            dw::DW_TAG_pointer_type | dw::DW_TAG_reference_type => Type::Pointer {
                target: self.type_ref(ty),
                size: size.unwrap_or(4),
            },
            dw::DW_TAG_subroutine_type => Type::Function {
                result: self.type_ref(ty),
            },
            dw::DW_TAG_enumeration_type => self.build_enum(key),
            dw::DW_TAG_array_type => self.build_array(key),
            dw::DW_TAG_structure_type | dw::DW_TAG_class_type | dw::DW_TAG_union_type => {
                self.build_aggregate(key)
            }
            _ => Type::Opaque { name, kind: None },
        }
    }

    fn build_enum(&mut self, key: Key) -> Type {
        let die = &self.dies[&key];
        if die.declaration && die.children.is_empty() {
            return Type::Opaque {
                name: die.name.clone(),
                kind: None,
            };
        }
        let name = die.name.clone();
        let size = clamp32(die.byte_size.unwrap_or(4));
        let values: Vec<(String, i64)> = die
            .children
            .iter()
            .filter_map(|child| self.dies.get(child))
            .filter(|c| c.tag.0 == dw::DW_TAG_enumerator)
            .filter_map(|c| Some((c.name.clone()?, c.const_value?)))
            .collect();
        let underlying = die.ty;
        let signed = match underlying {
            Some(k) => {
                let t = self.type_of(k);
                matches!(
                    self.table.resolved(t),
                    Type::Base {
                        encoding: Encoding::Signed,
                        ..
                    }
                )
            }
            None => values.iter().any(|(_, v)| *v < 0),
        };
        Type::Enum {
            name,
            size,
            signed,
            values,
        }
    }

    fn build_array(&mut self, key: Key) -> Type {
        let die = &self.dies[&key];
        let element_key = die.ty;
        let counts: Vec<Option<u64>> = die
            .children
            .iter()
            .filter_map(|child| self.dies.get(child))
            .filter(|c| c.tag.0 == dw::DW_TAG_subrange_type)
            .map(|c| match (c.count, c.upper_bound) {
                (Some(Bound::Value(n)), _) => Some(u64::try_from(n).unwrap_or(0)),
                (None, Some(Bound::Value(upper))) => {
                    let lower = c.lower_bound.unwrap_or(0);
                    if upper < lower {
                        Some(0)
                    } else {
                        upper
                            .checked_sub(lower)
                            .and_then(|span| span.checked_add(1))
                            .and_then(|n| u64::try_from(n).ok())
                    }
                }
                _ => None,
            })
            .collect();
        let mut element = self.type_ref(element_key);
        if counts.is_empty() {
            return Type::Array {
                element,
                count: None,
            };
        }
        for count in counts.iter().skip(1).rev() {
            element = self.table.add(Type::Array {
                element,
                count: *count,
            });
        }
        Type::Array {
            element,
            count: counts[0],
        }
    }

    fn build_aggregate(&mut self, key: Key) -> Type {
        let die = &self.dies[&key];
        let kind = if die.tag.0 == dw::DW_TAG_union_type {
            Aggregate::Union
        } else {
            Aggregate::Struct
        };
        let name = die.name.clone();
        if die.declaration && die.children.is_empty() {
            if let Some(definition) = name
                .as_ref()
                .and_then(|n| self.definitions.get(&(kind, n.clone())).copied())
            {
                let target = self.type_of(definition);
                return Type::Typedef {
                    name: format!(
                        "{} {}",
                        if kind == Aggregate::Union {
                            "union"
                        } else {
                            "struct"
                        },
                        name.unwrap_or_default()
                    ),
                    target,
                };
            }
            return Type::Opaque {
                name,
                kind: Some(kind),
            };
        }
        let size = clamp32(die.byte_size.unwrap_or(0));
        let raw: Vec<RawMember> = die
            .children
            .iter()
            .filter_map(|child| self.dies.get(child))
            .filter(|c| c.tag.0 == dw::DW_TAG_member)
            .map(|c| RawMember {
                name: c.name.clone(),
                ty: c.ty,
                location: c.member_location.unwrap_or(0),
                data_bit_offset: c.data_bit_offset,
                old_bit_offset: c.bit_offset,
                bit_size: c.bit_size,
                storage: c.byte_size,
            })
            .collect();
        let mut members = Vec::with_capacity(raw.len());
        for m in raw {
            let member_ty = self.type_ref(m.ty);
            let (offset, bits) = match m.bit_size {
                Some(bit_size) => {
                    let absolute = match (m.data_bit_offset, m.old_bit_offset) {
                        (Some(bit), _) => bit,
                        (None, Some(old)) => {
                            let storage = m
                                .storage
                                .or_else(|| self.table.size_of(member_ty))
                                .unwrap_or(4);
                            m.location
                                .saturating_mul(8)
                                .saturating_add(storage.saturating_mul(8))
                                .saturating_sub(old.saturating_add(bit_size))
                        }
                        (None, None) => m.location.saturating_mul(8),
                    };
                    (
                        absolute / 8,
                        Some(BitField {
                            offset: (absolute % 8) as u32,
                            size: clamp32(bit_size),
                        }),
                    )
                }
                None => (m.location, None),
            };
            members.push(Member {
                name: m.name,
                ty: member_ty,
                offset,
                bits,
            });
        }
        Type::Aggregate {
            kind,
            name,
            size,
            members,
        }
    }

    fn scope<'a>(&'a self, die: &'a Die) -> Option<&'a Die> {
        let mut current = die;
        for _ in 0..3 {
            match current.specification.and_then(|k| self.dies.get(&k)) {
                Some(next) => current = next,
                None => break,
            }
        }
        if std::ptr::eq(current, die) {
            None
        } else {
            Some(current)
        }
    }

    fn enclosing_function(&self, die: &Die) -> Option<String> {
        let mut parent = die.parent;
        for _ in 0..64 {
            let p = self.dies.get(&parent?)?;
            if p.tag.0 == dw::DW_TAG_subprogram {
                return p
                    .name
                    .clone()
                    .or_else(|| self.scope(p).and_then(|s| s.name.clone()));
            }
            if p.tag.0 == dw::DW_TAG_compile_unit {
                return None;
            }
            parent = p.parent;
        }
        None
    }
}

/// Read every unit of `.debug_info`. `section` returns the bytes of a named section.
pub(crate) fn load<'a>(section: impl Fn(&str) -> Option<&'a [u8]>) -> Result<Program> {
    let dwarf = gimli::Dwarf::load(
        |id: gimli::SectionId| -> std::result::Result<Slice<'a>, ProbeError> {
            Ok(EndianSlice::new(
                section(id.name()).unwrap_or(&[]),
                LittleEndian,
            ))
        },
    )?;
    let mut dies: HashMap<Key, Die> = HashMap::new();
    let mut units: Vec<Option<String>> = Vec::new();
    let mut headers = dwarf.units();
    while let Some(header) = headers.next().map_err(dwarf_error)? {
        let unit = dwarf.unit(header).map_err(dwarf_error)?;
        let unit_index = units.len();
        units.push(unit.name.map(|n| n.to_string_lossy().into_owned()));
        let mut cursor = unit.entries();
        let mut stack: Vec<Option<Key>> = Vec::new();
        while let Some(entry) = cursor.next_dfs().map_err(dwarf_error)? {
            let depth = usize::try_from(entry.depth()).unwrap_or(0);
            stack.truncate(depth);
            let parent = stack.last().copied().flatten();
            let key = entry
                .offset()
                .to_debug_info_offset(&unit.header)
                .map(|o| o.0);
            let stored = key.filter(|_| interesting(entry.tag()));
            if let Some(k) = stored {
                let mut die = parse_die(&dwarf, &unit, entry);
                die.parent = parent;
                die.unit = unit_index;
                dies.insert(k, die);
                if let Some(p) = parent.and_then(|p| dies.get_mut(&p)) {
                    p.children.push(k);
                }
            }
            stack.push(stored.or(parent));
        }
    }
    let mut definitions = HashMap::new();
    let mut keys: Vec<Key> = dies.keys().copied().collect();
    keys.sort_unstable();
    for key in &keys {
        let die = &dies[key];
        let kind = match die.tag.0 {
            dw::DW_TAG_structure_type | dw::DW_TAG_class_type => Aggregate::Struct,
            dw::DW_TAG_union_type => Aggregate::Union,
            _ => continue,
        };
        if let (false, Some(name)) = (die.declaration, &die.name) {
            definitions.entry((kind, name.clone())).or_insert(*key);
        }
    }
    let mut builder = Builder {
        dies,
        units,
        memo: HashMap::new(),
        definitions,
        table: TypeTable::new(),
    };
    let mut variables = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for key in keys {
        let die = &builder.dies[&key];
        if die.tag.0 != dw::DW_TAG_variable {
            continue;
        }
        let Some(address) = die.address.and_then(|a| u32::try_from(a).ok()) else {
            continue;
        };
        let scope = builder.scope(die);
        let Some(name) = die
            .name
            .clone()
            .or_else(|| scope.and_then(|s| s.name.clone()))
        else {
            continue;
        };
        let ty_key = die.ty.or_else(|| scope.and_then(|s| s.ty));
        let external = die.external || scope.is_some_and(|s| s.external);
        let file = builder.units.get(die.unit).cloned().flatten();
        let function = builder.enclosing_function(die);
        if !seen.insert((name.clone(), address)) {
            continue;
        }
        let ty = builder.type_ref(ty_key);
        variables.push(Variable {
            name,
            address,
            ty,
            file,
            function,
            external,
        });
    }
    variables.sort_by(|a, b| a.address.cmp(&b.address).then_with(|| a.name.cmp(&b.name)));
    Ok(Program::new(builder.table, variables))
}
