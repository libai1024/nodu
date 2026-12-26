#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Build a slimmed ESP32-C3 / ESP32-S3 Arduino offline bundle from an existing full release archive.

Strips:
  1. Embedded upstream compiler source tarballs (kind == 'source', ~1.62 GiB), recording their
     exact SHA-256 digests and sizes in externalSources + sources/CORRESPONDING-SOURCES.json.
  2. Unopened ESP32 chip SDK archives (esp32p4, p4_es, c5, c6, h2, s2, esp32) and unused
     GDB / OpenOCD / DFU archives (~576 MiB).
  3. Unused picolibc sysroots and unopened-chip Newlib multilib subdirectories inside
     riscv32-esp-elf (keeping rv32imc_zicsr_zifencei for ESP32-C3) and xtensa-esp-elf
     (keeping esp32s3 for ESP32-S3) (~650 MiB compressed).
"""
from __future__ import annotations

import argparse
import hashlib
import io
import json
from pathlib import Path
import shutil
import tempfile
import zipfile

BUNDLE_PREFIX_IN_FULL_ZIP = "Nodu-win32-x64/resources/app/node_modules/@scope/studio-extension/resources/arduino/offline/win32-x64/"
PROFILE_ID = "esp32_esp32_3.3.12_feadd113249efafd"
CORRESPONDING_SOURCES_URL = "https://github.com/libai1024/nodu/releases"

UNOPENED_TOOLS = {
    ("esp32", "esp32-libs"),
    ("esp32", "esp32s2-libs"),
    ("esp32", "esp32c2-libs"),
    ("esp32", "esp32c5-libs"),
    ("esp32", "esp32c6-libs"),
    ("esp32", "esp32h2-libs"),
    ("esp32", "esp32p4-libs"),
    ("esp32", "esp32p4_es-libs"),
    ("esp32", "riscv32-esp-elf-gdb"),
    ("esp32", "xtensa-esp-elf-gdb"),
    ("esp32", "openocd-esp32"),
    ("arduino", "dfu-util"),
}

HERE = Path(__file__).resolve().parent
UPSTREAM = json.loads((HERE / "arduino-release.lock.json").read_bytes())["hosts"]["win32-x64"]
SCOPE = json.loads((HERE / "arduino-compiler-scope.json").read_bytes())


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def slim_compiler_zip(raw_zip_bytes: bytes, pruned_prefixes: list[str], out_path: Path) -> tuple[int, str]:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(io.BytesIO(raw_zip_bytes), "r") as zin, zipfile.ZipFile(
        out_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6
    ) as zout:
        for info in zin.infolist():
            if any(info.filename.startswith(prefix) for prefix in pruned_prefixes):
                continue
            data = zin.read(info.filename)
            new_info = zipfile.ZipInfo(filename=info.filename, date_time=info.date_time)
            new_info.compress_type = zipfile.ZIP_DEFLATED
            new_info.external_attr = info.external_attr
            new_info.create_system = info.create_system
            zout.writestr(new_info, data)
    return out_path.stat().st_size, sha256_file(out_path)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--full-zip", required=True, help="Path to existing Nodu-*-win32-x64.zip containing verified offline bundle")
    parser.add_argument("--output", required=True, help="Output directory for slimmed win32-x64 bundle (e.g. .../bundles/win32-x64)")
    args = parser.parse_args()

    full_zip = Path(args.full_zip)
    out_dir = Path(args.output)
    if out_dir.is_symlink() or out_dir.exists():
        parser.error("Use a new output directory for the Windows bundle")
    out_dir.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out_dir.parent, prefix=".esp32-") as stage:
        prepared = Path(stage) / "bundle"
        prepared.mkdir()
        prepare(full_zip, prepared)
        prepared.rename(out_dir)


def prepare(full_zip, out_dir):
    with zipfile.ZipFile(full_zip, "r") as outer:
        manifest = json.loads(outer.read(BUNDLE_PREFIX_IN_FULL_ZIP + "manifest.json").decode("utf-8"))
        esp_index_rec = next(f for f in manifest["files"] if f.get("target") == "data/package_esp32_index.json")
        esp_index = json.loads(outer.read(BUNDLE_PREFIX_IN_FULL_ZIP + esp_index_rec["path"]).decode("utf-8"))

        esp_pkg = next(p for p in esp_index["packages"] if p["name"] == "esp32")
        esp_plat = next(p for p in esp_pkg["platforms"] if p["architecture"] == "esp32" and p["version"] == "3.3.12")

        # 1. Filter unopened tools from toolsDependencies
        esp_plat["toolsDependencies"] = [
            dep for dep in esp_plat["toolsDependencies"] if (dep["packager"], dep["name"]) not in UNOPENED_TOOLS
        ]

        # Determine active package archive filenames
        active_archive_names = {esp_plat["archiveFileName"]}
        arduino_index_rec = next(f for f in manifest["files"] if f.get("target") == "data/package_index.json")
        arduino_index = json.loads(outer.read(BUNDLE_PREFIX_IN_FULL_ZIP + arduino_index_rec["path"]).decode("utf-8"))
        all_pkgs = [*esp_index["packages"], *arduino_index["packages"]]
        builtins = [
            ("builtin", "ctags", "5.8-arduino11"),
            ("builtin", "dfu-discovery", "0.1.2"),
            ("builtin", "mdns-discovery", "1.1.0"),
            ("builtin", "serial-discovery", "1.5.2"),
            ("builtin", "serial-monitor", "0.15.0"),
        ]
        deps_to_resolve = [
            *((d["packager"], d["name"], d["version"]) for d in esp_plat["toolsDependencies"]),
            *builtins,
        ]
        for packager_name, tool_name, ver in deps_to_resolve:
            tools = [t for p in all_pkgs if p["name"] == packager_name for t in p.get("tools", [])]
            tool = next(t for t in tools if t["name"] == tool_name and t["version"] == ver)
            sys_entry = next(
                (s for host in ("x86_64-mingw32", "i686-mingw32") for s in tool["systems"] if s["host"] == host),
                None,
            )
            if sys_entry is None:
                raise ValueError(f"Missing win32-x64 system entry for {packager_name}:{tool_name}@{ver}")
            active_archive_names.add(sys_entry["archiveFileName"])

        slimmed_packages = {}
        slim_by_filename = {UPSTREAM[k]["file"]: (k, v["prunedPrefixes"]) for k, v in SCOPE.items()}

        external_sources = []
        kept_files = []

        seen = {"manifest.json"}
        for rec in manifest["files"]:
            kind = rec["kind"]
            rel_path = rec["path"]
            if (any(token in ("", ".", "..") for token in rel_path.split("/"))
                    or ":" in rel_path or "\\" in rel_path or rel_path.casefold() in seen):
                raise ValueError(f"Invalid release file: {rel_path}")
            seen.add(rel_path.casefold())

            if kind == "source":
                external_sources.append(
                    {
                        "path": rel_path,
                        "kind": "source",
                        "size": rec["size"],
                        "sha256": rec["sha256"],
                        **({"url": rec["url"]} if "url" in rec else {}),
                    }
                )
                continue

            if rel_path == "sources/CORRESPONDING-SOURCES.json":
                continue

            if kind == "package":
                archive_name = Path(rec["target"]).name
                if archive_name not in active_archive_names:
                    continue
                if archive_name in slim_by_filename:
                    comp_id, pruned_prefixes = slim_by_filename[archive_name]
                    print(f"Slimming {archive_name} ({rec['size'] / 1048576:.1f} MiB)...", flush=True)
                    pin = UPSTREAM[comp_id]
                    original = outer.getinfo(BUNDLE_PREFIX_IN_FULL_ZIP + rel_path)
                    if original.file_size != pin["size"] or any(rec[k] != pin[k] for k in ("size", "sha256")):
                        raise ValueError(f"Unexpected upstream compiler: {comp_id}")
                    raw_bytes = outer.read(original)
                    if sha256_bytes(raw_bytes) != pin["sha256"]:
                        raise ValueError(f"Upstream checksum mismatch: {comp_id}")
                    dest_file = out_dir / rel_path
                    new_size, new_sha = slim_compiler_zip(raw_bytes, pruned_prefixes, dest_file)
                    if SCOPE[comp_id]["win32-x64"] != {"sha256": new_sha, "size": new_size}:
                        raise ValueError(f"Derived compiler differs from reviewed archive: {comp_id}")
                    print(f"  -> {new_size / 1048576:.1f} MiB (saved {(rec['size'] - new_size) / 1048576:.1f} MiB)", flush=True)
                    slimmed_packages[comp_id] = {
                        "upstreamSize": rec["size"],
                        "upstreamSha256": rec["sha256"],
                        "slimmedSize": new_size,
                        "slimmedSha256": new_sha,
                        "prunedPrefixes": pruned_prefixes,
                    }
                    # Update tool entry in esp_index
                    _, tool_short = comp_id.split("@")[0].split(":")
                    tool_ver = comp_id.split("@")[1]
                    tool_obj = next(t for t in esp_pkg["tools"] if t["name"] == tool_short and t["version"] == tool_ver)
                    for sys_item in tool_obj["systems"]:
                        if sys_item["archiveFileName"] == archive_name:
                            sys_item["size"] = str(new_size)
                            sys_item["checksum"] = f"SHA-256:{new_sha}"
                    kept_files.append({**rec, "size": new_size, "sha256": new_sha})
                    continue

            # Skip esp_index and installed.json here; we write their updated versions below
            if rec.get("target") in ("data/package_esp32_index.json", f"data/internal/{PROFILE_ID}/installed.json"):
                continue

            dest_file = out_dir / rel_path
            dest_file.parent.mkdir(parents=True, exist_ok=True)
            with outer.open(BUNDLE_PREFIX_IN_FULL_ZIP + rel_path) as src_s, dest_file.open("wb") as dst_s:
                shutil.copyfileobj(src_s, dst_s, length=1024 * 1024)
            if dest_file.stat().st_size != rec["size"]:
                raise ValueError(f"Unexpected bundle file length: {rel_path}")
            kept_files.append(dict(rec))

    if slimmed_packages.keys() != SCOPE.keys():
        raise ValueError("Incomplete compiler set")

    # Write updated package_esp32_index.json
    esp_index_bytes = (json.dumps(esp_index, indent=2) + "\n").encode("utf-8")
    esp_index_file = out_dir / esp_index_rec["path"]
    esp_index_file.parent.mkdir(parents=True, exist_ok=True)
    esp_index_file.write_bytes(esp_index_bytes)
    kept_files.append({**esp_index_rec, "size": len(esp_index_bytes), "sha256": sha256_bytes(esp_index_bytes)})

    # Write updated installed.json matching slimmed esp_pkg + esp_plat
    installed_rec = next(f for f in manifest["files"] if f.get("target") == f"data/internal/{PROFILE_ID}/installed.json")
    installed_obj = {"packages": [{**esp_pkg, "platforms": [esp_plat]}], "IsTrusted": False, "version": 2}
    installed_bytes = (json.dumps(installed_obj, indent=2) + "\n").encode("utf-8")
    installed_file = out_dir / installed_rec["path"]
    installed_file.parent.mkdir(parents=True, exist_ok=True)
    installed_file.write_bytes(installed_bytes)
    kept_files.append({**installed_rec, "size": len(installed_bytes), "sha256": sha256_bytes(installed_bytes)})

    # Write sources/CORRESPONDING-SOURCES.json
    offer_rel = "sources/CORRESPONDING-SOURCES.json"
    offer_obj = {
        "schema": 1,
        "bundleId": manifest["id"],
        "host": manifest["host"],
        "delivery": "external-offer",
        "correspondingSourcesUrl": CORRESPONDING_SOURCES_URL,
        "notice": "Corresponding upstream source archives for GPL/LGPL Arduino CLI and ESP32 toolchain binaries are published alongside Nodu releases and recorded with exact SHA-256 digests below.",
        "externalSources": external_sources,
    }
    offer_bytes = (json.dumps(offer_obj, indent=2) + "\n").encode("utf-8")
    offer_file = out_dir / offer_rel
    offer_file.parent.mkdir(parents=True, exist_ok=True)
    offer_file.write_bytes(offer_bytes)
    kept_files.append({"path": offer_rel, "kind": "license", "size": len(offer_bytes), "sha256": sha256_bytes(offer_bytes)})

    kept_files.sort(key=lambda r: r["path"])
    active_comp_ids = {"arduino-cli@1.5.1", "esp32:esp32@3.3.12"} | {
        f"{p}:{n}@{v}" for p, n, v in deps_to_resolve
    }
    out_manifest = {
        **manifest,
        "sourceDelivery": "external-offer",
        "correspondingSourcesUrl": CORRESPONDING_SOURCES_URL,
        "slimmedPackages": slimmed_packages,
        "externalSources": external_sources,
        "components": [c for c in manifest.get("components", []) if c.get("id") in active_comp_ids],
        "files": kept_files,
        "totalBytes": sum(r["size"] for r in kept_files),
    }
    (out_dir / "manifest.json").write_text(json.dumps(out_manifest, indent=2) + "\n", encoding="utf-8")
    print(
        json.dumps(
            {
                "files": len(kept_files),
                "totalMiB": round(out_manifest["totalBytes"] / 1048576, 1),
                "externalSourceFiles": len(external_sources),
                "slimmedPackages": list(slimmed_packages.keys()),
            },
            indent=2,
        ),
        flush=True,
    )


if __name__ == "__main__":
    main()
