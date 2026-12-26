#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Prepare a pinned ESP32-C3/S3 macOS compiler from a verified upstream tar.gz."""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
HOST = "darwin-arm64"
BLOCK = 1024 * 1024


def fingerprint(reader):
    sha = hashlib.sha256()
    while chunk := reader.read(BLOCK):
        sha.update(chunk)
    return sha.hexdigest()


class HashReader:
    def __init__(self, reader):
        self.reader = reader
        self.digest = hashlib.sha256()

    def read(self, size):
        data = self.reader.read(size)
        self.digest.update(data)
        return data


def link_target(member):
    name = member.linkname
    if not name or name.startswith("/") or ":" in name or "\\" in name:
        raise ValueError(f"Invalid compiler link: {member.name}")
    if member.islnk():
        return name  # Hardlinks name a previously seen file from the tar root.
    parts = member.name.split("/")[:-1]
    for token in name.split("/"):
        if token == "..":
            if len(parts) <= 1:
                raise ValueError(f"Compiler link outside root: {member.name}")
            parts.pop()
        elif token not in ("", "."):
            parts.append(token)
    return "/".join(parts)


def scan(archive, rule, writer=None):
    """Only stream file data. Never extract archive members onto the build host."""
    prefixes = tuple(rule["prunedPrefixes"])
    root = prefixes[0].split("/")[0]
    removed = dict.fromkeys(prefixes, 0)
    kept, seen, directories, symlinks = {}, set(), set(), {}
    expanded = 0
    for entry in archive:
        name = entry.name
        parts = name.split("/")
        if (not name.isascii() or ":" in name or "\\" in name or parts[0] != root
                or any(s in ("", ".", "..") for s in parts) or name.lower() in seen
                or (len(parts) > 1 and name.rsplit("/", 1)[0] not in directories)):
            raise ValueError(f"Invalid or duplicate compiler path: {name}")
        seen.add(name.lower())
        expanded += entry.size
        if (len(seen) > 8192 or expanded > 3 * 1024**3 or not 0 <= entry.size <= 128 * BLOCK
                or entry.type not in (tarfile.REGTYPE, tarfile.AREGTYPE, tarfile.DIRTYPE,
                                      tarfile.SYMTYPE, tarfile.LNKTYPE)
                or entry.issparse() or (not entry.isfile() and entry.size) or entry.mode & 0o7000):
            raise ValueError(f"Unexpected compiler archive member: {name}")
        if entry.isdir():
            directories.add(name)
        drop = next((p for p in prefixes if (name + "/").startswith(p)), None)
        if drop:
            if writer is None or parts[-1].lower().startswith(("license", "copying", "copyright", "notice")):
                raise ValueError(f"Unexpected file in excluded directory: {name}")
            removed[drop] += entry.size
            continue
        if entry.islnk():
            target = kept.get(link_target(entry))
            if not target or target[0] not in (tarfile.REGTYPE, tarfile.AREGTYPE):
                raise ValueError(f"Invalid compiler hardlink: {name}")
        elif entry.issym():
            symlinks[name] = link_target(entry)
        reader = HashReader(archive.extractfile(entry)) if entry.isfile() else None
        if writer:
            writer.addfile(entry, reader)
        elif reader:
            while reader.read(BLOCK):
                pass
        kept[name] = (entry.type, entry.mode, entry.size, entry.linkname,
                      reader.digest.hexdigest() if reader else None)
    for name, target in symlinks.items():
        if target not in kept or kept[target][0] not in (tarfile.REGTYPE, tarfile.AREGTYPE):
            raise ValueError(f"Invalid compiler symlink: {name}")
    for tool in ("gcc", "g++"):
        exe = kept.get(f"{root}/bin/{root}-{tool}")
        if not exe or not exe[2] or not exe[1] & 0o111:
            raise ValueError(f"Missing executable compiler: {tool}")
    lib = f"{root}/{root}/lib/{rule['newlib']}/"
    if (not all(lib + item in kept for item in ("libc.a", "libstdc++.a"))
            or not any(n.startswith(root + "/share/licenses/") and v[2] for n, v in kept.items())
            or (writer and not all(removed.values()))):
        raise ValueError("Compiler layout no longer matches the reviewed scope")
    return kept, removed


def derive(source, output, pin, rule, expected):
    if output.exists() or output.is_symlink():
        raise FileExistsError(output)
    if not source.is_file() or source.is_symlink() or source.stat().st_size != pin["size"]:
        raise ValueError("Invalid upstream compiler input")
    with source.open("rb") as raw:
        if fingerprint(raw) != pin["sha256"]:
            raise ValueError("Upstream compiler checksum mismatch")
        raw.seek(0)
        with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as temp:
            staged = Path(temp.name)
        try:
            with gzip.GzipFile(fileobj=raw, mode="rb") as src, \
                    tarfile.open(fileobj=src, mode="r|", bufsize=BLOCK) as upstream, \
                    staged.open("wb") as f, gzip.GzipFile(filename="", fileobj=f, mode="wb", mtime=0, compresslevel=6) as dst, \
                    tarfile.open(fileobj=dst, mode="w|", bufsize=BLOCK, copybufsize=BLOCK) as writer:
                members, removed = scan(upstream, rule, writer)
            with gzip.open(staged, "rb") as src, tarfile.open(fileobj=src, mode="r|", bufsize=BLOCK) as check:
                if scan(check, rule)[0] != members:
                    raise ValueError("Repacked compiler contents differ")
            with staged.open("rb") as f:
                actual = {"size": staged.stat().st_size, "sha256": fingerprint(f)}
            if expected is not None and actual != expected:
                raise ValueError(f"Derived compiler differs from the reviewed archive: {actual}")
            os.link(staged, output)  # Publish only after verification, and never replace another file.
            return {"upstreamSize": pin["size"], "upstreamSha256": pin["sha256"],
                    "slimmedSize": actual["size"], "slimmedSha256": actual["sha256"],
                    "prunedPrefixes": rule["prunedPrefixes"], "members": len(members),
                    "keptBytes": sum(v[2] for v in members.values()), "removedBytes": sum(removed.values())}
        finally:
            staged.unlink(missing_ok=True)


if __name__ == "__main__":
    scope = json.loads((HERE / "arduino-compiler-scope.json").read_text())
    inputs = json.loads((HERE / "arduino-release.lock.json").read_text())["hosts"][HOST]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--component", choices=sorted(scope), required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        spec = scope[args.component]
        print(json.dumps(derive(args.input, args.output, inputs[args.component], spec, spec[HOST])))
    except (ValueError, OSError, KeyError, EOFError, tarfile.TarError) as error:
        parser.exit(1, f"{error}\n")
