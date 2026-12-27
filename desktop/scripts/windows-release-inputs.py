# SPDX-License-Identifier: MIT
"""Restore only the unchanged toolchains, drivers and runtime data from a pinned public release."""
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import zipfile

DESKTOP = Path(__file__).resolve().parents[1]
HOST = 'win32-x64'
OUT = DESKTOP / '.tools' / 'release-inputs'
RES = DESKTOP / 'scope-extension' / 'resources'
BASE = 'https://github.com/libai1024/nodu/releases/download/v2.0.0/Nodu-2.0.0-win32-x64.zip.'
ARCHIVE_SHA256 = '82b4f40bddeb7e8522d30e2040c14273849fd51bf726b154f804a20af3c7147d'
PARTS = [
    '1763685978ee8d7b236c4884b2cf20ceafab6ebaf5034a7d91f494067c14e188',
    '5a777f87fea3858b3da6c640a43786ad2985d6a3cb5181b131fa74dc31ddce47',
    'e647fc0f16fcc13ea5b14011909f838a3408a8e4878d28dd5b2802b3fe36252a',
]
ROOT = 'Nodu-win32-x64/'
APP = ROOT + 'resources/app/'
RESOURCE = APP + 'node_modules/@scope/studio-extension/resources/'
STM = RESOURCE + 'toolkits/stm32/' + HOST + '/'
ESP = RESOURCE + 'arduino/offline/' + HOST + '/'


def fetch(archive):
    combined = hashlib.sha256()
    tmp = archive.with_suffix('.part')
    with archive.open('wb') as dest:
        for index, expected in enumerate(PARTS, 1):
            print(f'Downloading toolchain source volume {index}', flush=True)
            subprocess.run(['curl.exe', '-fsSL', '--retry', '4', '--retry-all-errors',
                            '--max-time', '600', BASE + f'{index:03}', '-o', str(tmp)], check=True)
            digest = hashlib.sha256()
            with tmp.open('rb') as source:
                while data := source.read(1024 * 1024):
                    digest.update(data)
                    combined.update(data)
                    dest.write(data)
            tmp.unlink()
            if digest.hexdigest() != expected:
                raise ValueError(f'Volume {index} failed verification')
    if combined.hexdigest() != ARCHIVE_SHA256:
        raise ValueError('Unexpected Windows distribution archive')


def restore(z):
    # Do not reuse application JS, CLI, Rust executables or installer metadata.
    destinations = {
        STM: OUT / 'stm32' / HOST,
        ROOT + 'drivers/ST-LINK/': OUT / 'ST-LINK',
        ROOT + 'drivers/CH343/': OUT / 'CH343',
        APP + 'plugins/': DESKTOP / 'plugins',
        RESOURCE + 'imaging/': RES / 'imaging',
        RESOURCE + 'bin/win32-x64/': RES / 'bin' / HOST,
        RESOURCE + 'licenses/ffmpeg/': RES / 'licenses' / 'ffmpeg',
    }
    for item in z.infolist():
        if item.is_dir():
            continue
        for prefix, root in destinations.items():
            if not item.filename.startswith(prefix):
                continue
            name = item.filename[len(prefix):]
            # The language server, launcher and adapter must come from this
            # checkout. Never restore the previous release's generated binaries.
            if prefix.endswith('bin/win32-x64/') and name.lower() not in {'sdl2.dll', 'ffmpeg.exe', 'ffplay.exe', 'ffprobe.exe'}:
                continue
            if prefix.endswith('plugins/') and name.lower().startswith('nodu-arduino-language/'):
                continue
            if prefix.endswith('licenses/ffmpeg/') and name not in {'ffmpeg-9.0.2.tar.xz', 'SDL2-2.32.10.tar.gz'}:
                continue
            if '..' in PurePosixPath(name).parts or any(c in name for c in '\\:') or name.startswith('/'):
                raise ValueError('Unsafe archive entry')
            target = root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            with z.open(item) as source, target.open('xb') as dest:
                shutil.copyfileobj(source, dest)
            break


def sources(z, records, prefix, component):
    version = (DESKTOP.parent / 'VERSION').read_text().strip()
    path = DESKTOP / 'dist' / f'Nodu-{version}-{HOST}-{component}-sources.zip'
    path.parent.mkdir(exist_ok=True)
    with zipfile.ZipFile(path, 'w', compression=zipfile.ZIP_STORED) as out:
        for record in records:
            name = record['path'].replace('\\', '/')
            if not name.startswith('sources/') or '..' in name.split('/') or ':' in name:
                raise ValueError('Invalid source path')
            digest = hashlib.sha256()
            with z.open(prefix + name) as src, out.open(name, 'w') as dst:
                while data := src.read(1024 * 1024):
                    digest.update(data)
                    dst.write(data)
            if digest.hexdigest() != record['sha256']:
                raise ValueError('Invalid source archive ' + name)
        out.writestr('SOURCE-INDEX.json', json.dumps(records, indent=2))
    if path.stat().st_size >= 2**31:
        raise ValueError('Source bundle exceeds GitHub asset size limit')


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    archive = OUT / 'base.zip'
    fetch(archive)
    slim = OUT / 'arduino' / HOST
    subprocess.run([sys.executable, str(DESKTOP / 'scripts/slim-arduino-bundle.py'),
                    '--full-zip', str(archive), '--output', str(slim)], check=True)
    # The pinned 2.0.0 archive used a Chinese Windows locale. Its two Cyrillic
    # OpenOCD names have no UTF-8 flag, so the ZIP default (CP437) corrupts them.
    with zipfile.ZipFile(archive, metadata_encoding='gbk') as z:
        restore(z)
        stm = json.loads(z.read(STM + 'toolkit.json'))
        esp = json.loads((slim / 'manifest.json').read_text(encoding='utf-8'))
        sources(z, stm['sourceArchives'], STM, 'stm32')
        sources(z, esp['externalSources'], ESP, 'arduino')
    archive.unlink()
    for key, name in [('NODU_STM32_RELEASE_TOOLKITS', 'stm32'), ('NODU_ARDUINO_RELEASE_BUNDLES', 'arduino'),
                      ('NODU_WINDOWS_DRIVERS', 'ST-LINK'), ('NODU_ESP32_WINDOWS_DRIVERS', 'CH343')]:
        with open(os.environ['GITHUB_ENV'], 'a', encoding='utf-8') as env:
            print(f'{key}={OUT / name}', file=env)


if __name__ == '__main__':
    main()
