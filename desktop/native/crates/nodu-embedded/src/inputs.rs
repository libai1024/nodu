// SPDX-License-Identifier: MIT
//! Provenance of the objects actually consumed by a Ninja build.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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

// CMake can quote the entire -T argument or only the filename. Read complete
// arguments before interpreting GCC options. This never executes a command or
// expands variables. Backslashes in Windows paths must survive tokenization.
fn link_words(flags: &str) -> Outcome<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = flags.chars().peekable();
    while let Some(ch) = chars.next() {
        if quote.is_none() && ch.is_ascii_whitespace() {
            if started {
                words.push(std::mem::take(&mut word));
                started = false;
            }
            continue;
        }
        started = true;
        match ch {
            '$' if matches!(chars.peek(), Some(' ' | ':' | '$')) => {
                word.push(chars.next().ok_or_else(invalid)?);
            }
            '\\' if quote != Some('\'') && chars.peek() == Some(&'$') => {
                // A literal dollar can be escaped by both Ninja and the shell.
                chars.next();
                chars.next_if_eq(&'$');
                word.push('$');
            }
            '\\' if quote.is_none() && matches!(chars.peek(), Some(' ' | '"' | '\'')) => {
                word.push(chars.next().ok_or_else(invalid)?);
            }
            '\'' | '"' if quote.is_none() => quote = Some(ch),
            _ if quote == Some(ch) => quote = None,
            _ => word.push(ch),
        }
    }
    if quote.is_some() {
        return Err(invalid());
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

fn linker_scripts(dir: &Path, graph: &str) -> Outcome<BTreeSet<PathBuf>> {
    let mut paths = BTreeSet::new();
    for flags in graph
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("LINK_FLAGS ="))
    {
        let mut expecting_script = false;
        for word in link_words(flags)? {
            if word == "-Xlinker" {
                continue;
            }
            // Only -Wl, arguments are comma-separated. A plain script path may
            // itself contain a comma.
            let forwarded = word.strip_prefix("-Wl,");
            for arg in forwarded
                .unwrap_or(&word)
                .split(|c| forwarded.is_some() && c == ',')
            {
                let name = if expecting_script {
                    expecting_script = false;
                    arg
                } else if matches!(arg, "-T" | "--script") {
                    expecting_script = true;
                    continue;
                } else if let Some(name) = arg.strip_prefix("--script=") {
                    name
                } else if let Some(name) = arg.strip_prefix("-T") {
                    // GNU ld also has section-address options such as -Ttext=0x8000000.
                    if ["text", "text-segment", "data", "bss"]
                        .iter()
                        .any(|section| {
                            name == *section
                                || name.split_once('=').is_some_and(|(key, _)| key == *section)
                        })
                    {
                        continue;
                    }
                    name
                } else {
                    continue;
                };
                if name.is_empty() {
                    return Err(invalid());
                }
                paths.insert(dir.join(name));
            }
        }
        if expecting_script {
            return Err(invalid());
        }
    }
    Ok(paths)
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
        paths.extend(linker_scripts(&dir, &graph)?);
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
    fn quoted_link_options_track_full_script_path_and_reject_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("验证 工程/Linker/STM32F103C8Tx_FLASH.ld");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, "12345").unwrap();
        let graph = format!(
            r#"  LINK_FLAGS = -mthumb "-T{}" -Wl,--gc-sections"#,
            script.display()
        );
        let paths = linker_scripts(tmp.path(), &graph).unwrap();
        assert_eq!(paths, BTreeSet::from([script.clone()]));
        let inputs = Inputs {
            source: "s".into(),
            files: BTreeMap::from([(script.clone(), fingerprint(&script).unwrap())]),
        };
        assert!(inputs.matches("s"));
        fs::write(&script, "54321").unwrap();
        assert!(!inputs.matches("s"));
        fs::remove_file(&script).unwrap();
        assert!(!inputs.matches("s"));
        assert_eq!(fingerprint(&script).unwrap_err().code, "unverifiedInputs");
    }

    #[test]
    fn linker_scripts_support_cmake_ninja_and_gcc_argument_forms() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for (flags, name) in [
            (r#"-T"with space.ld""#, "with space.ld"),
            (r#"-T "with space.ld""#, "with space.ld"),
            ("'-Twith space.ld'", "with space.ld"),
            (r#""-Tmy project's map.ld""#, "my project's map.ld"),
            (r#""-TC:\My Projects\flash.ld""#, r"C:\My Projects\flash.ld"),
            (
                r#""--script=C$:/My Projects/main.ld""#,
                "C:/My Projects/main.ld",
            ),
            ("-Wl,--gc-sections,-T,plain.ld,-Map=a.map", "plain.ld"),
            ("-Wl,--script,'my folder/board.ld'", "my folder/board.ld"),
            (
                r#""-Wl,--script=my dir/board.ld,-Map=out.map""#,
                "my dir/board.ld",
            ),
            (
                r#"-Xlinker -T -Xlinker "my dir/board.ld""#,
                "my dir/board.ld",
            ),
            ("--script 'custom dir/boot.ld'", "custom dir/boot.ld"),
            ("-Tmy$ dir/a$$b.ld", "my dir/a$b.ld"),
            (r#""-Twith spaces/a\$$b,1.ld""#, "with spaces/a$b,1.ld"),
            (
                "-Wl,-Ttext=0x08000000 -Wl,-Tdata,0x20000000 -Tapp.ld",
                "app.ld",
            ),
            (r"-Tmy\ dir/board.ld", "my dir/board.ld"),
        ] {
            let graph = format!("  LINK_FLAGS = {flags}");
            assert_eq!(
                linker_scripts(dir, &graph).unwrap(),
                BTreeSet::from([dir.join(name)]),
                "{flags}"
            );
        }
        let graph =
            "  LINK_FLAGS = -Ta.ld -Wl,--script=b.ld\nLINK_FLAGS = -Ta.ld\nOTHER = -Tignored.ld";
        assert_eq!(
            linker_scripts(dir, graph).unwrap(),
            BTreeSet::from([dir.join("a.ld"), dir.join("b.ld")])
        );
    }

    #[test]
    fn incomplete_linker_options_are_not_dropped() {
        for flags in [
            "-T",
            "--script=",
            r#""-Tmissing quote.ld"#,
            "-Wl,--script,",
            "-T ''",
        ] {
            let graph = format!("LINK_FLAGS = {flags}");
            assert_eq!(
                linker_scripts(Path::new("."), &graph).unwrap_err().code,
                "unverifiedInputs",
                "{flags}"
            );
        }
    }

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
