// SPDX-License-Identifier: MIT
//! Property tests, 18 MB JS bundle benchmark tests, cryptographic verification, SemVer, and path containment tests.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::time::Instant;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use nodu_updater::{
    DEFAULT_TRUST_PUBLIC_KEY_HEX, MAX_DIRECTORY_DEPTH, MAX_SINGLE_FILE_BYTES, NDP1_MAGIC,
    NDP1_VERSION, PatchArchive, PatchEntry, PayloadLayer, SemVer, SigningKey, TrustRoot,
    classify_layer, keygen, pack_delta, resolve_contained_path, scan_app_tree, sha256_bytes,
    unpack_delta, validate_relative_path,
};
use proptest::prelude::*;
use tempfile::TempDir;

#[derive(Debug, Clone)]
enum EditOp {
    Insert {
        pos_seed: usize,
        data: Vec<u8>,
    },
    Delete {
        pos_seed: usize,
        len: usize,
    },
    Replace {
        pos_seed: usize,
        len: usize,
        data: Vec<u8>,
    },
}

fn edit_op_strategy() -> impl Strategy<Value = EditOp> {
    prop_oneof![
        (any::<usize>(), prop::collection::vec(any::<u8>(), 0..96))
            .prop_map(|(pos_seed, data)| EditOp::Insert { pos_seed, data }),
        (any::<usize>(), 0usize..96).prop_map(|(pos_seed, len)| EditOp::Delete { pos_seed, len }),
        (
            any::<usize>(),
            0usize..96,
            prop::collection::vec(any::<u8>(), 0..96)
        )
            .prop_map(|(pos_seed, len, data)| EditOp::Replace {
                pos_seed,
                len,
                data
            }),
    ]
}

fn apply_edits(base: &[u8], edits: &[EditOp]) -> Vec<u8> {
    let mut buf = base.to_vec();
    for op in edits {
        match op {
            EditOp::Insert { pos_seed, data } => {
                let idx = if buf.is_empty() {
                    0
                } else {
                    pos_seed % (buf.len() + 1)
                };
                buf.splice(idx..idx, data.iter().copied());
            }
            EditOp::Delete { pos_seed, len } => {
                if !buf.is_empty() {
                    let start = pos_seed % buf.len();
                    let end = (start + len).min(buf.len());
                    buf.drain(start..end);
                }
            }
            EditOp::Replace {
                pos_seed,
                len,
                data,
            } => {
                if buf.is_empty() {
                    buf.extend_from_slice(data);
                } else {
                    let start = pos_seed % buf.len();
                    let end = (start + len).min(buf.len());
                    buf.splice(start..end, data.iter().copied());
                }
            }
        }
    }
    buf
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn prop_ndp1_arbitrary_bytes_roundtrip(
        base in prop::collection::vec(any::<u8>(), 0..4096),
        target in prop::collection::vec(any::<u8>(), 0..4096),
    ) {
        let patch = pack_delta(&base, &target).expect("pack_delta should succeed");
        let restored = unpack_delta(&base, &patch).expect("unpack_delta should succeed");
        prop_assert_eq!(restored, target);
    }

    #[test]
    fn prop_ndp1_shifted_edits_roundtrip(
        base in prop::collection::vec(any::<u8>(), 0..16_384),
        edits in prop::collection::vec(edit_op_strategy(), 1..12),
    ) {
        let target = apply_edits(&base, &edits);
        let patch = pack_delta(&base, &target).expect("pack_delta on shifted edits");
        let restored = unpack_delta(&base, &patch).expect("unpack_delta on shifted edits");
        prop_assert_eq!(restored, target);
    }
}

fn generate_synthetic_js_bundle(size_bytes: usize) -> Vec<u8> {
    // Deterministic xorshift64 stream mapped into realistic JS-like ASCII lines so offsets are non-repeating.
    let mut out = Vec::with_capacity(size_bytes + 128);
    let mut state: u64 = 0x517C_C1B7_2722_0A95;
    let mut line_no = 0u32;
    while out.len() < size_bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let snippet =
            format!("function noduSym_{line_no:06x}(a,b){{return (a^{state:#018x})+b;}}\n");
        out.extend_from_slice(snippet.as_bytes());
        line_no += 1;
    }
    out.truncate(size_bytes);
    out
}

#[test]
fn benchmark_18mb_js_bundle_single_button_label_shift_under_10kb_and_500ms() {
    const BUNDLE_SIZE: usize = 18 * 1024 * 1024;
    let mut base = generate_synthetic_js_bundle(BUNDLE_SIZE);
    let old_label = b"\"Upload Code\""; // 13 bytes (12-char text + quotes)
    let new_label = b"\"Flash Firmware!\""; // 17 bytes (+4 byte shift for remaining 9 MB!)

    let edit_offset = BUNDLE_SIZE / 2 + 7; // intentionally unaligned odd offset
    base[edit_offset..edit_offset + old_label.len()].copy_from_slice(old_label);

    let mut target = Vec::with_capacity(BUNDLE_SIZE + 16);
    target.extend_from_slice(&base[..edit_offset]);
    target.extend_from_slice(new_label);
    target.extend_from_slice(&base[edit_offset + old_label.len()..]);

    let started = Instant::now();
    let patch = pack_delta(&base, &target).expect("18 MB pack_delta");
    let elapsed = started.elapsed();

    assert!(
        patch.len() < 2048,
        "expected < 2 KB patch for single label change on 18 MB bundle, got {} bytes",
        patch.len()
    );
    assert!(
        elapsed.as_millis() < 500,
        "expected < 500 ms encoding for 18 MB bundle, took {} ms",
        elapsed.as_millis()
    );

    let restored = unpack_delta(&base, &patch).expect("18 MB unpack_delta");
    assert_eq!(restored, target);
}

#[test]
fn benchmark_18mb_js_bundle_multi_site_shifted_edits_exercises_rolling_hash() {
    // Three variable-length edits at 2 MB, 9 MB, and 15 MB so middle 7 MB & 6 MB spans
    // are shifted by odd byte counts and MUST be discovered by the 32-byte Buzhash rolling window!
    const BUNDLE_SIZE: usize = 18 * 1024 * 1024;
    let base = generate_synthetic_js_bundle(BUNDLE_SIZE);

    let cut1 = 2 * 1024 * 1024 + 3;
    let cut2 = 9 * 1024 * 1024 + 11;
    let cut3 = 15 * 1024 * 1024 + 5;

    let mut target = Vec::with_capacity(BUNDLE_SIZE + 64);
    target.extend_from_slice(&base[..cut1]);
    target.extend_from_slice(b"/*UI_PATCH_ONE_15B*/"); // replaces 12 bytes -> +8 shift
    target.extend_from_slice(&base[cut1 + 12..cut2]);
    target.extend_from_slice(b"\"Run\""); // replaces 14 bytes -> -9 shift (net -1)
    target.extend_from_slice(&base[cut2 + 14..cut3]);
    target.extend_from_slice(b"\"Verify & Flash STM32\""); // replaces 9 bytes -> +13 shift (net +12)
    target.extend_from_slice(&base[cut3 + 9..]);

    let started = Instant::now();
    let patch = pack_delta(&base, &target).expect("multi-site 18 MB pack_delta");
    let elapsed = started.elapsed();

    assert!(
        patch.len() < 10 * 1024,
        "expected < 10 KB patch for 3 scattered edits across 18 MB bundle, got {} bytes",
        patch.len()
    );
    assert!(
        elapsed.as_millis() < 500,
        "expected < 500 ms multi-site rolling hash delta on 18 MB bundle, took {} ms",
        elapsed.as_millis()
    );

    let restored = unpack_delta(&base, &patch).expect("multi-site 18 MB unpack_delta");
    assert_eq!(restored, target);
}

#[test]
fn degenerate_all_zeros_input_stays_fast_and_compact() {
    let base = vec![0u8; 1024 * 1024];
    let mut target = vec![0u8; 1024 * 1024 + 37];
    target[500_003] = 0xAB;

    let started = Instant::now();
    let patch = pack_delta(&base, &target).expect("all-zeros pack_delta");
    assert!(
        started.elapsed().as_millis() < 250,
        "degenerate all-zeros delta took too long"
    );
    assert!(patch.len() < 512, "patch was {} bytes", patch.len());

    let restored = unpack_delta(&base, &patch).expect("all-zeros unpack_delta");
    assert_eq!(restored, target);
}

#[test]
fn decoder_rejects_tampered_base_oversized_header_and_zip_bombs() {
    let base = b"hello world from nodu v2.0.0".to_vec();
    let target = b"hello world from nodu v2.0.1!".to_vec();
    let patch = pack_delta(&base, &target).expect("pack");

    // 1. Wrong base bytes -> DigestMismatch
    let mut wrong_base = base.clone();
    wrong_base[0] ^= 0x01;
    let err = unpack_delta(&wrong_base, &patch).expect_err("wrong base must fail");
    assert_eq!(err.code(), "digest_mismatch");

    // 2. Oversized target_size > 512 MiB in NDP1 header -> SizeLimitExceeded before allocation
    let mut oversized_patch = patch.clone();
    let huge = (MAX_SINGLE_FILE_BYTES + 1).to_le_bytes();
    oversized_patch[13..21].copy_from_slice(&huge);
    let err = unpack_delta(&base, &oversized_patch).expect_err("oversized target_size must fail");
    assert_eq!(err.code(), "size_limit_exceeded");

    // 3. Crafted zip-bomb claiming target_size = 32 bytes while decompressing megabytes of Insert ops
    let mut bomb = Vec::new();
    bomb.extend_from_slice(NDP1_MAGIC);
    bomb.push(NDP1_VERSION);
    bomb.extend_from_slice(&(base.len() as u64).to_le_bytes());
    bomb.extend_from_slice(&32u64.to_le_bytes()); // claims 32-byte target
    bomb.extend_from_slice(&sha256_bytes(&base));
    bomb.extend_from_slice(&[0xAA; 32]);

    let mut enc = ZlibEncoder::new(&mut bomb, Compression::best());
    // Opcode 0x02 (Insert), varint length = 1_000_000 (> target_size 32), followed by zeros
    enc.write_all(&[0x02, 0xC0, 0x84, 0x3D])
        .expect("write bomb op");
    enc.write_all(&vec![0u8; 64 * 1024])
        .expect("write bomb payload");
    enc.finish().expect("finish bomb");

    let err = unpack_delta(&base, &bomb).expect_err("zip-bomb delta must fail closed");
    assert_eq!(err.code(), "delta_corrupt");
}

fn push_varint_test(out: &mut Vec<u8>, mut val: u64) {
    loop {
        let low = u8::try_from(val & 0x7f).unwrap_or(0);
        val >>= 7;
        if val == 0 {
            out.push(low);
            break;
        }
        out.push(low | 0x80);
    }
}

#[test]
fn fragmented_tiny_copy_delta_decodes_cleanly() {
    // Construct a valid fragmented NDP1 stream made of 40,000 individual 1-byte Copy instructions
    // from offsets >= 20,000 (each instruction = 1 opcode + 3-byte offset varint + 1-byte len varint = 5 bytes,
    // totaling 200,001 decompressed op-stream bytes for a 40,000-byte target, which exceeded the old 4x+4096 cap).
    let mut base = vec![0u8; 64_000];
    for (idx, slot) in base.iter_mut().enumerate() {
        *slot = u8::try_from((idx * 31 + 7) & 0xff).unwrap_or(0);
    }

    let copy_count = 40_000usize;
    let mut target = Vec::with_capacity(copy_count);
    let mut raw_ops = Vec::with_capacity(copy_count * 5 + 1);

    for step in 0..copy_count {
        let offset = 20_000 + (step % 40_000);
        target.push(base[offset]);
        raw_ops.push(0x01); // OP_COPY
        push_varint_test(&mut raw_ops, offset as u64);
        push_varint_test(&mut raw_ops, 1);
    }
    raw_ops.push(0x00); // OP_END
    assert!(
        raw_ops.len() > target.len() * 4 + 4096,
        "fragmented op stream ({}) must exceed old 4x+4096 limit ({})",
        raw_ops.len(),
        target.len() * 4 + 4096
    );

    let mut patch = Vec::new();
    patch.extend_from_slice(NDP1_MAGIC);
    patch.push(NDP1_VERSION);
    patch.extend_from_slice(&(base.len() as u64).to_le_bytes());
    patch.extend_from_slice(&(target.len() as u64).to_le_bytes());
    patch.extend_from_slice(&sha256_bytes(&base));
    patch.extend_from_slice(&sha256_bytes(&target));

    let mut enc = ZlibEncoder::new(&mut patch, Compression::fast());
    enc.write_all(&raw_ops).expect("compress fragmented ops");
    enc.finish().expect("finish fragmented ops");

    let restored = unpack_delta(&base, &patch).expect("fragmented 1-byte Copy stream must decode");
    assert_eq!(restored, target);
}

#[test]
fn patch_archive_roundtrip_and_path_validation() {
    let mut archive = PatchArchive::new();
    assert!(archive.is_empty());

    let ndp1 = pack_delta(b"old-content", b"new-content").expect("pack");
    archive
        .insert(PatchEntry::Delta {
            path: "lib/frontend/bundle.js".to_owned(),
            ndp1_bytes: ndp1,
        })
        .expect("insert delta");
    archive
        .insert(PatchEntry::FullZlib {
            path: "lib/frontend/icon.svg".to_owned(),
            zlib_bytes: vec![1, 2, 3],
        })
        .expect("insert full");
    assert_eq!(archive.len(), 2);

    let err = archive
        .insert(PatchEntry::FullZlib {
            path: "../escape.js".to_owned(),
            zlib_bytes: vec![],
        })
        .expect_err("traversal in PatchArchive must fail");
    assert_eq!(err.code(), "path_escape");

    let raw = archive.to_bytes().expect("serialize pak");
    let decoded = PatchArchive::from_bytes(&raw).expect("deserialize pak");
    assert_eq!(decoded, archive);
}

#[test]
fn ed25519_signing_verification_and_redaction() {
    let default_trust = TrustRoot::production_default();
    assert_eq!(default_trust.public_key_hex(), DEFAULT_TRUST_PUBLIC_KEY_HEX);

    let pair = keygen().expect("keygen");
    let debug_text = format!("{pair:?}");
    assert!(
        !debug_text.contains(&pair.secret_pkcs8_hex),
        "GeneratedKeyPair Debug output must redact secret key material"
    );

    let signer = SigningKey::from_pkcs8_hex(&format!("  {}\n", pair.secret_pkcs8_hex))
        .expect("load signing key");
    assert_eq!(signer.public_key_hex(), pair.public_key_hex);
    assert!(
        !format!("{signer:?}").contains(&pair.secret_pkcs8_hex),
        "SigningKey Debug output must redact secret key material"
    );

    let trust = TrustRoot::from_public_key_hex(&pair.public_key_hex).expect("trust root");
    let message = b"{\"schema\":1,\"version\":\"2.0.1\"}";
    let sig_hex = signer.sign_detached_hex(message);
    assert_eq!(sig_hex.len(), 128);

    // Whitespace-padded detached .sig verifies cleanly.
    trust
        .verify_detached_hex(message, &format!("  {sig_hex}\r\n"), "latest.json")
        .expect("valid signature");

    // Default production trust root rejects ephemeral test signature.
    let err = default_trust
        .verify_detached_hex(message, &sig_hex, "latest.json")
        .expect_err("wrong trust root must reject");
    assert_eq!(err.code(), "signature_invalid");

    // Single-byte payload tampering is rejected before JSON parsing.
    let mut tampered = message.to_vec();
    tampered[15] ^= 0x01;
    let err = trust
        .verify_detached_hex(&tampered, &sig_hex, "latest.json")
        .expect_err("tampered payload must reject");
    assert_eq!(err.code(), "signature_invalid");
}

#[test]
fn semver_ordering_and_hash_consistency() {
    let ordered = [
        "1.9.9",
        "2.0.0-alpha",
        "2.0.0-alpha.1",
        "2.0.0-alpha.2",
        "2.0.0-alpha.10",
        "2.0.0-alpha.beta",
        "2.0.0-beta",
        "2.0.0-beta.2",
        "2.0.0-beta.11",
        "2.0.0-rc.1",
        "2.0.0",
        "2.0.1",
        "2.1.0",
        "10.0.0",
    ];
    let parsed: Vec<SemVer> = ordered
        .iter()
        .map(|s| s.parse::<SemVer>().expect(s))
        .collect();
    for window in parsed.windows(2) {
        assert!(
            window[0] < window[1],
            "expected {} < {}",
            window[0],
            window[1]
        );
    }

    let a: SemVer = "2.0.1-rc.1".parse().expect("parse a");
    let b: SemVer = "2.0.1-rc.1".parse().expect("parse b");
    assert_eq!(a, b);
    let mut ha = DefaultHasher::new();
    let mut hb = DefaultHasher::new();
    a.hash(&mut ha);
    b.hash(&mut hb);
    assert_eq!(ha.finish(), hb.finish());

    for bad in [
        "",
        "2.0",
        "01.0.0",
        "2.01.0",
        "2.0.01",
        "2.0.0-",
        "2.0.0-01",
        "2.0.0+build",
    ] {
        assert!(
            bad.parse::<SemVer>().is_err(),
            "expected invalid semver '{bad}' to fail"
        );
    }
}

#[test]
fn path_containment_symlink_escape_and_layer_classification() {
    for bad in [
        "",
        "/etc/passwd",
        "\\Windows\\System32\\cmd.exe",
        "C:/Nodu/main.js",
        "D:secret.txt",
        "../outside.js",
        "lib/../../outside.js",
        "./bundle.js",
        "lib/./bundle.js",
        "lib//bundle.js",
        "lib/frontend/",
        "lib\\frontend\\bundle.js",
        "lib/frontend/bad\0name.js",
        "%2e%2e/outside.js",
        "lib/frontend/bundle.js?evil=1",
        "lib/frontend/bundle.js#frag",
        ".nodu-update/apply.lock",
        ".NODU-UPDATE/last-result.json",
        "Data/projects/blink.c",
        "data/config.json",
        "DATA",
    ] {
        let err = validate_relative_path(bad).expect_err(bad);
        assert_eq!(err.code(), "path_escape", "path '{bad}'");
    }

    assert!(validate_relative_path("lib/frontend/data/table.js").is_ok());

    let temp = TempDir::new().expect("tempdir");
    let app_root = temp.path().join("app");
    let outside = temp.path().join("outside");
    fs::create_dir_all(app_root.join("lib")).expect("mkdir app/lib");
    fs::create_dir_all(&outside).expect("mkdir outside");
    fs::write(outside.join("secret.txt"), b"top-secret").expect("write secret");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&outside, app_root.join("lib/escaped_dir")).expect("dir symlink");
        let err = resolve_contained_path(&app_root, "lib/escaped_dir/secret.txt")
            .expect_err("ancestor symlink escaping app_root must fail");
        assert_eq!(err.code(), "path_escape");

        // Also test a dangling leaf symlink escaping outside `app_root`.
        symlink(
            outside.join("future_target.js"),
            app_root.join("lib/dangling_escape.js"),
        )
        .expect("dangling leaf symlink");
        let err = resolve_contained_path(&app_root, "lib/dangling_escape.js")
            .expect_err("dangling leaf symlink escaping app_root must fail");
        assert_eq!(err.code(), "path_escape");
    }

    assert_eq!(
        classify_layer("lib/frontend/bundle.js"),
        PayloadLayer::Frontend
    );
    assert_eq!(classify_layer("build-info.json"), PayloadLayer::Frontend);
    assert_eq!(classify_layer("package.json"), PayloadLayer::Backend);
    assert_eq!(classify_layer("LICENSE"), PayloadLayer::Frontend);
    assert_eq!(
        classify_layer("THIRD-PARTY-NOTICES.md"),
        PayloadLayer::Frontend
    );

    assert_eq!(
        classify_layer("resources/bin/darwin-arm64/nodu-embedded"),
        PayloadLayer::NativeSidecar
    );
    assert_eq!(
        classify_layer("scope-extension/resources/bin/win32-x64/nodu-updater.exe"),
        PayloadLayer::NativeSidecar
    );
    assert_eq!(
        classify_layer("lib/backend/macos-trash"),
        PayloadLayer::NativeSidecar
    );
    assert_eq!(
        classify_layer("node_modules/@serialport/bindings/build/Release/bindings.node"),
        PayloadLayer::NativeSidecar
    );
    assert_eq!(
        classify_layer("lib/native/helper.dylib"),
        PayloadLayer::NativeSidecar
    );
    assert_eq!(
        classify_layer("lib/native/helper.dll"),
        PayloadLayer::NativeSidecar
    );

    assert_eq!(
        classify_layer("resources/toolkits/arm-none-eabi/bin/arm-none-eabi-gcc"),
        PayloadLayer::Toolkit
    );
    assert_eq!(
        classify_layer("resources/wasi/clang.wasm"),
        PayloadLayer::Toolkit
    );
    assert_eq!(
        classify_layer("scope-extension/resources/stm32/f103.svd"),
        PayloadLayer::Toolkit
    );
    assert_eq!(
        classify_layer("resources/licenses/native-dependencies/manifest.json"),
        PayloadLayer::Toolkit
    );

    assert_eq!(classify_layer("main.cjs"), PayloadLayer::Backend);
    assert_eq!(classify_layer("lib/backend/main.js"), PayloadLayer::Backend);
    assert_eq!(
        classify_layer("resources/cli/nodu-cli.cjs"),
        PayloadLayer::Backend
    );
}

#[test]
fn iterative_scan_app_tree_enforces_max_directory_depth() {
    let temp = TempDir::new().expect("tempdir");
    let app_root = temp.path().join("app");
    let mut deepest = app_root.clone();
    for depth in 1..=MAX_DIRECTORY_DEPTH {
        deepest.push(format!("d{depth}"));
    }
    fs::create_dir_all(&deepest).expect("create max depth dir");
    fs::write(deepest.join("leaf.txt"), b"ok-at-limit").expect("write leaf at limit");

    let scanned = scan_app_tree(&app_root).expect("depth == MAX_DIRECTORY_DEPTH must succeed");
    assert_eq!(scanned.len(), 1);

    let too_deep = deepest.join("overflow");
    fs::create_dir_all(&too_deep).expect("create overflow dir");
    fs::write(too_deep.join("excess.txt"), b"too-deep").expect("write excess leaf");

    let err = scan_app_tree(&app_root).expect_err("depth > MAX_DIRECTORY_DEPTH must fail closed");
    assert_eq!(err.code(), "path_escape");
}
