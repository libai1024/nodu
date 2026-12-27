#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Tests use only small, local fixtures. Never execute a component under review."""
import base64
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
import warnings
import zipfile
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("audit", Path(__file__).with_name("verify-arduino-sources.py"))
audit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(audit)


class SourceChecks(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.content = b"package sample\n"
        self.name = "example.org/example@v1.0.0/sample.go"
        self.z = self.root / "source.zip"
        with zipfile.ZipFile(self.z, "w") as f:
            f.writestr(self.name, self.content)
        line = f"{hashlib.sha256(self.content).hexdigest()}  {self.name}\n"
        self.h1 = "h1:" + base64.b64encode(hashlib.sha256(line.encode()).digest()).decode()
        self.record = {"path": "source.zip", "kind": "source", "goModule": "example.org/example",
                       "goVersion": "v1.0.0", "goSum": self.h1}
        self.dep = {"Path": "example.org/example", "Version": "v1.0.0", "Sum": self.h1}
        self.commit = "a" * 40
        self.go = {"Path": "github.com/arduino/foo", "GoVersion": "go1.26.1",
                   "Main": {"Path": "github.com/arduino/foo", "Version": "v1.2.3"}, "Deps": [self.dep],
                   "Settings": [{"Key": k, "Value": v} for k, v in (
                       ("GOARCH", "arm64"), ("GOOS", "darwin"), ("vcs.revision", self.commit), ("vcs.modified", "false"))]}

    def test_module_hash_checks_the_file_names_and_content(self):
        self.assertEqual(audit.module_sum(self.z, self.record), self.h1)
        with zipfile.ZipFile(self.z, "w") as f:
            f.writestr(self.name, b"package Sample\n")
        with self.assertRaisesRegex(ValueError, "checksum"):
            audit.module_sum(self.z, self.record)
        with zipfile.ZipFile(self.z, "w") as f:
            f.writestr("other@v1.0.0/sample.go", self.content)
        with self.assertRaisesRegex(ValueError, "member"):
            audit.module_sum(self.z, self.record)

    def test_invalid_or_duplicate_module_member(self):
        for bad in [self.name, self.name + "\n", self.name + "/../main.go"]:
            with warnings.catch_warnings(), zipfile.ZipFile(self.z, "w") as f:
                warnings.simplefilter("ignore", UserWarning)
                f.writestr(self.name, self.content)
                f.writestr(bad, self.content)
            with self.assertRaisesRegex(ValueError, "member"):
                audit.module_sum(self.z, self.record)

    def check_build(self, **overrides):
        return audit.check_build("builtin:foo@1.2.3", {**self.go, **overrides},
                                 self.commit, "go1.26.1", [self.record])

    def test_replacement_is_the_module_linked_into_the_binary(self):
        self.go["Settings"].append({"Key": "CGO_CFLAGS"})
        old = {"Path": "example.org/old", "Version": "v2.0.0"}
        report = self.check_build(Deps=[dict(old, Replace=self.dep)])
        self.assertEqual(report["modules"], 1)
        self.assertEqual(report["replacements"], 1)
        with self.assertRaisesRegex(ValueError, "modules"):
            self.check_build(Deps=[old])

    def test_wrong_module_version_hash_and_missing_or_duplicate_dependency_fail(self):
        for bad in [[], [self.dep, self.dep], [dict(self.dep, Sum="h1:wrong")], [dict(self.dep, Version="v0.9")]]:
            with self.subTest(deps=bad), self.assertRaisesRegex(ValueError, "modules"):
                self.check_build(Deps=bad)

    def test_host_version_modified_or_missing_revision_fails(self):
        for key in ["GOARCH", "GOOS", "vcs.revision", "vcs.modified"]:
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "identity"):
                self.check_build(Settings=[s for s in self.go["Settings"] if s["Key"] != key])
        for bad in [{"GoVersion": "go1.25.0"}, {"Path": "wrong"},
                    {"Main": dict(self.go["Main"], Version="v9.0.0")},
                    {"Settings": [*self.go["Settings"], {"Key": "GOOS", "Value": "darwin"}]}]:
            with self.assertRaisesRegex(ValueError, "identity"):
                self.check_build(**bad)

    def test_duplicate_or_linked_executable_is_rejected_before_starting_go(self):
        runtime = self.root / "runtime.tar.gz"
        for duplicate in (False, True):
            with tarfile.open(runtime, "w:gz") as tar:
                for name in (["bin/foo", "again/foo"] if duplicate else ["bin/foo"]):
                    entry = tarfile.TarInfo(name)
                    entry.size = 1
                    if not duplicate:
                        entry.type = tarfile.SYMTYPE
                    tar.addfile(entry, io.BytesIO(b"x"))
            with patch.object(audit.subprocess, "run", side_effect=AssertionError("unexpected execution")):
                with self.assertRaisesRegex(ValueError, "executable"):
                    audit.binary_metadata(runtime, "foo")

    def test_source_manifest_cannot_promote_a_gap_or_drop_a_license(self):
        item = dict(self.record, sha256=audit.collector.sha256(self.z), size=self.z.stat().st_size,
                    url="https://example.invalid/archive.zip")
        component = {"component": "fixture@1", "complete": False, "files": ["source.zip"]}
        lock = {"schemaVersion": 1, "coverage": [component], "hosts": [audit.HOST], "files": [item],
                "scope": "test", "notes": []}
        lock["licenseInventory"] = audit.collector.license_inventory([item])
        filename = self.root / "source-manifest.json"
        filename.write_text(json.dumps(dict(lock, releaseReady=True)))
        with self.assertRaisesRegex(ValueError, "review"):
            audit.verify_inventory(self.root, lock)
        filename.write_text(json.dumps(dict(lock, releaseReady=False)))
        audit.verify_inventory(self.root, lock)
        lock["licenseInventory"]["count"] = 1
        with self.assertRaisesRegex(ValueError, "license"):
            audit.verify_inventory(self.root, lock)

    def test_runtime_rejects_missing_files_and_equal_size_change(self):
        (self.root / "cli").mkdir()
        file = self.root / "cli/cli.tar.gz"
        file.write_bytes(b"official")
        assets = {"arduino-cli@1": {"file": file.name, "sha256": audit.collector.sha256(file)}}
        audit.verify_runtime(self.root, assets)
        file.write_bytes(b"modified")
        with self.assertRaisesRegex(ValueError, "runtime"):
            audit.verify_runtime(self.root, assets)
        file.unlink()
        with self.assertRaisesRegex(ValueError, "runtime"):
            audit.verify_runtime(self.root, assets)


if __name__ == "__main__":
    unittest.main()
