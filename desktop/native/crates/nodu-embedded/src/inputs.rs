// SPDX-License-Identifier: MIT
//! Provenance of the objects actually consumed by a Ninja build.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::project::Project;
use crate::proto::{Failure, Outcome};
use crate::toolkit::Toolkit;
use crate::util::{sha256_file, sha256_hex};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Inputs {
    source: String,
    files: BTreeMap<PathBuf, String>,
}

fn invalid() -> Failure {
    Failure::new(
        "unverifiedInputs",
        "无法核验编译依赖，请检查文件权限并重新生成工程。",
    )
}

fn ninja(toolkit: &Toolkit, dir: &Path, args: &[&str]) -> Outcome<String> {
    let mut command = Command::new(toolkit.ninja());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .current_dir(dir)
        .arg("-t")
        .args(args)
        .output()
        .map_err(|e| Failure::io("读取 Ninja 构建依赖", &e))?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(invalid());
    }
    String::from_utf8(output.stdout).map_err(|_| invalid())
}

fn fingerprint(path: &Path) -> Outcome<String> {
    if !path.is_absolute() || !path.is_file() {
        return Err(invalid());
    }
    let real = fs::canonicalize(path).map_err(|e| Failure::io("解析编译依赖", &e))?;
    let hash = sha256_file(path).map_err(|e| Failure::io("读取编译依赖", &e))?;
    Ok(sha256_hex(
        format!("{}\0{hash}", real.to_str().ok_or_else(invalid)?).as_bytes(),
    ))
}

impl Inputs {
    pub(crate) fn read(project: &Project) -> Option<Self> {
        let file = fs::File::open(Self::path(project)).ok()?;
        serde_json::from_reader(file).ok()
    }

    pub(crate) fn path(project: &Project) -> PathBuf {
        project
            .state_dir()
            .join(format!("inputs-{}.json", project.preset()))
    }

    pub(crate) fn matches(&self, source: &str) -> bool {
        self.source == source
            && self
                .files
                .iter()
                .all(|(path, expected)| fingerprint(path).is_ok_and(|actual| actual == *expected))
    }

    /// First-use include paths are discovered only after compilation. Rebuild once
    /// against the known set if an input was outside the pre-build project digest.
    pub(crate) fn has_untracked_external(
        &self,
        project: &Project,
        toolkit: &Toolkit,
        prior: Option<&Self>,
    ) -> bool {
        self.files.iter().any(|(path, hash)| {
            if prior.and_then(|old| old.files.get(path)) == Some(hash) {
                return false;
            }
            let Ok(real) = fs::canonicalize(path) else {
                return true;
            };
            !(real.starts_with(&project.root) || real.starts_with(&toolkit.root))
        })
    }

    pub(crate) fn digest(&self) -> Outcome<String> {
        Ok(sha256_hex(
            &serde_json::to_vec(self).map_err(|_| invalid())?,
        ))
    }

    pub(crate) fn capture(project: &Project, toolkit: &Toolkit, source: &str) -> Outcome<Self> {
        static LINK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r#"(?:^|[\s,"])(?:-T|--script[=,])[,]?\s*(?:"([^"]+)"|'([^']+)'|([^\s,"']+))"#,
            )
            .expect("literal GNU linker flags")
        });
        let dir = project.build_dir();
        let mut paths = BTreeSet::new();
        let deps = ninja(toolkit, &dir, &["deps"])?;
        for line in deps.lines().filter(|s| s.starts_with("    ")) {
            paths.insert(dir.join(&line[4..]));
        }
        if paths.is_empty() {
            return Err(invalid());
        }
        // Include graph inputs not reported by GCC, notably archives and assembly.
        for name in ninja(toolkit, &dir, &["inputs", "-E", "-0"])?
            .split('\0')
            .filter(|s| !s.is_empty())
        {
            let path = dir.join(name);
            if path.is_file() {
                paths.insert(path);
            }
        }
        // CMake passes -T in the link command even if the script is not LINK_DEPENDS.
        let graph = fs::read_to_string(dir.join("build.ninja"))
            .map_err(|e| Failure::io("读取构建图", &e))?;
        for line in graph
            .lines()
            .filter(|s| s.trim_start().starts_with("LINK_FLAGS ="))
        {
            for m in LINK.captures_iter(line) {
                let name = m
                    .iter()
                    .skip(1)
                    .flatten()
                    .next()
                    .ok_or_else(invalid)?
                    .as_str();
                paths.insert(dir.join(name.replace("$ ", " ").replace("$:", ":")));
            }
        }
        if paths.len() > 50_000 {
            return Err(invalid());
        }
        let files = paths
            .into_iter()
            .map(|p| fingerprint(&p).map(|hash| (p, hash)))
            .collect::<Outcome<_>>()?;
        Ok(Self {
            source: source.to_owned(),
            files,
        })
    }
}

pub(crate) fn fresh(project: &Project, current: &Value, source: &str) -> bool {
    current["inputDigest"].as_str() == Some(source)
        && Inputs::read(project).is_some_and(|inputs| {
            inputs
                .digest()
                .is_ok_and(|digest| current["receipt"]["dependencyDigest"] == digest)
                && inputs.matches(source)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outside_inputs_are_checked_even_at_equal_length_and_time() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("shared.h");
        fs::write(&path, "12345").unwrap();
        let stamp = path.metadata().unwrap().modified().unwrap();
        let inputs = Inputs {
            source: "s".into(),
            files: BTreeMap::from([(path.clone(), fingerprint(&path).unwrap())]),
        };
        assert!(inputs.matches("s"));
        fs::write(&path, "67890").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        assert!(!inputs.matches("s"));
        fs::remove_file(path).unwrap();
        assert!(!inputs.matches("s"));
    }
}
