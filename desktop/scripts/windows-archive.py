# SPDX-License-Identifier: MIT
"""Build a portable Windows ZIP without relying on the host ANSI code page."""
import argparse
from pathlib import Path
import zipfile


def create_archive(directory: Path, destination: Path):
    directory = directory.resolve(strict=True)
    if not directory.is_dir() or destination.resolve().is_relative_to(directory):
        raise ValueError('Specify a portable directory and an output file outside it')
    entries = set()
    with zipfile.ZipFile(destination, 'x', compression=zipfile.ZIP_DEFLATED, compresslevel=6) as z:
        for item in [directory, *sorted(directory.rglob('*'))]:
            if item.is_symlink() or (hasattr(item, 'is_junction') and item.is_junction()):
                raise ValueError(f'Unexpected link: {item}')
            name = item.relative_to(directory.parent).as_posix()
            if item.is_dir():
                name += '/'
            elif not item.is_file():
                raise ValueError(f'Unexpected filesystem entry: {item}')
            entries.add(name)
            # Recompressing the already-packed toolchains adds build time for little gain.
            packed = item.suffix.lower() in ('.zip', '.gz', '.xz', '.bz2', '.7z')
            z.write(item, name, compress_type=zipfile.ZIP_STORED if packed else zipfile.ZIP_DEFLATED)
    with zipfile.ZipFile(destination) as z:
        if len(entries) != len(z.namelist()) or entries != set(z.namelist()):
            raise ValueError('Portable ZIP filenames did not round-trip')
        totals = {}
        for item in z.infolist():
            if item.is_dir():
                continue
            component = 'application'
            if '/studio-extension/resources/toolkits/stm32/' in item.filename:
                component = 'stm32'
            elif '/studio-extension/resources/arduino/' in item.filename:
                component = 'arduino'
            elif '/resources/app/' not in item.filename:
                component = 'electron-and-drivers'
            entry = totals.setdefault(component, [0, 0])
            entry[0] += item.compress_size
            entry[1] += item.file_size
        for component, (packed, unpacked) in sorted(totals.items()):
            print(f'Windows package {component}: packed={packed} unpacked={unpacked}')
        corrupt = z.testzip()
        if corrupt:
            raise ValueError(f'ZIP integrity check failed: {corrupt}')
    print(f'Verified {len(entries)} ZIP entries, {destination.stat().st_size} bytes')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('directory', type=Path)
    parser.add_argument('destination', type=Path)
    opts = parser.parse_args()
    create_archive(opts.directory, opts.destination)
