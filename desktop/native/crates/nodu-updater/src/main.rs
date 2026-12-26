// SPDX-License-Identifier: MIT
//! Standalone `nodu-updater` CLI for key management, release building, staging, and out-of-process apply.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Duration;

use serde::Serialize;

use nodu_updater::{
    ApplyOptions, BuildReleaseOptions, BundleSignatureMode, CheckOptions, DEFAULT_WAIT_TIMEOUT,
    OutputFormat, PreviousRelease, RelaunchCommand, SemVer, SigningKey, StageOptions, TrustRoot,
    UpdateError, VersionPolicy, apply_plan, build_release, check_update, keygen, pack_delta,
    sha256_hex, stage_update, unpack_delta,
};

const USAGE: &str = "\
nodu-updater — Nodu signed incremental updater & delta release tool

USAGE:
  nodu-updater keygen [--out-public <path>] [--out-secret <path>] [--print-secret] [--json]
  nodu-updater sign --input <path> --output-sig <path> [--secret-key-file <path>] [--json]
  nodu-updater verify-sig --input <path> --sig <path> [--trust-public-key-hex <hex>] [--json]
  nodu-updater pack-delta --base <path> --target <path> --output <path> [--json]
  nodu-updater unpack-delta --base <path> --patch <path> --output <path> [--json]
  nodu-updater build-release --app-root <dir> --version <ver> --platform <plat> --out-dir <dir> \\
      [--prev-app-root <dir> --prev-version <ver>] [--secret-key-file <path>] \\
      [--notes <str>] [--channel <str>] [--min-runtime-version <ver>] [--json]
  nodu-updater check --app-root <dir> --current-version <ver> --platform <plat> --feed-url <url> \\
      [--runtime-version <ver>] [--trust-public-key-hex <hex>] [--allow-downgrade] [--json]
  nodu-updater stage --app-root <dir> --current-version <ver> --platform <plat> --feed-url <url> \\
      [--staging-root <dir>] [--runtime-version <ver>] [--trust-public-key-hex <hex>] [--allow-downgrade] [--json]
  nodu-updater apply --plan <path> [--app-root <dir>] [--trust-public-key-hex <hex>] \\
      [--allow-downgrade] [--cleanup-sentinel <path>] [--wait-pid <u32>] [--wait-lock-file <path>] \\
      [--wait-timeout-ms <u64>] [--bundle-root <path>] [--signature-mode <ad-hoc|preserve>] \\
      [--relaunch-bin <path>] [--relaunch-arg <arg>...] [--inject-fail-after <usize>] [--json]
";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliErrorJson<'a> {
    ok: bool,
    code: &'a str,
    error: String,
}

fn main() {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let format = if raw_args.iter().any(|arg| arg == "--json") {
        OutputFormat::Json
    } else {
        OutputFormat::Human
    };

    if let Err(err) = dispatch(&raw_args, format) {
        match format {
            OutputFormat::Json => {
                let payload = CliErrorJson {
                    ok: false,
                    code: err.code(),
                    error: err.to_string(),
                };
                if let Ok(json) = serde_json::to_string(&payload) {
                    println!("{json}");
                } else {
                    eprintln!("error [{}]: {err}", err.code());
                }
            }
            OutputFormat::Human => {
                eprintln!("error [{}]: {err}", err.code());
            }
        }
        process::exit(1);
    }
}

fn dispatch(raw_args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let args = normalize_equals_flags(raw_args);
    let Some(subcmd) = args.first().map(String::as_str) else {
        print!("{USAGE}");
        return Ok(());
    };

    match subcmd {
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(())
        }
        "-V" | "--version" | "version" => {
            let ver = env!("CARGO_PKG_VERSION");
            match format {
                OutputFormat::Json => print_json(&serde_json::json!({
                    "ok": true,
                    "name": "nodu-updater",
                    "version": ver,
                }))?,
                OutputFormat::Human => println!("nodu-updater {ver}"),
            }
            Ok(())
        }
        "keygen" => cmd_keygen(&args[1..], format),
        "sign" => cmd_sign(&args[1..], format),
        "verify-sig" => cmd_verify_sig(&args[1..], format),
        "pack-delta" => cmd_pack_delta(&args[1..], format),
        "unpack-delta" => cmd_unpack_delta(&args[1..], format),
        "build-release" => cmd_build_release(&args[1..], format),
        "check" => cmd_check(&args[1..], format),
        "stage" => cmd_stage(&args[1..], format),
        "apply" | "apply-plan" => cmd_apply(&args[1..], format),
        other => Err(UpdateError::InvalidArgument {
            message: format!("unknown subcommand '{other}'; run 'nodu-updater --help'"),
        }),
    }
}

fn normalize_equals_flags(raw_args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw_args.len());
    for arg in raw_args {
        if arg.starts_with("--")
            && let Some((flag, val)) = arg.split_once('=')
        {
            out.push(flag.to_owned());
            out.push(val.to_owned());
        } else {
            out.push(arg.clone());
        }
    }
    out
}

fn next_value<'a>(args: &'a [String], idx: &mut usize, flag: &str) -> Result<&'a str, UpdateError> {
    *idx += 1;
    args.get(*idx)
        .map(String::as_str)
        .ok_or_else(|| UpdateError::InvalidArgument {
            message: format!("missing value for {flag}"),
        })
}

fn required_opt<T>(opt: Option<T>, flag: &str) -> Result<T, UpdateError> {
    opt.ok_or_else(|| UpdateError::InvalidArgument {
        message: format!("missing required flag {flag}"),
    })
}

fn print_json<T: Serialize>(value: &T) -> Result<(), UpdateError> {
    let text = serde_json::to_string(value).map_err(|source| UpdateError::Json {
        context: "cli-stdout".to_owned(),
        source,
    })?;
    println!("{text}");
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilePermMode {
    DefaultPerm,
    SecretOwnerOnly,
}

fn write_text_file(path: &Path, content: &str, perm_mode: FilePermMode) -> Result<(), UpdateError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| UpdateError::Io {
            context: format!("creating parent directory '{}'", parent.display()),
            source: err,
        })?;
    }
    #[cfg(unix)]
    if perm_mode == FilePermMode::SecretOwnerOnly {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|err| UpdateError::Io {
                context: format!("opening secret key file '{}'", path.display()),
                source: err,
            })?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|err| UpdateError::Io {
                context: format!("restricting secret key permissions on '{}'", path.display()),
                source: err,
            })?;
        file.write_all(content.as_bytes())
            .map_err(|err| UpdateError::Io {
                context: format!("writing '{}'", path.display()),
                source: err,
            })?;
        file.flush().map_err(|err| UpdateError::Io {
            context: format!("flushing '{}'", path.display()),
            source: err,
        })?;
        return Ok(());
    }
    #[cfg(not(unix))]
    let _ = perm_mode;

    fs::write(path, content).map_err(|err| UpdateError::Io {
        context: format!("writing '{}'", path.display()),
        source: err,
    })
}

fn cmd_keygen(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut out_public: Option<PathBuf> = None;
    let mut out_secret: Option<PathBuf> = None;
    let mut print_secret = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--out-public" => {
                out_public = Some(PathBuf::from(next_value(args, &mut idx, "--out-public")?));
            }
            "--out-secret" => {
                out_secret = Some(PathBuf::from(next_value(args, &mut idx, "--out-secret")?));
            }
            "--print-secret" => {
                print_secret = true;
            }
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for keygen"),
                });
            }
        }
        idx += 1;
    }

    if out_secret.is_none() && !print_secret {
        return Err(UpdateError::InvalidArgument {
            message:
                "refusing to output secret key without explicit destination: pass --out-secret <path> or --print-secret"
                    .to_owned(),
        });
    }

    let pair = keygen()?;
    if let Some(pub_path) = &out_public {
        write_text_file(
            pub_path,
            &format!("{}\n", pair.public_key_hex),
            FilePermMode::DefaultPerm,
        )?;
    }
    if let Some(sec_path) = &out_secret {
        write_text_file(
            sec_path,
            &format!("{}\n", pair.secret_pkcs8_hex),
            FilePermMode::SecretOwnerOnly,
        )?;
    }

    match format {
        OutputFormat::Json => {
            if print_secret {
                print_json(&serde_json::json!({
                    "ok": true,
                    "publicKeyHex": pair.public_key_hex,
                    "secretPkcs8Hex": pair.secret_pkcs8_hex,
                    "secretRedacted": false,
                    "outPublic": out_public,
                    "outSecret": out_secret,
                }))?;
            } else {
                print_json(&serde_json::json!({
                    "ok": true,
                    "publicKeyHex": pair.public_key_hex,
                    "secretRedacted": true,
                    "outPublic": out_public,
                    "outSecret": out_secret,
                }))?;
            }
        }
        OutputFormat::Human => {
            println!("publicKeyHex: {}", pair.public_key_hex);
            if print_secret {
                println!("secretPkcs8Hex: {}", pair.secret_pkcs8_hex);
            }
        }
    }
    Ok(())
}

fn cmd_sign(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut input: Option<PathBuf> = None;
    let mut output_sig: Option<PathBuf> = None;
    let mut secret_key_file: Option<PathBuf> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--input" => input = Some(PathBuf::from(next_value(args, &mut idx, "--input")?)),
            "--output-sig" => {
                output_sig = Some(PathBuf::from(next_value(args, &mut idx, "--output-sig")?));
            }
            "--secret-key-file" => {
                secret_key_file = Some(PathBuf::from(next_value(
                    args,
                    &mut idx,
                    "--secret-key-file",
                )?));
            }
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for sign"),
                });
            }
        }
        idx += 1;
    }

    let input_path = required_opt(input, "--input")?;
    let output_sig_path = required_opt(output_sig, "--output-sig")?;
    let signer = SigningKey::from_file_or_env(secret_key_file.as_deref())?;
    let payload = fs::read(&input_path).map_err(|err| UpdateError::Io {
        context: format!("reading '{}'", input_path.display()),
        source: err,
    })?;
    let sig_hex = signer.sign_detached_hex(&payload);
    write_text_file(
        &output_sig_path,
        &format!("{sig_hex}\n"),
        FilePermMode::DefaultPerm,
    )?;

    match format {
        OutputFormat::Json => print_json(&serde_json::json!({
            "ok": true,
            "input": input_path,
            "outputSig": output_sig_path,
            "signatureHex": sig_hex,
            "publicKeyHex": signer.public_key_hex(),
        }))?,
        OutputFormat::Human => {
            println!(
                "signed {} -> {}",
                input_path.display(),
                output_sig_path.display()
            );
        }
    }
    Ok(())
}

fn cmd_verify_sig(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut input: Option<PathBuf> = None;
    let mut sig: Option<PathBuf> = None;
    let mut trust_hex: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--input" => input = Some(PathBuf::from(next_value(args, &mut idx, "--input")?)),
            "--sig" => sig = Some(PathBuf::from(next_value(args, &mut idx, "--sig")?)),
            "--trust-public-key-hex" => {
                trust_hex = Some(next_value(args, &mut idx, "--trust-public-key-hex")?.to_owned());
            }
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for verify-sig"),
                });
            }
        }
        idx += 1;
    }

    let input_path = required_opt(input, "--input")?;
    let sig_path = required_opt(sig, "--sig")?;
    let trust = resolve_trust_root(trust_hex.as_deref())?;
    let payload = fs::read(&input_path).map_err(|err| UpdateError::Io {
        context: format!("reading '{}'", input_path.display()),
        source: err,
    })?;
    let sig_text = fs::read_to_string(&sig_path).map_err(|err| UpdateError::Io {
        context: format!("reading '{}'", sig_path.display()),
        source: err,
    })?;
    trust.verify_detached_hex(&payload, &sig_text, &input_path.display().to_string())?;

    match format {
        OutputFormat::Json => print_json(&serde_json::json!({
            "ok": true,
            "input": input_path,
            "sig": sig_path,
            "publicKeyHex": trust.public_key_hex(),
        }))?,
        OutputFormat::Human => {
            println!("verified signature for {}", input_path.display());
        }
    }
    Ok(())
}

fn cmd_pack_delta(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut base: Option<PathBuf> = None;
    let mut target: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--base" => base = Some(PathBuf::from(next_value(args, &mut idx, "--base")?)),
            "--target" => target = Some(PathBuf::from(next_value(args, &mut idx, "--target")?)),
            "--output" => output = Some(PathBuf::from(next_value(args, &mut idx, "--output")?)),
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for pack-delta"),
                });
            }
        }
        idx += 1;
    }

    let base_path = required_opt(base, "--base")?;
    let target_path = required_opt(target, "--target")?;
    let output_path = required_opt(output, "--output")?;

    let base_bytes = fs::read(&base_path).map_err(|err| UpdateError::Io {
        context: format!("reading '{}'", base_path.display()),
        source: err,
    })?;
    let target_bytes = fs::read(&target_path).map_err(|err| UpdateError::Io {
        context: format!("reading '{}'", target_path.display()),
        source: err,
    })?;
    let patch_bytes = pack_delta(&base_bytes, &target_bytes)?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| UpdateError::Io {
            context: format!("creating parent directory '{}'", parent.display()),
            source: err,
        })?;
    }
    fs::write(&output_path, &patch_bytes).map_err(|err| UpdateError::Io {
        context: format!("writing '{}'", output_path.display()),
        source: err,
    })?;

    match format {
        OutputFormat::Json => print_json(&serde_json::json!({
            "ok": true,
            "baseSize": base_bytes.len(),
            "targetSize": target_bytes.len(),
            "patchSize": patch_bytes.len(),
            "baseSha256": sha256_hex(&base_bytes),
            "targetSha256": sha256_hex(&target_bytes),
            "patchSha256": sha256_hex(&patch_bytes),
            "output": output_path,
        }))?,
        OutputFormat::Human => {
            println!(
                "packed delta {} -> {} ({} bytes)",
                base_path.display(),
                output_path.display(),
                patch_bytes.len()
            );
        }
    }
    Ok(())
}

fn cmd_unpack_delta(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut base: Option<PathBuf> = None;
    let mut patch: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--base" => base = Some(PathBuf::from(next_value(args, &mut idx, "--base")?)),
            "--patch" => patch = Some(PathBuf::from(next_value(args, &mut idx, "--patch")?)),
            "--output" => output = Some(PathBuf::from(next_value(args, &mut idx, "--output")?)),
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for unpack-delta"),
                });
            }
        }
        idx += 1;
    }

    let base_path = required_opt(base, "--base")?;
    let patch_path = required_opt(patch, "--patch")?;
    let output_path = required_opt(output, "--output")?;

    let base_bytes = fs::read(&base_path).map_err(|err| UpdateError::Io {
        context: format!("reading '{}'", base_path.display()),
        source: err,
    })?;
    let patch_bytes = fs::read(&patch_path).map_err(|err| UpdateError::Io {
        context: format!("reading '{}'", patch_path.display()),
        source: err,
    })?;
    let target_bytes = unpack_delta(&base_bytes, &patch_bytes)?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| UpdateError::Io {
            context: format!("creating parent directory '{}'", parent.display()),
            source: err,
        })?;
    }
    fs::write(&output_path, &target_bytes).map_err(|err| UpdateError::Io {
        context: format!("writing '{}'", output_path.display()),
        source: err,
    })?;

    match format {
        OutputFormat::Json => print_json(&serde_json::json!({
            "ok": true,
            "baseSize": base_bytes.len(),
            "targetSize": target_bytes.len(),
            "targetSha256": sha256_hex(&target_bytes),
            "output": output_path,
        }))?,
        OutputFormat::Human => {
            println!(
                "unpacked delta -> {} ({} bytes)",
                output_path.display(),
                target_bytes.len()
            );
        }
    }
    Ok(())
}

fn cmd_build_release(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut app_root: Option<PathBuf> = None;
    let mut version: Option<SemVer> = None;
    let mut platform: Option<String> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut prev_app_root: Option<PathBuf> = None;
    let mut prev_version: Option<SemVer> = None;
    let mut secret_key_file: Option<PathBuf> = None;
    let mut notes: Option<String> = None;
    let mut channel = "stable".to_owned();
    let mut min_runtime_version: Option<SemVer> = None;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--app-root" => {
                app_root = Some(PathBuf::from(next_value(args, &mut idx, "--app-root")?));
            }
            "--version" => {
                version = Some(next_value(args, &mut idx, "--version")?.parse()?);
            }
            "--platform" => {
                platform = Some(next_value(args, &mut idx, "--platform")?.to_owned());
            }
            "--out-dir" => {
                out_dir = Some(PathBuf::from(next_value(args, &mut idx, "--out-dir")?));
            }
            "--prev-app-root" => {
                prev_app_root = Some(PathBuf::from(next_value(
                    args,
                    &mut idx,
                    "--prev-app-root",
                )?));
            }
            "--prev-version" => {
                prev_version = Some(next_value(args, &mut idx, "--prev-version")?.parse()?);
            }
            "--secret-key-file" => {
                secret_key_file = Some(PathBuf::from(next_value(
                    args,
                    &mut idx,
                    "--secret-key-file",
                )?));
            }
            "--notes" => {
                notes = Some(next_value(args, &mut idx, "--notes")?.to_owned());
            }
            "--channel" => {
                next_value(args, &mut idx, "--channel")?.clone_into(&mut channel);
            }
            "--min-runtime-version" => {
                min_runtime_version =
                    Some(next_value(args, &mut idx, "--min-runtime-version")?.parse()?);
            }
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for build-release"),
                });
            }
        }
        idx += 1;
    }

    let previous = match (prev_app_root, prev_version) {
        (Some(root), Some(ver)) => Some(PreviousRelease {
            app_root: root,
            version: ver,
        }),
        (None, None) => None,
        _ => {
            return Err(UpdateError::InvalidArgument {
                message: "--prev-app-root and --prev-version must be provided together".to_owned(),
            });
        }
    };

    let app_root_path = required_opt(app_root, "--app-root")?;
    let target_ver = required_opt(version, "--version")?;
    let target_plat = required_opt(platform, "--platform")?;
    let out_dir_path = required_opt(out_dir, "--out-dir")?;
    let signer = SigningKey::from_file_or_env(secret_key_file.as_deref())?;

    let report = build_release(&BuildReleaseOptions {
        app_root: &app_root_path,
        version: target_ver,
        platform: target_plat,
        out_dir: &out_dir_path,
        previous,
        signing_key: &signer,
        channel,
        notes,
        min_runtime_version,
        published_at: None,
    })?;

    match format {
        OutputFormat::Json => {
            let mut val = serde_json::to_value(&report).map_err(|source| UpdateError::Json {
                context: "build-release".to_owned(),
                source,
            })?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("ok".to_owned(), serde_json::Value::Bool(true));
            }
            print_json(&val)?;
        }
        OutputFormat::Human => {
            println!(
                "built release {} ({}) -> {} ({} files, {} new blobs)",
                report.version,
                report.platform,
                out_dir_path.display(),
                report.file_count,
                report.blobs_written
            );
        }
    }
    Ok(())
}

fn cmd_check(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut app_root: Option<PathBuf> = None;
    let mut current_version: Option<SemVer> = None;
    let mut platform: Option<String> = None;
    let mut feed_url: Option<String> = None;
    let mut runtime_version: Option<SemVer> = None;
    let mut trust_hex: Option<String> = None;
    let mut version_policy = VersionPolicy::UpgradeOnly;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--app-root" => {
                app_root = Some(PathBuf::from(next_value(args, &mut idx, "--app-root")?));
            }
            "--current-version" => {
                current_version = Some(next_value(args, &mut idx, "--current-version")?.parse()?);
            }
            "--platform" => {
                platform = Some(next_value(args, &mut idx, "--platform")?.to_owned());
            }
            "--feed-url" => {
                feed_url = Some(next_value(args, &mut idx, "--feed-url")?.to_owned());
            }
            "--runtime-version" => {
                runtime_version = Some(next_value(args, &mut idx, "--runtime-version")?.parse()?);
            }
            "--trust-public-key-hex" => {
                trust_hex = Some(next_value(args, &mut idx, "--trust-public-key-hex")?.to_owned());
            }
            "--allow-downgrade" => {
                version_policy = VersionPolicy::AllowExplicitTarget;
            }
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for check"),
                });
            }
        }
        idx += 1;
    }

    let opts = CheckOptions {
        app_root: required_opt(app_root, "--app-root")?,
        current_version: required_opt(current_version, "--current-version")?,
        platform: required_opt(platform, "--platform")?,
        feed_url: required_opt(feed_url, "--feed-url")?,
        current_runtime_version: runtime_version,
        trust_root: resolve_trust_root(trust_hex.as_deref())?,
        version_policy,
    };

    let rt = build_tokio_runtime()?;
    let report = rt.block_on(check_update(&opts))?;

    match format {
        OutputFormat::Json => {
            let mut val = serde_json::to_value(&report).map_err(|source| UpdateError::Json {
                context: "check".to_owned(),
                source,
            })?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("ok".to_owned(), serde_json::Value::Bool(true));
            }
            print_json(&val)?;
        }
        OutputFormat::Human => {
            if report.update_available {
                println!(
                    "update available: {} -> {} (strategy: {}, ~{} bytes)",
                    report.current_version,
                    report.latest_version,
                    report
                        .strategy
                        .map_or_else(|| "unknown".to_owned(), |s| s.to_string()),
                    report.estimated_download_bytes
                );
            } else {
                println!(
                    "up to date: installed {} (remote {})",
                    report.current_version, report.latest_version
                );
            }
        }
    }
    Ok(())
}

fn cmd_stage(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut app_root: Option<PathBuf> = None;
    let mut current_version: Option<SemVer> = None;
    let mut platform: Option<String> = None;
    let mut feed_url: Option<String> = None;
    let mut staging_root: Option<PathBuf> = None;
    let mut runtime_version: Option<SemVer> = None;
    let mut trust_hex: Option<String> = None;
    let mut version_policy = VersionPolicy::UpgradeOnly;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--app-root" => {
                app_root = Some(PathBuf::from(next_value(args, &mut idx, "--app-root")?));
            }
            "--current-version" => {
                current_version = Some(next_value(args, &mut idx, "--current-version")?.parse()?);
            }
            "--platform" => {
                platform = Some(next_value(args, &mut idx, "--platform")?.to_owned());
            }
            "--feed-url" => {
                feed_url = Some(next_value(args, &mut idx, "--feed-url")?.to_owned());
            }
            "--staging-root" => {
                staging_root = Some(PathBuf::from(next_value(args, &mut idx, "--staging-root")?));
            }
            "--runtime-version" => {
                runtime_version = Some(next_value(args, &mut idx, "--runtime-version")?.parse()?);
            }
            "--trust-public-key-hex" => {
                trust_hex = Some(next_value(args, &mut idx, "--trust-public-key-hex")?.to_owned());
            }
            "--allow-downgrade" => {
                version_policy = VersionPolicy::AllowExplicitTarget;
            }
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for stage"),
                });
            }
        }
        idx += 1;
    }

    let opts = StageOptions {
        app_root: required_opt(app_root, "--app-root")?,
        current_version: required_opt(current_version, "--current-version")?,
        platform: required_opt(platform, "--platform")?,
        feed_url: required_opt(feed_url, "--feed-url")?,
        staging_root,
        current_runtime_version: runtime_version,
        trust_root: resolve_trust_root(trust_hex.as_deref())?,
        version_policy,
    };

    let rt = build_tokio_runtime()?;
    let report = rt.block_on(stage_update(&opts))?;

    match format {
        OutputFormat::Json => {
            let mut val = serde_json::to_value(&report).map_err(|source| UpdateError::Json {
                context: "stage".to_owned(),
                source,
            })?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("ok".to_owned(), serde_json::Value::Bool(true));
            }
            print_json(&val)?;
        }
        OutputFormat::Human => {
            println!(
                "staged {} -> {} ({} staged, {} unchanged, {} bytes downloaded) plan: {}",
                report.source_version,
                report.target_version,
                report.staged_files,
                report.unchanged_files,
                report.downloaded_bytes,
                report.plan_path.display()
            );
        }
    }
    Ok(())
}

fn cmd_apply(args: &[String], format: OutputFormat) -> Result<(), UpdateError> {
    let mut plan: Option<PathBuf> = None;
    let mut expected_app_root: Option<PathBuf> = None;
    let mut trust_hex: Option<String> = None;
    let mut version_policy = VersionPolicy::UpgradeOnly;
    let mut cleanup_sentinel: Option<PathBuf> = None;
    let mut wait_pid: Option<u32> = None;
    let mut wait_lock_file: Option<PathBuf> = None;
    let mut wait_timeout = DEFAULT_WAIT_TIMEOUT;
    let mut bundle_root: Option<PathBuf> = None;
    let mut signature_mode = None;
    let mut relaunch_bin: Option<PathBuf> = None;
    let mut relaunch_args: Vec<String> = Vec::new();
    let mut inject_fail_after: Option<usize> = None;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--plan" => {
                plan = Some(PathBuf::from(next_value(args, &mut idx, "--plan")?));
            }
            "--app-root" => {
                expected_app_root = Some(PathBuf::from(next_value(args, &mut idx, "--app-root")?));
            }
            "--trust-public-key-hex" => {
                trust_hex = Some(next_value(args, &mut idx, "--trust-public-key-hex")?.to_owned());
            }
            "--allow-downgrade" => {
                version_policy = VersionPolicy::AllowExplicitTarget;
            }
            "--cleanup-sentinel" => {
                cleanup_sentinel = Some(PathBuf::from(next_value(
                    args,
                    &mut idx,
                    "--cleanup-sentinel",
                )?));
            }
            "--wait-pid" => {
                let raw = next_value(args, &mut idx, "--wait-pid")?;
                wait_pid = Some(
                    raw.parse::<u32>()
                        .map_err(|_| UpdateError::InvalidArgument {
                            message: format!("invalid --wait-pid '{raw}'"),
                        })?,
                );
            }
            "--wait-lock-file" => {
                wait_lock_file = Some(PathBuf::from(next_value(
                    args,
                    &mut idx,
                    "--wait-lock-file",
                )?));
            }
            "--wait-timeout-ms" => {
                let raw = next_value(args, &mut idx, "--wait-timeout-ms")?;
                let ms = raw
                    .parse::<u64>()
                    .map_err(|_| UpdateError::InvalidArgument {
                        message: format!("invalid --wait-timeout-ms '{raw}'"),
                    })?;
                wait_timeout = Duration::from_millis(ms);
            }
            "--bundle-root" => {
                bundle_root = Some(PathBuf::from(next_value(args, &mut idx, "--bundle-root")?));
            }
            "--signature-mode" => {
                signature_mode = Some(next_value(args, &mut idx, "--signature-mode")?.parse()?);
            }
            "--relaunch-bin" => {
                relaunch_bin = Some(PathBuf::from(next_value(args, &mut idx, "--relaunch-bin")?));
            }
            "--relaunch-arg" => {
                relaunch_args.push(next_value(args, &mut idx, "--relaunch-arg")?.to_owned());
            }
            "--inject-fail-after" => {
                let raw = next_value(args, &mut idx, "--inject-fail-after")?;
                inject_fail_after =
                    Some(
                        raw.parse::<usize>()
                            .map_err(|_| UpdateError::InvalidArgument {
                                message: format!("invalid --inject-fail-after '{raw}'"),
                            })?,
                    );
            }
            "--json" => {}
            other => {
                return Err(UpdateError::InvalidArgument {
                    message: format!("unexpected flag '{other}' for apply"),
                });
            }
        }
        idx += 1;
    }

    if !relaunch_args.is_empty() && relaunch_bin.is_none() {
        return Err(UpdateError::InvalidArgument {
            message: "--relaunch-arg requires --relaunch-bin".to_owned(),
        });
    }
    let relaunch = relaunch_bin.map(|program| RelaunchCommand {
        program,
        args: relaunch_args,
    });

    // CLI and hot updates can omit the bundle flags. The applier derives the
    // actual bundle from the verified installation and checks its signature.
    let signature_mode =
        signature_mode.unwrap_or(if cfg!(target_os = "macos") && bundle_root.is_none() {
            BundleSignatureMode::AdHoc
        } else {
            BundleSignatureMode::Preserve
        });
    let opts = ApplyOptions {
        plan_path: required_opt(plan, "--plan")?,
        expected_app_root,
        trust_root: resolve_trust_root(trust_hex.as_deref())?,
        version_policy,
        cleanup_sentinel,
        wait_pid,
        wait_lock_file,
        wait_timeout,
        bundle_root,
        signature_mode,
        relaunch,
        fault_after_ops: inject_fail_after,
        codesign_bin_override: None,
    };

    let report = apply_plan(&opts)?;

    match format {
        OutputFormat::Json => {
            let mut val = serde_json::to_value(&report).map_err(|source| UpdateError::Json {
                context: "apply".to_owned(),
                source,
            })?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("ok".to_owned(), serde_json::Value::Bool(true));
            }
            print_json(&val)?;
        }
        OutputFormat::Human => {
            println!(
                "applied update {} -> {} ({} updated, {} removed, strategy: {})",
                report.previous_version,
                report.applied_version,
                report.applied_files,
                report.removed_files,
                report.strategy
            );
            if let Some(warning) = &report.relaunch_warning {
                eprintln!("warning: {warning}");
            }
        }
    }
    Ok(())
}

fn resolve_trust_root(trust_hex: Option<&str>) -> Result<TrustRoot, UpdateError> {
    match trust_hex {
        Some(hex) => TrustRoot::from_public_key_hex(hex),
        None => Ok(TrustRoot::production_default()),
    }
}

fn build_tokio_runtime() -> Result<tokio::runtime::Runtime, UpdateError> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| UpdateError::Io {
            context: "initializing tokio runtime".to_owned(),
            source: err,
        })
}
