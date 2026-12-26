# SPDX-License-Identifier: MIT
"""Derive a Windows base installer input and a pinned, offline ESP32 ZIP."""
import argparse
import json
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile

HOST = "win32-x64"
OFFLINE = Path("resources/app/node_modules/@scope/studio-extension/resources/arduino/offline")
INFO = Path("resources/app/build-info.json")
MARKER = Path("NoduPortable.json")
BIN = OFFLINE.parents[1] / "bin" / HOST
common = runpy.run_path(str(Path(__file__).with_name("esp32-pack.py")))
check_file, json_bytes = common["check_file"], common["json_bytes"]
write_package, manifest_for = common["write_package"], common["manifest_for"]


def read_json(file):
    return json.loads(file.read_bytes())


def verify_rebuild(source, tools, pack, pinned):
    """Recompile the launcher in isolation and compare the complete, indexed ZIP."""
    name = "arduino-clangd-launcher.exe"
    with tempfile.TemporaryDirectory(dir=pack.parent, prefix=".repeat-") as temporary:
        root = Path(temporary)
        editor = root / "editor"
        editor.mkdir()
        # Copy only files that passed editor_files(), never the original launcher.
        for record in pinned["editor"]:
            if record["path"] == name:
                continue
            original = common["regular_file"](tools, record["path"])
            destination = editor / record["path"]
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(original, destination)
        builder = Path(__file__).with_name("windows-arduino-launcher.cjs")
        subprocess.run(["node", str(builder), str(editor)], check=True)
        launcher = common["regular_file"](editor, name)
        with launcher.open("rb") as stream:
            header = stream.read(64)
            stream.seek(int.from_bytes(header[60:64], "little"))
            pe = stream.read(12)
        if len(header) != 64 or header[:2] != b"MZ" or len(pe) != 12 or pe[:6] != b"PE\0\0\x64\x86":
            raise ValueError("Unexpected Windows x64 launcher header")
        timestamp = int.from_bytes(pe[8:12], "little")
        if timestamp != 0:
            raise ValueError("Nonzero PE timestamp in Windows launcher")
        original_hash = common["sha256"](tools / name)
        rebuilt_hash = common["sha256"](launcher)
        if original_hash != rebuilt_hash:
            raise ValueError("Rebuilt Windows launcher differs")
        repeat = write_package(source, root / pack.name, pinned["version"], editor)
        if repeat != pinned or common["sha256"](pack) != repeat["sha256"]:
            raise ValueError("Rebuilt ESP32 package or index differs")
        return {"launcherSha256": original_hash, "rebuiltLauncherSha256": rebuilt_hash, "timestamp": timestamp,
                "artifact": pack.name, "size": pinned["size"], "sha256": pinned["sha256"],
                "rebuiltSha256": repeat["sha256"], "indexMatched": True}


def build(portable, output, *, verify_repeat=False):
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
        pinned = write_package(source, pack, version, portable / BIN)
        if verify_repeat:
            report = verify_rebuild(source, portable / BIN, pack, pinned)
            report.update(version=version, sourceCommit=info["sourceCommit"], targetPlatform=HOST)
            (Path(stage) / f"Nodu-{version}-{HOST}-rebuild.json").write_bytes(json_bytes(report))
            print(json.dumps(report))
        excluded = {BIN / item["path"] for item in pinned["editor"]}
        excluded.update([MARKER, INFO, OFFLINE / "required.json", Path("OFFLINE-README.txt")])
        base.mkdir()
        for item in portable.rglob("*"):
            check_file(item)
            relative = item.relative_to(portable)
            if relative.parts[0].casefold() == "data":
                raise ValueError("User data must never enter a release")
            if relative in excluded or relative.is_relative_to(BIN / "arduino-clangd"):
                continue
            if relative.is_relative_to(OFFLINE / HOST) and relative not in {
                OFFLINE / HOST / "manifest.json", OFFLINE / HOST / "sources/CORRESPONDING-SOURCES.json"
            }:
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
            "见微 Nodu · Windows 基础版\r\n\r\n已内置 K210 和 STM32 开发工具。K210 板需已有兼容的 MaixPy v1 固件。工程、配置和缓存位于 Data。\r\n"
            f"使用 ESP32-C3 / ESP32-S3 时，在设置中打开 Arduino 存储，按需下载，或断网导入 {pack.name}。无需手动解压。\r\n"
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
    parser.add_argument("--verify-rebuild", action="store_true", help="Check a fresh clang/lld build and second ZIP")
    args = parser.parse_args()
    build(args.portable, args.output or args.portable.parent, verify_repeat=args.verify_rebuild)
