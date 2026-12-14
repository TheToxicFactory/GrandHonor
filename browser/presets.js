(() => {
  // Graphs compiled for the NPU (2× each), chosen by the source's short side; only the one a video
  // needs is compiled. A source is enlarged or reduced on the GPU to its graph first:
  // 480p uses a separate graph to retain text and thin strokes.
  // 720p and above stay original: a 1280×720 graph costs about four times 360p on the NPU.
  const presets = Object.freeze([
    Object.freeze({ id: 'p144', width: 320, height: 180, maxWidth: 320, maxHeight: 180 }),
    Object.freeze({ id: 'p240', width: 426, height: 240, maxWidth: 428, maxHeight: 240 }),
    Object.freeze({ id: 'standard', width: 640, height: 360, maxWidth: 640, maxHeight: 360 }),
    Object.freeze({ id: 'sd', width: 854, height: 480, maxWidth: 854, maxHeight: 480 }),
  ]);
  function fits(preset, width, height) {
    return Boolean(preset) && Number.isInteger(width) && Number.isInteger(height) && width > 0 && height > 0 &&
      Math.max(width, height) <= preset.maxWidth && Math.min(width, height) <= preset.maxHeight;
  }

  function choose(width, height) {
    return presets.find((preset) => fits(preset, width, height));
  }

  function geometry(preset, sourceWidth, sourceHeight) {
    const transpose = sourceHeight > sourceWidth;
    const width = Math.max(sourceWidth, sourceHeight), height = Math.min(sourceWidth, sourceHeight);
    const factor = Math.min(preset.width / width, preset.height / height);
    const contentWidth = Math.max(1, Math.round(width * factor));
    const contentHeight = Math.max(1, Math.round(height * factor));
    return {
      x: Math.floor((preset.width - contentWidth) / 2), y: Math.floor((preset.height - contentHeight) / 2),
      width: contentWidth, height: contentHeight, transpose,
      outputWidth: (transpose ? contentHeight : contentWidth) * 2,
      outputHeight: (transpose ? contentWidth : contentHeight) * 2,
    };
  }

  // The picture inside the element's box (object-fit aware), in the offset parent's coordinates.
  function picture(video) {
    const { videoWidth: vw, videoHeight: vh } = video;
    if (!vw || !vh) return undefined;
    const style = getComputedStyle(video);
    const w = video.clientWidth, h = video.clientHeight;
    const contain = Math.min(w / vw, h / vh), cover = Math.max(w / vw, h / vh);
    const fit = style.objectFit === 'cover' ? cover : style.objectFit === 'none' ? 1 :
      style.objectFit === 'scale-down' ? Math.min(1, contain) : contain;
    const width = style.objectFit === 'fill' ? w : vw * fit;
    const height = style.objectFit === 'fill' ? h : vh * fit;
    const [px, py] = style.objectPosition.split(' ');
    const offset = (box, object, value) => value?.endsWith('%') ? (box - object) * parseFloat(value) / 100 :
      value?.endsWith('px') ? parseFloat(value) : (box - object) / 2;
    return { x: video.offsetLeft + video.clientLeft + offset(w, width, px),
      y: video.offsetTop + video.clientTop + offset(h, height, py), width, height };
  }

  // Follow the refresh rate actually delivered after a profile or source change.
  // Two windows avoid oscillating on a single late frame. No separate timer.
  function displayRate() {
    let start, previous, count = 0, slow = 0, limit = 120;
    return (now) => {
      if (previous === undefined || now - previous > 500) {
        start = now; count = slow = 0;
      } else {
        count++;
      }
      if (now - start >= 1000) {
        const hz = count * 1000 / (now - start);
        slow = hz < 72 ? slow + 1 : 0;
        if (slow >= 2) limit = 60;
        if (hz > 85) limit = 120;
        start = now; count = 0;
      }
      previous = now;
      return limit;
    };
  }
  // Keep the SDR working surfaces for motion estimation. Expand highlights
  // once, at presentation. The browser maps extended sRGB to the display.
  function surface(canvas, device, format) {
    const context = canvas.getContext('webgpu');
    let active, texture, pipeline, params, group;
    function tune(enabled, steps) {
      const next = !!enabled && !!globalThis.matchMedia?.('(dynamic-range: high)').matches;
      if (next !== active) {
        texture?.destroy();
        texture = group = undefined;
        active = next;
        context.configure(active ? {device,format:'rgba16float',toneMapping:{mode:'extended'},alphaMode:'opaque'}
          : {device,format,alphaMode:'opaque'});
      }
      if (!active) return;
      if (!pipeline) {
        const module = device.createShaderModule({code:`
          @group(0) @binding(0) var src: texture_2d<f32>;
          @group(0) @binding(1) var<uniform> tone: array<vec4f,2>;
          @vertex fn vs(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
            return vec4f(vec2f(f32((i<<1u)&2u),f32(i&2u))*2.0-1.0,0.0,1.0);
          }
          @fragment fn fs(@builtin(position) pos:vec4f) -> @location(0) vec4f {
            let rgb = textureLoad(src,vec2i(pos.xy),0).rgb;
            let linear = select(pow((rgb+0.055)/1.055,vec3f(2.4)),rgb/12.92,rgb<=vec3f(0.04045));
            let y = dot(linear,vec3f(0.2126,0.7152,0.0722));
            let p = tone[0];
            // Match the native reference. Limit the shoulder slopes so distinct whites
            // stay ordered even at minimum peak and maximum contrast.
            let top = p.x*tone[1].y;
            let grey = min(0.18*p.y,0.6*top);
            let u = pow(min(y/0.18,1.0),p.z);
            let low = grey*u*(1.0+(tone[1].x-1.0)*(1.0-u)*(1.0-u));
            let x = clamp((y-0.18)/0.82,0.0,1.0);
            let k = min(2.2,0.82*p.z*grey/(0.18*(top-grey)));
            let high = grey+(top-grey)*x*(k+x*((2.35-2.0*k)+x*(k-1.35)-max(0.0,2.0-2.0*k)*(1.0-x)*(1.0-x)));
            let light = select(low,high,y>0.18);
            // Reduce saturation uniformly when a colour would exceed the available gamut.
            let d = linear-vec3f(y);
            let chroma = min(p.w*light/max(y,0.00001),min(
              (p.x-light)/max(0.000001,max(d.r,max(d.g,d.b))),
              light/max(0.000001,-min(d.r,min(d.g,d.b)))));
            let color = clamp(vec3f(light)+d*chroma,vec3f(0),vec3f(p.x));
            return vec4f(select(1.055*pow(color,vec3f(1.0/2.4))-0.055,12.92*color,color<=vec3f(0.0031308)),1);
          }`});
        pipeline = device.createRenderPipeline({layout:'auto',vertex:{module,entryPoint:'vs'},
          fragment:{module,entryPoint:'fs',targets:[{format:'rgba16float'}]}});
        params = device.createBuffer({size:32,usage:GPUBufferUsage.UNIFORM|GPUBufferUsage.COPY_DST});
      }
      const step = (shift, fallback) => {
        const value = (steps >>> shift) & 31;
        return value && value <= 21 ? value-1 : fallback;
      };
      const peak = steps & 31;
      const nits = peak >= 22 && peak <= 26 ? 150+50*(peak-22)
        : peak === 27 ? 1450 : peak === 28 ? 1500 : 400+50*step(0,4);
      device.queue.writeBuffer(params,0,new Float32Array([nits/203,
        .5+.05*step(5,10),.5+.05*step(10,10),.1*step(15,10),.5+.05*step(20,10),.2+.04*step(25,15),0,0]));
    }
    function getCurrentTexture() {
      if (!active) return context.getCurrentTexture();
      if (texture?.width !== canvas.width || texture?.height !== canvas.height) {
        texture?.destroy();
        texture = device.createTexture({size:[canvas.width,canvas.height],format,
          usage:GPUTextureUsage.RENDER_ATTACHMENT|GPUTextureUsage.TEXTURE_BINDING|GPUTextureUsage.COPY_DST});
        group = device.createBindGroup({layout:pipeline.getBindGroupLayout(0),entries:[
          {binding:0,resource:texture.createView()},{binding:1,resource:{buffer:params}}]});
      }
      return texture;
    }
    function finish() {
      if (!active || !group) return;
      const encoder=device.createCommandEncoder();
      const pass=encoder.beginRenderPass({colorAttachments:[{view:context.getCurrentTexture().createView(),
        loadOp:'clear',storeOp:'store'}]});
      pass.setPipeline(pipeline);
      pass.setBindGroup(0,group);
      pass.draw(3);
      pass.end();
      device.queue.submit([encoder.finish()]);
    }
    tune(false,0);
    return {getCurrentTexture,tune,finish,get active(){return active;},
      unconfigure(){texture?.destroy();params?.destroy();context.unconfigure();}};
  }
  function badgeIcon(container, kind) {
    if (container.dataset.symbol === kind) return;
    const paths = {
      active:'M4 10V4h6 M14 4h6v6 M20 14v6h-6 M10 20H4v-6 M8 16l8-8 M11 8h5v5',
      frames:'M8 5h12v12H8z M4 8v12h12 M13 9l3 2-3 2z',
      hdr:'M12 3v2 M12 19v2 M3 12h2 M19 12h2 M5.6 5.6 7 7 M17 17l1.4 1.4 M5.6 18.4 7 17 M17 7l1.4-1.4 M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0',
      loading:'M21 12a9 9 0 1 1-9-9 M16 4l1 .5 M20 8l-.5-1',
      standby:'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0 M12 7v5l3 2',
      paused:'M9 5v14 M15 5v14',
      native:'M3 5h18v14H3z M10 9l5 3-5 3z',
      error:'M12 3 2 20h20z M12 9v4 M12 16v.2',
    };
    const ns='http://www.w3.org/2000/svg';
    const svg=document.createElementNS(ns,'svg'), path=document.createElementNS(ns,'path');
    svg.setAttribute('viewBox','0 0 24 24');
    svg.setAttribute('aria-hidden','true');
    for (const [key,value] of Object.entries({d:paths[kind],fill:'none',stroke:'currentColor',
      'stroke-width':'1.9','stroke-linecap':'round','stroke-linejoin':'round'})) path.setAttribute(key,value);
    svg.append(path);
    container.prepend(svg);
    container.querySelectorAll('svg')[1]?.remove();
    container.dataset.symbol=kind;
  }
  globalThis.grandHonorPresets = Object.freeze({ choose, fits, geometry, picture, displayRate, surface, badgeIcon, byId: (id) => presets.find((preset) => preset.id === id) });
})();
