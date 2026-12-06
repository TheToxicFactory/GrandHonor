#!/usr/bin/env python3
"""Build a target-filtered dependency inventory and copy the crates' available licence texts.

Cargo metadata must be produced with --locked --filter-platform. Runtime means a
normal dependency in that resolved graph, not proof that LTO kept code in an EXE.
Build dependencies and proc macros are labelled separately; dev and unshipped
workspace roots are excluded. Missing texts are an explicit review result.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import tomllib

ROOTS = {'grandhonor', 'grandhonor-panel'}
VENDORED = Path(__file__).resolve().parent / 'upstream-licenses'


def closure(metadata):
    packages = {p['id']: p for p in metadata['packages']}
    nodes = {n['id']: n for n in metadata['resolve']['nodes']}
    roots = [p['id'] for p in metadata['packages'] if p['source'] is None and p['name'] in ROOTS]
    if len(roots) != len(ROOTS):
        raise ValueError('Metadata does not contain both shipped application roots')
    seen = set()
    todo = [(root, 'runtime') for root in roots]
    while todo:
        package_id, usage = todo.pop()
        package = packages[package_id]
        if any('proc-macro' in target['kind'] for target in package['targets']):
            usage = 'build'
        if (package_id, usage) in seen:
            continue
        seen.add((package_id, usage))
        for dependency in nodes[package_id]['deps']:
            for kind in dependency['dep_kinds']:
                if kind['kind'] == 'dev':
                    continue
                todo.append((dependency['pkg'], 'build' if kind['kind'] == 'build' else usage))
    return packages, nodes, roots, seen


def license_sources(package):
    folder = Path(package['manifest_path']).parent.resolve()
    candidates = []
    explicit = package.get('license_file')
    if explicit:
        path = Path(explicit)
        candidates.append(path if path.is_absolute() else folder / path)
    for path in folder.iterdir():
        name = path.name.upper()
        if path.is_file() and name.startswith(('LICENSE', 'LICENCE', 'COPYING', 'NOTICE', 'COPYRIGHT')):
            candidates.append(path)
        elif path.is_dir() and name in {'LICENSE', 'LICENSES', 'LICENCES'}:
            candidates.extend(p for p in path.rglob('*') if p.is_file())
    result = []
    for path in sorted(set(candidates)):
        resolved = path.resolve()
        if path.is_symlink() or not resolved.is_relative_to(folder) or not path.is_file():
            continue
        if path.stat().st_size > 1024 * 1024:
            raise ValueError(f'Unexpectedly large licence text in {package["name"]}')
        result.append((path, resolved.relative_to(folder)))
    return result


def generate(metadata, output, target, version, commit, strict):
    packages, nodes, roots, seen = closure(metadata)
    selected = {package_id for package_id, _ in seen}
    refs = {pid: f'{packages[pid]["name"]}@{packages[pid]["version"]}:' + hashlib.sha256((packages[pid]['source'] or 'workspace').encode()).hexdigest()[:10] for pid in selected}
    components, inventory, notices, missing_runtime, notice_exceptions = [], [], [], [], []
    vendored = json.loads((VENDORED / 'manifest.json').read_text(encoding='utf-8'))['packages']
    lock = tomllib.loads((Path(metadata['workspace_root']) / 'Cargo.lock').read_text(encoding='utf-8'))
    checksums = {(p['name'], p['version'], p.get('source')): p.get('checksum') for p in lock['package']}
    for pid in sorted(selected, key=lambda p: (packages[p]['name'], packages[p]['version'])):
        p = packages[pid]
        if (p['name'], p['version'], p['source']) not in checksums:
            raise ValueError(f'Metadata does not match Cargo.lock: {p["name"]} {p["version"]}')
        usage = sorted(kind for package_id, kind in seen if package_id == pid)
        component = {
            'type': 'application' if pid in roots else 'library', 'bom-ref': refs[pid],
            'name': p['name'], 'version': p['version'],
            'purl': f'pkg:cargo/{p["name"]}@{p["version"]}',
            'scope': 'required' if 'runtime' in usage else 'excluded',
            'properties': [{'name': 'grandhonor:usage', 'value': ','.join(usage)},
                           {'name': 'grandhonor:source', 'value': p['source'] or 'workspace'}],
        }
        if p.get('license'):
            component['licenses'] = [{'expression': p['license'].replace('MIT/Apache-2.0', 'MIT OR Apache-2.0')}]
        if p.get('repository'):
            component['externalReferences'] = [{'type': 'vcs', 'url': p['repository']}]
        components.append(component)
        texts = []
        if p['source'] is not None:
            for source, relative in license_sources(p):
                destination = Path('LICENSES') / f'{p["name"]}-{p["version"]}' / relative
                (output / destination).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source, output / destination)
                texts.append({'path': destination.as_posix(), 'sha256': hashlib.sha256(source.read_bytes()).hexdigest()})
            if not texts:
                fallback = next((v for v in vendored if v['package'] == p['name'] and v['version'] == p['version']), None)
                if fallback:
                    checksum = checksums[(p['name'], p['version'], p['source'])]
                    if checksum != fallback['crate_checksum']:
                        raise ValueError(f'Licence fallback does not match the published crate checksum: {p["name"]}')
                    folder = Path('LICENSES') / f'{p["name"]}-{p["version"]}'
                    (output / folder).mkdir(parents=True, exist_ok=True)
                    for entry in fallback['files']:
                        source = VENDORED / entry['path']
                        if hashlib.sha256(source.read_bytes()).hexdigest() != entry['sha256']:
                            raise ValueError(f'Pinned upstream licence text changed: {source}')
                        destination = folder / source.name
                        shutil.copyfile(source, output / destination)
                        texts.append({'path': destination.as_posix(), 'sha256': entry['sha256'],
                                      'source': entry['source'], 'origin': entry.get('origin', 'pinned upstream source commit')})
                    (output / folder / 'PROVENANCE.json').write_text(json.dumps(fallback, indent=2) + '\n', encoding='utf-8')
                    if fallback.get('upstream_notice_missing'):
                        # Do not invent a copyright holder/year. Keep the actual upstream
                        # licence declaration and author metadata next to the standard text.
                        shutil.copyfile(p['manifest_path'], output / folder / 'UPSTREAM-Cargo.toml')
                        notice_exceptions.append({k: fallback[k] for k in ['package', 'version', 'crate_checksum', 'selected_license', 'review']})
            if not texts and 'runtime' in usage:
                missing_runtime.append(f'{p["name"]} {p["version"]}')
            notices.append(f'{p["name"]} {p["version"]} — {p.get("license") or "licence needs review"} — {p.get("repository") or "https://crates.io/crates/" + p["name"]} — {", ".join(usage)}')
        inventory.append({'name': p['name'], 'version': p['version'], 'usage': usage,
                          'license': p.get('license'), 'texts': texts,
                          'workspace_license': 'LICENSE.txt' if p['source'] is None else None})
    sbom = {
        'bomFormat': 'CycloneDX', 'specVersion': '1.6', 'version': 1,
        'metadata': {'component': {'type': 'application', 'name': 'GrandHonor', 'version': version},
                     'properties': [{'name': 'grandhonor:target', 'value': target},
                                    {'name': 'grandhonor:commit', 'value': commit},
                                    {'name': 'grandhonor:interpretation', 'value': 'Resolved normal/build dependency closure; not binary reachability'}]},
        'components': components,
        'dependencies': [{'ref': refs[pid], 'dependsOn': sorted({refs[d['pkg']] for d in nodes[pid]['deps'] if d['pkg'] in selected and any(k['kind'] != 'dev' for k in d['dep_kinds'])})} for pid in sorted(selected, key=lambda p: refs[p])],
    }
    output.mkdir(parents=True, exist_ok=True)
    (output / 'SBOM.cdx.json').write_text(json.dumps(sbom, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')
    (output / 'LICENSES.json').write_text(json.dumps({'packages': inventory, 'missing_runtime_license_texts': missing_runtime,
        'upstream_notice_exceptions': notice_exceptions}, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')
    intro = 'GrandHonor Windows dependency inventory. Runtime/build classifications describe the resolved target graph, not code retained by the linker.\nAvailable upstream licence/copyright texts are in LICENSES/. Workspace code uses LICENSE.txt.\n\n'
    if notice_exceptions:
        intro += 'Upstream notice exceptions: ' + ', '.join(f'{r["package"]} {r["version"]}' for r in notice_exceptions) + '. These crates omit a notice file; their declared licence, actual author metadata and canonical licence text are preserved. See LICENSES.json and per-package PROVENANCE.json. This inventory is not a legal compliance opinion.\n\n'
    (output / 'THIRD-PARTY-NOTICES.txt').write_text(intro + '\n'.join(notices) + '\n', encoding='utf-8')
    print(f'Inventory: {len(components)} components; {len(missing_runtime)} runtime packages need licence-text review.')
    if missing_runtime:
        print('Missing texts: ' + ', '.join(missing_runtime))
        if strict:
            raise SystemExit('Release licence-text review is incomplete; see LICENSES.json')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--metadata', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--target', required=True)
    parser.add_argument('--version', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--strict-licenses', action='store_true')
    args = parser.parse_args()
    generate(json.loads(args.metadata.read_text(encoding='utf-8-sig')), args.output, args.target, args.version, args.commit, args.strict_licenses)


if __name__ == '__main__':
    main()
