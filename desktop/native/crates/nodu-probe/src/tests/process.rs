// SPDX-License-Identifier: MIT
//! Full path with a real child process: spawn → connect → read/write → shutdown → process group gone.
//!
//! The fake OpenOCD is this test binary re-entered through a small shell script
//! (`fake_openocd_child` runs [`crate::mock::fake_openocd_main`] when the
//! wrapper sets `NODU_FAKE_OPENOCD_ARGS`).

#[cfg(unix)]
mod unix {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use nix::sys::signal::{Signal, kill, killpg};
    use nix::unistd::Pid;
    use serde_json::json;

    use super::super::support::{RAM, memory, sample_program};
    use crate::error::code;
    use crate::mock::fake_ram_byte;
    use crate::openocd::{Launch, OpenOcd};
    use crate::session::{Session, SessionOptions};
    use crate::tcl::{TclClient, check_command};

    #[test]
    fn fake_openocd_child() {
        let Ok(joined) = std::env::var("NODU_FAKE_OPENOCD_ARGS") else {
            return;
        };
        let args: Vec<String> = joined
            .split('\u{1f}')
            .filter(|a| !a.is_empty())
            .map(String::from)
            .collect();
        std::process::exit(crate::mock::fake_openocd_main(&args));
    }

    fn wrapper(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let exe = std::env::current_exe().unwrap();
        let script = dir.join("openocd");
        let body = format!(
            "#!/bin/sh\nNODU_FAKE_OPENOCD_ARGS=$(printf '%s\\037' \"$@\")\nexport NODU_FAKE_OPENOCD_ARGS\nexec '{}' --exact tests::process::unix::fake_openocd_child --nocapture --test-threads=1 -q\n",
            exe.display()
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    fn launch(dir: &Path, extra: &[(&str, &str)]) -> SessionOptions {
        let args = [
            "-s",
            "/toolkit/scripts",
            "-f",
            "interface/stlink.cfg",
            "-c",
            "set CPUTAPID 0",
            "-f",
            "target/stm32f1x.cfg",
            "-c",
            "reset_config none",
            "-c",
            "adapter speed 1800",
        ];
        let mut launch = Launch::new(wrapper(dir), args.map(String::from).to_vec());
        let mut env: BTreeMap<String, String> = extra
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        env.insert(
            "NODU_FAKE_OPENOCD_LOG".into(),
            dir.join("log.txt").display().to_string(),
        );
        launch.env = Some(env);
        let mut options = SessionOptions::new(launch, memory());
        options.connect_timeout = Duration::from_secs(20);
        options
    }

    fn alive(pid: u32) -> bool {
        let raw_pid = i32::try_from(pid).expect("test child PID fits i32");
        kill(Pid::from_raw(raw_pid), None).is_ok()
    }

    fn wait_gone(pid: u32) -> bool {
        for _ in 0..100 {
            if !alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn spawn_read_write_and_shut_down() {
        let dir = tempfile::tempdir().unwrap();
        let options = launch(dir.path(), &[]);
        let mut session = Session::open_strict(options, Path::new("/toolkit/scripts")).unwrap();
        let pid = session.pid().unwrap();
        let expected: Vec<u8> = (0..16).map(fake_ram_byte).collect();
        assert_eq!(session.read_memory(RAM, 16).unwrap(), expected);
        let program = sample_program();
        let outcome = session
            .write_scalar(&program, "g_word", &json!(0x1234_5678))
            .unwrap();
        assert_eq!(outcome.written, json!(0x1234_5678));
        assert_eq!(
            session.read_memory(RAM + 0x10, 4).unwrap(),
            0x1234_5678u32.to_le_bytes()
        );
        assert!(session.close(), "fake OpenOCD exits after shutdown");
        assert!(wait_gone(pid), "OpenOCD process ended");
        let log = std::fs::read_to_string(dir.path().join("log.txt")).unwrap();
        let args = log.lines().find_map(|l| l.strip_prefix("ARGS ")).unwrap();
        let args: Vec<&str> = args.split('\u{1f}').collect();
        for expected in [
            "bindto 127.0.0.1",
            "gdb_port disabled",
            "telnet_port disabled",
            "init",
        ] {
            assert!(args.contains(&expected), "{expected} missing from {args:?}");
        }
        assert!(args.iter().any(|a| a.starts_with("tcl_port ")));
        let commands: Vec<&str> = log.lines().filter_map(|l| l.strip_prefix("CMD ")).collect();
        assert!(commands.len() >= 4, "{commands:?}");
        assert_eq!(*commands.last().unwrap(), "shutdown");
        for command in commands {
            assert!(check_command(command, &memory()).is_ok(), "{command}");
        }
    }

    #[test]
    fn stubborn_process_group_is_ended_on_close() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("child.pid");
        let session = Session::open(launch(
            dir.path(),
            &[
                ("NODU_FAKE_OPENOCD_IGNORE_SHUTDOWN", "1"),
                ("NODU_FAKE_OPENOCD_CHILD_PID", pidfile.to_str().unwrap()),
            ],
        ))
        .unwrap();
        let pid = session.pid().unwrap();
        let grandchild: u32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(alive(grandchild));
        assert!(!session.close(), "shutdown was ignored");
        assert!(wait_gone(pid), "OpenOCD process ended");
        assert!(
            wait_gone(grandchild),
            "the whole process group was signalled before reaping"
        );
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn spawn_connected(dir: &Path, extra: &[(&str, &str)]) -> (OpenOcd, TclClient) {
        let port = free_port();
        let mut process = OpenOcd::spawn(&launch(dir, extra).launch, port).unwrap();
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        for _ in 0..400 {
            if let Ok(client) = TclClient::connect(address, memory(), Duration::from_secs(2)) {
                return (process, client);
            }
            assert!(
                process.exited().is_none(),
                "fake OpenOCD exited: {}",
                process.log()
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("fake OpenOCD did not open its Tcl port");
    }

    #[test]
    fn signals_only_before_reaping() {
        let dir = tempfile::tempdir().unwrap();
        let (mut graceful, mut client) = spawn_connected(dir.path(), &[]);
        client.shutdown();
        assert!(
            graceful.wait_exit(Duration::from_secs(5)),
            "exits after shutdown"
        );
        graceful.kill();
        graceful.kill();
        assert_eq!(
            graceful.signals_sent(),
            0,
            "a reaped child is never signalled"
        );
        drop(graceful);

        let (mut stubborn, mut client) =
            spawn_connected(dir.path(), &[("NODU_FAKE_OPENOCD_IGNORE_SHUTDOWN", "1")]);
        client.shutdown();
        assert!(!stubborn.wait_exit(Duration::from_millis(300)));
        let pid = stubborn.pid();
        stubborn.kill();
        let sent = stubborn.signals_sent();
        assert!(
            (1..=2).contains(&sent),
            "SIGTERM (and SIGKILL only if needed) to the unreaped group: {sent}"
        );
        assert!(stubborn.exited().is_some());
        stubborn.kill();
        assert_eq!(
            stubborn.signals_sent(),
            sent,
            "no second round after reaping"
        );
        assert!(wait_gone(pid));

        let mut failed = OpenOcd::spawn(
            &launch(dir.path(), &[("NODU_FAKE_OPENOCD_FAIL", "probe")]).launch,
            free_port(),
        )
        .unwrap();
        assert!(failed.wait_exit(Duration::from_secs(10)));
        failed.kill();
        assert_eq!(failed.signals_sent(), 0);
    }

    #[test]
    fn exit_mid_session_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::open(launch(dir.path(), &[])).unwrap();
        let pid = session.pid().unwrap();
        let raw_pid = i32::try_from(pid).expect("test child PID fits i32");
        killpg(Pid::from_raw(raw_pid), Signal::SIGKILL).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let error = session.read_memory(RAM, 4).unwrap_err();
        assert_eq!(error.code, code::PROCESS_EXITED, "{error:?}");
        assert!(session.broken().is_some());
    }

    #[test]
    fn startup_failures_are_classified() {
        for (mode, expected) in [
            ("target", code::NO_TARGET),
            ("probe", code::NO_PROBE),
            ("port", code::PROCESS_EXITED),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let error =
                Session::open(launch(dir.path(), &[("NODU_FAKE_OPENOCD_FAIL", mode)])).unwrap_err();
            assert_eq!(error.code, expected, "{mode}: {error:?}");
            assert!(error.detail.is_some());
        }
        let missing =
            SessionOptions::new(Launch::new("/nonexistent/openocd", Vec::new()), memory());
        assert_eq!(Session::open(missing).unwrap_err().code, code::TOOL_START);
        let mut rejected = SessionOptions::new(
            Launch::new("/bin/echo", vec!["-c".into(), "reset halt".into()]),
            memory(),
        );
        rejected.connect_timeout = Duration::from_secs(1);
        assert_eq!(
            Session::open(rejected).unwrap_err().code,
            code::COMMAND_REJECTED
        );
    }

    #[test]
    fn dropping_unclosed_session_never_blocks_and_reaps_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("child.pid");
        let session = Session::open(launch(
            dir.path(),
            &[
                ("NODU_FAKE_OPENOCD_IGNORE_SHUTDOWN", "1"),
                ("NODU_FAKE_OPENOCD_CHILD_PID", pidfile.to_str().unwrap()),
            ],
        ))
        .unwrap();
        let pid = session.pid().unwrap();
        let grandchild: u32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(alive(pid));
        assert!(alive(grandchild));

        let started = std::time::Instant::now();
        drop(session);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "Session::drop must not block on I/O or wait loops (took {elapsed:?})"
        );
        assert!(
            wait_gone(pid),
            "OpenOCD reaped in background without zombie"
        );
        assert!(
            wait_gone(grandchild),
            "process group terminated on non-blocking drop"
        );
    }

    #[test]
    fn tcl_port_bind_conflict_retries_and_recovers() {
        let held_a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let held_b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = held_a.local_addr().unwrap().port();
        let port_b = held_b.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let options = launch(dir.path(), &[]);
        let mut candidates = [port_a, port_b, free_port()].into_iter();
        let mut session =
            Session::open_with_ports(options, || Ok(candidates.next().unwrap())).unwrap();
        let expected: Vec<u8> = (0..8).map(fake_ram_byte).collect();
        assert_eq!(session.read_memory(RAM, 8).unwrap(), expected);
        assert!(session.close());
        drop((held_a, held_b));
    }
}

#[cfg(not(unix))]
#[test]
fn process_tests_need_unix() {
    eprintln!("跳过进程用例：假 OpenOCD 包装脚本只在 Unix 上实现");
}
