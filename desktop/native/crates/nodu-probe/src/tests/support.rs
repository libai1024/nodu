// SPDX-License-Identifier: MIT
//! Shared test helpers: a hand-built program, the fixture ELF and mock memory.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use crate::elf::Firmware;
use crate::memory::{MemoryMap, Region};
use crate::mock::MockOpenOcd;
use crate::program::{Program, Variable};
use crate::session::Session;
use crate::tcl::check_command;
use crate::types::{Aggregate, BitField, Encoding, Member, Type, TypeTable};

pub const RAM: u32 = 0x2000_0000;
pub const RAM_SIZE: u32 = 20 * 1024;
pub const FLASH: u32 = 0x0800_0000;
pub const FLASH_SIZE: u32 = 64 * 1024;

pub fn memory() -> MemoryMap {
    MemoryMap::stm32(FLASH_SIZE, RAM_SIZE)
}

/// `struct sample { uint8_t a; uint16_t b; uint32_t c; unsigned ready:1, mode:3; int8_t delta:4; }`
/// at `RAM + 0x40`, `uint32_t g_word` at `RAM + 0x10`, `struct sample *g_ptr` at `RAM + 0x20`,
/// display arrays `uint8_t g_gram[128][8]` at `RAM + 0x1000`, `g_small_gram[128][4]` at
/// `RAM + 0x1400` and `g_page_gram[8][128]` at `RAM + 0x1600`, `uint32_t *g_wptr` at
/// `RAM + 0x24` (pointing at `g_word`) and the unsized `uint8_t g_tail[]` at `RAM + 0x1A00`.
pub fn sample_program() -> Program {
    let mut t = TypeTable::new();
    let u8_ = t.add(Type::Base {
        name: "unsigned char".into(),
        encoding: Encoding::Unsigned,
        size: 1,
    });
    let uint8 = t.add(Type::Typedef {
        name: "uint8_t".into(),
        target: u8_,
    });
    let u16_ = t.add(Type::Base {
        name: "short unsigned int".into(),
        encoding: Encoding::Unsigned,
        size: 2,
    });
    let u32_ = t.add(Type::Base {
        name: "unsigned int".into(),
        encoding: Encoding::Unsigned,
        size: 4,
    });
    let uint32 = t.add(Type::Typedef {
        name: "uint32_t".into(),
        target: u32_,
    });
    let i8_ = t.add(Type::Base {
        name: "signed char".into(),
        encoding: Encoding::Signed,
        size: 1,
    });
    let sample = t.add(Type::Aggregate {
        kind: Aggregate::Struct,
        name: Some("sample".into()),
        size: 12,
        members: vec![
            Member {
                name: Some("a".into()),
                ty: uint8,
                offset: 0,
                bits: None,
            },
            Member {
                name: Some("b".into()),
                ty: u16_,
                offset: 2,
                bits: None,
            },
            Member {
                name: Some("c".into()),
                ty: uint32,
                offset: 4,
                bits: None,
            },
            Member {
                name: Some("ready".into()),
                ty: u32_,
                offset: 8,
                bits: Some(BitField { offset: 0, size: 1 }),
            },
            Member {
                name: Some("mode".into()),
                ty: u32_,
                offset: 8,
                bits: Some(BitField { offset: 1, size: 3 }),
            },
            Member {
                name: Some("delta".into()),
                ty: i8_,
                offset: 8,
                bits: Some(BitField { offset: 4, size: 4 }),
            },
        ],
    });
    let ptr = t.add(Type::Pointer {
        target: sample,
        size: 4,
    });
    let mut grid = |outer: u64, inner: u64| {
        let row = t.add(Type::Array {
            element: uint8,
            count: Some(inner),
        });
        t.add(Type::Array {
            element: row,
            count: Some(outer),
        })
    };
    let gram = grid(128, 8);
    let small_gram = grid(128, 4);
    let page_gram = grid(8, 128);
    let wptr = t.add(Type::Pointer {
        target: uint32,
        size: 4,
    });
    let tail = t.add(Type::Array {
        element: uint8,
        count: None,
    });
    let flat_fb = t.add(Type::Array {
        element: uint8,
        count: Some(1024),
    });
    let global = |name: &str, address: u32, ty| Variable {
        name: name.into(),
        address,
        ty,
        file: Some("App/oled.c".into()),
        function: None,
        external: true,
    };
    let variables = vec![
        Variable {
            name: "g_word".into(),
            address: RAM + 0x10,
            ty: uint32,
            file: Some("App/main.c".into()),
            function: None,
            external: true,
        },
        Variable {
            name: "g_ptr".into(),
            address: RAM + 0x20,
            ty: ptr,
            file: Some("App/main.c".into()),
            function: None,
            external: true,
        },
        Variable {
            name: "g_sample".into(),
            address: RAM + 0x40,
            ty: sample,
            file: Some("App/main.c".into()),
            function: None,
            external: true,
        },
        Variable {
            name: "g_flash".into(),
            address: FLASH + 0x100,
            ty: uint32,
            file: Some("App/main.c".into()),
            function: None,
            external: true,
        },
        global("g_gram", RAM + 0x1000, gram),
        global("g_small_gram", RAM + 0x1400, small_gram),
        global("g_page_gram", RAM + 0x1600, page_gram),
        global("g_flash_gram", FLASH + 0x1000, gram),
        global("g_flash_fb", FLASH + 0x2000, flat_fb),
        global("g_wptr", RAM + 0x24, wptr),
        global("g_tail", RAM + 0x1A00, tail),
    ];
    Program::new(t, variables)
}

/// Fake memory for [`sample_program`].
pub fn sample_regions() -> Vec<(u32, Vec<u8>)> {
    let mut ram = vec![0u8; RAM_SIZE as usize];
    ram[0x10..0x14].copy_from_slice(&0xdead_beef_u32.to_le_bytes());
    ram[0x20..0x24].copy_from_slice(&(RAM + 0x40).to_le_bytes());
    ram[0x24..0x28].copy_from_slice(&(RAM + 0x10).to_le_bytes());
    ram[0x40] = 0x12;
    ram[0x42..0x44].copy_from_slice(&0xbeef_u16.to_le_bytes());
    ram[0x44..0x48].copy_from_slice(&123_456_u32.to_le_bytes());
    ram[0x48] = 0b1101_1011;
    let mut flash = vec![0xffu8; FLASH_SIZE as usize];
    flash[0x100..0x104].copy_from_slice(&7_u32.to_le_bytes());
    vec![(RAM, ram), (FLASH, flash)]
}

pub fn attach(mock: &MockOpenOcd) -> Session {
    Session::attach(mock.address(), memory(), Duration::from_secs(2)).expect("attach")
}

/// Every command the mock saw must be on the observation whitelist.
pub fn assert_whitelisted(mock: &MockOpenOcd) {
    let mem = memory();
    for command in mock.commands() {
        assert!(
            check_command(&command, &mem).is_ok(),
            "command outside the whitelist reached OpenOCD: {command}"
        );
        for word in [
            "halt",
            "reset",
            "program",
            "flash",
            "mww",
            "resume",
            "step",
            "load_image",
        ] {
            assert!(
                !command.split(' ').any(|t| t == word),
                "forbidden word {word} in {command}"
            );
        }
    }
}

fn gcc() -> Result<PathBuf, String> {
    let root = std::env::var_os("NODU_STM32_TOOLKIT_DEV").ok_or("NODU_STM32_TOOLKIT_DEV 未设置")?;
    let name = if cfg!(windows) {
        "arm-none-eabi-gcc.exe"
    } else {
        "arm-none-eabi-gcc"
    };
    let gcc = PathBuf::from(root).join("arm-gnu").join("bin").join(name);
    if gcc.is_file() {
        Ok(gcc)
    } else {
        Err(format!("{} 不存在", gcc.display()))
    }
}

fn build_fixture() -> Result<Vec<u8>, String> {
    let gcc = gcc()?;
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let elf = dir.path().join("fixture.elf");
    let output = std::process::Command::new(&gcc)
        .args([
            "-std=gnu11",
            "-g3",
            "-O0",
            "-mcpu=cortex-m3",
            "-mthumb",
            "-nostdlib",
            "-ffreestanding",
            "-fno-common",
            "-Wall",
            "-Werror",
        ])
        .arg("-Wl,--no-warn-rwx-segments")
        .arg("-T")
        .arg(fixtures.join("probe.ld"))
        .arg("-o")
        .arg(&elf)
        .arg(fixtures.join("probe_main.c"))
        .arg(fixtures.join("probe_aux.c"))
        .output()
        .map_err(|e| format!("无法运行 {}：{e}", gcc.display()))?;
    if !output.status.success() {
        return Err(format!(
            "夹具编译失败：{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    std::fs::read(&elf).map_err(|e| e.to_string())
}

/// The fixture ELF compiled with the toolkit GCC, or `None` (reason printed) without it.
pub fn fixture() -> Option<&'static Firmware> {
    static FIXTURE: OnceLock<Result<Firmware, String>> = OnceLock::new();
    let built = FIXTURE.get_or_init(|| {
        let bytes = build_fixture()?;
        Firmware::parse(&bytes).map_err(|e| e.message)
    });
    match built {
        Ok(firmware) => Some(firmware),
        Err(reason) => {
            eprintln!("跳过夹具 ELF 用例：{reason}");
            None
        }
    }
}

/// Mock memory holding what the fixture image places in RAM and Flash at reset.
pub fn fixture_regions(firmware: &Firmware) -> Vec<(u32, Vec<u8>)> {
    let mut ram = vec![0u8; RAM_SIZE as usize];
    let mut flash = vec![0xffu8; FLASH_SIZE as usize];
    for section in firmware.sections() {
        let bytes = firmware
            .initial_bytes(section.address, section.size)
            .expect("section bytes");
        let target = if Region::new(RAM, RAM_SIZE).contains(u64::from(section.address)) {
            (&mut ram, RAM)
        } else {
            (&mut flash, FLASH)
        };
        let offset = (section.address - target.1) as usize;
        target.0[offset..offset + bytes.len()].copy_from_slice(&bytes);
    }
    for segment in firmware.segments() {
        if Region::new(FLASH, FLASH_SIZE).contains(u64::from(segment.address)) {
            let offset = (segment.address - FLASH) as usize;
            flash[offset..offset + segment.data.len()].copy_from_slice(&segment.data);
        }
    }
    vec![(RAM, ram), (FLASH, flash)]
}
