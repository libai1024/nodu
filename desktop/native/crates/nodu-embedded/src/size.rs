// SPDX-License-Identifier: MIT
//! Size report (contracts §3.1 `sizeReport`): output sections from
//! `objdump -h`, input sections and their object files from `firmware.map`,
//! sized symbols from `nm -S --size-sort`. `.data` counts in both Flash (its
//! initial values) and RAM. Space inside an output section that no input
//! section explains (alignment fill, heap and stack reservations) is listed
//! under the linker; gaps between output sections are `padding`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::{Value, json};

use crate::manifest::Library;
use crate::project::Project;
use crate::proto::{Failure, Outcome};
use crate::toolkit::Toolkit;
use crate::util::{external_tool_path, read_json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub size: u64,
    pub vma: u64,
    pub lma: u64,
    pub flags: Vec<String>,
}

impl Section {
    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }
}

pub fn parse_sections(text: &str) -> Vec<Section> {
    let header = Regex::new(r"^\s*\d+\s+(\S+)\s+([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+[0-9a-fA-F]+\s+2\*\*\d+\s*$").expect("regex");
    let mut out = Vec::new();
    let mut pending: Option<Section> = None;
    for line in text.lines() {
        if let Some(c) = header.captures(line) {
            out.extend(pending.take());
            let hex = |i: usize| u64::from_str_radix(&c[i], 16).unwrap_or(0);
            pending = Some(Section {
                name: c[1].to_string(),
                size: hex(2),
                vma: hex(3),
                lma: hex(4),
                flags: Vec::new(),
            });
        } else if let Some(mut section) = pending.take() {
            section.flags = line
                .split(',')
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty())
                .collect();
            out.push(section);
        }
    }
    out.extend(pending);
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub name: String,
    pub origin: u64,
    pub length: u64,
}

/// One input section (`file` is `None` for `*fill*`) inside output section `output`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub output: String,
    pub address: u64,
    pub size: u64,
    pub file: Option<String>,
}

fn hex(text: &str) -> Option<u64> {
    u64::from_str_radix(text.trim_start_matches("0x"), 16).ok()
}

pub fn parse_map(text: &str) -> (Vec<Region>, Vec<Input>) {
    let mut regions = Vec::new();
    let mut lines = text.lines();
    for line in lines.by_ref() {
        if line.starts_with("Memory Configuration") {
            break;
        }
    }
    for line in lines.by_ref() {
        if line.starts_with("Linker script and memory map") {
            break;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3
            && parts[0] != "Name"
            && parts[0] != "*default*"
            && let (Some(origin), Some(length)) = (hex(parts[1]), hex(parts[2]))
        {
            regions.push(Region {
                name: parts[0].to_string(),
                origin,
                length,
            });
        }
    }
    let single =
        Regex::new(r"^ (\S+)\s+0x([0-9a-fA-F]+)\s+0x([0-9a-fA-F]+)\s+(.*\S)\s*$").expect("regex");
    let continued =
        Regex::new(r"^\s+0x([0-9a-fA-F]+)\s+0x([0-9a-fA-F]+)\s+(.*\S)\s*$").expect("regex");
    let fill = Regex::new(r"^ \*fill\*\s+0x([0-9a-fA-F]+)\s+0x([0-9a-fA-F]+)").expect("regex");
    let mut inputs = Vec::new();
    let mut output: Option<String> = None;
    let mut wrapped = false;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        if !line.starts_with(' ') {
            wrapped = false;
            let name = line.split_whitespace().next().unwrap_or_default();
            let second = line.split_whitespace().nth(1);
            output = (name.starts_with('.') || second.is_some_and(|s| s.starts_with("0x")))
                .then(|| name.to_string());
            continue;
        }
        let Some(section) = output.clone() else {
            continue;
        };
        let push = |inputs: &mut Vec<Input>, address: &str, size: &str, file: Option<&str>| {
            if let (Some(address), Some(size)) = (hex(address), hex(size))
                && size > 0
            {
                inputs.push(Input {
                    output: section.clone(),
                    address,
                    size,
                    file: file.map(str::to_string),
                });
            }
        };
        if wrapped {
            wrapped = false;
            if let Some(c) = continued.captures(line) {
                push(&mut inputs, &c[1], &c[2], Some(&c[3]));
                continue;
            }
        }
        if let Some(c) = fill.captures(line) {
            push(&mut inputs, &c[1], &c[2], None);
        } else if line.starts_with(' ') && !line.starts_with("  ") && !line[1..].starts_with('*') {
            if let Some(c) = single.captures(line) {
                if c[2].len() <= 16 && hex(&c[4]).is_none() {
                    push(&mut inputs, &c[2], &c[3], Some(&c[4]));
                }
            } else if line[1..].split_whitespace().count() == 1 {
                wrapped = true;
            }
        }
    }
    (regions, inputs)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub address: u64,
    pub size: u64,
    pub kind: char,
    pub name: String,
}

pub fn parse_nm(text: &str) -> Vec<Symbol> {
    let line = Regex::new(r"^([0-9a-fA-F]+) ([0-9a-fA-F]+) (\S) (.+)$").expect("regex");
    text.lines()
        .filter_map(|l| {
            let c = line.captures(l.trim_end())?;
            Some(Symbol {
                address: hex(&c[1])?,
                size: hex(&c[2])?,
                kind: c[3].chars().next()?,
                name: c[4].to_string(),
            })
        })
        .filter(|s| s.size > 0)
        .collect()
}

/// `CMakeFiles/firmware.dir/Core/Src/main.c.obj` → `Core/Src/main.c`; SDK files from `Drivers/`; archive members as `libc_nano.a(x.o)`.
pub fn display_file(file: &str, root: &Path) -> String {
    let normal = file.replace('\\', "/");
    if let Some(open) = normal.rfind('(').filter(|_| normal.ends_with(')')) {
        let archive = normal[..open].rsplit('/').next().unwrap_or_default();
        return format!("{archive}{}", &normal[open..]);
    }
    if let Some(at) = normal.find("CMakeFiles/")
        && let Some(dir) = normal[at..].find(".dir/")
    {
        let rest = &normal[at + dir + 5..];
        let rest = rest
            .strip_suffix(".obj")
            .or_else(|| rest.strip_suffix(".o"))
            .unwrap_or(rest);
        if root.join(rest).is_file() {
            return rest.to_string();
        }
        if let Some(drivers) = rest.find("/Drivers/") {
            return rest[drivers + 1..].to_string();
        }
        return rest.to_string();
    }
    normal
}

/// Library group of an object file: `(name, kind, path)`.
fn group(file: Option<&str>, libraries: &[Library]) -> (String, &'static str, Option<String>) {
    let Some(file) = file else {
        return ("链接脚本".into(), "linker", None);
    };
    let normal = file.replace('\\', "/");
    if let Some(open) = normal.rfind('(').filter(|_| normal.ends_with(')')) {
        return (
            normal[..open]
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string(),
            "toolchain",
            None,
        );
    }
    let target = normal.find("CMakeFiles/").and_then(|at| {
        let rest = &normal[at + 11..];
        rest.find(".dir/").map(|end| rest[..end].to_string())
    });
    match target.as_deref() {
        Some("firmware") => ("工程代码".into(), "project", None),
        Some("nodu_hal") => ("HAL".into(), "hal", None),
        Some(t) if t.starts_with("nodu_lib_") => {
            let key = &t[9..];
            libraries.iter().find(|l| l.key == key).map_or_else(
                || (key.to_string(), "library", None),
                |l| (l.name.clone(), "library", Some(l.path.clone())),
            )
        }
        Some(t) => (t.to_string(), "target", None),
        None if normal == "linker stubs" => ("链接脚本".into(), "linker", None),
        None => (
            normal.rsplit('/').next().unwrap_or_default().to_string(),
            "other",
            None,
        ),
    }
}

/// Bytes each input really occupies: merged string sections (`.str1.1`) are listed
/// with their size before merging, so overlaps and anything past the output
/// section end are not counted twice.
fn effective_sizes<'a>(sections: &[Section], inputs: &'a [Input]) -> Vec<(&'a Input, u64)> {
    let mut by_section: BTreeMap<&str, Vec<&Input>> = BTreeMap::new();
    for input in inputs {
        by_section
            .entry(input.output.as_str())
            .or_default()
            .push(input);
    }
    let mut out = Vec::new();
    for (name, mut list) in by_section {
        let Some(section) = sections.iter().find(|s| s.name == name) else {
            continue;
        };
        let end = section.vma + section.size;
        list.sort_by_key(|i| i.address);
        let mut cursor = section.vma;
        for input in list {
            let start = input.address.max(cursor);
            let stop = (input.address + input.size).min(end);
            if stop > start {
                out.push((input, stop - start));
                cursor = stop;
            }
        }
    }
    out
}

#[derive(Debug)]
pub struct Facts<'a> {
    pub root: &'a Path,
    pub flash_base: u64,
    pub flash_size: u64,
    pub ram_size: u64,
    pub reserved: u64,
    pub capacity: Option<&'a Value>,
    pub libraries: &'a [Library],
    pub top: usize,
}

fn percent(used: u64, size: u64) -> f64 {
    if size == 0 {
        0.0
    } else {
        (used as f64 * 10_000.0 / size as f64).round() / 100.0
    }
}

#[derive(Default)]
struct Usage {
    flash: u64,
    ram: u64,
}

pub fn summarize(
    sections: &[Section],
    regions: &[Region],
    inputs: &[Input],
    symbols: &[Symbol],
    facts: &Facts<'_>,
) -> Value {
    let in_flash =
        |address: u64| address >= facts.flash_base && address < facts.flash_base + facts.flash_size;
    let region_of = |address: u64, fallback: &str| {
        regions
            .iter()
            .find(|r| address >= r.origin && address < r.origin.saturating_add(r.length))
            .map_or_else(|| fallback.to_string(), |r| r.name.clone())
    };
    let mut usage: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    let mut listed = Vec::new();
    let mut accounted = Usage::default();
    for s in sections.iter().filter(|s| s.has("ALLOC") && s.size > 0) {
        let flash = if s.has("LOAD") && s.has("CONTENTS") && in_flash(s.lma) {
            s.size
        } else {
            0
        };
        let ram = if in_flash(s.vma) { 0 } else { s.size };
        accounted.flash += flash;
        accounted.ram += ram;
        usage.insert(&s.name, (flash, ram));
        let mut entry = json!({"name": s.name, "bytes": s.size, "address": format!("0x{:08x}", s.vma),
            "region": region_of(s.vma, if ram > 0 { "RAM" } else { "FLASH" }), "flash": flash, "ram": ram});
        if flash > 0 && ram > 0 {
            entry["loadRegion"] = json!(region_of(s.lma, "FLASH"));
        }
        listed.push(entry);
    }

    let mut files: BTreeMap<String, (Usage, String)> = BTreeMap::new();
    let mut groups: BTreeMap<String, (Usage, &'static str, Option<String>)> = BTreeMap::new();
    let mut explained: BTreeMap<&str, u64> = BTreeMap::new();
    let mut add_group = |file: Option<&str>, flash: u64, ram: u64| {
        let (name, kind, path) = group(file, facts.libraries);
        let entry = groups
            .entry(name)
            .or_insert_with(|| (Usage::default(), kind, path));
        entry.0.flash += flash;
        entry.0.ram += ram;
    };
    for (input, size) in effective_sizes(sections, inputs) {
        let Some((flash, ram)) = usage.get(input.output.as_str()).copied() else {
            continue;
        };
        let (flash, ram) = (
            if flash > 0 { size } else { 0 },
            if ram > 0 { size } else { 0 },
        );
        *explained.entry(input.output.as_str()).or_default() += size;
        add_group(input.file.as_deref(), flash, ram);
        if let Some(file) = &input.file {
            let (group_name, _, _) = group(Some(file), facts.libraries);
            let entry = files
                .entry(display_file(file, facts.root))
                .or_insert_with(|| (Usage::default(), group_name));
            entry.0.flash += flash;
            entry.0.ram += ram;
        }
    }
    for s in sections {
        if let Some((flash, ram)) = usage.get(s.name.as_str()).copied() {
            let rest = s
                .size
                .saturating_sub(explained.get(s.name.as_str()).copied().unwrap_or(0));
            if rest > 0 {
                add_group(
                    None,
                    if flash > 0 { rest } else { 0 },
                    if ram > 0 { rest } else { 0 },
                );
            }
        }
    }

    let mut ranges: Vec<(u64, u64, &str)> = inputs
        .iter()
        .filter_map(|i| {
            i.file
                .as_deref()
                .map(|f| (i.address, i.address + i.size, f))
        })
        .collect();
    ranges.sort_unstable();
    let file_at = |address: u64| {
        let index = ranges.partition_point(|(start, _, _)| *start <= address);
        index
            .checked_sub(1)
            .map(|i| ranges[i])
            .filter(|(_, end, _)| address < *end)
            .map(|(_, _, f)| f)
    };
    let section_at = |address: u64| {
        sections
            .iter()
            .filter(|s| usage.contains_key(s.name.as_str()))
            .find(|s| address >= s.vma && address < s.vma + s.size)
            .map(|s| s.name.clone())
    };
    let mut sorted: Vec<&Symbol> = symbols.iter().collect();
    sorted.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    let mut seen: Vec<(u64, u64)> = Vec::new();
    let mut top_symbols: Vec<Value> = Vec::new();
    for symbol in sorted {
        let address = if matches!(symbol.kind, 't' | 'T' | 'W') {
            symbol.address & !1
        } else {
            symbol.address
        };
        let Some(section) = section_at(address) else {
            continue;
        };
        if seen.contains(&(address, symbol.size)) {
            if let Some(entry) = top_symbols
                .iter_mut()
                .find(|e| e["address"] == format!("0x{address:08x}") && e["bytes"] == symbol.size)
                && let Some(aliases) = entry["aliases"].as_array_mut()
            {
                aliases.push(json!(symbol.name));
            }
            continue;
        }
        if top_symbols.len() >= facts.top {
            continue;
        }
        seen.push((address, symbol.size));
        let (flash, ram) = usage.get(section.as_str()).copied().unwrap_or((0, 0));
        top_symbols.push(json!({"name": symbol.name, "bytes": symbol.size, "section": section,
            "file": file_at(address).map(|f| display_file(f, facts.root)), "address": format!("0x{address:08x}"),
            "region": if flash > 0 && ram > 0 { "FLASH+RAM" } else if ram > 0 { "RAM" } else { "FLASH" }, "aliases": []}));
    }

    let mut top_files: Vec<Value> = files.into_iter()
        .map(|(file, (u, library))| json!({"file": file, "flash": u.flash, "ram": u.ram, "library": library})).collect();
    top_files.sort_by(|a, b| {
        let total = |v: &Value| v["flash"].as_u64().unwrap_or(0) + v["ram"].as_u64().unwrap_or(0);
        total(b)
            .cmp(&total(a))
            .then_with(|| a["file"].as_str().cmp(&b["file"].as_str()))
    });
    top_files.truncate(facts.top);
    let mut libraries: Vec<Value> = groups
        .into_iter()
        .map(|(name, (u, kind, path))| {
            let mut entry = json!({"name": name, "kind": kind, "flash": u.flash, "ram": u.ram});
            if let Some(path) = path {
                entry["path"] = json!(path);
            }
            entry
        })
        .collect();
    libraries.sort_by(|a, b| {
        let total = |v: &Value| v["flash"].as_u64().unwrap_or(0) + v["ram"].as_u64().unwrap_or(0);
        total(b)
            .cmp(&total(a))
            .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });

    let capacity = facts
        .capacity
        .map(|c| crate::reserve::adjust_capacity(c, facts.reserved));
    let field = |region: &str, key: &str| {
        capacity
            .as_ref()
            .and_then(|c| c.pointer(&format!("/{region}/{key}")))
            .and_then(Value::as_u64)
    };
    let flash_total = field("FLASH", "total").unwrap_or(facts.flash_size);
    let flash_size = flash_total.saturating_sub(facts.reserved);
    let flash_used = field("FLASH", "used").unwrap_or(accounted.flash);
    let ram_used = field("RAM", "used").unwrap_or(accounted.ram);
    let ram_size = field("RAM", "size").unwrap_or(facts.ram_size);
    json!({
        "flash": {"used": flash_used, "size": flash_size, "total": flash_total, "reserved": facts.reserved, "percent": percent(flash_used, flash_size)},
        "ram": {"used": ram_used, "size": ram_size, "percent": percent(ram_used, ram_size)},
        "accounted": {"flash": accounted.flash, "ram": accounted.ram},
        "padding": {"flash": flash_used.saturating_sub(accounted.flash), "ram": ram_used.saturating_sub(accounted.ram)},
        "sections": listed, "topSymbols": top_symbols, "topFiles": top_files, "libraries": libraries,
    })
}

fn tool(toolkit: &Toolkit, name: &str, args: &[&str]) -> Outcome<String> {
    let output = std::process::Command::new(toolkit.gcc_tool(name))
        .args(args)
        .env_clear()
        .envs(toolkit.child_env())
        .output()
        .map_err(|e| Failure::io(&format!("运行 {name}"), &e))?;
    if !output.status.success() {
        return Err(Failure::new(
            "sizeReport",
            format!(
                "{name} 无法读取程序：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Report for the artifacts in `dir` (`firmware.elf` and `firmware.map`).
///
/// # Errors
///
/// Returns an error if `firmware.map` cannot be read (`io`) or running `objdump` or `nm` from
/// `toolkit` on `firmware.elf` fails (`io` or `sizeReport`).
pub fn report(
    toolkit: &Toolkit,
    project: &Project,
    dir: &Path,
    capacity: Option<&Value>,
    top: usize,
) -> Outcome<Value> {
    let elf = external_tool_path(&dir.join("firmware.elf"));
    let map = fs::read_to_string(dir.join("firmware.map"))
        .map_err(|e| Failure::io("读取 firmware.map", &e))?;
    let sections = parse_sections(&tool(toolkit, "objdump", &["-h", &elf])?);
    let symbols = parse_nm(&tool(toolkit, "nm", &["-S", "--size-sort", &elf])?);
    let (regions, inputs) = parse_map(&map);
    let libraries =
        crate::manifest::libraries(&project.root, &project.manifest).unwrap_or_default();
    let facts = Facts {
        root: &project.root,
        flash_base: project.chip.flash_base(),
        flash_size: project.chip.flash_size(),
        ram_size: project.chip.ram_size(),
        reserved: crate::reserve::bytes(project),
        capacity,
        libraries: &libraries,
        top,
    };
    Ok(summarize(&sections, &regions, &inputs, &symbols, &facts))
}

fn artifact_dir(project: &Project, bundle: Option<&str>) -> Outcome<PathBuf> {
    let bundle = match bundle {
        Some(b) => b.to_string(),
        None => read_json(&project.state_dir().join("current-build.json"))
            .ok()
            .and_then(|c| c["bundle"].as_str().map(str::to_string))
            .ok_or_else(|| Failure::new("noBuild", "还没有成功编译的程序。先编译。"))?,
    };
    if bundle.len() != 64 || !bundle.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Failure::new("badRequest", "产物编号无效。"));
    }
    let dir = project.state_dir().join("artifacts").join(bundle);
    if !dir.join("artifact.json").is_file() {
        return Err(Failure::new(
            "noBuild",
            "找不到这次编译的产物。重新编译后再查看体积。",
        ));
    }
    Ok(dir)
}

/// `sizeReport {path, top?, bundle?}`: the current build unless a stored bundle is named.
///
/// # Errors
///
/// Returns an error if `bundle` is malformed (`badRequest`), `project` has no matching stored
/// build (`noBuild`), `artifact.json` cannot be read, or generating the size report fails.
pub fn project_report(
    toolkit: &Toolkit,
    project: &Project,
    bundle: Option<&str>,
    top: usize,
) -> Outcome<Value> {
    let dir = artifact_dir(project, bundle)?;
    let record = read_json(&dir.join("artifact.json"))?;
    let mut value = report(
        toolkit,
        project,
        &dir,
        record.get("capacity").filter(|c| c.is_object()),
        top,
    )?;
    value["bundle"] = record["bundleSha256"].clone();
    value["buildId"] = record["buildId"].clone();
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OBJDUMP: &str = "
firmware.elf:     file format elf32-littlearm

Sections:
Idx Name          Size      VMA       LMA       File off  Algn
  0 .isr_vector   0000010c  08000000  08000000  00001000  2**0
                  CONTENTS, ALLOC, LOAD, READONLY, DATA
  1 .text         00000200  0800010c  0800010c  0000110c  2**2
                  CONTENTS, ALLOC, LOAD, READONLY, CODE
  2 .data         00000010  20000000  0800030c  00002000  2**2
                  CONTENTS, ALLOC, LOAD, DATA
  3 .bss          00000020  20000010  0800031c  00002010  2**2
                  ALLOC
  4 ._user_heap_stack 00000a00  20000030  0800031c  00002010  2**0
                  ALLOC
  5 .debug_info   00000500  00000000  00000000  00002010  2**0
                  CONTENTS, READONLY, DEBUGGING, OCTETS
";

    const MAP: &str = "Archive member included to satisfy reference by file (symbol)

Discarded input sections

 .text          0x00000000        0x0 CMakeFiles/firmware.dir/Core/Src/main.c.obj

Memory Configuration

Name             Origin             Length             Attributes
FLASH            0x08000000         0x00010000         xr
RAM              0x20000000         0x00005000         xrw
*default*        0x00000000         0xffffffff

Linker script and memory map

LOAD CMakeFiles/firmware.dir/Core/Src/main.c.obj
                0x20005000                        _estack = (ORIGIN (RAM) + LENGTH (RAM))

.isr_vector     0x08000000      0x10c
 *(.isr_vector)
 .isr_vector    0x08000000      0x10c CMakeFiles/firmware.dir/Startup/startup_stm32f103xb.s.obj
                0x08000000                g_pfnVectors

.text           0x0800010c      0x200
                0x0800010c                        . = ALIGN (0x4)
 *(.text*)
 .text.HAL_Init
                0x0800010c       0x24 CMakeFiles/nodu_hal.dir/Users/me/toolkit/sdk/cube-f1/Drivers/STM32F1xx_HAL_Driver/Src/stm32f1xx_hal.c.obj
                0x0800010c                HAL_Init
 .text.main     0x08000130       0x44 CMakeFiles/firmware.dir/Core/Src/main.c.obj
                0x08000130                main
 *fill*         0x08000174        0x4 
 .text.MQTTSerialize_connect
                0x08000178      0x100 CMakeFiles/nodu_lib_MQTTPacket.dir/ThirdParty/MQTTPacket/src/MQTTConnectClient.c.obj
                0x08000178                MQTTSerialize_connect
 .text.memcpy   0x08000278       0x3a /opt/arm/lib/thumb/v7-m/nofp/libc_nano.a(libc_a-memcpy.o)
                0x08000278                memcpy

.ARM.extab
 *(.ARM.extab* .gnu.linkonce.armextab.*)
                0x0800030c                        _sidata = LOADADDR (.data)

.data           0x20000000       0x10 load address 0x0800030c
 .data.SystemCoreClock
                0x20000000        0x4 CMakeFiles/firmware.dir/Core/Src/system_stm32f1xx.c.obj
                0x20000000                SystemCoreClock
 .data.mqtt_state
                0x20000004        0xc CMakeFiles/nodu_lib_MQTTPacket.dir/ThirdParty/MQTTPacket/src/MQTTPacket.c.obj

.bss            0x20000010       0x20 load address 0x0800031c
 .bss.uwTick    0x20000010        0x4 CMakeFiles/nodu_hal.dir/Users/me/toolkit/sdk/cube-f1/Drivers/STM32F1xx_HAL_Driver/Src/stm32f1xx_hal.c.obj
 COMMON         0x20000014       0x1c CMakeFiles/firmware.dir/Core/Src/main.c.obj

._user_heap_stack
                0x20000030      0xa00 load address 0x0800031c
                0x20000030                        . = ALIGN (0x8)

.debug_info     0x00000000      0x500
 .debug_info    0x00000000      0x500 CMakeFiles/firmware.dir/Core/Src/main.c.obj
OUTPUT(firmware.elf elf32-littlearm)
";

    const NM: &str = "20000010 00000004 B uwTick
0800010c 00000024 T HAL_Init
20000014 0000001c B g_buffer
08000131 00000044 T main
08000178 00000100 T MQTTSerialize_connect
08000178 00000100 T MQTTSerialize_connect_alias
00000400 00000000 A __nodu_reserve_size
";

    fn summary(top: usize, capacity: Option<&Value>) -> Value {
        let libraries = vec![Library {
            key: "MQTTPacket".into(),
            name: "MQTTPacket".into(),
            path: "ThirdParty/MQTTPacket".into(),
            declared: false,
        }];
        let facts = Facts {
            root: Path::new("/nonexistent"),
            flash_base: 0x0800_0000,
            flash_size: 0x10000,
            ram_size: 0x5000,
            reserved: 1024,
            capacity,
            libraries: &libraries,
            top,
        };
        let (regions, inputs) = parse_map(MAP);
        summarize(
            &parse_sections(OBJDUMP),
            &regions,
            &inputs,
            &parse_nm(NM),
            &facts,
        )
    }

    #[test]
    fn map_parsing_handles_wrapped_names_fill_common_and_archives() {
        let (regions, inputs) = parse_map(MAP);
        assert_eq!(
            regions,
            [
                Region {
                    name: "FLASH".into(),
                    origin: 0x0800_0000,
                    length: 0x10000
                },
                Region {
                    name: "RAM".into(),
                    origin: 0x2000_0000,
                    length: 0x5000
                }
            ]
        );
        let text: Vec<(String, u64, Option<String>)> = inputs
            .iter()
            .map(|i| (i.output.clone(), i.size, i.file.clone()))
            .collect();
        assert_eq!(text.len(), 11, "{text:#?}");
        assert!(
            inputs
                .iter()
                .any(|i| i.output == ".text" && i.size == 4 && i.file.is_none())
        );
        assert!(inputs.iter().any(|i| i.output == ".bss"
            && i.size == 0x1c
            && i.file.as_deref() == Some("CMakeFiles/firmware.dir/Core/Src/main.c.obj")));
        assert!(inputs.iter().any(|i| {
            i.file
                .as_deref()
                .is_some_and(|f| f.ends_with("libc_nano.a(libc_a-memcpy.o)"))
        }));
        assert_eq!(parse_sections(OBJDUMP).len(), 6);
        assert_eq!(parse_nm(NM).len(), 6);
    }

    #[test]
    fn summary_counts_data_twice_and_groups_by_file_and_library() {
        let report = summary(3, None);
        assert_eq!(
            report["accounted"],
            json!({"flash": 0x10c + 0x200 + 0x10, "ram": 0x10 + 0x20 + 0xa00})
        );
        assert_eq!(
            report["flash"],
            json!({"used": 796, "size": 64512, "total": 65536, "reserved": 1024, "percent": 1.23})
        );
        let data = report["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == ".data")
            .unwrap();
        assert_eq!(
            (
                data["flash"].as_u64(),
                data["ram"].as_u64(),
                data["region"].as_str(),
                data["loadRegion"].as_str()
            ),
            (Some(16), Some(16), Some("RAM"), Some("FLASH"))
        );
        assert!(
            report["sections"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["name"] != ".debug_info")
        );
        let libraries = report["libraries"].as_array().unwrap();
        let find = |name: &str| {
            libraries
                .iter()
                .find(|l| l["name"] == name)
                .unwrap_or_else(|| panic!("{name}: {libraries:?}"))
        };
        assert_eq!(
            (
                find("MQTTPacket")["flash"].as_u64(),
                find("MQTTPacket")["ram"].as_u64()
            ),
            (Some(0x10c), Some(0xc))
        );
        assert_eq!(find("MQTTPacket")["path"], "ThirdParty/MQTTPacket");
        assert_eq!(
            (find("HAL")["flash"].as_u64(), find("HAL")["ram"].as_u64()),
            (Some(0x24), Some(4))
        );
        assert_eq!(find("libc_nano.a")["kind"], "toolchain");
        assert_eq!(
            (
                find("链接脚本")["flash"].as_u64(),
                find("链接脚本")["ram"].as_u64()
            ),
            (
                Some(0x200 - 0x24 - 0x44 - 0x4 - 0x100 - 0x3a + 0x4),
                Some(0xa00)
            )
        );
        let flash: u64 = libraries.iter().map(|l| l["flash"].as_u64().unwrap()).sum();
        let ram: u64 = libraries.iter().map(|l| l["ram"].as_u64().unwrap()).sum();
        assert_eq!(
            (flash, ram),
            (796, 2608),
            "groups add up to the section totals"
        );
        let files = report["topFiles"].as_array().unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(files[0]["file"], "Startup/startup_stm32f103xb.s");
        assert_eq!(
            files[1]["file"],
            "ThirdParty/MQTTPacket/src/MQTTConnectClient.c"
        );
        assert_eq!(files[2]["file"], "Core/Src/main.c");
        assert_eq!(
            (files[2]["flash"].as_u64(), files[2]["ram"].as_u64()),
            (Some(0x44), Some(0x1c))
        );
        let symbols = report["topSymbols"].as_array().unwrap();
        assert_eq!(symbols[0]["name"], "MQTTSerialize_connect");
        assert_eq!(
            symbols[0]["aliases"],
            json!(["MQTTSerialize_connect_alias"])
        );
        assert_eq!(
            symbols[0]["file"],
            "ThirdParty/MQTTPacket/src/MQTTConnectClient.c"
        );
        assert_eq!(symbols[1]["name"], "main");
        assert_eq!(
            (symbols[1]["file"].as_str(), symbols[1]["address"].as_str()),
            (Some("Core/Src/main.c"), Some("0x08000130"))
        );
        assert_eq!(
            (
                symbols[2]["name"].as_str(),
                symbols[2]["section"].as_str(),
                symbols[2]["region"].as_str()
            ),
            (Some("HAL_Init"), Some(".text"), Some("FLASH"))
        );
        assert_eq!(symbols.len(), 3);
        let all = summary(10, None);
        let buffer = all["topSymbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "g_buffer")
            .unwrap();
        assert_eq!(
            (
                buffer["section"].as_str(),
                buffer["region"].as_str(),
                buffer["file"].as_str()
            ),
            (Some(".bss"), Some("RAM"), Some("Core/Src/main.c"))
        );
    }

    #[test]
    fn merged_string_sections_are_not_counted_twice() {
        let sections = vec![Section {
            name: ".text".into(),
            size: 0x40,
            vma: 0x0800_0000,
            lma: 0x0800_0000,
            flags: vec!["CONTENTS".into(), "ALLOC".into(), "LOAD".into()],
        }];
        let input = |address, size, file: Option<&str>| Input {
            output: ".text".into(),
            address,
            size,
            file: file.map(str::to_string),
        };
        let inputs = vec![
            input(0x0800_0000, 0x33, Some("a.o")),
            input(0x0800_0033, 0x22, Some("b.o")),
            input(0x0800_0033, 0x1, None),
        ];
        let sizes: Vec<u64> = effective_sizes(&sections, &inputs)
            .iter()
            .map(|(_, n)| *n)
            .collect();
        assert_eq!(sizes, [0x33, 0xd]);
    }

    #[test]
    fn capacity_from_the_linker_takes_precedence_and_padding_is_reported() {
        let capacity = json!({"FLASH": {"used": 800, "size": 65536, "percent": 1.22}, "RAM": {"used": 2608, "size": 20480, "percent": 12.73}});
        let report = summary(5, Some(&capacity));
        assert_eq!(report["flash"]["used"], 800);
        assert_eq!(report["padding"], json!({"flash": 4, "ram": 0}));
        assert_eq!(
            report["ram"],
            json!({"used": 2608, "size": 20480, "percent": 12.73})
        );
    }

    #[test]
    fn object_paths_are_shown_relative_to_the_project_or_sdk() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("App")).unwrap();
        fs::write(temp.path().join("App/a.c"), "").unwrap();
        assert_eq!(
            display_file("CMakeFiles/firmware.dir/App/a.c.obj", temp.path()),
            "App/a.c"
        );
        assert_eq!(
            display_file(
                "CMakeFiles/nodu_hal.dir/C_/kit/sdk/cube-f4/Drivers/STM32F4xx_HAL_Driver/Src/x.c.obj",
                temp.path()
            ),
            "Drivers/STM32F4xx_HAL_Driver/Src/x.c"
        );
        assert_eq!(
            display_file(r"C:\arm\lib\libgcc.a(_udivsi3.o)", temp.path()),
            "libgcc.a(_udivsi3.o)"
        );
        assert_eq!(group(Some("CMakeFiles/nodu_lib_x.dir/a.c.obj"), &[]).0, "x");
        assert_eq!(
            group(Some("CMakeFiles/demo.elf.dir/Core/Src/main.c.obj"), &[]).1,
            "target"
        );
    }

    #[test]
    fn current_build_bundle_is_validated_like_explicit_argument() {
        let temp = tempfile::tempdir().unwrap();
        let catalog = crate::catalog::Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        );
        let project = Project {
            root: temp.path().to_path_buf(),
            manifest: json!({}),
            chip: catalog.chip("STM32F103C8Tx").unwrap(),
            board: catalog.board("chip-f103c8").unwrap(),
        };
        assert_eq!(artifact_dir(&project, None).unwrap_err().code, "noBuild");
        fs::create_dir_all(project.state_dir()).unwrap();
        for invalid in [
            "",
            "../escape",
            "../../../outside",
            &"z".repeat(64),
            &"a".repeat(63),
        ] {
            assert_eq!(
                artifact_dir(&project, Some(invalid)).unwrap_err().code,
                "badRequest",
                "{invalid}"
            );
            crate::util::write_json(
                &project.state_dir().join("current-build.json"),
                &json!({"bundle": invalid}),
            )
            .unwrap();
            assert_eq!(
                artifact_dir(&project, None).unwrap_err().code,
                "badRequest",
                "{invalid}"
            );
        }
        let valid = "a".repeat(64);
        crate::util::write_json(
            &project.state_dir().join("current-build.json"),
            &json!({"bundle": valid}),
        )
        .unwrap();
        assert_eq!(artifact_dir(&project, None).unwrap_err().code, "noBuild");
    }
}
