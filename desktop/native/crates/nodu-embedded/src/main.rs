// SPDX-License-Identifier: MIT
//! `nodu-embedded` binary: stdio JSON-lines STM32 sidecar, native shared coordinator, or stdio MCP server.

use std::path::PathBuf;

const USAGE: &str = "nodu-embedded — stdio JSON-lines STM32 service / coordinator / MCP server

usage:
  nodu-embedded --resources <dir> --toolkit <dir> --data-dir <dir> [--fonts <dir>]
  nodu-embedded --coordinator --core-root <dir> --config <base64>
  nodu-embedded --mcp-stdio [--allow-device-write] [--project <dir>] [--resources <dir>] [--toolkit <dir>] [--data-dir <dir>] [--fonts <dir>]

options:
  --resources <dir>       scope-extension/resources/stm32 (chips, boards, templates)
  --toolkit <dir>         STM32 toolkit root (toolkit.json); NODU_STM32_TOOLKIT overrides
  --data-dir <dir>        user data (backups, trusted projects, toolkit check)
  --fonts <dir>           bundled bitmap fonts; NODU_FONTS_DIR, then fonts/ next to --resources
  --coordinator           run the single-instance native coordinator (`nodu-coordinator`)
  --core-root <dir>       embedded-core directory for coordinator digest verification
  --config <base64>       base64-encoded coordinator startup configuration
  --mcp-stdio             run the native `rmcp` stdio MCP server (`nodu-ai-bus`)
  --allow-device-write    grant DeviceWrite capabilities in `--mcp-stdio` mode
  --project <dir>         optional controlled project root in `--mcp-stdio` mode
";

fn run_coordinator_cli(args: &[String]) -> ! {
    let mut core_root: Option<PathBuf> = None;
    let mut config_b64: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--coordinator" => {
                i += 1;
            }
            "--core-root" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("nodu-embedded: --core-root requires a directory path");
                    std::process::exit(1);
                };
                core_root = Some(PathBuf::from(val));
                i += 2;
            }
            "--config" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("nodu-embedded: --config requires a base64 payload");
                    std::process::exit(1);
                };
                config_b64 = Some(val.clone());
                i += 2;
            }
            other => {
                eprintln!("nodu-embedded: unknown coordinator argument {other:?}");
                std::process::exit(1);
            }
        }
    }
    let Some(core_root) = core_root else {
        eprintln!("nodu-embedded: --coordinator requires --core-root <dir>");
        std::process::exit(1);
    };
    let Some(config_b64) = config_b64 else {
        eprintln!("nodu-embedded: --coordinator requires --config <base64>");
        std::process::exit(1);
    };
    if let Err(err) = nodu_coordinator::run_from_base64(&core_root, &config_b64) {
        eprintln!("nodu-embedded: coordinator failed: {err}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn run_mcp_stdio_cli(args: &[String]) -> ! {
    let options = match nodu_embedded::ai::McpStdioOptions::parse_cli(args) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("nodu-embedded: {err}");
            std::process::exit(1);
        }
    };
    let exe_path = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    let (server, backing_service) =
        match nodu_embedded::ai::build_mcp_server(options, exe_path.as_deref(), cwd.as_deref()) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("nodu-embedded: {err}");
                std::process::exit(1);
            }
        };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("nodu-embedded: failed to initialize Tokio runtime: {err}");
            std::process::exit(1);
        }
    };
    let serve_result = runtime.block_on(server.serve_stdio());
    if let Some(service) = backing_service {
        service.shutdown();
    }
    if let Err(err) = serve_result {
        eprintln!("nodu-embedded: MCP stdio server failed: {err}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help") {
        print!("{USAGE}");
        return;
    }
    if args.iter().any(|a| a == "--coordinator") {
        run_coordinator_cli(&args);
    }
    if args.iter().any(|a| a == "--mcp-stdio") {
        run_mcp_stdio_cli(&args);
    }

    let mut resources = None;
    let mut toolkit = None;
    let mut data_dir = None;
    let mut fonts = None;
    let mut i = 0;
    while i < args.len() {
        let value = args.get(i + 1).map(PathBuf::from);
        match args[i].as_str() {
            "--resources" => resources = value,
            "--toolkit" => toolkit = value,
            "--data-dir" => data_dir = value,
            "--fonts" => fonts = value,
            other => {
                eprintln!("nodu-embedded: unknown argument {other:?}; try --help");
                std::process::exit(2);
            }
        }
        i += 2;
    }
    let Some(resources) = resources else {
        eprintln!("nodu-embedded: --resources is required; try --help");
        std::process::exit(2);
    };
    let toolkit = std::env::var_os("NODU_STM32_TOOLKIT")
        .map(PathBuf::from)
        .or(toolkit)
        .unwrap_or_default();
    let data_dir = data_dir.unwrap_or_else(|| {
        std::env::var_os("HOME")
            .map_or_else(std::env::temp_dir, PathBuf::from)
            .join(".nodu")
    });
    let fonts = fonts.or_else(|| {
        std::env::var_os("NODU_FONTS_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });
    let service = nodu_embedded::service::Service::with_fonts(
        resources,
        toolkit,
        data_dir,
        fonts,
        Box::new(std::io::stdout()),
    );
    service.serve(std::io::stdin().lock());
}
