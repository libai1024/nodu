# SPDX-License-Identifier: MIT
import hashlib
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch
import zipfile
import zlib

api = runpy.run_path(str(Path(__file__).with_name("esp32-pack.py")))
windows = runpy.run_path(str(Path(__file__).with_name("windows-esp32-pack.py")))
sha = api["sha256"]


class PackTests(unittest.TestCase):
    def source(self, host):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        bundle, tools = root / "offline" / host, root / "bin" / host
        files = []

        def put(name, kind):
            path = bundle / name
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes((name + " example\n").encode() * 8)
            files.append(dict(path=name, size=path.stat().st_size, sha256=sha(path), kind=kind))
            if kind != "license":
                files[-1]["target"] = name

        exe = ".exe" if host == "win32-x64" else ""
        ext = ".zip" if exe else ".tar.gz"
        put("cli/arduino-cli" + ext, "cli")
        for n in range(13):
            put(f"downloads/packages/tool-{n}" + ext, "package")
        put("data/package_index.json", "index")
        put("sources/licenses/许可.txt", "license")
        put("data/internal/esp32/installed.json", "profile")
        if not exe:
            put("native/ctags", "native")
        manifest = dict(host=host, releaseReady=True, files=files)
        (bundle / "manifest.json").write_text(json.dumps(manifest))
        self.files = files
        catalog = {"host": host}
        for key, name in [("als", "arduino-language-server"), ("clangd", "arduino-clangd/bin/clangd"),
                          *(([("launcher", "arduino-clangd-launcher")]) if exe else [])]:
            file = tools / (name + exe)
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(name.encode() * 64)
            catalog[key] = {"binarySha256": sha(file)}
        (tools / "ARDUINO-LANGUAGE-TOOLS.json").write_text(json.dumps(catalog))
        return bundle, tools, root / ("Nodu-2.1.0-esp32-" + host + ".zip")

    def test_same_bytes_both_hosts_and_random_access(self):
        for host in ("win32-x64", "darwin-arm64"):
            with self.subTest(host=host):
                bundle, tools, path = self.source(host)
                pin = api["write_package"](bundle, path, "2.1.0", tools)
                self.assertEqual(pin["schema"], 2)
                self.assertEqual(len(pin["entries"]), 14)
                self.assertEqual(sha(path), pin["sha256"])
                raw = path.read_bytes()
                with zipfile.ZipFile(path) as z:
                    self.assertIsNone(z.testzip())
                    data = z.read("Arduino-Data.zip")
                self.assertEqual(hashlib.sha256(data).hexdigest(), pin["data"]["sha256"])
                self.assertEqual(data, raw[pin["data"]["start"]:][:len(data)])
                with zipfile.ZipFile(io.BytesIO(data)) as meta:
                    self.assertIn("sources/licenses/许可.txt", meta.namelist())
                    self.assertIsNone(meta.testzip())
                other = [f for f in self.files if f["kind"] in ("index", "profile", "native")]
                self.assertEqual(len(pin["data"]["ranges"]), len(other))
                for record, (start, size) in zip(other, pin["data"]["ranges"]):
                    self.assertEqual(zlib.decompress(data[start:start + size], -15), (bundle / record["path"]).read_bytes())
                for item in pin["editor"]:
                    start, size = item["start"], item["packed"]
                    original = (tools / item["path"]).read_bytes()
                    self.assertEqual(zlib.decompress(raw[start:start + size], -15), original)
                self.assertEqual(pin, api["write_package"](bundle, path.parent / "retry" / path.name, "2.1.0", tools))

    def test_storage_identity_tracks_installed_files_instead_of_application_version(self):
        for host in ("win32-x64", "darwin-arm64"):
            with self.subTest(host=host):
                bundle, tools, path = self.source(host)
                first = api["write_package"](bundle, path, "2.1.0", tools)
                second = api["write_package"](bundle, path.with_name(path.name.replace("2.1.0", "2.1.10")),
                                              "2.1.10", tools)
                self.assertNotEqual(first["sha256"], second["sha256"])
                self.assertNotEqual(first["entries"][0]["start"], second["entries"][0]["start"])
                self.assertEqual(first["storageKey"], second["storageKey"])
                self.assertRegex(first["storageKey"], r"^[0-9a-f]{64}$")
                # The language metadata is installed alongside the executable files.
                catalog = tools / "ARDUINO-LANGUAGE-TOOLS.json"
                catalog.write_bytes(catalog.read_bytes() + b"\n")
                changed = api["write_package"](bundle, path.parent / "new" / path.name, "2.1.0", tools)
                self.assertNotEqual(first["storageKey"], changed["storageKey"])
                self.assertEqual(first["manifestSha256"], changed["manifestSha256"])
                self.assertEqual(first["data"], changed["data"])
                legacy = api["write_package"](bundle, path.parent / "legacy" / path.name, "2.1.0")
                self.assertNotIn("storageKey", legacy)

    def test_optional_checksum_uses_lf_even_when_built_on_windows(self):
        bundle, tools, path = self.source("win32-x64")
        pin = api["write_package"](bundle, path, "2.1.0", tools)
        info = {"version": pin["version"], "sourceCommit": "c" * 40, "sourceDirty": False}
        record = api["manifest_for"](path, info, "esp32")
        self.assertEqual(record["sha256"], pin["sha256"])
        self.assertEqual(path.with_suffix(".sha256").read_bytes(), f"{pin['sha256']}  {path.name}\n".encode("ascii"))

    def test_windows_rebuild_compares_launcher_and_whole_pack_in_private_directory(self):
        bundle, tools, output = self.source("win32-x64")
        name = "arduino-clangd-launcher.exe"
        binary = tools / name
        sample = bytearray(256)
        sample[:2] = b"MZ"
        sample[60] = 128
        sample[128:134] = b"PE\x00\x00\x64\x86"
        binary.write_bytes(sample)
        catalog = tools / "ARDUINO-LANGUAGE-TOOLS.json"
        info = json.loads(catalog.read_bytes())
        info["launcher"]["binarySha256"] = sha(binary)
        catalog.write_text(json.dumps(info))
        pin = api["write_package"](bundle, output, "2.1.0", tools)
        before = set(output.parent.iterdir())

        def compile_again(args, check):
            directory = Path(args[-1])
            self.assertTrue(check)
            self.assertNotEqual(directory, tools)
            self.assertFalse((directory / name).exists())
            (directory / name).write_bytes(sample)

        with patch("subprocess.run", side_effect=compile_again) as compile_job:
            repeat = windows["verify_rebuild"]
            result = repeat(bundle, tools, output, pin)
            self.assertEqual(result["launcherSha256"], result["rebuiltLauncherSha256"])
            self.assertEqual(result["sha256"], result["rebuiltSha256"])
            self.assertEqual(result["sha256"], sha(output))
            self.assertEqual(result["timestamp"], 0)
            changed = dict(pin, entries=pin["entries"][:-1])
            with self.assertRaisesRegex(ValueError, "package"):
                repeat(bundle, tools, output, changed)
            sample[136] = 1
            with self.assertRaisesRegex(ValueError, "timestamp"):
                repeat(bundle, tools, output, pin)
            sample[136] = 0
            sample[-1] = 3
            with self.assertRaisesRegex(ValueError, "launcher"):
                repeat(bundle, tools, output, pin)
            self.assertEqual(compile_job.call_count, 4)
        self.assertEqual(set(output.parent.iterdir()), before)
        self.assertEqual(sha(output), pin["sha256"])
        self.assertEqual(sha(binary), info["launcher"]["binarySha256"])

    def test_unchanged_previous_output_and_inputs_on_failure(self):
        bundle, tools, output = self.source("win32-x64")
        output.write_bytes(b"old package")
        with self.assertRaises(FileExistsError):
            api["write_package"](bundle, output, "2.1.0", tools)
        self.assertEqual(output.read_bytes(), b"old package")
        output.unlink()
        (bundle / "data/package_index.json").write_bytes(b"replacement")
        with self.assertRaises(ValueError):
            api["write_package"](bundle, output, "2.1.0", tools)
        self.assertFalse(output.exists())

    def test_rejects_replaced_language_tool_and_links(self):
        bundle, tools, output = self.source("darwin-arm64")
        file = tools / "arduino-language-server"
        file.write_bytes(b"foreign")
        with self.assertRaises(ValueError):
            api["write_package"](bundle, output, "2.1.0", tools)
        file.unlink()
        file.symlink_to(bundle / "manifest.json")
        with self.assertRaises(ValueError):
            api["write_package"](bundle, output, "2.1.0", tools)
        self.assertFalse(output.exists())

    def test_does_not_trust_unexpected_editor_files(self):
        bundle, tools, output = self.source("win32-x64")
        (tools / "arduino-clangd/bin/another.exe").write_bytes(b"extra")
        with self.assertRaisesRegex(ValueError, "Unexpected editor file"):
            api["write_package"](bundle, output, "2.1.0", tools)
        self.assertFalse(output.exists())

    def test_traversal_is_rejected_before_reading_members(self):
        for path in ("../untrusted", "C:/x", "/root", "bad\\name", "data//extra"):
            bundle, tools, output = self.source("darwin-arm64")
            source = bundle / "manifest.json"
            data = json.loads(source.read_bytes())
            data["files"][14]["path"] = path
            source.write_text(json.dumps(data))
            with self.subTest(path=path), self.assertRaises(ValueError):
                api["write_package"](bundle, output, "2.1.0", tools)
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
