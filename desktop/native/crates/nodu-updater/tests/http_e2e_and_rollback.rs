// SPDX-License-Identifier: MIT
//! End-to-end HTTP server, zero-download unchanged toolkit proof, multi-version fallback,
//! Windows `Data/` preservation, mid-swap fault-injection rollback, and CLI subprocess tests.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use fs2::FileExt;
use nodu_updater::{
    ApplyOptions, ApplyReceipt, ApplyStrategy, BuildReleaseOptions, BundleSignatureMode,
    CheckOptions, CheckStatus, PreviousRelease, RelaunchCommand, SigningKey, StageOptions,
    TransferMode, TrustRoot, VersionPolicy, apply_plan, build_release, check_update, keygen,
    scan_app_tree, sha256_hex, stage_update,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

struct MockFeedServer {
    base_url: String,
    hits: Arc<Mutex<BTreeMap<String, usize>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl MockFeedServer {
    async fn start(root_dir: PathBuf) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock HTTP server");
        let addr = listener.local_addr().expect("local_addr");
        let hits = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
        let hits_bg = Arc::clone(&hits);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break; };
                        let root = root_dir.clone();
                        let hits_req = Arc::clone(&hits_bg);
                        tokio::spawn(async move {
                            let mut req_buf = vec![0u8; 8192];
                            let Ok(n) = stream.read(&mut req_buf).await else { return; };
                            if n == 0 {
                                return;
                            }
                            let req_str = String::from_utf8_lossy(&req_buf[..n]);
                            let first_line = req_str.lines().next().unwrap_or_default();
                            let raw_path = first_line
                                .split_whitespace()
                                .nth(1)
                                .unwrap_or("/")
                                .trim_start_matches('/');

                            {
                                let mut map = hits_req.lock().expect("hits mutex");
                                *map.entry(raw_path.to_owned()).or_insert(0) += 1;
                            }

                            if raw_path.contains("..") {
                                let _ = stream
                                    .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                    .await;
                                return;
                            }

                            let disk_path = root.join(raw_path);
                            match fs::read(&disk_path) {
                                Ok(body) => {
                                    let header = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        body.len()
                                    );
                                    let _ = stream.write_all(header.as_bytes()).await;
                                    let _ = stream.write_all(&body).await;
                                }
                                Err(_) => {
                                    let _ = stream
                                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found")
                                        .await;
                                }
                            }
                        });
                    }
                }
            }
        });

        Self {
            base_url: format!("http://{addr}"),
            hits,
            shutdown_tx: Some(shutdown_tx),
        }
    }

    fn reset_hits(&self) {
        self.hits.lock().expect("hits mutex").clear();
    }

    fn blob_request_count(&self) -> usize {
        self.hits
            .lock()
            .expect("hits mutex")
            .iter()
            .filter(|(path, _)| path.starts_with("blobs/"))
            .map(|(_, count)| *count)
            .sum()
    }

    fn pak_request_count(&self) -> usize {
        self.hits
            .lock()
            .expect("hits mutex")
            .iter()
            .filter(|(path, _)| path.starts_with("patches/"))
            .map(|(_, count)| *count)
            .sum()
    }
}

impl Drop for MockFeedServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

fn write_file_with_mode(root: &Path, rel: &str, content: &[u8], executable: bool) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(&path, content).expect("write test file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if executable { 0o755 } else { 0o644 };
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("chmod test file");
    }
    #[cfg(not(unix))]
    let _ = executable;
}

fn make_synthetic_bundle(size: usize, button_label: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(size + 128);
    let mut state: u64 = 0x243F_6A88_85A3_08D3;
    let mid = size / 2;
    let mut idx = 0u32;
    while out.len() < mid {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        out.extend_from_slice(format!("const c_{idx:05x}={state};\n").as_bytes());
        idx += 1;
    }
    out.extend_from_slice(format!("export const ACTION_BTN = \"{button_label}\";\n").as_bytes());
    while out.len() < size {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        out.extend_from_slice(format!("const t_{idx:05x}={state};\n").as_bytes());
        idx += 1;
    }
    out
}

fn populate_app_v200(root: &Path) {
    // 4.5 MB frontend bundle
    let bundle_v200 = make_synthetic_bundle(4_500_000, "Upload Code");
    write_file_with_mode(root, "lib/frontend/bundle.js", &bundle_v200, false);
    write_file_with_mode(root, "build-info.json", b"{\"version\":\"2.0.0\"}\n", false);
    write_file_with_mode(
        root,
        "lib/backend/main.js",
        b"console.log('backend v200');\n",
        false,
    );
    write_file_with_mode(
        root,
        "lib/backend/legacy-helper.js",
        b"// removed in 2.0.2\n",
        false,
    );
    write_file_with_mode(
        root,
        "resources/bin/darwin-arm64/nodu-embedded",
        b"\x7fELF-mock-sidecar-v200",
        true,
    );
    // Heavy unchanged embedded toolchains
    write_file_with_mode(
        root,
        "resources/toolkits/arm-none-eabi/bin/arm-none-eabi-gcc",
        &vec![0x55; 512 * 1024],
        true,
    );
    write_file_with_mode(
        root,
        "resources/wasi/clang.wasm",
        &vec![0x61; 384 * 1024],
        false,
    );
}

#[tokio::test]
async fn base_updates_do_not_stage_full_esp32_resources_or_cross_install_types() {
    let tmp = TempDir::new().expect("isolated profiles");
    let keys = keygen().expect("ephemeral key");
    let signer = SigningKey::from_pkcs8_hex(&keys.secret_pkcs8_hex).expect("signer");
    let trust = TrustRoot::from_public_key_hex(&keys.public_key_hex).expect("trust");
    let feed = tmp.path().join("feed");
    let base = tmp.path().join("base");
    let full = tmp.path().join("full");
    let client = tmp.path().join("client");
    let ordinary = tmp.path().join("ordinary");
    let host = "win32-x64";
    let old = b"{\"profile\":\"base\",\"version\":\"2.1.0\"}";
    let new = b"{\"profile\":\"base\",\"version\":\"2.1.1\"}";
    let archive = "resources/arduino/offline/win32-x64/downloads/packages/compiler.zip";
    write_file_with_mode(&client, "build-info.json", old, false);
    write_file_with_mode(&client, "Data/project.ino", b"keep", false);
    write_file_with_mode(&base, "build-info.json", new, false);
    write_file_with_mode(
        &ordinary,
        "build-info.json",
        br#"{"version":"2.1.0"}"#,
        false,
    );
    write_file_with_mode(
        &full,
        "build-info.json",
        br#"{"profile":"full","version":"2.1.1"}"#,
        false,
    );
    write_file_with_mode(&full, archive, b"full installer only", false);
    let publish = |root: &Path, previous: &Path| {
        build_release(&BuildReleaseOptions {
            app_root: root,
            version: "2.1.1".parse().unwrap(),
            platform: host.to_owned(),
            out_dir: &feed,
            previous: Some(PreviousRelease {
                app_root: previous.to_path_buf(),
                version: "2.1.0".parse().unwrap(),
            }),
            signing_key: &signer,
            channel: "stable".to_owned(),
            notes: None,
            min_runtime_version: None,
            published_at: None,
        })
    };
    let original = publish(&full, &ordinary).expect("legacy and full retain their feed");
    assert_eq!(original.platform, host);
    let index = feed.join("latest-win32-x64.json");
    let existing = fs::read(&index).unwrap();
    let server = MockFeedServer::start(feed.clone()).await;
    let check = CheckOptions {
        app_root: client.clone(),
        current_version: "2.1.0".parse().unwrap(),
        platform: host.to_owned(),
        feed_url: server.base_url.clone(),
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    };
    let stage = StageOptions {
        app_root: client.clone(),
        current_version: check.current_version.clone(),
        platform: host.to_owned(),
        feed_url: server.base_url.clone(),
        current_runtime_version: None,
        trust_root: trust,
        staging_root: None,
        version_policy: VersionPolicy::UpgradeOnly,
    };
    check_update(&check)
        .await
        .expect_err("no fallback to full during check");
    stage_update(&stage)
        .await
        .expect_err("no fallback to full during staging");
    assert_eq!(server.blob_request_count(), 0);
    assert_eq!(server.pak_request_count(), 0);
    assert!(
        server
            .hits
            .lock()
            .unwrap()
            .keys()
            .all(|p| p.starts_with("latest-win32-x64-base.json"))
    );
    assert!(!client.join(".nodu-update").exists());
    for (target, previous) in [(&base, &ordinary), (&full, &client)] {
        assert_eq!(
            publish(target, previous).unwrap_err().code(),
            "platform_mismatch"
        );
    }
    assert_eq!(fs::read(&index).unwrap(), existing);
    assert!(!feed.join("latest-win32-x64-base.json").exists());
    // A server might accidentally put a valid full-release index under the base filename.
    for ext in ["json", "json.sig"] {
        fs::copy(
            feed.join(format!("latest-{host}.{ext}")),
            feed.join(format!("latest-{host}-base.{ext}")),
        )
        .unwrap();
    }
    assert_eq!(
        check_update(&check).await.unwrap_err().code(),
        "platform_mismatch"
    );
    assert_eq!(
        stage_update(&stage).await.unwrap_err().code(),
        "platform_mismatch"
    );
    assert_eq!(server.blob_request_count() + server.pak_request_count(), 0);
    for ext in ["json", "json.sig"] {
        fs::remove_file(feed.join(format!("latest-{host}-base.{ext}"))).unwrap();
    }
    let light = publish(&base, &client).expect("base release");
    assert_eq!(light.platform, "win32-x64-base");
    assert_eq!(fs::read(&index).unwrap(), existing);
    for suffix in ["", "-base"] {
        for name in [
            format!("latest-{host}{suffix}.json"),
            format!("manifests/manifest-2.1.1-{host}{suffix}.json"),
            format!("patches/patch-2.1.0-to-2.1.1-{host}{suffix}.pak"),
        ] {
            assert!(feed.join(&name).is_file(), "missing {name}");
        }
    }
    let report = check_update(&check).await.unwrap();
    assert_eq!(report.platform, light.platform);
    assert!(report.update_available);
    let staged = stage_update(&stage).await.unwrap();
    assert_eq!(staged.platform, light.platform);
    assert_eq!(server.pak_request_count(), 1);
    assert_eq!(server.blob_request_count(), 0);
    let mut apply = ApplyOptions::new(staged.plan_path);
    apply.trust_root = trust;
    apply.expected_app_root = Some(client.clone());
    // A different installer may have replaced the app since the check.
    fs::copy(
        ordinary.join("build-info.json"),
        client.join("build-info.json"),
    )
    .unwrap();
    assert_eq!(apply_plan(&apply).unwrap_err().code(), "platform_mismatch");
    assert_eq!(
        fs::read(client.join("build-info.json")).unwrap(),
        fs::read(ordinary.join("build-info.json")).unwrap()
    );
    write_file_with_mode(&client, "build-info.json", old, false);
    apply_plan(&apply).expect("apply same-profile plan");
    assert_eq!(fs::read(client.join("build-info.json")).unwrap(), new);
    assert!(!client.join(archive).exists());
    assert_eq!(fs::read(client.join("Data/project.ino")).unwrap(), b"keep");

    let mut standard = stage;
    standard.app_root = ordinary.clone();
    let mut apply = ApplyOptions::new(stage_update(&standard).await.unwrap().plan_path);
    apply.trust_root = trust;
    apply.expected_app_root = Some(ordinary.clone());
    apply_plan(&apply).expect("apply ordinary release");
    assert_eq!(
        fs::read(ordinary.join(archive)).unwrap(),
        b"full installer only"
    );
}

#[tokio::test]
async fn http_e2e_frontend_reload_zero_blob_downloads_multi_version_jump_and_rollback() {
    let temp = TempDir::new().expect("sandbox tempdir");
    let keypair = keygen().expect("keygen");
    let signer = SigningKey::from_pkcs8_hex(&keypair.secret_pkcs8_hex).expect("signer");
    let trust = TrustRoot::from_public_key_hex(&keypair.public_key_hex).expect("trust");
    let platform = "darwin-arm64";

    // Build source trees for v2.0.0, v2.0.1 (UI-only button label edit), and v2.0.2 (native sidecar + backend + removal)
    let tree_v200 = temp.path().join("release-v200");
    let tree_v201 = temp.path().join("release-v201");
    let tree_v202 = temp.path().join("release-v202");
    let feed_dir = temp.path().join("feed");

    populate_app_v200(&tree_v200);
    populate_app_v200(&tree_v201);
    let bundle_v201 = make_synthetic_bundle(4_500_000, "Flash Firmware Now!");
    write_file_with_mode(&tree_v201, "lib/frontend/bundle.js", &bundle_v201, false);
    write_file_with_mode(
        &tree_v201,
        "build-info.json",
        b"{\"version\":\"2.0.1\"}\n",
        false,
    );

    populate_app_v200(&tree_v202);
    write_file_with_mode(&tree_v202, "lib/frontend/bundle.js", &bundle_v201, false);
    write_file_with_mode(
        &tree_v202,
        "build-info.json",
        b"{\"version\":\"2.0.2\"}\n",
        false,
    );
    write_file_with_mode(
        &tree_v202,
        "resources/bin/darwin-arm64/nodu-embedded",
        b"\x7fELF-mock-sidecar-v202-upgraded",
        true,
    );
    write_file_with_mode(
        &tree_v202,
        "lib/backend/new-worker.js",
        b"export const worker = 202;\n",
        false,
    );
    fs::remove_file(tree_v202.join("lib/backend/legacy-helper.js")).expect("remove legacy in v202");

    // Publish 2.0.0, then 2.0.1 (with direct delta from 2.0.0)
    build_release(&BuildReleaseOptions {
        app_root: &tree_v200,
        version: "2.0.0".parse().expect("v200"),
        platform: platform.to_owned(),
        out_dir: &feed_dir,
        previous: None,
        signing_key: &signer,
        channel: "stable".to_owned(),
        notes: Some("Initial 2.0.0".to_owned()),
        min_runtime_version: Some("32.0.0".parse().expect("rt")),
        published_at: Some("2026-12-07T00:00:00Z".to_owned()),
    })
    .expect("build 2.0.0");

    let r201 = build_release(&BuildReleaseOptions {
        app_root: &tree_v201,
        version: "2.0.1".parse().expect("v201"),
        platform: platform.to_owned(),
        out_dir: &feed_dir,
        previous: Some(PreviousRelease {
            app_root: tree_v200.clone(),
            version: "2.0.0".parse().expect("v200"),
        }),
        signing_key: &signer,
        channel: "stable".to_owned(),
        notes: Some("UI label polish".to_owned()),
        min_runtime_version: Some("32.0.0".parse().expect("rt")),
        published_at: Some("2026-12-07T01:00:00Z".to_owned()),
    })
    .expect("build 2.0.1");

    let pak_201_size = r201.patch_size.expect("2.0.0->2.0.1 pak size");
    assert!(
        pak_201_size < 10 * 1024,
        "4.5 MB JS single-label edit .pak must be < 10 KB, got {pak_201_size} bytes"
    );

    // Prepare installed client directory (with Windows-style portable `Data/` user folder inside app_root!)
    let client_app = temp.path().join("installed-nodu");
    populate_app_v200(&client_app);
    write_file_with_mode(
        &client_app,
        "Data/projects/stm32_blink/main.c",
        b"int main(void) { while (1) {} }\n",
        false,
    );
    write_file_with_mode(
        &client_app,
        "Data/user-settings.json",
        b"{\"theme\":\"minimal-light\"}\n",
        false,
    );

    let server = MockFeedServer::start(feed_dir.clone()).await;

    // 1. Check 2.0.0 -> 2.0.1: classifies FrontendReload & < 10 KB download
    let check_rep = check_update(&CheckOptions {
        app_root: client_app.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        current_runtime_version: Some("32.1.0".parse().expect("rt")),
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("check 2.0.0 -> 2.0.1");

    assert_eq!(check_rep.status, CheckStatus::UpdateAvailable);
    assert!(check_rep.update_available);
    assert_eq!(check_rep.strategy, Some(ApplyStrategy::FrontendReload));
    assert_eq!(check_rep.transfer_mode, TransferMode::PatchArchive);
    assert_eq!(check_rep.estimated_download_bytes, pak_201_size);
    assert_eq!(check_rep.modified_files, 2);
    assert_eq!(check_rep.unchanged_files, 5);

    // Check incompatible runtime classification (RequiresFullInstaller on check, RuntimeIncompatible on stage)
    let old_rt_check = check_update(&CheckOptions {
        app_root: client_app.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        current_runtime_version: Some("31.0.0".parse().expect("old rt")),
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("check with old runtime");
    assert_eq!(
        old_rt_check.strategy,
        Some(ApplyStrategy::RequiresFullInstaller)
    );

    let old_rt_stage_err = stage_update(&StageOptions {
        app_root: client_app.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        staging_root: None,
        current_runtime_version: Some("31.0.0".parse().expect("old rt")),
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect_err("stage with old runtime must fail");
    assert_eq!(old_rt_stage_err.code(), "runtime_incompatible");

    // 2. Stage 2.0.0 -> 2.0.1 and prove 0 HTTP blob requests for unchanged toolkits!
    server.reset_hits();
    let stage_rep = stage_update(&StageOptions {
        app_root: client_app.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        staging_root: None,
        current_runtime_version: Some("32.1.0".parse().expect("rt")),
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("stage 2.0.0 -> 2.0.1");

    assert_eq!(
        server.blob_request_count(),
        0,
        "unchanged toolkits must incur 0 HTTP blob requests"
    );
    assert_eq!(server.pak_request_count(), 1);
    assert_eq!(stage_rep.blob_requests, 0);
    assert_eq!(stage_rep.pak_requests, 1);
    assert_eq!(stage_rep.strategy, ApplyStrategy::FrontendReload);
    assert!(stage_rep.downloaded_bytes < 10 * 1024);

    #[cfg(unix)]
    let old_bundle_ino = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(client_app.join("lib/frontend/bundle.js"))
            .expect("old bundle meta")
            .ino()
    };

    // Default production TrustRoot MUST reject ephemeral-signed staged manifest at apply time!
    let wrong_trust_err = apply_plan(&ApplyOptions::new(stage_rep.plan_path.clone()))
        .expect_err("apply_plan with mismatched trust_root must fail closed");
    assert_eq!(wrong_trust_err.code(), "signature_invalid");

    let mut apply_opts_201 = ApplyOptions::new(stage_rep.plan_path.clone());
    apply_opts_201.trust_root = trust;
    apply_opts_201.expected_app_root = Some(client_app.clone());
    let apply_rep = apply_plan(&apply_opts_201).expect("apply 2.0.0 -> 2.0.1 FrontendReload");
    assert_eq!(apply_rep.strategy, ApplyStrategy::FrontendReload);
    assert_eq!(apply_rep.applied_version.to_string(), "2.0.1");

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let new_bundle_ino = fs::metadata(client_app.join("lib/frontend/bundle.js"))
            .expect("new bundle meta")
            .ino();
        assert_ne!(
            old_bundle_ino, new_bundle_ino,
            "atomic rename must allocate a fresh inode on Unix/macOS"
        );
    }
    assert_eq!(
        fs::read(client_app.join("lib/frontend/bundle.js")).expect("read upgraded bundle"),
        bundle_v201
    );
    assert_eq!(
        fs::read(client_app.join("Data/projects/stm32_blink/main.c")).expect("Data main.c intact"),
        b"int main(void) { while (1) {} }\n"
    );

    // 3. Replay / downgrade rejection when installed is 2.0.2 vs remote 2.0.1
    let same_check = check_update(&CheckOptions {
        app_root: client_app.clone(),
        current_version: "2.0.1".parse().expect("2.0.1"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("same version check");
    assert_eq!(same_check.status, CheckStatus::NotNeeded);
    assert!(!same_check.update_available);

    let downgrade_err = stage_update(&StageOptions {
        app_root: client_app.clone(),
        current_version: "2.1.0".parse().expect("2.1.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect_err("downgrade without AllowExplicitTarget must be rejected");
    assert_eq!(downgrade_err.code(), "downgrade_rejected");

    // 4. Tampered remote manifest signature rejection before staging
    let manifest_201_path = feed_dir.join("manifests/manifest-2.0.1-darwin-arm64.json");
    let orig_manifest_bytes = fs::read(&manifest_201_path).expect("read manifest 201");
    let mut tampered_manifest = orig_manifest_bytes.clone();
    tampered_manifest.push(b' ');
    fs::write(&manifest_201_path, &tampered_manifest).expect("write tampered manifest");

    let tamper_err = stage_update(&StageOptions {
        app_root: client_app.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect_err("tampered manifest must fail signature check");
    assert_eq!(tamper_err.code(), "signature_invalid");
    fs::write(&manifest_201_path, &orig_manifest_bytes).expect("restore manifest 201");

    // 5. Publish 2.0.2 with delta ONLY from 2.0.1, then test a multi-version jump from a fresh 2.0.0 client!
    build_release(&BuildReleaseOptions {
        app_root: &tree_v202,
        version: "2.0.2".parse().expect("v202"),
        platform: platform.to_owned(),
        out_dir: &feed_dir,
        previous: Some(PreviousRelease {
            app_root: tree_v201.clone(),
            version: "2.0.1".parse().expect("v201"),
        }),
        signing_key: &signer,
        channel: "stable".to_owned(),
        notes: Some("Native sidecar upgrade".to_owned()),
        min_runtime_version: None,
        published_at: Some("2026-12-07T02:00:00Z".to_owned()),
    })
    .expect("build 2.0.2");

    let jump_client = temp.path().join("jump-client-v200");
    populate_app_v200(&jump_client);
    write_file_with_mode(
        &jump_client,
        "Data/projects/k210_demo/app.py",
        b"print('preserve portable user data')\n",
        false,
    );

    server.reset_hits();
    let jump_stage = stage_update(&StageOptions {
        app_root: jump_client.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("multi-version jump 2.0.0 -> 2.0.2 stage");

    // 4 changed/added files (bundle.js, build-info.json, nodu-embedded, new-worker.js);
    // 3 unchanged files (main.js, arm-none-eabi-gcc, clang.wasm) incur ZERO blob fetches!
    assert_eq!(jump_stage.strategy, ApplyStrategy::OutOfProcessRestart);
    assert_eq!(jump_stage.transfer_mode, TransferMode::CasBlobs);
    assert_eq!(jump_stage.pak_requests, 0);
    assert_eq!(jump_stage.blob_requests, 4);
    assert_eq!(server.blob_request_count(), 4);
    assert_eq!(jump_stage.unchanged_files, 3);
    assert_eq!(jump_stage.removed_files, 1);

    // Snapshot pre-apply state of `jump_client` to verify 100% rollback on mid-swap fault injection!
    let pre_swap_scan = scan_app_tree(&jump_client).expect("pre-swap scan");

    let mut fault_opts = ApplyOptions::new(jump_stage.plan_path.clone());
    fault_opts.trust_root = trust;
    fault_opts.fault_after_ops = Some(2); // fail mid-way after swapping 2 of the 5 ops!
    let fault_err = apply_plan(&fault_opts).expect_err("injected fault must roll back");
    assert_eq!(fault_err.code(), "swap_rolled_back");

    let post_rollback_scan = scan_app_tree(&jump_client).expect("post-rollback scan");
    assert_eq!(
        pre_swap_scan, post_rollback_scan,
        "100% of files must match pre-swap SHA-256 digests after rollback"
    );
    assert!(jump_client.join("lib/backend/legacy-helper.js").exists());
    assert!(!jump_client.join("lib/backend/new-worker.js").exists());
    assert_eq!(
        fs::read(jump_client.join("Data/projects/k210_demo/app.py")).expect("Data intact"),
        b"print('preserve portable user data')\n"
    );

    let receipt_bytes =
        fs::read(jump_client.join(".nodu-update/last-result.json")).expect("read failure receipt");
    let receipt: ApplyReceipt = serde_json::from_slice(&receipt_bytes).expect("parse receipt");
    assert!(!receipt.ok);
    assert!(receipt.rolled_back);
    assert_eq!(receipt.error_code.as_deref(), Some("swap_rolled_back"));

    // Re-stage (since 2 files were moved out of staging before fault rolled them back) and test codesign failure rollback
    let restaged = stage_update(&StageOptions {
        app_root: jump_client.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("re-stage 2.0.2");

    #[cfg(unix)]
    {
        let mut bad_codesign_opts = ApplyOptions::new(restaged.plan_path.clone());
        bad_codesign_opts.trust_root = trust;
        bad_codesign_opts.signature_mode = BundleSignatureMode::AdHoc;
        bad_codesign_opts.bundle_root = Some(jump_client.clone());
        bad_codesign_opts.codesign_bin_override = Some(PathBuf::from("/usr/bin/false"));
        let cs_err = apply_plan(&bad_codesign_opts).expect_err("failing codesign must roll back");
        assert_eq!(cs_err.code(), "swap_rolled_back");
        assert_eq!(
            pre_swap_scan,
            scan_app_tree(&jump_client).expect("scan after codesign rollback")
        );
    }

    // Finally re-stage and commit cleanly while waiting for an external fs2 lock file held by a simulated parent process!
    let final_stage = stage_update(&StageOptions {
        app_root: jump_client.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("final stage 2.0.2");

    let parent_lock_path = temp.path().join("parent-session.lock");
    let parent_lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&parent_lock_path)
        .expect("open parent lock");
    parent_lock_file
        .try_lock_exclusive()
        .expect("lock parent session");

    let unlock_handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        let _ = FileExt::unlock(&parent_lock_file);
    });

    let mut commit_opts = ApplyOptions::new(final_stage.plan_path);
    commit_opts.trust_root = trust;
    commit_opts.wait_lock_file = Some(parent_lock_path);
    commit_opts.wait_timeout = Duration::from_secs(5);
    let commit_rep = apply_plan(&commit_opts).expect("clean apply 2.0.2 after lock release");
    unlock_handle.join().expect("join unlock thread");

    assert_eq!(commit_rep.applied_version.to_string(), "2.0.2");
    assert!(!jump_client.join("lib/backend/legacy-helper.js").exists());
    assert!(jump_client.join("lib/backend/new-worker.js").exists());
    assert_eq!(
        fs::read(jump_client.join("Data/projects/k210_demo/app.py"))
            .expect("Windows Data directory preserved after obsolete file cleanup"),
        b"print('preserve portable user data')\n"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let sidecar_mode =
            fs::metadata(jump_client.join("resources/bin/darwin-arm64/nodu-embedded"))
                .expect("sidecar meta")
                .permissions()
                .mode();
        assert_ne!(
            sidecar_mode & 0o111,
            0,
            "sidecar must preserve 0o755 executable bit"
        );
    }
}

#[test]
fn cli_subcommands_end_to_end_json_contract() {
    let bin = env!("CARGO_BIN_EXE_nodu-updater");
    let temp = TempDir::new().expect("cli tempdir");

    let pub_path = temp.path().join("keys/pub.hex");
    let sec_path = temp.path().join("keys/sec.hex");

    // 1a. keygen --json without --out-secret or --print-secret must fail closed to prevent accidental secret leaks
    let missing_dest_out = Command::new(bin)
        .args(["keygen", "--json"])
        .output()
        .expect("run keygen without secret destination");
    assert!(!missing_dest_out.status.success());
    let missing_dest_json: serde_json::Value =
        serde_json::from_slice(&missing_dest_out.stdout).expect("keygen error json");
    assert_eq!(missing_dest_json["code"], "invalid_argument");

    // 1b. keygen --out-secret --json redacts secretPkcs8Hex and writes 0600 file
    let out = Command::new(bin)
        .args([
            "keygen",
            "--out-public",
            pub_path.to_str().expect("utf8"),
            "--out-secret",
            sec_path.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run keygen");
    assert!(out.status.success());
    let key_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("keygen json");
    assert_eq!(key_json["ok"], true);
    assert_eq!(key_json["secretRedacted"], true);
    assert!(
        key_json.get("secretPkcs8Hex").is_none(),
        "keygen --out-secret --json must omit secretPkcs8Hex: {key_json}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let sec_mode = fs::metadata(&sec_path)
            .expect("secret file metadata")
            .permissions()
            .mode();
        assert_eq!(
            sec_mode & 0o777,
            0o600,
            "secret key file must be owner-only 0600"
        );
    }
    let pub_hex = key_json["publicKeyHex"]
        .as_str()
        .expect("publicKeyHex")
        .to_owned();

    // 1c. keygen --print-secret --json explicitly opts in to emitting secretPkcs8Hex
    let print_sec_out = Command::new(bin)
        .args(["keygen", "--print-secret", "--json"])
        .output()
        .expect("run keygen --print-secret");
    assert!(print_sec_out.status.success());
    let print_sec_json: serde_json::Value =
        serde_json::from_slice(&print_sec_out.stdout).expect("keygen print-secret json");
    assert_eq!(print_sec_json["ok"], true);
    assert_eq!(print_sec_json["secretRedacted"], false);
    assert!(
        print_sec_json["secretPkcs8Hex"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );

    // 2. sign & verify-sig --json
    let doc_path = temp.path().join("doc.json");
    let sig_path = temp.path().join("doc.json.sig");
    fs::write(&doc_path, b"{\"hello\":\"nodu\"}\n").expect("write doc");

    let sign_out = Command::new(bin)
        .args([
            "sign",
            "--input",
            doc_path.to_str().expect("utf8"),
            "--output-sig",
            sig_path.to_str().expect("utf8"),
            "--secret-key-file",
            sec_path.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run sign");
    assert!(sign_out.status.success());

    let ver_out = Command::new(bin)
        .args([
            "verify-sig",
            "--input",
            doc_path.to_str().expect("utf8"),
            "--sig",
            sig_path.to_str().expect("utf8"),
            "--trust-public-key-hex",
            &pub_hex,
            "--json",
        ])
        .output()
        .expect("run verify-sig");
    assert!(ver_out.status.success());

    // 3. pack-delta & unpack-delta --json
    let base_f = temp.path().join("base.bin");
    let target_f = temp.path().join("target.bin");
    let patch_f = temp.path().join("patch.ndp1");
    let restored_f = temp.path().join("restored.bin");
    fs::write(
        &base_f,
        b"prefix-0123456789abcdef-0123456789abcdef-OLD-suffix",
    )
    .expect("base");
    fs::write(
        &target_f,
        b"prefix-0123456789abcdef-0123456789abcdef-NEW_VALUE-suffix",
    )
    .expect("target");

    let pack_out = Command::new(bin)
        .args([
            "pack-delta",
            "--base",
            base_f.to_str().expect("utf8"),
            "--target",
            target_f.to_str().expect("utf8"),
            "--output",
            patch_f.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run pack-delta");
    assert!(pack_out.status.success());

    let unpack_out = Command::new(bin)
        .args([
            "unpack-delta",
            "--base",
            base_f.to_str().expect("utf8"),
            "--patch",
            patch_f.to_str().expect("utf8"),
            "--output",
            restored_f.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run unpack-delta");
    assert!(unpack_out.status.success());
    assert_eq!(
        fs::read(&restored_f).expect("restored"),
        fs::read(&target_f).expect("target")
    );

    // 4. build-release, check, stage, apply (--inject-fail-after 1 -> rollback, then clean apply)
    let v1_dir = temp.path().join("app-v1");
    let v2_dir = temp.path().join("app-v2");
    let feed_dir = temp.path().join("cli-feed");
    write_file_with_mode(&v1_dir, "lib/frontend/bundle.js", b"const v = 1;\n", false);
    write_file_with_mode(
        &v1_dir,
        "build-info.json",
        b"{\"version\":\"1.0.0\"}\n",
        false,
    );
    write_file_with_mode(&v2_dir, "lib/frontend/bundle.js", b"const v = 2;\n", false);
    write_file_with_mode(
        &v2_dir,
        "build-info.json",
        b"{\"version\":\"1.0.1\"}\n",
        false,
    );

    let build_out = Command::new(bin)
        .args([
            "build-release",
            "--app-root",
            v2_dir.to_str().expect("utf8"),
            "--version",
            "1.0.1",
            "--platform",
            "darwin-arm64",
            "--out-dir",
            feed_dir.to_str().expect("utf8"),
            "--prev-app-root",
            v1_dir.to_str().expect("utf8"),
            "--prev-version",
            "1.0.0",
            "--secret-key-file",
            sec_path.to_str().expect("utf8"),
            "--notes",
            "CLI release",
            "--json",
        ])
        .output()
        .expect("run build-release");
    assert!(build_out.status.success());
    let build_json: serde_json::Value =
        serde_json::from_slice(&build_out.stdout).expect("build-release json");
    assert_eq!(build_json["publicKeyHex"], pub_hex);

    let feed_url = format!("file://{}", feed_dir.display());
    let check_out = Command::new(bin)
        .args([
            "check",
            "--app-root",
            v1_dir.to_str().expect("utf8"),
            "--current-version",
            "1.0.0",
            "--platform",
            "darwin-arm64",
            "--feed-url",
            &feed_url,
            "--trust-public-key-hex",
            &pub_hex,
            "--json",
        ])
        .output()
        .expect("run check");
    assert!(check_out.status.success());
    let check_json: serde_json::Value = serde_json::from_slice(&check_out.stdout).expect("json");
    assert_eq!(check_json["updateAvailable"], true);
    assert_eq!(check_json["strategy"], "frontend_reload");

    let stage_out = Command::new(bin)
        .args([
            "stage",
            "--app-root",
            v1_dir.to_str().expect("utf8"),
            "--current-version",
            "1.0.0",
            "--platform",
            "darwin-arm64",
            "--feed-url",
            &feed_url,
            "--trust-public-key-hex",
            &pub_hex,
            "--json",
        ])
        .output()
        .expect("run stage");
    assert!(stage_out.status.success());
    let stage_json: serde_json::Value = serde_json::from_slice(&stage_out.stdout).expect("json");
    let plan_path = stage_json["planPath"].as_str().expect("planPath");

    let sentinel_one = temp.path().join("cli-sentinel-rollback.lock");
    fs::write(&sentinel_one, b"busy").expect("write sentinel one");

    // Fault-injected CLI apply -> non-zero exit + structured JSON error + 100% rollback
    let fail_apply = Command::new(bin)
        .args([
            "apply",
            "--plan",
            plan_path,
            "--app-root",
            v1_dir.to_str().expect("utf8"),
            "--trust-public-key-hex",
            &pub_hex,
            "--cleanup-sentinel",
            sentinel_one.to_str().expect("utf8"),
            "--inject-fail-after",
            "1",
            "--json",
        ])
        .output()
        .expect("run fault apply");
    assert!(!fail_apply.status.success());
    assert!(
        !sentinel_one.exists(),
        "cleanup-sentinel must be removed after rollback"
    );
    let fail_json: serde_json::Value =
        serde_json::from_slice(&fail_apply.stdout).expect("fail json");
    assert_eq!(fail_json["ok"], false);
    assert_eq!(fail_json["code"], "swap_rolled_back");
    assert_eq!(
        fs::read(v1_dir.join("lib/frontend/bundle.js")).expect("rolled back bundle"),
        b"const v = 1;\n"
    );

    // Re-stage and apply cleanly via CLI
    let restage_out = Command::new(bin)
        .args([
            "stage",
            "--app-root",
            v1_dir.to_str().expect("utf8"),
            "--current-version",
            "1.0.0",
            "--platform",
            "darwin-arm64",
            "--feed-url",
            &feed_url,
            "--trust-public-key-hex",
            &pub_hex,
            "--json",
        ])
        .output()
        .expect("re-stage");
    assert!(restage_out.status.success());
    let restage_json: serde_json::Value =
        serde_json::from_slice(&restage_out.stdout).expect("json");
    let new_plan_path = restage_json["planPath"].as_str().expect("planPath");

    let sentinel_two = temp.path().join("cli-sentinel-commit.lock");
    fs::write(&sentinel_two, b"busy").expect("write sentinel two");

    let ok_apply = Command::new(bin)
        .args([
            "apply",
            "--plan",
            new_plan_path,
            "--app-root",
            v1_dir.to_str().expect("utf8"),
            "--trust-public-key-hex",
            &pub_hex,
            "--cleanup-sentinel",
            sentinel_two.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("clean apply");
    assert!(ok_apply.status.success());
    assert!(
        !sentinel_two.exists(),
        "cleanup-sentinel must be removed after commit"
    );
    assert_eq!(
        fs::read(v1_dir.join("lib/frontend/bundle.js")).expect("upgraded bundle"),
        b"const v = 2;\n"
    );
}

#[tokio::test]
async fn drifted_base_file_falls_back_to_zblob_and_forged_plan_cannot_touch_data() {
    let temp = TempDir::new().expect("tempdir");
    let keypair = keygen().expect("keygen");
    let signer = SigningKey::from_pkcs8_hex(&keypair.secret_pkcs8_hex).expect("signer");
    let trust = TrustRoot::from_public_key_hex(&keypair.public_key_hex).expect("trust");
    let platform = "win32-x64";

    let v1 = temp.path().join("v1");
    let v2 = temp.path().join("v2");
    let feed = temp.path().join("feed");

    let a_v1 = make_synthetic_bundle(16_384, "Alpha V1");
    let a_v2 = make_synthetic_bundle(16_384, "Alpha V2");
    let b_v1 = make_synthetic_bundle(16_384, "Bravo V1");
    let b_v2 = make_synthetic_bundle(16_384, "Bravo V2");

    write_file_with_mode(&v1, "lib/frontend/a.js", &a_v1, false);
    write_file_with_mode(&v1, "lib/frontend/b.js", &b_v1, false);
    write_file_with_mode(&v2, "lib/frontend/a.js", &a_v2, false);
    write_file_with_mode(&v2, "lib/frontend/b.js", &b_v2, false);

    build_release(&BuildReleaseOptions {
        app_root: &v2,
        version: "2.0.1".parse().expect("2.0.1"),
        platform: platform.to_owned(),
        out_dir: &feed,
        previous: Some(PreviousRelease {
            app_root: v1.clone(),
            version: "2.0.0".parse().expect("2.0.0"),
        }),
        signing_key: &signer,
        channel: "stable".to_owned(),
        notes: None,
        min_runtime_version: None,
        published_at: Some("2026-12-07T03:00:00Z".to_owned()),
    })
    .expect("build 2.0.1");

    // Drifted local `b.js` on client (doesn't match 2.0.0 baseline hash in .pak)
    let client = temp.path().join("client");
    write_file_with_mode(&client, "lib/frontend/a.js", &a_v1, false);
    write_file_with_mode(
        &client,
        "lib/frontend/b.js",
        b"locally-corrupted-b-js",
        false,
    );
    write_file_with_mode(&client, "Data/secret.json", b"{\"keep\":true}", false);

    let server = MockFeedServer::start(feed).await;
    let stage_rep = stage_update(&StageOptions {
        app_root: client.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: server.base_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("stage with drifted base file");

    // `a.js` came from .pak, `b.js` fell back seamlessly to 1 .zblob request!
    assert_eq!(stage_rep.transfer_mode, TransferMode::HybridPatchAndBlobs);
    assert_eq!(stage_rep.pak_requests, 1);
    assert_eq!(stage_rep.blob_requests, 1);

    // Tamper `stage-plan.json` to attempt deleting `Data/secret.json`: `apply_plan` MUST reject with `path_escape`!
    let orig_plan_bytes = fs::read(&stage_rep.plan_path).expect("read plan");
    let mut forged_plan: serde_json::Value =
        serde_json::from_slice(&orig_plan_bytes).expect("parse plan");
    forged_plan["removes"] = serde_json::json!([{
        "path": "Data/secret.json",
        "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
        "layer": "frontend"
    }]);
    fs::write(
        &stage_rep.plan_path,
        serde_json::to_vec(&forged_plan).expect("encode forged"),
    )
    .expect("write forged plan");

    let mut forged_opts = ApplyOptions::new(stage_rep.plan_path.clone());
    forged_opts.trust_root = trust;
    let forged_err =
        apply_plan(&forged_opts).expect_err("forged Data/ removal in stage-plan must fail closed");
    assert_eq!(forged_err.code(), "path_escape");
    assert!(client.join("Data/secret.json").exists());

    // Restore valid plan, test --wait-pid against a short-lived child process, and commit!
    fs::write(&stage_rep.plan_path, &orig_plan_bytes).expect("restore plan");
    let mut opts = ApplyOptions::new(stage_rep.plan_path);
    opts.trust_root = trust;

    #[cfg(unix)]
    let mut sleeper = {
        let child = Command::new("sleep")
            .arg("0.1")
            .spawn()
            .expect("spawn short sleep process");
        opts.wait_pid = Some(child.id());
        Some(child)
    };

    // Reap child in background so it leaves the process table cleanly instead of becoming a zombie
    #[cfg(unix)]
    let reaper = thread::spawn(move || {
        if let Some(ref mut c) = sleeper {
            let _ = c.wait();
        }
    });

    apply_plan(&opts).expect("apply after short child pid exits");
    #[cfg(unix)]
    reaper.join().expect("join reaper");

    assert_eq!(
        fs::read(client.join("lib/frontend/b.js")).expect("repaired b.js"),
        b_v2
    );
    assert_eq!(
        fs::read(client.join("Data/secret.json")).expect("Data secret intact"),
        b"{\"keep\":true}"
    );
}

#[tokio::test]
async fn tampered_stage_plan_writes_removes_strategy_and_app_root_rejected_by_signed_manifest() {
    let temp = TempDir::new().expect("tempdir");
    let keypair = keygen().expect("keygen");
    let signer = SigningKey::from_pkcs8_hex(&keypair.secret_pkcs8_hex).expect("signer");
    let trust = TrustRoot::from_public_key_hex(&keypair.public_key_hex).expect("trust");
    let platform = "darwin-arm64";

    let v1 = temp.path().join("v1");
    let v2 = temp.path().join("v2");
    let feed = temp.path().join("feed");

    write_file_with_mode(&v1, "build-info.json", b"{\"version\":\"2.0.0\"}\n", false);
    write_file_with_mode(&v1, "lib/frontend/keep.js", b"const keep = 1;\n", false);
    write_file_with_mode(&v1, "lib/frontend/ui.js", b"const ui = 1;\n", false);
    write_file_with_mode(&v1, "lib/backend/main.js", b"const back = 1;\n", false);
    write_file_with_mode(&v1, "lib/backend/obsolete.js", b"const old = 1;\n", false);

    write_file_with_mode(&v2, "build-info.json", b"{\"version\":\"2.0.1\"}\n", false);
    write_file_with_mode(&v2, "lib/frontend/keep.js", b"const keep = 1;\n", false);
    write_file_with_mode(&v2, "lib/frontend/ui.js", b"const ui = 2;\n", false);
    write_file_with_mode(&v2, "lib/backend/main.js", b"const back = 2;\n", false);

    build_release(&BuildReleaseOptions {
        app_root: &v2,
        version: "2.0.1".parse().expect("2.0.1"),
        platform: platform.to_owned(),
        out_dir: &feed,
        previous: Some(PreviousRelease {
            app_root: v1.clone(),
            version: "2.0.0".parse().expect("2.0.0"),
        }),
        signing_key: &signer,
        channel: "stable".to_owned(),
        notes: None,
        min_runtime_version: None,
        published_at: Some("2026-12-08T00:00:00Z".to_owned()),
    })
    .expect("build 2.0.1");

    let client = temp.path().join("client");
    write_file_with_mode(
        &client,
        "build-info.json",
        b"{\"version\":\"2.0.0\"}\n",
        false,
    );
    write_file_with_mode(&client, "lib/frontend/keep.js", b"const keep = 1;\n", false);
    write_file_with_mode(&client, "lib/frontend/ui.js", b"const ui = 1;\n", false);
    write_file_with_mode(&client, "lib/backend/main.js", b"const back = 1;\n", false);
    write_file_with_mode(
        &client,
        "lib/backend/obsolete.js",
        b"const old = 1;\n",
        false,
    );

    let stage_rep = stage_update(&StageOptions {
        app_root: client.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: format!("file://{}", feed.display()),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("stage 2.0.1");
    assert_eq!(stage_rep.strategy, ApplyStrategy::OutOfProcessRestart);

    let orig_plan_bytes = fs::read(&stage_rep.plan_path).expect("read original plan");
    let make_opts = || {
        let mut o = ApplyOptions::new(stage_rep.plan_path.clone());
        o.trust_root = trust;
        o
    };

    // 1. Extra attacker-injected write (even with valid staged payload and matching sha256 in plan!) -> rejected!
    {
        let evil_bytes = b"console.log('pwned');\n";
        write_file_with_mode(
            &stage_rep.staging_tx_dir,
            "files/lib/frontend/evil.js",
            evil_bytes,
            false,
        );
        let mut doc: serde_json::Value =
            serde_json::from_slice(&orig_plan_bytes).expect("parse plan");
        doc["writes"]
            .as_array_mut()
            .expect("writes array")
            .push(serde_json::json!({
                "path": "lib/frontend/evil.js",
                "targetSize": evil_bytes.len(),
                "targetSha256": sha256_hex(evil_bytes),
                "exec": "regular",
                "layer": "frontend"
            }));
        fs::write(
            &stage_rep.plan_path,
            serde_json::to_vec(&doc).expect("serialize"),
        )
        .expect("write tampered plan");
        let err =
            apply_plan(&make_opts()).expect_err("extra write not in signed manifest must fail");
        assert_eq!(err.code(), "invalid_argument");
        assert!(!client.join("lib/frontend/evil.js").exists());
        let _ = fs::remove_file(stage_rep.staging_tx_dir.join("files/lib/frontend/evil.js"));
    }

    // 2. Dropping a required modified file (`lib/backend/main.js`) from `plan.writes` -> rejected!
    {
        let mut doc: serde_json::Value =
            serde_json::from_slice(&orig_plan_bytes).expect("parse plan");
        doc["writes"]
            .as_array_mut()
            .expect("writes array")
            .retain(|entry| entry["path"] != "lib/backend/main.js");
        fs::write(
            &stage_rep.plan_path,
            serde_json::to_vec(&doc).expect("serialize"),
        )
        .expect("write tampered plan");
        let err = apply_plan(&make_opts())
            .expect_err("dropping required write from stage-plan must fail");
        assert_eq!(err.code(), "digest_mismatch");
    }

    // 3. Forging an extra managed file (`lib/frontend/keep.js`) into `plan.removes` -> rejected!
    {
        let mut doc: serde_json::Value =
            serde_json::from_slice(&orig_plan_bytes).expect("parse plan");
        doc["removes"]
            .as_array_mut()
            .expect("removes array")
            .push(serde_json::json!({
                "path": "lib/frontend/keep.js",
                "sha256": sha256_hex(b"const keep = 1;\n"),
                "layer": "frontend"
            }));
        fs::write(
            &stage_rep.plan_path,
            serde_json::to_vec(&doc).expect("serialize"),
        )
        .expect("write tampered plan");
        let err = apply_plan(&make_opts()).expect_err("forged extra removal must fail");
        assert_eq!(err.code(), "invalid_argument");
        assert!(client.join("lib/frontend/keep.js").exists());
    }

    // 4. Downgrading `strategy` from `out_of_process_restart` to `frontend_reload` -> rejected!
    {
        let mut doc: serde_json::Value =
            serde_json::from_slice(&orig_plan_bytes).expect("parse plan");
        doc["strategy"] = serde_json::json!("frontend_reload");
        fs::write(
            &stage_rep.plan_path,
            serde_json::to_vec(&doc).expect("serialize"),
        )
        .expect("write tampered plan");
        let err = apply_plan(&make_opts()).expect_err("tampered strategy downgrade must fail");
        assert_eq!(err.code(), "invalid_argument");
    }

    // 5. Redirecting `appRoot` to a victim directory -> rejected with `path_escape`!
    {
        let victim = temp.path().join("victim-app");
        fs::create_dir_all(&victim).expect("mkdir victim");
        let mut doc: serde_json::Value =
            serde_json::from_slice(&orig_plan_bytes).expect("parse plan");
        doc["appRoot"] = serde_json::json!(victim);
        fs::write(
            &stage_rep.plan_path,
            serde_json::to_vec(&doc).expect("serialize"),
        )
        .expect("write tampered plan");
        let err = apply_plan(&make_opts()).expect_err("redirected appRoot must fail");
        assert_eq!(err.code(), "path_escape");
    }

    // 6. Tampering `<staging_tx_dir>/manifest.json` -> rejected with `signature_invalid` before parsing!
    {
        fs::write(&stage_rep.plan_path, &orig_plan_bytes).expect("restore plan");
        let staged_manifest_path = stage_rep.staging_tx_dir.join("manifest.json");
        let orig_manifest = fs::read(&staged_manifest_path).expect("read staged manifest");
        let mut bad_manifest = orig_manifest.clone();
        bad_manifest.push(b' ');
        fs::write(&staged_manifest_path, &bad_manifest).expect("tamper staged manifest");
        let err = apply_plan(&make_opts()).expect_err("tampered staged manifest must fail");
        assert_eq!(err.code(), "signature_invalid");
        fs::write(&staged_manifest_path, &orig_manifest).expect("restore staged manifest");
    }

    // Restored plan still applies cleanly!
    let rep = apply_plan(&make_opts()).expect("untampered plan must apply cleanly");
    assert_eq!(rep.applied_version.to_string(), "2.0.1");
}

#[tokio::test]
async fn apply_time_downgrade_prevention_package_json_restart_strategy_and_stale_tx_cleanup() {
    let temp = TempDir::new().expect("tempdir");
    let keypair = keygen().expect("keygen");
    let signer = SigningKey::from_pkcs8_hex(&keypair.secret_pkcs8_hex).expect("signer");
    let trust = TrustRoot::from_public_key_hex(&keypair.public_key_hex).expect("trust");
    let platform = "darwin-arm64";

    let v200 = temp.path().join("v200");
    let v201 = temp.path().join("v201");
    let v203 = temp.path().join("v203");
    let feed = temp.path().join("feed");

    // Only `package.json` and `build-info.json` change between 2.0.0 and 2.0.1 -> MUST classify as OutOfProcessRestart!
    write_file_with_mode(
        &v200,
        "build-info.json",
        b"{\"version\":\"2.0.0\"}\n",
        false,
    );
    write_file_with_mode(
        &v200,
        "package.json",
        b"{\"name\":\"nodu-ide\",\"version\":\"2.0.0\"}\n",
        false,
    );
    write_file_with_mode(&v200, "lib/frontend/bundle.js", b"const app = 1;\n", false);

    write_file_with_mode(
        &v201,
        "build-info.json",
        b"{\"version\":\"2.0.1\"}\n",
        false,
    );
    write_file_with_mode(
        &v201,
        "package.json",
        b"{\"name\":\"nodu-ide\",\"version\":\"2.0.1\"}\n",
        false,
    );
    write_file_with_mode(&v201, "lib/frontend/bundle.js", b"const app = 1;\n", false);

    build_release(&BuildReleaseOptions {
        app_root: &v201,
        version: "2.0.1".parse().expect("2.0.1"),
        platform: platform.to_owned(),
        out_dir: &feed,
        previous: Some(PreviousRelease {
            app_root: v200.clone(),
            version: "2.0.0".parse().expect("2.0.0"),
        }),
        signing_key: &signer,
        channel: "stable".to_owned(),
        notes: None,
        min_runtime_version: None,
        published_at: Some("2026-12-08T01:00:00Z".to_owned()),
    })
    .expect("build 2.0.1");

    let client = temp.path().join("client");
    write_file_with_mode(
        &client,
        "build-info.json",
        b"{\"version\":\"2.0.0\"}\n",
        false,
    );
    write_file_with_mode(
        &client,
        "package.json",
        b"{\"name\":\"nodu-ide\",\"version\":\"2.0.0\"}\n",
        false,
    );
    write_file_with_mode(
        &client,
        "lib/frontend/bundle.js",
        b"const app = 1;\n",
        false,
    );

    let feed_url = format!("file://{}", feed.display());
    let check_rep = check_update(&CheckOptions {
        app_root: client.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: feed_url.clone(),
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("check package.json change");
    assert_eq!(
        check_rep.strategy,
        Some(ApplyStrategy::OutOfProcessRestart),
        "modifying package.json must require OutOfProcessRestart"
    );

    let stale_stage = stage_update(&StageOptions {
        app_root: client.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: feed_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("stage 2.0.1");
    assert_eq!(stale_stage.strategy, ApplyStrategy::OutOfProcessRestart);

    // Simulate the installation having already upgraded to 2.0.2 while `tx-2.0.1` lingered in staging!
    write_file_with_mode(
        &client,
        "build-info.json",
        b"{\"version\":\"2.0.2\"}\n",
        false,
    );
    let mut stale_apply_opts = ApplyOptions::new(stale_stage.plan_path.clone());
    stale_apply_opts.trust_root = trust;
    let downgrade_err = apply_plan(&stale_apply_opts)
        .expect_err("applying stale tx-2.0.1 over installed 2.0.2 must fail closed");
    assert_eq!(downgrade_err.code(), "downgrade_rejected");
    assert_eq!(
        fs::read(client.join("build-info.json")).expect("build-info untouched"),
        b"{\"version\":\"2.0.2\"}\n"
    );

    // Now publish 2.0.3 (pure frontend reload from 2.0.2, leaving package.json at 2.0.0) and verify
    // both that `build-info.json` takes version precedence and that sibling `tx-2.0.1` is cleaned up!
    write_file_with_mode(
        &v203,
        "build-info.json",
        b"{\"version\":\"2.0.3\"}\n",
        false,
    );
    write_file_with_mode(
        &v203,
        "package.json",
        b"{\"name\":\"nodu-ide\",\"version\":\"2.0.0\"}\n",
        false,
    );
    write_file_with_mode(&v203, "lib/frontend/bundle.js", b"const app = 3;\n", false);

    build_release(&BuildReleaseOptions {
        app_root: &v203,
        version: "2.0.3".parse().expect("2.0.3"),
        platform: platform.to_owned(),
        out_dir: &feed,
        previous: None,
        signing_key: &signer,
        channel: "stable".to_owned(),
        notes: None,
        min_runtime_version: None,
        published_at: Some("2026-12-08T02:00:00Z".to_owned()),
    })
    .expect("build 2.0.3");

    let stage_203 = stage_update(&StageOptions {
        app_root: client.clone(),
        current_version: "2.0.2".parse().expect("2.0.2"),
        platform: platform.to_owned(),
        feed_url,
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("stage 2.0.3");
    assert_eq!(stage_203.strategy, ApplyStrategy::FrontendReload);
    assert!(
        stale_stage.staging_tx_dir.exists(),
        "sibling tx-2.0.1 still exists before apply"
    );

    let mut apply_203_opts = ApplyOptions::new(stage_203.plan_path);
    apply_203_opts.trust_root = trust;
    let rep_203 = apply_plan(&apply_203_opts).expect("apply 2.0.3");
    assert_eq!(rep_203.applied_version.to_string(), "2.0.3");
    assert!(
        !stale_stage.staging_tx_dir.exists(),
        "stale sibling tx-2.0.1 must be cleaned up on successful commit"
    );
    assert!(!stage_203.staging_tx_dir.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn codesign_rollback_restores_code_signature_and_relaunch_runs_on_rollback_and_warns_on_commit()
 {
    let temp = TempDir::new().expect("tempdir");
    let keypair = keygen().expect("keygen");
    let signer = SigningKey::from_pkcs8_hex(&keypair.secret_pkcs8_hex).expect("signer");
    let trust = TrustRoot::from_public_key_hex(&keypair.public_key_hex).expect("trust");
    let platform = "darwin-arm64";

    // Simulate macOS `.app` bundle layout: `<Nodu.app>/Contents/Resources/app` + `<Nodu.app>/Contents/_CodeSignature`
    let bundle_root = temp.path().join("Nodu.app");
    let app_root = bundle_root.join("Contents/Resources/app");
    let code_sig_file = bundle_root.join("Contents/_CodeSignature/CodeResources");

    write_file_with_mode(
        &app_root,
        "build-info.json",
        b"{\"version\":\"2.0.0\"}\n",
        false,
    );
    write_file_with_mode(&app_root, "lib/backend/main.js", b"const v = 200;\n", false);
    write_file_with_mode(
        &bundle_root,
        "Contents/_CodeSignature/CodeResources",
        b"<plist>ORIGINAL_PRE_SWAP_SEAL_V200</plist>\n",
        false,
    );

    let v201 = temp.path().join("v201");
    let feed = temp.path().join("feed");
    write_file_with_mode(
        &v201,
        "build-info.json",
        b"{\"version\":\"2.0.1\"}\n",
        false,
    );
    write_file_with_mode(&v201, "lib/backend/main.js", b"const v = 201;\n", false);

    build_release(&BuildReleaseOptions {
        app_root: &v201,
        version: "2.0.1".parse().expect("2.0.1"),
        platform: platform.to_owned(),
        out_dir: &feed,
        previous: None,
        signing_key: &signer,
        channel: "stable".to_owned(),
        notes: None,
        min_runtime_version: None,
        published_at: Some("2026-12-08T03:00:00Z".to_owned()),
    })
    .expect("build 2.0.1");

    let feed_url = format!("file://{}", feed.display());
    let stage_one = stage_update(&StageOptions {
        app_root: app_root.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: feed_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("stage 2.0.1");

    // Model a successful outer re-sign followed by a failed strict verification.
    write_file_with_mode(&bundle_root, "Contents/MacOS/Nodu", b"original-main", true);
    let fake_codesign = temp.path().join("corrupting-codesign.sh");
    write_file_with_mode(
        temp.path(),
        "corrupting-codesign.sh",
        br#"#!/bin/sh
set -eu
if [ "$1" = "--verify" ]; then
    [ "$2" = "--deep" ] && [ "$3" = "--strict" ] && printf verified > "$4/verified"
    exit 1
fi
test "$*" = "--force --sign - --preserve-metadata=identifier,entitlements,flags $5"
mkdir -p "$5/Contents/_CodeSignature"
printf 'MUTATED_BROKEN_SEAL' > "$5/Contents/_CodeSignature/CodeResources"
printf 'changed-main' > "$5/Contents/MacOS/Nodu"
"#,
        true,
    );

    // Relaunch helper script that creates a marker file proving relaunch ran after rollback AND sentinel was already deleted!
    let rollback_marker = temp.path().join("rollback-relaunched.marker");
    let sentinel_path = temp.path().join("maintenance.sentinel");
    fs::write(&sentinel_path, b"updating").expect("write sentinel");

    let relaunch_script = temp.path().join("relaunch-probe.sh");
    let script_body = format!(
        "#!/bin/sh\nif [ -e \"{}\" ]; then\n  printf 'sentinel-still-present' > \"{}\"\nelse\n  printf 'relaunched-clean' > \"{}\"\nfi\n",
        sentinel_path.display(),
        rollback_marker.display(),
        rollback_marker.display(),
    );
    write_file_with_mode(
        temp.path(),
        "relaunch-probe.sh",
        script_body.as_bytes(),
        true,
    );

    let mut rollback_opts = ApplyOptions::new(stage_one.plan_path);
    rollback_opts.trust_root = trust;
    rollback_opts.bundle_root = Some(bundle_root.clone());
    rollback_opts.signature_mode = BundleSignatureMode::AdHoc;
    rollback_opts.codesign_bin_override = Some(fake_codesign.clone());
    rollback_opts.cleanup_sentinel = Some(sentinel_path.clone());
    rollback_opts.relaunch = Some(RelaunchCommand {
        program: relaunch_script,
        args: Vec::new(),
    });

    let err = apply_plan(&rollback_opts).expect_err("corrupting codesign failure must roll back");
    assert_eq!(err.code(), "swap_rolled_back");

    // Payload AND outer `_CodeSignature/CodeResources` MUST match pre-swap bytes 100%!
    assert_eq!(
        fs::read(app_root.join("lib/backend/main.js")).expect("restored payload"),
        b"const v = 200;\n"
    );
    assert_eq!(
        fs::read(bundle_root.join("verified")).expect("strict verification ran"),
        b"verified"
    );
    assert_eq!(
        fs::read(bundle_root.join("Contents/MacOS/Nodu")).expect("restored main executable"),
        b"original-main"
    );
    assert_eq!(
        fs::read(&code_sig_file).expect("restored _CodeSignature/CodeResources"),
        b"<plist>ORIGINAL_PRE_SWAP_SEAL_V200</plist>\n"
    );
    assert!(
        !sentinel_path.exists(),
        "cleanup sentinel must be removed before relaunch on rollback"
    );

    // Wait briefly for detached `relaunch-probe.sh` to write its marker file.
    for _ in 0..50 {
        if rollback_marker.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        fs::read_to_string(&rollback_marker).expect("rollback relaunch marker must exist"),
        "relaunched-clean"
    );

    // Also verify case where `_CodeSignature` did NOT exist prior to `codesign`, and failing `codesign` created it:
    // rollback MUST delete the newly created partial `_CodeSignature` directory!
    fs::remove_dir_all(bundle_root.join("Contents/_CodeSignature"))
        .expect("remove _CodeSignature to test pre-absent case");
    let stage_absent_sig = stage_update(&StageOptions {
        app_root: app_root.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url: feed_url.clone(),
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("stage for pre-absent _CodeSignature");
    let mut absent_sig_opts = ApplyOptions::new(stage_absent_sig.plan_path);
    absent_sig_opts.trust_root = trust;
    absent_sig_opts.bundle_root = Some(bundle_root.clone());
    absent_sig_opts.signature_mode = BundleSignatureMode::AdHoc;
    absent_sig_opts.codesign_bin_override = Some(fake_codesign);
    let absent_err = apply_plan(&absent_sig_opts)
        .expect_err("failing codesign on unsigned bundle must roll back");
    assert_eq!(absent_err.code(), "swap_rolled_back");
    assert!(
        !bundle_root.join("Contents/_CodeSignature").exists(),
        "partial _CodeSignature created by failing codesign must be removed when pre-absent"
    );

    // Now re-stage and commit with a non-existent relaunch binary: commit MUST succeed with `relaunch_warning`!
    let stage_two = stage_update(&StageOptions {
        app_root: app_root.clone(),
        current_version: "2.0.0".parse().expect("2.0.0"),
        platform: platform.to_owned(),
        feed_url,
        staging_root: None,
        current_runtime_version: None,
        trust_root: trust,
        version_policy: VersionPolicy::UpgradeOnly,
    })
    .await
    .expect("re-stage 2.0.1");

    fs::write(&sentinel_path, b"updating-2").expect("write sentinel 2");
    let mut commit_opts = ApplyOptions::new(stage_two.plan_path);
    commit_opts.trust_root = trust;
    commit_opts.cleanup_sentinel = Some(sentinel_path.clone());
    commit_opts.relaunch = Some(RelaunchCommand {
        program: temp.path().join("nonexistent-relaunch-binary"),
        args: vec!["--restarted".to_owned()],
    });

    let report = apply_plan(&commit_opts)
        .expect("relaunch spawn failure after commit must warn, not fail transaction");
    assert_eq!(report.applied_version.to_string(), "2.0.1");
    assert!(report.relaunched_pid.is_none());
    assert!(
        report
            .relaunch_warning
            .as_deref()
            .is_some_and(|w| w.contains("nonexistent-relaunch-binary")),
        "expected relaunch_warning in ApplyReport, got {:?}",
        report.relaunch_warning
    );
    assert!(!sentinel_path.exists());

    let receipt: ApplyReceipt =
        serde_json::from_slice(&fs::read(&report.receipt_path).expect("read receipt"))
            .expect("parse receipt");
    assert!(receipt.ok);
    assert_eq!(receipt.relaunch_warning, report.relaunch_warning);
}
