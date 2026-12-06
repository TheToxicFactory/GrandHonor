"""Regression tests for the release gates; no installer, network or hardware calls."""
from datetime import date, datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest import mock
import zipfile

import audit
import finalize
import inventory


class AuditPolicyTests(unittest.TestCase):
    def setUp(self):
        self.policy = {'informational_exceptions': [{'advisory': 'RUSTSEC-test', 'package': 'example', 'version': '1.0.0', 'expires': '2027-01-05'}]}
        self.report = {'vulnerabilities': {'found': False, 'count': 0, 'list': []}, 'warnings': {'unmaintained': [
            {'package': {'name': 'example', 'version': '1.0.0'}, 'advisory': {'id': 'RUSTSEC-test'}}]}}

    def test_only_exact_current_informational_exception_is_accepted(self):
        blocked, accepted = audit.evaluate(self.report, self.policy, date(2026, 12, 6))
        self.assertFalse(blocked)
        self.assertEqual(len(accepted), 1)
        self.assertTrue(audit.evaluate(self.report, self.policy, date(2027, 1, 6))[0])
        self.report['warnings']['unmaintained'][0]['package']['version'] = '1.0.1'
        self.assertTrue(audit.evaluate(self.report, self.policy, date(2026, 12, 6))[0])

    def test_vulnerabilities_and_yanked_packages_are_never_waived(self):
        self.report['vulnerabilities'] = {'found': True, 'count': 1, 'list': [{}]}
        self.assertTrue(audit.evaluate(self.report, self.policy, date(2026, 12, 6))[0])
        self.report['warnings']['yanked'] = [{'advisory': None, 'package': {'name': 'example', 'version': '1.0.0'}}]
        self.assertEqual(len(audit.evaluate(self.report, self.policy, date(2026, 12, 6))[0]), 2)


class InventoryTests(unittest.TestCase):
    def test_build_proc_macro_dev_and_unshipped_roots_are_distinct(self):
        packages = [{'id': name, 'name': name, 'source': None if name.startswith('grandhonor') else 'registry',
                     'targets': [{'kind': ['proc-macro' if name == 'macro' else 'lib']}]} for name in
                    ['grandhonor', 'grandhonor-panel', 'grandhonor-video', 'runtime', 'build', 'macro', 'macro-dep', 'dev', 'video-only']]
        def dep(name, kind=None):
            return {'pkg': name, 'dep_kinds': [{'kind': kind}]}
        graph = {'grandhonor': [dep('runtime'), dep('build', 'build'), dep('dev', 'dev')],
                 'grandhonor-panel': [dep('macro')], 'macro': [dep('macro-dep')],
                 'grandhonor-video': [dep('video-only')]}
        metadata = {'packages': packages, 'resolve': {'nodes': [{'id': p['id'], 'deps': graph.get(p['id'], [])} for p in packages]}}
        _, _, _, seen = inventory.closure(metadata)
        self.assertIn(('runtime', 'runtime'), seen)
        self.assertIn(('build', 'build'), seen)
        self.assertIn(('macro-dep', 'build'), seen)
        self.assertNotIn(('macro', 'runtime'), seen)
        self.assertFalse(any(name in ['dev', 'grandhonor-video', 'video-only'] for name, _ in seen))


class FinalizationTests(unittest.TestCase):
    def test_payload_zip_and_audit_must_all_match_before_publication(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            dist = root / 'dist'
            payload = dist / 'GrandHonor'
            payload.mkdir(parents=True)
            (root / 'Cargo.toml').write_text('[workspace.package]\nversion = "1.2.3"\n')
            (root / 'Cargo.lock').write_text('test lock')
            policy_path = root / 'tools/release/dependency-policy.json'
            policy_path.parent.mkdir(parents=True)
            policy_path.write_text('{}')
            (root / 'rust-toolchain.toml').write_text('[toolchain]\nchannel="1.100.0"\n')
            # Minimal non-executable PE header, used only to exercise architecture parsing.
            pe = bytearray(256)
            pe[:2] = b'MZ'; struct.pack_into('<I', pe, 0x3c, 128); pe[128:132] = b'PE\0\0'; struct.pack_into('<H', pe, 132, 0x8664)
            for name in ['GrandHonor.exe', 'GrandHonor.Panel.exe']:
                (payload / name).write_bytes(pe)
            (payload / 'SBOM.cdx.json').write_text('{}')
            (dist / 'GrandHonor-Setup-x64.exe').write_bytes(b'installer fixture; never executed')
            manifest = {'dirty': False, 'commit': 'abc', 'version': '1.2.3', 'target': 'x86_64-pc-windows-msvc', 'signing': 'unsigned',
                        'files': {p.name: finalize.sha(p) for p in payload.iterdir()}}
            (payload / 'payload-manifest.json').write_text(json.dumps(manifest))
            audit_dir = root / 'obj/release/audit'
            audit_dir.mkdir(parents=True)
            audit_result = {'policy_passed': True, 'lock_sha256': finalize.sha(root / 'Cargo.lock'),
                            'source_commit': 'abc', 'policy_sha256': finalize.sha(policy_path),
                            'checked_at_utc': datetime.now(timezone.utc).isoformat(), 'accepted_informational_warnings': []}
            audit_path = audit_dir / 'dependency-audit.json'
            audit_path.write_text(json.dumps(audit_result))
            def write_zip(tamper=False):
                with zipfile.ZipFile(dist / 'GrandHonor-win-x64.zip', 'w') as archive:
                    for p in payload.iterdir():
                        archive.writestr(p.name, b'changed' if tamper and p.name == 'GrandHonor.Panel.exe' else p.read_bytes())
            with mock.patch('finalize.subprocess.check_output', return_value='abc\n'):
                write_zip()
                finalize.finalize(root, dist)
                self.assertTrue((dist / 'release-provenance.json').is_file())
                write_zip(tamper=True)
                with self.assertRaisesRegex(ValueError, 'ZIP and Setup payload differ'):
                    finalize.finalize(root, dist)
                write_zip()
                audit_result['checked_at_utc'] = (datetime.now(timezone.utc) - timedelta(days=2)).isoformat()
                audit_path.write_text(json.dumps(audit_result))
                with self.assertRaisesRegex(ValueError, 'not fresh'):
                    finalize.finalize(root, dist)
                audit_result['checked_at_utc'] = datetime.now(timezone.utc).isoformat()
                audit_path.write_text(json.dumps(audit_result))
                policy_path.write_text('{"changed":true}')
                with self.assertRaisesRegex(ValueError, 'different source commit or policy'):
                    finalize.finalize(root, dist)
                policy_path.write_text('{}')
                (root / 'Cargo.lock').write_text('different lock')
                with self.assertRaisesRegex(ValueError, 'different lockfile'):
                    finalize.finalize(root, dist)


if __name__ == '__main__':
    unittest.main()
