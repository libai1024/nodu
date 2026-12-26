# SPDX-License-Identifier: MIT
import hashlib
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
import zipfile
import zlib

api = runpy.run_path(str(Path(__file__).with_name("esp32-pack.py")))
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
