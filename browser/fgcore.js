// Frame generation core (WebGPU), shared by the page script (framegen.js, frames from a <video>)
// and the NPU renderer (overlay.js, upscaled frames). Per frame: a ring of three frames and a
// 1/4-size luma copy; per pair: RIFE motion or fallback block motion with a 3x3
// median of the field and a scene-cut sum; per display refresh: warp both frames to the phase
// and blend, falling back to the nearer frame where they disagree.
const Q = 4;        // luma copy is 1/Q of the frame size
const BLOCK = 4;    // motion block in luma pixels (16x16 frame pixels)
const RADIUS = 8;   // half-vector search range in luma pixels (+-64 frame pixels per frame)
const SHADERS = /* wgsl */ `
struct Params { src: vec2u, luma: vec2u, grid: vec2u, phase: f32, cut: f32, work: vec2u, workPad: vec2u };
@group(0) @binding(0) var<uniform> P: Params;

// --- copy the video frame into our texture ---
@group(1) @binding(0) var video: texture_external;
@group(1) @binding(1) var smp: sampler;
struct V { @builtin(position) pos: vec4f, @location(0) uv: vec2f };
@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
return V(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}
@fragment fn copy(v: V) -> @location(0) vec4f { return textureSampleBaseClampToEdge(video, smp, v.uv); }

// --- 1/4 size luma ---
@group(1) @binding(2) var frame: texture_2d<f32>;
@group(1) @binding(3) var luma: texture_storage_2d<r32float, write>;
@compute @workgroup_size(8, 8) fn downsample(@builtin(global_invocation_id) id: vec3u) {
if (any(id.xy >= P.luma)) { return; }
var s = 0.0;
for (var y = 0u; y < ${Q}u; y++) { for (var x = 0u; x < ${Q}u; x++) {
  let p = min(id.xy * ${Q}u + vec2u(x, y), P.src - 1u);
  s += dot(textureLoad(frame, p, 0).rgb, vec3f(0.2126, 0.7152, 0.0722));
} }
textureStore(luma, id.xy, vec4f(s / ${Q * Q}.0, 0, 0, 0));
}

// --- symmetric motion search: block at p matches prev(p - h) with cur(p + h) ---
@group(1) @binding(4) var lumaA: texture_2d<f32>;
@group(1) @binding(5) var lumaB: texture_2d<f32>;
@group(1) @binding(6) var<storage, read_write> field: array<vec4f>;   // half-vector (luma px), cost, flat
@group(1) @binding(7) var<storage, read_write> total: array<atomic<u32>>;
fn lum(t: texture_2d<f32>, p: vec2i) -> f32 { return textureLoad(t, clamp(p, vec2i(0), vec2i(P.luma) - 1), 0).r; }
fn cost(base: vec2i, h: vec2i) -> f32 {
var s = 0.0;
for (var y = 0; y < ${BLOCK}; y++) { for (var x = 0; x < ${BLOCK}; x++) {
  let p = base + vec2i(x, y);
  s += abs(lum(lumaA, p - h) - lum(lumaB, p + h));
} }
return s + 0.002 * f32(abs(h.x) + abs(h.y)); // prefer small motion where the picture is flat
}
fn countChanges(base: vec2i) -> f32 {
var distance = 0.0;
// A small one-sided change (e.g. glyphs appearing) has no displaced
// counterpart. Count both signs in the existing scene analysis pass.
var brighter = 0u; var darker = 0u;
var paper = vec2u(0); var ink = vec2u(0);
for (var y = 0; y < ${BLOCK}; y++) { for (var x = 0; x < ${BLOCK}; x++) {
  let p = base + vec2i(x, y);
  let pair = vec2f(lum(lumaA, p), lum(lumaB, p));
  paper += vec2u(pair > vec2f(0.975));
  ink += vec2u((pair > vec2f(0.35)) & (pair < vec2f(0.88)));
  let d = pair.y - pair.x;
  distance += abs(d);
  brighter += u32(d > 0.035);
  darker += u32(d < -0.035);
} }
// Small dark strokes interspersed with white in either endpoint.
// Two 16-bit counts fit the 4K working limit (16x16 tiles).
let strokes = any((paper >= vec2u(6)) & (ink >= vec2u(2)));
let blank = any(paper >= vec2u(14));
if (blank || strokes) { atomicAdd(&total[3], (u32(blank) << 16u) + u32(strokes)); }
if (brighter != 0u) { atomicAdd(&total[1], brighter); }
if (darker != 0u) { atomicAdd(&total[2], darker); }
return distance;
}
@compute @workgroup_size(8, 8) fn search(@builtin(global_invocation_id) id: vec3u) {
if (any(id.xy >= P.grid)) { return; }
let base = vec2i(id.xy) * ${BLOCK};
var best = vec2i(0); var bestCost = countChanges(base);
for (var y = -${RADIUS}; y <= ${RADIUS}; y++) { for (var x = -${RADIUS}; x <= ${RADIUS}; x++) {
  let c = cost(base, vec2i(x, y));
  if (c < bestCost) { bestCost = c; best = vec2i(x, y); }
} }
// Sub-pixel: parabola through the neighbours of the best match on each axis.
let cx0 = cost(base, best - vec2i(1, 0)); let cx1 = cost(base, best + vec2i(1, 0));
let cy0 = cost(base, best - vec2i(0, 1)); let cy1 = cost(base, best + vec2i(0, 1));
let dx = select(0.0, clamp(0.5 * (cx0 - cx1) / (cx0 - 2.0 * bestCost + cx1), -0.5, 0.5), cx0 - 2.0 * bestCost + cx1 > 1e-4);
let dy = select(0.0, clamp(0.5 * (cy0 - cy1) / (cy0 - 2.0 * bestCost + cy1), -0.5, 0.5), cy0 - 2.0 * bestCost + cy1 > 1e-4);
let i = id.y * P.grid.x + id.x;
field[i] = vec4f(vec2f(best) + vec2f(dx, dy), bestCost, 0);
atomicAdd(&total[0], u32(bestCost * 64.0));
}

// --- consistent field (3-D recursive search style): each block picks, among its own full-search
// vector, its neighbours' vectors, its vector from the previous pair and zero, the one with the
// lowest cost plus a small penalty. Vectors then agree across blocks and over time, which is
// what stops moving edges from shimmering. ---
@group(1) @binding(8) var<storage, read> rough: array<vec4f>;
@group(1) @binding(14) var<storage, read> previous: array<vec4f>;
@group(1) @binding(15) var<storage, read_write> chosen: array<vec4f>;
fn lumf(t: texture_2d<f32>, p: vec2f) -> f32 {
let q = p - 0.5; let i = vec2i(floor(q)); let f = q - floor(q);
return mix(mix(lum(t, i), lum(t, i + vec2i(1, 0)), f.x), mix(lum(t, i + vec2i(0, 1)), lum(t, i + vec2i(1, 1)), f.x), f.y);
}
fn costF(base: vec2i, h: vec2f) -> f32 {
var s = 0.0;
for (var y = 0; y < ${BLOCK}; y++) { for (var x = 0; x < ${BLOCK}; x++) {
  let p = vec2f(base + vec2i(x, y)) + 0.5;
  s += abs(lumf(lumaA, p - h) - lumf(lumaB, p + h));
} }
return s;
}
@compute @workgroup_size(8, 8) fn pick(@builtin(global_invocation_id) id: vec3u) {
if (any(id.xy >= P.grid)) { return; }
let base = vec2i(id.xy) * ${BLOCK};
let i = id.y * P.grid.x + id.x;
let m = vec2i(P.grid) - 1;
let at = vec2i(id.xy);
var cands = array<vec2f, 7>(previous[i].xy, vec2f(0),
  rough[u32(at.y) * P.grid.x + u32(clamp(at.x - 1, 0, m.x))].xy, rough[u32(at.y) * P.grid.x + u32(clamp(at.x + 1, 0, m.x))].xy,
  rough[u32(clamp(at.y - 1, 0, m.y)) * P.grid.x + u32(at.x)].xy, rough[u32(clamp(at.y + 1, 0, m.y)) * P.grid.x + u32(at.x)].xy,
  rough[i].xy);
let penalty = array<f32, 7>(0.0, 0.02, 0.03, 0.03, 0.03, 0.03, 0.06);
var best = cands[0]; var bestRaw = costF(base, cands[0]); var bestScore = bestRaw + penalty[0];
for (var k = 1; k < 7; k++) {
  let c = costF(base, cands[k]);
  if (c + penalty[k] < bestScore) { bestScore = c + penalty[k]; bestRaw = c; best = cands[k]; }
}
chosen[i] = vec4f(best, bestRaw / ${BLOCK * BLOCK}.0, 0);
}

// --- 3x3 median of the field (per component) ---
@group(1) @binding(16) var<storage, read> picked: array<vec4f>;
@group(1) @binding(9) var<storage, read_write> smoothed: array<vec4f>;
fn med9(v: array<f32, 9>) -> f32 {
var a = v;
for (var i = 0; i < 5; i++) { for (var j = i + 1; j < 9; j++) { if (a[j] < a[i]) { let t = a[i]; a[i] = a[j]; a[j] = t; } } }
return a[4];
}
@compute @workgroup_size(8, 8) fn median(@builtin(global_invocation_id) id: vec3u) {
if (any(id.xy >= P.grid)) { return; }
var xs: array<f32, 9>; var ys: array<f32, 9>; var k = 0;
for (var y = -1; y <= 1; y++) { for (var x = -1; x <= 1; x++) {
  let q = clamp(vec2i(id.xy) + vec2i(x, y), vec2i(0), vec2i(P.grid) - 1);
  let f = picked[u32(q.y) * P.grid.x + u32(q.x)];
  xs[k] = f.x; ys[k] = f.y; k++;
} }
let i = id.y * P.grid.x + id.x;
smoothed[i] = vec4f(med9(xs), med9(ys), picked[i].z, 0);
}

// --- warp and blend for the display phase ---
@group(1) @binding(10) var frameA: texture_2d<f32>;
@group(1) @binding(11) var frameB: texture_2d<f32>;
@group(1) @binding(12) var<storage, read> motion: array<vec4f>;
@group(1) @binding(13) var lin: sampler;
// Bilinear over block centres: half-vector in frame pixels, and the match cost per pixel.
fn vectorAt(px: vec2f) -> vec3f {
let g = px / f32(${BLOCK * Q}) - 0.5;
let g0 = vec2i(floor(g)); let f = g - floor(g);
let m = vec2i(P.grid) - 1;
let a = motion[u32(clamp(g0.y, 0, m.y)) * P.grid.x + u32(clamp(g0.x, 0, m.x))].xyz;
let b = motion[u32(clamp(g0.y, 0, m.y)) * P.grid.x + u32(clamp(g0.x + 1, 0, m.x))].xyz;
let c = motion[u32(clamp(g0.y + 1, 0, m.y)) * P.grid.x + u32(clamp(g0.x, 0, m.x))].xyz;
let d = motion[u32(clamp(g0.y + 1, 0, m.y)) * P.grid.x + u32(clamp(g0.x + 1, 0, m.x))].xyz;
let v = mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
return vec3f(v.xy * f32(${Q}), v.z);
}
@fragment fn warp(v: V) -> @location(0) vec4f {
let t = P.phase;
let src = vec2f(P.src);
if (P.cut > 0.5) { return textureSampleLevel(frameB, lin, v.uv, 0); }
let px = v.uv * src;
let hv = vectorAt(px);
let h = hv.xy;
let a = textureSampleLevel(frameA, lin, (px - 2.0 * t * h) / src, 0);
let b = textureSampleLevel(frameB, lin, (px + 2.0 * (1.0 - t) * h) / src, 0);
// Occlusion: the two warped samples disagree, so lean on the nearer one (softly).
let differ = smoothstep(0.2, 0.45, length(a.rgb - b.rgb));
let warped = mix(mix(a, b, t), select(a, b, t >= 0.5), differ);
// Where the block match itself is poor, interpolating only adds shimmer: show the nearer real
// frame there instead (a repeat, like the video without frame generation).
let still = select(textureSampleLevel(frameA, lin, v.uv, 0), textureSampleLevel(frameB, lin, v.uv, 0), t >= 0.5);
let trust = 1.0 - smoothstep(0.035, 0.09, hv.z);
return vec4f(mix(still, warped, trust).rgb, 1);
}

// --- RIFE result: flows from t = 0.5 back to both frames and the blend mask, at the working size
// (picture in the top-left work.x x work.y of workPad), planar. Other phases scale the flows. ---
@group(1) @binding(17) var<storage, read> rflow: array<f32>;
@group(1) @binding(18) var<storage, read> rmask: array<f32>;
@group(1) @binding(19) var<storage, read> changes: array<u32>;
fn rs(buf: u32, c: u32, q: vec2f) -> f32 {
  let lim = vec2f(P.work) - 1.0;
  let p = clamp(q, vec2f(0), lim);
  let i0 = vec2u(floor(p)); let i1 = min(i0 + 1u, vec2u(lim)); let f = p - floor(p);
  let plane = P.workPad.x * P.workPad.y; let w = P.workPad.x;
  var v00: f32; var v10: f32; var v01: f32; var v11: f32;
  if (buf == 0u) {
    v00 = rflow[c * plane + i0.y * w + i0.x]; v10 = rflow[c * plane + i0.y * w + i1.x];
    v01 = rflow[c * plane + i1.y * w + i0.x]; v11 = rflow[c * plane + i1.y * w + i1.x];
  } else {
    v00 = rmask[i0.y * w + i0.x]; v10 = rmask[i0.y * w + i1.x]; v01 = rmask[i1.y * w + i0.x]; v11 = rmask[i1.y * w + i1.x];
  }
  return mix(mix(v00, v10, f.x), mix(v01, v11, f.x), f.y);
}
// Score a moving scene at the displacement RIFE already computed. Using
// unaligned brightness alone can mistake a camera pan for a hard cut.
@compute @workgroup_size(8, 8) fn scoreRife(@builtin(global_invocation_id) id: vec3u) {
  if (any(id.xy >= P.grid)) { return; }
  let base = vec2i(id.xy) * ${BLOCK};
  var score = countChanges(base);
  if (score > 0.035) {
    // Restrict the extra stroke search to changed tiles and their borders.
    for (var y=-1;y<=1;y++) { for (var x=-1;x<=1;x++) {
      let tile=vec2i(id.xy)+vec2i(x,y);
      if(all(tile>=vec2i(0)) && all(tile<vec2i(P.grid))) {
        atomicStore(&total[4u+u32(tile.y)*P.grid.x+u32(tile.x)],1u);
      }
    }}
  }
  if (score >= 0.02 * ${BLOCK * BLOCK}.0) {
    let scale = vec2f(P.work) / vec2f(P.luma);
    let q = (vec2f(base) + ${BLOCK/2}.0) * scale - 0.5;
    let a = vec2f(rs(0u, 0u, q), rs(0u, 1u, q));
    let b = vec2f(rs(0u, 2u, q), rs(0u, 3u, q));
    let shift = vec2i(round((b - a) * 0.5 / scale));
    score = min(score, cost(base, shift));
  }
  atomicAdd(&total[0], u32(score * 64.0));
}
// A high-contrast straight edge may have almost no texture to track.
// Verify both ends of a short changed strip before using its exact width.
fn edgeTranslation(uv:vec2f, axis:vec2f, ua:vec3f, ub:vec3f, t:f32) -> vec4f {
  let step = axis / vec2f(P.src);
  var ends = vec2f(0);
  for (var side=0;side<2;side++) {
    let direction = select(-1.0,1.0,side==1);
    // At 20 fps a fast pan can cross more than twelve pixels per pair.
    // Stop at the first colour mismatch or the end of the changed strip.
    for (var i=1;i<=20;i++) {
      let site = uv + step*(direction*f32(i));
      let a = textureSampleLevel(frameA,lin,site,0).rgb;
      let b = textureSampleLevel(frameB,lin,site,0).rgb;
      if (length(a-b)<0.06) {
        if (min(length(a-ua),length(a-ub))>0.08) { return vec4f(0); }
        ends[side]=select(-1.0,1.0,length(a-ua)<length(a-ub))*f32(i);
        break;
      }
      if (length(a-ua)+length(b-ub)>0.15) { return vec4f(0); }
    }
    if (ends[side]==0.0) { return vec4f(0); }
  }
  if (ends.x*ends.y>=0.0) { return vec4f(0); }
  let shift=step*sign(ends.y)*(abs(ends.x)+abs(ends.y)-1.0);
  let a = textureSampleLevel(frameA,lin,uv-shift*t,0).rgb;
  let b = textureSampleLevel(frameB,lin,uv+shift*(1.0-t),0).rgb;
  return vec4f((a+b)*0.5,select(0.0,1.0,length(a-b)<0.08));
}
// A narrow stroke can move farther than its own width. Both endpoints
// then show background where the intermediate stroke should be.
fn stroke(uv:vec2f, axis:vec2f, t:f32) -> vec4f {
  let step = axis / vec2f(P.src);
  var delta = 0.0;
  var count = vec2f(0);
  var color = vec3f(0);
  for (var i=-7;i<=7;i++) {
    let site = uv+step*f32(i);
    let a = textureSampleLevel(frameA,lin,site,0).rgb;
    let b = textureSampleLevel(frameB,lin,site,0).rgb;
    let d = dot(a-b,vec3f(0.2126,0.7152,0.0722));
    if (abs(d)<0.45) { continue; }
    if (abs(i)==7) { return vec4f(0); }
    let bright = select(b,a,d>0.0);
    if (count.x+count.y>0.0 && length(color-bright)>0.1) { return vec4f(0); }
    color=bright;
    delta-=sign(d)*f32(i);
    count+=select(vec2f(0,1),vec2f(1,0),d>0.0);
  }
  if (count.x<1 || count.x>3 || count.x!=count.y) { return vec4f(0); }
  let background=textureSampleLevel(frameA,lin,uv+step*7.0,0).rgb;
  let shift=step*delta/count.x*select(1.0,-1.0,length(background-color)<0.1);
  let a = textureSampleLevel(frameA,lin,uv-shift*t,0).rgb;
  let b = textureSampleLevel(frameB,lin,uv+shift*(1.0-t),0).rgb;
  if(length(a-b)>0.08){return vec4f(0);}
  return vec4f((a+b)*0.5,1);
}
@fragment fn warpRife(v: V) -> @location(0) vec4f {
  let t = P.phase;
  let changed = changes[1] + changes[2];
  let reveal = changed > 0u && changed * 100u < P.luma.x * P.luma.y &&
    min(changes[1], changes[2]) * 20u < changed;
  let cut = f32(changes[0]) > 0.12 * 64.0 * ${BLOCK * BLOCK}.0 * f32(P.grid.x * P.grid.y);
  // Do not bend rows of glyphs during a full-page reveal or zoom.
  // Keep the nearest real frame until the dense page leaves the pair.
  let tiles = P.grid.x * P.grid.y;
  let documentPage = tiles < 65536u && (changes[3] & 65535u) * 25u > tiles &&
    (changes[3] >> 16u) * 5u > tiles;
  if (cut || reveal || documentPage || t == 0.0 || t == 1.0) {
    return select(textureSampleLevel(frameA, lin, v.uv, 0), textureSampleLevel(frameB, lin, v.uv, 0), t >= 0.5);
  }
  let pic = vec2f(P.work);
  var q = v.uv * pic - 0.5;
  var f0 = vec2f(rs(0u, 0u, q), rs(0u, 1u, q));
  var f1 = vec2f(rs(0u, 2u, q), rs(0u, 3u, q));
  // RIFE predicts at the midpoint. Follow the moving surface back to that
  // coordinate before sampling motion and occlusion at a different phase.
  if (t != 0.5) {
    // Subpixel camera pans must not flip the flow lookup on and off.
    q += (0.5 - t) * (f1 - f0) * smoothstep(0.25, 1.25, length(f1 - f0));
    f0 = vec2f(rs(0u, 0u, q), rs(0u, 1u, q));
    f1 = vec2f(rs(0u, 2u, q), rs(0u, 3u, q));
  }
  // Dead zone: shifts under about half a pixel are the network's noise on still content. Left
  // in, they would move still text by fractions of a pixel and soften it on every generated
  // frame, which reads as flicker at 120 Hz.
  let gate = smoothstep(0.2, 0.6, max(length(f0), length(f1)));
  f0 *= gate; f1 *= gate;
  // A translating edge should follow one trajectory. Suppress drift of
  // the estimated midpoint only where the two directions agree.
  let travel = f1 - f0;
  let agreement = 1.0 - smoothstep(0.15, 0.6, length(f0 + f1) / max(length(travel), 0.01));
  let drift = (f0 + f1) * (0.5 * agreement);
  f0 -= drift;
  f1 -= drift;
  let m = 1.0 / (1.0 + exp(-rs(1u, 0u, q)));
  let a = textureSampleLevel(frameA, lin, v.uv + f0 * (2.0 * t) / pic, 0);
  let b = textureSampleLevel(frameB, lin, v.uv + f1 * (2.0 * (1.0 - t)) / pic, 0);
  // Weight of frame A: 1 at t = 0, the network's mask at 0.5, 0 at t = 1.
  let w0 = select(mix(m, 0.0, (t - 0.5) * 2.0), mix(1.0, m, t * 2.0), t < 0.5);
  let moving = mix(b.rgb, a.rgb, w0);
  // Protect fixed details, but allow a moving line to cross an otherwise unchanged pixel.
  let ua = textureSampleLevel(frameA, lin, v.uv, 0).rgb;
  let ub = textureSampleLevel(frameB, lin, v.uv, 0).rgb;
  // A small compression change on a stationary stroke must not pull in a
  // neighbouring pixel. Measure the largest channel change, independent of hue.
  let delta = abs(ua - ub);
  let change = max(delta.r, max(delta.g, delta.b));
  let tile = min(vec2u(v.uv*vec2f(P.src))/16u,P.grid-1u);
  if (changed>0u && changed*24u < P.luma.x*P.luma.y && changes[4u+tile.y*P.grid.x+tile.x]!=0u &&
      (change>0.45 || length(moving-ua)>0.04 || length(travel)>0.8)) {
    let axis=select(vec2f(1,0),vec2f(0,1),abs(travel.y)>abs(travel.x));
    let line=stroke(v.uv,axis,t);
    if(line.a>0.5){return line;}
  }
  if (change>0.45 && changed*12u < P.luma.x*P.luma.y) {
    let axis=select(vec2f(1,0),vec2f(0,1),abs(travel.y)>abs(travel.x));
    let edge=edgeTranslation(v.uv,axis,ua,ub,t);
    if (edge.a>0.5) { return edge; }
    let crossEdge=edgeTranslation(v.uv,axis.yx,ua,ub,t);
    if (crossEdge.a>0.5) { return crossEdge; }
  }
  var motion = smoothstep(0.045, 0.105, change);
  // Only test the displaced sites when the warp would change a stationary pixel.
  // A real stroke moves away from at least one site; a fixed caption does not.
  if (motion < 1.0 && length(moving - ua) > 0.04 && min(length(f0), length(f1)) > 0.25) {
    let oldAtB = textureSampleLevel(frameA, lin, v.uv + f1 * (2.0 * (1.0 - t)) / pic, 0).rgb;
    let newAtA = textureSampleLevel(frameB, lin, v.uv + f0 * (2.0 * t) / pic, 0).rgb;
    let displacement = max(length(oldAtB - b.rgb), length(newAtA - a.rgb));
    motion = max(motion, smoothstep(0.055, 0.14, displacement));
  }
  // Foliage and fine textures: suppress displacements which disagree in
  // both directions. Keep coherent motion and the original endpoints.
  let mismatch = length(a.rgb-b.rgb);
  let uncertain = (1.0-agreement) * smoothstep(0.035,0.18,mismatch)
    * (1.0-smoothstep(0.6,2.0,length(travel)));
  let stable = mix(ua,ub,t);
  let result = mix(mix(ub, ua, w0), moving, motion);
  let base = mix(result,stable,uncertain*3.0*t*(1.0-t));
  // Fractional sampling and blending both attenuate fine texture. Recover
  // only the shared high frequencies at the two motion-compensated sites.
  let u = v.uv + f0 * (2.0 * t) / pic;
  let w = v.uv + f1 * (2.0 * (1.0-t)) / pic;
  // A fixed bright caption must not follow the motion of the scene behind it.
  // Test both real frames at the same position, including the displaced sites
  // so a letter cannot be copied a second time into the moving background.
  let ink = min(ua,ub);
  if (min(ink.r,min(ink.g,ink.b)) > 0.72 && change < 0.12) {
    return vec4f(stable,1);
  }
  if (min(moving.r,min(moving.g,moving.b)) > 0.57 &&
      length(moving-stable)>0.12 && length(travel)>0.6) {
    let atA = textureSampleLevel(frameB,lin,u,0).rgb;
    let atB = textureSampleLevel(frameA,lin,w,0).rgb;
    let fixedA = min(a.rgb,atA);
    let fixedB = min(b.rgb,atB);
    if ((min(fixedA.r,min(fixedA.g,fixedA.b))>0.72 && length(a.rgb-atA)<0.14) ||
        (min(fixedB.r,min(fixedB.g,fixedB.b))>0.72 && length(b.rgb-atB)<0.14)) {
      return vec4f(stable,1);
    }
  }
  let dx = vec2f(1.0 / f32(P.src.x),0);
  let dy = vec2f(0,1.0 / f32(P.src.y));
  let luma = vec3f(0.2126,0.7152,0.0722);
  let da = dot(luma,a.rgb - 0.25 * (
    textureSampleLevel(frameA,lin,u+dx,0).rgb + textureSampleLevel(frameA,lin,u-dx,0).rgb +
    textureSampleLevel(frameA,lin,u+dy,0).rgb + textureSampleLevel(frameA,lin,u-dy,0).rgb));
  let db = dot(luma,b.rgb - 0.25 * (
    textureSampleLevel(frameB,lin,w+dx,0).rgb + textureSampleLevel(frameB,lin,w-dx,0).rgb +
    textureSampleLevel(frameB,lin,w+dy,0).rgb + textureSampleLevel(frameB,lin,w-dy,0).rgb));
  let band = mix(db,da,w0);
  let gain = smoothstep(0.001,0.026,change) * (1.0-smoothstep(0.05,0.14,max(abs(da),abs(db)))) *
    (1.0-smoothstep(0.09,0.3,mismatch)) * (1.0-uncertain);
  let detail = clamp(band*1.12,-0.064,0.064)*gain;
  return vec4f(clamp(base+vec3f(detail),vec3f(0),vec3f(1)),1);
}
`;

const group = (dev, pipeline, index, entries) => dev.createBindGroup({ layout: pipeline.getBindGroupLayout(index), entries });

/**
 * Frame generation on one WebGPU device. `ringFormat` is the format of the frames it keeps
 * (rgba8unorm for video copied from a <video>, or the format of a texture handed to it), and
 * `outputFormat` the canvas format it draws into.
 */
// RIFE (rife.js) when its weights load; the block search otherwise. `urls` holds the addresses
// of the three web-accessible files, resolved by the caller: with `use_dynamic_url` in the
// manifest they are served from a per-session host that neither chrome.runtime.getURL('') nor a
// module's own import.meta.url reports.
// Working area of the flow network (768 x 432 for 16:9; portrait video gets the same area,
// not the same width), with RIFE "scale" 0.5 on top.
const RIFE_AREA = 768 * 432;
// A new input frame must not restart the output clock between two display ticks.
export function outputTick(now, rate) { return Math.floor(now * rate / 1000 + 1e-6); }

// One original and at most one RIFE midpoint per decoded pair. A fast display
// holds the midpoint until the next pair instead of requesting more warps.
export function doublePhase(a, b, now, hz, speed = 1) {
  const span = (b.media - a.media) * 1000 / speed;
  const refresh = 1000 / hz;
  if (!(span >= 1.96 * refresh && span < 200)) return 1;
  return now - b.display + .35 * refresh >= span / 2 ? .5 : 0;
}

// Pace the pair on a single output clock. Correct arrival jitter gradually,
// never extrapolate past the newest real picture or queue old frames.
export function pairPhase(a, b, now, frameRate, speed, previous, clock) {
  const scale = 1000 / Math.max(0.1, speed);
  const duration = (b.media - a.media) * scale;
  if (!(duration > 4 && duration < 200)) return 1;
  const step = 1000 / frameRate;
  // Carry fractional progress across pairs. At 24→60 a pair spans 2.5
  // refreshes, so the next pair must sometimes start at phase 0.2.
  if (previous?.rate === frameRate && previous.speed === speed) {
    const ticks = previous.time === undefined ? outputTick(now, frameRate) - previous.tick :
      Math.round((now - previous.time) / step);
    const next = (previous.media - a.media) * scale + ticks * step;
    if (ticks > 0 && ticks <= 4 && next >= -0.01 && next <= duration + 0.01 &&
        Math.abs(next - (now - b.display)) <= step + 1)
      return Math.max(0, Math.min(1, next / duration));
  }
  const slot = Math.max(0, Math.floor((now - b.display) / step + 0.25));
  if (clock) {
    const elapsed = Math.max(0, now - clock.start);
    return Math.min(1, elapsed / clock.period);
  }
  let elapsed = slot * step;
  const jitter = Math.abs((b.display - a.display) - duration);
  if (jitter > 1 && previous && previous.rate === frameRate && previous.speed === speed) {
    const ticks = outputTick(now, frameRate) - previous.tick;
    const ahead = (previous.media - a.media) * scale + ticks * step;
    if (ticks > 0 && ticks <= 4 && Math.abs(ahead - elapsed) < 50) {
      const limit = Math.min(duration * 0.25, step * 0.5);
      elapsed += Math.max(-limit, Math.min(limit, ahead - elapsed));
    }
  }
  return Math.min(1, Math.max(0, elapsed / duration));
}

// Five distinct picture intervals cover the 50-in-60 cadence. Ten cover
// both 24-in-60 and 50-in-60. Keep timestamps only, not additional pictures.
export function updateClock(history, frame, speed) {
  const scale = 1000 / Math.max(0.1, speed);
  const last = history.at(-1);
  const dt = last && (frame.media - last.media) * scale;
  if (last && (!(dt > 4 && dt < 100) || last.speed !== speed ||
      Math.abs(frame.display - last.display - dt) > 80)) history.length = 0;
  history.push({media:frame.media, display:frame.display, speed});
  if (history.length > 11) history.shift();
  if (history.length < 3) return;
  const n = history.length - 1;
  const period = (frame.media - history[0].media) * scale / n;
  // Anchor to the media timeline. Bound corrections so that one late
  // inference cannot delay subsequent pairs or skip a whole new pair.
  let offset = 0;
  for (const sample of history)
    offset += sample.display - frame.display + (frame.media - sample.media) * scale;
  const limit = Math.min(8, period * 0.25);
  return {period, start:frame.display + Math.max(-limit, Math.min(limit, offset / history.length))};
}

export async function createFrameGen(dev, ringFormat, outputFormat, urls) {
  const model = urls && import(urls.rife).then(m => m.createRife(dev, urls.json, urls.bin))
    .catch(error => { console.warn('GrandHonor: RIFE unavailable, using block motion', error); });
  const module = dev.createShaderModule({ code: SHADERS });
  // Submit compilation as one batch. Async pipeline creation reports shader errors.
  const render = (entryPoint, target) => dev.createRenderPipelineAsync({ layout: 'auto',
    vertex: { module, entryPoint: 'vs' }, fragment: { module, entryPoint, targets: [{ format: target }] } });
  const compute = (entryPoint) => dev.createComputePipelineAsync({ layout: 'auto', compute: { module, entryPoint } });
  const [copy, downsample, rife, warpRife, score] = await Promise.all([
    render('copy', ringFormat), compute('downsample'), model,
    urls && render('warpRife', outputFormat), urls && compute('scoreRife')]);
  const [warp, search, pickPass, median] = rife ? [null, score] : await Promise.all([
    render('warp', outputFormat), compute('search'), compute('pick'), compute('median')]);
  const sampler = dev.createSampler({ magFilter: 'linear', minFilter: 'linear' });
  const paramsBuffer = dev.createBuffer({ size: 48, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  const params = (pipeline) => group(dev, pipeline, 0, [{ binding: 0, resource: { buffer: paramsBuffer } }]);
  let res;

  function resources(w, h) {
    w = Math.max(16, Math.round(w / 4) * 4); h = Math.max(16, Math.round(h / 4) * 4);
    if (res && res.w === w && res.h === h) return res;
    res?.destroy();
    const lw = w / Q, lh = h / Q, gw = Math.ceil(lw / BLOCK), gh = Math.ceil(lh / BLOCK);
    const tex = (tw, th, format, usage) => dev.createTexture({ size: [tw, th], format, usage });
    const frames = [0, 1, 2].map(() => tex(w, h, ringFormat,
      GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_DST));
    const lumas = [0, 1, 2].map(() => tex(lw, lh, 'r32float', GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.STORAGE_BINDING));
    const rough = rife ? null : dev.createBuffer({ size: gw * gh * 16, usage: GPUBufferUsage.STORAGE });
    const smooth = rife ? null : dev.createBuffer({ size: gw * gh * 16, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
    const chosen = rife ? null : dev.createBuffer({ size: gw * gh * 16, usage: GPUBufferUsage.STORAGE });
    const previous = rife ? null : dev.createBuffer({ size: gw * gh * 16, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
    const total = dev.createBuffer({ size: 16 + (rife ? 4*gw*gh : 0), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST | GPUBufferUsage.COPY_SRC });
    res = { w, h, lw, lh, gw, gh, frames, lumas, rough, smooth, chosen, previous, total, slot: -1, count: 0, times: [], cut: 0,
      destroy() { [...frames, ...lumas].forEach((t) => t.destroy()); [rough, smooth, chosen, previous, total].forEach((b) => b?.destroy()); } };
    return res;
  }

  function writeParams(phase) {
    const data = new ArrayBuffer(48);
    const u = new Uint32Array(data), f = new Float32Array(data);
    u[0] = res.w; u[1] = res.h; u[2] = res.lw; u[3] = res.lh; u[4] = res.gw; u[5] = res.gh;
    f[6] = phase; f[7] = res.cut;
    const size = rife?.size;
    if (size) { u[8] = size.picW; u[9] = size.picH; u[10] = size.W; u[11] = size.H; }
    dev.queue.writeBuffer(paramsBuffer, 0, data);
  }

  // Luma of the new frame and, with a previous one, the motion field between them.
  function analyse(enc, slot) {
    if (rife) {
      const k = Math.min(1, Math.sqrt(RIFE_AREA / (res.w * res.h)));
      const workW = Math.max(64, Math.round(res.w * k)) & ~1;
      const workH = Math.max(64, Math.round(res.h * k)) & ~1;
      rife.frame(enc, slot, res.frames[slot], workW, workH, 0.5);
    }
    writeParams(0);
    const cp = enc.beginComputePass();
    cp.setPipeline(downsample);
    cp.setBindGroup(0, params(downsample));
    cp.setBindGroup(1, group(dev, downsample, 1, [{ binding: 2, resource: res.frames[slot].createView() }, { binding: 3, resource: res.lumas[slot].createView() }]));
    cp.dispatchWorkgroups(Math.ceil(res.lw / 8), Math.ceil(res.lh / 8));
    cp.end();
    const prev = res.slot;
    if (prev < 0) return false;
    enc.clearBuffer(res.total);
    if (rife) rife.pair(enc, prev, slot);
    const sp = enc.beginComputePass();
    sp.setPipeline(search);
    sp.setBindGroup(0, params(search));
    sp.setBindGroup(1, group(dev, search, 1, [{ binding: 4, resource: res.lumas[prev].createView() }, { binding: 5, resource: res.lumas[slot].createView() },
      ...(rife ? [{ binding: 17, resource: { buffer: rife.flow } }, { binding: 18, resource: { buffer: rife.mask } }]
               : [{ binding: 6, resource: { buffer: res.rough } }]), { binding: 7, resource: { buffer: res.total } }]));
    sp.dispatchWorkgroups(Math.ceil(res.gw / 8), Math.ceil(res.gh / 8));
    if (rife) {
      sp.end();
      return true;
    }
    sp.setPipeline(pickPass);
    sp.setBindGroup(0, params(pickPass));
    sp.setBindGroup(1, group(dev, pickPass, 1, [{ binding: 4, resource: res.lumas[prev].createView() }, { binding: 5, resource: res.lumas[slot].createView() },
      { binding: 8, resource: { buffer: res.rough } }, { binding: 14, resource: { buffer: res.previous } }, { binding: 15, resource: { buffer: res.chosen } }]));
    sp.dispatchWorkgroups(Math.ceil(res.gw / 8), Math.ceil(res.gh / 8));
    sp.setPipeline(median);
    sp.setBindGroup(0, params(median));
    sp.setBindGroup(1, group(dev, median, 1, [{ binding: 16, resource: { buffer: res.chosen } }, { binding: 9, resource: { buffer: res.smooth } }]));
    sp.dispatchWorkgroups(Math.ceil(res.gw / 8), Math.ceil(res.gh / 8));
    sp.end();
    // This pair's field is the next pair's temporal candidate.
    enc.copyBufferToBuffer(res.smooth, 0, res.previous, 0, res.gw * res.gh * 16);
    return true;
  }

  function finish(enc, slot, media, now, paired) {
    dev.queue.submit([enc.finish()]);
    res.slot = slot;
    res.count++;
    // `now` is the time of the rendering step the frame arrived in (or was made available):
    // the display loop measures the phase from it.
    res.times[slot] = { media, display: now };
    if (paired && !rife) void checkCut(res);
  }

  // Scene cut: a high average block cost means unrelated frames, so no blending.
  async function checkCut(r) {
    if (r.reading) return;
    r.reading = true;
    const read = dev.createBuffer({ size: 4, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
    try {
      const enc = dev.createCommandEncoder();
      enc.copyBufferToBuffer(r.total, 0, read, 0, 4);
      dev.queue.submit([enc.finish()]);
      await read.mapAsync(GPUMapMode.READ);
      const sum = new Uint32Array(read.getMappedRange())[0] / 64;
      read.unmap();
      r.cut = sum / (r.gw * r.gh * BLOCK * BLOCK) > 0.12 ? 1 : 0;
    } catch {} finally { read.destroy(); r.reading = false; }
  }

  return {
    get count() { return res?.count ?? 0; },
    get engine() { return rife ? 'RIFE' : 'blocks'; },
    /** A new frame of a <video>, copied through an external texture (throws for protected video). */
    ingestVideo(video, width, height, media, now) {
      resources(width, height);
      const slot = (res.slot + 1) % 3;
      let external;
      try { external = dev.importExternalTexture({ source: video }); }
      catch (e) { const error = new Error(`frame unavailable: ${e.message}`); error.blocked = true; throw error; }
      const enc = dev.createCommandEncoder();
      const pass = enc.beginRenderPass({ colorAttachments: [{ view: res.frames[slot].createView(), loadOp: 'clear', storeOp: 'store' }] });
      pass.setPipeline(copy);
      pass.setBindGroup(0, group(dev, copy, 0, []));
      pass.setBindGroup(1, group(dev, copy, 1, [{ binding: 0, resource: external }, { binding: 1, resource: sampler }]));
      pass.draw(3);
      pass.end();
      const paired = analyse(enc, slot);
      finish(enc, slot, media, now, paired);
    },
    /** Render into the next ring slot and submit once, including motion analysis. */
    renderFrame(enc, width, height, media, now, render) {
      resources(width, height);
      const slot = (res.slot + 1) % 3;
      render(res.frames[slot].createView());
      const paired = analyse(enc, slot);
      finish(enc, slot, media, now, paired);
    },
    /** A finished frame already on this device (same format as the ring). */
    ingestTexture(texture, width, height, media, now) {
      resources(width, height);
      const slot = (res.slot + 1) % 3;
      const enc = dev.createCommandEncoder();
      enc.copyTextureToTexture({ texture }, { texture: res.frames[slot] }, [Math.min(width, res.w), Math.min(height, res.h)]);
      const paired = analyse(enc, slot);
      finish(enc, slot, media, now, paired);
    },
    /**
     * Show A followed by its midpoint with B, or B alone when doubling cannot fit.
     * Returns false when there is nothing new to draw.
     */
    present(context, canvas, now, frameRate, playbackRate = 1) {
      if (!res || res.count < 1) return false;
      const b = res.slot, a = res.count >= 2 ? (b + 2) % 3 : b;
      const ta = res.times[a], tb = res.times[b];
      const desired = doublePhase(ta, tb, now, frameRate, playbackRate);
      // NPU completion is asynchronous. Keep the original even when the first
      // refresh is late. Missing a midpoint is preferable to dropping the input.
      const phase = tb.sent === undefined && desired === .5 ? 0 : desired;
      if (tb.sent !== undefined && !(tb.sent === 0 && phase === .5)) return false;
      tb.sent = phase;
      if (canvas.width !== res.w || canvas.height !== res.h) { canvas.width = res.w; canvas.height = res.h; }
      writeParams(phase);
      const enc = dev.createCommandEncoder();
      const pass = enc.beginRenderPass({ colorAttachments: [{ view: context.getCurrentTexture().createView(), loadOp: 'clear', storeOp: 'store' }] });
      // For the first frame both slots are identical and phase is 1.
      // warpRife returns the original before consulting the motion field.
      if (rife) {
        pass.setPipeline(warpRife);
        pass.setBindGroup(0, params(warpRife));
        pass.setBindGroup(1, group(dev, warpRife, 1, [{ binding: 10, resource: res.frames[a].createView() }, { binding: 11, resource: res.frames[b].createView() },
          { binding: 13, resource: sampler }, { binding: 17, resource: { buffer: rife.flow } }, { binding: 18, resource: { buffer: rife.mask } },
          { binding: 19, resource: { buffer: res.total } }]));
      } else {
        pass.setPipeline(warp);
        pass.setBindGroup(0, params(warp));
        pass.setBindGroup(1, group(dev, warp, 1, [{ binding: 10, resource: res.frames[a].createView() }, { binding: 11, resource: res.frames[b].createView() },
          { binding: 12, resource: { buffer: res.smooth } }, { binding: 13, resource: sampler }]));
      }
      pass.draw(3);
      pass.end();
      dev.queue.submit([enc.finish()]);
      return true;
    },
    /** Forget the frames (seek, pause, a new video): blending restarts from the next two. */
    reset() { if (res) { res.slot = -1; res.count = 0; res.cut = 0; } },
    destroy() { res?.destroy(); res = undefined; },
  };
}

async function createProbe(dev) {
 const module=dev.createShaderModule({code:`
 @group(0) @binding(0) var frame:texture_external;
 @group(0) @binding(1) var<storage,read_write> previous:array<u32>;
 @group(0) @binding(2) var<storage,read_write> total:atomic<u32>;
 @compute @workgroup_size(96) fn main(@builtin(global_invocation_id) id:vec3u){
    let pos=vec2u((vec2f(id.xy)+.5)*vec2f(textureDimensions(frame))/vec2f(96,54));
    let rgb=textureLoad(frame,pos).rgb;
    let k=id.x+id.y*96u;
    let current=pack4x8unorm(vec4f(rgb,1.));
    let last=previous[k];previous[k]=current;
    let d=abs(unpack4x8unorm(last)-unpack4x8unorm(current));
    atomicAdd(&total,u32(round(255.*(d.x+d.y+d.z))));
 }`});
 const pipe=await dev.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}});
 const previous=dev.createBuffer({size:96*54*4,usage:GPUBufferUsage.STORAGE});
 const total=dev.createBuffer({size:4,usage:GPUBufferUsage.STORAGE|GPUBufferUsage.COPY_SRC|GPUBufferUsage.COPY_DST});
 const pool=Array.from({length:3},()=>dev.createBuffer({size:4,usage:GPUBufferUsage.MAP_READ|GPUBufferUsage.COPY_DST}));
 return (video)=>{

   const dest=pool.pop();
   if(!dest)return null;
   const group=dev.createBindGroup({layout:pipe.getBindGroupLayout(0),entries:[
    {binding:0,resource:dev.importExternalTexture({source:video})},{binding:1,resource:{buffer:previous}},{binding:2,resource:{buffer:total}}
   ]});
   const enc=dev.createCommandEncoder();
   enc.clearBuffer(total);
   const p=enc.beginComputePass();p.setPipeline(pipe);p.setBindGroup(0,group);p.dispatchWorkgroups(1,54);p.end();
   enc.copyBufferToBuffer(total,0,dest,0,4);dev.queue.submit([enc.finish()]);
   const ready=dest.mapAsync(GPUMapMode.READ);

   return ready.then(()=>{
     const diff=new Uint32Array(dest.getMappedRange())[0]/(96*54*3);
     dest.unmap();pool.push(dest);
     return diff;
   });
 };
}

// Detect four distinct pictures in five 30 Hz slots. Only defer a predicted
// repeat after two matching cycles. Never discard an unverified picture.
export function filmCadence(dev, makeProbe = createProbe) {
  let sample, failed = false, epoch = 0, serial = 0, last = -Infinity;
  let previous, repeat, streak = 0, anchor, origin, interval, completed = 0;
  const queue = [];
  function reset() {
    epoch++;
    serial = completed = streak = 0;
    previous = repeat = anchor = origin = undefined;
    last = -Infinity;
    while (queue.length) queue.shift().frame.close();
  }
  // On a missed deadline preserve the source picture and abandon the prediction.
  // Seeks, suspension and source changes instead invalidate the entire queue.
  function fallback(ingest) {
    while (queue.length) {
      const item = queue.shift();
      try { ingest(item.frame, item.sourceTime, item.arrived); }
      finally { item.frame.close(); }
    }
    reset();
  }
  function flush(now, ingest) {
    if (!queue.length) return;
    if (failed || now - queue[0].due > 45) { fallback(ingest); return; }
    const item = queue[0];
    if (!item.ready || item.due > now + 1) return;
    queue.shift();
    try { ingest(item.frame, item.media, item.due); }
    finally { item.frame.close(); }
  }
  function push(video, media, now, speed, ingest) {
    const dt = media - last;
    if (failed || speed !== 1 || Math.abs(dt - 1/30) > .001) {
      if (serial || queue.length) fallback(ingest);
      last = media;
      return false;
    }
    last = media;
    if (!sample) {
      sample = makeProbe(dev).catch(() => { failed = true; });
      return false;
    }
    const id = ++serial, token = epoch;
    const pos = id - repeat;
    const expected = streak >= 2 && pos === 5;
    let item;
    if (queue.length >= 2 || pos > 5) { fallback(ingest); return false; }
    if (expected || anchor !== undefined) {
      try {
        const frame = new VideoFrame(video, {timestamp: Math.round(media*1e6)});
        item = {frame, media, sourceTime:media, arrived:now, due:now, ready:!expected};
        if (!expected) {
          item.due = origin + (pos-1)*interval*1250;
          item.media = anchor + (pos-1)*interval*1.25;
        }
        queue.push(item);
      } catch { fallback(ingest); failed = true; return false; }
    }
    sample.then(probe => {
      if (token !== epoch || !probe) return;
      return probe(video);
    }).then(diff => {
      if (token !== epoch || diff === undefined) return;
      if (diff === null || id !== completed + 1) { fallback(ingest); return; }
      completed = id;
      const similar = diff < .25 && previous > .4;
      previous = diff;
      if (similar && (repeat === undefined || pos === 5)) {
        repeat = id;
        streak++;
        if (expected) {
          queue.splice(queue.indexOf(item), 1);
          item.frame.close();
          interval = dt;
          anchor = media + interval*.625;
          origin = now + interval*1000;
        }
      } else if (similar || pos === 5) {
        repeat = similar ? id : undefined;
        streak = similar ? 1 : 0;
        anchor = undefined;
        if (item) item.ready = true;
      }
    }).catch(() => {
      if (token === epoch) { failed = true; fallback(ingest); }
    });
    return !!item;
  }
  return {push, flush, reset};
}
