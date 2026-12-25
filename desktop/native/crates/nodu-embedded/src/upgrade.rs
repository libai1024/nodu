// SPDX-License-Identifier: MIT
//! Build files version (contracts §2) and "upgrade build files" (§3.1).
//!
//! Nodu owns three files it copies verbatim from `templates/common`. A file is
//! unmodified when its digest equals the one recorded in `nodu.lock.json` or
//! any shipped template version (`templates.json` → `buildFiles`, computed
//! from the template history). Unmodified files are replaced; edited files are
//! kept and the new version is written to `.nodu/upgrade/<path>` instead.

use std::fs;
use std::path::Path;

use regex::Regex;
use serde_json::{Value, json};

use crate::catalog::Catalog;
use crate::manifest;
use crate::project::Project;
use crate::proto::{Failure, Outcome};
use crate::util::{
    ensure_parent_in_project as ensure_parent_in_project_with_code, read_json, sha256_hex,
    write_in_project as write_in_project_with_code,
    write_json_in_project as write_json_in_project_with_code,
};

/// Whether `upgrade` previews build-file actions or writes them to disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeMode {
    /// Dry-run preview without modifying the project directory.
    Preview,
    /// Apply build-file replacements/proposals and update `nodu.lock.json`.
    Apply,
}

pub const MANAGED: [&str; 3] = [
    "cmake/nodu.cmake",
    "cmake/arm-gcc.cmake",
    "CMakePresets.json",
];
pub const LATEST: u64 = 2;
const HAL72: &str = "nodu-hal-f103-72mhz-v1";

/// `set(NODU_BUILD_FILES <n>)` right after the first line; absent means version 1.
pub fn version_of(text: &str) -> u64 {
    let marker = Regex::new(r"^\s*set\(NODU_BUILD_FILES\s+(\d+)\)\s*$").expect("regex");
    text.lines()
        .take(4)
        .find_map(|line| marker.captures(line).and_then(|c| c[1].parse().ok()))
        .unwrap_or(1)
}

/// Version of the project's `cmake/nodu.cmake`; `None` when it has none (external CMake).
pub fn version(root: &Path) -> Option<u64> {
    fs::read_to_string(root.join("cmake/nodu.cmake"))
        .ok()
        .map(|text| version_of(&text))
}

pub fn has_preset(root: &Path, name: &str) -> bool {
    read_json(&root.join("CMakePresets.json")).is_ok_and(|presets| {
        presets["configurePresets"]
            .as_array()
            .is_some_and(|p| p.iter().any(|p| p["name"] == name))
            && presets["buildPresets"]
                .as_array()
                .is_some_and(|p| p.iter().any(|p| p["name"] == name))
    })
}

fn outdated(project: &Project, manifest: &Value) -> Vec<&'static str> {
    let version = version(&project.root).unwrap_or(1);
    manifest::v2_features(manifest)
        .into_iter()
        .filter(|feature| {
            version < LATEST
                || (*feature == "size-debug" && !has_preset(&project.root, "size-debug"))
        })
        .collect()
}

/// Fail when `manifest` (the project's, or one about to be saved) needs newer build files.
///
/// # Errors
///
/// Returns `badManifest` if `project` is an external `CMake` project using unsupported v2 build
/// fields, or `buildFilesOutdated` if `manifest` uses v2 features requiring newer Nodu build files
/// or presets.
pub fn require(project: &Project, manifest: &Value) -> Outcome<()> {
    if project.is_external() {
        let unsupported: Vec<&str> = manifest::v2_features(manifest)
            .into_iter()
            .filter(|f| ["build.libraries", "build.includeDirs", "size-debug"].contains(f))
            .collect();
        if !unsupported.is_empty() {
            return Err(Failure::new(
                "badManifest",
                format!(
                    "外部 CMake 工程使用自己的构建脚本，不支持 {}。请在工程的 CMakeLists.txt 中直接配置。",
                    unsupported.join("、")
                ),
            ));
        }
        return Ok(());
    }
    let cur_version = version(&project.root);
    let missing = outdated(project, manifest);
    if missing.is_empty() {
        return Ok(());
    }
    if cur_version.unwrap_or(1) >= LATEST && missing == ["size-debug"] {
        return Err(Failure::new(
            "buildFilesOutdated",
            "构建文件已是版本 2，需要手动合并 .nodu/upgrade/CMakePresets.json（如尚未生成提案文件，请先运行 nodu upgrade --apply）。",
        )
        .with_detail(json!({"features": missing, "version": cur_version, "latest": LATEST})));
    }
    Err(Failure::new("buildFilesOutdated", format!(
        "nodu.json 用到了 {}，需要新版构建文件。请先在工程设置中“升级构建文件”（命令行：nodu upgrade --apply）。", missing.join("、")))
        .with_detail(json!({"features": missing, "version": cur_version, "latest": LATEST})))
}

fn refusal(project: &Project) -> Option<String> {
    if project.is_external() {
        return Some("外部 CMake 工程使用自己的构建脚本，没有可升级的 Nodu 构建文件。".into());
    }
    if project
        .manifest
        .pointer("/build/sourceOnly")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Some("当前工程仅记录芯片型号，没有 Nodu 构建文件。".into());
    }
    match project
        .manifest
        .pointer("/build/adapter")
        .and_then(Value::as_str)
    {
        None | Some(HAL72) => None,
        Some(adapter) => Some(format!(
            "联动配置 {adapter} 按自己的识别规则管理构建文件，暂不支持自动升级。"
        )),
    }
}

fn build_files_index(catalog: &Catalog) -> Value {
    read_json(&catalog.root.join("templates/templates.json"))
        .map_or(Value::Null, |index| index["buildFiles"].clone())
}

/// Digests of shipped template versions of `path` (LF and CRLF checkouts both count).
fn known_digests(catalog: &Catalog, path: &str) -> Vec<String> {
    build_files_index(catalog)
        .pointer("/files")
        .and_then(|files| files.get(path))
        .and_then(Value::as_object)
        .map(|versions| {
            versions
                .values()
                .filter_map(Value::as_array)
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn digests(bytes: &[u8]) -> [String; 2] {
    let text = String::from_utf8_lossy(bytes);
    [
        sha256_hex(bytes),
        sha256_hex(text.replace("\r\n", "\n").as_bytes()),
    ]
}

struct Plan {
    path: &'static str,
    action: &'static str,
    current: Option<Vec<u8>>,
    latest: Vec<u8>,
}

fn plan(project: &Project, catalog: &Catalog) -> Outcome<Vec<Plan>> {
    let lock = read_json(&project.root.join("nodu.lock.json")).unwrap_or(Value::Null);
    let mut out = Vec::new();
    for path in MANAGED {
        let latest = fs::read(catalog.root.join("templates/common").join(path))
            .map_err(|e| Failure::io(&format!("读取模板 {path}"), &e))?;
        let current = fs::read(project.root.join(path)).ok();
        let action = match &current {
            None => "create",
            Some(current) if *current == latest => "current",
            Some(current) => {
                let mut known = known_digests(catalog, path);
                if let Some(recorded) = lock
                    .pointer("/template/files")
                    .and_then(|f| f.get(path))
                    .and_then(Value::as_str)
                {
                    known.push(recorded.to_string());
                }
                if digests(current).iter().any(|d| known.contains(d)) {
                    "replace"
                } else {
                    "keepModified"
                }
            }
        };
        out.push(Plan {
            path,
            action,
            current,
            latest,
        });
    }
    Ok(out)
}

/// `openProject.buildFiles`.
pub fn status(project: &Project, catalog: &Catalog) -> Value {
    let version = version(&project.root);
    let features = outdated(project, &project.manifest);
    if let Some(reason) = refusal(project) {
        return json!({"version": version, "latest": LATEST, "upgradable": false, "modified": [], "outdated": [], "reason": reason});
    }
    let plans = plan(project, catalog).unwrap_or_default();
    json!({
        "version": version, "latest": LATEST,
        "upgradable": plans.iter().any(|p| p.action == "replace" || p.action == "create"),
        "modified": plans.iter().filter(|p| p.action == "keepModified").map(|p| p.path).collect::<Vec<_>>(),
        "outdated": features,
    })
}

/// One sentence per replaced file whose new version compiles differently (`templates.json` → `buildFiles.notes`).
fn notes(catalog: &Catalog, plans: &[Plan]) -> Vec<String> {
    let index = build_files_index(catalog);
    let mut out = Vec::new();
    for note in index["notes"].as_array().into_iter().flatten() {
        let applies = plans.iter().any(|p| {
            p.action == "replace"
                && note["path"] == p.path
                && p.current.as_deref().is_some_and(|current| {
                    digests(current).iter().any(|d| {
                        note["from"]
                            .as_array()
                            .is_some_and(|from| from.iter().any(|f| f == d))
                    })
                })
        });
        if let Some(text) = note["text"].as_str().filter(|_| applies) {
            out.push(text.to_string());
        }
    }
    out
}

fn ensure_parent_in_project(real_root: &Path, target: &Path, label: &str) -> Outcome<()> {
    ensure_parent_in_project_with_code(real_root, target, label, "upgradeConflict")
}

fn write_in_project(real_root: &Path, target: &Path, label: &str, data: &[u8]) -> Outcome<()> {
    write_in_project_with_code(real_root, target, label, "upgradeConflict", data)
}

fn write_json_in_project(
    real_root: &Path,
    target: &Path,
    label: &str,
    value: &Value,
) -> Outcome<()> {
    write_json_in_project_with_code(real_root, target, label, "upgradeConflict", value)
}

/// Previews or applies managed Nodu build-file upgrades for `project` from `catalog`.
///
/// # Errors
///
/// Returns `upgradeConflict` if `project` is not eligible for Nodu build-file upgrades or a target
/// path resolves through a symlink or outside `project.root`, `badManifest` if `nodu.json` is not
/// a JSON object, or `io` if reading templates or writing files fails.
pub fn upgrade(project: &Project, catalog: &Catalog, mode: UpgradeMode) -> Outcome<Value> {
    let apply = mode == UpgradeMode::Apply;
    if let Some(reason) = refusal(project) {
        return Err(Failure::new("upgradeConflict", reason));
    }
    let from = version(&project.root).unwrap_or(1);
    let plans = plan(project, catalog)?;
    let notes = notes(catalog, &plans);
    let files: Vec<Value> = plans
        .iter()
        .map(|p| {
            let mut file = json!({"path": p.path, "action": p.action});
            if p.action == "keepModified" {
                file["proposal"] = json!(format!(".nodu/upgrade/{}", p.path));
            }
            file
        })
        .collect();
    let planned_to = plans
        .iter()
        .find(|p| p.path == "cmake/nodu.cmake")
        .map_or(from, |p| {
            if p.action == "replace" || p.action == "create" {
                version_of(&String::from_utf8_lossy(&p.latest))
            } else {
                from
            }
        });
    let changes = plans.iter().any(|p| p.action != "current");
    if !apply || !changes {
        return Ok(
            json!({"from": from, "to": planned_to, "applied": false, "files": files, "notes": notes}),
        );
    }
    let real_root = fs::canonicalize(&project.root)
        .map_err(|e| Failure::io(&format!("打开工程目录 {}", project.root.display()), &e))?;
    let lock_path = real_root.join("nodu.lock.json");
    if fs::symlink_metadata(&lock_path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Failure::new(
            "upgradeConflict",
            "nodu.lock.json 是符号链接，拒绝写入。",
        ));
    }
    let mut lock = read_json(&lock_path).unwrap_or_else(|_| json!({"schema": 1}));
    for p in &plans {
        if p.action == "current" {
            continue;
        }
        let (target, label) = if p.action == "keepModified" {
            (
                real_root.join(".nodu").join("upgrade").join(p.path),
                format!(".nodu/upgrade/{}", p.path),
            )
        } else {
            (real_root.join(p.path), p.path.to_string())
        };
        if p.action == "create" && real_root.join(p.path).exists() {
            return Err(Failure::new(
                "upgradeConflict",
                format!("{} 在升级过程中被创建，已停止。请重新预览。", p.path),
            ));
        }
        write_in_project(&real_root, &target, &label, &p.latest)?;
        if p.action != "keepModified" {
            if !lock["template"].is_object() {
                lock["template"] = json!({});
            }
            if !lock["template"]["files"].is_object() {
                lock["template"]["files"] = json!({});
            }
            lock["template"]["files"][p.path] = json!(sha256_hex(&p.latest));
        }
    }
    let to = version(&real_root).unwrap_or(from);
    if !lock["template"].is_object() {
        lock["template"] = json!({});
    }
    lock["template"]["buildFiles"] = json!(to);
    write_json_in_project(&real_root, &lock_path, "nodu.lock.json", &lock)?;
    if to >= LATEST {
        let manifest_path = real_root.join("nodu.json");
        ensure_parent_in_project(&real_root, &manifest_path, "nodu.json")?;
        let mut manifest = read_json(&manifest_path)?;
        let obj = manifest
            .as_object_mut()
            .ok_or_else(|| Failure::new("badManifest", "nodu.json 不是有效的 JSON 对象。"))?;
        obj.insert("schema".into(), json!(to));
        write_json_in_project(&real_root, &manifest_path, "nodu.json", &manifest)?;
    }
    // The next build reconfigures from scratch with the new toolchain file and presets.
    let configure_stamp = real_root.join(".nodu/configure.json");
    if fs::symlink_metadata(real_root.join(".nodu")).is_ok_and(|m| !m.file_type().is_symlink()) {
        let _ = fs::remove_file(configure_stamp);
    }
    Ok(
        json!({"from": from, "to": to, "version": to, "applied": true, "files": files, "notes": notes}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::util::write_json;

    fn catalog() -> Catalog {
        Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        )
    }

    fn template(path: &str) -> Vec<u8> {
        fs::read(catalog().root.join("templates/common").join(path)).unwrap()
    }

    #[test]
    fn shipped_templates_are_the_latest_registered_version() {
        let index = read_json(&catalog().root.join("templates/templates.json")).unwrap();
        assert_eq!(index["buildFiles"]["latest"], LATEST);
        for path in MANAGED {
            let latest = index["buildFiles"]["files"][path][LATEST.to_string()]
                .as_array()
                .unwrap();
            assert!(
                latest.contains(&json!(sha256_hex(&template(path)))),
                "templates.json lacks the current digest of {path}"
            );
            assert!(
                index["buildFiles"]["files"][path]["1"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty()),
                "{path} history"
            );
        }
        assert_eq!(
            version_of(&String::from_utf8(template("cmake/nodu.cmake")).unwrap()),
            LATEST
        );
        assert_eq!(
            version_of("# old\nset(CMAKE_EXPORT_COMPILE_COMMANDS ON)\n"),
            1
        );
    }

    fn project(manifest: Value) -> (tempfile::TempDir, Project) {
        let temp = tempfile::tempdir().unwrap();
        let catalog = catalog();
        let project = Project {
            root: temp.path().to_path_buf(),
            manifest,
            chip: catalog.chip("STM32F103C8Tx").unwrap(),
            board: catalog.board("chip-f103c8").unwrap(),
        };
        (temp, project)
    }

    #[test]
    fn outdated_build_files_are_reported_for_v2_fields_only() {
        let (_temp, mut p) = project(json!({"build": {"preset": "debug"}}));
        fs::create_dir_all(p.root.join("cmake")).unwrap();
        fs::write(p.root.join("cmake/nodu.cmake"), "# v1\n").unwrap();
        require(&p, &p.manifest).unwrap();
        for manifest in [
            json!({"flash": {"reserveTailKiB": 1}}),
            json!({"build": {"preset": "size-debug"}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["x"]}]}}}),
        ] {
            let error = require(&p, &manifest).unwrap_err();
            assert_eq!(error.code, "buildFilesOutdated", "{manifest}");
        }
        fs::write(
            p.root.join("cmake/nodu.cmake"),
            template("cmake/nodu.cmake"),
        )
        .unwrap();
        fs::write(p.root.join("CMakePresets.json"), b"{\"configurePresets\":[{\"name\":\"debug\"}],\"buildPresets\":[{\"name\":\"debug\"}]}").unwrap();
        require(&p, &json!({"flash": {"reserveTailKiB": 1}})).unwrap();
        let preset_err = require(&p, &json!({"build": {"preset": "size-debug"}})).unwrap_err();
        assert_eq!(preset_err.code, "buildFilesOutdated");
        assert!(
            preset_err
                .message
                .contains("已是版本 2，需要手动合并 .nodu/upgrade/CMakePresets.json"),
            "{}",
            preset_err.message
        );
        fs::write(
            p.root.join("CMakePresets.json"),
            template("CMakePresets.json"),
        )
        .unwrap();
        require(&p, &json!({"build": {"preset": "size-debug"}})).unwrap();
        p.manifest = json!({"build": {"external": true}});
        assert_eq!(
            require(
                &p,
                &json!({"build": {"external": true, "libraries": {"scan": ["Lib"]}}})
            )
            .unwrap_err()
            .code,
            "badManifest"
        );
        require(
            &p,
            &json!({"build": {"external": true}, "flash": {"reserveTailKiB": 1}}),
        )
        .unwrap();
    }

    #[test]
    fn upgrade_replaces_known_files_keeps_edits_and_previews_without_writing() {
        let (_temp, p) =
            project(json!({"schema": 1, "kind": "stm32-hal", "build": {"preset": "debug"}}));
        let old_cmake = "# Nodu 的 STM32 HAL 构建规则。\nset(CMAKE_C_STANDARD 11)\n";
        fs::create_dir_all(p.root.join("cmake")).unwrap();
        fs::write(p.root.join("cmake/nodu.cmake"), old_cmake).unwrap();
        fs::write(
            p.root.join("cmake/arm-gcc.cmake"),
            "# edited by the student\n",
        )
        .unwrap();
        write_json(&p.root.join("nodu.json"), &p.manifest).unwrap();
        write_json(&p.root.join("nodu.lock.json"), &json!({"schema": 1, "template": {"files": {"cmake/nodu.cmake": sha256_hex(old_cmake.as_bytes())}}})).unwrap();
        let preview = upgrade(&p, &catalog(), UpgradeMode::Preview).unwrap();
        assert_eq!(preview["applied"], false);
        assert_eq!(preview["from"], 1);
        assert_eq!(
            preview["notes"],
            json!([]),
            "a lock-recorded file that is not a known C11 template has no note"
        );
        let actions: Vec<(&str, &str)> = preview["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["path"].as_str().unwrap(), f["action"].as_str().unwrap()))
            .collect();
        assert_eq!(
            actions,
            [
                ("cmake/nodu.cmake", "replace"),
                ("cmake/arm-gcc.cmake", "keepModified"),
                ("CMakePresets.json", "create")
            ]
        );
        assert_eq!(
            fs::read_to_string(p.root.join("cmake/nodu.cmake")).unwrap(),
            old_cmake
        );
        assert!(!p.root.join(".nodu").exists());
        assert_eq!(
            status(&p, &catalog())["modified"],
            json!(["cmake/arm-gcc.cmake"])
        );
        assert_eq!(status(&p, &catalog())["upgradable"], true);

        let applied = upgrade(&p, &catalog(), UpgradeMode::Apply).unwrap();
        assert_eq!(
            (applied["applied"].as_bool(), applied["version"].as_u64()),
            (Some(true), Some(2))
        );
        assert_eq!(
            fs::read(p.root.join("cmake/nodu.cmake")).unwrap(),
            template("cmake/nodu.cmake")
        );
        assert_eq!(
            fs::read_to_string(p.root.join("cmake/arm-gcc.cmake")).unwrap(),
            "# edited by the student\n"
        );
        assert_eq!(
            fs::read(p.root.join(".nodu/upgrade/cmake/arm-gcc.cmake")).unwrap(),
            template("cmake/arm-gcc.cmake")
        );
        assert_eq!(
            applied["files"][1]["proposal"],
            ".nodu/upgrade/cmake/arm-gcc.cmake"
        );
        let lock = read_json(&p.root.join("nodu.lock.json")).unwrap();
        assert_eq!(
            lock["template"]["files"]["CMakePresets.json"],
            sha256_hex(&template("CMakePresets.json"))
        );
        assert!(
            lock["template"]["files"]
                .get("cmake/arm-gcc.cmake")
                .is_none()
        );
        assert_eq!(read_json(&p.root.join("nodu.json")).unwrap()["schema"], 2);

        let reopened = Project {
            manifest: read_json(&p.root.join("nodu.json")).unwrap(),
            ..p.clone()
        };
        let again = upgrade(&reopened, &catalog(), UpgradeMode::Apply).unwrap();
        let actions: Vec<&str> = again["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["action"].as_str().unwrap())
            .collect();
        assert_eq!(actions, ["current", "keepModified", "current"]);
        assert_eq!(status(&reopened, &catalog())["upgradable"], false);
    }

    #[test]
    fn notes_explain_compile_changes_of_the_oldest_templates() {
        let (_temp, p) =
            project(json!({"schema": 1, "kind": "stm32-hal", "build": {"preset": "debug"}}));
        fs::create_dir_all(p.root.join("cmake")).unwrap();
        let note = |text: &str| -> Vec<String> {
            fs::write(p.root.join("cmake/nodu.cmake"), text).unwrap();
            write_json(
                &p.root.join("nodu.lock.json"),
                &json!({"template": {"files": {"cmake/nodu.cmake": sha256_hex(text.as_bytes())}}}),
            )
            .unwrap();
            serde_json::from_value(
                upgrade(&p, &catalog(), UpgradeMode::Preview).unwrap()["notes"].clone(),
            )
            .unwrap()
        };
        assert!(note("# unknown but recorded\n").is_empty());
        let c11 = note(include_str!("../fixtures/nodu.c11.cmake"));
        assert_eq!(c11.len(), 1);
        assert!(c11[0].contains("C99") && c11[0].contains("GNU"), "{c11:?}");
        assert!(note(include_str!("../fixtures/nodu.v1.cmake")).is_empty());
        let index = read_json(&catalog().root.join("templates/templates.json")).unwrap();
        let notes = index["buildFiles"]["notes"].as_array().unwrap();
        assert!(
            notes
                .iter()
                .any(|n| n["text"].as_str().unwrap().contains("C99"))
        );
        let c11 = notes[0]["from"].as_array().unwrap();
        assert!(c11.contains(&json!(
            "c31b0c27a31eed536ac377defc20e4847fb28fc2ea027bd4c4dca9796d819abe"
        )));
        for note in notes {
            for digest in note["from"].as_array().unwrap() {
                assert!(
                    index["buildFiles"]["files"]["cmake/nodu.cmake"]["1"]
                        .as_array()
                        .unwrap()
                        .contains(digest),
                    "notes refer to registered versions"
                );
            }
        }
    }

    #[test]
    fn history_and_crlf_copies_count_as_unmodified_and_categories_are_checked() {
        let (_temp, mut p) = project(json!({"build": {"adapter": HAL72}}));
        fs::create_dir_all(p.root.join("cmake")).unwrap();
        let index = read_json(&catalog().root.join("templates/templates.json")).unwrap();
        let presets_v1 = include_str!("../fixtures/CMakePresets.v1.json");
        assert!(
            index["buildFiles"]["files"]["CMakePresets.json"]["1"]
                .as_array()
                .unwrap()
                .contains(&json!(sha256_hex(presets_v1.as_bytes())))
        );
        fs::write(
            p.root.join("cmake/nodu.cmake"),
            String::from_utf8(template("cmake/nodu.cmake"))
                .unwrap()
                .replace('\n', "\r\n"),
        )
        .unwrap();
        fs::write(
            p.root.join("CMakePresets.json"),
            presets_v1.replace('\n', "\r\n"),
        )
        .unwrap();
        fs::write(p.root.join("cmake/arm-gcc.cmake"), "unknown").unwrap();
        let actions = |p: &Project| {
            upgrade(p, &catalog(), UpgradeMode::Preview).unwrap()["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["action"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(actions(&p), ["replace", "keepModified", "replace"]);
        assert_eq!(
            upgrade(&p, &catalog(), UpgradeMode::Preview).unwrap()["notes"],
            json!([]),
            "9507ebe8 already used C99 without extensions"
        );
        for (manifest, code) in [
            (json!({"build": {"external": true}}), "upgradeConflict"),
            (
                json!({"build": {"adapter": "dacir-directory-v1", "external": true}}),
                "upgradeConflict",
            ),
            (json!({"build": {"adapter": "other-v9"}}), "upgradeConflict"),
            (json!({"build": {"sourceOnly": true}}), "upgradeConflict"),
        ] {
            p.manifest = manifest;
            assert_eq!(
                upgrade(&p, &catalog(), UpgradeMode::Apply)
                    .unwrap_err()
                    .code,
                code
            );
            assert_eq!(status(&p, &catalog())["upgradable"], false);
        }
        assert_eq!(
            fs::read_to_string(p.root.join("cmake/arm-gcc.cmake")).unwrap(),
            "unknown"
        );
    }

    #[test]
    fn upgrade_preserves_concurrent_manifest_edits_and_reports_actual_version() {
        let (_temp, p) =
            project(json!({"schema": 1, "kind": "stm32-hal", "build": {"preset": "debug"}}));
        fs::create_dir_all(p.root.join("cmake")).unwrap();
        // Modified v1 nodu.cmake stays at v1: both preview and apply report `to: 1`, and schema stays 1.
        fs::write(p.root.join("cmake/nodu.cmake"), "# student customized v1\n").unwrap();
        write_json(&p.root.join("nodu.json"), &json!({"schema": 1, "kind": "stm32-hal", "custom": "kept", "build": {"preset": "debug"}})).unwrap();
        let preview = upgrade(&p, &catalog(), UpgradeMode::Preview).unwrap();
        assert_eq!(
            (preview["from"].as_u64(), preview["to"].as_u64()),
            (Some(1), Some(1))
        );
        let kept_v1 = upgrade(&p, &catalog(), UpgradeMode::Apply).unwrap();
        assert_eq!(
            (
                kept_v1["from"].as_u64(),
                kept_v1["to"].as_u64(),
                kept_v1["version"].as_u64()
            ),
            (Some(1), Some(1), Some(1))
        );
        assert_eq!(read_json(&p.root.join("nodu.json")).unwrap()["schema"], 1);

        // Now nodu.cmake is a known v1 file while nodu.json gained new fields on disk after Project::open.
        let v1 = include_str!("../fixtures/nodu.v1.cmake");
        fs::write(p.root.join("cmake/nodu.cmake"), v1).unwrap();
        write_json(
            &p.root.join("nodu.json"),
            &json!({"schema": 1, "kind": "stm32-hal", "flash": {"reserveTailKiB": 2}, "debug": {"watch": ["uwTick"]}}),
        ).unwrap();
        let applied = upgrade(&p, &catalog(), UpgradeMode::Apply).unwrap();
        assert_eq!(
            (
                applied["from"].as_u64(),
                applied["to"].as_u64(),
                applied["version"].as_u64()
            ),
            (Some(1), Some(2), Some(2))
        );
        let disk = read_json(&p.root.join("nodu.json")).unwrap();
        assert_eq!(disk["schema"], 2);
        assert_eq!(
            disk["flash"]["reserveTailKiB"], 2,
            "concurrent manifest fields on disk are preserved"
        );
        assert_eq!(disk["debug"]["watch"], json!(["uwTick"]));
    }

    #[cfg(unix)]
    #[test]
    fn upgrade_refuses_symlinks_pointing_outside_the_project() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        let outside_cmake = outside.path().join("ext-cmake");
        let outside_nodu = outside.path().join("ext-nodu");
        fs::create_dir_all(&outside_cmake).unwrap();
        fs::create_dir_all(&outside_nodu).unwrap();

        // Case 1: `cmake` directory is a symlink outside the project.
        let (_t1, p1) = project(json!({"schema": 1, "kind": "stm32-hal"}));
        write_json(&p1.root.join("nodu.json"), &p1.manifest).unwrap();
        fs::write(
            outside_cmake.join("nodu.cmake"),
            include_str!("../fixtures/nodu.v1.cmake"),
        )
        .unwrap();
        symlink(&outside_cmake, p1.root.join("cmake")).unwrap();
        assert_eq!(
            upgrade(&p1, &catalog(), UpgradeMode::Apply)
                .unwrap_err()
                .code,
            "upgradeConflict"
        );
        assert_eq!(
            fs::read_to_string(outside_cmake.join("nodu.cmake")).unwrap(),
            include_str!("../fixtures/nodu.v1.cmake")
        );

        // Case 2: `.nodu` directory is a symlink outside the project (proposal write must not create dirs outside).
        let (_t2, p2) = project(json!({"schema": 1, "kind": "stm32-hal"}));
        fs::create_dir_all(p2.root.join("cmake")).unwrap();
        fs::write(p2.root.join("cmake/nodu.cmake"), "# modified\n").unwrap();
        write_json(&p2.root.join("nodu.json"), &p2.manifest).unwrap();
        symlink(&outside_nodu, p2.root.join(".nodu")).unwrap();
        assert_eq!(
            upgrade(&p2, &catalog(), UpgradeMode::Apply)
                .unwrap_err()
                .code,
            "upgradeConflict"
        );
        assert!(!outside_nodu.join("upgrade").exists());
    }

    #[test]
    fn template_and_hal72_digest_tables_only_grow_since_snapshot() {
        let cat = catalog();
        let index = read_json(&cat.root.join("templates/templates.json")).unwrap();
        let profiles_path = cat.root.join("../embedded-core/profiles.json");
        let profiles = read_json(&profiles_path).unwrap();

        let as_strings = |val: &Value| -> Vec<String> {
            match val {
                Value::String(s) => vec![s.clone()],
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
                _ => Vec::new(),
            }
        };

        // Every v2 digest registered in `templates.json` must also be accepted by `profiles.json` hal72,
        // and the previous wave's v2 `nodu.cmake` digest must remain in both tables.
        assert!(
            index["buildFiles"]["files"]["cmake/nodu.cmake"]["2"]
                .as_array()
                .unwrap()
                .contains(&json!(
                    "3bab72e3b1d3ddd73661010541dc8b5b349b6102cbe0fbdaaf7c4626efe28c0b"
                )),
            "previous v2 nodu.cmake digest must not be removed",
        );
        for path in MANAGED {
            let hal_list = as_strings(&profiles["hal72"][path]);
            assert!(
                hal_list.contains(&sha256_hex(&template(path))),
                "profiles.json hal72 lacks current {path}"
            );
            for v2 in index["buildFiles"]["files"][path]["2"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
            {
                assert!(
                    hal_list.contains(&v2.to_string()),
                    "profiles.json hal72 lacks v2 digest {v2} of {path}"
                );
            }
        }

        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        let snapshot = "refs/nodu/snapshots/2026-12-06-pre-field-feedback";
        let git_show = |rel: &str| -> Option<Vec<u8>> {
            let out = std::process::Command::new("git")
                .args(["show", &format!("{snapshot}:{rel}")])
                .current_dir(&repo_root)
                .output()
                .ok()?;
            out.status.success().then_some(out.stdout)
        };
        let Some(snap_profiles_bytes) =
            git_show("desktop/scope-extension/resources/embedded-core/profiles.json")
        else {
            eprintln!("skipping snapshot comparison: git or {snapshot} unavailable");
            return;
        };
        let snap_profiles: Value = serde_json::from_slice(&snap_profiles_bytes).unwrap();
        for (file, old_val) in snap_profiles["hal72"].as_object().unwrap() {
            let current = as_strings(&profiles["hal72"][file]);
            for digest in as_strings(old_val) {
                assert!(
                    current.contains(&digest),
                    "profiles.json hal72[{file}] lost snapshot digest {digest}"
                );
                if MANAGED.contains(&file.as_str()) {
                    assert!(
                        known_digests(&cat, file).contains(&digest),
                        "templates.json buildFiles[{file}] lacks snapshot digest {digest}"
                    );
                }
            }
        }
        if let Some(snap_templates_bytes) =
            git_show("desktop/scope-extension/resources/stm32/templates/templates.json")
        {
            let snap_templates: Value = serde_json::from_slice(&snap_templates_bytes).unwrap();
            if let Some(files) = snap_templates
                .pointer("/buildFiles/files")
                .and_then(Value::as_object)
            {
                for (file, versions) in files {
                    for (ver, arr) in versions.as_object().into_iter().flatten() {
                        let current = as_strings(&index["buildFiles"]["files"][file][ver]);
                        for digest in as_strings(arr) {
                            assert!(
                                current.contains(&digest),
                                "templates.json buildFiles[{file}][{ver}] lost snapshot digest {digest}"
                            );
                        }
                    }
                }
            }
        }
        for path in MANAGED {
            if let Some(bytes) = git_show(&format!(
                "desktop/scope-extension/resources/stm32/templates/common/{path}"
            )) {
                let lf = sha256_hex(
                    String::from_utf8_lossy(&bytes)
                        .replace("\r\n", "\n")
                        .as_bytes(),
                );
                assert!(
                    known_digests(&cat, path).contains(&lf),
                    "templates.json lacks snapshot {path} ({lf})"
                );
                assert!(
                    as_strings(&profiles["hal72"][path]).contains(&lf),
                    "profiles.json lacks snapshot {path} ({lf})"
                );
            }
        }
    }
}
