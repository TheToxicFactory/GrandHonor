// 2xLiveActionV1_SPAN_490000 by jcj83429, Apache License 2.0 (models/liveaction-webnn-LICENSE.txt, -NOTICE.txt).
export const WIDTH = 640;
export const HEIGHT = 360;
let assets;

function loadGraph() {
  const fetchAsset = async path => {
    const response = await fetch(new URL(path, import.meta.url));
    if (!response.ok) throw Error('Model asset unavailable: ' + response.status);
    return response;
  };
  assets ??= Promise.all([
    fetchAsset('./models/liveaction-webnn.json').then((response) => response.json()),
    fetchAsset('./models/liveaction-webnn.bin').then((response) => response.arrayBuffer()),
  ]).catch(error => { assets = undefined; throw error; });
  return assets;
}

export async function createLiveAction(width, height, device, startup = () => {}, deviceType = 'npu') {
  if (!navigator.ml || !globalThis.MLGraphBuilder) throw new Error('WebNN is unavailable');
  const [graphData, bytes] = await loadGraph();
  const context = await navigator.ml.createContext({ deviceType });
  try {
    const builder = new MLGraphBuilder(context);
    const dataType = 'float16';
    const inputShape = [1, height, width, 3];
    const source = builder.input('input', { dataType, shape: inputShape });
    const values = new Map([['input', source]]);
    const constants = new Float32Array(bytes);
    for (const [name, [shape, offset]] of Object.entries(graphData.values)) {
      const data = constants.subarray(offset, offset + shape.reduce((len, axis) => len * axis, 1));
      values.set(name, builder.constant({ dataType, shape }, new Float16Array(data)));
    }
    for (const [type, names, name, attrs] of graphData.nodes) {
      const [x, y, z] = names.map((key) => values.get(key));
      let operand;
      switch (type) {
        case 'Conv': {
          const [top, left, bottom, right] = attrs.pads;
          operand = builder.conv2d(x, y, {
            bias: z, padding: [top, bottom, left, right], strides: attrs.strides, dilations: attrs.dilations,
            groups: attrs.group, inputLayout: 'nhwc', filterLayout: 'ohwi',
          });
          break;
        }
        case 'Sigmoid': operand = builder.sigmoid(x); break;
        case 'Mul': operand = builder.mul(x, y); break;
        case 'Add': operand = builder.add(x, y); break;
        case 'Sub': operand = builder.sub(x, y); break;
        case 'Concat': operand = builder.concat(names.map((key) => values.get(key)), 3); break;
        case 'DepthToSpace': {
          if (attrs.mode !== 'CRD' || attrs.blocksize !== 2) throw new Error('Unexpected LiveAction pixel shuffle');
          // WebGPU does the final pixel shuffle and clamps the RGB output.
          operand = x;
          break;
        }
        case 'Clip': operand = x; break;
        default: throw new Error(`Unsupported LiveAction operator ${type}`);
      }
      values.set(name, operand);
    }
    const result = values.get('output');
    let shared;
    if (device && context.createExportableTensor && context.exportToGPU) {
      const input = await context.createExportableTensor({ dataType, shape: inputShape }, device).catch(() => null);
      if (input) {
        const output = await context.createExportableTensor({ dataType, shape: result.shape }, device).catch(() => null);
        if (output) shared = { input, output };
        else input.destroy();
      }
    }
    if (shared) {
      const done = builder.slice(result, [0, 0, 0, 0], [1, 1, 1, 1]);
      startup('compile');
      const graph = await builder.build({ output: result, done });
      const signal = await context.createTensor({ dataType, shape: done.shape, readable: true });
      const inputs = { input: shared.input };
      const outputs = { output: shared.output, done: signal };
      const completion = new Float16Array(1);
      return {
        borrowInput: () => context.exportToGPU(shared.input),
        async dispatch() {
          context.dispatch(graph, inputs, outputs);
          // Wait for one value so the presentation queue stays free during inference.
          await context.readTensor(signal, completion);
          return context.exportToGPU(shared.output);
        },
        lost: context.lost, destroy: () => context.destroy(),
      };
    }
    startup('compile');
    const graph = await builder.build({ output: result });
    const [input, output] = await Promise.all([
      context.createTensor({ dataType, shape: inputShape, writable: true }),
      context.createTensor({ dataType, shape: result.shape, readable: true }),
    ]);
    const destination = new Float16Array(12 * width * height);
    const inputs = { input };
    const outputs = { output };
    async function infer(rgb) {
      context.writeTensor(input, rgb);
      context.dispatch(graph, inputs, outputs);
      await context.readTensor(output, destination);
      return destination;
    }
    return { infer, lost: context.lost, destroy: () => context.destroy() };
  } catch (error) {
    context.destroy();
    throw error;
  }
}
