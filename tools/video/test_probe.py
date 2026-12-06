import json
import math
from pathlib import Path
import tempfile
import unittest

import probe_openvino as probe


class ProbeContracts(unittest.TestCase):
    def test_device_identity_does_not_accept_cpu_or_automatic_fallback(self):
        self.assertTrue(probe.execution_matches('GPU', ['GPU.0']))
        self.assertTrue(probe.execution_matches('NPU', ['NPU']))
        for actual in [[], ['CPU'], ['NPU', 'CPU'], ['AUTO:NPU'], ['NPU_fake']]:
            self.assertFalse(probe.execution_matches('NPU', actual))
        self.assertFalse(probe.execution_matches('GPU.1', ['GPU.0']))

    def test_summary_retains_model_only_scope_and_real_time_denominator(self):
        result = probe.latency_summary([10., 20., 30.])
        self.assertEqual(result['mean_ms'], 20.)
        self.assertEqual(result['sequential_model_calls_per_second'], 50.)
        self.assertEqual(result['p50_ms'], 20.)
        self.assertAlmostEqual(result['p95_ms'], 29.)
        self.assertIsNone(result['browser_fps'])
        self.assertIsNone(result['power_watts'])
        self.assertFalse(result['restoration_quality_verified'])

    def test_invalid_times_cannot_produce_a_benchmark(self):
        for samples in [[], [0.], [-1.], [math.inf], [math.nan]]:
            with self.assertRaises(ValueError):
                probe.latency_summary(samples)

    def test_ir_provenance_hashes_xml_and_weights_independently(self):
        with tempfile.TemporaryDirectory() as directory:
            model = Path(directory) / 'diagnostic.xml'
            model.write_bytes(b'<net/>')
            weights = model.with_suffix('.bin')
            weights.write_bytes(bytes(range(16)))
            first = probe.model_files(model)
            self.assertEqual({entry['file'] for entry in first}, {'diagnostic.xml', 'diagnostic.bin'})
            weights.write_bytes(b'changed')
            second = probe.model_files(model)
            first_map = {entry['file']:entry['sha256'] for entry in first}
            second_map = {entry['file']:entry['sha256'] for entry in second}
            self.assertEqual(first_map['diagnostic.xml'], second_map['diagnostic.xml'])
            self.assertNotEqual(first_map['diagnostic.bin'], second_map['diagnostic.bin'])

    def test_pickle_checkpoints_and_missing_ir_weights_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            model = Path(directory) / 'model.pth'
            model.write_bytes(b'not executed')
            with self.assertRaises(ValueError):
                probe.model_files(model)
            model = model.with_suffix('.xml')
            model.write_text('<net/>')
            with self.assertRaises(FileNotFoundError):
                probe.model_files(model)

    def test_failure_is_a_machine_readable_nonzero_result(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / 'result.json'
            code = probe.main(['--model', str(root/'absent.xml'), '--input', str(root/'absent.npy'),
                '--device', 'NPU', '--output', str(output)])
            result = json.loads(output.read_text())
            self.assertEqual(code, 1)
            self.assertEqual(result['status'], 'failed')
            self.assertEqual(result['stage'], 'provenance')
            self.assertNotIn('latency', result)


if __name__ == '__main__':
    unittest.main()
