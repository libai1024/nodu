# SPDX-License-Identifier: MIT
"""Derive a Windows base installer input and a pinned, offline ESP32 ZIP."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import zipfile

HOST = "win32-x64"
OFFLINE = Path("resources/app/node_modules/@scope/studio-extension/resources/arduino/offline")
INFO = Path("resources/app/build-info.json")
MARKER = Path("NoduPortable.json")
BLOCK = 1024 * 1024


def sha256(file):
    with file.open("rb") as stream:
        digest = hashlib.sha256()
        for block in iter(lambda: stream.read(BLOCK), b""):
            digest.update(block)
        return digest.hexdigest()


def json_bytes(data):
    return (json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode("utf8")


def read_json(file):
    return json.loads(file.read_bytes())


def check_file(path):
    if path.is_symlink() or (hasattr(path, "is_junction") and path.is_junction()):
        raise ValueError(f"Unexpected link in release input: {path}")


def write_package(source, destination, version):
    manifest = read_json(source / "manifest.json")
    if manifest["host"] != HOST or manifest.get("releaseReady") is not True:
        raise ValueError("Expected the verified Windows x64 Arduino release")
    entries = sorted((f for f in manifest["files"] if f["kind"] in ("cli", "package")), key=lambda f: f["path"])
    if len(entries) != 14 or sum(item["kind"] == "cli" for item in entries) != 1:
        raise ValueError("Unexpected archive set for ESP32-C3/S3")
    identity = {"schema": 1, "version": version, "host": HOST, "manifestSha256": sha256(source / "manifest.json")}
    offsets = []
    # The app reads byte ranges pinned in its own required.json. It never uses paths,
    # compression metadata or executable code provided by an external ZIP directory.
    with zipfile.ZipFile(destination, "x", compression=zipfile.ZIP_STORED) as archive:
        archive.writestr(zipfile.ZipInfo("Nodu-ESP32.json"), json_bytes(identity))
        for item in entries:
            name = item["path"]
            if not re.fullmatch(r"(?:cli|downloads/packages)/[a-zA-Z0-9_.+-]+\.zip", name):
                raise ValueError("Invalid release archive name")
            file = source / name
            check_file(file)
            info = zipfile.ZipInfo(name)
            info.file_size = file.stat().st_size
            if not 0 < info.file_size == item["size"] < 2 ** 31:
                raise ValueError(f"Invalid archive size: {name}")
            with file.open("rb") as src, archive.open(info, "w") as out:
                shutil.copyfileobj(src, out, BLOCK)
            offsets.append({"path": name, "start": info.header_offset + 30 + len(name.encode("ascii"))})
    with destination.open("rb") as raw, zipfile.ZipFile(destination) as archive:
        if len(archive.namelist()) != len(entries) + 1:
            raise ValueError("Unexpected entries in generated ZIP")
        for item, record in zip(entries, offsets):
            info = archive.getinfo(item["path"])
            if info.compress_type != zipfile.ZIP_STORED or info.file_size != item["size"]:
                raise ValueError("Offline entries must be uncompressed")
            raw.seek(record["start"])
            digest, left = hashlib.sha256(), item["size"]
            while left:
                data = raw.read(min(left, BLOCK))
                if not data:
                    raise ValueError("Truncated package")
                left -= len(data)
                digest.update(data)
            if digest.hexdigest() != item["sha256"]:
                raise ValueError(f"Offline package integrity failure: {item['path']}")
    return {**identity, "name": destination.name, "size": destination.stat().st_size,
            "sha256": sha256(destination), "entries": offsets}


def manifest_for(artifact, info, profile):
    record = {k: info[k] for k in ("version", "sourceCommit", "sourceDirty")}
    record.update(profile=profile, targetPlatform=HOST, artifact=artifact.name,
                  sha256=sha256(artifact), size=artifact.stat().st_size)
    artifact.with_suffix(".manifest.json").write_bytes(json_bytes(record))
    artifact.with_suffix(".sha256").write_text(f"{record['sha256']}  {artifact.name}\n", encoding="ascii")
    return record


def build(portable, output):
    portable = portable.resolve(strict=True)
    output = output.resolve()
    if output.is_relative_to(portable) or (portable / "LOCAL-VALIDATION-ONLY.json").exists():
        raise ValueError("Expected an isolated formal release input")
    marker = read_json(portable / MARKER)
    info = read_json(portable / INFO)
    if marker.get("profile") != "full" or marker.get("dataDirectory") != "Data" or info.get("profile") != "full" \
            or info.get("sourceDirty") is not False or info.get("validationOnly") \
            or not re.fullmatch("[a-f0-9]{40}", info.get("sourceCommit", "")):
        raise ValueError("Expected a clean full release")
    version = info["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("Invalid Nodu version")
    source = portable / OFFLINE / HOST
    subprocess.run(["node", "-e", "require('./package-arduino.cjs').validateBundle(process.argv[1], 'win32-x64')",
                    str(source)], cwd=Path(__file__).parent, check=True)
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output, prefix=".nodu-split-") as stage:
        base = Path(stage) / "Nodu-Base-win32-x64"
        pack = Path(stage) / f"Nodu-{version}-esp32-{HOST}.zip"
        archive = Path(stage) / f"Nodu-{version}-base-{HOST}.zip"
        if any((output / file.name).exists() for file in [base, pack, archive]):
            raise ValueError("Base package output already exists")
        pinned = write_package(source, pack, version)
        excluded = {OFFLINE / HOST / item["path"] for item in pinned["entries"]}
        excluded.update([MARKER, INFO, OFFLINE / "required.json", Path("OFFLINE-README.txt")])
        base.mkdir()
        for item in portable.rglob("*"):
            check_file(item)
            relative = item.relative_to(portable)
            if relative.parts[0].casefold() == "data":
                raise ValueError("User data must never enter a release")
            if relative in excluded:
                continue
            target = base / relative
            if item.is_dir():
                target.mkdir(exist_ok=True, parents=True)
            elif item.is_file():
                target.parent.mkdir(exist_ok=True, parents=True)
                shutil.copyfile(item, target)
            else:
                raise ValueError("Unexpected release input")
        (base / MARKER).write_bytes(json_bytes({**marker, "profile": "base"}))
        (base / INFO).write_bytes(json_bytes({**info, "profile": "base", "esp32Package": pinned["sha256"]}))
        (base / OFFLINE / "required.json").write_bytes(json_bytes({"schemaVersion": 1, "hosts": [HOST], "optionalPack": pinned}))
        (base / "OFFLINE-README.txt").write_text(
            "见微 Nodu · Windows 基础版\r\n\r\nSTM32 工具链已内置。工程、配置和缓存位于 Data。\r\n"
            f"使用 ESP32-C3 / ESP32-S3 时，在设置中打开 Arduino 存储，导入 {pack.name}。无需解压或联网。\r\n"
            "ST-LINK 与 CH343 驱动位于 drivers 目录。仅在需要时安装匹配的驱动。\r\n", encoding="utf-8-sig", newline="")
        create_archive = runpy.run_path(str(Path(__file__).with_name("windows-archive.py")))["create_archive"]
        create_archive(base, archive)
        base_info = manifest_for(archive, info, "base")
        pack_info = manifest_for(pack, info, "esp32")
        pending = list(Path(stage).iterdir())
        if any((output / child.name).exists() for child in pending):
            raise ValueError("Refusing to overwrite an existing artifact")
        for child in pending:
            child.rename(output / child.name)
        print(json.dumps({"base": base_info, "esp32": pack_info}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--portable", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    build(args.portable, args.output or args.portable.parent)
