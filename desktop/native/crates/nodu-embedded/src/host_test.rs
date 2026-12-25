// SPDX-License-Identifier: MIT
//! Host unit tests (contracts §3.3 `test`; output protocol in docs/stm32-components.md):
//! configure `tests/` with the toolkit's CMake and Ninja and the host C compiler, build into
//! `build/host-test`, run `nodu_tests [filter]` and parse the `NODU_TEST_*` lines. Runs on the
//! build queue of trusted projects only (it executes project code); cancellable, every step
//! has a timeout. A case that starts without a result line crashed and counts as failed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use crate::build::Env;
use crate::process::{self, Control};
use crate::project::Project;
use crate::proto::{Failure, Outcome, arg_opt_str};
use crate::util::{external_tool_path, new_id};

const CONFIGURE_TIMEOUT: Duration = Duration::from_secs(180);
const BUILD_TIMEOUT: Duration = Duration::from_secs(300);
const DEFAULT_RUN_TIMEOUT: u64 = 120;
const EXE: &str = if cfg!(windows) { ".exe" } else { "" };

fn host_path() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if cfg!(unix) {
        dirs.extend(["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    }
    dirs
}

/// `cc`, `clang` or `gcc` on the host PATH.
pub fn host_compiler() -> Option<PathBuf> {
    let dirs = host_path();
    ["cc", "clang", "gcc"]
        .iter()
        .flat_map(|name| dirs.iter().map(move |dir| dir.join(format!("{name}{EXE}"))))
        .find(|c| c.is_file())
}

fn unavailable(code: &str, message: &str, started: Instant) -> Value {
    json!({"ok": false, "total": 0, "passed": 0, "failed": 0, "cases": [], "sanitizers": [], "unavailable": {"code": code, "message": message},
        "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)})
}

#[derive(Debug, Default)]
struct Parsed {
    total: Option<u64>,
    sanitizers: Vec<String>,
    cases: Vec<Value>,
    end: bool,
    current: Option<(String, String, Vec<Value>)>,
}

impl Parsed {
    fn line(&mut self, line: &str, patterns: &Patterns) {
        if let Some(c) = patterns.begin.captures(line) {
            self.total = c[1].parse().ok();
            self.sanitizers = if &c[2] == "none" {
                Vec::new()
            } else {
                c[2].split(',').map(str::to_string).collect()
            };
        } else if let Some(c) = patterns.start.captures(line) {
            self.crash(None);
            self.current = Some((c[1].to_string(), String::new(), Vec::new()));
        } else if let Some(c) = patterns.fail.captures(line) {
            if let Some((_, _, failures)) =
                self.current.as_mut().filter(|(name, _, _)| *name == c[1])
            {
                failures.push(json!({"file": &c[2], "line": c[3].parse::<u64>().unwrap_or(0), "message": &c[4]}));
            }
        } else if let Some(c) = patterns.result.captures(line) {
            let (name, output, failures) = self
                .current
                .take()
                .filter(|(name, _, _)| *name == c[1])
                .unwrap_or_else(|| (c[1].to_string(), String::new(), Vec::new()));
            self.cases.push(json!({"name": name, "ok": &c[2] == "ok", "ms": c[3].parse::<f64>().unwrap_or(0.0), "output": output, "failures": failures}));
        } else if patterns.end.is_match(line) {
            self.end = true;
        } else if let Some((_, output, _)) = self.current.as_mut()
            && output.len() < 16_000
        {
            output.push_str(line);
            output.push('\n');
        }
    }

    /// A started case without a result line: the process died inside it.
    fn crash(&mut self, report: Option<&str>) {
        if let Some((name, mut output, failures)) = self.current.take() {
            if let Some(report) = report {
                output.push_str(report);
            }
            self.cases.push(json!({"name": name, "ok": false, "ms": 0.0, "output": output, "failures": failures, "crashed": true}));
        }
    }
}

#[derive(Debug)]
struct Patterns {
    begin: Regex,
    start: Regex,
    fail: Regex,
    result: Regex,
    end: Regex,
}

impl Patterns {
    fn new() -> Self {
        Self {
            begin: Regex::new(r"^NODU_TEST_BEGIN (\d+) sanitizers=(\S+)$").expect("regex"),
            start: Regex::new(r"^NODU_TEST_START (\S+)$").expect("regex"),
            fail: Regex::new(r"^NODU_TEST_FAIL (\S+) (.+):(\d+): (.*)$").expect("regex"),
            result: Regex::new(r"^NODU_TEST (\S+) (ok|fail) (\d+(?:\.\d+)?)$").expect("regex"),
            end: Regex::new(r"^NODU_TEST_END total=\d+ passed=\d+ failed=\d+$").expect("regex"),
        }
    }
}

/// Configures, builds, and executes host C unit tests under `tests/` and parses `NODU_TEST_*` output.
///
/// # Errors
///
/// Returns `badRequest` if `filter` contains disallowed characters or exceeds 128 bytes,
/// `testTimeout` if the test binary exceeds `timeoutSec`, or an error if spawning CMake/Ninja
/// or the test executable fails or is cancelled.
pub fn run(env: &Env<'_>, project: &Project, args: &Value) -> Outcome<Value> {
    let started = Instant::now();
    let filter = arg_opt_str(args, "filter");
    if filter
        .is_some_and(|f| f.len() > 128 || !f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        return Err(Failure::new(
            "badRequest",
            "filter 只能是用例名称的一部分（字母、数字、下划线）。",
        ));
    }
    let timeout = args
        .get("timeoutSec")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_RUN_TIMEOUT)
        .clamp(1, 600);
    let tests = project.root.join("tests");
    if !tests.join("CMakeLists.txt").is_file() {
        return Ok(unavailable(
            "noTests",
            "工程没有 tests/ 目录。加入“主机单元测试”组件（host-test）后再运行。",
            started,
        ));
    }
    if host_compiler().is_none() {
        let hint = if cfg!(target_os = "macos") {
            "macOS 上运行 xcode-select --install 安装命令行工具。"
        } else {
            "安装 gcc 或 clang 后重试。"
        };
        return Ok(unavailable(
            "noHostCompiler",
            &format!("没有找到电脑上的 C 编译器（cc、clang 或 gcc）。{hint}"),
            started,
        ));
    }
    let test_id = new_id("t");
    let path = external_tool_path(&project.root);
    let build = project.root.join("build").join("host-test");
    let mut child_env: BTreeMap<String, String> = env.toolkit.child_env();
    child_env.remove("NODU_STM32_TOOLKIT");
    let mut dirs: Vec<PathBuf> = [env.toolkit.cmake(), env.toolkit.ninja()]
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    dirs.extend(host_path());
    child_env.insert(
        "PATH".into(),
        std::env::join_paths(dirs)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    let cancelled = || env.cancel.load(Ordering::Relaxed);
    let step = |phase: &str,
                program: &Path,
                step_args: &[String],
                limit: Duration,
                sink: &mut dyn FnMut(&str)|
     -> Outcome<process::Finished> {
        process::run(
            program,
            step_args,
            &project.root,
            &child_env,
            limit,
            &cancelled,
            &mut |line| {
                sink(line);
                env.out.event(
                    "test.output",
                    json!({"testId": test_id, "path": path, "phase": phase, "line": line}),
                );
                Control::Continue
            },
        )
    };
    let mut notices = Vec::new();
    if !build.join("build.ninja").is_file() {
        let configure = vec![
            "-S".into(),
            crate::util::external_tool_path(&tests),
            "-B".into(),
            crate::util::external_tool_path(&build),
            "-G".into(),
            "Ninja".into(),
            format!("-DCMAKE_MAKE_PROGRAM={}", env.toolkit.ninja().display()),
        ];
        let done = step(
            "configure",
            &env.toolkit.cmake(),
            &configure,
            CONFIGURE_TIMEOUT,
            &mut |_| {},
        )?;
        notices.extend(done.output.lines().filter_map(|l| {
            l.split_once("NODU_TEST_NOTICE ")
                .map(|(_, n)| n.trim().to_string())
        }));
        if !done.ok() {
            let _ = std::fs::remove_file(build.join("CMakeCache.txt"));
            let code = if done.output.contains("需要 GCC 或 Clang")
                || done.output.contains("No CMAKE_C_COMPILER could be found")
            {
                "noHostCompiler"
            } else {
                "configureFailed"
            };
            let reason = notices
                .last()
                .cloned()
                .unwrap_or_else(|| "主机测试工程配置失败，详见输出。".into());
            let mut result = unavailable(code, &reason, started);
            result["output"] = json!(process::tail(&done.output, 16_000));
            result["notices"] = json!(notices);
            return Ok(result);
        }
    }
    let done = step(
        "build",
        &env.toolkit.cmake(),
        &["--build".into(), crate::util::external_tool_path(&build)],
        BUILD_TIMEOUT,
        &mut |_| {},
    )?;
    if !done.ok() {
        return Ok(
            json!({"ok": false, "phase": "build", "total": 0, "passed": 0, "failed": 0, "cases": [], "sanitizers": [], "notices": notices,
            "message": "主机测试没有编译通过，详见输出。", "output": process::tail(&done.output, 16_000), "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)}),
        );
    }
    let patterns = Patterns::new();
    let mut parsed = Parsed::default();
    let program = build.join(format!("nodu_tests{EXE}"));
    let run_args: Vec<String> = filter.map(str::to_string).into_iter().collect();
    let finished = match step(
        "run",
        &program,
        &run_args,
        Duration::from_secs(timeout),
        &mut |line| parsed.line(line, &patterns),
    ) {
        Err(error) if error.code == "timeout" => {
            return Err(Failure::new(
                "testTimeout",
                format!("主机测试超过 {timeout} 秒没有结束，已停止。"),
            ));
        }
        other => other?,
    };
    let crash = (!parsed.end).then(|| process::tail(&finished.output, 8000));
    parsed.crash(crash.as_deref());
    let passed = parsed.cases.iter().filter(|c| c["ok"] == true).count();
    let failed = parsed.cases.len() - passed;
    let ok = finished.ok() && parsed.end && failed == 0;
    let mut result = json!({"ok": ok, "total": parsed.total.unwrap_or(parsed.cases.len() as u64).max(parsed.cases.len() as u64), "passed": passed, "failed": failed,
        "cases": parsed.cases, "sanitizers": parsed.sanitizers, "notices": notices, "exitCode": finished.code, "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)});
    if !parsed.end {
        result["phase"] = json!("run");
        result["message"] = json!(if finished.code == Some(2) {
            "测试程序参数错误。"
        } else {
            "测试程序异常退出（可能被检查器终止），最后一个用例记为失败。"
        });
        result["output"] = json!(process::tail(&finished.output, 16_000));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_lines_become_cases_and_a_crash_fails_the_open_case() {
        let patterns = Patterns::new();
        let mut parsed = Parsed::default();
        for line in [
            "NODU_TEST_BEGIN 3 sanitizers=address,undefined",
            "NODU_TEST_START a_ok",
            "hello",
            "NODU_TEST a_ok ok 0.125",
            "NODU_TEST_START b_fail",
            "NODU_TEST_FAIL b_fail tests/test_b.c:8: expected 1 == 2",
            "NODU_TEST b_fail fail 1.000",
            "NODU_TEST_START c_crash",
            "partial",
        ] {
            parsed.line(line, &patterns);
        }
        parsed.crash(Some("ERROR: AddressSanitizer: heap-buffer-overflow"));
        assert_eq!(parsed.total, Some(3));
        assert_eq!(parsed.sanitizers, ["address", "undefined"]);
        assert_eq!(parsed.cases.len(), 3);
        assert_eq!(parsed.cases[0]["output"], "hello\n");
        assert_eq!(
            parsed.cases[1]["failures"][0],
            json!({"file": "tests/test_b.c", "line": 8, "message": "expected 1 == 2"})
        );
        assert_eq!(parsed.cases[2]["crashed"], true);
        assert!(
            parsed.cases[2]["output"]
                .as_str()
                .unwrap()
                .contains("AddressSanitizer")
        );
        assert!(!parsed.end);
        let mut none = Parsed::default();
        none.line("NODU_TEST_BEGIN 0 sanitizers=none", &patterns);
        none.line("NODU_TEST_END total=0 passed=0 failed=0", &patterns);
        assert!(none.sanitizers.is_empty() && none.end);
    }
}
