// SPDX-License-Identifier: MIT
//! Chip definitions, board packs and templates shipped in
//! `scope-extension/resources/stm32` (FUNCTIONAL-DESIGN §3).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::proto::{Failure, Outcome};
use crate::util::{read_json, sha256_file, str_field};

#[derive(Debug, Clone)]
pub struct Catalog {
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Chip {
    spec: nodu_target::TargetSpec,
    raw: Value,
}

impl Chip {
    /// Constructs a `Chip` from a parsed chip catalog JSON `Value`.
    ///
    /// # Errors
    ///
    /// Returns `badChip` if `raw` is not a valid target chip specification.
    pub fn from_value(raw: Value) -> Outcome<Self> {
        let spec = nodu_target::TargetSpec::from_chip_json_value(&raw)
            .map_err(|err| Failure::new("badChip", format!("芯片定义无效：{err}")))?;
        Ok(Self { spec, raw })
    }

    pub const fn spec(&self) -> &nodu_target::TargetSpec {
        &self.spec
    }

    pub const fn raw(&self) -> &Value {
        &self.raw
    }

    pub fn id(&self) -> &str {
        self.spec.id().as_str()
    }

    pub fn name(&self) -> &str {
        self.spec.name()
    }

    pub fn family(&self) -> &str {
        self.spec.family().legacy_code()
    }

    pub fn series(&self) -> &str {
        self.spec.series()
    }

    pub fn u64(&self, path: &[&str]) -> u64 {
        crate::util::u64_field(&self.raw, path).unwrap_or_default()
    }

    pub fn flash_base(&self) -> u64 {
        self.spec.flash_base()
    }

    pub fn flash_size(&self) -> u64 {
        self.spec.flash_size()
    }

    pub fn ram_base(&self) -> u64 {
        self.spec.main_ram().base()
    }

    pub fn ram_size(&self) -> u64 {
        self.spec.main_ram().size()
    }

    pub fn device_id(&self) -> u64 {
        u64::from(self.spec.identity().device_id())
    }

    pub fn reg(&self, name: &str) -> u64 {
        match name {
            "idcode" => self.spec.identity().idcode_address(),
            "flashSize" => self.spec.identity().flash_size_reg().unwrap_or(0),
            "uid" => self.spec.identity().uid_reg().unwrap_or(0),
            other => crate::util::u64_field(&self.raw, &["registers", other]).unwrap_or_default(),
        }
    }

    /// Returns the OpenOCD target script path configured for this chip.
    ///
    /// # Errors
    ///
    /// Returns `probeUnsupported` if the chip does not configure a supported OpenOCD target script.
    pub fn require_openocd_target(&self) -> Outcome<&str> {
        match self.spec.debug() {
            Some(debug) => Ok(debug.openocd_target()),
            None => Err(Failure::new(
                "probeUnsupported",
                self.spec
                    .debug_unavailable_reason()
                    .unwrap_or("当前目标芯片未配置受支持的 OpenOCD 目标脚本"),
            )),
        }
    }

    pub fn sdk_dir(&self) -> &str {
        self.spec.hal_pack().map_or_else(
            || str_field(&self.raw, &["sdk", "dir"]).unwrap_or_default(),
            nodu_target::HalPackSpec::dir,
        )
    }

    pub fn elf_cpu(&self) -> &str {
        self.spec
            .compile()
            .elf_cpu_name()
            .unwrap_or_else(|| str_field(&self.raw, &["elfCpu"]).unwrap_or_default())
    }

    /// Erase units touched by an image of `len` bytes at the flash base.
    pub fn erase_plan(&self, len: u64) -> Value {
        let effective = if len == 0
            && matches!(
                self.spec.flash(),
                nodu_target::FlashGeometry::UniformPages { .. }
            ) {
            1
        } else {
            len
        };
        if let Ok(plan) = self.spec.erase_plan(effective, None) {
            return plan.to_legacy_json();
        }
        // Whole-chip backup restore on over-provisioned dies (e.g. 128 KiB on F103C8) may exceed nominal flash_size.
        if let nodu_target::FlashGeometry::UniformPages { page_size, .. } = self.spec.flash() {
            let page = (*page_size).max(1);
            let count = len.div_ceil(page).max(1);
            let bytes = count * page;
            return json!({
                "unit": "page",
                "count": count,
                "bytes": bytes,
                "label": format!("{count} 页（{} KB）", bytes / 1024),
            });
        }
        self.spec
            .erase_plan(self.spec.flash_size(), None)
            .map_or_else(
                |_| json!({"unit": "sector", "count": 0, "bytes": 0, "label": "0 个扇区"}),
                |plan| plan.to_legacy_json(),
            )
    }
}

#[derive(Debug, Clone)]
pub struct Board {
    pub value: Value,
    pub dir: PathBuf,
}

impl Board {
    pub fn id(&self) -> &str {
        str_field(&self.value, &["id"]).unwrap_or_default()
    }
    pub fn version(&self) -> u64 {
        crate::util::u64_field(&self.value, &["version"]).unwrap_or(1)
    }
    pub fn reference(&self) -> String {
        format!("{}@{}", self.id(), self.version())
    }
    pub fn name(&self) -> &str {
        str_field(&self.value, &["name"]).unwrap_or_default()
    }
    pub fn mcu(&self) -> &str {
        str_field(&self.value, &["mcu"]).unwrap_or_default()
    }
    pub fn verified_led(&self) -> Option<&Value> {
        self.value.get("leds")?.as_array()?.iter().find(|led| {
            led.get("pin").is_some_and(Value::is_string)
                && led.get("verified").is_some_and(Value::is_string)
        })
    }
    pub fn has_debug_uart(&self) -> bool {
        self.value
            .pointer("/debugUart/instance")
            .is_some_and(Value::is_string)
    }
    pub fn stlink_speed(&self) -> u64 {
        crate::util::u64_field(&self.value, &["flash", "stlink", "speedKhz"]).unwrap_or(1000)
    }
    pub fn digest(&self) -> String {
        sha256_file(&self.dir.join("board.json")).unwrap_or_default()
    }
}

impl Catalog {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    fn safe_id(id: &str) -> Outcome<&str> {
        if id.is_empty()
            || id.len() > 64
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(Failure::new("badRequest", format!("无效的标识：{id}")));
        }
        Ok(id)
    }

    /// Loads the chip definition named `id` from `chips/<id>.json`.
    ///
    /// # Errors
    ///
    /// Returns `badRequest` if `id` is unsafe, `unknownChip` if the chip file does not exist, or
    /// an error if reading or parsing the chip JSON fails.
    pub fn chip(&self, id: &str) -> Outcome<Chip> {
        let id = Self::safe_id(id)?;
        let path = self.root.join("chips").join(format!("{id}.json"));
        if !path.is_file() {
            return Err(Failure::new(
                "unknownChip",
                format!("Nodu 不支持芯片 {id}。"),
            ));
        }
        Chip::from_value(read_json(&path)?)
    }

    /// `id@version`; a missing version means the newest one shipped.
    ///
    /// # Errors
    ///
    /// Returns `badRequest` if the board identifier or version in `reference` is malformed,
    /// `unknownBoard` if no matching board pack exists, or an error if reading `board.json` fails.
    pub fn board(&self, reference: &str) -> Outcome<Board> {
        let (id, version) = reference
            .split_once('@')
            .map_or((reference, None), |(i, v)| (i, Some(v)));
        let id = Self::safe_id(id)?;
        let base = self.root.join("boards").join(id);
        let version = match version {
            Some(v) if v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty() => v.to_string(),
            Some(_) => {
                return Err(Failure::new(
                    "badRequest",
                    format!("无效的板卡包版本：{reference}"),
                ));
            }
            None => std::fs::read_dir(&base)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
                .max()
                .map(|v| v.to_string())
                .ok_or_else(|| Failure::new("unknownBoard", format!("找不到板卡包 {id}。")))?,
        };
        let dir = base.join(&version);
        if !dir.join("board.json").is_file() {
            return Err(Failure::new(
                "unknownBoard",
                format!("找不到板卡包 {reference}。"),
            ));
        }
        Ok(Board {
            value: read_json(&dir.join("board.json"))?,
            dir,
        })
    }

    /// Loads the template entries from `templates/templates.json`.
    ///
    /// # Errors
    ///
    /// Returns an error if `templates/templates.json` cannot be read or parsed as JSON.
    pub fn templates(&self) -> Outcome<Vec<Value>> {
        let index = read_json(&self.root.join("templates/templates.json"))?;
        Ok(index
            .get("templates")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    pub fn hal_modules(&self) -> Vec<String> {
        read_json(&self.root.join("templates/templates.json"))
            .ok()
            .and_then(|v| v.get("halModules").cloned())
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// Everything the new-project wizard shows: boards with their chip and
    /// which templates their verified facts allow.
    ///
    /// # Errors
    ///
    /// Returns an error if reading `templates/templates.json`, enumerating `boards/`, or loading
    /// any referenced board pack or chip definition fails.
    pub fn listing(&self) -> Outcome<Value> {
        let templates = self.templates()?;
        let mut boards = Vec::new();
        let mut ids: Vec<String> = std::fs::read_dir(self.root.join("boards"))
            .map_err(|e| Failure::io("读取板卡包", &e))?
            .filter_map(|e| e.ok()?.file_name().to_str().map(str::to_string))
            .filter(|n| !n.starts_with('.'))
            .collect();
        ids.sort();
        for id in ids {
            let board = self.board(&id)?;
            let chip = self.chip(board.mcu())?;
            let offered: Vec<&str> = board
                .value
                .get("templates")
                .and_then(Value::as_array)
                .map(|t| t.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let options: Vec<Value> = templates
                .iter()
                .filter(|t| offered.contains(&str_field(t, &["id"]).unwrap_or_default()))
                .map(|t| {
                    let needs: Vec<&str> = t
                        .get("needs")
                        .and_then(Value::as_array)
                        .map(|n| n.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    let mut available = true;
                    let needs_input: Vec<String> = Vec::new();
                    let mut reason = Value::Null;
                    if needs.contains(&"debugUart") && !board.has_debug_uart() {
                        available = false;
                        reason = json!("板卡包没有调试串口");
                    }
                    if needs.contains(&"led") && board.verified_led().is_none() {
                        available = false;
                        reason = json!(
                            board
                                .value
                                .get("ledHint")
                                .cloned()
                                .unwrap_or(json!("需要填写 LED 引脚"))
                        );
                    }
                    json!({"id": t["id"], "name": t["name"], "description": t["description"],
                           "available": available, "needsInput": needs_input, "reason": reason})
                })
                .filter(|t| t["available"] == true)
                .collect();
            boards.push(json!({
                "id": board.id(), "version": board.version(), "reference": board.reference(),
                "name": board.name(), "description": board.value.get("description"),
                "mcu": chip.id(), "chipName": chip.name(), "core": chip.raw().get("core"),
                "flashKiB": chip.flash_size() / 1024, "ramKiB": chip.ram_size() / 1024,
                "gpioPorts": chip.raw().get("gpioPorts"),
                "debugUart": board.value.get("debugUart"), "led": board.verified_led(),
                "boot": board.value.get("boot"), "flash": board.value.get("flash"),
                "templates": options,
            }));
        }
        Ok(json!({"boards": boards}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn catalog() -> Catalog {
        Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        )
    }

    #[test]
    fn shipped_packs_load_and_list() {
        let listing = catalog().listing().expect("listing");
        let boards = listing["boards"].as_array().expect("boards");
        assert!(boards.iter().any(|b| b["mcu"] == "STM32F103C8Tx"));
        assert!(boards.iter().any(|b| b["mcu"] == "STM32F407ZGTx"));
        // Unknown board wiring must never be guessed by the wizard.
        for board in boards.iter().filter(|b| b["led"].is_null()) {
            assert!(
                !board["templates"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|t| t["id"] == "blink"),
                "{}",
                board["id"]
            );
        }
    }

    #[test]
    fn blink_is_offered_only_with_a_verified_led() {
        let temp = tempfile::tempdir().unwrap();
        let source = catalog().root;
        fs::create_dir_all(temp.path().join("boards")).unwrap();
        fs::copy(
            source.join("diagnostics.zh-CN.json"),
            temp.path().join("diagnostics.zh-CN.json"),
        )
        .unwrap();
        for dir in ["chips", "templates"] {
            fs::create_dir_all(temp.path().join(dir)).unwrap();
        }
        fs::copy(
            source.join("templates/templates.json"),
            temp.path().join("templates/templates.json"),
        )
        .unwrap();
        for chip in ["STM32F103C8Tx", "STM32F407ZGTx"] {
            fs::copy(
                source.join("chips").join(format!("{chip}.json")),
                temp.path().join("chips").join(format!("{chip}.json")),
            )
            .unwrap();
        }
        let mut board = read_json(&source.join("boards/chip-f103c8/1/board.json")).unwrap();
        board["templates"] = json!(["empty", "uart-hello", "blink"]);
        let write = |id: &str, value: &Value| {
            let dir = temp.path().join("boards").join(id).join("1");
            fs::create_dir_all(&dir).unwrap();
            crate::util::write_json(&dir.join("board.json"), value).unwrap();
        };
        board["id"] = json!("unverified");
        board["leds"] = json!([{"pin": "PC13", "activeLow": true}]);
        write("unverified", &board);
        board["id"] = json!("verified");
        board["leds"] =
            json!([{"pin": "PC13", "activeLow": true, "verified": "2026-12-06 原理图"}]);
        write("verified", &board);
        let listing = Catalog::new(temp.path()).listing().unwrap();
        let offers = |id: &str| {
            listing["boards"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["id"] == id)
                .unwrap()["templates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == "blink")
        };
        assert!(!offers("unverified"));
        assert!(offers("verified"));
    }

    #[test]
    fn erase_plans() {
        let f4 = catalog().chip("STM32F407ZGTx").unwrap();
        assert_eq!(f4.erase_plan(3592)["label"], "第 0 扇区");
        assert_eq!(f4.erase_plan(70_000)["count"], 5);
        let f1 = catalog().chip("STM32F103C8Tx").unwrap();
        assert_eq!(f1.erase_plan(2624)["count"], 3);
    }

    #[test]
    fn rejects_path_like_ids() {
        assert!(catalog().board("../chips").is_err());
        assert!(catalog().chip("../../x").is_err());
    }

    #[test]
    fn gd32f303_require_openocd_target_fails_closed_with_reason() {
        let cat = catalog();
        let gd32 = cat.chip("GD32F303CCTx").expect("load GD32F303CCTx");
        let err = gd32
            .require_openocd_target()
            .expect_err("GD32F303CCTx must fail closed without an OpenOCD target script");
        assert_eq!(err.code, "probeUnsupported");
        assert_eq!(
            Some(err.message.as_str()),
            gd32.spec().debug_unavailable_reason()
        );
        assert!(err.message.contains("GD32F30x"), "{}", err.message);

        assert_eq!(
            cat.chip("STM32G474RETx")
                .expect("G474")
                .require_openocd_target()
                .expect("G474 openocd target"),
            "target/stm32g4x.cfg"
        );
        assert_eq!(
            cat.chip("STM32H743VITx")
                .expect("H743")
                .require_openocd_target()
                .expect("H743 openocd target"),
            "target/stm32h7x_dual_bank.cfg"
        );
    }
}
