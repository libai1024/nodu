// SPDX-License-Identifier: MIT
//! Firmware components (contracts §3.3, docs/stm32-components.md): `listComponents` and
//! `addComponent` driven by `resources/stm32/components/manifest.json`.
//!
//! Files get `{{PLACEHOLDER}}` substitution from the chosen options. A target that exists is
//! replaced only when its digest still equals what `nodu.lock.json` recorded (template files
//! or an earlier component install); otherwise it is kept and the new version is written to
//! `.nodu/components/<id>/<target>`. `edits` change a unique anchor in a user file. Each
//! install is recorded under `components.<id>` in `nodu.lock.json`. `apply: false` previews.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::project::Project;
use crate::proto::{Failure, Outcome, arg_bool, arg_str};
use crate::util::{
    check_path_in_project, ensure_parent_in_project, read_json, sha256_hex, write_in_project,
    write_json_in_project,
};

fn bad_manifest(message: impl Into<String>) -> Failure {
    Failure::new("componentManifest", message)
}

fn root(catalog: &Catalog) -> PathBuf {
    catalog.root.join("components")
}

fn manifest(catalog: &Catalog) -> Outcome<Value> {
    let manifest = read_json(&root(catalog).join("manifest.json"))?;
    if manifest["schema"] != 1 || !manifest["components"].is_array() {
        return Err(bad_manifest("组件清单格式不受支持。"));
    }
    Ok(manifest)
}

fn find<'a>(manifest: &'a Value, id: &str) -> Outcome<&'a Value> {
    manifest["components"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["id"] == id)
        .ok_or_else(|| Failure::new("componentUnknown", format!("没有名为 {id} 的组件。")))
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

fn lock_path(project: &Project) -> PathBuf {
    project.root.join("nodu.lock.json")
}

fn read_lock(project: &Project) -> Value {
    read_json(&lock_path(project)).unwrap_or_else(|_| json!({"schema": 1}))
}

fn digest_of(path: &Path) -> Option<String> {
    fs::read(path).ok().map(|bytes| sha256_hex(&bytes))
}

/// Digests the lock file records for `target`: the template, then every component install.
fn recorded(lock: &Value, target: &str) -> Vec<String> {
    let mut out: Vec<String> = lock
        .pointer("/template/files")
        .and_then(|f| f.get(target))
        .and_then(Value::as_str)
        .map(str::to_string)
        .into_iter()
        .collect();
    for component in lock["components"]
        .as_object()
        .into_iter()
        .flat_map(Map::values)
    {
        if let Some(digest) = component["files"].get(target).and_then(Value::as_str) {
            out.push(digest.to_string());
        }
    }
    out
}

/// Unmodified: the file (or its LF form) matches a recorded digest.
fn unmodified(bytes: &[u8], recorded: &[String]) -> bool {
    let lf = String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    let digests = [sha256_hex(bytes), sha256_hex(lf.as_bytes())];
    recorded.iter().any(|r| digests.contains(r))
}

fn safe_target(text: &str) -> Outcome<()> {
    crate::manifest::check_path(text, "组件文件").map_err(|f| bad_manifest(f.message))?;
    if text.starts_with(".nodu/") || text == "nodu.json" || text == "nodu.lock.json" {
        return Err(bad_manifest(format!("组件不能写入 {text}。")));
    }
    Ok(())
}

/// Every existing ancestor of `target` resolves inside the project without symlinks.
fn inside(real_root: &Path, target: &Path, label: &str) -> Outcome<()> {
    check_path_in_project(real_root, target, label, "badPath")
}

/// Placeholder texts, the effective option values and the components they require.
type Resolved = (Vec<(String, String)>, Map<String, Value>, BTreeSet<String>);

fn resolve_options(component: &Value, given: &Map<String, Value>) -> Outcome<Resolved> {
    let options = component["options"].as_array().cloned().unwrap_or_default();
    if let Some(unknown) = given
        .keys()
        .find(|key| !options.iter().any(|o| o["id"] == key.as_str()))
    {
        return Err(Failure::new(
            "badRequest",
            format!(
                "组件 {} 没有可选项 {unknown}。",
                component["id"].as_str().unwrap_or_default()
            ),
        ));
    }
    let mut text = Vec::new();
    let mut values = Map::new();
    let mut requires: BTreeSet<String> = strings(&component["requires"]).into_iter().collect();
    for option in &options {
        let id = option["id"].as_str().unwrap_or_default();
        let placeholder = option["placeholder"]
            .as_str()
            .ok_or_else(|| bad_manifest(format!("可选项 {id} 缺少 placeholder。")))?;
        let value = given
            .get(id)
            .cloned()
            .unwrap_or_else(|| option["default"].clone());
        let invalid = || Failure::new("badRequest", format!("可选项 {id} 的值 {value} 无效。"));
        let rendered = match option["type"].as_str() {
            Some("integer") => {
                let n = value.as_i64().ok_or_else(invalid)?;
                let (min, max) = (
                    option["min"].as_i64().unwrap_or(i64::MIN),
                    option["max"].as_i64().unwrap_or(i64::MAX),
                );
                if !(min..=max).contains(&n) {
                    return Err(Failure::new(
                        "badRequest",
                        format!("可选项 {id} 应在 {min}–{max} 之间。"),
                    ));
                }
                n.to_string()
            }
            Some("boolean") => {
                if value.as_bool().ok_or_else(invalid)? {
                    "1".into()
                } else {
                    "0".into()
                }
            }
            Some("enum") => {
                let choice = option["values"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|v| v["value"] == value)
                    .ok_or_else(invalid)?;
                requires.extend(strings(&choice["requires"]));
                choice["text"]
                    .as_str()
                    .ok_or_else(|| bad_manifest(format!("可选项 {id} 的取值缺少 text。")))?
                    .to_string()
            }
            _ => return Err(bad_manifest(format!("可选项 {id} 的类型不受支持。"))),
        };
        text.push((placeholder.to_string(), rendered));
        values.insert(id.to_string(), value);
    }
    Ok((text, values, requires))
}

fn substitute(source: &str, text: &[(String, String)]) -> Outcome<String> {
    let mut out = source.to_string();
    for (name, value) in text {
        out = out.replace(&format!("{{{{{name}}}}}"), value);
    }
    if let Some(left) = Regex::new(r"\{\{[A-Z][A-Z0-9_]*\}\}")
        .expect("regex")
        .find(&out)
    {
        return Err(bad_manifest(format!(
            "组件文件替换后仍有占位符 {}。",
            left.as_str()
        )));
    }
    Ok(out)
}

/// RFC 7386 JSON Merge Patch.
fn merge_patch(target: &mut Value, patch: &Value) {
    let Some(patch) = patch.as_object() else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(map) = target else {
        return;
    };
    for (key, value) in patch {
        if value.is_null() {
            map.remove(key);
        } else {
            merge_patch(map.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

/// Lists firmware components in `catalog` with installation and compatibility status for `project`.
///
/// # Errors
///
/// Returns an error if `components/manifest.json` cannot be read, is invalid JSON, or uses an
/// unsupported schema version.
pub fn list(catalog: &Catalog, project: &Project) -> Outcome<Value> {
    let manifest = manifest(catalog)?;
    let lock = read_lock(project);
    let family = project.chip.family();
    let components: Vec<Value> = manifest["components"].as_array().into_iter().flatten().map(|c| {
        let id = c["id"].as_str().unwrap_or_default();
        let record = lock.pointer(&format!("/components/{id}"));
        let modified = record.and_then(|r| r["files"].as_object()).is_some_and(|recorded_files| {
            c["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f["target"].as_str())
                .any(|target| {
                    recorded_files
                        .get(target)
                        .and_then(Value::as_str)
                        .is_none_or(|digest| digest_of(&project.root.join(target)).as_deref() != Some(digest))
                })
        });
        let families = strings(&c["families"]);
        let available = families.iter().any(|f| f == family);
        let options: Vec<Value> = c["options"].as_array().into_iter().flatten().map(|o| {
            let mut o = o.clone();
            if let Some(map) = o.as_object_mut() {
                map.remove("placeholder");
                if let Some(values) = map.get_mut("values").and_then(Value::as_array_mut) {
                    values.iter_mut().filter_map(Value::as_object_mut).for_each(|v| { v.remove("text"); });
                }
            }
            o
        }).collect();
        let mut entry = json!({"id": id, "version": c["version"], "name": c["name"], "description": c["description"],
            "installed": record.is_some(), "modified": modified, "available": available,
            "requires": c["requires"], "options": options, "notes": c["notes"]});
        if let Some(version) = record.map(|r| r["version"].clone()) {
            entry["installedVersion"] = version;
        }
        if !available {
            entry["reason"] = json!(format!("组件 {id} 只支持 {} 系列。", families.join("、").to_uppercase()));
        }
        entry
    }).collect();
    Ok(json!({"components": components}))
}

struct Planned {
    path: String,
    action: &'static str,
    content: String,
}

/// Previews (`apply: false`) or installs (`apply: true`) a firmware component into `project`.
///
/// # Errors
///
/// Returns an error if `args` or the component manifest is invalid, if the component is unknown
/// or unsupported on `project.chip`, if required components are missing, if any target path or
/// symlink escapes `project.root`, or if reading or writing project files fails.
pub fn add(catalog: &Catalog, project: &Project, args: &Value) -> Outcome<Value> {
    let manifest = manifest(catalog)?;
    let id = arg_str(args, "id")?;
    let apply = arg_bool(args, "apply");
    let component = find(&manifest, id)?;
    let version = component["version"]
        .as_u64()
        .ok_or_else(|| bad_manifest(format!("组件 {id} 缺少 version。")))?;
    if !strings(&component["families"])
        .iter()
        .any(|f| f == project.chip.family())
    {
        return Err(Failure::new(
            "componentUnsupported",
            format!("组件 {id} 不支持 {}。", project.chip.name()),
        ));
    }
    let given = match args.get("options") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(Failure::new("badRequest", "options 应为对象。")),
    };
    let (text, options, requires) = resolve_options(component, &given)?;
    let real_root = fs::canonicalize(&project.root)
        .map_err(|e| Failure::io(&format!("检查工程路径 {}", project.root.display()), &e))?;
    let lock_file = real_root.join("nodu.lock.json");
    if fs::symlink_metadata(&lock_file).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Failure::new(
            "badPath",
            "nodu.lock.json 是符号链接，拒绝访问。",
        ));
    }
    let lock = read_json(&lock_file).unwrap_or_else(|_| json!({"schema": 1}));
    let missing: Vec<String> = requires
        .iter()
        .filter(|r| r.as_str() != id && lock.pointer(&format!("/components/{r}")).is_none())
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(Failure::new(
            "componentRequires",
            format!("组件 {id} 需要先加入：{}。", missing.join("、")),
        )
        .with_detail(json!({"missing": missing})));
    }

    let mut planned = Vec::new();
    for file in component["files"].as_array().into_iter().flatten() {
        let source = file["source"]
            .as_str()
            .filter(|s| s.starts_with(&format!("{id}/{version}/")) && !s.contains(".."))
            .ok_or_else(|| bad_manifest(format!("组件 {id} 的文件来源无效。")))?;
        let target = file["target"]
            .as_str()
            .ok_or_else(|| bad_manifest(format!("组件 {id} 的文件缺少 target。")))?;
        safe_target(target)?;
        let raw = fs::read_to_string(root(catalog).join(source))
            .map_err(|e| Failure::io(&format!("读取组件文件 {source}"), &e))?;
        let content = substitute(&raw, &text)?;
        let path = real_root.join(target);
        inside(&real_root, &path, target)?;
        let action = match fs::read(&path) {
            Err(_) => "create",
            Ok(existing) if existing == content.as_bytes() => "current",
            Ok(existing) if unmodified(&existing, &recorded(&lock, target)) => "replace",
            Ok(_) => "keepModified",
        };
        planned.push(Planned {
            path: target.to_string(),
            action,
            content,
        });
    }

    let mut edits = Vec::new();
    for edit in component["edits"].as_array().into_iter().flatten() {
        let target = edit["target"]
            .as_str()
            .ok_or_else(|| bad_manifest(format!("组件 {id} 的修改缺少 target。")))?;
        safe_target(target)?;
        let (find, replace) = (
            edit["find"].as_str().unwrap_or_default(),
            edit["replace"].as_str().unwrap_or_default(),
        );
        let present = edit["present"].as_str().unwrap_or(replace);
        let path = real_root.join(target);
        inside(&real_root, &path, target)?;
        let raw = fs::read_to_string(&path).ok();
        let before = raw.as_deref().map(|r| r.replace("\r\n", "\n"));
        let (action, after) = match &before {
            Some(text) if !present.is_empty() && text.contains(present) => ("current", None),
            Some(text) if !find.is_empty() && text.matches(find).count() == 1 => {
                let changed = text.replacen(find, replace, 1);
                let crlf = raw.as_deref().is_some_and(|r| r.contains("\r\n"));
                (
                    "edit",
                    Some(if crlf {
                        changed.replace('\n', "\r\n")
                    } else {
                        changed
                    }),
                )
            }
            _ => ("manual", None),
        };
        edits.push((target.to_string(), action, after, edit["note"].clone()));
    }

    let patch = component
        .get("manifest")
        .filter(|m| m.as_object().is_some_and(|o| !o.is_empty()))
        .cloned();
    let edited_manifest = patch.as_ref().map(|patch| {
        let mut manifest = project.manifest.clone();
        merge_patch(&mut manifest, patch);
        manifest
    });
    if let Some(manifest) = &edited_manifest {
        crate::manifest::validate(manifest, &project.chip)?;
    }

    let mut files: Vec<Value> = planned
        .iter()
        .map(|p| {
            let mut entry = json!({"path": p.path, "action": p.action});
            if p.action == "keepModified" {
                entry["proposal"] = json!(format!(".nodu/components/{id}/{}", p.path));
            }
            entry
        })
        .collect();
    files.extend(edits.iter().map(|(path, action, _, note)| {
        let mut entry = json!({"path": path, "action": action});
        if *action == "manual" {
            entry["note"] = note.clone();
        }
        entry
    }));
    let result = |applied: bool| json!({"id": id, "version": version, "files": files, "applied": applied, "options": options, "notes": component["notes"]});
    if !apply {
        return Ok(result(false));
    }

    if fs::symlink_metadata(real_root.join(".nodu")).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Failure::new("badPath", ".nodu 是符号链接，拒绝写入。"));
    }

    let prev_files = lock
        .pointer(&format!("/components/{id}/files"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut digests = Map::new();
    for p in &planned {
        if p.action == "keepModified" {
            let target = real_root
                .join(".nodu")
                .join("components")
                .join(id)
                .join(&p.path);
            let label = format!(".nodu/components/{id}/{}", p.path);
            write_in_project(&real_root, &target, &label, "badPath", p.content.as_bytes())?;
            if let Some(existing) = prev_files.get(&p.path) {
                digests.insert(p.path.clone(), existing.clone());
            }
        } else {
            if p.action != "current" {
                let target = real_root.join(&p.path);
                write_in_project(
                    &real_root,
                    &target,
                    &p.path,
                    "badPath",
                    p.content.as_bytes(),
                )?;
            }
            digests.insert(p.path.clone(), json!(sha256_hex(p.content.as_bytes())));
        }
    }
    for (path, _, after, _) in &edits {
        if let Some(after) = after {
            write_in_project(
                &real_root,
                &real_root.join(path),
                path,
                "badPath",
                after.as_bytes(),
            )?;
        }
    }
    if let Some(patch) = &patch {
        let manifest_path = real_root.join("nodu.json");
        ensure_parent_in_project(&real_root, &manifest_path, "nodu.json", "badPath")?;
        let mut disk_manifest = read_json(&manifest_path)?;
        merge_patch(&mut disk_manifest, patch);
        crate::manifest::validate(&disk_manifest, &project.chip)?;
        write_json_in_project(
            &real_root,
            &manifest_path,
            "nodu.json",
            "badPath",
            &disk_manifest,
        )?;
    }
    let mut lock = lock;
    if !lock["components"].is_object() {
        lock["components"] = json!({});
    }
    lock["components"][id] = json!({"version": version, "options": options, "files": digests});
    write_json_in_project(&real_root, &lock_file, "nodu.lock.json", "badPath", &lock)?;
    Ok(result(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        )
    }

    fn project(chip: &str, board: &str) -> (tempfile::TempDir, Project) {
        let temp = tempfile::tempdir().unwrap();
        let catalog = catalog();
        let root = temp.path().to_path_buf();
        fs::write(
            root.join("nodu.json"),
            json!({"kind": "stm32-hal", "name": "t", "target": {"mcu": chip, "board": board}})
                .to_string(),
        )
        .unwrap();
        let project = Project::open(&root, &catalog).unwrap();
        (temp, project)
    }

    #[test]
    fn preview_writes_nothing_and_apply_records_the_lock() {
        let (_temp, p) = project("STM32F103C8Tx", "chip-f103c8@1");
        let preview = add(
            &catalog(),
            &p,
            &json!({"id": "rtt", "options": {"upSize": 256}, "apply": false}),
        )
        .unwrap();
        assert_eq!(preview["applied"], false);
        assert!(
            preview["files"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["action"] == "create")
        );
        assert!(!p.root.join("App/nodu_rtt.h").exists());
        let applied = add(
            &catalog(),
            &p,
            &json!({"id": "rtt", "options": {"upSize": 256}, "apply": true}),
        )
        .unwrap();
        assert_eq!(applied["options"]["upSize"], 256);
        let header = fs::read_to_string(p.root.join("App/nodu_rtt.h")).unwrap();
        assert!(header.contains("256") && !header.contains("{{"));
        let lock = read_lock(&p);
        assert_eq!(lock["components"]["rtt"]["version"], 1);
        assert_eq!(
            lock["components"]["rtt"]["files"]["App/nodu_rtt.h"],
            json!(sha256_hex(header.as_bytes()))
        );
        let listed = list(&catalog(), &p).unwrap();
        let rtt = listed["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "rtt")
            .unwrap()
            .clone();
        assert_eq!(
            (rtt["installed"].clone(), rtt["modified"].clone()),
            (json!(true), json!(false))
        );
        assert!(rtt["options"][0].get("placeholder").is_none());
        // Same options again: every file is current.
        let again = add(
            &catalog(),
            &p,
            &json!({"id": "rtt", "options": {"upSize": 256}, "apply": true}),
        )
        .unwrap();
        assert!(
            again["files"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["action"] == "current")
        );
        // Other options on unmodified files: replaced. A user edit on a file whose template
        // changes (`App/nodu_rtt.h` carries `NODU_RTT_UP_SIZE`) is kept with a proposal, and the
        // lock file keeps the previously installed digest instead of the unwritten proposal.
        let orig_h_digest = lock["components"]["rtt"]["files"]["App/nodu_rtt.h"].clone();
        fs::write(p.root.join("App/nodu_rtt.h"), "/* mine */\n").unwrap();
        let changed = add(
            &catalog(),
            &p,
            &json!({"id": "rtt", "options": {"upSize": 512}, "apply": true}),
        )
        .unwrap();
        let action = |path: &str| {
            changed["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["path"] == path)
                .unwrap()["action"]
                .clone()
        };
        assert_eq!(action("App/nodu_rtt.h"), "keepModified");
        assert_eq!(action("App/nodu_rtt.c"), "current");
        assert_eq!(
            fs::read_to_string(p.root.join("App/nodu_rtt.h")).unwrap(),
            "/* mine */\n"
        );
        let proposal_bytes = fs::read(p.root.join(".nodu/components/rtt/App/nodu_rtt.h")).unwrap();
        assert!(String::from_utf8_lossy(&proposal_bytes).contains("512"));
        let updated_lock = read_lock(&p);
        assert_eq!(
            updated_lock["components"]["rtt"]["files"]["App/nodu_rtt.h"], orig_h_digest,
            "keepModified must not overwrite nodu.lock.json with the unwritten template digest",
        );
        assert_ne!(
            updated_lock["components"]["rtt"]["files"]["App/nodu_rtt.h"],
            json!(sha256_hex(&proposal_bytes))
        );
        assert_eq!(
            list(&catalog(), &p).unwrap()["components"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == "rtt")
                .unwrap()["modified"],
            true
        );
    }

    #[cfg(unix)]
    #[test]
    fn add_component_and_lock_build_refuse_symlinks_escaping_the_project() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        let ext_nodu = outside.path().join("ext-nodu");
        let ext_app = outside.path().join("ext-app");
        fs::create_dir_all(&ext_nodu).unwrap();
        fs::create_dir_all(&ext_app).unwrap();

        // Case 1: `.nodu` symlink pointing outside the project is refused by both `lock_build` and `add`.
        let (_t1, p1) = project("STM32F103C8Tx", "chip-f103c8@1");
        fs::create_dir_all(p1.root.join("App")).unwrap();
        fs::write(p1.root.join("App/nodu_rtt.c"), "// user edit\n").unwrap();
        symlink(&ext_nodu, p1.root.join(".nodu")).unwrap();
        assert_eq!(crate::build::lock_build(&p1).unwrap_err().code, "badPath");
        assert_eq!(
            add(&catalog(), &p1, &json!({"id": "rtt", "apply": true}))
                .unwrap_err()
                .code,
            "badPath"
        );
        assert!(
            fs::read_dir(&ext_nodu).unwrap().next().is_none(),
            "nothing written outside the project"
        );

        // Case 2: `App` directory symlink pointing outside the project is refused even in preview.
        let (_t2, p2) = project("STM32F103C8Tx", "chip-f103c8@1");
        symlink(&ext_app, p2.root.join("App")).unwrap();
        assert_eq!(
            add(&catalog(), &p2, &json!({"id": "rtt", "apply": false}))
                .unwrap_err()
                .code,
            "badPath"
        );
        assert_eq!(
            add(&catalog(), &p2, &json!({"id": "rtt", "apply": true}))
                .unwrap_err()
                .code,
            "badPath"
        );
        assert!(fs::read_dir(&ext_app).unwrap().next().is_none());
    }

    #[test]
    fn options_requirements_and_families_are_checked() {
        let (_temp, p) = project("STM32F103C8Tx", "chip-f103c8@1");
        for (args, code) in [
            (json!({"id": "rtt", "options": {"upSize": 1}}), "badRequest"),
            (json!({"id": "rtt", "options": {"bogus": 1}}), "badRequest"),
            (
                json!({"id": "rtt", "options": {"mode": "never"}}),
                "badRequest",
            ),
            (
                json!({"id": "rtt", "options": {"printf": "lite"}}),
                "componentRequires",
            ),
            (json!({"id": "nope"}), "componentUnknown"),
        ] {
            assert_eq!(add(&catalog(), &p, &args).unwrap_err().code, code, "{args}");
        }
        add(&catalog(), &p, &json!({"id": "printf-lite", "apply": true})).unwrap();
        add(
            &catalog(),
            &p,
            &json!({"id": "rtt", "options": {"printf": "lite"}, "apply": true}),
        )
        .unwrap();
        let (_temp4, p4) = project("STM32F407ZGTx", "chip-f407zg@1");
        assert_eq!(
            add(&catalog(), &p4, &json!({"id": "clock-hse72"}))
                .unwrap_err()
                .code,
            "componentUnsupported"
        );
        assert_eq!(
            list(&catalog(), &p4).unwrap()["components"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == "clock-hse72")
                .unwrap()["available"],
            false
        );
    }

    #[test]
    fn edits_rewrite_the_legacy_anchor_once_and_keep_line_endings() {
        let (_temp, p) = project("STM32F103C8Tx", "chip-f103c8@1");
        let legacy = "#include \"main.h\"\r\n\r\nvoid NMI_Handler(void)\r\n{\r\n    while (1)\r\n    {\r\n    }\r\n}\r\n";
        fs::create_dir_all(p.root.join("Core/Src")).unwrap();
        fs::write(p.root.join("Core/Src/stm32f1xx_it.c"), legacy).unwrap();
        let first = add(&catalog(), &p, &json!({"id": "clock-hse72", "apply": true})).unwrap();
        let edit = first["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "Core/Src/stm32f1xx_it.c")
            .unwrap()
            .clone();
        assert_eq!(edit["action"], "edit");
        let text = fs::read_to_string(p.root.join("Core/Src/stm32f1xx_it.c")).unwrap();
        assert!(text.contains("HAL_RCC_NMI_IRQHandler();\r\n") && !text.contains("while (1)"));
        let second = add(
            &catalog(),
            &p,
            &json!({"id": "clock-hse72", "apply": false}),
        )
        .unwrap();
        assert_eq!(
            second["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["path"] == "Core/Src/stm32f1xx_it.c")
                .unwrap()["action"],
            "current"
        );
        fs::write(
            p.root.join("Core/Src/stm32f1xx_it.c"),
            "void NMI_Handler(void) { for (;;) {} }\n",
        )
        .unwrap();
        let manual = add(
            &catalog(),
            &p,
            &json!({"id": "clock-hse72", "apply": false}),
        )
        .unwrap();
        let entry = manual["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "Core/Src/stm32f1xx_it.c")
            .unwrap()
            .clone();
        assert_eq!(entry["action"], "manual");
        assert!(
            entry["note"]
                .as_str()
                .unwrap()
                .contains("HAL_RCC_NMI_IRQHandler")
        );
    }

    #[test]
    fn merge_patch_follows_rfc_7386() {
        let mut doc = json!({"a": {"b": 1, "c": 2}, "d": [1]});
        merge_patch(&mut doc, &json!({"a": {"b": null, "e": 3}, "d": {"x": 1}}));
        assert_eq!(doc, json!({"a": {"c": 2, "e": 3}, "d": {"x": 1}}));
    }
}
