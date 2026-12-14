import './presets.js';
import { createLiveAction } from './liveaction.js';
import { createFrameGen } from './fgcore.js';

const { byId, fits, geometry } = globalThis.grandHonorPresets;

const canvas = document.getElementById('c');

const INTERVAL = 1000 / 30;
// An upscaled frame older than this (two frames at 30 fps) is dropped instead of shown, so the
// picture never trails the sound by more than that.
const MAX_DELAY = 70;
function shader(width, height) {
  return /* wgsl */ `
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear: sampler;
@group(0) @binding(2) var<storage, read_write> pixels: array<u32>;
@group(0) @binding(3) var<storage, read> output: array<u32>;
@group(0) @binding(4) var modelFrame: texture_2d<f32>;
struct Geometry { origin: vec2u, size: vec2u, transpose: u32 }
@group(0) @binding(5) var<uniform> shape: Geometry;

fn sourceUv(pixel: vec2u) -> vec2f {
  let uv = (vec2f(pixel) + 0.5 - vec2f(shape.origin)) / vec2f(shape.size);
  return select(uv, uv.yx, shape.transpose != 0u);
}

@compute @workgroup_size(8, 8)
fn prepare(@builtin(global_invocation_id) position: vec3u) {
  let size = vec2u(${width}, ${height});
  let left = vec2u(position.x * 2u, position.y);
  if (any(left >= size)) { return; }
  let right = left + vec2u(1, 0);
  let a = textureSampleLevel(source, linear, sourceUv(left), 0);
  let b = textureSampleLevel(source, linear, sourceUv(right), 0);
  let offset = (left.y * size.x + left.x) / 2u * 3u;
  pixels[offset] = pack2x16float(a.rg);
  pixels[offset + 1u] = pack2x16float(vec2f(a.b, b.r));
  pixels[offset + 2u] = pack2x16float(b.gb);
}

struct Vertex { @builtin(position) position: vec4f, @location(0) uv: vec2f }

@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
  let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
  return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}

@fragment fn unpack(v: Vertex) -> @location(0) vec4f {
  let x = u32(v.position.x);
  let y = u32(v.position.y);
  let phase = (y & 1u) * 2u + (x & 1u);
  let offset = (y / 2u * ${width}u + x / 2u) * 6u + phase / 2u;
  let a = unpack2x16float(output[offset]);
  let b = unpack2x16float(output[offset + 2u]);
  let c = unpack2x16float(output[offset + 4u]);
  return vec4f(select(vec3f(a.x, b.x, c.x), vec3f(a.y, b.y, c.y), (phase & 1u) != 0u), 1.0);
}

@fragment fn show(v: Vertex) -> @location(0) vec4f {
  let px = vec2u(v.position.xy);
  let modelPixel = select(px, px.yx, shape.transpose != 0u) + shape.origin * 2u;
  let restored = textureLoad(modelFrame, vec2i(modelPixel), 0);
  // Preserve the decoded source, especially when it is larger than the graph.
  // Limit ringing and colour excursions around high-contrast edges.
  let original = textureSampleLevel(source, linear, v.uv, 0);
  // Avoid amplifying ringing or flattening texture when the model
  // disagrees with a decoded edge. Keep most of the source chroma.
  let delta = restored.rgb - original.rgb;
  let luma = dot(delta,vec3f(0.2126,0.7152,0.0722));
  // Recover moderate edge detail. Limit the result to the local colour
  // range so that white lettering and dark edges do not grow halos.
  let strength = mix(0.68,0.08,smoothstep(0.035,0.13,abs(luma)));
  let dx = vec2f(1.0/f32(textureDimensions(source).x),0.0);
  let dy = vec2f(0.0,1.0/f32(textureDimensions(source).y));
  let n = textureSampleLevel(source, linear, v.uv-dy, 0).rgb;
  let s = textureSampleLevel(source, linear, v.uv+dy, 0).rgb;
  let e = textureSampleLevel(source, linear, v.uv+dx, 0).rgb;
  let w = textureSampleLevel(source, linear, v.uv-dx, 0).rgb;
  let hi = max(original.rgb,max(max(n,s),max(e,w)));
  let lo = min(original.rgb,min(min(n,s),min(e,w)));
  let contrast = dot(hi-lo, vec3f(0.2126,0.7152,0.0722));
  let detail = dot(original.rgb-(n+s+e+w)*0.25,vec3f(0.2126,0.7152,0.0722));
  let gain = 0.42*smoothstep(0.025,0.09,contrast)*(1.0-smoothstep(0.3,0.65,contrast));
  let residual = clamp(mix(vec3f(luma),delta,0.25),vec3f(-0.10),vec3f(0.10));
  return vec4f(clamp(original.rgb + strength*residual + vec3f(gain*detail),lo,hi), 1);
}`;
}

let port, preset, renderer, restorer, pending, displayed, sampleTimer;
let epoch = 0, failed = false, busy = false, nextSample = -Infinity;
// Frame generation on the upscaled frames (fgcore.js): settings from GrandHonor through content.js.
let frameGen = false, fgDrawn = 0, fgSince = performance.now();
const fgActive = () => frameGen && renderer?.fg;
const geometryValues = new Uint32Array(8);

async function createRenderer() {
  const { width, height } = preset;
  const adapter = await navigator.gpu?.requestAdapter({ powerPreference: 'low-power' });
  if (!adapter) throw Object.assign(new Error('WebGPU is unavailable'), { code: 'gpu' });
  const device = await adapter.requestDevice({ requiredFeatures: adapter.features.has('shader-f16') ? ['shader-f16'] : [] });
  const format = navigator.gpu.getPreferredCanvasFormat();
  canvas.width = width * 2;
  canvas.height = height * 2;
  const context = globalThis.grandHonorPresets.surface(canvas, device, format);
  const module = device.createShaderModule({ code: shader(width, height) });
  const pipeline = (entryPoint, target) => device.createRenderPipelineAsync({
    layout: 'auto', vertex: { module, entryPoint: 'vertex' }, fragment: { module, entryPoint, targets: [{ format: target }] },
  });
  const [show, unpack, prepare] = await Promise.all([
    pipeline('show', format), pipeline('unpack', 'rgba8unorm'),
    device.createComputePipelineAsync({ layout: 'auto', compute: { module, entryPoint: 'prepare' } }),
  ]).catch(async (error) => {
    const info = await module.getCompilationInfo();
    throw new Error(info.messages.find(({ type }) => type === 'error')?.message ?? error.message);
  });
  const modelFrame = device.createTexture({ size: [width * 2, height * 2], format: 'rgba8unorm',
    usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.RENDER_ATTACHMENT });
  const shapeBuffer = device.createBuffer({ size: geometryValues.byteLength, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  device.lost.then(({ message }) => fail(Object.assign(new Error(message || 'WebGPU device lost'), { code: 'gpuLost' })));
  device.addEventListener('uncapturederror', (event) => fail(event.error.message));
  return { device, context, show, prepare, unpack, shapeBuffer, format, inputBytes: width * height * 6, modelView: modelFrame.createView(),
    sampler: device.createSampler({ magFilter: 'linear', minFilter: 'linear' }), sources: [null, null] };
}

// Tune messages can arrive before renderer creation or during model loading.
async function syncGenerator() {
  const target = renderer;
  if (!target) return;
  if (!frameGen) {
    target.fg?.destroy();
    target.fg = undefined;
    return;
  }
  if (target.fg || target.loading || failed) return;
  target.loading = true;
  const url = (name) => new URL(name, location.href).href;
  try {
    const fg = await createFrameGen(target.device, target.format, target.format,
      { rife: url('rife.js'), json: url('models/rife.json'), bin: url('models/rife.bin') });
    if (frameGen && !failed && target === renderer) target.fg = fg;
    else fg.destroy();
  } catch (error) {
    if (frameGen && !failed) port?.postMessage({ type: 'fgError', message: String(error?.message || error).slice(0, 180) });
  } finally { target.loading = false; }
}

function sourceFor(index, width, height) {
  const { device, show, sampler, modelView, shapeBuffer, sources } = renderer;
  const previous = sources[index];
  if (previous && previous.texture.width === width && previous.texture.height === height) return previous;
  previous?.texture.destroy();
  const texture = device.createTexture({ size: [width, height], format: 'rgba8unorm',
    usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.RENDER_ATTACHMENT });
  // Both passes need the same decoded source, including when repainting a paused frame.
  const bindings = [{ binding: 0, resource: texture.createView() }, { binding: 1, resource: sampler }];
  const group = device.createBindGroup({ layout: show.getBindGroupLayout(0), entries: [
    ...bindings, { binding: 4, resource: modelView }, { binding: 5, resource: { buffer: shapeBuffer } },
  ] });
  return sources[index] = { texture, bindings, group };
}

function draw(encoder, view, pipeline, group) {
  const pass = encoder.beginRenderPass({ colorAttachments: [{ view, loadOp: 'clear', storeOp: 'store' }] });
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, group);
  pass.draw(3);
  pass.end();
}

function writeGeometry(shape) {
  geometryValues[0] = shape.x;
  geometryValues[1] = shape.y;
  geometryValues[2] = shape.width;
  geometryValues[3] = shape.height;
  geometryValues[4] = Number(shape.transpose);
  renderer.device.queue.writeBuffer(renderer.shapeBuffer, 0, geometryValues);
}

function paint(encoder, source, shape) {
  const { context, show } = renderer;
  writeGeometry(shape);
  if (canvas.width !== shape.outputWidth) canvas.width = shape.outputWidth;
  if (canvas.height !== shape.outputHeight) canvas.height = shape.outputHeight;
  draw(encoder, context.getCurrentTexture().createView(), show, source.group);
}

// Why the NPU is not available, so the badge can say it in the user's language.
function npuRefusal(error) {
  if (!navigator.ml || !globalThis.MLGraphBuilder) return 'missing';
  // Only the browser's own wording counts: a graph that fails to build is not a blocked feature.
  return /access to the webnn api is blocked|blocked by permissions policy/i.test(String(error?.message || error)) ? 'blocked' : '';
}

function fail(error, npu = '') {
  clearTimeout(sampleTimer);
  if (failed) return;
  failed = true;
  pending?.bitmap.close();
  pending = null;
  port?.postMessage({ type: 'error', message: String(error?.message || error).slice(0, 180), code: error?.code ?? '', npu });
}

function prepareFrame(buffer, source, shape) {
  const { device, prepare, readback, inputBytes, shapeBuffer } = renderer;
  const group = device.createBindGroup({ layout: prepare.getBindGroupLayout(0), entries: [
    ...source.bindings, { binding: 2, resource: { buffer } }, { binding: 5, resource: { buffer: shapeBuffer } },
  ] });
  writeGeometry(shape);
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(prepare);
  pass.setBindGroup(0, group);
  pass.dispatchWorkgroups(Math.ceil(preset.width / 16), Math.ceil(preset.height / 8));
  pass.end();
  if (readback) encoder.copyBufferToBuffer(buffer, 0, readback, 0, inputBytes);
  device.queue.submit([encoder.finish()]);
}

async function inferFrame(frame, source, shape) {
  if (restorer.borrowInput) {
    const input = restorer.borrowInput();
    try { prepareFrame(input, source, shape); } finally { input.destroy(); }
    return restorer.dispatch();
  }
  const { device, input, readback, output } = renderer;
  prepareFrame(input, source, shape);
  await readback.mapAsync(GPUMapMode.READ);
  let task;
  try {
    if (frame.epoch !== epoch || failed) return null;
    task = restorer.infer(new Float16Array(readback.getMappedRange()));
  } finally {
    readback.unmap();
  }
  const values = await task;
  if (frame.epoch !== epoch || failed) return null;
  device.queue.writeBuffer(output, 0, values);
  return output;
}

async function restoreNext() {
  if (failed || busy || !pending) return;
  const now = performance.now();
  if (!pending.paused && now < nextSample - 4) {
    // A slightly early frame must not have to wait for the next arrival.
    sampleTimer ??= setTimeout(() => {
      sampleTimer = undefined;
      void restoreNext();
    }, Math.ceil(nextSample - now));
    return;
  }
  clearTimeout(sampleTimer);
  sampleTimer = undefined;
  const frame = pending;
  pending = null;
  busy = true;
  nextSample = now - nextSample > INTERVAL ? now + INTERVAL : nextSample + INTERVAL;
  const index = displayed ? 1 - displayed.index : 0;
  const { device, unpack, modelView } = renderer;
  let output;
  try {
    const { bitmap } = frame;
    let source;
    const shape = geometry(preset, frame.displayWidth, frame.displayHeight);
    try {
      const { width, height } = bitmap;
      if (width * height > 1280 * 720 || Math.max(width, height) > 1280) throw Object.assign(new Error('This video format is unsupported'), { code: 'format' });
      source = sourceFor(index, width, height);
      device.queue.copyExternalImageToTexture({ source: bitmap }, { texture: source.texture }, [width, height]);
    } finally {
      bitmap.close();
    }
    output = await inferFrame(frame, source, shape);
    if (!output || frame.epoch !== epoch || failed || pending?.paused) return;
    if (!frame.paused && (performance.now() - now > MAX_DELAY ||
        (pending && Math.abs(pending.timestamp - frame.timestamp) > MAX_DELAY * 1000))) {
      port.postMessage({ type: 'late', epoch, elapsed: performance.now() - now });
      return;
    }
    const group = device.createBindGroup({ layout: unpack.getBindGroupLayout(0), entries: [{ binding: 3, resource: { buffer: output } }] });
    const encoder = device.createCommandEncoder();
    draw(encoder, modelView, unpack, group);
    if (fgActive() && !frame.paused) {
      writeGeometry(shape);
      renderer.fg.renderFrame(encoder, shape.outputWidth, shape.outputHeight, frame.timestamp / 1e6,
        performance.now(), view => draw(encoder, view, renderer.show, source.group));
      scheduleDisplay();
    } else {
      paint(encoder, source, shape);
      device.queue.submit([encoder.finish()]);
      renderer.context.finish();
      renderer.fg?.reset();
    }
    displayed = { index, shape, paused: frame.paused, at: performance.now(), playbackRate: frame.playbackRate };
    port.postMessage({ type: 'presented', epoch, id: frame.id, elapsed: performance.now() - now });
  } catch (error) {
    fail(error);
  } finally {
    if (output && restorer.borrowInput) output.destroy();
    busy = false;
    void restoreNext();
  }
}

function receive({ data }) {
  if (data?.type === 'reset') {
    clearTimeout(sampleTimer);
    sampleTimer = undefined;
    epoch = data.epoch;
    pending?.bitmap.close();
    pending = displayed = null;
    nextSample = -Infinity;
    fgDrawn = 0;
    fgSince = performance.now();
    renderer?.fg?.reset();
    return;
  }
  if (data?.type === 'tune') {
    renderer.context.tune(data.videoHdr, data.hdrSteps);
    port.postMessage({type:'range',hdr:renderer.context.active});
    const generate = data.frameGen === true;
    if (generate !== frameGen) renderer?.fg?.reset();
    frameGen = generate;
    void syncGenerator();
    // Live playback picks up uniforms on the next draw. An extra direct
    // draw here would interrupt the interpolated motion while dragging.
    if (displayed && !failed && (displayed.paused || !fgActive())) {
      const { device, sources } = renderer;
      const encoder = device.createCommandEncoder();
      paint(encoder, sources[displayed.index], displayed.shape);
      device.queue.submit([encoder.finish()]);
      renderer.context.finish();
    }
    return;
  }
  const bitmap = data?.bitmap;
  if (!(bitmap instanceof ImageBitmap)) return;
  if (failed || data.type !== 'frame' || data.epoch !== epoch) { bitmap.close(); return; }
  if (!fits(preset, data.displayWidth, data.displayHeight)) {
    bitmap.close();
    port.postMessage({ type: 'accepted', epoch, id: data.id });
    return;
  }
  pending?.bitmap.close();
  pending = data;
  port.postMessage({ type: 'accepted', epoch, id: data.id });
  void restoreNext();
}

async function connect(event) {
  if (port || event.source !== window.parent || event.data?.type !== 'gh-vsr-port' || !event.ports[0]) return;
  preset = byId(event.data.preset);
  if (!preset) return;
  port = event.ports[0];
  port.onmessageerror = () => fail(Object.assign(new Error('Frame transfer failed'), { code: 'transfer' }));
  window.removeEventListener('message', connect);
  const startup = (phase) => port.postMessage({ type: 'startup', phase });
  let npu = '';
  try {
    startup('gpu');
    renderer = await createRenderer();
    void syncGenerator();
    startup('npu');
    try {
      restorer = await createLiveAction(preset.width, preset.height, renderer.device, startup);
    } catch (error) {
      npu = npuRefusal(error);
      throw error;
    }
    if (failed) return;
    restorer.lost?.then(() => fail(Object.assign(new Error('NPU context lost'), { code: 'npuLost' })));
    startup('first');
    if (restorer.borrowInput) {
      (await restorer.dispatch()).destroy();
    } else {
      const { device, inputBytes } = renderer;
      renderer.input = device.createBuffer({ size: inputBytes, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
      renderer.readback = device.createBuffer({ size: inputBytes, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      renderer.output = device.createBuffer({ size: inputBytes * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
      await restorer.infer(new Float16Array(inputBytes / 2));
    }
    port.onmessage = receive;
    port.postMessage({ type: 'ready' });
  } catch (error) {
    fail(error, npu);
  }
}

// Every display refresh: the generated frame for this moment (only while frame generation is on).
const displayRate = globalThis.grandHonorPresets.displayRate();
let scheduled = false;
function scheduleDisplay() {
  if (scheduled) return;
  scheduled = true;
  requestAnimationFrame(displayLoop);
}
function displayLoop(now) {
  scheduled = false;
  if (!fgActive() || failed || !renderer.fg.count || !displayed || displayed.paused ||
      now - displayed.at > 200) return;
  if (renderer.fg.present(renderer.context, canvas, now, displayRate(now), displayed.playbackRate)) {
    renderer.context.finish();
    fgDrawn++;
  }
  if (now - fgSince >= 1000) {
    port?.postMessage({ type: 'fg', drawn: fgActive() ? fgDrawn * 1000 / (now - fgSince) : 0, engine: renderer?.fg?.engine ?? '' });
    fgDrawn = 0;
    fgSince = now;
  }
  scheduleDisplay();
}

window.addEventListener('message', connect);
