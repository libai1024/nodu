# SPDX-License-Identifier: MIT
"""Assemble version-pinned optional ESP32 resources from a verified desktop build."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
import zipfile

HOSTS = ("darwin-arm64", "win32-x64")
BLOCK = 1024 * 1024


def sha256(file):
    with file.open("rb") as stream:
        digest = hashlib.sha256()
        for block in iter(lambda: stream.read(BLOCK), b""):
            digest.update(block)
        return digest.hexdigest()


def json_bytes(data):
    return (json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode("utf8")


def check_file(path):
    if path.is_symlink() or (hasattr(path, "is_junction") and path.is_junction()):
        raise ValueError(f"Unexpected link in release input: {path}")


def regular_file(base, name):
    path = base
    check_file(path)
    for part in name.split("/"):
        if part in ("", ".", "..") or any(c in part for c in "\\\x00:\r\n"):
            raise ValueError(f"Invalid release entry: {name}")
        path = path / part
        check_file(path)
    if not path.is_file():
        raise ValueError(f"Missing release file: {name}")
    return path


def editor_files(directory, host):
    catalog = "ARDUINO-LANGUAGE-TOOLS.json"
    records = json.loads(regular_file(directory, catalog).read_bytes())
    if records["host"] != host:
        raise ValueError("Language tool host mismatch")
    exe = ".exe" if host == "win32-x64" else ""
    codes = {"arduino-language-server" + exe: "als", "arduino-clangd/bin/clangd" + exe: "clangd"}
    if exe:
        codes["arduino-clangd-launcher.exe"] = "launcher"
    for name, key in codes.items():
        if sha256(regular_file(directory, name)) != records.get(key, {}).get("binarySha256"):
            raise ValueError(f"Language tool digest mismatch: {name}")
    names = set(codes) | {catalog}
    for item in (directory / "arduino-clangd").rglob("*"):
        check_file(item)
        if item.is_file():
            names.add(item.relative_to(directory).as_posix())
    if len(names) > 2048 or len({name.casefold() for name in names}) != len(names):
        raise ValueError("Invalid editor inventory")
    total = 0
    for name in sorted(names):
        if name not in codes and name not in (catalog, "arduino-clangd/LICENSE.TXT") and not re.fullmatch(
                r"arduino-clangd/lib/clang/[0-9]+/include/[a-zA-Z0-9_./+-]+", name):
            raise ValueError(f"Unexpected editor file: {name}")
        file = regular_file(directory, name)
        size = file.stat().st_size
        total += size
        if not 0 < size <= 256 * 2**20 or total > 512 * 2**20:
            raise ValueError("Editor resource exceeds installation limit")
        yield file, {"path": name, "sha256": sha256(file), "size": size, "executable": name in codes}


def add_member(archive, file, record, *, compress=False, prefix=""):
    """ZIP_STORED archives and raw DEFLATE ranges are located by trusted offsets only."""
    name = prefix + record["path"]
    if file.stat().st_size != record["size"] or not 0 <= record["size"] < 2**30:
        raise ValueError(f"Invalid release file size: {name}")
    info = zipfile.ZipInfo(name)
    info.compress_type = zipfile.ZIP_DEFLATED if compress else zipfile.ZIP_STORED
    info.file_size = record["size"]
    digest = hashlib.sha256()
    with file.open("rb") as src, archive.open(info, "w") as out:
        while block := src.read(BLOCK):
            digest.update(block)
            out.write(block)
    if info.file_size != record["size"] or digest.hexdigest() != record["sha256"] or info.extra:
        raise ValueError(f"Invalid release file or ZIP metadata: {name}")
    return info.header_offset + 30 + len(name.encode("utf8")), info.compress_size


def build_data(bundle, manifest, path):
    # Keep the indexed copy compressed. Only a needed platform file is inflated
    # into the Arduino home. Licenses and the source offer remain readable in this ZIP.
    ranges = []
    with zipfile.ZipFile(path, "x") as z:
        for item in manifest["files"]:
            if item["kind"] in ("package", "cli"):
                continue
            if item["kind"] not in ("index", "profile", "native", "license"):
                raise ValueError("Use an external-offer bundle with embedded notices")
            file = regular_file(bundle, item["path"])
            start, size = add_member(z, file, item, compress=True)
            if item["kind"] != "license":
                if max(size, item["size"]) > 128 * 2**20:
                    raise ValueError("Platform file exceeds installation limit")
                ranges.append([start, size])
    if not ranges or path.stat().st_size > 256 * 2**20:
        raise ValueError("Invalid platform data size")
    return {"path": path.name, "size": path.stat().st_size, "sha256": sha256(path), "ranges": ranges}


def storage_key(host, manifest_sha256, data, editor):
    """Bind installed content independently of the versioned transport ZIP."""
    fields = ["nodu-esp32-storage-v1", host, manifest_sha256, data["size"], data["sha256"], data["ranges"],
              [[e["path"], e["size"], e["sha256"], e["executable"]] for e in editor]]
    return hashlib.sha256(json.dumps(fields, ensure_ascii=False, separators=(",", ":")).encode("utf8")).hexdigest()


def write_package(source, destination, version, tools=None):
    manifest_path = regular_file(source, "manifest.json")
    manifest = json.loads(manifest_path.read_bytes())
    host = manifest["host"]
    if host not in HOSTS or manifest.get("releaseReady") is not True or not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError("Expected a verified desktop Arduino release")
    if destination.name != f"Nodu-{version}-esp32-{host}.zip":
        raise ValueError("Unexpected ESP32 package name")
    entries = sorted((f for f in manifest["files"] if f["kind"] in ("cli", "package")), key=lambda f: f["path"])
    if len(entries) != 14 or sum(item["kind"] == "cli" for item in entries) != 1:
        raise ValueError("Unexpected archive set for ESP32-C3/S3")
    if len({f["path"].casefold() for f in manifest["files"]}) != len(manifest["files"]):
        raise ValueError("Duplicate bundle path")
    identity = {"schema": 2 if tools else 1, "version": version, "host": host, "manifestSha256": sha256(manifest_path)}
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.exists() or destination.is_symlink():
        raise FileExistsError(destination)
    with tempfile.TemporaryDirectory(dir=destination.parent, prefix=".esp32-") as scratch:
        staged = Path(scratch) / destination.name
        offsets, editor = [], []
        with zipfile.ZipFile(staged, "x") as archive:
            archive.writestr(zipfile.ZipInfo("Nodu-ESP32.json"), json_bytes(identity))
            for item in entries:
                name = item["path"]
                if not re.fullmatch(r"(?:cli|downloads/packages)/[a-zA-Z0-9_.+-]+\.(?:zip|tar\.gz)", name):
                    raise ValueError(f"Invalid release archive name: {name}")
                start, size = add_member(archive, regular_file(source, name), item)
                if size != item["size"] or not size:
                    raise ValueError("Unexpected archive compression")
                offsets.append({"path": name, "start": start})
            if tools:
                path = Path(scratch) / "Arduino-Data.zip"
                data = build_data(source, manifest, path)
                data["start"], _ = add_member(archive, path, data)
                for file, record in editor_files(tools, host):
                    start, packed = add_member(archive, file, record, compress=True, prefix="editor/")
                    editor.append({**record, "start": start, "packed": packed})
        if staged.stat().st_size >= 2**31:
            raise ValueError("Optional ESP32 package exceeds release size limit")
        with zipfile.ZipFile(staged) as z:
            if z.testzip() is not None:
                raise ValueError("ESP32 archive CRC mismatch")
        result = {**identity, "name": destination.name, "size": staged.stat().st_size,
                  "sha256": sha256(staged), "entries": offsets}
        if tools:
            result.update(data=data, editor=editor, storageKey=storage_key(host, identity["manifestSha256"], data, editor))
        if os.name == "nt":
            staged.rename(destination)  # Windows will not overwrite an existing destination.
        else:
            os.link(staged, destination)
        return result


def manifest_for(artifact, info, profile, host="win32-x64"):
    record = {k: info[k] for k in ("version", "sourceCommit", "sourceDirty")}
    record.update(profile=profile, targetPlatform=host, artifact=artifact.name,
                  sha256=sha256(artifact), size=artifact.stat().st_size)
    artifact.with_suffix(".manifest.json").write_bytes(json_bytes(record))
    # Keep the filename portable to checksum readers that treat CR as a literal.
    artifact.with_suffix(".sha256").write_bytes(f"{record['sha256']}  {artifact.name}\n".encode("ascii"))
    return record


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True, help="Staged macOS Contents/Resources/app directory")
    parser.add_argument("--output", type=Path, required=True, help="New, empty packaging directory")
    args = parser.parse_args()
    info = json.loads(regular_file(args.app, "build-info.json").read_bytes())
    if (info.get("profile") != "base" or info.get("sourceDirty") is not False
            or not re.fullmatch("[a-f0-9]{40}", info.get("sourceCommit", ""))):
        parser.error("Expected a clean base build")
    if not args.output.is_dir() or any(args.output.iterdir()):
        parser.error("Use an empty packaging directory")
    root = args.app / "node_modules/@scope/studio-extension/resources"
    host = "darwin-arm64"
    package = args.output / f"Nodu-{info['version']}-esp32-{host}.zip"
    pin = write_package(root / "arduino/offline" / host, package, info["version"], root / "bin" / host)
    manifest_for(package, info, "esp32", host)
    print(json.dumps(pin))
