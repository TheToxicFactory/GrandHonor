// Frame generation in the page for video the NPU does not upscale (720p and up, or with the NPU
// off). A canvas right after the <video> shows frames built between the video's own frames, so
// the site's controls and captions stay on top, untouched. The GPU work is in fgcore.js, which
// the NPU renderer (overlay.js) shares for the video it upscales.
(() => {
  const DEFAULTS = { enabled: true, frameGen: true, fgPage: true, badge: true, stats: true, compare: false, language: '' };
  // Frames are kept at the size the picture has on screen (never above the video's own): a 4K
  // video in a 1440p player is handled at 1440p, a 240p one at 240p.
  const MAX_PIXELS = 3840 * 2160;
  Object.assign(DEFAULTS, { videoHdr:false, hdrSteps:0 });
  const hdrDisplay = globalThis.matchMedia?.('(dynamic-range: high)');
  hdrDisplay?.addEventListener('change', () => apply());
  let options = { ...DEFAULTS, enabled: false };
  let gpu, loading, state, timer;
  let generation = 0;
  // Do not acquire a device until the browser confirms AC power.
  let charging = false;
  navigator.getBattery?.().then((battery) => {
    const update = () => {
      charging = battery.charging === true;
      apply();
    };
    battery.addEventListener('chargingchange', update);
    update();
  }).catch(() => {});

  // Strings in GrandHonor's language (sent by GrandHonor), else the browser's.
  const TEXT = {
    ru: { frames: 'Плавность', unit: 'к/с', starting: 'Подготовка кадров', hdr: 'HDR-видео остаётся без генерации кадров', blocked: 'Сайт не разрешает обработку этого видео', failed: 'Генерация кадров недоступна', original: 'Оригинал' },
    en: { frames: 'Smooth motion', unit: 'fps', starting: 'Preparing frames', hdr: 'HDR video stays without frame generation', blocked: 'This site does not allow processing this video', failed: 'Frame generation is unavailable', original: 'Original' },
    zh: { frames: '补帧', unit: '帧/秒', starting: '正在准备补帧', hdr: 'HDR 视频不进行补帧', blocked: '此网站不允许处理该视频', failed: '补帧不可用', original: '原始' },
  };
  const text = () => TEXT[(options.language || navigator.language || 'en').slice(0, 2)] ?? TEXT.en;

  const displayRate = globalThis.grandHonorPresets.displayRate();
  let ceiling = 120;
  const target = () => ceiling;
  // Leave high-rate sources untouched.
  // Hysteresis keeps a single late callback from flashing the overlay on
  // a native-rate source. A detected repeated frame cancels bypass at once.
  const bypassed = (s) => s.nativeRate === target() && !s.irregular;

  // Fast containers can carry repeated pictures. Only sample a small image on
  // short source intervals. Never send or retain video outside this page.
  function repeated(s, video, media, now) {
    const dt = (media - s.lastMedia) * 1000 / Math.max(0.1, video.playbackRate);
    s.lastMedia = media;
    // A native 60 Hz source does not need a permanent readback. Probe a
    // short run, long enough to see the repeated frame in a 50/60 pattern.
    if (bypassed(s) && now < s.nextProbe) {
      s.previous = undefined;
      return false;
    }
    if (bypassed(s)) {
      s.probes = (s.probes ?? 0) + 1;
      if (s.probes >= 9) { s.probes = 0; s.nextProbe = now + 450; }
    }
    if (!(dt > 0 && dt < 25) || !globalThis.OffscreenCanvas || s.noProbe) {
      s.previous = undefined;
      return false;
    }
    try {
      s.probe ??= new OffscreenCanvas(96, 54).getContext('2d', { willReadFrequently: true });
      s.probe.drawImage(video, 0, 0, 96, 54);
      const data = s.probe.getImageData(0, 0, 96, 54).data;
      const previous = s.previous;
      s.previous = data;
      if (!previous || now - s.lastDistinct > 90) return false;
      for (let i = 0; i < data.length; i += 4) {
        if (data[i] !== previous[i] || data[i+1] !== previous[i+1] || data[i+2] !== previous[i+2])
          return false;
      }
      return true;
    } catch {
      s.noProbe = true;
      s.probe = s.previous = undefined;
      return false;
    }
  }

  function engine() {
    if (gpu) return Promise.resolve(gpu);
    if (!loading) {
      const epoch = generation;
      loading = createEngine(epoch).finally(() => { if (epoch === generation) loading = undefined; });
    }
    return loading;
  }

  async function createEngine(epoch) {
    const module = options.frameGen
      ? Promise.resolve().then(() => import(chrome.runtime.getURL('fgcore.js'))).catch(() => null)
      : null;
    const adapter = await navigator.gpu?.requestAdapter({ powerPreference: 'low-power' });
    if (epoch !== generation) throw new Error('Frame generation cancelled');
    if (!adapter) throw new Error('WebGPU is unavailable');
    // f16 halves the frame generation's memory traffic and doubles its maths rate where available.
    const dev = await adapter.requestDevice({ requiredFeatures: adapter.features.has('shader-f16') ? ['shader-f16'] : [] });
    try {
      if (epoch !== generation) throw new Error('Frame generation cancelled');

      const format = navigator.gpu.getPreferredCanvasFormat();
      const url = (name) => chrome.runtime.getURL(name);
      const target = gpu = { dev, format };
      // Present HDR immediately. Compilation belongs to this device only.
      if (module) module.then(async core => {
        if (gpu !== target) return;
        const fg = await core.createFrameGen(dev, 'rgba8unorm', format,
          { rife: url('rife.js'), json: url('models/rife.json'), bin: url('models/rife.bin') });
        if (gpu === target) {
          target.fg = fg;
          target.cadence = core.filmCadence(dev);
        }
        else fg.destroy();
      }).catch(() => { if (gpu === target) target.failed = true; });
      dev.lost.then(() => { if (gpu?.dev === dev) { stop(); gpu = undefined; } });
      return gpu;
    } catch (error) {
      dev.destroy();
      throw error;
    }
  }

  // Over the element box, as the next sibling of the video.
  function place(s) {
    const v = s.video, c = s.canvas;
    if (c.parentNode !== v.parentNode || c.previousSibling !== v) v.after(c);
    const style = getComputedStyle(v);
    c.style.left = `${v.offsetLeft}px`; c.style.top = `${v.offsetTop}px`;
    c.style.width = `${v.offsetWidth}px`; c.style.height = `${v.offsetHeight}px`;
    c.style.objectFit = style.objectFit === 'cover' ? 'cover' : 'contain';
    c.style.transform = style.transform === 'none' ? '' : style.transform;
    // Compare with the original: the canvas keeps the right half of the picture, the video itself
    // shows on the left, and a bar marks the middle.
    const picture = globalThis.grandHonorPresets.picture(v);
    const middle = picture ? picture.x + picture.width / 2 : v.offsetLeft + v.offsetWidth / 2;
    const cut = Math.min(Math.max(middle - v.offsetLeft, 0), v.offsetWidth);
    c.style.clipPath = options.compare ? `inset(0 0 0 ${cut}px)` : '';
    const split = s.split;
    if (split.parentNode !== c.parentNode) c.after(split);
    // Only while the generated picture is on screen: over an untouched video the bar would cut
    // two identical halves.
    split.hidden = !(options.compare && c.style.opacity === '1');
    if (!split.hidden) {
      const name = text().original;
      if (split.firstChild.textContent !== name) split.firstChild.textContent = name;
      Object.assign(split.style, { left: `${v.offsetLeft + cut}px`, top: `${v.offsetTop}px`, height: `${v.offsetHeight}px` });
    }
  }

  const played = new WeakSet();
  function mainVideo() {
    let best, area = 0, paused;
    for (const v of document.querySelectorAll('video')) {
      if (v.readyState < 2 || !v.videoWidth || v.ended) continue;
      const r = v.getBoundingClientRect();
      const a = Math.max(0, Math.min(r.right, innerWidth) - Math.max(r.left, 0)) * Math.max(0, Math.min(r.bottom, innerHeight) - Math.max(r.top, 0));
      if (a <= 0 || r.width < 200 || r.height < 112) continue;
      if (v.paused) {
        if (played.has(v) && options.videoHdr && hdrDisplay?.matches && !v.seeking && !globalThis.grandHonorRestoring?.(v)) paused ??= v;
      } else if (a > area) { best = v; area = a; }
    }
    return best ?? paused;
  }

  // The NPU renderer shows this video itself (and generates its frames there).
  const npuShowing = () => Boolean(state && globalThis.grandHonorRestoring?.(state.video));

  function stop() {
    if (!state) return;
    clearTimeout(state.expiry);
    state.stopped = true;
    state.detach?.disconnect();
    if (state.callback !== undefined) state.video.cancelVideoFrameCallback(state.callback);
    state.listeners?.abort();
    state.context?.unconfigure();
    state.canvas.remove();
    state.badge.remove();
    state.split.remove();
    gpu?.cadence?.reset(); gpu?.fg?.reset();
    state = undefined;
  }

  async function start(v) {
    stop();
    if (!v.paused) played.add(v);
    const canvas = document.createElement('canvas');
    canvas.className = 'grandhonor-fg';
    canvas.style.cssText = 'position:absolute;pointer-events:none;margin:0;padding:0;border:0;opacity:0;background:transparent';
    // Built without innerHTML: a site that enforces Trusted Types rejects markup assigned that way.
    const badge = document.createElement('div');
    badge.className = 'grandhonor-vsr-badge';
    badge.dataset.vsrEngine = 'framegen';
    const title = document.createElement('span');
    title.textContent = 'VSR';
    const details = document.createElement('span');
    badge.append(title, details);
    badge.hidden = true;
    const split = document.createElement('div');
    split.className = 'grandhonor-vsr-split';
    split.dataset.vsrLayer = 'page';
    split.hidden = true;
    split.setAttribute('aria-hidden', 'true');
    const original = document.createElement('span');
    const result = document.createElement('span');
    result.textContent = 'VSR';
    split.append(original, result);
    const s = state = { video: v, canvas, badge, title, split, drawn: 0, since: performance.now(), stopped: false, count: 0, frames: 0 };
    s.listeners = new AbortController();
    const signal = s.listeners.signal;
    // A new source clears a "not allowed" verdict.
    const resetSource = () => {
      s.lastMedia = s.lastRepeat = s.previous = s.sourceRate = s.nativeRate = undefined;
      s.irregular = s.noProbe = false;
      s.nextProbe = s.probes = 0;
      s.count = 0;
      s.direct = false;
      s.held = false;
      s.canvas.style.opacity = '0';
      s.split.hidden = s.badge.hidden = true;
      s.since = performance.now();
      s.lastFrames = s.frames;
      s.drawn = 0;
      s.rate = undefined;
      gpu?.cadence?.reset(); gpu?.fg?.reset();
    };
    v.addEventListener('loadstart', () => { s.blocked = false; s.error = undefined; resetSource(); }, { signal });
    v.addEventListener('seeking', resetSource, { signal });
    v.addEventListener('ratechange', resetSource, { signal });
    // The display loop runs only while the video plays.
    v.addEventListener('pause', () => {
      if (!v.paused || v.ended || v.seeking) return;
      // Freeze the last presented picture, but never carry motion across a gap.
      s.held = canvas.style.opacity === '1';
      s.badge.hidden = true;
      gpu?.cadence?.reset(); gpu?.fg?.reset();
    }, { signal });
    v.addEventListener('play', () => {
      s.detach?.disconnect();
      s.detach = undefined;
      clearTimeout(s.expiry);
      s.expiry = undefined;
      s.since = performance.now();
      s.lastFrames = s.frames;
      s.drawn = 0;
      s.lastMedia = s.previous = undefined;
      wake(s);
    }, { signal });
    s.npuOnly = npuShowing();
    if (s.npuOnly) { place(s); return; }
    try { await engine(); } catch { s.error = text().failed; return; }
    if (s.stopped) return;
    gpu.fg?.reset();
    s.context = globalThis.grandHonorPresets.surface(canvas, gpu.dev, gpu.format);
    s.context.tune(options.videoHdr, options.hdrSteps);
    place(s);
    // HDR video would lose its range on this SDR canvas: leave it to the browser.
    const isHdr = () => {
      try { const f = new VideoFrame(v, { timestamp: 0 }); const hdr = ['pq', 'hlg'].includes(f.colorSpace.transfer); f.close(); return hdr; }
      catch { return true; }
    };
    const checkRange = () => {
      const hdr = isHdr();
      if (s.hdr === hdr) return;
      s.hdr = hdr;
      s.held = false;
      s.direct = false;
      if (s.error === text().hdr) s.error = undefined;
      gpu?.cadence?.reset(); gpu?.fg?.reset();
    };
    checkRange();
    for (const event of ['resize','loadeddata','playing']) v.addEventListener(event, checkRange, { signal });
    function showSource() {
      try {
        if (canvas.width !== v.videoWidth) canvas.width = v.videoWidth;
        if (canvas.height !== v.videoHeight) canvas.height = v.videoHeight;
        gpu.dev.queue.copyExternalImageToTexture({source:v}, {texture:s.context.getCurrentTexture()}, [canvas.width,canvas.height]);
        s.context.finish();
        s.direct = true;
        s.held = false;
      } catch { s.blocked = true; s.error = text().blocked; }
    }
    s.paintPause = () => {
      if (!v.paused || v.ended || v.seeking || v.readyState < 2 || s.hdr || s.blocked || npuShowing()) return;
      if (s.context.active) {
        if (s.held) s.context.finish();
        else showSource();
        if (!s.blocked) {
          s.held = true;
          watchPause();
          canvas.style.opacity = '1';
          place(s);
        }
      }
    };
    function watchPause() {
      if (s.detach || !s.context.active || !s.held) return;
      s.detach = new MutationObserver(() => {
        if (state === s && !v.isConnected) release();
      });
      s.detach.observe(document, {childList:true, subtree:true});
    }
    v.addEventListener('seeked', s.paintPause, { signal });
    v.addEventListener('pause', () => { if (s.held) watchPause(); else s.paintPause(); }, { signal });
    const onFrame = (now, meta) => {
      if (s.stopped) return;
      if (document.hidden) { release(); return; }
      s.callback = v.requestVideoFrameCallback(onFrame);
      if (v.paused || v.seeking) return;
      s.frames++;
      if (s.hdr) { s.error = text().hdr; return; }
      if (s.blocked || npuShowing()) { gpu?.cadence?.reset(); return; }
      if (gpu.fg && options.frameGen && repeated(s, v, meta.mediaTime, now)) {
        s.irregular = true;
        s.lastRepeat = now;
        return;
      }
      s.lastDistinct = now;
      if (s.context.active && (!gpu.fg || !options.frameGen || bypassed(s))) {
        showSource();
        return;
      }
      if (!gpu.fg || bypassed(s)) return;
      if (gpu.cadence?.push(v, meta.mediaTime, now, v.playbackRate, ingest)) return;
      ingest(v, meta.mediaTime, now);
    };
    function ingest(source, media, now) {
      const shown = v.getBoundingClientRect();
      const fit = Math.min(shown.width * devicePixelRatio / v.videoWidth, shown.height * devicePixelRatio / v.videoHeight);
      const scale = Math.min(1, fit > 0 ? fit : 1, Math.sqrt(MAX_PIXELS / (v.videoWidth * v.videoHeight)));
      try { gpu.fg.ingestVideo(source, v.videoWidth * scale, v.videoHeight * scale, media, now); s.count++; s.error = undefined; }
      catch (error) {
        // Cross-origin or protected video: say so once and stop trying until the source changes.
        s.blocked = true;
        s.error = error?.blocked || error?.name === 'SecurityError' ? text().blocked : text().failed;
      }
    };
    s.ingest = ingest;
    s.callback = v.requestVideoFrameCallback(onFrame);
    if (v.paused) s.paintPause();
    wake(s);
  }

  function wake(s) {
    if (s.looping || s.stopped || !s.context) return;
    s.looping = true;
    let wasPlaying = false;
    const loop = (now) => {
      if (s.stopped) { s.looping = false; return; }
      ceiling = displayRate(now);
      const v = s.video;
      if (s.error || npuShowing() || v.seeking || (bypassed(s) && !s.context.active)) s.held = false;
      const playing = !!gpu.fg && options.frameGen && !v.paused && !v.seeking && !document.hidden && !npuShowing() && !s.error && !bypassed(s);
      // paused changes synchronously, before the queued pause event can latch the surface.
      if (v.paused || v.ended) { s.looping = false; return; }
      if (playing) gpu.cadence?.flush(now, s.ingest);
      else if (wasPlaying) { gpu?.cadence?.reset(); gpu?.fg?.reset(); }
      wasPlaying = playing;
      if (playing && gpu.fg.count >= 2) {
        if (gpu.fg.present(s.context, s.canvas, now, target(), v.playbackRate)) {
          s.context.finish();
          s.held = false;
          s.direct = false;
          s.drawn++;
        }
        s.canvas.style.opacity = '1';
      } else if (!s.held) {
        s.canvas.style.opacity = s.direct && s.context.active && !s.error && !v.seeking && !npuShowing() ? '1' : '0';
      }
      // The compare bar follows the canvas in the same frame, not at the next quarter-second tick.
      const shown = s.canvas.style.opacity === '1';
      if (shown !== s.shown) { s.shown = shown; place(s); }
      requestAnimationFrame(loop);
    };
    requestAnimationFrame(loop);
  }

  function tick() {
    const v = document.hidden ? undefined : mainVideo();
    if (!v || (v.paused && state?.video === v)) {
      clearInterval(timer);
      timer = undefined;
      const current = state?.video;
      if (current?.isConnected && !document.hidden && !current.ended && current.currentSrc &&
          (current.paused || current.seeking || current.readyState < 2)) {
        // Keep the compiled pipelines across a short pause or a buffering seek.
        // No polling while idle. Power and visibility changes still release immediately.
        const owner = state;
        if (v && current.paused && owner.held && owner.context?.active && !current.seeking) {
          clearTimeout(owner.expiry);
          owner.expiry = undefined;
          return;
        }
        owner.expiry ??= setTimeout(() => {
          if (state !== owner) return;
          owner.expiry = undefined;
          if (current.paused || current.seeking || current.readyState < 2) release();
          else tick();
        }, 15000);
        return;
      }
      release();
      return;
    }
    if (state?.expiry !== undefined) { clearTimeout(state.expiry); state.expiry = undefined; }
    if (!v.paused && timer === undefined) timer = setInterval(tick, 250);
    const restored = !!globalThis.grandHonorRestoring?.(v);
    if (state?.video !== v || state.npuOnly !== restored) {
      if (restored) release();
      void start(v);
      return;
    }
    place(state);
    // Statistics for the badge and for measurement (data-* attributes, readable by tests).
    const now = performance.now();
    if (now - state.since >= 1000) {
      const secs = (now - state.since) / 1000;
      state.rate = state.drawn / secs;
      state.sourceRate = (state.frames - (state.lastFrames ?? 0)) / secs;
      state.irregular = now - state.lastRepeat < 1500;
      const goal = target();
      const threshold = state.nativeRate === goal ? 0.52 : 0.55;
      state.nativeRate = state.sourceRate >= goal * threshold ? goal : undefined;
      state.lastFrames = state.frames;
      state.drawn = 0; state.since = now;
      state.canvas.dataset.drawn = state.rate.toFixed(1);
      state.canvas.dataset.source = state.sourceRate.toFixed(1);
    }
    // The frame generation badge: starting, working (here or inside the NPU renderer), or why not.
    const b = state.badge;
    const showing = state.canvas.style.opacity === '1';
    const video = state.video;
    const npu = globalThis.grandHonorNpuFrames;
    const npuFrames = npuShowing() && npu && now - npu.at < 2500 && npu.rate > 1;
    const hdr = showing && state.context?.active;
    const smooth = showing && !state.direct && options.frameGen && !bypassed(state);
    if (gpu?.failed && !hdr) state.error = text().failed;
    const loading = options.frameGen && !video.paused && !npuShowing() && !bypassed(state) && !showing;
    const kind = state.error ? 'error' : loading ? 'loading' : smooth || npuFrames ? 'frames' : 'hdr';
    const heading = state.error ? text().failed : loading ? text().starting :
      smooth || npuFrames ? text().frames + (hdr ? ' + HDR' : '') : 'HDR';
    const line = state.error || (smooth && options.stats && state.rate > 0 ?
      `${Math.round(state.sourceRate)} → ${Math.round(state.rate)} ${text().unit}` : '');
    if (options.badge && (state.error || loading || showing || (npuFrames && !options.stats))) {
      if (b.parentNode !== state.canvas.parentNode || b.previousSibling !== state.canvas) state.canvas.after(b);
      // Under the upscaling badge when it is shown, else in its place.
      const other = [...document.querySelectorAll('.grandhonor-vsr-badge')].find((e) => e !== b && !e.hidden && e.offsetParent);
      b.style.left = `${video.offsetLeft + video.offsetWidth - 8}px`;
      b.style.top = `${video.offsetTop + 8 + (other ? other.offsetHeight + 6 : 0)}px`;
      b.dataset.vsrState = state.error ? 'error' : loading ? 'loading' : 'active';
      globalThis.grandHonorPresets.badgeIcon(b, kind);
      if (state.title.textContent !== heading) state.title.textContent = heading;
      if (b.lastChild.textContent !== line) b.lastChild.textContent = line;
      b.hidden = false;
    } else {
      b.hidden = true;
    }
  }

  function release() {
    stop();
    generation++;
    loading = undefined;
    gpu?.fg?.destroy();
    gpu?.dev.destroy();
    gpu = undefined;
  }

  let watching, pending;
  function apply() {
    watching?.abort();
    watching = undefined;
    cancelAnimationFrame(pending);
    pending = undefined;
    clearInterval(timer);
    timer = undefined;
    if (!(charging && options.enabled && (options.frameGen || (options.videoHdr && hdrDisplay?.matches)) && options.fgPage && navigator.gpu)) {
      release();
      return;
    }
    if (state?.context) {
      const active = state.context.active;
      state.context.tune(options.videoHdr, options.hdrSteps);
      if (active !== state.context.active) {
        state.held = state.direct = false;
        state.canvas.style.opacity = '0';
        state.split.hidden = true;
      }
      if (!document.hidden) state.paintPause?.();
    }
    watching = new AbortController();
    const config = { signal: watching.signal, capture: true, passive: true };
    const refresh = () => {
      if (document.hidden) { tick(); return; }
      if (pending === undefined) pending = requestAnimationFrame(() => { pending = undefined; tick(); });
    };
    for (const event of ['playing', 'loadeddata', 'pause', 'seeked', 'ended', 'emptied', 'visibilitychange', 'fullscreenchange'])
      document.addEventListener(event, refresh, config);
    // Off-screen videos can return without a new play event.
    const reposition = () => { if (!timer && document.querySelector('video')) refresh(); };
    window.addEventListener('scroll', reposition, config);
    window.addEventListener('resize', reposition, config);
    tick();
  }

  chrome.storage.local.get(DEFAULTS, (stored) => { options = stored; apply(); });
  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== 'local') return;
    if (!Object.keys(DEFAULTS).some(key => changes[key])) return;
    if (changes.frameGen && changes.frameGen.newValue !== options.frameGen) release();
    for (const key of Object.keys(DEFAULTS)) if (changes[key]) options[key] = changes[key].newValue ?? DEFAULTS[key];
    apply();
  });
})();
