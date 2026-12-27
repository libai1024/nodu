# SPDX-License-Identifier: MIT
"""Run with python3 -I scripts/slim-arduino-compilers.test.py."""
import hashlib
import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("compilers", Path(__file__).with_name("slim-arduino-compilers.py"))
compiler = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compiler)
RULE = {"newlib": "chip", "prunedPrefixes": ["cc/picolibc/", "cc/cc/lib/other/"]}
BASE = ["cc/", "cc/bin/", "cc/bin/cc-gcc", "cc/bin/cc-g++", "cc/share/", "cc/share/licenses/",
        "cc/share/licenses/COPYING", "cc/cc/", "cc/cc/lib/", "cc/cc/lib/chip/",
        "cc/cc/lib/chip/libc.a", "cc/cc/lib/chip/libstdc++.a", "cc/cc/lib/other/", "cc/cc/lib/other/a",
        "cc/picolibc/", "cc/picolibc/b", "cc/picolibc-extra/", "cc/picolibc-extra/c"]


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.input = Path(tmp.name) / "upstream.tar.gz"
        self.output = self.input.with_name("derived.tar.gz")

    def build(self, *more, omit=(), expected=None):
        with tarfile.open(self.input, "w:gz") as writer:
            for item in [*BASE, *more]:
                if item in omit:
                    continue
                if isinstance(item, tuple):
                    name, kind, link = item
                    member = tarfile.TarInfo(name)
                    member.type, member.linkname = kind, link
                    writer.addfile(member)
                    continue
                member = tarfile.TarInfo(item)
                member.mode = 0o755 if "/bin/" in item else 0o644
                if item.endswith("/"):
                    member.type = tarfile.DIRTYPE
                    writer.addfile(member)
                else:
                    member.size = len(item)
                    writer.addfile(member, io.BytesIO(item.encode()))
        pin = {"size": self.input.stat().st_size, "sha256": hashlib.sha256(self.input.read_bytes()).hexdigest()}
        self.pin = pin
        return compiler.derive(self.input, self.output, pin, RULE, expected)

    def test_preserves_files_modes_and_internal_links_and_rebuilds_identically(self):
        report = self.build(("cc/bin/alias", tarfile.SYMTYPE, "../bin/cc-gcc"),
                            ("cc/bin/hard", tarfile.LNKTYPE, "cc/bin/cc-g++"))
        with tarfile.open(self.output) as z:
            self.assertIn("cc/share/licenses/COPYING", z.getnames())
            self.assertIn("cc/picolibc-extra/c", z.getnames())
            self.assertNotIn("cc/picolibc", z.getnames())
            self.assertNotIn("cc/cc/lib/other/a", z.getnames())
            self.assertEqual(z.getmember("cc/bin/cc-gcc").mode, 0o755)
            self.assertTrue(z.getmember("cc/bin/hard").islnk())
            self.assertEqual(z.extractfile("cc/bin/alias").read(), b"cc/bin/cc-gcc")
        pin = {"size": report["slimmedSize"], "sha256": report["slimmedSha256"]}
        other = self.output.with_name("second.tar.gz")
        self.assertEqual(compiler.derive(self.input, other, self.pin, RULE, pin), report)
        self.assertEqual(other.read_bytes(), self.output.read_bytes())

    def test_duplicate_or_unsafe_names(self):
        for item in ("cc/../evil", "/other/file", "cc/C:", "cc//x", "cc/ab\\c", "cc/bin/CC-GCC",
                     "cc/bin/cc-gcc", "cc/bin/cc-gcc/child", ("cc/pipe", tarfile.FIFOTYPE, "")):
            with self.subTest(item=item), self.assertRaises(ValueError):
                self.build(item)
            self.assertFalse(self.output.exists())

    def test_unsafe_or_unresolved_links(self):
        for target in ("/bin/sh", "../../../cc/bin/cc-gcc", "absent", "../picolibc/b", "alias"):
            with self.subTest(target=target), self.assertRaises(ValueError):
                self.build(("cc/bin/alias", tarfile.SYMTYPE, target))
        for target in ("cc/picolibc/b", "cc/bin", "../cc/bin/cc-gcc"):
            with self.subTest(target=target), self.assertRaises(ValueError):
                self.build(("cc/bin/hard", tarfile.LNKTYPE, target))
        self.assertFalse(self.output.exists())

    def test_require_both_frontends_target_libraries_and_licenses(self):
        for item in ("cc/bin/cc-gcc", "cc/bin/cc-g++", "cc/cc/lib/chip/libc.a", "cc/cc/lib/chip/libstdc++.a",
                     "cc/share/licenses/COPYING", "cc/picolibc/b"):
            with self.subTest(item=item), self.assertRaises(ValueError):
                self.build(omit=(item,))
        with self.assertRaises(ValueError):
            self.build("cc/picolibc/LICENSE.txt")

    def test_invalid_pin_never_publishes(self):
        with self.assertRaises(ValueError):
            self.build(expected={"size": 1, "sha256": "a" * 64})
        with self.assertRaises(ValueError):
            compiler.derive(self.input, self.output, dict(self.pin, sha256="0" * 64), RULE, None)
        self.assertEqual(list(self.input.parent.iterdir()), [self.input])

    def test_preserve_output_and_source(self):
        self.build()
        original = self.input.read_bytes()
        self.output.write_bytes(b"prior")
        for target in (self.input, self.output):
            with self.assertRaises(FileExistsError):
                compiler.derive(self.input, target, self.pin, RULE, None)
        self.assertEqual(self.input.read_bytes(), original)
        self.assertEqual(self.output.read_bytes(), b"prior")


if __name__ == "__main__":
    unittest.main()
