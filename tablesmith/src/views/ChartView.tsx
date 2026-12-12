import React, { useEffect, useMemo, useRef, useState } from 'react';
import * as echarts from 'echarts';
import {
  BarChart3,
  Download,
  Image as ImageIcon,
  Info,
  Loader2,
  Plus,
  Trash2,
} from 'lucide-react';
import EmptyDataState from '../components/common/EmptyDataState';
import {
  getSheetSteps,
  pickExportDir,
  queryChartSeries,
  saveBinaryFile,
  saveTextArtifact,
  unpackAppError,
  workspaceSetActive,
} from '../ipc/client';
import { useCancelableTask } from '../hooks/useCancelableTask';
import {
  PALETTE_THEMES,
  buildChartOption,
  resolvePaletteColors,
} from '../services/chartOptionBuilder';
import { chartInstanceToPngBytes, renderOptionToSvgString } from '../services/svgChartExporter';
import {
  selectActiveDataset,
  selectActiveSheet,
  selectEffectiveDark,
  useDataStore,
} from '../store/useDataStore';
import type {
  BarStackMode,
  ChartAggType,
  ChartSeriesPayload,
  ChartSeriesSpec,
  ChartType,
  PaletteTheme,
  SheetMeta,
} from '../types';

const CHART_TYPES: ReadonlyArray<{ type: ChartType; label: string }> = [
  { type: 'bar', label: '柱状图' },
  { type: 'line', label: '折线图' },
  { type: 'area', label: '面积图' },
  { type: 'combo', label: '双轴组合' },
  { type: 'pie', label: '饼图/环形' },
  { type: 'scatter', label: '散点图' },
];

function joinPath(dir: string, fileName: string): string {
  const clean = dir.replace(/[/\\]+$/, '');
  const sep = clean.includes('\\') ? '\\' : '/';
  return `${clean}${sep}${fileName}`;
}

const ChartView: React.FC = () => {
  const datasets = useDataStore((s) => s.datasets);
  const activeDatasetIndex = useDataStore((s) => s.activeDatasetIndex);
  const activeSheetIndex = useDataStore((s) => s.activeSheetIndex);
  const activeDataset = useDataStore(selectActiveDataset);
  const activeSheet = useDataStore(selectActiveSheet);
  const isDark = useDataStore(selectEffectiveDark);
  const setActiveSelection = useDataStore((s) => s.setActiveSelection);
  const lastExportDir = useDataStore((s) => s.lastExportDir);
  const setLastExportDir = useDataStore((s) => s.setLastExportDir);
  const pushToast = useDataStore((s) => s.pushToast);

  const chartTask = useCancelableTask();
  const chartContainerRef = useRef<HTMLDivElement | null>(null);
  const chartInstanceRef = useRef<echarts.ECharts | null>(null);

  const [useWorkingSteps, setUseWorkingSteps] = useState(false);
  const [previewMeta, setPreviewMeta] = useState<SheetMeta | null>(null);
  const [chartType, setChartType] = useState<ChartType>('bar');
  const [barStackMode, setBarStackMode] = useState<BarStackMode>('grouped');
  const [xField, setXField] = useState('');
  const [seriesSpecs, setSeriesSpecs] = useState<ChartSeriesSpec[]>([]);
  const [aggType, setAggType] = useState<ChartAggType>('sum');
  const [paletteTheme, setPaletteTheme] = useState<PaletteTheme>('business');
  const [lightness, setLightness] = useState(50);
  const [showLabels, setShowLabels] = useState(true);
  const [showGrid, setShowGrid] = useState(true);
  const [smoothLine, setSmoothLine] = useState(false);
  const [showSymbols, setShowSymbols] = useState(true);
  const [donutPie, setDonutPie] = useState(true);
  const [xLabelRotate, setXLabelRotate] = useState<0 | 30 | 45 | 90>(0);
  const [chartTitle, setChartTitle] = useState('');

  const [payload, setPayload] = useState<ChartSeriesPayload | null>(null);
  const [loading, setLoading] = useState(false);

  // Sync useWorkingSteps default when active sheet changes
  useEffect(() => {
    if (!activeSheet) {
      setUseWorkingSteps(false);
      setPreviewMeta(null);
      return;
    }
    setUseWorkingSteps(activeSheet.stepCount > 0);
    setChartTitle(activeSheet.name);
  }, [activeSheet]);

  // Load working-steps preview schema when plotting from working steps
  useEffect(() => {
    if (!activeSheet || !useWorkingSteps || activeSheet.stepCount === 0) {
      setPreviewMeta(null);
      return;
    }
    let alive = true;
    void getSheetSteps(activeSheet.sheetId)
      .then((res) => {
        if (alive) setPreviewMeta(res.workingSheetMeta);
      })
      .catch(() => {
        if (alive) setPreviewMeta(null);
      });
    return () => {
      alive = false;
    };
  }, [activeSheet, useWorkingSteps]);

  const effectiveSheet = useMemo<SheetMeta | null>(() => {
    if (!activeSheet) return null;
    if (useWorkingSteps && activeSheet.stepCount > 0) {
      return previewMeta;
    }
    return activeSheet;
  }, [activeSheet, useWorkingSteps, previewMeta]);

  // Auto-derive sensible X and numeric Y fields whenever effective schema changes
  useEffect(() => {
    if (!effectiveSheet || effectiveSheet.headers.length === 0) return;
    const textIdx = effectiveSheet.columnProfiles.findIndex((p) => p === 'text' || p === 'date');
    const chosenXIdx = textIdx >= 0 ? textIdx : 0;
    const chosenX = effectiveSheet.headers[chosenXIdx] ?? effectiveSheet.headers[0] ?? '';

    const numCols = effectiveSheet.headers.filter(
      (_, i) => i !== chosenXIdx && effectiveSheet.columnProfiles[i] === 'number',
    );
    const fallbackY =
      numCols[0] ??
      effectiveSheet.headers.find((h) => h !== chosenX) ??
      effectiveSheet.headers[0] ??
      '';

    setXField(chosenX);
    const initialSeries: ChartSeriesSpec[] = fallbackY
      ? [
          {
            yField: fallbackY,
            renderAs: 'bar',
            yAxisIndex: 0,
            agg: 'sum',
          },
        ]
      : [];
    if (numCols[1]) {
      initialSeries.push({
        yField: numCols[1],
        renderAs: 'line',
        yAxisIndex: 1,
        agg: 'sum',
      });
    }
    setSeriesSpecs(initialSeries);
  }, [effectiveSheet]);

  // Query backend aggregated/sampled chart series
  useEffect(() => {
    if (!activeSheet || !effectiveSheet || !xField || seriesSpecs.length === 0) {
      setPayload(null);
      return;
    }
    const headerSet = new Set(effectiveSheet.headers);
    if (!headerSet.has(xField) || seriesSpecs.some((s) => !headerSet.has(s.yField))) {
      return;
    }

    const taskId = chartTask.beginTask('chart');
    setLoading(true);
    const effectiveSeries = seriesSpecs.map((s) => ({
      ...s,
      agg: aggType,
    }));

    void queryChartSeries({
      sheetId: activeSheet.sheetId,
      config: {
        chartType,
        barStackMode,
        xField,
        series: effectiveSeries,
        maxPoints: 2000,
      },
      useWorkingSteps,
      taskId,
    })
      .then((res) => {
        if (chartTask.isCurrent(taskId)) {
          setPayload(res);
        }
      })
      .catch((err: unknown) => {
        const appErr = unpackAppError(err);
        if (appErr.code !== 'CANCELLED' && chartTask.isCurrent(taskId)) {
          pushToast({
            type: 'error',
            message: `图表数据计算失败：${appErr.message}`,
            persistent: true,
          });
        }
      })
      .finally(() => {
        if (chartTask.isCurrent(taskId)) {
          setLoading(false);
          chartTask.clearIfCurrent(taskId);
        }
      });
  }, [
    activeSheet,
    effectiveSheet,
    xField,
    seriesSpecs,
    chartType,
    barStackMode,
    aggType,
    useWorkingSteps,
    chartTask,
    pushToast,
  ]);

  const option = useMemo(() => {
    if (!payload) return null;
    return buildChartOption(payload, {
      chartType,
      barStackMode,
      smoothLine,
      showSymbols,
      donutPie,
      paletteTheme,
      lightness,
      showLabels,
      showGrid,
      xLabelRotate,
      title: chartTitle.trim() || undefined,
      isDark,
    });
  }, [
    payload,
    chartType,
    barStackMode,
    smoothLine,
    showSymbols,
    donutPie,
    paletteTheme,
    lightness,
    showLabels,
    showGrid,
    xLabelRotate,
    chartTitle,
    isDark,
  ]);

  // Controlled ECharts 5.6 lifecycle (ADR-10: useRef + ResizeObserver + dispose cleanup)
  useEffect(() => {
    const el = chartContainerRef.current;
    if (!el) return;

    const instance = echarts.init(el, undefined, { renderer: 'canvas' });
    chartInstanceRef.current = instance;

    const ro = new ResizeObserver(() => {
      chartInstanceRef.current?.resize();
    });
    ro.observe(el);

    return () => {
      ro.disconnect();
      instance.dispose();
      chartInstanceRef.current = null;
    };
  }, [activeSheet?.sheetId]);

  useEffect(() => {
    if (chartInstanceRef.current && option) {
      chartInstanceRef.current.setOption(option, { notMerge: true });
    }
  }, [option]);

  if (!activeDataset || !activeSheet) {
    return (
      <EmptyDataState
        title="尚未加载可视化数据源"
        description="导入本地数据文件后，即可在此配置柱状、折线、面积、双轴组合、饼图与散点图，并导出 2x PNG 或矢量 SVG。"
      />
    );
  }

  const ensureExportDir = async (): Promise<string | null> => {
    if (lastExportDir) return lastExportDir;
    const res = await pickExportDir();
    if (res.dirPath) {
      setLastExportDir(res.dirPath);
      return res.dirPath;
    }
    return null;
  };

  const handleExportPng = async (): Promise<void> => {
    const inst = chartInstanceRef.current;
    if (!inst) return;
    try {
      const dir = await ensureExportDir();
      if (!dir) return;
      const bytes = chartInstanceToPngBytes(inst, isDark ? '#0e1524' : '#ffffff');
      const base = (chartTitle.trim() || activeSheet.name).replace(/[/\\:*?"<>|]/g, '_');
      const res = await saveBinaryFile(joinPath(dir, `${base}.png`), bytes);
      pushToast({
        type: 'success',
        message: `已导出高清 2x PNG：${res.savedPath}`,
        actionLabel: '在文件夹中显示',
        actionPath: res.savedPath,
      });
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    }
  };

  const handleExportSvg = async (): Promise<void> => {
    if (!payload) return;
    try {
      const dir = await ensureExportDir();
      if (!dir) return;
      const staticOpt = buildChartOption(payload, {
        chartType,
        barStackMode,
        smoothLine,
        showSymbols,
        donutPie,
        paletteTheme,
        lightness,
        showLabels,
        showGrid,
        xLabelRotate,
        title: chartTitle.trim() || undefined,
        isDark,
        forStaticExport: true,
      });
      const svg = renderOptionToSvgString(staticOpt, 960, 520);
      const base = (chartTitle.trim() || activeSheet.name).replace(/[/\\:*?"<>|]/g, '_');
      const res = await saveTextArtifact(joinPath(dir, `${base}.svg`), svg);
      pushToast({
        type: 'success',
        message: `已导出矢量 SVG：${res.savedPath}`,
        actionLabel: '在文件夹中显示',
        actionPath: res.savedPath,
      });
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    }
  };

  const availableHeaders = effectiveSheet?.headers ?? activeSheet.headers;

  const addSeries = (): void => {
    const unused = availableHeaders.find(
      (h) => h !== xField && !seriesSpecs.some((s) => s.yField === h),
    );
    const nextField = unused ?? availableHeaders[0];
    if (!nextField) return;
    setSeriesSpecs((prev) => [
      ...prev,
      {
        yField: nextField,
        renderAs: chartType === 'combo' ? 'line' : 'bar',
        yAxisIndex: chartType === 'combo' && prev.length > 0 ? 1 : 0,
        agg: aggType,
      },
    ]);
  };

  return (
    <div className="h-full w-full flex overflow-hidden bg-slate-50 dark:bg-[#0b0f19]">
      {/* Left config panel */}
      <aside className="w-80 shrink-0 h-full overflow-y-auto border-r border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] p-4 space-y-4 text-xs">
        <div className="flex items-center gap-2 font-semibold text-sm text-slate-900 dark:text-slate-100">
          <BarChart3 className="w-4 h-4 text-blue-600 dark:text-blue-400" />
          <span>图表配置</span>
        </div>

        {/* Source selection */}
        <div className="space-y-2">
          <div>
            <label className="block text-slate-500 dark:text-slate-400 mb-1">数据文件</label>
            <select
              aria-label="图表数据文件"
              value={activeDatasetIndex}
              onChange={(e) => {
                const idx = Number(e.target.value);
                setActiveSelection(idx, 0);
                void workspaceSetActive(idx, 0).catch(() => {});
              }}
              className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
            >
              {datasets.map((ds, idx) => (
                <option key={ds.datasetId} value={idx}>
                  {ds.fileName}
                </option>
              ))}
            </select>
          </div>
          <div>
            <label className="block text-slate-500 dark:text-slate-400 mb-1">工作表</label>
            <select
              aria-label="图表工作表"
              value={activeSheetIndex}
              onChange={(e) => {
                const shIdx = Number(e.target.value);
                setActiveSelection(activeDatasetIndex, shIdx);
                void workspaceSetActive(activeDatasetIndex, shIdx).catch(() => {});
              }}
              className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
            >
              {activeDataset.sheets.map((sh, idx) => (
                <option key={sh.sheetId} value={idx}>
                  {sh.name}
                </option>
              ))}
            </select>
          </div>
          {activeSheet.stepCount > 0 && (
            <label className="flex items-center gap-2 cursor-pointer text-[11px] text-blue-700 dark:text-blue-300">
              <input
                type="checkbox"
                checked={useWorkingSteps}
                onChange={(e) => setUseWorkingSteps(e.target.checked)}
              />
              <span>基于加工预览结果绘制（{activeSheet.stepCount} 步）</span>
            </label>
          )}
        </div>

        {/* Chart type */}
        <div className="space-y-2 pt-3 border-t border-slate-200 dark:border-slate-800">
          <div className="font-medium text-slate-700 dark:text-slate-300">图型</div>
          <div className="grid grid-cols-3 gap-1.5">
            {CHART_TYPES.map((ct) => (
              <button
                key={ct.type}
                type="button"
                onClick={() => setChartType(ct.type)}
                className={`py-1.5 px-2 rounded-md border text-center whitespace-nowrap transition-colors ${
                  chartType === ct.type
                    ? 'bg-blue-600 text-white border-blue-600 font-medium'
                    : 'border-slate-200 dark:border-slate-700 text-slate-700 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-800'
                }`}
              >
                {ct.label}
              </button>
            ))}
          </div>

          {chartType === 'bar' && (
            <div className="grid grid-cols-3 gap-1 p-1 rounded-lg bg-slate-100 dark:bg-slate-800/80">
              {(
                [
                  { v: 'grouped', l: '并排' },
                  { v: 'stacked', l: '堆叠' },
                  { v: 'percent_stacked', l: '百分比' },
                ] as const
              ).map((m) => (
                <button
                  key={m.v}
                  type="button"
                  onClick={() => setBarStackMode(m.v)}
                  className={`py-1 rounded text-[11px] whitespace-nowrap ${
                    barStackMode === m.v
                      ? 'bg-white dark:bg-[#0e1524] text-blue-600 dark:text-blue-400 font-semibold shadow-sm'
                      : 'text-slate-600 dark:text-slate-400'
                  }`}
                >
                  {m.l}
                </button>
              ))}
            </div>
          )}
        </div>

        {/* Axis & multi-series mapping */}
        <div className="space-y-2.5 pt-3 border-t border-slate-200 dark:border-slate-800">
          <div>
            <label className="block text-slate-600 dark:text-slate-300 mb-1">
              维度列（X 轴 / 分类）
            </label>
            <select
              value={xField}
              onChange={(e) => setXField(e.target.value)}
              className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
            >
              {availableHeaders.map((h) => (
                <option key={h} value={h}>
                  {h}
                </option>
              ))}
            </select>
          </div>

          <div>
            <div className="flex items-center justify-between mb-1">
              <span className="text-slate-600 dark:text-slate-300">度量序列（Y 轴）</span>
              <button
                type="button"
                onClick={addSeries}
                className="inline-flex items-center gap-0.5 text-blue-600 dark:text-blue-400 hover:underline"
              >
                <Plus className="w-3 h-3" />
                添加序列
              </button>
            </div>
            <div className="space-y-1.5">
              {seriesSpecs.map((spec, idx) => (
                <div
                  key={idx}
                  className="p-2 rounded-lg border border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827] space-y-1.5"
                >
                  <div className="flex items-center gap-1.5">
                    <select
                      value={spec.yField}
                      onChange={(e) =>
                        setSeriesSpecs((prev) =>
                          prev.map((s, i) => (i === idx ? { ...s, yField: e.target.value } : s)),
                        )
                      }
                      className="flex-1 min-w-0 px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    >
                      {availableHeaders.map((h) => (
                        <option key={h} value={h}>
                          {h}
                        </option>
                      ))}
                    </select>
                    {seriesSpecs.length > 1 && (
                      <button
                        type="button"
                        aria-label="删除序列"
                        onClick={() =>
                          setSeriesSpecs((prev) => prev.filter((_, i) => i !== idx))
                        }
                        className="p-1 text-slate-400 hover:text-rose-500"
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    )}
                  </div>

                  {chartType === 'combo' && (
                    <div className="flex items-center justify-between gap-1.5 text-[11px]">
                      <div className="inline-flex rounded border border-slate-300 dark:border-slate-700 overflow-hidden">
                        {(['bar', 'line'] as const).map((r) => (
                          <button
                            key={r}
                            type="button"
                            onClick={() =>
                              setSeriesSpecs((prev) =>
                                prev.map((s, i) => (i === idx ? { ...s, renderAs: r } : s)),
                              )
                            }
                            className={`px-2 py-0.5 ${
                              spec.renderAs === r
                                ? 'bg-blue-600 text-white'
                                : 'bg-white dark:bg-[#0b0f19] text-slate-600 dark:text-slate-300'
                            }`}
                          >
                            {r === 'bar' ? '柱' : '线'}
                          </button>
                        ))}
                      </div>
                      <div className="inline-flex rounded border border-slate-300 dark:border-slate-700 overflow-hidden">
                        {([0, 1] as const).map((ax) => (
                          <button
                            key={ax}
                            type="button"
                            onClick={() =>
                              setSeriesSpecs((prev) =>
                                prev.map((s, i) => (i === idx ? { ...s, yAxisIndex: ax } : s)),
                              )
                            }
                            className={`px-2 py-0.5 ${
                              spec.yAxisIndex === ax
                                ? 'bg-blue-600 text-white'
                                : 'bg-white dark:bg-[#0b0f19] text-slate-600 dark:text-slate-300'
                            }`}
                          >
                            {ax === 0 ? '左轴' : '右轴'}
                          </button>
                        ))}
                      </div>
                    </div>
                  )}
                </div>
              ))}
            </div>
          </div>

          <div>
            <label className="block text-slate-600 dark:text-slate-300 mb-1">分组聚合方式</label>
            <select
              value={aggType}
              onChange={(e) => setAggType(e.target.value as ChartAggType)}
              className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
            >
              <option value="sum">按 X 轴分组求和</option>
              <option value="avg">按 X 轴分组均值</option>
              <option value="count">按 X 轴分组计数</option>
              <option value="max">按 X 轴分组最大值</option>
              <option value="min">按 X 轴分组最小值</option>
              <option value="none">原始明细（超 2,000 行自动等距采样）</option>
            </select>
          </div>
        </div>

        {/* Visual appearance: 8 palettes + lightness + labels */}
        <div className="space-y-2.5 pt-3 border-t border-slate-200 dark:border-slate-800">
          <div>
            <label className="block text-slate-600 dark:text-slate-300 mb-1">图表标题</label>
            <input
              type="text"
              value={chartTitle}
              onChange={(e) => setChartTitle(e.target.value)}
              placeholder="输入图表标题…"
              className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
            />
          </div>

          <div>
            <div className="text-slate-600 dark:text-slate-300 mb-1.5">配色方案（8 套专业色板）</div>
            <div className="grid grid-cols-2 gap-1.5">
              {PALETTE_THEMES.map((pal) => {
                const active = paletteTheme === pal.id;
                const previewColors = resolvePaletteColors(pal.id, lightness).slice(0, 4);
                return (
                  <button
                    key={pal.id}
                    type="button"
                    onClick={() => setPaletteTheme(pal.id)}
                    className={`p-1.5 rounded-md border flex items-center justify-between gap-1 text-[11px] ${
                      active
                        ? 'border-blue-500 bg-blue-50/70 dark:bg-blue-950/40 font-semibold'
                        : 'border-slate-200 dark:border-slate-800 hover:bg-slate-50 dark:hover:bg-slate-800'
                    }`}
                  >
                    <span className="truncate">{pal.label}</span>
                    <span className="flex items-center gap-0.5 shrink-0">
                      {previewColors.map((hex, i) => (
                        <span
                          key={i}
                          className="w-2.5 h-2.5 rounded-full"
                          style={{ backgroundColor: hex }}
                        />
                      ))}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>

          <div>
            <div className="flex items-center justify-between text-[11px] text-slate-600 dark:text-slate-300 mb-1">
              <span>色板明度调节</span>
              <span className="tabular-nums">{lightness}%</span>
            </div>
            <input
              type="range"
              min={20}
              max={80}
              value={lightness}
              onChange={(e) => setLightness(Number(e.target.value))}
              className="w-full accent-blue-600"
            />
          </div>

          <div className="grid grid-cols-2 gap-2 pt-1">
            <label className="flex items-center gap-1.5 cursor-pointer">
              <input
                type="checkbox"
                checked={showLabels}
                onChange={(e) => setShowLabels(e.target.checked)}
              />
              <span>数值标签</span>
            </label>
            <label className="flex items-center gap-1.5 cursor-pointer">
              <input
                type="checkbox"
                checked={showGrid}
                onChange={(e) => setShowGrid(e.target.checked)}
              />
              <span>网格线</span>
            </label>
            {(chartType === 'line' || chartType === 'area' || chartType === 'combo') && (
              <>
                <label className="flex items-center gap-1.5 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={smoothLine}
                    onChange={(e) => setSmoothLine(e.target.checked)}
                  />
                  <span>平滑曲线</span>
                </label>
                <label className="flex items-center gap-1.5 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={showSymbols}
                    onChange={(e) => setShowSymbols(e.target.checked)}
                  />
                  <span>数据点标记</span>
                </label>
              </>
            )}
            {chartType === 'pie' && (
              <label className="flex items-center gap-1.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={donutPie}
                  onChange={(e) => setDonutPie(e.target.checked)}
                />
                <span>环形展示</span>
              </label>
            )}
          </div>

          {chartType !== 'pie' && chartType !== 'scatter' && (
            <div className="flex items-center justify-between gap-2">
              <span className="text-slate-600 dark:text-slate-300">X 轴标签倾角</span>
              <select
                value={xLabelRotate}
                onChange={(e) => setXLabelRotate(Number(e.target.value) as 0 | 30 | 45 | 90)}
                className="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
              >
                <option value={0}>0° 水平</option>
                <option value={30}>30° 倾斜</option>
                <option value={45}>45° 倾斜</option>
                <option value={90}>90° 垂直</option>
              </select>
            </div>
          )}
        </div>
      </aside>

      {/* Right chart canvas */}
      <div className="flex-1 min-w-0 flex flex-col overflow-hidden">
        <header className="h-12 px-4 flex items-center justify-between gap-3 border-b border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] shrink-0">
          <div className="flex items-center gap-2 text-xs text-slate-600 dark:text-slate-300 min-w-0">
            {payload?.aggregatedOrSampled && (
              <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md bg-blue-50 dark:bg-blue-950/50 text-blue-700 dark:text-blue-300 border border-blue-200 dark:border-blue-800/70 truncate">
                <Info className="w-3.5 h-3.5 shrink-0" />
                {payload.appliedStrategy === 'grouped_agg'
                  ? `已基于全量 ${payload.sourceRowCount.toLocaleString('zh-CN')} 行完成后端分组聚合（${payload.categories.length} 个分类）`
                  : `原表共 ${payload.sourceRowCount.toLocaleString('zh-CN')} 行，已按等距采样压缩至 ${payload.categories.length} 点以保持 60fps`}
              </span>
            )}
            {loading && (
              <span className="inline-flex items-center gap-1 text-slate-500">
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
                计算中…
              </span>
            )}
          </div>
          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              disabled={!payload}
              onClick={() => void handleExportPng()}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium border border-slate-300 dark:border-slate-700 text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 whitespace-nowrap"
            >
              <ImageIcon className="w-3.5 h-3.5" />
              导出 2x PNG
            </button>
            <button
              type="button"
              disabled={!payload}
              onClick={() => void handleExportSvg()}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-blue-600 hover:bg-blue-700 text-white disabled:opacity-40 whitespace-nowrap"
            >
              <Download className="w-3.5 h-3.5" />
              导出矢量 SVG
            </button>
          </div>
        </header>

        <div className="flex-1 min-h-0 p-4">
          <div className="w-full h-full rounded-xl border border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] p-2">
            <div ref={chartContainerRef} className="w-full h-full" />
          </div>
        </div>
      </div>
    </div>
  );
};

export default ChartView;
