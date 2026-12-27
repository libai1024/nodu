#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Offline integrity tests for the corresponding-source release gate."""
import contextlib
import hashlib
import importlib.util
import io
import json
import pathlib
import tarfile
import tempfile
import unittest
import zipfile
from unittest import mock

spec = importlib.util.spec_from_file_location("source_collector", pathlib.Path(__file__).with_name("collect-arduino-release-sources.py"))
collector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(collector)


class SourceIntegrityTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = pathlib.Path(self.temporary.name)
        self.archive = self.root / "sources/fixture.tar.gz"
        self.archive.parent.mkdir()
        self.write_archive({"fixture/COPYING": b"Original license\n", "fixture/main.c": b"int main(void) { return 0; }\n"})
        self.lock = {
            "schemaVersion": 1, "scope": "fixture", "notes": [],
            "files": [{"path": "sources/fixture.tar.gz", "sha256": collector.sha256(self.archive),
                       "size": self.archive.stat().st_size, "url": "https://example.invalid/fixture.tar.gz", "kind": "source"}],
            "coverage": [{"component": "fixture@1", "files": ["sources/fixture.tar.gz"], "complete": True}],
        }

    def write_archive(self, members):
        with tarfile.open(self.archive, "w:gz") as archive:
            for name, data in members.items():
                member = tarfile.TarInfo(name)
                member.size = len(data)
                archive.addfile(member, io.BytesIO(data))

    def collect(self, **options):
        with contextlib.redirect_stdout(io.StringIO()), mock.patch.object(collector.subprocess, "run", side_effect=AssertionError("Verification must not use network")):
            return collector.collect(self.lock, self.root, verify_only=True, **options)

    def test_retains_original_archive_and_license_bytes_without_network(self):
        original = self.archive.read_bytes()
        manifest = self.collect(require_complete=True)
        self.assertTrue(manifest["releaseReady"])
        self.assertEqual(self.archive.read_bytes(), original)
        license_record = next(item for item in manifest["files"] if item["kind"] == "license")
        self.assertEqual((self.root / license_record["path"]).read_bytes(), b"Original license\n")
        self.assertEqual(license_record["sha256"], hashlib.sha256(b"Original license\n").hexdigest())
        self.assertFalse((self.root / "fixture/main.c").exists())

    def test_same_size_corruption_is_rejected(self):
        changed = bytearray(self.archive.read_bytes())
        changed[-1] ^= 1
        self.archive.write_bytes(changed)
        with self.assertRaisesRegex(ValueError, "corrupt pinned source"):
            self.collect()
        self.assertFalse((self.root / "source-manifest.json").exists())

    def test_registry_license_is_retained_but_cannot_replace_source(self):
        license_path = self.root / "registry-LICENSE.txt"
        license_path.write_bytes(b"Original registry license\n")
        record = {"path": license_path.name, "kind": "license", "size": license_path.stat().st_size,
                  "sha256": collector.sha256(license_path), "url": "https://example.invalid/license.txt"}
        self.lock["files"].append(record)
        self.lock["coverage"][0]["files"].append(license_path.name)
        manifest = self.collect(require_complete=True)
        self.assertIn(record, manifest["files"])
        self.lock["coverage"][0]["files"] = [license_path.name]
        with self.assertRaisesRegex(ValueError, "requires actual source archives"):
            self.collect(require_complete=True)

    def test_incomplete_review_cannot_be_promoted_by_valid_download(self):
        self.lock["coverage"][0]["complete"] = False
        self.assertFalse(self.collect()["releaseReady"])
        with self.assertRaisesRegex(ValueError, "closure remains incomplete"):
            self.collect(require_complete=True)
        saved = json.loads((self.root / "source-manifest.json").read_text())
        self.assertFalse(saved["coverage"][0]["complete"])
        self.assertFalse(saved["releaseReady"])

    def test_inventory_traversal_and_symlink_escape_are_rejected(self):
        for unsafe in ["../source.tar.gz", "/source.tar.gz", "sources/../source.tar.gz", "sources\\source.tar.gz"]:
            with self.subTest(path=unsafe), self.assertRaises(ValueError):
                collector.safe_path(self.root, unsafe)
        with tempfile.TemporaryDirectory() as outside:
            (self.root / "escape").symlink_to(outside, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "escapes output"):
                collector.safe_path(self.root, "escape/COPYING")

    def test_archive_license_traversal_is_rejected(self):
        self.write_archive({"fixture/../../../COPYING": b"must not escape"})
        item = self.lock["files"][0]
        item.update(sha256=collector.sha256(self.archive), size=self.archive.stat().st_size)
        with self.assertRaisesRegex(ValueError, "Invalid inventory path"):
            self.collect()

    def test_untrusted_url_is_rejected_even_when_archive_is_cached(self):
        for url in ["http://example.invalid/source", "https://user:password@example.invalid/source", "file:///source", "https:///source"]:
            with self.subTest(url=url), self.assertRaisesRegex(ValueError, "credential-free HTTPS"):
                self.lock["files"][0]["url"] = url
                self.collect()

    def test_duplicate_coverage_is_rejected(self):
        self.lock["coverage"].append(dict(self.lock["coverage"][0]))
        with self.assertRaisesRegex(ValueError, "Duplicate component coverage"):
            self.collect()

    def test_go_module_zip_preserves_license_and_rejects_traversal(self):
        archive = self.root / 'sources/module.zip'
        item = dict(self.lock['files'][0], path='sources/module.zip')
        with zipfile.ZipFile(archive, 'w') as z:
            z.writestr('example.org/module@v1.0/LICENSE', b'Unmodified module license')
            z.writestr('example.org/module@v1.0/main.go', b'package module')
            z.writestr('LICENSE.txt', b'Root component license')
        records = collector.license_files(self.root, item)
        self.assertEqual(len(records), 2)
        self.assertEqual((self.root / records[0]['path']).read_bytes(), b'Unmodified module license')
        with zipfile.ZipFile(archive, 'w') as z:
            z.writestr('module/../../../LICENSE', b'escape')
        with self.assertRaisesRegex(ValueError, 'Invalid inventory path'):
            collector.license_files(self.root, item)

    def test_flat_zip_licenses_and_same_named_archives_cannot_overwrite(self):
        first = self.root / 'sources/first/component.zip'
        second = self.root / 'sources/second/component.zip'
        for archive in (first, second):
            archive.parent.mkdir(parents=True)
            with zipfile.ZipFile(archive, 'w') as z:
                z.writestr('LICENSE', b'Root license')
                z.writestr('vendor/LICENSE', b'Different vendor license')
        records = []
        for archive in (first, second):
            records.extend(collector.license_files(self.root, {'path': archive.relative_to(self.root).as_posix(),
                           'url': 'https://example.invalid/component.zip'}))
        self.assertEqual(len({record['path'].casefold() for record in records}), 4)
        self.assertEqual([(self.root / record['path']).read_bytes() for record in records],
                         [b'Root license', b'Different vendor license'] * 2)

    def test_cache_is_read_only_and_only_checked_bytes_are_copied(self):
        original = self.archive.read_bytes()
        with tempfile.TemporaryDirectory() as other:
            other = pathlib.Path(other)
            for name, data in (("bad", bytes(len(original))), ("good", original)):
                folder = other / name / "sources"
                folder.mkdir(parents=True)
                (folder / self.archive.name).write_bytes(data)
            (other / "good/source-manifest.json").write_text("not a grant to distribute")
            self.archive.unlink()
            with self.assertRaisesRegex(ValueError, "Missing or corrupt"):
                self.collect(cache_dirs=[other / "bad"])
            self.assertFalse(self.archive.exists())
            manifest = self.collect(cache_dirs=[other / "bad", other / "good"])
            self.assertEqual(manifest["coverage"], self.lock["coverage"])
            self.assertEqual(self.archive.read_bytes(), original)
            self.assertFalse(self.archive.samefile(other / "good/sources" / self.archive.name))
            self.assertEqual((other / "bad/sources" / self.archive.name).read_bytes(), bytes(len(original)))
            self.assertFalse((other / "good/licenses").exists())

    def test_redirected_cache_and_overlapping_outputs_are_rejected(self):
        with tempfile.TemporaryDirectory() as other:
            other = pathlib.Path(other)
            self.archive.rename(other / self.archive.name)
            (other / "sources").symlink_to(other, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "link|redirect"):
                self.collect(cache_dirs=[other])
            self.assertFalse(self.archive.exists())
            for cache in (self.root, self.root / "sources", self.root.parent):
                with self.subTest(cache=cache), self.assertRaisesRegex(ValueError, "overlap"):
                    self.collect(cache_dirs=[cache])

    def test_license_collision_does_not_clobber_existing_files_or_prior_manifest(self):
        self.collect()
        old = (self.root / "source-manifest.json").read_bytes()
        existing = self.root / "licenses/fixture/fixture/COPYING"
        self.write_archive({"fixture/COPYING": b"first", "fixture/copying": b"second"})
        self.lock["files"][0].update(sha256=collector.sha256(self.archive), size=self.archive.stat().st_size)
        with self.assertRaisesRegex(ValueError, "collide"):
            self.collect()
        self.assertEqual(existing.read_bytes(), b"Original license\n")
        self.assertEqual((self.root / "source-manifest.json").read_bytes(), old)

    def test_inside_symlink_and_hard_link_do_not_overwrite_pinned_files(self):
        original = self.archive.read_bytes()
        file = self.root / "licenses/fixture/fixture/COPYING"
        file.parent.mkdir(parents=True)
        file.symlink_to(self.archive)
        with self.assertRaisesRegex(ValueError, "link|redirect"):
            self.collect()
        self.assertEqual(self.archive.read_bytes(), original)
        file.unlink()
        file.hardlink_to(self.archive)
        self.collect()
        self.assertEqual(self.archive.read_bytes(), original)
        self.assertEqual(file.read_bytes(), b"Original license\n")

    def test_reserved_manifest_and_cross_platform_collisions_fail_before_fetch(self):
        for name in ["source-manifest.json", "SOURCE-MANIFEST.JSON", "sources/FIXTURE.tar.gz",
                     "sources/fixture.tar.gz:stream", "sources/fixture.tar.gz.", "sources/CON.txt"]:
            with self.subTest(name=name):
                self.lock["files"][1:] = [dict(self.lock["files"][0], path=name)]
                with self.assertRaisesRegex(ValueError, "Invalid inventory path|collide"):
                    self.collect()
        self.assertFalse((self.root / "source-manifest.json").exists())

    def test_empty_coverage_or_claim_for_different_host_cannot_pass(self):
        self.lock["hosts"] = ["darwin-arm64"]
        self.lock["coverage"][0]["hosts"] = ["win32-x64"]
        with self.assertRaisesRegex(ValueError, "host"):
            self.collect(require_complete=True)
        self.lock["coverage"].clear()
        with self.assertRaisesRegex(ValueError, "coverage"):
            self.collect(require_complete=True)


if __name__ == "__main__":
    unittest.main()
