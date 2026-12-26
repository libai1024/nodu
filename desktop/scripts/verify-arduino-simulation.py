#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Independently verify the two Nodu exports from one isolated acceptance run."""
import hashlib
import json
from pathlib import Path
import sys
import zipfile


def sha(data):
    return hashlib.sha256(data).hexdigest()


def digest(value):
    return sha(json.dumps(value, ensure_ascii=False, separators=(',', ':')).encode('utf8'))


def tree(files):
    return digest({name: sha(files[name]) for name in sorted(files)})


def verify(evidence, case, both, layout="offline"):
    chip = case['chip']
    size = {'esp32c3': 4, 'esp32s3': 8}[chip] * 1024**2
    receipt, export = case['compile']['receipt'], case['simulation']
    package = evidence / (chip + '.esp-sim.zip')
    assert case['ok'] and export['ok'] and receipt['target'] == chip
    assert package.stat().st_size <= 64 * 1024**2
    assert sha(package.read_bytes()) == export['packageSha256']
    with zipfile.ZipFile(package) as archive:
        names = archive.namelist()
        assert len(names) == len(set(names)) <= 128
        assert sum(f.file_size for f in archive.infolist()) <= 64 * 1024**2
        files = {name: archive.read(name) for name in names}  # also checks ZIP CRCs
    assert tree(files) == export['contentDigest']
    manifest = json.loads(files['simulation-manifest.json'])
    assert manifest['schemaVersion'] == 1 and manifest['mergedBaseOffset'] == 0
    assert manifest['target']['chip'] == chip and manifest['target']['flash']['sizeBytes'] == size
    assert manifest['target']['fqbn'] == case['buildFqbn'] == receipt['configuration']
    assert manifest['buildId'] == export['buildId'] == receipt['buildId']
    records = {item['path']: item for item in manifest['files']}
    assert len(records) == len(manifest['files']) == len(names) - 1
    assert set(records) == set(names) - {'simulation-manifest.json'}
    roles = {}
    for name, item in records.items():
        assert item['size'] == len(files[name]) and item['sha256'] == sha(files[name])
        if item['role'] != 'source':
            assert item['role'] not in roles
            roles[item['role']] = files[name]
    assert sha(roles['elf']) == receipt['elfSha256'] == export['elfSha256']
    assert sha(roles['application']) == receipt['binarySha256']
    assert sha(roles['merged']) == export['fullflashSha256']

    provenance = manifest['provenance']
    assert provenance['buildStatus'] == 'succeeded'
    assert provenance['noduInputDigest'] == receipt['inputDigest']
    # Resolve only files fixed by this fixture, never paths selected by a ZIP.
    if layout == 'offline':
        project = evidence.parent / 'projects with spaces' / ('offline_' + chip)
    else:
        prefix = {'package': 'nodu_sim_', 'service': 'service_'}[layout]
        project = evidence / (prefix + chip)
        assert provenance['inputSnapshotId'] == case['snapshot']['id']
        assert provenance['noduArtifactDigest'] == receipt['bundle']
        assert provenance['dependencyDigest'] == case['snapshot']['dependencyDigest']
    sources = {'source/' + name: (project / name).read_bytes() for name in (
        '.gitignore', 'nodu.json', project.name + '.ino', 'sketch.yaml')}
    assert sorted(sources) == sorted(provenance['sourceFiles'])
    assert {name: files[name] for name, item in records.items() if item['role'] == 'source'} == sources
    assert tree(sources) == provenance['sourceDigest']
    assert files[manifest['dependencies']['lockPath']] == roles['dependency-lock']
    packages = json.loads(roles['dependency-lock'])['packages']
    assert all(p['name'] != 'forged' for p in packages)
    assert digest(packages) == provenance['dependencyDigest'] == receipt['dependencyDigest']
    assert len([p for p in packages if p['provider'] == 'library']) == 11
    tools = {p['name'] for p in packages if p['provider'] == 'tool'}
    for target, compiler in [('esp32c3', 'esp-rv32'), ('esp32s3', 'esp-x32')]:
        assert (compiler in tools) == (target + '-libs' in tools) == (target == chip or both)

    # Reconstruct the whole flash, including erased gaps, from the four inputs.
    flash = bytearray([255]) * size
    end = 0
    segments = manifest['flashSegments']
    assert [records[s['path']]['role'] for s in segments] == ['bootloader', 'partition-table', 'ota-data', 'application']
    for segment in segments:
        start, blob = segment['offset'], files[segment['path']]
        assert end <= start and start + len(blob) <= size and blob
        end = start + len(blob)
        flash[start:end] = blob
    assert flash == roles['merged']
    return {'chip': chip, 'files': len(files), 'dependencies': len(packages), 'flashBytes': size}


if __name__ == '__main__':
    if not __debug__ or len(sys.argv) not in (2, 3):
        raise SystemExit('Use python3 -I verify-arduino-simulation.py <evidence directory> [package|service] without -O')
    folder = Path(sys.argv[1]).resolve()
    report = json.loads((folder / 'result.json').read_bytes())
    if len(sys.argv) == 2:
        cases = report['cases']
        assert sorted(c['chip'] for c in cases) == ['esp32c3', 'esp32s3']
        checks = [verify(folder, case, i == 1) for i, case in enumerate(cases)]
    else:
        mode = sys.argv[2]
        assert mode in ('package', 'service') and report['consumerMode'] == 'nodu-only'
        cases = report['builds']
        assert [c['chip'] for c in cases] == ['esp32c3', 'esp32s3']
        checks = []
        for case in cases:
            built = case['compile']
            assert built['buildToken'] == built['receipt']['buildId']
            assert built['receipt']['inputDigest'] == case['snapshot']['inputDigest']
            # Both targets have been pre-installed in these two external CLI fixtures.
            record = dict(case, ok=built['ok'], buildFqbn=built['receipt']['configuration'],
                          simulation=case['export'])
            checks.append(verify(folder, record, True, mode))
    print(json.dumps(checks))
