import type { EChartsOption, SeriesOption } from 'echarts';
import type { BarStackMode, ChartSeriesPayload, ChartType, PaletteTheme } from '../types';

export interface PaletteMeta {
  id: PaletteTheme;
  label: string;
  colors: readonly string[];
}

export const PALETTE_THEMES: readonly PaletteMeta[] = [
  {
    id: 'business',
    label: '商务经典',
    colors: ['#2563eb', '#0ea5e9', '#14b8a6', '#6366f1', '#8b5cf6', '#f59e0b'],
  },
  {
    id: 'tech',
    label: '科技青靛',
    colors: ['#06b6d4', '#3b82f6', '#8b5cf6', '#10b981', '#f43f5e', '#eab308'],
  },
  {
    id: 'morandi',
    label: '莫兰迪雅致',
    colors: ['#6b8e9b', '#8fa89b', '#c49a84', '#9e8fb2', '#b8a88a', '#7c8b99'],
  },
  {
    id: 'sunset',
    label: '日落暖调',
    colors: ['#ea580c', '#f97316', '#f59e0b', '#e11d48', '#d946ef', '#8b5cf6'],
  },
  {
    id: 'ocean',
    label: '深海蔚蓝',
    colors: ['#0284c7', '#0369a1', '#0891b2', '#0d9488', '#2563eb', '#4f46e5'],
  },
  {
    id: 'purple',
    label: '极光紫韵',
    colors: ['#7c3aed', '#9333ea', '#c026d3', '#6366f1', '#ec4899', '#3b82f6'],
  },
  {
    id: 'emerald',
    label: '森林翠绿',
    colors: ['#059669', '#10b981', '#0d9488', '#65a30d', '#0284c7', '#eab308'],
  },
  {
    id: 'amber',
    label: '琥珀流金',
    colors: ['#d97706', '#f59e0b', '#ea580c', '#ca8a04', '#0d9488', '#2563eb'],
  },
] as const;

function hexToHsl(hex: string): [number, number, number] {
  const clean = hex.replace('#', '');
  const r = parseInt(clean.slice(0, 2), 16) / 255;
  const g = parseInt(clean.slice(2, 4), 16) / 255;
  const b = parseInt(clean.slice(4, 6), 16) / 255;
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const l = (max + min) / 2;
  if (max === min) return [0, 0, l * 100];
  const d = max - min;
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  let h = 0;
  if (max === r) h = (g - b) / d + (g < b ? 6 : 0);
  else if (max === g) h = (b - r) / d + 2;
  else h = (r - g) / d + 4;
  return [h * 60, s * 100, l * 100];
}

function hslToHex(h: number, s: number, l: number): string {
  const sn = s / 100;
  const ln = l / 100;
  const k = (n: number): number => (n + h / 30) % 12;
  const a = sn * Math.min(ln, 1 - ln);
  const f = (n: number): number =>
    ln - a * Math.max(-1, Math.min(k(n) - 3, Math.min(9 - k(n), 1)));
  const toHex = (x: number): string =>
    Math.round(Math.max(0, Math.min(255, x * 255)))
      .toString(16)
      .padStart(2, '0');
  return `#${toHex(f(0))}${toHex(f(8))}${toHex(f(4))}`;
}

/** Shift palette colors smoothly by lightness slider (`20 ~ 80`, default `50`). */
export function resolvePaletteColors(theme: PaletteTheme, lightness: number): string[] {
  const entry = PALETTE_THEMES.find((p) => p.id === theme) ?? PALETTE_THEMES[0];
  const baseColors = entry?.colors ?? ['#2563eb'];
  const clamped = Math.max(20, Math.min(80, lightness));
  if (Math.abs(clamped - 50) < 0.5) {
    return [...baseColors];
  }
  const delta = clamped - 50;
  return baseColors.map((hex) => {
    const [h, s, l] = hexToHsl(hex);
    const nextL = Math.max(18, Math.min(84, l + delta * 0.65));
    return hslToHex(h, s, nextL);
  });
}

export interface ChartVisualConfig {
  chartType: ChartType;
  barStackMode: BarStackMode;
  smoothLine: boolean;
  showSymbols: boolean;
  donutPie: boolean;
  paletteTheme: PaletteTheme;
  lightness: number;
  showLabels: boolean;
  showGrid: boolean;
  xLabelRotate: 0 | 30 | 45 | 90;
  title?: string;
  isDark: boolean;
  forStaticExport?: boolean;
  fontFamily?: string;
}

function formatCompactNum(val: number): string {
  if (!Number.isFinite(val)) return '';
  if (Math.abs(val) >= 1e8) return `${(val / 1e8).toFixed(2)}亿`;
  if (Math.abs(val) >= 1e4) return `${(val / 1e4).toFixed(1)}万`;
  return Number.isInteger(val) ? val.toLocaleString('zh-CN') : val.toFixed(2);
}

/**
 * Pure ECharts 6 option generator supporting all 6 chart types, dual Y-axis combo,
 * 8 palettes + HSL lightness shift, null-gap preservation, and WCAG AA 3px halo labels.
 */
export function buildChartOption(
  payload: ChartSeriesPayload,
  visual: ChartVisualConfig,
): EChartsOption {
  const colors = resolvePaletteColors(visual.paletteTheme, visual.lightness);
  const textColor = visual.isDark ? '#f1f5f9' : '#0f172a';
  const mutedColor = visual.isDark ? '#94a3b8' : '#475569';
  const splitLineColor = visual.isDark ? '#1e293b' : '#e2e8f0';
  const tooltipBg = visual.isDark ? '#0f172a' : '#ffffff';
  const tooltipBorder = visual.isDark ? '#334155' : '#cbd5e1';
  const resolvedFontFamily =
    visual.fontFamily ??
    (visual.forStaticExport
      ? 'Inter, Noto Sans SC, PingFang SC, Microsoft YaHei, sans-serif'
      : undefined);

  // WCAG AA 3px halo label configuration (SDD §5.5 & SRS §5.10.1)
  const haloLabel = {
    show: visual.showLabels,
    color: visual.isDark ? '#f8fafc' : '#0f172a',
    textBorderColor: visual.isDark ? '#0f172a' : '#ffffff',
    textBorderWidth: 3,
    fontSize: 11,
    fontWeight: 600 as const,
  };

  if (visual.chartType === 'pie') {
    const firstSeries = payload.series[0];
    const data = payload.categories
      .map((cat, idx) => ({
        name: cat || '(空白)',
        value: firstSeries?.values[idx] ?? null,
      }))
      .filter((d): d is { name: string; value: number } => d.value !== null && d.value > 0);

    return {
      animation: !visual.forStaticExport,
      backgroundColor: 'transparent',
      textStyle: resolvedFontFamily ? { fontFamily: resolvedFontFamily } : undefined,
      color: colors,
      title: visual.title
        ? {
            text: visual.title,
            left: 'center',
            top: 8,
            textStyle: { color: textColor, fontSize: 15, fontWeight: 600 },
          }
        : undefined,
      tooltip: {
        trigger: 'item',
        backgroundColor: tooltipBg,
        borderColor: tooltipBorder,
        textStyle: { color: textColor },
        formatter: '{b}: {c} ({d}%)',
      },
      legend: {
        type: 'scroll',
        bottom: 8,
        textStyle: { color: mutedColor, fontSize: 12 },
      },
      series: [
        {
          name: firstSeries?.name ?? '数值',
          type: 'pie',
          radius: visual.donutPie ? ['44%', '72%'] : '70%',
          center: ['50%', '50%'],
          data,
          label: {
            ...haloLabel,
            show: visual.showLabels,
            formatter: '{b}: {d}%',
          },
          emphasis: {
            itemStyle: {
              shadowBlur: 12,
              shadowColor: 'rgba(0,0,0,0.2)',
            },
          },
        },
      ],
    };
  }

  if (visual.chartType === 'scatter') {
    const s0 = payload.series[0];
    const s1 = payload.series[1];
    const points: Array<[number, number]> = [];
    for (let i = 0; i < payload.categories.length; i += 1) {
      const xNum = s1 ? s0?.values[i] : Number(payload.categories[i]);
      const yNum = s1 ? s1.values[i] : s0?.values[i];
      if (
        typeof xNum === 'number' &&
        Number.isFinite(xNum) &&
        typeof yNum === 'number' &&
        Number.isFinite(yNum)
      ) {
        points.push([xNum, yNum]);
      }
    }

    return {
      animation: !visual.forStaticExport,
      backgroundColor: 'transparent',
      textStyle: resolvedFontFamily ? { fontFamily: resolvedFontFamily } : undefined,
      color: colors,
      title: visual.title
        ? {
            text: visual.title,
            left: 16,
            top: 8,
            textStyle: { color: textColor, fontSize: 15, fontWeight: 600 },
          }
        : undefined,
      tooltip: {
        trigger: 'item',
        backgroundColor: tooltipBg,
        borderColor: tooltipBorder,
        textStyle: { color: textColor },
      },
      grid: { left: 56, right: 28, top: visual.title ? 48 : 32, bottom: 52, containLabel: true },
      xAxis: {
        type: 'value',
        axisLabel: { color: mutedColor },
        splitLine: { show: visual.showGrid, lineStyle: { color: splitLineColor } },
      },
      yAxis: {
        type: 'value',
        axisLabel: { color: mutedColor },
        splitLine: { show: visual.showGrid, lineStyle: { color: splitLineColor } },
      },
      series: [
        {
          name: s1 ? `${s0?.name ?? 'X'} vs ${s1.name}` : s0?.name ?? '散点',
          type: 'scatter',
          symbolSize: 8,
          data: points,
          label: { ...haloLabel, position: 'top' },
        },
      ],
    };
  }

  // Bar / Line / Area / Dual-Axis Combo
  const isPercentStack = visual.chartType === 'bar' && visual.barStackMode === 'percent_stacked';
  const isStacked =
    (visual.chartType === 'bar' && visual.barStackMode !== 'grouped') ||
    (visual.chartType === 'area' && visual.barStackMode === 'stacked');

  // Compute column totals for 100% stacked bar without mutating missing `null` entries
  const colTotals: number[] = isPercentStack
    ? payload.categories.map((_, idx) =>
        payload.series.reduce((sum, s) => {
          const v = s.values[idx];
          return v !== null && v !== undefined && Number.isFinite(v) ? sum + Math.abs(v) : sum;
        }, 0),
      )
    : [];

  const hasRightAxis =
    visual.chartType === 'combo' && payload.series.some((s) => s.yAxisIndex === 1);

  const seriesList: SeriesOption[] = payload.series.map((s) => {
    const mode =
      visual.chartType === 'combo'
        ? s.renderAs === 'line'
          ? 'line'
          : 'bar'
        : visual.chartType === 'area'
          ? 'line'
          : visual.chartType;

    const values: Array<number | null> = isPercentStack
      ? s.values.map((v, idx) => {
          if (v === null || v === undefined || !Number.isFinite(v)) return null;
          const total = colTotals[idx] ?? 0;
          return total > 0 ? Number(((v / total) * 100).toFixed(2)) : null;
        })
      : s.values;

    if (mode === 'bar') {
      return {
        name: s.name,
        type: 'bar',
        yAxisIndex: hasRightAxis ? s.yAxisIndex : 0,
        stack: isStacked ? 'total' : undefined,
        barMaxWidth: 42,
        data: values,
        label: {
          ...haloLabel,
          position: isStacked ? 'inside' : 'top',
          formatter: (params: unknown): string => {
            const p = params as { value?: unknown };
            if (typeof p.value !== 'number' || !Number.isFinite(p.value)) return '';
            return isPercentStack ? `${p.value.toFixed(1)}%` : formatCompactNum(p.value);
          },
        },
      };
    }

    return {
      name: s.name,
      type: 'line',
      yAxisIndex: hasRightAxis ? s.yAxisIndex : 0,
      stack: visual.chartType === 'area' && isStacked ? 'total' : undefined,
      smooth: visual.smoothLine,
      showSymbol: visual.showSymbols || payload.categories.length <= 40,
      symbolSize: 6,
      connectNulls: false, // RL-01: preserve genuine null gaps, never fill zero!
      areaStyle: visual.chartType === 'area' ? { opacity: 0.28 } : undefined,
      data: values,
      label: {
        ...haloLabel,
        position: 'top',
        formatter: (params: unknown): string => {
          const p = params as { value?: unknown };
          if (typeof p.value !== 'number' || !Number.isFinite(p.value)) return '';
          return formatCompactNum(p.value);
        },
      },
    };
  });

  const yAxes: NonNullable<EChartsOption['yAxis']> = hasRightAxis
    ? [
        {
          type: 'value',
          axisLabel: { color: mutedColor },
          splitLine: { show: visual.showGrid, lineStyle: { color: splitLineColor } },
        },
        {
          type: 'value',
          axisLabel: { color: mutedColor },
          splitLine: { show: false },
        },
      ]
    : [
        {
          type: 'value',
          max: isPercentStack ? 100 : undefined,
          axisLabel: {
            color: mutedColor,
            formatter: isPercentStack ? '{value}%' : undefined,
          },
          splitLine: { show: visual.showGrid, lineStyle: { color: splitLineColor } },
        },
      ];

  const needZoom = !visual.forStaticExport && payload.categories.length > 20;

  return {
    animation: !visual.forStaticExport,
    backgroundColor: 'transparent',
    textStyle: resolvedFontFamily ? { fontFamily: resolvedFontFamily } : undefined,
    color: colors,
    title: visual.title
      ? {
          text: visual.title,
          left: 16,
          top: 8,
          textStyle: { color: textColor, fontSize: 15, fontWeight: 600 },
        }
      : undefined,
    tooltip: {
      trigger: 'axis',
      axisPointer: { type: 'cross' },
      backgroundColor: tooltipBg,
      borderColor: tooltipBorder,
      textStyle: { color: textColor },
    },
    legend: {
      type: 'scroll',
      top: visual.title ? 34 : 6,
      textStyle: { color: mutedColor, fontSize: 12 },
    },
    grid: {
      left: 52,
      right: hasRightAxis ? 56 : 24,
      top: visual.title ? 68 : 42,
      bottom: needZoom ? 64 : 36,
      containLabel: true,
    },
    xAxis: {
      type: 'category',
      data: payload.categories.map((c) => c || '(空白)'),
      axisLine: { lineStyle: { color: splitLineColor } },
      axisLabel: {
        color: mutedColor,
        rotate: visual.xLabelRotate,
        overflow: 'truncate',
        width: 96,
      },
    },
    yAxis: yAxes,
    dataZoom: needZoom
      ? [
          { type: 'inside', xAxisIndex: 0 },
          {
            type: 'slider',
            xAxisIndex: 0,
            height: 20,
            bottom: 8,
            borderColor: splitLineColor,
            textStyle: { color: mutedColor },
          },
        ]
      : undefined,
    series: seriesList,
  };
}
