// SPDX-License-Identifier: MIT
//! STM32 toolkit lookup and integrity (FUNCTIONAL-DESIGN §4).
//!
//! The Node backend passes the toolkit root (`--toolkit`); `NODU_STM32_TOOLKIT`
//! overrides it. `toolkit.json` lists every file with size and SHA-256. The
//! quick check compares sizes; the full check hashes everything once and the
//! result is cached in the user data directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::proto::{Failure, Outcome};
use crate::util::{read_json, sha256_file, str_field, write_json};

/// Depth of a toolkit integrity check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLevel {
    /// Verifies file presence and byte sizes only.
    Quick,
    /// Verifies presence, byte sizes, and SHA-256 digests of every file.
    Full,
}

#[derive(Debug, Clone)]
pub struct Toolkit {
    pub root: PathBuf,
    pub manifest: Value,
}

const EXE: &str = if cfg!(windows) { ".exe" } else { "" };

impl Toolkit {
    /// Opens the STM32 toolkit at `root` by reading `toolkit.json`.
    ///
    /// # Errors
    ///
    /// Returns `toolkitMissing` if `toolkit.json` does not exist under `root`, or an I/O or JSON
    /// parse error if `toolkit.json` cannot be read.
    pub fn open(root: &Path) -> Outcome<Self> {
        let manifest_path = root.join("toolkit.json");
        if !manifest_path.is_file() {
            return Err(Failure::new(
                "toolkitMissing",
                "找不到 STM32 工具包。重新安装 Nodu 可以修复；开发环境请运行 node scripts/build-toolkit.cjs。",
            )
            .with_detail(json!({"root": root.display().to_string()})));
        }
        let manifest = read_json(&manifest_path)?;
        Ok(Self {
            root: root.to_path_buf(),
            manifest,
        })
    }

    pub fn version(&self) -> &str {
        str_field(&self.manifest, &["version"]).unwrap_or("unknown")
    }

    pub fn tool(&self, component: &str, name: &str) -> PathBuf {
        self.root
            .join(component)
            .join("bin")
            .join(format!("{name}{EXE}"))
    }
    pub fn cmake(&self) -> PathBuf {
        self.tool("cmake", "cmake")
    }
    pub fn ninja(&self) -> PathBuf {
        self.tool("ninja", "ninja")
    }
    pub fn openocd(&self) -> PathBuf {
        self.tool("openocd", "openocd")
    }
    pub fn openocd_scripts(&self) -> PathBuf {
        self.root.join("openocd/share/openocd/scripts")
    }
    pub fn stm32flash(&self) -> PathBuf {
        self.tool("stm32flash", "stm32flash")
    }
    pub fn gcc_tool(&self, name: &str) -> PathBuf {
        self.tool("arm-gnu", &format!("arm-none-eabi-{name}"))
    }
    pub fn clangd(&self) -> PathBuf {
        self.tool("clangd", "clangd")
    }
    pub fn sdk(&self, dir: &str) -> PathBuf {
        self.root.join("sdk").join(dir)
    }

    /// Environment for tool child processes: only toolkit directories and the
    /// minimum system path, English messages, no inherited `CMAKE_*` settings.
    pub fn child_env(&self) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        let mut path: Vec<PathBuf> = ["cmake", "ninja", "arm-gnu", "openocd", "stm32flash"]
            .iter()
            .map(|c| self.root.join(c).join("bin"))
            .collect();
        if cfg!(windows) {
            if let Ok(root) = std::env::var("SystemRoot") {
                path.push(PathBuf::from(&root).join("System32"));
                path.push(PathBuf::from(root));
                env.insert(
                    "SystemRoot".into(),
                    std::env::var("SystemRoot").unwrap_or_default(),
                );
            }
        } else {
            path.push("/usr/bin".into());
            path.push("/bin".into());
        }
        let joined = std::env::join_paths(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        env.insert("PATH".into(), joined);
        env.insert("LC_ALL".into(), "C".into());
        env.insert("LANG".into(), "C".into());
        env.insert("SOURCE_DATE_EPOCH".into(), "0".into());
        env.insert("TZ".into(), "UTC".into());
        env.insert("NODU_STM32_TOOLKIT".into(), self.root.display().to_string());
        for key in [
            "HOME",
            "TMPDIR",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "LOCALAPPDATA",
        ] {
            if let Ok(value) = std::env::var(key) {
                env.insert(key.into(), value);
            }
        }
        env
    }

    fn files(&self) -> Vec<(String, u64, String)> {
        self.manifest
            .get("files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|f| {
                        Some((
                            f.get("path")?.as_str()?.to_string(),
                            f.get("size")?.as_u64()?,
                            f.get("sha256")?.as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn inventory(&self) -> Vec<Value> {
        let files = self.files();
        ["components", "sdk"].iter().flat_map(|group| {
            self.manifest[*group].as_object().into_iter().flat_map(|map| map.iter()).map(|(id, component)| {
                let prefix = format!("{}/", component["path"].as_str().unwrap_or(id));
                let members: Vec<_> = files.iter().filter(|(p, _, _)| p.starts_with(&prefix)).collect();
                let licenses: Vec<_> = members.iter().filter(|(p, _, _)| {
                    let name = p.rsplit('/').next().unwrap_or_default().to_ascii_uppercase();
                    name.starts_with("LICENSE") || name.starts_with("COPYING") || name.starts_with("NOTICE")
                }).map(|(p, _, _)| p).collect();
                let bytes: u64 = members.iter().filter_map(|(p, _, _)| std::fs::metadata(self.root.join(p)).ok().map(|m| m.len())).sum();
                json!({"id": id, "version": component["version"], "license": component["license"],
                    "bytes": bytes, "files": members.len(), "licenses": licenses})
            }).collect::<Vec<_>>()
        }).collect()
    }

    /// Reads the UTF-8 text of a toolkit component license file at `relative`.
    ///
    /// # Errors
    ///
    /// Returns `badRequest` if `relative` is not listed in the toolkit license inventory, resolves
    /// outside `self.root`, is not a regular file, or exceeds 1 MiB, or returns `io` if filesystem
    /// inspection or reading fails.
    pub fn license_text(&self, relative: &str) -> Outcome<Value> {
        let allowed = self.inventory().iter().any(|c| {
            c["licenses"]
                .as_array()
                .is_some_and(|a| a.iter().any(|p| p == relative))
        });
        if !allowed {
            return Err(Failure::new("badRequest", "不是工具包中的许可文件。"));
        }
        let root =
            std::fs::canonicalize(&self.root).map_err(|e| Failure::io("检查工具包路径", &e))?;
        let path = std::fs::canonicalize(self.root.join(relative))
            .map_err(|e| Failure::io("检查许可路径", &e))?;
        if !path.starts_with(root) || !path.is_file() {
            return Err(Failure::new("badRequest", "许可文件不在工具包中。"));
        }
        if std::fs::metadata(&path)
            .map_err(|e| Failure::io("检查许可大小", &e))?
            .len()
            > 1024 * 1024
        {
            return Err(Failure::new("badRequest", "许可文件超过 1 MiB。"));
        }
        let bytes = std::fs::read(&path).map_err(|e| Failure::io("读取许可", &e))?;
        if bytes.len() > 1024 * 1024 {
            return Err(Failure::new("badRequest", "许可文件超过 1 MiB。"));
        }
        Ok(json!({"text": String::from_utf8_lossy(&bytes)}))
    }

    /// Checks file sizes and optionally consults the last successful full check.
    ///
    /// [`CheckLevel::Full`] always hashes the files and updates the supplied cache.
    /// A quick check can reuse its timestamp when the installation, manifest and
    /// observed modification times match. This is a history hint, not a new hash check.
    pub fn check(&self, level: CheckLevel, cache: Option<&Path>) -> Value {
        let full = level == CheckLevel::Full;
        let files = self.files();
        // Same toolkit versions may ship different subsets. Bind the observations
        // to the parsed manifest, which fixes the ordered paths, sizes and digests.
        let mut state = cache
            .and_then(|_| serde_json::to_vec(&self.manifest).ok())
            .map(Sha256::new_with_prefix);
        let mut missing = Vec::new();
        let mut damaged = Vec::new();
        for (rel, size, sha) in &files {
            let path = self.root.join(rel);
            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() && meta.len() == *size => {
                    state = state.and_then(|mut state| {
                        let modified = meta
                            .modified()
                            .ok()?
                            .duration_since(std::time::UNIX_EPOCH)
                            .ok()?;
                        state.update(modified.as_nanos().to_le_bytes());
                        Some(state)
                    });
                    if full && sha256_file(&path).ok().as_deref() != Some(sha.as_str()) {
                        damaged.push(rel.clone());
                    }
                }
                Ok(_) => damaged.push(rel.clone()),
                Err(_) => missing.push(rel.clone()),
            }
        }
        let ok = !files.is_empty() && missing.is_empty() && damaged.is_empty();
        let mut report = json!({
            "ok": ok,
            "full": full,
            "version": self.version(),
            "profile": self.manifest.get("profile").cloned().unwrap_or(Value::Null),
            "root": self.root.display().to_string(),
            "fileCount": files.len(),
            "totalBytes": self.manifest.get("totalBytes").cloned().unwrap_or(Value::Null),
            "components": self.manifest.get("components").cloned().unwrap_or(Value::Null),
            "sdk": self.manifest.get("sdk").cloned().unwrap_or(Value::Null),
            "inventory": self.inventory(),
            "missing": missing.iter().take(50).collect::<Vec<_>>(),
            "damaged": damaged.iter().take(50).collect::<Vec<_>>(),
            "problemCount": missing.len() + damaged.len(),
            "checkedAt": crate::util::iso_now(),
        });
        if let Some(cache) = cache {
            let stamp = state.map(|hash| crate::util::hex(&hash.finalize()));
            if full {
                let mut stored = report.clone();
                stored["fileStateSha256"] = json!(stamp);
                let _ = write_json(cache, &stored);
            } else if ok
                && let Some(stamp) = stamp
                && let Some(verified_at) = self.verified_at(cache, &stamp)
            {
                report["full"] = json!(true);
                report["checkedAt"] = json!(verified_at);
                report["fullCheckedAt"] = json!(verified_at);
            }
        }
        report
    }

    fn verified_at(&self, cache: &Path, stamp: &str) -> Option<String> {
        let record = read_json(cache).ok()?;
        if record["full"] != true
            || record["ok"] != true
            || record["version"].as_str()? != self.version()
            || record["root"].as_str()? != self.root.to_str()?
            || record["fileStateSha256"].as_str()? != stamp
        {
            return None;
        }
        let time = record["checkedAt"].as_str()?;
        (!time.is_empty()).then(|| time.to_owned())
    }
}

/// Rechecks the files before returning a matching successful full-check report.
pub fn cached_full_check(cache: &Path, toolkit: &Toolkit) -> Option<Value> {
    let report = toolkit.check(CheckLevel::Quick, Some(cache));
    (report["full"] == true).then_some(report)
}
