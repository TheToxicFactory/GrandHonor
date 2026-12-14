(() => {
  // npu: this script's WebNN upscaling (off by default; only on the charger, once the Battery Status API says so: it costs 13–15 W).
  const DEFAULTS = { enabled: true, badge: true, stats: true, compare: false, npu: false, frameGen: true, language: '' };
  Object.assign(DEFAULTS, { videoHdr:false, hdrSteps:0 });
  let charging = false;
  navigator.getBattery?.().then((battery) => {
    const update = () => { charging = battery.charging === true; applyOptions(); };
    update();
    battery.addEventListener('chargingchange', update);
  }).catch(() => {});
  const npuWanted = () => options.enabled && options.npu && charging;
  // Both content scripts share the isolated extension world. Hand off at
  // readiness, before the first inference competes with the page's RIFE pass.
  globalThis.grandHonorRestoring = video => overlay?.owner?.video === video &&
    overlay.ready && !overlay.error && !overlay.native && npuWanted();
  const OVERLAY = chrome.runtime.getURL('overlay.html');
  const ORIGIN = chrome.runtime.getURL('').slice(0, -1);
  const VERSION = chrome.runtime.getManifest().version;
  const { choose, fits } = globalThis.grandHonorPresets;
  const PRESET_SETTLE_MS = 1200;
  let releaseTimer;
  const states = new Map();
  // Strings in GrandHonor's language (sent by GrandHonor), else the browser's.
  const L = (ru, en, zh) => ({ ru, en, zh })[(options.language || navigator.language || 'en').slice(0, 2)] ?? en;
  const phases = {
    get frame() { return L('Видеослой', 'Video layer', '视频层'); },
    get compile() { return L('Компиляция', 'Compiling', '编译'); },
    get first() { return L('Пробный кадр', 'Warm-up frame', '预热帧'); },
    get ready() { return L('Обработка', 'Rendering', '处理'); },
    gpu: 'WebGPU',
    npu: 'NPU',
  };
  // Why the NPU layer is not running, in the user's language; the tooltip says what to do about it.
  const refused = {
    blocked: () => L('Браузер заблокировал нейроускорение (WebNN)', 'The browser blocked neural acceleration (WebNN)', '浏览器已阻止神经网络加速 (WebNN)'),
    missing: () => L('В браузере нет нейроускорения (WebNN)', 'This browser has no neural acceleration (WebNN)', '此浏览器没有神经网络加速 (WebNN)'),
  };
  const refusedHint = () => L('Включите WebNN в настройках браузера и перезагрузите страницу', 'Turn on WebNN in the browser settings and reload the page', '在浏览器设置中启用 WebNN 并重新加载页面');
  let options = { ...DEFAULTS, enabled: false };
  let selected, overlay, switchTimer, requestedPreset, generation = 0, watching = false, refreshPending = false;
  // Set once the browser refuses the NPU: no more attempts (and no more errors) until the NPU
  // switch is turned off and on again.
  let npuRefused = '';

  const resize = new ResizeObserver(scheduleRefresh);
  const visibility = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      const state = states.get(entry.target);
      if (state) state.onScreen = entry.isIntersecting;
    }
    scheduleRefresh();
  });

  function attach(video) {
    if (states.has(video)) return;
    const listeners = new AbortController();
    const state = { video, listeners, epoch: 0, id: 0, onScreen: false,
      decoding: false, filtered: false, requested: false, counts: [0, 0], played: !video.paused };
    states.set(video, state);
    const on = (event, action) => video.addEventListener(event, action, { signal: listeners.signal });
    on('loadedmetadata', scheduleRefresh);
    on('loadeddata', scheduleRefresh);
    on('playing', scheduleRefresh);
    on('canplay', scheduleRefresh);
    // Retry an overloaded renderer from playback events only. An idle, hidden
    // or detached video must not wake the accelerator.
    on('timeupdate', () => {
      if (state === selected && overlay?.ready && !overlay.native && !overlay.error &&
          !video.paused && !video.seeking && !document.hidden && state.callback === undefined) tick(state);
      if (!state.overBudget || state !== selected || video.paused || document.hidden ||
          performance.now() < state.retryAt || !npuWanted()) return;
      state.overBudget = false;
      resetStats(state);
      refresh();
    });
    on('ratechange', () => { invalidate(state); scheduleRefresh(); });
    on('resize', () => { state.overBudget = false; state.highRate = false; state.fastWindows = 0; invalidate(state); scheduleRefresh(); });
    on('emptied', () => {
      invalidate(state);
      state.overBudget = false;
      state.retryDelay = 0;
      state.highRate = false;
      state.fastWindows = 0;
      state.played = false;
      if (overlay?.owner === state && overlay.error && overlay.ready) closeOverlay();
      scheduleRefresh();
    });
    on('play', () => {
      state.played = true;
      state.requested = false;
      state.lastPresentedAt = performance.now();
      resetStats(state);
      refresh();
    });
    on('pause', () => stopOnFrame(state));
    on('ended', () => stopOnFrame(state));
    on('seeking', () => invalidate(state));
    on('seeked', () => refresh());
    on('enterpictureinpicture', scheduleRefresh);
    on('leavepictureinpicture', scheduleRefresh);
    resize.observe(video);
    visibility.observe(video);
  }

  function stopOnFrame(state) {
    stopCallback(state);
    state.requested = false;
    tick(state);
    label();
  }

  function stopCallback(state) {
    if (state.callback === undefined) return;
    state.video.cancelVideoFrameCallback(state.callback);
    state.callback = undefined;
  }

  function resetStats(state) {
    state.since = performance.now();
    state.counts.fill(0);
    state.sourceFrames = 0;
    state.slowWindows = state.fastWindows = 0;
    state.attempts = 0;
    state.rate = '';
  }

  function invalidate(state) {
    state.epoch = ++generation;
    stopCallback(state);
    state.lastTime = undefined;
    state.requested = false;
    state.decoding = false;
    state.presented = undefined;
    resetStats(state);
    if (overlay?.owner === state) overlay.port?.postMessage({ type: 'reset', epoch: state.epoch });
    setFiltered(state, false);
  }

  function stopStartup(layer) {
    clearTimeout(layer.startup);
    clearInterval(layer.clock);
  }

  function startStartup(layer) {
    layer.started = performance.now();
    layer.startup = setTimeout(() => fail(layer, L('Время запуска истекло', 'Startup timed out', '启动超时')), 45000);
    layer.clock = setInterval(label, 1000);
  }

  function closeOverlay() {
    clearTimeout(releaseTimer);
    cancelPresetSwitch();
    const layer = overlay;
    if (!layer) return;
    overlay = undefined;
    stopStartup(layer);
    if (layer.owner) invalidate(layer.owner);
    layer.port?.close();
    layer.frame?.remove();
    layer.badge.remove();
    layer.split.remove();
  }

  function detach(state) {
    invalidate(state);
    state.listeners.abort();
    resize.unobserve(state.video);
    visibility.unobserve(state.video);
    states.delete(state.video);
  }

  function fail(layer, message, npu, detail = '') {
    if (layer !== overlay || !layer.frame) return;
    layer.error = message;
    layer.detail = detail;
    if (npu && refused[npu]) { npuRefused = npu; layer.refused = refused[npu](); }
    stopStartup(layer);
    if (layer.owner) invalidate(layer.owner);
    layer.port?.close();
    layer.frame.remove();
    layer.frame = layer.port = undefined;
    // Nothing processed is left on screen, so the compare bar goes with it.
    layer.split.hidden = true;
    label();
  }

  function load(state, preset) {
    const badge = document.createElement('span');
    badge.className = 'grandhonor-vsr-badge';
    badge.dataset.vsrVersion = VERSION;
    const title = document.createElement('span');
    title.textContent = 'VSR';
    const details = document.createElement('span');
    badge.append(title, details);

    // The bar of "compare with the original": the processed picture keeps the right half.
    const split = document.createElement('div');
    split.className = 'grandhonor-vsr-split';
    split.dataset.vsrLayer = 'npu';
    split.hidden = true;
    split.setAttribute('aria-hidden', 'true');
    const original = document.createElement('span');
    original.textContent = L('Оригинал', 'Original', '原始');
    const result = document.createElement('span');
    result.textContent = 'VSR';
    split.append(original, result);

    const layer = { badge, heading:title, details, split, owner: state, phase: 'frame', preset, native: !preset,
      refused: npuRefused ? refused[npuRefused]() : '' };
    overlay = layer;
    if (!preset) {
      state.video.after(badge, split);
      return;
    }

    const frame = document.createElement('iframe');
    frame.className = 'grandhonor-vsr-video';
    frame.src = OVERLAY;
    frame.tabIndex = -1;
    frame.setAttribute('aria-hidden', 'true');
    // WebNN is a permissions-policy feature: the parent has to name the frame's origin. "webnn"
    // alone leaves it blocked for an extension frame (its default target does not match it).
    frame.setAttribute('allow', `webnn ${ORIGIN}`);
    layer.frame = frame;
    frame.addEventListener('load', () => {
      if (layer !== overlay || layer.frame !== frame) return;
      if (!npuWanted()) { closeOverlay(); return; }
      layer.port?.close();
      if (layer.ready) startStartup(layer);
      layer.ready = false;
      layer.phase = 'frame';
      if (layer.owner) invalidate(layer.owner);
      const channel = new MessageChannel();
      layer.port = channel.port1;
      layer.port.onmessage = ({ data }) => receive(layer, data);
      frame.contentWindow.postMessage({ type: 'gh-vsr-port', preset: preset.id }, ORIGIN, [channel.port2]);
    });
    invalidate(state);
    startStartup(layer);
    state.video.after(frame, badge, split);
  }

  function setFiltered(state, filtered) {
    if (state.filtered === filtered) return;
    state.filtered = filtered;
    if (overlay?.owner === state && overlay.frame) {
      overlay.frame.style.opacity = filtered ? '1' : '0';
      // The compare bar follows the processed picture: it appears with the frame and goes with it.
      place(state);
    }
    label();
  }

  function label() {
    if (!overlay) return;
    const { owner: state, badge, heading, details, phase, error, detail, ready, started, native, preset, refused: why } = overlay;
    badge.hidden = !options.badge || !state || state !== selected || document.hidden;
    if (!state || badge.hidden) return;
    badge.dataset.vsrPreset = native ? 'native' : preset.id;
    const mode = why ? 'error' : native ? 'native' : error ? 'error' : !ready ? 'loading' : !state.filtered ? 'standby' :
      state.video.paused || state.video.ended ? 'paused' : 'active';
    const name = {
      loading: L('Подготовка', 'Preparing', '准备中'),
      standby: L('Ожидание кадра', 'Waiting for frame', '等待画面'),
      active: L('Улучшение', 'Enhanced', '增强'),
      paused: L('Пауза', 'Paused', '暂停'),
      error: L('Недоступно', 'Unavailable', '不可用'),
      native: L('Оригинал', 'Original', '原始'),
    }[mode];
    const stage = phases[phase];
    const elapsed = Math.floor((performance.now() - started) / 1000);
    const dimensions = `${state.video.videoWidth}×${state.video.videoHeight}`;
    const text = why ? why : native ? (state.highRate ? L('больше 30 кадров/с', 'over 30 fps', '超过 30 帧/秒') : state.overBudget ? L('NPU не успевает', 'NPU too slow', 'NPU 速度不足') : options.stats ? dimensions : '') :
      error ? `${stage} · ${error}` : !ready ? `${stage} · ${elapsed} ${L('с', 's', '秒')}` :
      options.stats ? [dimensions, state.video.paused ? '' : state.rate].filter(Boolean).join(' · ') : '';
    const title = why ? `VSR ${VERSION} · ${why} · ${refusedHint()}` :
      !native && error ? `VSR ${VERSION} · ${stage} · ${error}${detail ? ` · ${detail}` : ''}` : `VSR ${VERSION} · ${name}`;
    if (badge.dataset.vsrState !== mode || badge.dataset.vsrPhase !== phase) {
      badge.dataset.vsrState = mode;
      badge.dataset.vsrPhase = phase;
      badge.setAttribute('aria-label', `VSR — ${name}`);
      globalThis.grandHonorPresets.badgeIcon(badge, mode);
    }
    const caption = overlay.hdr && state.filtered ? name + ' + HDR' : name;
    if (heading.textContent !== caption) heading.textContent = caption;
    if (badge.title !== title) badge.title = title;
    if (details.textContent !== text) details.textContent = text;
  }

  // The layer reports technical text: the badge shows the reason in the user's language and keeps
  // the raw text in its tooltip.
  const reasons = {
    gpu: () => L('В браузере нет графического ускорения (WebGPU)', 'No graphics acceleration (WebGPU) in this browser', '浏览器没有图形加速 (WebGPU)'),
    gpuLost: () => L('Графическое ускорение прервано', 'Graphics acceleration was interrupted', '图形加速已中断'),
    format: () => L('Формат видео не поддерживается', 'This video format is unsupported', '不支持此视频格式'),
    transfer: () => L('Не удалось передать кадр', 'Frame transfer failed', '帧传输失败'),
    npuLost: () => L('Нейроускорение прервано', 'Neural acceleration was interrupted', '神经加速已中断'),
  };
  const reason = (data) => (reasons[data.code] ?? (() => L('Не удалось обработать видео', 'Video processing failed', '视频处理失败')))();

  function receive(layer, data) {
    if (layer !== overlay || !layer.frame) return;
    if (data.type === 'range') {
      layer.hdr = data.hdr === true;
      label();
      return;
    }
    if (data.type === 'error') { fail(layer, reason(data), data.npu, String(data.message || '')); return; }
    if (data.type === 'fg') {
      layer.fgRate = data.drawn;
      layer.fgAt = performance.now();
      layer.fgEngine = data.engine;
      // framegen.js (same extension world) shows the frame generation badge from this.
      globalThis.grandHonorNpuFrames = { rate: data.drawn, engine: data.engine, at: performance.now() };
      return;
    }
    if (data.type === 'fgError') { layer.badge.dataset.fgError = data.message; return; }
    if (data.type === 'startup' && Object.hasOwn(phases, data.phase)) {
      layer.phase = data.phase;
      label();
      return;
    }
    const state = layer.owner;
    if (data.type === 'ready') {
      stopStartup(layer);
      layer.ready = true;
      layer.phase = 'ready';
      tune();
      if (state) {
        resetStats(state);
        layer.port.postMessage({ type: 'reset', epoch: state.epoch });
        label();
        tick(state);
      }
      return;
    }
    if (layer.native || !state || data.epoch !== state.epoch || state !== selected) return;
    if (data.type === 'accepted') {
      if (data.id !== state.id) return;
      state.decoding = false;
      if (state.video.paused || state.video.ended) tick(state);
      return;
    }
    if (data.type === 'presented') {
      if (data.id <= (state.presented ?? -1)) return;
      state.presented = data.id;
      state.lastPresentedAt = performance.now();
      state.counts[0]++;
      setFiltered(state, true);
    } else if (data.type !== 'late') return;
    if (state.video.paused || state.video.ended) return;
    const now = performance.now();
    const span = now - state.since;
    state.counts[1] += data.elapsed;
    state.attempts = (state.attempts ?? 0) + 1;
    if (span >= 1000) {
      const [frames, latency] = state.counts;
      const average = latency / state.attempts;
      const sourceRate = state.sourceFrames * 1000 / span;
      const target = Math.min(30, sourceRate);
      const fps = frames * 1000 / span;
      // The NPU samples at most 30 fps. A generated 60 must never mask
      // discarded originals from a 50/60 fps source.
      state.fastWindows = sourceRate > 33 ? (state.fastWindows ?? 0) + 1 : 0;
      if (state.fastWindows >= 2) {
        state.highRate = true;
        refresh();
        return;
      }
      const floor = target * 0.8;
      state.slowWindows = target > 0 && fps < floor &&
        (frames === 0 || average > 1000 / target) ? state.slowWindows + 1 : 0;
      const smooth = now - layer.fgAt < 1600 && layer.fgRate > fps * 1.3;
      state.rate = smooth ? `${Math.round(fps)} → ${Math.round(layer.fgRate)} ${L('к/с','fps','帧/秒')}` :
        `NPU ${average.toFixed(0)} ${L('мс','ms','毫秒')}`;
      state.counts.fill(0);
      state.attempts = 0;
      state.sourceFrames = 0;
      state.since = now;
      if (state.slowWindows >= 3) {
        state.retryDelay = Math.min(300000, (state.retryDelay || 30000) * 2);
        state.retryAt = performance.now() + state.retryDelay;
        state.overBudget = true;
        refresh();
        return;
      }
      label();
    }
  }

  async function send(state, time, paused) {
    if (!paused && state.filtered && performance.now() - state.lastPresentedAt > 150) setFiltered(state, false);
    if (state.decoding || (!paused && state.lastTime === time)) return;
    const layer = overlay;
    const displayWidth = state.video.videoWidth, displayHeight = state.video.videoHeight;
    const epoch = state.epoch;
    let bitmap;
    try {
      if (state.checkedEpoch !== epoch) {
        const probe = new VideoFrame(state.video, { timestamp: 0 });
        const hdr = ['pq', 'hlg'].includes(probe.colorSpace.transfer);
        probe.close();
        if (hdr) throw Object.assign(new Error(L('HDR-видео остаётся без изменений', 'HDR video stays unchanged', 'HDR 视频保持不变')), { own: true });
        state.checkedEpoch = epoch;
      }
      state.lastTime = time;
      state.requested = paused;
      state.decoding = true;
      const id = ++state.id;
      bitmap = await createImageBitmap(state.video);
      if (state.epoch !== epoch || layer !== overlay || layer.owner !== state) { bitmap.close(); return; }
      layer.port.postMessage({ type: 'frame', bitmap, displayWidth, displayHeight, timestamp: Math.round(time * 1e6),
        playbackRate: state.video.playbackRate, epoch, id, paused }, [bitmap]);
    } catch (error) {
      bitmap?.close();
      // Cross-origin video: the page may not read its pixels, so say why instead of the raw error;
      // any other browser error is named in the user's language and kept in the tooltip.
      if (state.epoch === epoch) {
        const message = error?.own ? error.message : error?.name === 'SecurityError' ?
          L('Сайт не разрешает обработку этого видео', 'This site does not allow processing this video', '此网站不允许处理该视频') :
          L('Не удалось прочитать кадр видео', 'Could not read the video frame', '无法读取视频帧');
        fail(layer, message, '', error?.own ? '' : String(error?.message || error));
      }
    }
  }

  function tick(state) {
    const { video } = state;
    if (state !== selected || overlay?.owner !== state || !overlay.ready || overlay.native || overlay.error ||
        !video.isConnected || video.seeking || video.readyState < 2) return;
    if (video.paused || video.ended) {
      if (state.played && !state.requested) send(state, video.currentTime, true);
    } else if (state.callback === undefined) {
      state.callback = video.requestVideoFrameCallback((_, { mediaTime }) => {
        state.callback = undefined;
        if (selected !== state || overlay?.owner !== state || !overlay.ready || overlay.native || overlay.error || video.paused || video.seeking) return;
        state.sourceFrames++;
        send(state, mediaTime, false);
        tick(state);
      });
    }
  }

  function area(state) {
    const { video } = state;
    const { videoWidth: w, videoHeight: h, clientWidth, clientHeight } = video;
    const fullscreen = document.fullscreenElement;
    if (!state.onScreen || !video.isConnected || !w || !h || Math.min(clientWidth, clientHeight) < 160 ||
        Math.max(clientWidth, clientHeight) < 300 || video.remote?.state === 'connected' || document.pictureInPictureElement === video ||
        (fullscreen && (fullscreen === video || !fullscreen.contains(video)))) return 0;
    return clientWidth * clientHeight;
  }

  function place(state) {
    const { video } = state;
    const { frame, badge, split } = overlay;
    const style = getComputedStyle(video);
    const w = video.clientWidth, h = video.clientHeight;
    const contain = Math.min(w / video.videoWidth, h / video.videoHeight);
    const cover = Math.max(w / video.videoWidth, h / video.videoHeight);
    const fit = style.objectFit === 'cover' ? cover : style.objectFit === 'none' ? 1 :
      style.objectFit === 'scale-down' ? Math.min(1, contain) : contain;
    const dw = style.objectFit === 'fill' ? w : video.videoWidth * fit;
    const dh = style.objectFit === 'fill' ? h : video.videoHeight * fit;
    const position = style.objectPosition.split(' ');
    const offset = (dimension, object, value) => value?.endsWith('%') ? (dimension - object) * parseFloat(value) / 100 :
      value?.endsWith('px') ? parseFloat(value) : (dimension - object) / 2;
    const dx = offset(w, dw, position[0]), dy = offset(h, dh, position[1]);
    const left = video.offsetLeft + video.clientLeft, top = video.offsetTop + video.clientTop;
    // Compare with the original: the layer keeps the right half of the picture, the video itself
    // shows on the left, and a bar marks the middle.
    const cut = options.compare ? Math.max(Math.max(0, -dx), dw / 2) : Math.max(0, -dx);
    if (frame) Object.assign(frame.style, { left: `${left + dx}px`, top: `${top + dy}px`, width: `${dw}px`,
      height: `${dh}px`, zIndex: style.zIndex, borderRadius: style.borderRadius,
      clipPath: `inset(${Math.max(0, -dy)}px ${Math.max(0, dw + dx - w)}px ${Math.max(0, dh + dy - h)}px ${cut}px)` });
    badge.style.left = `${left + Math.min(w, dw + dx) - 8}px`;
    badge.style.top = `${top + Math.max(0, dy) + 8}px`;
    // Only while the processed picture is on screen: over an untouched video the bar would cut
    // two identical halves.
    split.hidden = !(options.compare && frame && frame.style.opacity === '1');
    if (!split.hidden) Object.assign(split.style, { left: `${Math.min(Math.max(left + dx + dw / 2, left), left + w)}px`,
      top: `${top}px`, height: `${h}px` });
  }

  function cancelPresetSwitch() {
    clearTimeout(switchTimer);
    requestedPreset = undefined;
  }

  function desiredPreset(state) {
    if (!state || state.overBudget || state.highRate || npuRefused) return undefined;
    const v = state.video;
    const rect = v.getBoundingClientRect();
    if (Math.min(rect.width/v.videoWidth, rect.height/v.videoHeight)*devicePixelRatio < 0.95) return undefined;
    return choose(v.videoWidth, v.videoHeight);
  }

  function selectPreset(state) {
    const preset = desiredPreset(state);
    // Only debounce resolution changes. Start compilation on the first usable metadata.
    if (!overlay || (preset && !overlay.frame && !overlay.error && !overlay.preset)) {
      closeOverlay();
      load(state, preset);
    }
    if (!preset || preset === overlay.preset) cancelPresetSwitch();
    else if (preset !== requestedPreset) {
      cancelPresetSwitch();
      requestedPreset = preset;
      switchTimer = setTimeout(() => {
        requestedPreset = undefined;
        if (desiredPreset(selected) !== preset) return;
        closeOverlay();
        load(selected, preset);
        refresh();
      }, PRESET_SETTLE_MS);
    }
    const native = !preset || !fits(overlay.preset, state.video.videoWidth, state.video.videoHeight);
    if (native !== overlay.native) {
      overlay.native = native;
      invalidate(state);
    }
  }

  function refresh() {
    let next, largest = 0;
    if (npuWanted() && globalThis.VideoFrame && !document.hidden) {
      for (const state of states.values()) {
        const size = area(state);
        if (size > largest) { next = state; largest = size; }
      }
    }
    if (selected !== next) {
      const previous = selected;
      if (previous) invalidate(previous);
      selected = next;
      if (overlay) {
        // An existing layer belongs to this document, even when the player replaces its video.
        if (next && overlay.error && overlay.ready) closeOverlay();
        else {
          overlay.owner = next;
          if (next) invalidate(next);
        }
      }
    }
    if (overlay && !(overlay.frame ?? overlay.badge).isConnected) closeOverlay();
    if (!selected) { cancelPresetSwitch(); if (overlay) overlay.split.hidden = true; label(); return; }
    const { video } = selected;
    if (overlay?.frame && overlay.frame.parentNode !== video.parentNode) {
      // A normal DOM insertion would reload the iframe and discard the compiled graph.
      try { video.parentNode.moveBefore(overlay.frame, video.nextSibling); }
      catch { closeOverlay(); }
    }
    selectPreset(selected);
    if (overlay.badge.parentNode !== video.parentNode) video.after(overlay.badge, overlay.split);
    place(selected);
    label();
    tick(selected);
  }

  function scheduleRefresh() {
    if (refreshPending) return;
    refreshPending = true;
    requestAnimationFrame(() => { refreshPending = false; refresh(); });
  }

  function scan(root) {
    if (root.nodeName === 'VIDEO') attach(root);
    else root.querySelectorAll?.('video').forEach(attach);
  }

  const mutations = new MutationObserver((changes) => {
    let removed = false;
    for (const mutation of changes) {
      for (const node of mutation.addedNodes) scan(node);
      for (const node of mutation.removedNodes) if (node.nodeType === 1) removed = true;
    }
    if (removed) {
      for (const state of states.values()) if (!state.video.isConnected) detach(state);
      scheduleRefresh();
    }
  });

  function applyOptions() {
    const enabled = npuWanted();
    // A refusal is remembered until the owner turns the switch off, not until the charger is unplugged.
    if (!options.enabled || !options.npu) npuRefused = '';
    if (enabled && !watching) {
      clearTimeout(releaseTimer);
      scan(document);
      mutations.observe(document.documentElement, { childList: true, subtree: true });
    } else if (!enabled && watching) {
      mutations.disconnect();
      for (const state of states.values()) detach(state);
      selected = undefined;
      if (charging && !document.hidden && overlay?.ready && !overlay.error) {
        cancelPresetSwitch();
        overlay.owner = undefined;
        overlay.port?.postMessage({ type: 'tune', frameGen: false });
        releaseTimer = setTimeout(closeOverlay, 30000);
      } else closeOverlay();
    }
    if (!charging) closeOverlay();
    watching = enabled;
    refresh();
    if (enabled && overlay?.ready) tune();
  }

  function tune() {
    overlay?.port?.postMessage({ type: 'tune', videoHdr:options.videoHdr, hdrSteps:options.hdrSteps, frameGen: options.frameGen });
  }
  globalThis.matchMedia?.('(dynamic-range: high)').addEventListener('change', () => {
    if (watching && overlay?.ready) tune();
  });

  // Wakes the background worker so it links to GrandHonor if the link was registered meanwhile.
  // Only from pages that play video, not from every page opened.
  if (window === top) document.addEventListener('play', () => chrome.runtime.sendMessage('grandhonor-link').catch(() => {}), { capture: true, once: true });
  chrome.storage.local.get(DEFAULTS, (stored) => { options = stored; applyOptions(); });
  chrome.storage.onChanged.addListener((changes, storage) => {
    if (storage !== 'local') return;
    for (const key of Object.keys(DEFAULTS)) if (changes[key]) options[key] = changes[key].newValue ?? DEFAULTS[key];
    if (changes.frameGen) {
      for (const state of states.values()) {
        state.highRate = false;
        state.fastWindows = 0;
      }
    }
    if (!Object.keys(DEFAULTS).some(key => changes[key])) return;
    applyOptions();
  });
  document.addEventListener('visibilitychange', () => {
    if (!watching && document.hidden) closeOverlay();
    refresh();
  });
  document.addEventListener('fullscreenchange', scheduleRefresh);
})();
