#!/usr/bin/env python3
"""Run pinned cargo-audit and apply exact, expiring informational-warning exceptions.

Vulnerabilities and yanked versions cannot be waived here. This checks the entire
lockfile and does not claim that every reported package is present in a Windows EXE.
"""
import argparse
from datetime import date, datetime, timezone
import hashlib
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def evaluate(report, policy, today):
    vulnerabilities = report['vulnerabilities']
    blocked = []
    accepted = []
    if vulnerabilities['found'] or vulnerabilities['count'] or vulnerabilities['list']:
        blocked.append({'kind': 'vulnerabilities', 'count': vulnerabilities['count']})
    for kind, rows in report['warnings'].items():
        for warning in rows:
            package = warning['package']
            advisory = warning.get('advisory') or {}
            match = next((entry for entry in policy['informational_exceptions']
                          if kind == 'unmaintained' and entry['advisory'] == advisory.get('id')
                          and entry['package'] == package['name'] and entry['version'] == package['version']
                          and date.fromisoformat(entry['expires']) >= today), None)
            if match:
                accepted.append(match)
            else:
                blocked.append({'kind': kind, 'advisory': advisory.get('id'), 'package': package['name'], 'version': package['version']})
    return blocked, accepted


def run(output):
    policy_path = HERE / 'dependency-policy.json'
    policy = json.loads(policy_path.read_text(encoding='utf-8'))
    version = subprocess.run(['cargo', 'audit', '--version'], cwd=ROOT, text=True, capture_output=True)
    expected = policy['cargo_audit_version']
    if version.returncode or expected not in version.stdout.split():
        raise RuntimeError(f'Install the pinned auditor: cargo install cargo-audit --version {expected} --locked')
    result = subprocess.run(['cargo', 'audit', '--json', '--file', str(ROOT / 'Cargo.lock')], cwd=ROOT, text=True, capture_output=True)
    if result.returncode not in (0, 1):
        raise RuntimeError('cargo-audit failed: ' + result.stderr.strip())
    report = json.loads(result.stdout)
    if not report.get('database', {}).get('last-commit'):
        raise RuntimeError('cargo-audit did not identify its advisory database revision')
    checked_at = datetime.now(timezone.utc)
    today = checked_at.date()
    blocked, accepted = evaluate(report, policy, today)
    if result.returncode and not blocked:
        raise RuntimeError('cargo-audit failed without a classified advisory; refusing an ambiguous pass')
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    summary = {
        'schema': 1, 'checked_date_utc': today.isoformat(), 'checked_at_utc': checked_at.isoformat(), 'source_commit': commit,
        'cargo_audit_version': expected, 'database': report['database'],
        'lock_sha256': hashlib.sha256((ROOT / 'Cargo.lock').read_bytes()).hexdigest(),
        'policy_sha256': hashlib.sha256(policy_path.read_bytes()).hexdigest(),
        'policy_passed': not blocked, 'vulnerability_count': report['vulnerabilities']['count'],
        'accepted_informational_warnings': accepted, 'blocked_findings': blocked,
        'scope': 'Entire Cargo.lock; an informational warning is not a vulnerability or runtime-reachability finding.',
    }
    output.mkdir(parents=True, exist_ok=True)
    (output / 'cargo-audit.json').write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    (output / 'dependency-audit.json').write_text(json.dumps(summary, indent=2) + '\n', encoding='utf-8')
    print(f'cargo-audit {expected}: {summary["vulnerability_count"]} vulnerabilities, {len(accepted)} reviewed informational warnings, {len(blocked)} blocking findings.')
    if blocked:
        print(json.dumps(blocked, indent=2), file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, default=ROOT / 'obj/release/audit')
    args = parser.parse_args()
    try:
        raise SystemExit(run(args.output))
    except (OSError, ValueError, KeyError, RuntimeError) as error:
        raise SystemExit(str(error))
