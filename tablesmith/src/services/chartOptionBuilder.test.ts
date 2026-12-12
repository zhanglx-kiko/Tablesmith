import { describe, expect, it } from 'vitest';
import {
  buildChartOption,
  PALETTE_THEMES,
  resolvePaletteColors,
  type ChartVisualConfig,
} from './chartOptionBuilder';
import type { ChartSeriesPayload } from '../types';

const samplePayload: ChartSeriesPayload = {
  categories: ['华东', '华南', '华北'],
  series: [
    { name: '销售额', renderAs: 'bar', yAxisIndex: 0, values: [120, null, 300] },
    { name: '毛利率', renderAs: 'line', yAxisIndex: 1, values: [0.32, null, 0.45] },
  ],
  aggregatedOrSampled: false,
  appliedStrategy: 'raw',
  sourceRowCount: 3,
};

const baseVisual: ChartVisualConfig = {
  chartType: 'combo',
  barStackMode: 'grouped',
  smoothLine: false,
  showSymbols: true,
  donutPie: false,
  paletteTheme: 'business',
  lightness: 50,
  showLabels: true,
  showGrid: true,
  xLabelRotate: 0,
  isDark: true,
};

describe('chartOptionBuilder', () => {
  it('ships all 8 named palettes and adjusts HSL lightness smoothly', () => {
    expect(PALETTE_THEMES).toHaveLength(8);
    const defaultColors = resolvePaletteColors('business', 50);
    const lighterColors = resolvePaletteColors('business', 75);
    const darkerColors = resolvePaletteColors('business', 25);
    expect(defaultColors[0]).toBe('#2563eb');
    expect(lighterColors[0]).not.toBe(defaultColors[0]);
    expect(darkerColors[0]).not.toBe(defaultColors[0]);
  });

  it('builds dual-axis combo with null gap preservation and WCAG AA 3px halo labels', () => {
    const opt = buildChartOption(samplePayload, baseVisual);
    expect(Array.isArray(opt.yAxis)).toBe(true);
    expect((opt.yAxis as unknown[]).length).toBe(2);
    const series = opt.series as Array<Record<string, unknown>>;
    expect(series).toHaveLength(2);
    expect(series[0]?.type).toBe('bar');
    expect(series[0]?.yAxisIndex).toBe(0);
    expect(series[1]?.type).toBe('line');
    expect(series[1]?.yAxisIndex).toBe(1);
    expect(series[1]?.connectNulls).toBe(false);
    // Null values remain null (never converted to 0)
    expect((series[0]?.data as Array<number | null>)[1]).toBeNull();
    expect((series[1]?.data as Array<number | null>)[1]).toBeNull();
    // 3px halo stroke in dark mode
    const label = series[0]?.label as Record<string, unknown>;
    expect(label.textBorderWidth).toBe(3);
    expect(label.color).toBe('#f8fafc');
    expect(label.textBorderColor).toBe('#0f172a');
  });

  it('inverts halo label colors in light mode and supports 100% stacked bars', () => {
    const opt = buildChartOption(samplePayload, {
      ...baseVisual,
      chartType: 'bar',
      barStackMode: 'percent_stacked',
      isDark: false,
    });
    const series = opt.series as Array<Record<string, unknown>>;
    const label = series[0]?.label as Record<string, unknown>;
    expect(label.color).toBe('#0f172a');
    expect(label.textBorderColor).toBe('#ffffff');
    expect(label.textBorderWidth).toBe(3);
    // Missing point stays null in percent stacked mode
    expect((series[0]?.data as Array<number | null>)[1]).toBeNull();
  });

  it('supports pie/donut, area, line and scatter chart types', () => {
    for (const chartType of ['line', 'bar', 'area', 'pie', 'scatter', 'combo'] as const) {
      const opt = buildChartOption(samplePayload, { ...baseVisual, chartType, donutPie: true });
      expect(opt.series).toBeDefined();
    }
  });
});
