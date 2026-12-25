// SPDX-License-Identifier: MIT
//! `build.hooks.preBuild` (contracts §2, §6.3). The sidecar runs every hook in
//! order before configuring, then tells CMake (`NODU_HOOKS_DONE=1`) so the
//! `nodu_prebuild` target does not run them a second time. Hooks only run
//! inside `build::build`, which the service calls for trusted projects only.
//! argv is never passed through a shell, `cwd` is the project root, the
//! environment is the toolkit's plus three `NODU_*` variables, and a timeout
//! ends the whole process group. `inputs` and `outputs` are informational:
//! hooks are not skipped when their inputs are unchanged; a declared output
//! that is missing afterwards produces a warning.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::{Value, json};

use crate::build::Env;
use crate::manifest::{self, Hook};
use crate::process::{self, Control};
use crate::project::Project;
use crate::proto::{Failure, Outcome};
use crate::util::external_tool_path;

/// A hook that failed: the build stops in phase `hook`.
#[derive(Debug)]
pub struct Failed {
    /// `hook`, or `font` when font generation in the same preparation phase failed.
    pub phase: &'static str,
    pub code: &'static str,
    pub message: String,
    pub diagnostic: Value,
    pub results: Vec<Value>,
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve(program: &str, root: &Path, search: &[PathBuf]) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    if program.contains('/') {
        return Some(root.join(program));
    }
    let extensions: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    search
        .iter()
        .flat_map(|dir| {
            extensions
                .iter()
                .map(move |ext| dir.join(format!("{program}{ext}")))
        })
        .find(|c| is_executable_file(c))
        .map(|found| {
            if found.is_absolute() {
                found
            } else {
                std::env::current_dir().map_or(found.clone(), |cwd| cwd.join(found))
            }
        })
}

/// Bare program names are looked up only in `hostPath` (or the sidecar's inherited `PATH`
/// when `hostPath` was omitted), never prepending toolkit or default system directories.
fn search_path(host_path: Option<&str>) -> Vec<PathBuf> {
    let raw = match host_path {
        Some(path) => Some(std::ffi::OsString::from(path)),
        None => std::env::var_os("PATH"),
    };
    raw.map(|p| {
        std::env::split_paths(&p)
            .filter(|d| !d.as_os_str().is_empty())
            .collect()
    })
    .unwrap_or_default()
}

/// Executes `build.hooks.preBuild` commands sequentially in `project.root`.
///
/// # Errors
///
/// Returns an error if `build.hooks` in `project.manifest` is invalid, if creating the build
/// directory fails, or if hook execution is cancelled via `env`.
pub fn run(
    env: &Env<'_>,
    project: &Project,
    build_id: &str,
    log: &mut String,
) -> Outcome<Result<Vec<Value>, Failed>> {
    let hooks = manifest::hooks(&project.manifest)?;
    let mut results = Vec::new();
    if hooks.is_empty() {
        return Ok(Ok(results));
    }
    let search = search_path(env.host_path);
    let mut child_env = env.toolkit.child_env();
    if !search.is_empty() {
        let mut combined = search.clone();
        if let Some(existing) = child_env.get("PATH") {
            combined.extend(std::env::split_paths(existing).filter(|d| !d.as_os_str().is_empty()));
        }
        if let Ok(joined) = std::env::join_paths(combined) {
            child_env.insert("PATH".into(), joined.to_string_lossy().into_owned());
        }
    }
    child_env.insert("NODU_PROJECT_DIR".into(), external_tool_path(&project.root));
    child_env.insert(
        "NODU_BUILD_DIR".into(),
        external_tool_path(&project.build_dir()),
    );
    child_env.insert("NODU_PRESET".into(), project.preset().to_string());
    std::fs::create_dir_all(project.build_dir()).map_err(|e| Failure::io("创建构建目录", &e))?;
    for hook in &hooks {
        let started = Instant::now();
        let resolved = resolve(&hook.run[0], &project.root, &search);
        let program_text = resolved.as_ref().map(|p| external_tool_path(p));
        let mut start_event = json!({"buildId": build_id, "name": hook.name, "state": "started"});
        if let Some(program) = &program_text {
            start_event["program"] = json!(program);
        }
        env.out.event("build.hook", start_event);
        let mut output = String::new();
        let outcome = match resolved {
            None => Err(Failure::new(
                "toolStart",
                format!("not found in PATH: {}", hook.run[0]),
            )),
            Some(program) => process::run(
                &program,
                &hook.run[1..],
                &project.root,
                &child_env,
                hook.timeout,
                &|| env.cancel.load(Ordering::Relaxed),
                &mut |line| {
                    output.push_str(line);
                    output.push('\n');
                    env.out.event(
                        "build.output",
                        json!({"buildId": build_id, "line": line, "hook": hook.name}),
                    );
                    Control::Continue
                },
            ),
        };
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        log.push_str(&output);
        let failure = match outcome {
            Ok(done) if done.ok() => None,
            Ok(done) => Some((
                "hookFailed",
                match done.code {
                    Some(code) => (
                        format!("preBuild hook '{}' exited with code {code}", hook.name),
                        format!(
                            "编译前钩子 {} 失败（退出码 {code}），没有继续编译。",
                            hook.name
                        ),
                    ),
                    None => (
                        format!("preBuild hook '{}' was terminated", hook.name),
                        format!("编译前钩子 {} 被终止，没有继续编译。", hook.name),
                    ),
                },
            )),
            Err(error) if error.code == "cancelled" => return Err(error),
            Err(error) if error.code == "timeout" => Some((
                "hookTimeout",
                (
                    format!(
                        "preBuild hook '{}' timed out after {} s",
                        hook.name,
                        hook.timeout.as_secs()
                    ),
                    format!(
                        "编译前钩子 {} 超过 {} 秒没有完成，已结束它及其子进程。",
                        hook.name,
                        hook.timeout.as_secs()
                    ),
                ),
            )),
            Err(error) => Some((
                "hookFailed",
                (
                    format!(
                        "preBuild hook '{}' could not start: {}",
                        hook.name, error.message
                    ),
                    format!("无法启动编译前钩子 {}：{}", hook.name, error.message),
                ),
            )),
        };
        if let Some((code, (raw, message))) = failure {
            let tail = process::tail(&output, 4000);
            let mut fail_event = json!({"buildId": build_id, "name": hook.name, "state": "failed", "ms": ms, "output": tail});
            let mut item = json!({"name": hook.name, "ok": false, "ms": ms, "code": code});
            if let Some(program) = &program_text {
                fail_event["program"] = json!(program);
                item["program"] = json!(program);
            }
            env.out.event("build.hook", fail_event);
            results.push(item);
            let diagnostic = json!({"source": "hook", "severity": "error", "file": null, "hook": hook.name, "message": raw, "output": tail});
            return Ok(Err(Failed {
                phase: "hook",
                code,
                message,
                diagnostic,
                results,
            }));
        }
        let missing = missing_outputs(hook, &project.root);
        let mut done_event =
            json!({"buildId": build_id, "name": hook.name, "state": "done", "ms": ms});
        let mut result = json!({"name": hook.name, "ok": true, "ms": ms});
        if let Some(program) = &program_text {
            done_event["program"] = json!(program);
            result["program"] = json!(program);
        }
        env.out.event("build.hook", done_event);
        if !missing.is_empty() {
            result["missingOutputs"] = json!(missing);
        }
        results.push(result);
    }
    Ok(Ok(results))
}

fn missing_outputs(hook: &Hook, root: &Path) -> Vec<String> {
    hook.outputs
        .iter()
        .filter(|o| !o.contains(['*', '?']) && !root.join(o).exists())
        .cloned()
        .collect()
}

/// Warnings for declared outputs a successful hook did not produce.
pub fn warnings(results: &[Value]) -> Vec<Value> {
    results
        .iter()
        .flat_map(|r| {
            let name = r["name"].as_str().unwrap_or_default().to_string();
            r["missingOutputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(move |file| {
                    json!({
                        "source": "hook", "severity": "warning", "file": file, "hook": name,
                        "message": format!("preBuild hook '{name}' did not produce {file}"),
                    })
                })
        })
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::diag::Rules;
    use crate::proto::Output;
    use crate::toolkit::Toolkit;
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn fixture(hooks: Value) -> (tempfile::TempDir, Project, Toolkit) {
        let temp = tempfile::tempdir().unwrap();
        let catalog = Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        );
        let root = temp.path().join("project");
        fs::create_dir_all(root.join("tools")).unwrap();
        let project = Project {
            root,
            manifest: json!({"build": {"preset": "size-debug", "hooks": {"preBuild": hooks}}}),
            chip: catalog.chip("STM32F103C8Tx").unwrap(),
            board: catalog.board("chip-f103c8").unwrap(),
        };
        let toolkit = Toolkit {
            root: temp.path().join("toolkit"),
            manifest: json!({"version": "test"}),
        };
        (temp, project, toolkit)
    }

    fn events(sink: &Sink) -> Vec<Value> {
        String::from_utf8(sink.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn hooks_run_in_order_with_project_cwd_and_nodu_environment() {
        let (_temp, project, toolkit) = fixture(json!([
            {"name": "first", "run": ["sh", "tools/a.sh", "two words"], "outputs": ["App/gen.c", "App/*.h"]},
            {"name": "second", "run": ["tools/b.sh"]},
        ]));
        fs::write(project.root.join("tools/a.sh"), "pwd > order.txt; echo \"$1|$NODU_PRESET|$NODU_PROJECT_DIR|${NODU_HOOKS_DONE:-unset}\" >> order.txt\n").unwrap();
        fs::write(
            project.root.join("tools/b.sh"),
            "#!/bin/sh\necho second >> order.txt\necho visible-line\n",
        )
        .unwrap();
        fs::set_permissions(
            project.root.join("tools/b.sh"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let sink = Sink::default();
        let out = Output::new(Box::new(sink.clone()));
        let cancel = AtomicBool::new(false);
        let rules = Rules::default();
        let env = Env {
            toolkit: &toolkit,
            rules: &rules,
            out: &out,
            cancel: &cancel,
            fonts: Path::new(""),
            host_path: Some("/bin:/usr/bin"),
        };
        let mut log = String::new();
        let results = run(&env, &project, "b-1", &mut log).unwrap().unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r["ok"] == true));
        assert!(Path::new(results[0]["program"].as_str().unwrap()).is_absolute());
        assert_eq!(
            results[1]["program"],
            project.root.join("tools/b.sh").display().to_string()
        );
        assert_eq!(results[0]["missingOutputs"], json!(["App/gen.c"]));
        assert_eq!(warnings(&results)[0]["severity"], "warning");
        let text = fs::read_to_string(project.root.join("order.txt")).unwrap();
        let root = fs::canonicalize(&project.root).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(fs::canonicalize(lines[0]).unwrap(), root);
        assert_eq!(
            lines[1],
            format!("two words|size-debug|{}|unset", project.root.display())
        );
        assert_eq!(lines[2], "second");
        assert!(log.contains("visible-line"));
        let hook_events: Vec<Value> = events(&sink)
            .into_iter()
            .filter(|e| e["event"] == "build.hook")
            .collect();
        let states: Vec<String> = hook_events
            .iter()
            .map(|e| {
                format!(
                    "{}:{}",
                    e["data"]["name"].as_str().unwrap(),
                    e["data"]["state"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            states,
            [
                "first:started",
                "first:done",
                "second:started",
                "second:done"
            ]
        );
        assert!(
            hook_events
                .iter()
                .all(|e| Path::new(e["data"]["program"].as_str().unwrap()).is_absolute())
        );
    }

    #[test]
    fn host_path_selects_bare_programs_without_toolkit_or_system_prefix() {
        let (_temp, project, toolkit) =
            fixture(json!([{"name": "gen", "run": ["nodu-hook-probe"]}]));
        let a = project.root.join("bin-a");
        let b = project.root.join("bin-b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::create_dir_all(toolkit.root.join("cmake/bin")).unwrap();
        // Even if an identically named binary existed in the toolkit, bare lookup only uses hostPath.
        fs::write(
            toolkit.root.join("cmake/bin/nodu-hook-probe"),
            "#!/bin/sh\necho toolkit > picked.txt\n",
        )
        .unwrap();
        fs::set_permissions(
            toolkit.root.join("cmake/bin/nodu-hook-probe"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        for (dir, label) in [(&a, "alpha"), (&b, "beta")] {
            let tool = dir.join("nodu-hook-probe");
            fs::write(&tool, format!("#!/bin/sh\necho {label} > picked.txt\n")).unwrap();
            fs::set_permissions(&tool, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
        let cancel = AtomicBool::new(false);
        let rules = Rules::default();
        for (dir, label) in [(&a, "alpha"), (&b, "beta")] {
            let sink = Sink::default();
            let out = Output::new(Box::new(sink.clone()));
            let host = dir.display().to_string();
            let env = Env {
                toolkit: &toolkit,
                rules: &rules,
                out: &out,
                cancel: &cancel,
                fonts: Path::new(""),
                host_path: Some(&host),
            };
            let results = run(&env, &project, "b-host", &mut String::new())
                .unwrap()
                .unwrap();
            let expected = dir.join("nodu-hook-probe").display().to_string();
            assert_eq!(results[0]["program"], expected);
            assert_eq!(
                fs::read_to_string(project.root.join("picked.txt"))
                    .unwrap()
                    .trim(),
                label
            );
            for ev in events(&sink)
                .into_iter()
                .filter(|e| e["event"] == "build.hook")
            {
                assert_eq!(ev["data"]["program"], expected);
            }
        }
        let out = Output::new(Box::new(std::io::sink()));
        let empty = Env {
            toolkit: &toolkit,
            rules: &rules,
            out: &out,
            cancel: &cancel,
            fonts: Path::new(""),
            host_path: Some(""),
        };
        let missing = run(&empty, &project, "b-empty", &mut String::new())
            .unwrap()
            .unwrap_err();
        assert_eq!(missing.code, "hookFailed");
        assert!(missing.results[0].get("program").is_none());
    }

    #[test]
    fn failures_timeouts_and_missing_programs_stop_the_build() {
        use nix::errno::Errno;
        use nix::sys::signal::kill;
        use nix::unistd::Pid;
        let cancel = AtomicBool::new(false);
        let rules = Rules::default();
        for (hooks, code, raw, check_grandchild) in [
            (
                json!([{"name": "bad", "run": ["sh", "-c", "echo broken && exit 3"]}, {"name": "never", "run": ["sh", "-c", "touch ran"]}]),
                "hookFailed",
                "preBuild hook 'bad' exited with code 3",
                false,
            ),
            (
                json!([{"name": "slow", "run": ["sh", "-c", "sleep 30 & echo $! > grandchild.pid && sleep 30 && wait"], "timeoutSec": 1}]),
                "hookTimeout",
                "preBuild hook 'slow' timed out after 1 s",
                true,
            ),
            (
                json!([{"name": "ghost", "run": ["nodu-no-such-program"]}]),
                "hookFailed",
                "preBuild hook 'ghost' could not start",
                false,
            ),
        ] {
            let (_temp, project, toolkit) = fixture(hooks);
            let out = Output::new(Box::new(std::io::sink()));
            let env = Env {
                toolkit: &toolkit,
                rules: &rules,
                out: &out,
                cancel: &cancel,
                fonts: Path::new(""),
                host_path: Some("/bin:/usr/bin"),
            };
            let started = Instant::now();
            let failed = run(&env, &project, "b-2", &mut String::new())
                .unwrap()
                .unwrap_err();
            assert!(started.elapsed().as_secs() < 10);
            assert_eq!(failed.code, code);
            assert!(
                failed.diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .starts_with(raw),
                "{}",
                failed.diagnostic
            );
            assert_eq!(failed.results.last().unwrap()["ok"], false);
            assert!(!project.root.join("ran").exists());
            if check_grandchild {
                let gpid: i32 = fs::read_to_string(project.root.join("grandchild.pid"))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                let deadline = Instant::now() + std::time::Duration::from_secs(2);
                while kill(Pid::from_raw(gpid), None) != Err(Errno::ESRCH)
                    && Instant::now() < deadline
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert_eq!(
                    kill(Pid::from_raw(gpid), None),
                    Err(Errno::ESRCH),
                    "grandchild process {gpid} must be reaped after hook timeout"
                );
            }
        }
        let (_temp, project, toolkit) =
            fixture(json!([{"name": "wait", "run": ["sh", "-c", "sleep 30"]}]));
        let cancelled = AtomicBool::new(true);
        let out = Output::new(Box::new(std::io::sink()));
        let env = Env {
            toolkit: &toolkit,
            rules: &rules,
            out: &out,
            cancel: &cancelled,
            fonts: Path::new(""),
            host_path: Some("/bin:/usr/bin"),
        };
        assert_eq!(
            run(&env, &project, "b-3", &mut String::new())
                .unwrap_err()
                .code,
            "cancelled"
        );
    }
}
