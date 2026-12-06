//! Opt-in configuration probe. No capture, browser hooks, firmware access or FPS claims.
use crate::{contracts::{self, Rate}, gpu::Gpu, vpl::{Filter, Stage, NV12, RGB4}};
use serde_json::{json, Value};
use std::io::Write;
use windows::{core::Interface, Win32::Graphics::Dxgi::IDXGIDevice};

fn configurations(gpu: &Gpu) -> Result<Value, String> {
    let dxgi: IDXGIDevice = gpu.device.cast().map_err(|e| e.to_string())?;
    let description = unsafe { dxgi.GetAdapter().and_then(|a| a.GetDesc()) }.map_err(|e| e.to_string())?;
    let adapter = json!({
        "name": String::from_utf16_lossy(&description.Description).trim_end_matches('\0'),
        "vendor_id": description.VendorId, "device_id": description.DeviceId,
        "luid_high": description.AdapterLuid.HighPart, "luid_low": description.AdapterLuid.LowPart,
        "selection": "default D3D11 hardware adapter / VPL DXGIAdapterIndex=0"
    });
    if description.VendorId != 0x8086 {
        return Ok(json!({"status":"blocked", "reason":"default_adapter_is_not_Intel", "adapter":adapter, "cases":[]}));
    }
    let mut cases = Vec::new();
    for (w, h) in [(640, 360), (854, 480), (1280, 720), (1920, 1080), (3840, 2160)] {
        for upscale in [false, true] {
            let (ow, oh) = contracts::output_size(w, h, upscale)?;
            if upscale && (ow, oh) == (w, h) { continue; }
            let started = std::time::Instant::now();
            let result = unsafe { Stage::new(gpu.device.as_raw(), "artifact-removal", Filter::SuperResolution { mode:3, algorithm:0 },
                w, h, Rate::new(30, 1)?, ow, oh, RGB4) };
            let mut case = json!({"kind":"artifact_removal", "mode":3, "algorithm":0, "experimental_api":true,
                "input":[w,h], "output":[ow,oh], "source_rate":[30,1], "format_in":"NV12", "format_out":"BGRA8",
                "upscale_requested":upscale, "inference_tested":false, "quality_tested":false});
            status(&mut case, result, started);
            cases.push(case);
        }
    }
    for rate in [Rate::new(24,1)?, Rate::new(25,1)?, Rate::new(30,1)?, Rate::new(24000,1001)?, Rate::new(30000,1001)?] {
        for output_rate in [60,120] {
            let started = std::time::Instant::now();
            let result = unsafe { Stage::new(gpu.device.as_raw(), "interpolation-speed", Filter::Interpolation { mode:2, out_fps:Rate::new(output_rate,1)? },
                1280,720,rate,1280,720,NV12) };
            let mut case = json!({"kind":"frame_interpolation", "mode":2, "experimental_api":true,
                "input":[1280,720], "output":[1280,720], "source_rate":[rate.num,rate.den], "output_rate":[output_rate,1],
                "format_in":"NV12", "format_out":"NV12", "inference_tested":false, "quality_tested":false,
                "audio_sync_tested":false});
            status(&mut case, result, started);
            cases.push(case);
        }
    }
    let supported = cases.iter().any(|case| case["status"] == "exact_query_init_get_parameters_passed");
    let mut cadence = Vec::new();
    for (source, target) in [(Rate::new(24,1)?, Rate::new(60,1)?), (Rate::new(25,1)?, Rate::new(120,1)?),
                             (Rate::new(30000,1001)?, Rate::new(120,1)?)] {
        let next_input = source.timestamp90k(1)?;
        let frames = contracts::interpolation_targets(0, next_input, target)?;
        cadence.push(json!({"source_rate":[source.num,source.den], "target_rate":[target.num,target.den],
            "scope":"portable reference schedule only, not VPL output validation",
            "first_interval":frames.iter().map(|f| json!({"pts90k":f.pts90k,"phase":[f.phase_num,f.phase_den]})).collect::<Vec<_>>()}));
    }
    Ok(json!({"status":if supported {"configuration_probe_completed"} else {"blocked"},
        "any_exact_configuration_supported":supported, "adapter":adapter, "cases":cases, "reference_cadence":cadence}))
}

fn status(case: &mut Value, result: Result<Stage, String>, started: std::time::Instant) {
    case["configuration_check_ms"] = json!(started.elapsed().as_secs_f64()*1000.0);
    match result {
        Ok(stage) => {
            case["status"] = json!("exact_query_init_get_parameters_passed");
            case["api_version"] = json!({"major":stage.api_version>>16, "minor":stage.api_version & 0xffff});
            case["session_create_ms"] = json!(stage.create_ms);
            case["init_ms"] = json!(stage.init_ms);
        }
        Err(error) => { case["status"] = json!("unsupported_or_unavailable"); case["reason"] = json!(error); }
    }
}

pub fn run(path: &std::path::Path) -> i32 {
    let mut report = json!({"schema":1, "probe":"GrandHonor VPL exact configuration", "unshipped":true,
        "platform":std::env::consts::OS, "architecture":std::env::consts::ARCH,
        "timestamp_unix":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
        "scope":"Query + Init + GetVideoParam only. No inference, throughput, restoration quality, zero-copy or A/V-sync proof.",
        "inference_tested":false, "fps":Value::Null});
    let result = Gpu::new().map_err(|e| e.to_string()).and_then(|gpu| configurations(&gpu));
    let code = match result {
        Ok(value) => { let blocked = value["status"] == "blocked"; report["result"] = value; if blocked { 2 } else { 0 } }
        Err(error) => { report["result"] = json!({"status":"blocked", "reason":error}); 2 }
    };
    let written = (|| {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) { std::fs::create_dir_all(parent)?; }
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        file.write_all(&serde_json::to_vec_pretty(&report).expect("JSON report serialization"))
    })();
    if written.is_err() { 1 } else { code }
}
