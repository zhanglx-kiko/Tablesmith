import * as echarts from 'echarts';
import type { EChartsOption } from 'echarts';

/**
 * Render an ECharts option into an off-screen SVG container, extract the pure `<svg>` markup,
 * and synchronously dispose the instance + detach the DOM node for zero memory leak (SDD §6.3).
 */
export function renderOptionToSvgString(
  option: EChartsOption,
  width = 820,
  height = 380,
): string {
  const host = document.createElement('div');
  host.style.position = 'fixed';
  host.style.left = '-10000px';
  host.style.top = '-10000px';
  host.style.width = `${width}px`;
  host.style.height = `${height}px`;
  host.style.pointerEvents = 'none';
  document.body.appendChild(host);

  let chart: echarts.ECharts | null = null;
  try {
    chart = echarts.init(host, undefined, {
      renderer: 'svg',
      width,
      height,
    });
    chart.setOption({ ...option, animation: false }, true);
    const svg = chart.renderToSVGString();
    return svg;
  } finally {
    if (chart) {
      chart.dispose();
    }
    if (host.parentNode) {
      host.parentNode.removeChild(host);
    }
  }
}

/**
 * Convert an active ECharts Canvas instance into a 2x high-DPI PNG `Uint8Array`
 * for zero-bloat binary IPC transfer (`save_binary_file`).
 */
export function chartInstanceToPngBytes(
  instance: echarts.ECharts,
  backgroundColor: string,
): Uint8Array {
  const dataUrl = instance.getDataURL({
    type: 'png',
    pixelRatio: 2,
    backgroundColor,
  });
  const base64 = dataUrl.split(',')[1] ?? '';
  const binary = window.atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}
