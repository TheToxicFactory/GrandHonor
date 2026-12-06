#!/usr/bin/env python3
"""Verify the final payload/ZIP/audit, then write immutable release provenance and hashes."""
import argparse
from datetime import date, datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tomllib
import zipfile


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def finalize(root, dist):
    payload = dist / 'GrandHonor'
    manifest_path = payload / 'payload-manifest.json'
    manifest = json.loads(manifest_path.read_text(encoding='utf-8-sig'))
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
    version = tomllib.loads((root / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['package']['version']
    if manifest['commit'] != commit or manifest['version'] != version or manifest['target'] != 'x86_64-pc-windows-msvc':
        raise ValueError('Payload source, version or target differs from the checked-out release')
    if manifest.get('dirty', True):
        raise ValueError('Commit source changes before finalising a publishable release')
    if not {'GrandHonor.exe', 'GrandHonor.Panel.exe', 'SBOM.cdx.json'} <= manifest['files'].keys():
        raise ValueError('Payload manifest does not include every required release component')
    for name, expected in manifest['files'].items():
        path = (payload / name).resolve()
        if not path.is_relative_to(payload.resolve()) or sha(path) != expected.lower():
            raise ValueError(f'Payload integrity failure: {name}')
    for name in ['GrandHonor.exe', 'GrandHonor.Panel.exe']:
        data = (payload / name).read_bytes()
        pe = struct.unpack_from('<I', data, 0x3c)[0]
        if data[:2] != b'MZ' or data[pe:pe+4] != b'PE\0\0' or struct.unpack_from('<H', data, pe+4)[0] != 0x8664:
            raise ValueError(f'Payload is not x64 PE: {name}')
    archive_path = dist / 'GrandHonor-win-x64.zip'
    expected_names = set(manifest['files']) | {'payload-manifest.json'}
    with zipfile.ZipFile(archive_path) as archive:
        entries = {item.filename.replace('\\', '/'): item for item in archive.infolist() if not item.is_dir()}
        if set(entries) != expected_names or len(entries) != len([i for i in archive.infolist() if not i.is_dir()]):
            raise ValueError('ZIP contains missing, extra or duplicate payload files')
        for name, item in entries.items():
            expected = sha(manifest_path) if name == 'payload-manifest.json' else manifest['files'][name].lower()
            if hashlib.sha256(archive.read(item)).hexdigest() != expected:
                raise ValueError(f'ZIP and Setup payload differ: {name}')
    audit_source = root / 'obj/release/audit/dependency-audit.json'
    audit = json.loads(audit_source.read_text(encoding='utf-8'))
    if not audit['policy_passed'] or audit['lock_sha256'] != sha(root / 'Cargo.lock'):
        raise ValueError('Dependency audit is missing, failed or belongs to a different lockfile')
    if audit.get('source_commit') != commit or audit.get('policy_sha256') != sha(root / 'tools/release/dependency-policy.json'):
        raise ValueError('Dependency audit belongs to a different source commit or policy')
    now = datetime.now(timezone.utc)
    checked_at = datetime.fromisoformat(audit['checked_at_utc'])
    if checked_at.tzinfo is None or not timedelta(0) <= now - checked_at <= timedelta(hours=24):
        raise ValueError('Dependency audit is not fresh; run audit.py again before finalizing')
    if any(date.fromisoformat(entry['expires']) < now.date() for entry in audit['accepted_informational_warnings']):
        raise ValueError('A dependency audit exception expired before finalization')
    shutil.copyfile(audit_source, dist / 'dependency-audit.json')
    shutil.copyfile(payload / 'SBOM.cdx.json', dist / 'GrandHonor-sbom.cdx.json')
    names = ['GrandHonor-Setup-x64.exe', 'GrandHonor-win-x64.zip', 'GrandHonor-sbom.cdx.json', 'dependency-audit.json']
    provenance = {
        'schema': 1, 'source_commit': manifest['commit'], 'version': manifest['version'],
        'target': manifest['target'], 'signing': manifest['signing'],
        'rust_toolchain': (root / 'rust-toolchain.toml').read_text(encoding='utf-8'),
        'cargo_lock_sha256': sha(root / 'Cargo.lock'), 'payload_manifest_sha256': sha(manifest_path),
        'artifacts': {name: {'sha256': sha(dist / name), 'size': (dist / name).stat().st_size} for name in names},
        'validation_scope': 'Build/automated test evidence is separate from Windows 11 and physical HONOR acceptance.',
    }
    (dist / 'release-provenance.json').write_text(json.dumps(provenance, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')
    names.append('release-provenance.json')
    (dist / 'SHA256SUMS.txt').write_text(''.join(f'{sha(dist / name)}  {name}\n' for name in names), encoding='utf-8')
    print(f'Finalised {manifest["version"]}, {manifest["target"]}, signing={manifest["signing"]}; {len(names)} hashed release files.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, required=True)
    parser.add_argument('--dist', type=Path, required=True)
    args = parser.parse_args()
    finalize(args.root.resolve(), args.dist.resolve())
