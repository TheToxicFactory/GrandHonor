#!/usr/bin/env python3
"""Prepare a hash-verified model and synthetic input for API/architecture testing only.

No download, compression-quality evaluation, quantization or device benchmark.
Uses OpenVINO's native ONNX frontend; the Python ONNX package is not required here.
"""
import argparse
import json
from pathlib import Path

from probe_openvino import sha256


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--model', type=Path, required=True)
    parser.add_argument('--expected-sha256', required=True)
    parser.add_argument('--output-directory', type=Path, required=True)
    args = parser.parse_args()
    if args.model.suffix.lower() != '.onnx':
        parser.error('expected an explicitly verified local ONNX model')
    actual = sha256(args.model)
    if actual != args.expected_sha256.lower():
        parser.error('model hash differs from the explicitly pinned digest')
    if args.output_directory.exists():
        parser.error('use a new output directory; previous evidence is not overwritten')
    import numpy as np
    import openvino as ov
    model = ov.Core().read_model(str(args.model.resolve()))
    if len(model.inputs) != 1:
        parser.error('smoke fixture is only for a single RGB image input')
    data_type = model.input(0).element_type.to_dtype()
    if data_type not in (np.dtype('float16'), np.dtype('float32')):
        parser.error('fixture requires a floating-point RGB[0,1] model')
    args.output_directory.mkdir(parents=True)
    x, y = np.meshgrid(np.linspace(0, 1, 64, dtype=np.float32), np.linspace(0, 1, 64, dtype=np.float32))
    checker = ((np.indices((64, 64)).sum(axis=0) // 8) % 2).astype(np.float32)
    data = np.stack([x, y, checker], axis=0)[None].astype(data_type)
    input_path = args.output_directory / 'diagnostic-rgb-64.npy'
    np.save(input_path, data, allow_pickle=False)
    ir_path = args.output_directory / 'model.xml'
    ov.save_model(model, str(ir_path), compress_to_fp16=False)
    record = {
        'schema':1, 'scope':'API/architecture smoke only; not a compression-quality fixture',
        'source_model':str(args.model.resolve()), 'source_sha256':actual,
        'openvino_build':ov.get_version(), 'conversion':'native read_model; save_model(compress_to_fp16=False)',
        'original_input_shape':str(model.input(0).partial_shape),
        'operators':sorted({node.get_type_name() for node in model.get_ordered_ops()}),
        'input':{'shape':list(data.shape), 'layout':'NCHW', 'dtype':str(data.dtype), 'range':[0,1],
                 'source':'deterministic synthetic RGB gradient/checkerboard, no codec degradation'},
        'files':[{'name':path.name, 'bytes':path.stat().st_size, 'sha256':sha256(path)}
                 for path in [input_path, ir_path, ir_path.with_suffix('.bin')]],
        'restoration_quality_verified':False, 'browser_fps':None,
    }
    (args.output_directory / 'preparation.json').write_text(json.dumps(record, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({'status':'prepared', 'directory':str(args.output_directory)}))


if __name__ == '__main__':
    main()
