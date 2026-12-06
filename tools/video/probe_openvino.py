#!/usr/bin/env python3
"""Opt-in single-image graph probe; does not download models or enable a product feature.

Input must be an explicitly prepared NCHW/NHWC .npy tensor, batch=1. The caller owns
normalization/color conversion. CPU-reference agreement checks backend execution,
not whether the model actually removes video compression artifacts.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.metadata
import json
import math
import platform
import re
import statistics
import sys
import time
from datetime import datetime, timezone
from pathlib import Path


class Blocked(RuntimeError):
    pass


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def model_files(model: Path) -> list[dict]:
    """Hash the actual model bundle; reject escaping ONNX external-data references."""
    model = model.resolve(strict=True)
    paths = {model}
    if model.suffix.lower() == ".xml":
        paths.add(model.with_suffix(".bin").resolve(strict=True))
    elif model.suffix.lower() == ".onnx":
        try:
            import onnx
        except ImportError as error:
            raise Blocked("onnx is required to inspect and hash external model data") from error
        graph = onnx.load(str(model), load_external_data=False)
        # Include nested graphs, functions, sparse tensors and training graphs too.
        def tensors(message):
            if isinstance(message, onnx.TensorProto):
                yield message
                return
            for descriptor, value in message.ListFields():
                if descriptor.message_type is None:
                    continue
                if descriptor.is_repeated:
                    for child in value:
                        yield from tensors(child)
                else:
                    yield from tensors(value)
        for tensor in tensors(graph):
            location = next((entry.value for entry in tensor.external_data if entry.key == "location"), None)
            if location:
                data = (model.parent / location).resolve(strict=True)
                if not data.is_relative_to(model.parent):
                    raise ValueError("ONNX external data must remain inside the model directory")
                paths.add(data)
    else:
        raise ValueError("only ONNX or OpenVINO XML+BIN models are accepted; never pickle checkpoints")
    return [{"file":str(path.relative_to(model.parent)), "bytes":path.stat().st_size, "sha256":sha256(path)}
            for path in sorted(paths)]


def execution_matches(requested: str, actual: list[str]) -> bool:
    # GPU may report GPU.0, but CPU/AUTO/HETERO fallbacks must not be called NPU/GPU.
    return bool(actual) and all(device == requested or
        ("." not in requested and device.startswith(requested + ".")) for device in actual)


def latency_summary(samples_ms: list[float]) -> dict:
    if not samples_ms or any(not math.isfinite(value) or value <= 0 for value in samples_ms):
        raise ValueError("latency samples must be positive finite milliseconds")
    samples = sorted(samples_ms)
    def percentile(p):
        index = (len(samples) - 1) * p
        lower = math.floor(index)
        upper = math.ceil(index)
        return samples[lower] + (samples[upper] - samples[lower]) * (index - lower)
    mean = statistics.mean(samples)
    return {"samples":len(samples), "mean_ms":mean, "p50_ms":percentile(.5), "p95_ms":percentile(.95),
            "p99_ms":percentile(.99), "max_ms":max(samples), "sequential_model_calls_per_second":1000 / mean,
            "scope":"synchronous inference + host tensor input/output copy, one tensor repeated",
            "browser_fps":None, "restoration_quality_verified":False, "power_watts":None, "zero_copy":False}


def json_property(value):
    if isinstance(value, (str, int, float, bool)) or value is None:
        return value
    if isinstance(value, (list, tuple)):
        return [json_property(item) for item in value]
    if isinstance(value, dict):
        return {str(key):json_property(item) for key, item in value.items()}
    return str(value)


def run(args, report):
    report["stage"] = "provenance"
    report["model"] = {"path":str(args.model.resolve()), "files":model_files(args.model)}
    report["input"] = {"path":str(args.input.resolve()), "sha256":sha256(args.input), "layout":args.layout}
    try:
        import numpy as np
        import openvino as ov
    except ImportError as error:
        raise Blocked("install OpenVINO and NumPy explicitly in a separate probe environment") from error
    report["packages"] = {}
    for package in ["openvino", "numpy", "onnx"]:
        try:
            report["packages"][package] = importlib.metadata.version(package)
        except importlib.metadata.PackageNotFoundError:
            report["packages"][package] = None
    report["openvino_build"] = ov.get_version()
    report["stage"] = "input_validation"
    data = np.load(args.input, allow_pickle=False)
    if not isinstance(data, np.ndarray) or data.ndim != 4 or data.shape[0] != 1:
        raise ValueError("input must be one 4D .npy image tensor with batch=1")
    channel_axis = 1 if args.layout == "NCHW" else 3
    if data.shape[channel_axis] not in (1, 3) or data.size > 32_000_000 or data.size == 0:
        raise ValueError("expected 1/3 channels and at most 32 million input elements")
    if data.dtype not in (np.dtype("float32"), np.dtype("float16"), np.dtype("uint8")) or not np.isfinite(data).all():
        raise ValueError("input must contain finite float32/float16/uint8 values")
    report["input"].update(shape=list(data.shape), dtype=str(data.dtype), minimum=float(data.min()), maximum=float(data.max()),
        normalization="provided by caller; no implicit image conversion")
    core = ov.Core()
    report["available_devices"] = list(core.available_devices)
    report["stage"] = "device_selection"
    if not any(device == args.device or device.startswith(args.device + ".") for device in core.available_devices):
        raise Blocked(f"explicit device {args.device} is not available; no AUTO/CPU fallback")
    properties = {}
    for key in ["FULL_DEVICE_NAME", "SUPPORTED_PROPERTIES", "OPTIMIZATION_CAPABILITIES", "DEVICE_ARCHITECTURE", "DRIVER_VERSION"]:
        try:
            properties[key] = json_property(core.get_property(args.device, key))
        except RuntimeError as error:
            properties[key] = {"unavailable":str(error).splitlines()[0]}
    report["device_properties"] = properties
    report["stage"] = "read_model"
    model = core.read_model(str(args.model.resolve()))
    if len(model.inputs) != 1:
        raise ValueError("this probe accepts a single image input; multi-input VFI needs a separate sequence harness")
    report["original_input_shape"] = str(model.input(0).partial_shape)
    if model.input(0).partial_shape.is_dynamic:
        model.reshape({model.input(0):list(data.shape)})
    if list(model.input(0).shape) != list(data.shape):
        raise ValueError("model/input shape mismatch; probe does not silently resize the model or image")
    for output in model.outputs:
        if output.partial_shape.is_dynamic or math.prod(output.shape) > 32_000_000:
            raise ValueError("output must be static and <=32 million elements; 4x-then-downsample is not a cheap 1x test")
    report["operators"] = [{"name":node.get_friendly_name(), "type":node.get_type_name()} for node in model.get_ordered_ops()]
    report["stage"] = "query_and_compile"
    report["query_model"] = dict(core.query_model(model, args.device))
    report["not_reported_by_query"] = [node["name"] for node in report["operators"] if node["name"] not in report["query_model"]]
    config = {"PERFORMANCE_HINT":"LATENCY"}
    if args.device == "CPU":
        config["INFERENCE_PRECISION_HINT"] = "f32"
    started = time.perf_counter()
    try:
        compiled = core.compile_model(model, args.device, config)
    except RuntimeError as error:
        raise Blocked(f"explicit {args.device} model compile failed: {error}") from error
    report["compile_ms"] = (time.perf_counter() - started) * 1000
    executions = [str(device) for device in compiled.get_property("EXECUTION_DEVICES")]
    report["execution_devices"] = executions
    if not execution_matches(args.device, executions):
        raise Blocked("runtime execution-device identity differs from explicit request")
    report["compile_config"] = config
    report["stage"] = "cpu_reference"
    reference = core.compile_model(model, "CPU", {"PERFORMANCE_HINT":"LATENCY", "INFERENCE_PRECISION_HINT":"f32"})
    reference_request = reference.create_infer_request()
    reference_result = reference_request.infer({0:data})
    reference_outputs = [np.array(reference_result[reference.output(index)], copy=True) for index in range(len(reference.outputs))]
    request = compiled.create_infer_request()
    def infer():
        result = request.infer({0:data})
        return [np.array(result[compiled.output(index)], copy=True) for index in range(len(compiled.outputs))]
    actual = infer()
    if len(actual) != len(reference_outputs):
        raise ValueError("backend/reference output count mismatch")
    comparison = []
    for index, (candidate, expected) in enumerate(zip(actual, reference_outputs)):
        if candidate.shape != expected.shape or not np.isfinite(candidate).all() or not np.isfinite(expected).all():
            raise ValueError("backend/reference output shape or finite-value validation failed")
        difference = np.abs(candidate.astype(np.float32) - expected.astype(np.float32))
        comparison.append({"index":index, "shape":list(candidate.shape), "dtype":str(candidate.dtype),
            "max_abs_error":float(difference.max()), "mean_abs_error":float(difference.mean()),
            "allclose":bool(np.allclose(candidate, expected, rtol=args.rtol, atol=args.atol))})
    report["correctness"] = {"reference":"same model on explicit CPU, f32 inference hint", "atol":args.atol,
        "rtol":args.rtol, "outputs":comparison, "task_quality":False, "temporal_quality":False}
    if not all(output["allclose"] for output in comparison):
        raise ValueError("backend numerical disagreement exceeds the explicitly recorded tolerance")
    report["stage"] = "benchmark"
    for _ in range(args.warmup):
        infer()
    samples = []
    for _ in range(args.iterations):
        started = time.perf_counter()
        infer()
        samples.append((time.perf_counter() - started) * 1000)
    report["latency_samples_ms"] = samples
    report["latency"] = latency_summary(samples)
    report["status"] = "model_execution_verified"
    report["stage"] = "completed"


def arguments(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--device", required=True, help="explicit GPU, GPU.0, NPU, or CPU (harness/reference only); no AUTO")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--layout", choices=["NCHW", "NHWC"], default="NCHW")
    parser.add_argument("--warmup", type=int, default=10)
    parser.add_argument("--iterations", type=int, default=100)
    parser.add_argument("--atol", type=float, default=.01)
    parser.add_argument("--rtol", type=float, default=.01)
    args = parser.parse_args(argv)
    if args.output.exists():
        parser.error("use a new output path; existing evidence/models are not overwritten")
    if not re.fullmatch(r"(?:GPU|NPU|CPU)(?:\.[0-9]+)?", args.device):
        parser.error("explicit hardware device required; AUTO/HETERO/MULTI are not accepted")
    if not 0 <= args.warmup <= 1000 or not 1 <= args.iterations <= 10000:
        parser.error("warmup must be 0..1000 and iterations 1..10000")
    if any(not math.isfinite(value) or value < 0 for value in [args.atol, args.rtol]):
        parser.error("comparison tolerances must be finite and nonnegative")
    return args


def main(argv=None):
    args = arguments(argv)
    started = time.perf_counter()
    report = {"schema":1, "probe":"GrandHonor OpenVINO image graph", "unshipped":True, "status":"failed",
        "date_utc":datetime.now(timezone.utc).isoformat(), "requested_device":args.device, "warmup":args.warmup,
        "iterations":args.iterations, "platform":platform.platform(), "python":sys.version,
        "scope":"One explicit, hashed local model + one prepared tensor. Not browser throughput or restoration-quality validation.",
        "licensing":"No model/runtime redistributed by this probe; caller must verify selected artifact rights."}
    code = 1
    try:
        run(args, report)
        code = 0
    except Blocked as error:
        report.update(status="blocked", error=str(error))
        code = 2
    except Exception as error:
        report.update(status="failed", error=f"{type(error).__name__}: {error}")
    report["elapsed_wall_ms"] = (time.perf_counter() - started) * 1000
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('x', encoding='utf-8') as stream:
        stream.write(json.dumps(report, ensure_ascii=False, indent=2, allow_nan=False) + "\n")
    print(json.dumps({"status":report["status"], "output":str(args.output), "stage":report.get("stage")}))
    return code


if __name__ == "__main__":
    raise SystemExit(main())
