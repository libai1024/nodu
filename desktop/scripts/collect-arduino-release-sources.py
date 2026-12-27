#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Fetch the reviewed source lock and retain original license files without altering vendors.

The lock's coverage flags are review decisions. Download success never upgrades incomplete
coverage, and --require-complete fails while any release component has an unresolved gap.
Requires Python 3.11+ and curl on the build host only.
"""
import argparse
import concurrent.futures
import hashlib
import json
import pathlib
import re
import shutil
import stat
import unicodedata
import subprocess
import tarfile
import tempfile
import urllib.parse
import zipfile


def sha256(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def redirected(path):
    try:
        metadata = path.lstat()
    except FileNotFoundError:
        return False
    return stat.S_ISLNK(metadata.st_mode) or bool(
        getattr(metadata, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)


def safe_path(root, value):
    # Use the same portable namespace for source archives and extracted notices.
    if not isinstance(value, str) or re.search(r'[\x00-\x1f<>:"\\|?*]', value):
        raise ValueError(f"Invalid inventory path: {value}")
    destination = root
    for part in value.split("/"):
        if not part or part.endswith((".", " ")) or re.fullmatch(
                r"(?:CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\..*)?", part, re.I):
            raise ValueError(f"Invalid inventory path: {value}")
        destination /= part
        if redirected(destination):
            raise ValueError(f"Inventory link escapes output or redirects a file: {value}")
    return destination


def inventory_key(name):
    return unicodedata.normalize("NFC", name).casefold()


def matches(target, item):
    return target.is_file() and target.stat().st_size == item["size"] and sha256(target) == item["sha256"]


def fetch(root, item, verify_only, cache_dirs=()):
    target = safe_path(root, item["path"])
    if matches(target, item):
        return item
    for cache in cache_dirs:
        candidate = safe_path(cache, item["path"])
        if not matches(candidate, item):
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=target.parent, suffix=".part", delete=False) as handle:
            temporary = pathlib.Path(handle.name)
        try:
            shutil.copyfile(candidate, temporary)
            if not matches(temporary, item):
                raise ValueError(f"Source changed during copy: {item['path']}")
            temporary.replace(target)
        finally:
            temporary.unlink(missing_ok=True)
        return item
    if verify_only:
        raise ValueError(f"Missing or corrupt pinned source: {item['path']}")
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=target.parent, suffix=".part", delete=False) as handle:
        temporary = pathlib.Path(handle.name)
    try:
        subprocess.run(["curl", "--disable", "--fail", "--silent", "--show-error", "--location",
                        "--proto", "=https", "--proto-redir", "=https", "--retry", "2", "--retry-all-errors",
                        "--connect-timeout", "20", "--max-time", "300", "--max-filesize", str(item["size"]),
                        item["url"], "--output", str(temporary)], check=True)
        if not matches(temporary, item):
            raise ValueError(f"Source checksum mismatch: {item['path']}")
        temporary.replace(target)
    finally:
        temporary.unlink(missing_ok=True)
    return item


def original_licenses(root, item):
    archive = safe_path(root, item["path"])
    # Keep both the inventory directory and the full archive member path.
    # Flat component ZIPs can contain LICENSE and detools/LICENSE with different terms.
    namespace = re.sub(r"(?:\.tar\.(?:gz|xz|bz2)|\.zip)$", "", item["path"].removeprefix("sources/"))
    is_zip = archive.suffix == ".zip"
    with (zipfile.ZipFile(archive) if is_zip else tarfile.open(archive)) as opened:
        members = opened.infolist() if is_zip else opened
        for member in members:
            member_name = member.filename if is_zip else member.name
            size = member.file_size if is_zip else member.size
            regular = not member.is_dir() and not stat.S_ISLNK(member.external_attr >> 16) if is_zip else member.isfile()
            if not regular or size > 2 * 1024 * 1024:
                continue
            name = pathlib.PurePosixPath(member_name).name
            if not re.match(r"^(?:COPYING|COPYRIGHT|LICENSE|LICENCE|NOTICE)(?:$|[.\-_])", name, re.I):
                continue
            if pathlib.PurePosixPath(member_name).is_absolute():
                raise ValueError(f"Invalid inventory path: {member_name}")
            relative = "/".join(("licenses", namespace, *pathlib.PurePosixPath(member_name).parts))
            safe_path(root, relative)
            data = opened.read(member) if is_zip else opened.extractfile(member).read()
            if len(data) != size:
                raise ValueError(f"Truncated notice: {relative}")
            yield {"path": relative, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data),
                   "url": item["url"] + "#" + urllib.parse.quote(member_name), "kind": "license",
                   "sourceArchive": item["path"], "archiveMember": member_name}, data


def stage_licenses(root, entries, expected=None):
    # Preflight the entire namespace. No output notices are replaced until all
    # members, including the last archive's notices, have been checked.
    keys = {inventory_key(item["path"]) for item in entries}
    records = []
    with tempfile.TemporaryDirectory(dir=root, prefix=".notices-") as temp:
        stage = pathlib.Path(temp)
        for item in entries:
            if item.get("kind", "source") != "source":
                continue
            for record, data in original_licenses(root, item):
                name = record["path"]
                key = inventory_key(name)
                if key in keys:
                    raise ValueError(f"Source/license inventory paths collide: {name}")
                keys.add(key)
                destination = safe_path(root, name)
                if destination.exists() and not destination.is_file():
                    raise ValueError(f"Notice is not a regular file: {name}")
                if not matches(destination, record):
                    temporary = safe_path(stage, name)
                    temporary.parent.mkdir(parents=True, exist_ok=True)
                    with temporary.open("xb") as handle:
                        handle.write(data)
                records.append(record)
        if expected is not None and license_inventory(entries + records) != expected:
            raise ValueError("The collected licenses do not match the reviewed inventory")
        for record in records:
            name = record["path"]
            temporary = stage / name
            if temporary.exists():
                destination = safe_path(root, name)
                destination.parent.mkdir(parents=True, exist_ok=True)
                temporary.replace(destination)
    return records


def license_files(root, item):
    return stage_licenses(root, [item])


def license_inventory(files):
    """Host-independent fingerprint of all pinned and archive-derived notices."""
    records = [item for item in files if item["kind"] == "license"]
    digest = hashlib.sha256()
    for item in sorted(records, key=lambda record: record["path"].encode("utf-8")):
        digest.update(f"{item['sha256']} {item['size']} {item['path']}\n".encode("utf-8"))
    return {"count": len(records), "sha256": digest.hexdigest()}


def validate_lock(lock, output):
    if lock.get("schemaVersion") != 1:
        raise ValueError("Unsupported source lock schema")
    hosts = lock.get("hosts")
    if "hosts" in lock and (not isinstance(hosts, list) or not hosts
                            or not all(isinstance(host, str) and host for host in hosts)
                            or len(hosts) != len(set(hosts))):
        raise ValueError("Invalid reviewed source hosts")
    entries = lock["files"]
    paths = {item["path"] for item in entries}
    keys = {inventory_key(name) for name in paths}
    if len(keys) != len(entries) or "source-manifest.json" in keys:
        raise ValueError("Source inventory paths collide with one another or the manifest")
    safe_path(output, "source-manifest.json")
    for item in entries:
        safe_path(output, item["path"])
        if (item["kind"] not in ("source", "license") or not re.fullmatch(r"[0-9a-f]{64}", item["sha256"])
                or type(item["size"]) is not int or item["size"] <= 0):
            raise ValueError("Invalid pinned source record")
        url = urllib.parse.urlsplit(item["url"])
        if url.scheme != "https" or not url.hostname or url.username is not None or url.password is not None:
            raise ValueError("Source URL must use credential-free HTTPS")
    coverage = lock["coverage"]
    if not coverage or len({item["component"] for item in coverage}) != len(coverage):
        raise ValueError("Duplicate component coverage or empty coverage")
    for item in coverage:
        if "hosts" in item and item["hosts"] != hosts:
            raise ValueError(f"Coverage host mismatch: {item['component']}")
        if (not isinstance(item["complete"], bool) or not isinstance(item["files"], list)
                or len(set(item["files"])) != len(item["files"]) or not set(item["files"]).issubset(paths)):
            raise ValueError(f"Invalid coverage record: {item['component']}")
        if item["complete"] and not any(entry["path"] in item["files"] and entry["kind"] == "source" for entry in entries):
            raise ValueError("Complete coverage requires actual source archives")


def collect(lock, output, verify_only=False, require_complete=False, cache_dirs=()):
    if redirected(output):
        raise ValueError("Output cannot be a link")
    for cache in cache_dirs:
        if redirected(cache) or not cache.is_dir():
            raise ValueError("Source cache must be a real directory, not a link")
        if output.resolve().is_relative_to(cache.resolve()) or cache.resolve().is_relative_to(output.resolve()):
            raise ValueError("Read-only cache and output must not overlap")
    validate_lock(lock, output)
    output.mkdir(parents=True, exist_ok=True)
    entries, coverage = lock["files"], lock["coverage"]
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as executor:
        list(executor.map(lambda item: fetch(output, item, verify_only, cache_dirs), entries))
    files = list(entries) + stage_licenses(output, entries, lock.get("licenseInventory"))
    gaps = [item["component"] for item in coverage if not item["complete"]]
    manifest = {"schemaVersion": 1, "scope": lock["scope"], "releaseReady": not gaps,
                "files": sorted(files, key=lambda item: item["path"]), "coverage": coverage,
                "notes": lock["notes"]}
    if "hosts" in lock:
        manifest["hosts"] = lock["hosts"]
    destination = safe_path(output, "source-manifest.json")
    with tempfile.NamedTemporaryFile(dir=output, suffix=".part", delete=False) as handle:
        temporary = pathlib.Path(handle.name)
    try:
        temporary.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        temporary.replace(destination)
    finally:
        temporary.unlink(missing_ok=True)
    sources = [item for item in entries if item["kind"] == "source"]
    print(json.dumps({"sourceArchives": len(sources), "sourceBytes": sum(item["size"] for item in sources),
                      "licenseFiles": len(files) - len(sources), "completeComponents": len(coverage) - len(gaps),
                      "totalComponents": len(coverage), "releaseReady": not gaps, "unresolved": gaps}, ensure_ascii=False))
    if require_complete and gaps:
        raise ValueError("Corresponding-source closure remains incomplete: " + ", ".join(gaps))
    return manifest


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    desktop = pathlib.Path(__file__).resolve().parent.parent
    parser.add_argument("--lock", type=pathlib.Path, default=desktop / "scripts/arduino-release-sources.lock.json")
    parser.add_argument("--out", type=pathlib.Path, default=desktop / ".tools/arduino-release-sources")
    parser.add_argument("--cache-dir", type=pathlib.Path, action="append", default=[],
                        help="Read-only source inventory to check before downloading, repeatable")
    parser.add_argument("--verify-only", action="store_true")
    parser.add_argument("--require-complete", action="store_true")
    args = parser.parse_args()
    try:
        collect(json.loads(args.lock.read_text(encoding="utf-8")), args.out, args.verify_only, args.require_complete, args.cache_dir)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, str(error) + "\n")
