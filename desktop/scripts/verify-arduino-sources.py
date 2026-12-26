#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Offline audit of the original darwin-arm64 Arduino archives and collected sources.

Run on a producer with Python 3.11+ and a Go tool supporting version -m -json.
The bundle here is the complete input cache, before C3/S3 selection. No downloaded
programs are executed. The checked-in lock remains the source of review decisions.
"""
import argparse
import base64
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tarfile
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
HOST = "darwin-arm64"
SPEC = importlib.util.spec_from_file_location("collector", HERE / "collect-arduino-release-sources.py")
collector = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(collector)


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def verify_runtime(root, assets):
    if collector.redirected(root):
        raise ValueError("Invalid runtime root")
    result = {}
    for component, asset in assets.items():
        name = asset["file"]
        if "/" in name:
            raise ValueError("Invalid runtime name")
        directory = "cli" if component.startswith("arduino-cli@") else "downloads/packages"
        path = collector.safe_path(root, f"{directory}/{name}")
        if (not path.is_file() or path.stat().st_size != asset.get("size", path.stat().st_size)
                or collector.sha256(path) != asset["sha256"]):
            raise ValueError(f"Missing or corrupt runtime: {component}")
        result[component] = path
    return result


def verify_inventory(root, lock):
    if collector.redirected(root) or lock.get("hosts") != [HOST]:
        raise ValueError("Source review host mismatch")
    collector.validate_lock(lock, root)
    manifest = read(collector.safe_path(root, "source-manifest.json"))
    complete = all(c["complete"] for c in lock["coverage"])
    if (any(manifest.get(key) != lock[key] for key in ("schemaVersion", "hosts", "coverage", "scope", "notes"))
            or manifest.get("releaseReady") is not complete):
        raise ValueError("Collected manifest does not match the reviewed lock")
    actual = {f["path"]: f for f in manifest["files"]}
    if len(actual) != len(manifest["files"]):
        raise ValueError("Duplicate inventory path")
    for item in lock["files"]:
        name = item["path"]
        if actual.get(name) != item or not collector.matches(collector.safe_path(root, name), item):
            raise ValueError(f"Unverified source or license: {name}")
    # Include notices extracted from vendor archives. They are not individual
    # lock entries. Their complete path/size/hash inventory is pinned separately.
    if collector.license_inventory(manifest["files"]) != lock.get("licenseInventory"):
        raise ValueError("Incorrect license inventory")
    pinned = {item["path"] for item in lock["files"]}
    for name, record in actual.items():
        if name not in pinned:
            if (record["kind"] != "license" or record.get("sourceArchive") not in pinned
                    or not collector.matches(collector.safe_path(root, name), record)):
                raise ValueError(f"Unexpected or invalid license: {name}")


def module_sum(path, record):
    """Recalculate Go's h1 using the sorted names and uncompressed file digests."""
    prefix = f"{record['goModule']}@{record['goVersion']}/"
    digest = hashlib.sha256()
    with zipfile.ZipFile(path) as archive:
        names = set()
        size = 0
        for member in sorted(archive.infolist(), key=lambda f: f.filename):
            name = member.filename
            size += member.file_size
            if (not name.startswith(prefix) or name in names or "\\" in name or "\n" in name or "\r" in name
                    or any(part in (".", "..", "") for part in name.split("/"))
                    or stat.S_ISLNK(member.external_attr >> 16) or size > 500 * 1024 * 1024):
                raise ValueError(f"Invalid Go module member in {path.name}")
            names.add(name)
            with archive.open(member) as source:
                checksum = hashlib.file_digest(source, "sha256").hexdigest()
            digest.update(f"{checksum}  {name}\n".encode("utf-8"))
    value = "h1:" + base64.b64encode(digest.digest()).decode("ascii")
    if not names or value != record["goSum"]:
        raise ValueError(f"Invalid module checksum for {path.name}")
    return value


def binary_metadata(runtime, tool):
    # Give go version a non-executable file under a fixed private filename.
    with tempfile.TemporaryDirectory(prefix="nodu-go-metadata-") as tmp:
        binary = Path(tmp) / "program"
        with tarfile.open(runtime) as archive:
            for member in archive:
                if Path(member.name).name != tool:
                    continue
                if not member.isfile() or not 0 < member.size <= 96 * 1024 * 1024 or binary.exists():
                    raise ValueError(f"Unexpected executable in {runtime.name}")
                with archive.extractfile(member) as stream:
                    binary.write_bytes(stream.read(member.size))
                if binary.stat().st_size != member.size:
                    raise ValueError(f"Truncated executable in {runtime.name}")
        if not binary.exists():
            raise ValueError(f"Missing executable in {runtime.name}")
        env = dict(os.environ, GOENV="off", GOTOOLCHAIN="local", GOWORK="off", GOPROXY="off", GOTELEMETRY="off")
        result = subprocess.run(["go", "version", "-m", "-json", binary], cwd=tmp, env=env,
                                stdout=subprocess.PIPE, text=True, check=True, timeout=45)
        return json.loads(result.stdout)


def check_build(component, build, revision, go_version, modules):
    main, version = component.split(":")[-1].split("@")
    package = "github.com/arduino/" + main
    # go version omits Value for empty optional flags such as CGO_CFLAGS.
    settings = {s["Key"]: s.get("Value", "") for s in build["Settings"]}
    expected = {"GOOS": "darwin", "GOARCH": "arm64", "vcs.revision": revision, "vcs.modified": "false"}
    if (not re.fullmatch("[0-9a-f]{40}", revision) or len(settings) != len(build["Settings"])
            or any(settings.get(key) != val for key, val in expected.items())
            or build["Path"] != package or build["Main"]["Path"] != package
            or build["Main"]["Version"] not in ("v" + version, "(devel)") or build["GoVersion"] != go_version):
        raise ValueError(f"Go build identity mismatch: {component}")
    expected_modules = {(m["goModule"], m["goVersion"], m["goSum"]) for m in modules}
    deps = [d.get("Replace", d) for d in build["Deps"]]
    actual = {(d.get("Path"), d.get("Version"), d.get("Sum")) for d in deps}
    if len(actual) != len(deps) or len(expected_modules) != len(modules) or actual != expected_modules:
        raise ValueError(f"Linked Go modules differ from source inventory: {component}")
    return {"component": component, "revision": revision, "goVersion": go_version, "modules": len(actual),
            "replacements": sum("Replace" in d for d in build["Deps"])}


def check_go_component(root, files, component, runtime):
    tool, version = component.split(":")[-1].split("@")
    sources = {item["path"]: item for item in files}
    main = f"sources/{tool}-v{version}.tar.gz"
    standard = [n for n in sources if re.fullmatch(r"sources/go1\.[0-9.]+\.src\.tar\.gz", n)]
    if main not in sources or len(standard) != 1:
        raise ValueError(f"Go tool or standard library source missing: {component}")
    with tarfile.open(root / main) as archive:
        revision = archive.pax_headers.get("comment", "")
    with tarfile.open(root / standard[0]) as archive:
        go_version = archive.extractfile("go/VERSION").read(100).decode("ascii").splitlines()[0]
    if standard[0] != f"sources/{go_version}.src.tar.gz":
        raise ValueError(f"Go standard library version mismatch: {component}")
    return check_build(component, binary_metadata(runtime, tool), revision, go_version,
                       [s for s in files if "goModule" in s])


def verify(bundle, root):
    lock = read(HERE / "arduino-release-sources.lock.json")
    verify_inventory(root, lock)
    entries = {f["path"]: f for f in lock["files"]}
    source = {rec["component"]: rec for rec in lock["coverage"]}
    binaries = read(HERE / "arduino-release.lock.json")
    cli = read(HERE.parent / "scope-extension/resources/arduino/cli-manifest.json")
    cli_id = f"arduino-cli@{cli['version']}"
    assets = {**binaries["hosts"][HOST], cli_id: cli["assets"][HOST]}
    if assets.keys() != source.keys():
        raise ValueError("Runtime and reviewed component names differ")
    paths = verify_runtime(bundle, assets)
    other = read(HERE / "arduino-release-sources.win32-x64.lock.json")
    win_entries = {f["path"]: f for f in other["files"]}
    win_coverage = {c["component"]: c for c in other["coverage"]}
    sdk = []
    builds = []
    for item in lock["files"]:
        if "goModule" in item:
            module_sum(root / item["path"], item)
    for component, record in source.items():
        files = [entries[p] for p in record["files"]]
        if re.fullmatch(r"esp32:esp32[a-z0-9_]*-libs@.+", component):
            reference = win_coverage[component]
            if (assets[component] != binaries["hosts"]["win32-x64"].get(component) or not reference["complete"]
                    or set(reference["files"]) != set(record["files"])
                    or any(entries[name] != win_entries.get(name) for name in reference["files"])):
                raise ValueError(f"SDK input differs across hosts: {component}")
            sdk.append({"component": component, "sha256": assets[component]["sha256"], "sources": len(files)})
        if component == cli_id or component.startswith("builtin:") and not component.startswith("builtin:ctags@"):
            builds.append(check_go_component(root, files, component, paths[component]))
    gaps = [name for name, record in source.items() if not record["complete"]]
    return {"host": HOST, "hardwareAccessed": False, "runtimeInputs": len(assets),
            "sourceArchives": sum(f["kind"] == "source" for f in entries.values()),
            "licenseInventory": lock["licenseInventory"], "completeComponents": len(source) - len(gaps),
            "unresolved": gaps, "sdk": sdk, "go": builds,
            "distinctGoModules": sum("goModule" in f for f in entries.values())}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True, help="Original archive cache, before target filtering")
    parser.add_argument("--sources", type=Path, required=True)
    parser.add_argument("--require-complete", action="store_true")
    args = parser.parse_args()
    try:
        report = verify(args.bundle, args.sources)
        print(json.dumps(report, indent=2))
        if args.require_complete and report["unresolved"]:
            raise ValueError("Incomplete source review: " + ", ".join(report["unresolved"]))
    except (OSError, ValueError, KeyError, tarfile.TarError, zipfile.BadZipFile,
            subprocess.SubprocessError) as error:
        parser.exit(1, str(error) + "\n")
