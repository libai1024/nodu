// SPDX-License-Identifier: MIT
//! `firmware.elf`: sections, load image, symbol table and DWARF program model.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use object::read::elf::{ElfFile32, FileHeader, ProgramHeader};
use object::{Endianness, Object, ObjectSection, ObjectSymbol, SectionKind, SymbolKind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::{ProbeError, Result, code};
use crate::memory::{Region, covers};
use crate::program::Program;
use crate::types::TypeTable;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub address: u32,
    pub size: u32,
    pub writable: bool,
    /// Initial bytes for sections with file contents; empty for `.bss`-like sections.
    pub data: Vec<u8>,
    pub nobits: bool,
}

/// A `PT_LOAD` segment as programmed into the target: `address` is the load
/// (physical) address, so `.data` initial values appear at their Flash location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub address: u32,
    pub virtual_address: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfSymbol {
    pub name: String,
    pub address: u32,
    pub size: u32,
    pub data: bool,
}

/// One row of `listSymbols`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolInfo {
    pub name: String,
    /// An expression that names this symbol unambiguously (`main.c::s_count`).
    pub expression: String,
    pub address: u32,
    pub size: Option<u64>,
    pub type_name: Option<String>,
    pub file: Option<String>,
    pub section: Option<String>,
}

impl SymbolInfo {
    /// `{name, expression, address, size, type, file, section}` (contracts §3.2 `listSymbols`).
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "expression": self.expression,
            "address": self.address,
            "size": self.size,
            "type": self.type_name,
            "file": self.file,
            "section": self.section,
        })
    }
}

/// A parsed 32-bit little-endian ARM ELF image. Owns all data; cheap to share behind `Arc`.
#[derive(Debug, Clone)]
pub struct Firmware {
    program: Program,
    sections: Vec<Section>,
    segments: Vec<Segment>,
    symbols: Vec<ElfSymbol>,
    sha256: String,
    debug_info: bool,
}

fn bad_elf(message: impl Into<String>) -> ProbeError {
    ProbeError::new(code::BAD_ELF, message)
}

fn word(value: u64, what: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| bad_elf(format!("{what} 超出 32 位地址范围")))
}

impl Firmware {
    /// Read and parse a 32-bit little-endian ARM ELF image from `path`.
    ///
    /// # Errors
    ///
    /// Returns [`code::IO`] if `path` cannot be read, or [`code::BAD_ELF`] if parsing fails.
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)
            .map_err(|e| ProbeError::io(&format!("读取 {}", path.display()), &e))?;
        Self::parse(&bytes)
    }

    /// Parse raw ELF bytes into a [`Firmware`] model.
    ///
    /// # Errors
    ///
    /// Returns [`code::BAD_ELF`] if `bytes` is not a valid 32-bit little-endian ARM ELF or has
    /// compressed/corrupt debug sections.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let elf = ElfFile32::<Endianness>::parse(bytes)
            .map_err(|e| bad_elf(format!("不是 32 位 ELF 固件：{e}")))?;
        let endian = elf.endian();
        if !elf.is_little_endian() || elf.elf_header().e_machine(endian) != object::elf::EM_ARM {
            return Err(bad_elf("固件不是小端 ARM 程序。"));
        }
        let mut sections = Vec::new();
        for section in elf.sections() {
            let object::SectionFlags::Elf { sh_flags, .. } = section.flags() else {
                continue;
            };
            if sh_flags.0 & object::elf::SHF_ALLOC.0 == 0 || section.size() == 0 {
                continue;
            }
            let nobits = section.kind() == SectionKind::UninitializedData;
            let data = if nobits {
                Vec::new()
            } else {
                section.data().map(<[u8]>::to_vec).unwrap_or_default()
            };
            sections.push(Section {
                name: section.name().unwrap_or("").to_string(),
                address: word(section.address(), "段地址")?,
                size: word(section.size(), "段大小")?,
                writable: sh_flags.0 & object::elf::SHF_WRITE.0 != 0,
                data,
                nobits,
            });
        }
        let mut segments = Vec::new();
        for header in elf.elf_program_headers() {
            if header.p_type(endian) != object::elf::PT_LOAD || header.p_filesz(endian) == 0 {
                continue;
            }
            let data = header
                .data(endian, bytes)
                .map_err(|()| bad_elf("程序段超出文件范围。"))?;
            segments.push(Segment {
                address: header.p_paddr(endian),
                virtual_address: header.p_vaddr(endian),
                data: data.to_vec(),
            });
        }
        let mut symbols = Vec::new();
        for symbol in elf.symbols() {
            let Ok(name) = symbol.name() else { continue };
            if name.is_empty() || name.starts_with('$') || !symbol.is_definition() {
                continue;
            }
            let Ok(address) = u32::try_from(symbol.address()) else {
                continue;
            };
            symbols.push(ElfSymbol {
                name: name.to_string(),
                address,
                size: u32::try_from(symbol.size()).unwrap_or(u32::MAX),
                data: symbol.kind() == SymbolKind::Data,
            });
        }
        let debug_info = elf
            .section_by_name(".debug_info")
            .is_some_and(|s| s.size() > 0);
        let program = if debug_info {
            for section in elf.sections() {
                if section
                    .name()
                    .is_ok_and(|n| n.starts_with(".debug_") || n.starts_with(".zdebug_"))
                    && section
                        .compressed_file_range()
                        .is_ok_and(|r| r.format != object::CompressionFormat::None)
                {
                    return Err(bad_elf(
                        "固件的调试信息被压缩（-gz），请去掉该编译选项后重新编译。",
                    ));
                }
            }
            crate::dwarf::load(|name| elf.section_by_name(name).and_then(|s| s.data().ok()))?
        } else {
            Program::default()
        };
        let sha256 = Sha256::digest(bytes)
            .iter()
            .fold(String::with_capacity(64), |mut acc, b| {
                let _ = write!(acc, "{b:02x}");
                acc
            });
        Ok(Self {
            program,
            sections,
            segments,
            symbols,
            sha256,
            debug_info,
        })
    }

    #[must_use]
    pub fn program(&self) -> &Program {
        &self.program
    }

    #[must_use]
    pub fn types(&self) -> &TypeTable {
        &self.program.types
    }

    /// True when the image carries `.debug_info` (built with `-g`).
    #[must_use]
    pub fn has_debug_info(&self) -> bool {
        self.debug_info
    }

    /// SHA-256 of the ELF file, lowercase hex.
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    #[must_use]
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    #[must_use]
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    #[must_use]
    pub fn elf_symbols(&self) -> &[ElfSymbol] {
        &self.symbols
    }

    /// Address and size of a symbol-table entry, for example `_SEGGER_RTT`.
    #[must_use]
    pub fn symbol(&self, name: &str) -> Option<(u32, u32)> {
        self.symbols
            .iter()
            .find(|s| s.name == name)
            .map(|s| (s.address, s.size))
    }

    /// The `SEGGER RTT` control block when the firmware defines `_SEGGER_RTT`;
    /// use it to narrow `rtt setup` instead of scanning all of RAM.
    #[must_use]
    pub fn rtt_control_block(&self) -> Option<Region> {
        self.symbol("_SEGGER_RTT")
            .map(|(address, size)| Region::new(address, size.max(24)))
    }

    #[must_use]
    pub fn section_at(&self, address: u32) -> Option<&Section> {
        self.sections.iter().find(|s| {
            address >= s.address && u64::from(address) < u64::from(s.address) + u64::from(s.size)
        })
    }

    /// Bytes the image places at a run-time address before `main` (`.data` initial
    /// values, `.rodata`, zero for `.bss`); `None` outside allocated sections.
    #[must_use]
    pub fn initial_bytes(&self, address: u32, len: u32) -> Option<Vec<u8>> {
        let section = self.section_at(address)?;
        let start = (address - section.address) as usize;
        let end = start.checked_add(len as usize)?;
        if end > section.size as usize {
            return None;
        }
        if section.nobits {
            return Some(vec![0; len as usize]);
        }
        section.data.get(start..end).map(<[u8]>::to_vec)
    }

    /// Load segments that lie in `flash`: what a correct target holds there.
    #[must_use]
    pub fn flash_image(&self, flash: &[Region]) -> Vec<(u32, &[u8])> {
        self.segments
            .iter()
            .filter(|s| covers(flash, u64::from(s.address), s.data.len() as u64))
            .map(|s| (s.address, s.data.as_slice()))
            .collect()
    }

    /// Data symbols: DWARF variables first, then symbol-table objects without debug information.
    #[must_use]
    pub fn symbols(&self) -> Vec<SymbolInfo> {
        let types = &self.program.types;
        let mut rows = Vec::new();
        let mut addresses = HashSet::new();
        for variable in &self.program.variables {
            addresses.insert(variable.address);
            let size = types.size_of(variable.ty).or_else(|| {
                self.symbols
                    .iter()
                    .find(|s| s.address == variable.address && s.name == variable.name)
                    .map(|s| u64::from(s.size))
            });
            rows.push(SymbolInfo {
                name: variable.name.clone(),
                expression: self.program.expression_for(variable),
                address: variable.address,
                size,
                type_name: Some(types.name(variable.ty)),
                file: variable.file.clone(),
                section: self.section_at(variable.address).map(|s| s.name.clone()),
            });
        }
        for symbol in self
            .symbols
            .iter()
            .filter(|s| s.data && !addresses.contains(&s.address))
        {
            rows.push(SymbolInfo {
                name: symbol.name.clone(),
                expression: symbol.name.clone(),
                address: symbol.address,
                size: Some(u64::from(symbol.size)),
                type_name: None,
                file: None,
                section: self.section_at(symbol.address).map(|s| s.name.clone()),
            });
        }
        rows.sort_by(|a, b| a.address.cmp(&b.address).then_with(|| a.name.cmp(&b.name)));
        rows
    }

    /// `symbols()` filtered by a case-insensitive substring of the name or expression.
    #[must_use]
    pub fn search_symbols(&self, query: Option<&str>, limit: usize) -> Vec<SymbolInfo> {
        let needle = query
            .map(str::to_lowercase)
            .filter(|q| !q.trim().is_empty());
        self.symbols()
            .into_iter()
            .filter(|row| {
                needle.as_deref().is_none_or(|q| {
                    row.name.to_lowercase().contains(q) || row.expression.to_lowercase().contains(q)
                })
            })
            .take(limit)
            .collect()
    }
}
