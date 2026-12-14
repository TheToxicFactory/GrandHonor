// RIFE 4.25-lite (Practical-RIFE, MIT) on WebGPU: the IFNet flow network of hzwer et al., run
// at a working resolution padded to a multiple of 128. Per frame: the frame in planar RGB and
// its 4-channel features (Head). Per pair: five IFBlocks at scales 32, 16, 8, 4, 1, giving the
// flows from the middle moment (t = 0.5) back to both frames and the blend mask (f16 storage and
// maths where the device has shader-f16). fgcore.js warps
// the display frames with them. Weights: models/rife.bin (float16) + models/rife.json.

const WG = 64; // threads per workgroup for 1-D dispatches

const kernels = (f16) => /* wgsl */ `${f16 ? 'enable f16;\nalias T = f16;' : 'alias T = f32;'}
alias V4 = vec4<T>;
struct Conv { inC: u32, outC: u32, inH: u32, inW: u32, outH: u32, outW: u32, stride: u32, mode: u32 };
// mode: 0 conv + bias, 1 conv + bias + leaky, 2 resconv: leaky(conv * beta + x)
@group(0) @binding(0) var<uniform> C: Conv;
@group(0) @binding(1) var<storage, read> X: array<T>;
@group(0) @binding(2) var<storage, read> Wt: array<V4>; // [outC/4][inC][taps], four output channels per entry
@group(0) @binding(3) var<storage, read> Bias: array<T>;
@group(0) @binding(4) var<storage, read> Beta: array<T>;
@group(0) @binding(5) var<storage, read_write> Y: array<T>;

fn linear(id: vec3u, n: vec3u) -> u32 { return id.x + id.y * n.x * ${WG}u; }
fn leaky(v: V4) -> V4 { return select(v * T(0.2), v, v >= V4(0)); }

// One thread: one output pixel, four output channels.
@compute @workgroup_size(${WG}) fn conv3(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let id = vec3u(linear(gid, nwg), 0u, 0u);
  let pixels = C.outH * C.outW;
  let groups = C.outC / 4u;
  if (id.x >= pixels * groups) { return; }
  let g = id.x / pixels; let p = id.x % pixels;
  let oy = i32(p / C.outW); let ox = i32(p % C.outW);
  let o = g * 4u;
  var acc = V4(Bias[o], Bias[o + 1u], Bias[o + 2u], Bias[o + 3u]);
  let plane = C.inH * C.inW;
  let wBase = g * C.inC * 9u;
  for (var ky = 0; ky < 3; ky++) {
    let iy = oy * i32(C.stride) + ky - 1;
    if (iy < 0 || iy >= i32(C.inH)) { continue; }
    for (var kx = 0; kx < 3; kx++) {
      let ix = ox * i32(C.stride) + kx - 1;
      if (ix < 0 || ix >= i32(C.inW)) { continue; }
      let at = u32(iy) * C.inW + u32(ix);
      let tap = u32(ky * 3 + kx);
      for (var c = 0u; c < C.inC; c++) {
        acc += X[c * plane + at] * Wt[wBase + c * 9u + tap];
      }
    }
  }
  let outPlane = pixels;
  if (C.mode == 2u) {
    let x = V4(X[o * plane + p], X[(o + 1u) * plane + p], X[(o + 2u) * plane + p], X[(o + 3u) * plane + p]);
    acc = leaky(acc * V4(Beta[o], Beta[o + 1u], Beta[o + 2u], Beta[o + 3u]) + x);
  } else if (C.mode == 1u) {
    acc = leaky(acc);
  }
  Y[o * outPlane + p] = acc.x; Y[(o + 1u) * outPlane + p] = acc.y;
  Y[(o + 2u) * outPlane + p] = acc.z; Y[(o + 3u) * outPlane + p] = acc.w;
}

// ConvTranspose2d(kernel 4, stride 2, padding 1); weights [in][out][4][4].
@compute @workgroup_size(${WG}) fn deconv4(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let id = vec3u(linear(gid, nwg), 0u, 0u);
  let pixels = C.outH * C.outW;
  let groups = C.outC / 4u;
  if (id.x >= pixels * groups) { return; }
  let g = id.x / pixels; let p = id.x % pixels;
  let oy = i32(p / C.outW); let ox = i32(p % C.outW);
  let o = g * 4u;
  var acc = V4(Bias[o], Bias[o + 1u], Bias[o + 2u], Bias[o + 3u]);
  let plane = C.inH * C.inW;
  // oy = iy * 2 - 1 + ky, so ky has the parity of oy + 1.
  for (var ky = (oy + 1) % 2; ky < 4; ky += 2) {
    let iy = (oy + 1 - ky) / 2;
    if (iy < 0 || iy >= i32(C.inH)) { continue; }
    for (var kx = (ox + 1) % 2; kx < 4; kx += 2) {
      let ix = (ox + 1 - kx) / 2;
      if (ix < 0 || ix >= i32(C.inW)) { continue; }
      let at = u32(iy) * C.inW + u32(ix);
      let tap = u32(ky * 4 + kx);
      for (var c = 0u; c < C.inC; c++) {
        acc += X[c * plane + at] * Wt[(g * C.inC + c) * 16u + tap];
      }
    }
  }
  Y[o * pixels + p] = acc.x; Y[(o + 1u) * pixels + p] = acc.y;
  Y[(o + 2u) * pixels + p] = acc.z; Y[(o + 3u) * pixels + p] = acc.w;
}


// Small layers (few pixels, many channels): one workgroup per output (pixel, 4 channels); its
// threads split the input channels and add up in shared memory, so the GPU is not idle.
var<workgroup> partial: array<V4, 64>;
fn finishOut(o: u32, p: u32, plane: u32, pixels: u32, sum: V4) {
  var acc = sum + V4(Bias[o], Bias[o + 1u], Bias[o + 2u], Bias[o + 3u]);
  if (C.mode == 2u) {
    let x = V4(X[o * plane + p], X[(o + 1u) * plane + p], X[(o + 2u) * plane + p], X[(o + 3u) * plane + p]);
    acc = leaky(acc * V4(Beta[o], Beta[o + 1u], Beta[o + 2u], Beta[o + 3u]) + x);
  } else if (C.mode == 1u) {
    acc = leaky(acc);
  }
  Y[o * pixels + p] = acc.x; Y[(o + 1u) * pixels + p] = acc.y;
  Y[(o + 2u) * pixels + p] = acc.z; Y[(o + 3u) * pixels + p] = acc.w;
}
fn reduce64(l: u32) {
  for (var s = 32u; s > 0u; s >>= 1u) {
    if (l < s) { partial[l] += partial[l + s]; }
    workgroupBarrier();
  }
}
@compute @workgroup_size(64) fn conv3k(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_id) lid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let pixels = C.outH * C.outW;
  let index = wg.x + wg.y * nwg.x;
  let valid = index < pixels * (C.outC / 4u);
  let g = index / pixels; let p = index % pixels;
  let oy = i32(p / C.outW); let ox = i32(p % C.outW);
  let plane = C.inH * C.inW;
  var acc = V4(0);
  if (valid) {
    let wBase = g * C.inC * 9u;
    for (var c = lid.x; c < C.inC; c += 64u) {
      for (var ky = 0; ky < 3; ky++) {
        let iy = oy * i32(C.stride) + ky - 1;
        if (iy < 0 || iy >= i32(C.inH)) { continue; }
        for (var kx = 0; kx < 3; kx++) {
          let ix = ox * i32(C.stride) + kx - 1;
          if (ix < 0 || ix >= i32(C.inW)) { continue; }
          acc += X[c * plane + u32(iy) * C.inW + u32(ix)] * Wt[wBase + c * 9u + u32(ky * 3 + kx)];
        }
      }
    }
  }
  partial[lid.x] = acc;
  workgroupBarrier();
  reduce64(lid.x);
  if (valid && lid.x == 0u) { finishOut(g * 4u, p, plane, pixels, partial[0]); }
}
@compute @workgroup_size(64) fn deconv4k(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_id) lid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let pixels = C.outH * C.outW;
  let index = wg.x + wg.y * nwg.x;
  let valid = index < pixels * (C.outC / 4u);
  let g = index / pixels; let p = index % pixels;
  let oy = i32(p / C.outW); let ox = i32(p % C.outW);
  let plane = C.inH * C.inW;
  var acc = V4(0);
  if (valid) {
    for (var c = lid.x; c < C.inC; c += 64u) {
      for (var ky = (oy + 1) % 2; ky < 4; ky += 2) {
        let iy = (oy + 1 - ky) / 2;
        if (iy < 0 || iy >= i32(C.inH)) { continue; }
        for (var kx = (ox + 1) % 2; kx < 4; kx += 2) {
          let ix = (ox + 1 - kx) / 2;
          if (ix < 0 || ix >= i32(C.inW)) { continue; }
          acc += X[c * plane + u32(iy) * C.inW + u32(ix)] * Wt[(g * C.inC + c) * 16u + u32(ky * 4 + kx)];
        }
      }
    }
  }
  partial[lid.x] = acc;
  workgroupBarrier();
  reduce64(lid.x);
  if (valid && lid.x == 0u) {
    let o = g * 4u;
    let r = partial[0] + V4(Bias[o], Bias[o + 1u], Bias[o + 2u], Bias[o + 3u]);
    Y[o * pixels + p] = r.x; Y[(o + 1u) * pixels + p] = r.y; Y[(o + 2u) * pixels + p] = r.z; Y[(o + 3u) * pixels + p] = r.w;
  }
}
// --- resampling, warping, assembling block inputs ---
struct Rs { channels: u32, inH: u32, inW: u32, outH: u32, outW: u32, dstOffset: u32, scale: f32, factor: f32 };
@group(0) @binding(6) var<uniform> R: Rs;
@group(0) @binding(7) var<storage, read> Src: array<T>;
@group(0) @binding(8) var<storage, read_write> Dst: array<T>;

// F.interpolate(bilinear, align_corners=False) with a scale factor: src = (dst + 0.5) * s - 0.5.
fn bilinear(c: u32, sy: f32, sx: f32) -> f32 {
  let y = max(sy, 0.0); let x = max(sx, 0.0);
  let y0 = min(u32(floor(y)), R.inH - 1u); let x0 = min(u32(floor(x)), R.inW - 1u);
  let y1 = min(y0 + 1u, R.inH - 1u); let x1 = min(x0 + 1u, R.inW - 1u);
  let fy = y - f32(y0); let fx = x - f32(x0);
  let b = c * R.inH * R.inW;
  let top = mix(f32(Src[b + y0 * R.inW + x0]), f32(Src[b + y0 * R.inW + x1]), fx);
  let bottom = mix(f32(Src[b + y1 * R.inW + x0]), f32(Src[b + y1 * R.inW + x1]), fx);
  return mix(top, bottom, fy);
}

// Src (channels at inH x inW) resized to outH x outW, times factor, into Dst at channel dstOffset.
@compute @workgroup_size(${WG}) fn resize(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let id = vec3u(linear(gid, nwg), 0u, 0u);
  let pixels = R.outH * R.outW;
  if (id.x >= pixels * R.channels) { return; }
  let c = id.x / pixels; let p = id.x % pixels;
  let oy = f32(p / R.outW); let ox = f32(p % R.outW);
  let v = bilinear(c, (oy + 0.5) * R.scale - 0.5, (ox + 0.5) * R.scale - 0.5);
  Dst[(R.dstOffset + c) * pixels + p] = T(v * R.factor);
}

// Fills one channel of Dst with R.factor (the timestep plane).
@compute @workgroup_size(${WG}) fn fill(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let id = vec3u(linear(gid, nwg), 0u, 0u);
  let pixels = R.outH * R.outW;
  if (id.x >= pixels) { return; }
  Dst[R.dstOffset * pixels + id.x] = T(R.factor);
}

// warp(): sample Src at (x + fx, y + fy), bilinear, clamped at the border (grid_sample with
// align_corners=True and padding "border"). Flow: f32(Aux[(flowChannel) plane]). R.dstOffset is the
// first flow channel (0 for img0/f0, 2 for img1/f1).
@group(0) @binding(9) var<storage, read> Aux: array<T>;
@compute @workgroup_size(${WG}) fn warp(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let id = vec3u(linear(gid, nwg), 0u, 0u);
  let pixels = R.outH * R.outW;
  if (id.x >= pixels * R.channels) { return; }
  let c = id.x / pixels; let p = id.x % pixels;
  let y = f32(p / R.outW); let x = f32(p % R.outW);
  let fx = f32(Aux[R.dstOffset * pixels + p]); let fy = f32(Aux[(R.dstOffset + 1u) * pixels + p]);
  let sx = clamp(x + fx, 0.0, f32(R.inW - 1u)); let sy = clamp(y + fy, 0.0, f32(R.inH - 1u));
  let x0 = u32(floor(sx)); let y0 = u32(floor(sy));
  let x1 = min(x0 + 1u, R.inW - 1u); let y1 = min(y0 + 1u, R.inH - 1u);
  let ax = sx - f32(x0); let ay = sy - f32(y0);
  let b = c * pixels;
  let top = mix(f32(Src[b + y0 * R.inW + x0]), f32(Src[b + y0 * R.inW + x1]), ax);
  let bottom = mix(f32(Src[b + y1 * R.inW + x0]), f32(Src[b + y1 * R.inW + x1]), ax);
  Dst[c * pixels + p] = T(mix(top, bottom, ay));
}

// Block output: deconv result (52 channels at 2 x feature size) -> PixelShuffle(2) -> 13 channels
// at block size (inH x inW here) -> bilinear up by the block scale to working size; channels
// 0-3 (x scale) set or add to the flow, 4 the mask, 5-12 the features. R.factor = scale,
// R.dstOffset = 1 to add to the flow (blocks 1-4), 0 to set it (block 0).
@group(0) @binding(10) var<storage, read_write> Flow: array<T>;
@group(0) @binding(11) var<storage, read_write> Mask: array<T>;
@group(0) @binding(12) var<storage, read_write> Feat: array<T>;
fn shuffled(c: u32, y: u32, x: u32) -> f32 {
  // PixelShuffle: out[c, 2y+i, 2x+j] = in[c*4 + i*2 + j, y, x]; the deconv buffer is (inH/2 x inW/2) per channel.
  let hw = R.inW / 2u; let hh = R.inH / 2u;
  let ch = c * 4u + (y % 2u) * 2u + (x % 2u);
  return f32(Src[ch * hh * hw + (y / 2u) * hw + x / 2u]);
}
fn upShuffled(c: u32, sy: f32, sx: f32) -> f32 {
  let y = max(sy, 0.0); let x = max(sx, 0.0);
  let y0 = min(u32(floor(y)), R.inH - 1u); let x0 = min(u32(floor(x)), R.inW - 1u);
  let y1 = min(y0 + 1u, R.inH - 1u); let x1 = min(x0 + 1u, R.inW - 1u);
  let fy = y - f32(y0); let fx = x - f32(x0);
  return mix(mix(shuffled(c, y0, x0), shuffled(c, y0, x1), fx), mix(shuffled(c, y1, x0), shuffled(c, y1, x1), fx), fy);
}
@compute @workgroup_size(${WG}) fn blockOut(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let id = vec3u(linear(gid, nwg), 0u, 0u);
  let pixels = R.outH * R.outW;
  if (id.x >= pixels) { return; }
  let p = id.x;
  let s = R.factor;
  let sy = (f32(p / R.outW) + 0.5) / s - 0.5; let sx = (f32(p % R.outW) + 0.5) / s - 0.5;
  for (var c = 0u; c < 4u; c++) {
    let v = upShuffled(c, sy, sx) * s;
    Flow[c * pixels + p] = T(select(v, f32(Flow[c * pixels + p]) + v, R.dstOffset == 1u));
  }
  Mask[p] = T(upShuffled(4u, sy, sx));
  for (var c = 0u; c < 8u; c++) { Feat[c * pixels + p] = T(upShuffled(5u + c, sy, sx)); }
}

// Flow (4 planes) and mask (1) copied to f32 for the display shader in fgcore.js.
@group(0) @binding(13) var<storage, read_write> FlowOut: array<f32>;
@group(0) @binding(14) var<storage, read_write> MaskOut: array<f32>;
@compute @workgroup_size(${WG}) fn exportFlow(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nwg: vec3u) {
  let i = linear(gid, nwg);
  let pixels = R.outH * R.outW;
  if (i >= pixels) { return; }
  for (var c = 0u; c < 4u; c++) { FlowOut[c * pixels + i] = f32(Flow[c * pixels + i]); }
  MaskOut[i] = f32(Mask[i]);
}

// The frame (a texture) to planar RGB at working size; the padding repeats the edge pixels.
@group(1) @binding(0) var frameTex: texture_2d<f32>;
@group(1) @binding(1) var frameSmp: sampler;
@compute @workgroup_size(8, 8) fn planar(@builtin(global_invocation_id) id: vec3u) {
  if (id.x >= R.outW || id.y >= R.outH) { return; }
  // inW x inH here is the picture area inside the padded working size.
  let uv = (min(vec2f(id.xy), vec2f(f32(R.inW - 1u), f32(R.inH - 1u))) + 0.5) / vec2f(f32(R.inW), f32(R.inH));
  let c = textureSampleLevel(frameTex, frameSmp, uv, 0).rgb;
  let pixels = R.outH * R.outW; let p = id.y * R.outW + id.x;
  Dst[p] = T(c.r); Dst[pixels + p] = T(c.g); Dst[2u * pixels + p] = T(c.b);
}
`;

function half(bits) {
  const s = bits & 0x8000 ? -1 : 1, e = (bits >> 10) & 31, m = bits & 1023;
  if (e === 0) return s * m * 2 ** -24;
  if (e === 31) return m ? NaN : s * Infinity;
  return s * (1 + m / 1024) * 2 ** (e - 15);
}

// The weights are fetched from the addresses the caller resolves (chrome.runtime.getURL in
// the extension): with `use_dynamic_url` the web-accessible files are served from a per-session
// host that a module's own import.meta.url does not report.
export async function createRife(dev, jsonUrl, binUrl) {
  const f16 = dev.features.has('shader-f16');
  const elem = f16 ? 2 : 4;
  // Compile while reading weights from the extension package.
  const pipelines = (async () => {
    const module = dev.createShaderModule({ code: kernels(f16) });
    // Async pipeline creation validates the module and rejects invalid entry points.
    // Avoid a separate round trip to the GPU process before submitting the batch.
    const pipe = (entryPoint) => dev.createComputePipelineAsync({ layout: 'auto', compute: { module, entryPoint } });
    return Promise.all(
      ['conv3', 'deconv4', 'resize', 'fill', 'warp', 'blockOut', 'planar', 'conv3k', 'deconv4k', 'exportFlow'].map(pipe));
  })();
  const [manifest, blob, compiled] = await Promise.all([
    fetch(jsonUrl).then((r) => r.json()),
    fetch(binUrl).then((r) => r.arrayBuffer()), pipelines,
  ]);
  const halves = new Uint16Array(blob);
  // f16 devices take the stored half bits as they are; others get them as f32.
  const tensor = (name) => {
    const m = manifest[name];
    if (!m) throw new Error(`RIFE weight missing: ${name}`);
    const n = m.shape.reduce((a, b) => a * b, 1);
    const bits = halves.slice(m.offset, m.offset + n);
    if (f16) return { data: bits, shape: m.shape };
    const out = new Float32Array(n);
    for (let i = 0; i < n; i++) out[i] = half(bits[i]);
    return { data: out, shape: m.shape };
  };
  const upload = (data) => {
    const b = dev.createBuffer({ size: Math.max(16, Math.ceil(data.byteLength / 4) * 4), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
    const padded = data.byteLength % 4 ? (() => { const c = new data.constructor(data.length + 1); c.set(data); return c; })() : data;
    dev.queue.writeBuffer(b, 0, padded);
    return b;
  };
  // Convolution weights regrouped as [out/4][in][taps] x 4, so a thread reads its four output
  // channels with one vec4 load: conv [out][in][3][3], transposed conv [in][out][4][4].
  const regroup = (data, shape, transposed) => {
    const [d0, d1, kh, kw] = shape;
    const outC = transposed ? d1 : d0, inC = transposed ? d0 : d1, taps = kh * kw;
    const out = new data.constructor(data.length);
    for (let o = 0; o < outC; o++) for (let c = 0; c < inC; c++) for (let k = 0; k < taps; k++) {
      const src = transposed ? (c * outC + o) * taps + k : (o * inC + c) * taps + k;
      out[(((o >> 2) * inC + c) * taps + k) * 4 + (o & 3)] = data[src];
    }
    return out;
  };
  const weights = {};
  for (const name of Object.keys(manifest)) {
    const { data, shape } = tensor(name);
    const transposed = /lastconv|cnn3/.test(name);
    weights[name] = upload(shape.length === 4 && name.endsWith('.weight') ? regroup(data, shape, transposed) : data);
  }
  const ones = upload(f16 ? new Uint16Array(256).fill(0x3c00) : new Float32Array(256).fill(1));

  const [conv3, deconv4, resize, fill, warp, blockOut, planar, conv3k, deconv4k, exportFlow] = compiled;
  const names = new Map([[conv3, 'conv'], [deconv4, 'deconv'], [resize, 'resize'], [fill, 'fill'], [warp, 'warp'], [blockOut, 'blockOut'], [planar, 'planar'], [conv3k, 'convSmall'], [deconv4k, 'deconvSmall'], [exportFlow, 'export']]);
  // Below this many outputs a layer uses the split-channel kernels (one workgroup per output).
  const SMALL = 8192;
  const sampler = dev.createSampler({ magFilter: 'linear', minFilter: 'linear' });

  // Buffers of the current plan: destroyed when the working size changes (a new plan).
  let owned = [];
  const own = (buffer) => { owned.push(buffer); return buffer; };
  const uniform = (u32s, f32s = []) => {
    const buf = new ArrayBuffer(32);
    const u = new Uint32Array(buf), f = new Float32Array(buf);
    u32s.forEach((v, i) => { u[i] = v; });
    f32s.forEach(([i, v]) => { f[i] = v; });
    const b = own(dev.createBuffer({ size: 32, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST }));
    dev.queue.writeBuffer(b, 0, buf);
    return b;
  };
  const storage = (floats, bytes = elem) => own(dev.createBuffer({ size: Math.max(16, Math.ceil(floats * bytes / 4) * 4), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST }));
  const groupOf = (pipeline, entries) => dev.createBindGroup({ layout: pipeline.getBindGroupLayout(0), entries:
    entries.map(([binding, buffer]) => ({ binding, resource: { buffer } })) });

  // A recorded step: pipeline, bind group, workgroup count.
  const step = (pipeline, entries, threads) => ({ pipeline, group: groupOf(pipeline, entries), count: Math.ceil(threads / WG), threads, kind: names.get(pipeline) });

  function convStep(x, inC, inH, inW, y, outC, stride, mode, wName, bName, betaName) {
    const outH = Math.ceil(inH / stride), outW = Math.ceil(inW / stride);
    const u = uniform([inC, outC, inH, inW, outH, outW, stride, mode]);
    const outputs = outH * outW * outC / 4;
    const entries = [[0, u], [1, x], [2, weights[wName]], [3, weights[bName]], [4, betaName ? weights[betaName] : ones], [5, y]];
    if (outputs < SMALL) return { s: { pipeline: conv3k, group: groupOf(conv3k, entries), count: outputs, threads: outputs * 64, perGroup: true, kind: 'small' }, outH, outW };
    return { s: step(conv3, entries, outputs), outH, outW };
  }
  function deconvStep(x, inC, inH, inW, y, outC, wName, bName) {
    const outH = inH * 2, outW = inW * 2;
    const u = uniform([inC, outC, inH, inW, outH, outW, 2, 0]);
    const outputs = outH * outW * outC / 4;
    const entries = [[0, u], [1, x], [2, weights[wName]], [3, weights[bName]], [5, y]];
    if (outputs < SMALL) return { s: { pipeline: deconv4k, group: groupOf(deconv4k, entries), count: outputs, threads: outputs * 64, perGroup: true, kind: 'small' }, outH, outW };
    return { s: step(deconv4, entries, outputs), outH, outW };
  }

  let plan;

  // Everything that depends on the working size: buffers and the recorded steps.
  // flowScale: Practical-RIFE's "scale" (1 = flow at working size, 0.5 = half, as it advises for HD).
  function build(picW, picH, flowScale) {
    for (const buffer of owned) buffer.destroy();
    owned = [];
    const pad = 128 / flowScale;
    const W = Math.ceil(picW / pad) * pad, H = Math.ceil(picH / pad) * pad;
    const P = W * H;
    // Per frame slot (3): planar image and Head features, plus the Head's scratch.
    const frames = [0, 1, 2].map(() => ({ img: storage(3 * P), feat: storage(4 * P) }));
    const hh = H / 2, hw = W / 2;
    const headA = storage(16 * hh * hw), headB = storage(16 * hh * hw);
    const headSteps = frames.map((f) => {
      const a = convStep(f.img, 3, H, W, headA, 16, 2, 1, 'encode.cnn0.weight', 'encode.cnn0.bias');
      const b = convStep(headA, 16, hh, hw, headB, 16, 1, 1, 'encode.cnn1.weight', 'encode.cnn1.bias');
      const c = convStep(headB, 16, hh, hw, headA, 16, 1, 1, 'encode.cnn2.weight', 'encode.cnn2.bias');
      const d = deconvStep(headA, 16, hh, hw, f.feat, 4, 'encode.cnn3.weight', 'encode.cnn3.bias');
      return [a.s, b.s, c.s, d.s];
    });
    // Per pair state at working size.
    const flow = storage(4 * P), mask = storage(P), feat = storage(8 * P);
    const flowOut = storage(4 * P, 4), maskOut = storage(P, 4);
    const warped = storage(3 * P * 2), wf = storage(4 * P * 2); // img0|img1, f0|f1
    const widths = [192, 128, 96, 64, 24];
    const scales = [32, 16, 8, 4, 1].map((s) => s / flowScale);
    // Largest block input and conv output over the five blocks (input at H/s, conv0 halves twice).
    let inMax = 0, scratchMax = 0;
    for (let i = 0; i < 5; i++) {
      const bp = (H / scales[i]) * (W / scales[i]);
      inMax = Math.max(inMax, (i === 0 ? 15 : 28) * bp);
      scratchMax = Math.max(scratchMax, (widths[i] / 2) * bp / 4, widths[i] * bp / 16);
    }
    const blockIn = storage(inMax);
    const scratchA = storage(scratchMax), scratchB = storage(scratchMax);
    const deconvOut = storage(52 * (H / 2) * (W / 2));
    // Resize/warp steps write into buffers by channel offset.
    const resizeStep = (src, channels, inH, inW, dst, outH, outW, offset, scale, factor) =>
      step(resize, [[6, uniform([channels, inH, inW, outH, outW, offset], [[6, scale], [7, factor]])], [7, src], [8, dst]], outH * outW * channels);
    const fillStep = (dst, outH, outW, offset, value) =>
      step(fill, [[6, uniform([1, 0, 0, outH, outW, offset], [[6, 1], [7, value]])], [8, dst]], outH * outW);
    const warpStep = (src, channels, dst, flowChannel) =>
      step(warp, [[6, uniform([channels, H, W, H, W, flowChannel], [[6, 1], [7, 1]])], [7, src], [8, dst], [9, flow]], P * channels);

    // Per (a, b) slot pair: the whole IFNet at t = 0.5.
    const pairSteps = new Map();
    for (let a = 0; a < 3; a++) for (let b = 0; b < 3; b++) {
      if (a === b) continue;
      const A = frames[a], B = frames[b];
      const steps = [];
      for (let i = 0; i < 5; i++) {
        const s = scales[i], c = widths[i];
        const bh = H / s, bw = W / s;
        const inC = i === 0 ? 15 : 28;
        if (i === 0) {
          steps.push(resizeStep(A.img, 3, H, W, blockIn, bh, bw, 0, s, 1));
          steps.push(resizeStep(B.img, 3, H, W, blockIn, bh, bw, 3, s, 1));
          steps.push(resizeStep(A.feat, 4, H, W, blockIn, bh, bw, 6, s, 1));
          steps.push(resizeStep(B.feat, 4, H, W, blockIn, bh, bw, 10, s, 1));
          steps.push(fillStep(blockIn, bh, bw, 14, 0.5));
        } else {
          steps.push(warpStep(A.img, 3, warped, 0));
          steps.push(warpStepOffset(B.img, 3, warped, 2, 3 * P));
          steps.push(warpStep(A.feat, 4, wf, 0));
          steps.push(warpStepOffset(B.feat, 4, wf, 2, 4 * P));
          steps.push(resizeStep(warped, 6, H, W, blockIn, bh, bw, 0, s, 1));
          steps.push(resizeStep(wf, 8, H, W, blockIn, bh, bw, 6, s, 1));
          steps.push(fillStep(blockIn, bh, bw, 14, 0.5));
          steps.push(resizeStep(mask, 1, H, W, blockIn, bh, bw, 15, s, 1));
          steps.push(resizeStep(feat, 8, H, W, blockIn, bh, bw, 16, s, 1));
          steps.push(resizeStep(flow, 4, H, W, blockIn, bh, bw, 24, s, 1 / s));
        }
        const name = `block${i}`;
        const c0 = convStep(blockIn, inC, bh, bw, scratchA, c / 2, 2, 1, `${name}.conv0.0.0.weight`, `${name}.conv0.0.0.bias`);
        const c1 = convStep(scratchA, c / 2, c0.outH, c0.outW, scratchB, c, 2, 1, `${name}.conv0.1.0.weight`, `${name}.conv0.1.0.bias`);
        steps.push(c0.s, c1.s);
        let x = scratchB, y = scratchA;
        for (let r = 0; r < 8; r++) {
          steps.push(convStep(x, c, c1.outH, c1.outW, y, c, 1, 2, `${name}.convblock.${r}.conv.weight`, `${name}.convblock.${r}.conv.bias`, `${name}.convblock.${r}.beta`).s);
          [x, y] = [y, x];
        }
        steps.push(deconvStep(x, c, c1.outH, c1.outW, deconvOut, 52, `${name}.lastconv.0.weight`, `${name}.lastconv.0.bias`).s);
        // Block output back at working size; the shuffle reads the deconv buffer (2*feat = bh/2).
        steps.push(step(blockOut, [[6, uniform([13, bh, bw, H, W, i === 0 ? 0 : 1], [[6, 1], [7, s]])], [7, deconvOut],
          [10, flow], [11, mask], [12, feat]], P));
      }
      steps.push(step(exportFlow, [[6, uniform([4, H, W, H, W, 0], [[6, 1], [7, 1]])], [10, flow], [11, mask], [13, flowOut], [14, maskOut]], P));
      pairSteps.set(`${a},${b}`, steps);
    }
    function warpStepOffset(src, channels, dst, flowChannel, dstOffsetFloats) {
      // warp into the second half of dst: bind a sub-range of the buffer.
      return { pipeline: warp, group: dev.createBindGroup({ layout: warp.getBindGroupLayout(0), entries: [
        { binding: 6, resource: { buffer: uniform([channels, H, W, H, W, flowChannel], [[6, 1], [7, 1]]) } },
        { binding: 7, resource: { buffer: src } },
        { binding: 8, resource: { buffer: dst, offset: dstOffsetFloats * elem, size: channels * P * elem } },
        { binding: 9, resource: { buffer: flow } }] }), count: Math.ceil(P * channels / WG) };
    }
    // The planar copy's parameters are the same for every frame of this plan.
    const frameUniform = uniform([3, picH, picW, H, W, 0], [[6, 1], [7, 1]]);
    const frameGroups = frames.map((f) => dev.createBindGroup({ layout: planar.getBindGroupLayout(0), entries: [
      { binding: 6, resource: { buffer: frameUniform } }, { binding: 8, resource: { buffer: f.img } }] }));
    plan = { picW, picH, flowScale, W, H, P, frames, frameGroups, headSteps, pairSteps, flow: flowOut, mask: maskOut };
  }

  function run(enc, steps, timestampWrites) {
    const pass = enc.beginComputePass(timestampWrites ? { timestampWrites } : undefined);
    for (const s of steps) {
      pass.setPipeline(s.pipeline);
      pass.setBindGroup(0, s.group);
      const x = Math.min(s.count, 65535), yN = Math.ceil(s.count / 65535);
      pass.dispatchWorkgroups(x, yN);
    }
    pass.end();
  }

  return {
    get size() { return plan ? { W: plan.W, H: plan.H, picW: plan.picW, picH: plan.picH } : undefined; },
    get flow() { return plan?.flow; },
    get mask() { return plan?.mask; },
    /** A new frame in ring slot `slot`: planar image and Head features at working size. */
    frame(enc, slot, texture, picW, picH, flowScale = 1) {
      if (!plan || plan.picW !== picW || plan.picH !== picH || plan.flowScale !== flowScale) build(picW, picH, flowScale);
      const g0 = plan.frameGroups[slot];
      const g1 = dev.createBindGroup({ layout: planar.getBindGroupLayout(1), entries: [
        { binding: 0, resource: texture.createView() }, { binding: 1, resource: sampler }] });
      const pass = enc.beginComputePass();
      pass.setPipeline(planar); pass.setBindGroup(0, g0); pass.setBindGroup(1, g1);
      pass.dispatchWorkgroups(Math.ceil(plan.W / 8), Math.ceil(plan.H / 8));
      pass.end();
      run(enc, plan.headSteps[slot]);
    },
    /** Flow and mask for the middle of slots a -> b (into this.flow / this.mask). */
    pair(enc, a, b) { run(enc, plan.pairSteps.get(`${a},${b}`)); },
    /** Diagnostics: the recorded steps of a pair, and a way to run any subset. */
    steps(a, b) { return plan.pairSteps.get(`${a},${b}`); },
    runSteps(enc, steps, timestampWrites) { run(enc, steps, timestampWrites); },
  };
}
