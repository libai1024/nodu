// SPDX-License-Identifier: MIT
//! `flash.reserveTailKiB`: the tail of on-chip Flash kept for parameters
//! (contracts §2, §6.2). The linker asserts it, stored artifacts and every
//! download path refuse images that reach it, and erase plans never cover it.
//! Restoring a whole-chip backup is the only exception.

use serde_json::{Value, json};

use crate::catalog::Chip;
use crate::project::Project;
use crate::proto::{Failure, Outcome};

pub fn tail_kib(manifest: &Value) -> u64 {
    manifest.pointer("/flash/reserveTailKiB").and_then(Value::as_u64).unwrap_or(0)
}

pub fn bytes(project: &Project) -> u64 {
    tail_kib(&project.manifest).saturating_mul(1024).min(project.chip.flash_size())
}

/// First reserved address (the Flash end when nothing is reserved).
pub fn start(project: &Project) -> u64 {
    project.chip.flash_base() + project.chip.flash_size() - bytes(project)
}

/// Sizes (KiB) that cover whole erase units at the end of Flash and leave the first unit free.
pub fn options_kib(chip: &Chip) -> Vec<u64> {
    if let Some(sectors) = chip.0.pointer("/flash/sectors").and_then(Value::as_array) {
        let sizes: Vec<u64> = sectors.iter().filter_map(Value::as_u64).collect();
        let mut total = 0;
        let mut out = Vec::new();
        for size in sizes.iter().skip(1).rev() {
            total += size;
            out.push(total / 1024);
        }
        return out;
    }
    let page = chip.u64(&["flash", "pageSize"]).max(1);
    let step = page.div_ceil(1024).max(1);
    (1..chip.flash_size().div_ceil(1024 * step)).map(|n| n * step).collect()
}

pub fn check(chip: &Chip, kib: u64) -> Outcome<()> {
    if kib == 0 {
        return Ok(());
    }
    let options = options_kib(chip);
    if options.contains(&kib) {
        return Ok(());
    }
    let hint = if chip.0.pointer("/flash/sectors").is_some() {
        format!("{} 按扇区擦除，可选值：{} KiB", chip.name(), options.iter().map(u64::to_string).collect::<Vec<_>>().join("、"))
    } else {
        let step = options.first().copied().unwrap_or(1);
        format!("{} 按 {step} KB 页擦除，可选值为 {step} 的整数倍，最大 {} KiB", chip.name(), options.last().copied().unwrap_or(0))
    };
    Err(Failure::new("badManifest", format!("nodu.json：flash.reserveTailKiB = {kib} 不在擦除单元边界上。{hint}。")))
}

pub fn status(project: &Project) -> Value {
    let bytes = bytes(project);
    if bytes == 0 {
        return Value::Null;
    }
    let start = start(project);
    json!({"bytes": bytes, "start": start, "startHex": format!("0x{start:08x}")})
}

/// `capacity.FLASH` gains `total` (region size) and `reserved`; `size` becomes what is usable.
pub fn adjust_capacity(capacity: &Value, reserved: u64) -> Value {
    let mut capacity = capacity.clone();
    if let Some(flash) = capacity.get_mut("FLASH").and_then(Value::as_object_mut) {
        let total = flash.get("total").or_else(|| flash.get("size")).and_then(Value::as_u64).unwrap_or(0);
        let used = flash.get("used").and_then(Value::as_u64).unwrap_or(0);
        let previous = flash.get("reserved").and_then(Value::as_u64).unwrap_or(0);
        flash.insert("total".into(), json!(total));
        flash.insert("reserved".into(), json!(reserved));
        let size = total.saturating_sub(reserved);
        flash.insert("size".into(), json!(size));
        if reserved != previous || reserved > 0 {
            let percent = if size == 0 { 100.0 } else { (used as f64 * 10_000.0 / size as f64).round() / 100.0 };
            flash.insert("percent".into(), json!(percent));
        }
    }
    capacity
}

/// Refuse an image of `len` bytes at the Flash base that reaches the reserved tail.
pub fn check_image(project: &Project, len: u64) -> Outcome<()> {
    let reserved = bytes(project);
    let available = project.chip.flash_size().saturating_sub(reserved);
    if reserved > 0 && len > available {
        let start = start(project);
        return Err(Failure::new("flashReserved", format!(
            "程序有 {len} 字节，超过了保留区起点 0x{start:08x}（Flash 末尾 {} KB 由 flash.reserveTailKiB 保留）。没有写入；请减小程序或保留区。",
            reserved / 1024))
            .with_detail(json!({"bytes": len, "available": available, "reserved": reserved, "reserveStart": start})));
    }
    Ok(())
}

/// The ELF's `__nodu_reserve_start` must match the chip: a linker script whose
/// FLASH length differs from the chip would put user parameters elsewhere.
pub fn check_symbol(project: &Project, symbols: &str) -> Outcome<()> {
    if bytes(project) == 0 {
        return Ok(());
    }
    let expected = start(project);
    let found = symbols.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let address = parts.next()?;
        let _kind = parts.next()?;
        (parts.next()? == "__nodu_reserve_start").then(|| u64::from_str_radix(address, 16).ok()).flatten()
    });
    match found {
        Some(address) if address != expected => Err(Failure::new("flashReserved", format!(
            "链接得到的保留区起点 0x{address:08x} 与芯片 Flash 末尾计算出的 0x{expected:08x} 不一致：链接脚本中 FLASH 的 LENGTH 与 {} 的容量不同。请改回芯片容量后重新编译。",
            project.chip.name()))),
        _ => Ok(()),
    }
}

/// Erase plan for an image, plus the untouched reserved tail when there is one.
pub fn erase_plan(project: &Project, len: u64) -> Value {
    let mut plan = project.chip.erase_plan(len);
    let reserved = bytes(project);
    if reserved > 0 {
        let start = start(project);
        plan["reserved"] = json!(reserved);
        plan["reservedStart"] = json!(format!("0x{start:08x}"));
        plan["reservedLabel"] = json!(format!("末尾 {} KB 保留区（0x{start:08X} 起）不擦除", reserved / 1024));
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use std::path::Path;

    fn project(chip: &str, kib: u64) -> Project {
        let catalog = Catalog::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"));
        let board = if chip == "STM32F103C8Tx" { "chip-f103c8" } else { "chip-f407zg" };
        Project { root: std::env::temp_dir(), manifest: json!({"flash": {"reserveTailKiB": kib}}),
            chip: catalog.chip(chip).unwrap(), board: catalog.board(board).unwrap() }
    }

    #[test]
    fn options_follow_pages_and_tail_sectors() {
        let f1 = project("STM32F103C8Tx", 0).chip;
        assert_eq!(options_kib(&f1), (1..=63).collect::<Vec<_>>());
        assert!(check(&f1, 1).is_ok() && check(&f1, 63).is_ok());
        assert_eq!(check(&f1, 64).unwrap_err().code, "badManifest");
        let f4 = project("STM32F407ZGTx", 0).chip;
        assert_eq!(options_kib(&f4), [128, 256, 384, 512, 640, 768, 896, 960, 976, 992, 1008]);
        assert!(check(&f4, 128).is_ok());
        let error = check(&f4, 1).unwrap_err();
        assert_eq!(error.code, "badManifest");
        assert!(error.message.contains("128、256"), "{}", error.message);
        assert!(check(&f4, 1024).is_err() && check(&f4, 64).is_err());
    }

    #[test]
    fn capacity_counts_the_reserve_and_images_stop_before_it() {
        let capacity = json!({"FLASH": {"used": 8148, "size": 65536, "percent": 12.43}, "RAM": {"used": 3080, "size": 20480, "percent": 15.04}});
        let plain = adjust_capacity(&capacity, 0);
        assert_eq!(plain["FLASH"], json!({"used": 8148, "size": 65536, "percent": 12.43, "total": 65536, "reserved": 0}));
        let reserved = adjust_capacity(&capacity, 1024);
        assert_eq!(reserved["FLASH"]["size"], 64512);
        assert_eq!(reserved["FLASH"]["total"], 65536);
        assert_eq!(reserved["FLASH"]["percent"], 12.63);
        assert_eq!(adjust_capacity(&reserved, 1024), reserved, "adjusting twice keeps the region size");
        assert_eq!(adjust_capacity(&reserved, 0)["FLASH"]["percent"], 12.43);
        assert_eq!(reserved["RAM"], capacity["RAM"]);

        let p = project("STM32F103C8Tx", 1);
        assert_eq!(start(&p), 0x0800_fc00);
        assert!(check_image(&p, 64512).is_ok());
        let error = check_image(&p, 64513).unwrap_err();
        assert_eq!(error.code, "flashReserved");
        assert!(check_image(&project("STM32F103C8Tx", 0), 65536).is_ok());
        assert_eq!(status(&p)["startHex"], "0x0800fc00");
        assert!(status(&project("STM32F103C8Tx", 0)).is_null());
        let plan = erase_plan(&p, 2048);
        assert_eq!((plan["count"].as_u64(), plan["reserved"].as_u64()), (Some(2), Some(1024)));
        assert!(project("STM32F103C8Tx", 0).chip.erase_plan(2048).get("reserved").is_none());
        let f4 = project("STM32F407ZGTx", 128);
        assert_eq!(start(&f4), 0x080e_0000);
        assert_eq!(erase_plan(&f4, 70_000)["count"], 5);
    }

    #[test]
    fn reserve_symbol_must_match_the_chip() {
        let p = project("STM32F103C8Tx", 1);
        assert!(check_symbol(&p, "00000400 A __nodu_reserve_size\n0800fc00 B __nodu_reserve_start\n").is_ok());
        assert_eq!(check_symbol(&p, "0801fc00 B __nodu_reserve_start\n").unwrap_err().code, "flashReserved");
        assert!(check_symbol(&p, "08000000 T main\n").is_ok());
        assert!(check_symbol(&project("STM32F103C8Tx", 0), "0801fc00 B __nodu_reserve_start\n").is_ok());
    }
}
