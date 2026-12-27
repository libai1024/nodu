#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Regression checks for the offline STM32 release producer."""
import importlib.util
import pathlib
import tempfile
import unittest
from unittest.mock import patch
import subprocess
import zipfile

spec = importlib.util.spec_from_file_location('release', pathlib.Path(__file__).with_name('prepare-stm32-release.py'))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class Inputs(unittest.TestCase):
    def test_arm_multilib_filter_retains_all_c_targets_without_changing_the_input(self):
        with tempfile.TemporaryDirectory() as d:
            source = pathlib.Path(d) / 'source'
            out = pathlib.Path(d) / 'out'
            required = ['nano.specs'] + [target + '/libc_nano.a' for target in release.ARM_LIBRARIES['cortexM']]
            self.assertEqual(len(set(required)), 8)
            excluded = ['arm/v5te/hard/libc.a', 'thumb/v7-a/nofp/libc.a', 'libc.a', 'crt0.o',
                        'thumb/v6-m/nofp/libstdc++.a', 'thumb/v7e-m+dp/softfp/libsupc++.a',
                        'thumb/v7e-m/nofp/libgfortran.a', 'thumb/v7-m/nofp-old/libc.a']
            for name in required + excluded:
                file = source / name
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_bytes(name.encode())
            release.copy(source, out, release.library_filter(source, sysroot=True))
            for name in required + excluded:
                self.assertEqual((source / name).read_bytes(), name.encode())
                self.assertEqual((out / name).exists(), name in required)
            self.assertNotIn('libgcc.a', release.library_filter(source, sysroot=False)(source, ['libgcc.a']))

    def test_incomplete_gcc_is_rejected_before_any_output_is_written(self):
        with tempfile.TemporaryDirectory() as d:
            source = pathlib.Path(d) / 'source'
            out = pathlib.Path(d) / 'out'
            old = source / 'lib/gcc/arm-none-eabi' / release.ARM_LIBRARIES['gcc'] / 'thumb/v7-m/nofp'
            old.mkdir(parents=True)
            (old / 'libgcc.a').write_bytes(b'only M3')
            with self.assertRaisesRegex(ValueError, 'Missing Cortex-M runtime file'):
                release.arm_subset(source, out)
            self.assertFalse(out.exists())

    def test_openocd_usb_selection_gate_is_configuration_only(self):
        with patch.object(release.subprocess, 'run', return_value=subprocess.CompletedProcess(
                [], 0, '', 'NODU_USB_LOCATION_READY\n')) as run:
            release.check_usb_location(pathlib.Path('/toolkit'))
        args = run.call_args.args[0]
        commands = [args[i + 1] for i, arg in enumerate(args) if arg == '-c']
        self.assertEqual(commands, ['adapter usb location 1-1', 'echo NODU_USB_LOCATION_READY', 'shutdown'])
        self.assertNotIn('init', args)

    def test_openocd_without_usb_selection_is_rejected(self):
        with patch.object(release.subprocess, 'run', side_effect=subprocess.CalledProcessError(1, [])):
            with self.assertRaises(subprocess.CalledProcessError):
                release.check_usb_location(pathlib.Path('/toolkit'))
        with patch.object(release.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, '', '')):
            with self.assertRaisesRegex(RuntimeError, 'USB location'):
                release.check_usb_location(pathlib.Path('/toolkit'))

    def test_corrupt_offline_asset_is_not_used(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / 'asset'
            p.write_bytes(b'wrong')
            with self.assertRaisesRegex(RuntimeError, 'invalid offline'):
                release.download({'size': 5, 'sha256': '0' * 64}, p, True)

    def test_valid_offline_asset_needs_no_network(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / 'asset'
            p.write_bytes(b'pinned')
            self.assertEqual(release.download({'size': 6, 'sha256': release.digest(p)}, p, True), p)

    def test_zip_traversal_is_rejected_before_extract(self):
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d) / 'output'
            root.mkdir()
            archive = pathlib.Path(d) / 'attack.zip'
            with zipfile.ZipFile(archive, 'w') as z:
                z.writestr('valid', 'data')
                z.writestr('../escape', 'data')
            with self.assertRaisesRegex(ValueError, 'Unsafe ZIP'):
                release.extract(archive, root)
            self.assertFalse((root / 'valid').exists())
            self.assertFalse((root.parent / 'escape').exists())

    def test_zip_symlink_is_rejected(self):
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d)
            archive = root / 'attack.zip'
            with zipfile.ZipFile(archive, 'w') as z:
                info = zipfile.ZipInfo('link')
                info.external_attr = 0o120777 << 16
                z.writestr(info, '/tmp/elsewhere')
            with self.assertRaisesRegex(ValueError, 'symlink'):
                release.extract(archive, root)


if __name__ == '__main__':
    unittest.main()
