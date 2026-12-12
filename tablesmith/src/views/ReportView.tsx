import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import * as echarts from 'echarts';
import {
  ArrowDown,
  ArrowUp,
  BarChart3,
  Copy,
  Download,
  FileText,
  Heading1,
  Layers,
  LayoutGrid,
  Loader2,
  Printer,
  Scissors,
  Table2,
  Trash2,
} from 'lucide-react';
import EmptyDataState from '../components/common/EmptyDataState';
import {
  exportVectorPdf,
  pickExportDir,
  queryChartSeries,
  queryKpiMetrics,
  querySheetPage,
  unpackAppError,
} from '../ipc/client';
import { createTaskId } from '../ipc/progress';
import { useGlobalShortcuts } from '../hooks/useGlobalShortcuts';
import { buildChartOption } from '../services/chartOptionBuilder';
import {
  parseSafeMarkdown,
  type InlineSpan,
} from '../services/markdownSanitizer';
import { renderOptionToSvgString } from '../services/svgChartExporter';
import {
  selectActiveDataset,
  selectActiveSheet,
  useDataStore,
} from '../store/useDataStore';
import type {
  ChartSeriesPayload,
  KpiMetricResult,
  PageRow,
  ReportBlock,
  ReportChartSource,
  ReportDocumentSpec,
  ReportFontFamily,
  ReportKpiItem,
  SheetMeta,
} from '../types';

const PREVIEW_FONT_STACKS: Record<ReportFontFamily, string> = {
  sans: "'Inter', 'Noto Sans SC', 'PingFang SC', 'Hiragino Sans GB', 'Microsoft YaHei', sans-serif",
  serif: "'Source Serif 4', 'Noto Serif SC', 'Songti SC', 'STSong', 'SimSun', Georgia, serif",
};

const PREVIEW_MONO_STACK = "'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, Consolas, monospace";

function joinPath(dir: string, fileName: string): string {
  const clean = dir.replace(/[/\\]+$/, '');
  const sep = clean.includes('\\') ? '\\' : '/';
  return `${clean}${sep}${fileName}`;
}

function renderInlineSpans(spans: InlineSpan[]): React.ReactNode {
  return spans.map((sp, i) => {
    if (sp.kind === 'bold') return <strong key={i}>{sp.text}</strong>;
    if (sp.kind === 'italic') return <em key={i}>{sp.text}</em>;
    return <React.Fragment key={i}>{sp.text}</React.Fragment>;
  });
}

/** Controlled ECharts preview card inside A4 paper (zero dangerouslySetInnerHTML). */
const ReportChartPreview: React.FC<{
  title: string;
  headingFontStack: string;
  source?: ReportChartSource;
  onPayloadReady?: (payload: ChartSeriesPayload) => void;
}> = ({ title, headingFontStack, source, onPayloadReady }) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const instanceRef = useRef<echarts.ECharts | null>(null);
  const [payload, setPayload] = useState<ChartSeriesPayload | null>(null);

  useEffect(() => {
    if (!source) return;
    let alive = true;
    void queryChartSeries({
      sheetId: source.sheetId,
      config: source.queryConfig,
      useWorkingSteps: source.useWorkingSteps,
      taskId: createTaskId('rpt_chart'),
    })
      .then((res) => {
        if (!alive) return;
        setPayload(res);
        onPayloadReady?.(res);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [source, onPayloadReady]);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const inst = echarts.init(el, undefined, { renderer: 'canvas' });
    instanceRef.current = inst;
    const ro = new ResizeObserver(() => instanceRef.current?.resize());
    ro.observe(el);
    return () => {
      ro.disconnect();
      inst.dispose();
      instanceRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (!instanceRef.current || !payload || !source) return;
    const opt = buildChartOption(payload, {
      chartType: source.queryConfig.chartType,
      barStackMode: source.queryConfig.barStackMode ?? 'grouped',
      smoothLine: false,
      showSymbols: true,
      donutPie: true,
      paletteTheme: source.paletteTheme,
      lightness: source.lightness,
      showLabels: true,
      showGrid: true,
      xLabelRotate: 0,
      title: undefined,
      isDark: false, // A4 paper is always crisp white for print fidelity
      forStaticExport: true,
    });
    instanceRef.current.setOption(opt, { notMerge: true });
  }, [payload, source]);

  return (
    <div className="space-y-1.5">
      {title && (
        <h3 className="text-sm font-semibold text-slate-900" style={{ fontFamily: headingFontStack }}>
          {title}
        </h3>
      )}
      <div className="w-full h-56 rounded border border-slate-200 bg-white p-1">
        <div ref={containerRef} className="w-full h-full" />
      </div>
    </div>
  );
};

/** Live summary table preview block on A4 paper. */
const ReportSummaryTablePreview: React.FC<{
  title: string;
  headingFontStack: string;
  sheetMeta?: SheetMeta;
  sheetId: string;
  useWorkingSteps?: boolean;
  cols: string[];
  maxRows: number;
  valueMode: 'excel' | 'raw';
}> = ({ title, headingFontStack, sheetMeta, sheetId, useWorkingSteps, cols, maxRows, valueMode }) => {
  const [rows, setRows] = useState<PageRow[]>([]);

  useEffect(() => {
    let alive = true;
    void querySheetPage({
      sheetId,
      startRow: 0,
      endRow: Math.min(maxRows, 30),
      sortModel: [],
      filterModel: [],
      valueMode,
      useWorkingSteps,
      taskId: createTaskId('rpt_tbl'),
    })
      .then((res) => {
        if (alive) setRows(res.rows);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [sheetId, maxRows, valueMode, useWorkingSteps]);

  const colIndices = useMemo(() => {
    if (!sheetMeta) return [];
    return cols
      .map((c) => sheetMeta.headers.indexOf(c))
      .filter((idx) => idx >= 0);
  }, [sheetMeta, cols]);

  return (
    <div className="space-y-1.5">
      {title && (
        <h3 className="text-sm font-semibold text-slate-900" style={{ fontFamily: headingFontStack }}>
          {title}
        </h3>
      )}
      <div className="overflow-x-auto border border-slate-300 rounded">
        <table className="w-full text-[11px] border-collapse text-slate-900">
          <thead>
            <tr className="bg-slate-100 border-b border-slate-300">
              {colIndices.map((ci) => (
                <th key={ci} className="px-2 py-1.5 text-left font-semibold border-r border-slate-200 last:border-r-0">
                  {sheetMeta?.headers[ci] ?? ''}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr key={r.rowId} className="border-b border-slate-200 last:border-b-0 odd:bg-white even:bg-slate-50/70">
                {colIndices.map((ci) => {
                  const text =
                    valueMode === 'excel' && r.display?.[ci] !== undefined
                      ? r.display[ci]
                      : r.cells[ci] ?? '';
                  return (
                    <td
                      key={ci}
                      style={
                        sheetMeta?.columnProfiles[ci] === 'number'
                          ? { fontFamily: PREVIEW_MONO_STACK }
                          : undefined
                      }
                      className={`px-2 py-1 border-r border-slate-200 last:border-r-0 ${
                        sheetMeta?.columnProfiles[ci] === 'number' ? 'text-right tabular-nums' : ''
                      }`}
                    >
                      {text}
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {maxRows > 30 && (
        <div className="text-[10px] text-slate-500">
          预览显示前 30 行；导出 PDF 将完整包含最多 {maxRows} 行并跨页自动重复表头。
        </div>
      )}
    </div>
  );
};

function createDefaultBlocks(datasetName: string, sheet: SheetMeta): ReportBlock[] {
  const numCols = sheet.headers.filter((_, i) => sheet.columnProfiles[i] === 'number');
  const kpiCols = numCols.length > 0 ? numCols.slice(0, 3) : sheet.headers.slice(0, 2);
  const kpiItems: ReportKpiItem[] = kpiCols.map((col, idx) => ({
    id: `kpi_${idx + 1}`,
    label: `${col}总和`,
    sheetId: sheet.sheetId,
    col,
    agg: numCols.includes(col) ? 'sum' : 'count',
  }));

  const xCol =
    sheet.headers.find((_, i) => sheet.columnProfiles[i] !== 'number') ?? sheet.headers[0] ?? '';
  const yCol = numCols[0] ?? sheet.headers.find((h) => h !== xCol) ?? sheet.headers[0] ?? '';

  return [
    {
      id: 'blk_header',
      type: 'header',
      title: `${datasetName.replace(/\.[^.]+$/, '')} 数据分析报告`,
      subtitle: `工作表：${sheet.name}（共 ${sheet.rowCount.toLocaleString('zh-CN')} 行）`,
      author: 'Tablesmith',
      date: new Date().toISOString().slice(0, 10),
      showDivider: true,
    },
    {
      id: 'blk_kpi',
      type: 'kpiRow',
      items: kpiItems,
    },
    {
      id: 'blk_chart',
      type: 'chart',
      title: `${xCol} × ${yCol} 分布概览`,
      chartSource: {
        sheetId: sheet.sheetId,
        queryConfig: {
          chartType: 'bar',
          barStackMode: 'grouped',
          xField: xCol,
          series: yCol ? [{ yField: yCol, renderAs: 'bar', yAxisIndex: 0, agg: 'sum' }] : [],
          maxPoints: 30,
        },
        paletteTheme: 'business',
        lightness: 50,
      },
      svgContent: '',
      aspectRatio: 2.1,
    },
    {
      id: 'blk_table',
      type: 'summaryTable',
      title: '核心数据明细摘要',
      sheetId: sheet.sheetId,
      cols: sheet.headers.slice(0, 6),
      maxRows: Math.min(sheet.rowCount, 120),
      valueMode: sheet.hasDisplay ? 'excel' : 'raw',
    },
    {
      id: 'blk_notes',
      type: 'markdownNotes',
      title: '分析结论与备注',
      markdown: '## 核心观察\n- 本报告由表匠本地矢量排版引擎自动生成。\n- 支持跨页长表自动重复表头与高清矢量图表无损缩放。',
    },
  ];
}

const ReportView: React.FC = () => {
  const datasets = useDataStore((s) => s.datasets);
  const activeDataset = useDataStore(selectActiveDataset);
  const activeSheet = useDataStore(selectActiveSheet);
  const lastExportDir = useDataStore((s) => s.lastExportDir);
  const setLastExportDir = useDataStore((s) => s.setLastExportDir);
  const setActiveProgress = useDataStore((s) => s.setActiveProgress);
  const pushToast = useDataStore((s) => s.pushToast);

  const [orientation, setOrientation] = useState<'portrait' | 'landscape'>('portrait');
  const [headerText, setHeaderText] = useState('表匠 Tablesmith · 本地数据分析报告');
  const [showPageNumbers, setShowPageNumbers] = useState(true);
  const [headingFont, setHeadingFont] = useState<ReportFontFamily>('sans');
  const [bodyFont, setBodyFont] = useState<ReportFontFamily>('sans');
  const [blocks, setBlocks] = useState<ReportBlock[]>([]);
  const [selectedBlockId, setSelectedBlockId] = useState<string | null>(null);
  const [kpiResults, setKpiResults] = useState<Record<string, KpiMetricResult>>({});
  const [exporting, setExporting] = useState(false);

  const chartPayloadCacheRef = useRef<Map<string, ChartSeriesPayload>>(new Map());

  const sheetById = useMemo(() => {
    const map = new Map<string, SheetMeta>();
    for (const ds of datasets) {
      for (const sh of ds.sheets) map.set(sh.sheetId, sh);
    }
    return map;
  }, [datasets]);

  // Initialize default 4+1 block template on first entry when activeSheet is ready
  useEffect(() => {
    if (!activeDataset || !activeSheet) return;
    if (blocks.length === 0) {
      const defaults = createDefaultBlocks(activeDataset.fileName, activeSheet);
      setBlocks(defaults);
      setSelectedBlockId(defaults[0]?.id ?? null);
    }
  }, [activeDataset, activeSheet, blocks.length]);

  // Compute live KPI metrics for all kpiRow blocks
  const allKpiItems = useMemo(
    () => blocks.flatMap((b) => (b.type === 'kpiRow' ? b.items : [])),
    [blocks],
  );

  useEffect(() => {
    if (allKpiItems.length === 0) return;
    let alive = true;
    void queryKpiMetrics(allKpiItems, createTaskId('kpi'))
      .then((res) => {
        if (!alive) return;
        const map: Record<string, KpiMetricResult> = {};
        for (const r of res.results) map[r.id] = r;
        setKpiResults(map);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [allKpiItems]);

  const buildCompiledReportSpec = useCallback(async (): Promise<ReportDocumentSpec> => {
    const compiledBlocks: ReportBlock[] = [];
    for (const blk of blocks) {
      if (blk.type === 'chart' && blk.chartSource) {
        let payload = chartPayloadCacheRef.current.get(blk.id);
        if (!payload) {
          payload = await queryChartSeries({
            sheetId: blk.chartSource.sheetId,
            config: blk.chartSource.queryConfig,
            useWorkingSteps: blk.chartSource.useWorkingSteps,
            taskId: createTaskId('pdf_chart'),
          });
          chartPayloadCacheRef.current.set(blk.id, payload);
        }
        const opt = buildChartOption(payload, {
          chartType: blk.chartSource.queryConfig.chartType,
          barStackMode: blk.chartSource.queryConfig.barStackMode ?? 'grouped',
          smoothLine: false,
          showSymbols: true,
          donutPie: true,
          paletteTheme: blk.chartSource.paletteTheme,
          lightness: blk.chartSource.lightness,
          showLabels: true,
          showGrid: true,
          xLabelRotate: 0,
          isDark: false,
          forStaticExport: true,
          fontFamily:
            bodyFont === 'serif'
              ? 'Source Serif 4, Noto Serif SC, serif'
              : 'Inter, Noto Sans SC, sans-serif',
        });
        const svgContent = renderOptionToSvgString(opt, 820, 360);
        compiledBlocks.push({ ...blk, svgContent });
      } else {
        compiledBlocks.push(blk);
      }
    }

    return {
      orientation,
      headerText: headerText.trim() || undefined,
      showPageNumbers,
      headingFont,
      bodyFont,
      blocks: compiledBlocks,
    };
  }, [blocks, bodyFont, headerText, headingFont, orientation, showPageNumbers]);

  const handleExportPdf = useCallback(
    async (printPreview: boolean) => {
      if (exporting || blocks.length === 0) return;
      setExporting(true);
      try {
        let targetPath: string | undefined;
        if (!printPreview) {
          let dir = lastExportDir;
          if (!dir) {
            const picked = await pickExportDir();
            if (!picked.dirPath) {
              setExporting(false);
              return;
            }
            dir = picked.dirPath;
            setLastExportDir(dir);
          }
          const headerBlock = blocks.find((b) => b.type === 'header');
          const rawTitle =
            headerBlock && headerBlock.type === 'header' ? headerBlock.title : '数据分析报告';
          const safe = rawTitle.replace(/[/\\:*?"<>|]/g, '_').slice(0, 60) || 'report';
          targetPath = joinPath(dir, `${safe}.pdf`);
        }

        const reportSpec = await buildCompiledReportSpec();
        const res = await exportVectorPdf({
          reportSpec,
          targetPath,
          printPreview,
          taskId: createTaskId('pdf'),
          onProgress: (p) => setActiveProgress(p),
        });
        pushToast({
          type: 'success',
          message: printPreview
            ? `已编译 ${res.pageCount} 页矢量 PDF 并提交系统打印`
            : `已导出 ${res.pageCount} 页矢量 PDF：${res.savedPath}`,
          actionLabel: printPreview ? undefined : '在文件夹中显示',
          actionPath: printPreview ? undefined : res.savedPath,
        });
      } catch (err: unknown) {
        const appErr = unpackAppError(err);
        if (appErr.code !== 'CANCELLED') {
          pushToast({
            type: 'error',
            message: `PDF 导出失败：${appErr.message}`,
            persistent: true,
          });
        }
      } finally {
        setExporting(false);
        setActiveProgress(null);
      }
    },
    [
      blocks,
      buildCompiledReportSpec,
      exporting,
      lastExportDir,
      pushToast,
      setActiveProgress,
      setLastExportDir,
    ],
  );

  const shortcutHandlers = useMemo(
    () => ({
      onPrintReport: () => {
        void handleExportPdf(true);
        return true;
      },
      hasBlockingModal: () => Boolean(document.querySelector('[data-modal-blocking="true"]')),
    }),
    [handleExportPdf],
  );
  useGlobalShortcuts(shortcutHandlers);

  if (!activeDataset || !activeSheet) {
    return (
      <EmptyDataState
        title="尚未加载报告数据源"
        description="请先导入本地表格，即可在此编排 A4 多页图文报告并导出可搜索、可复制中文的原生矢量 PDF。"
      />
    );
  }

  const moveBlock = (idx: number, dir: -1 | 1): void => {
    const nextIdx = idx + dir;
    if (nextIdx < 0 || nextIdx >= blocks.length) return;
    setBlocks((prev) => {
      const copy = [...prev];
      const item = copy[idx];
      const swap = copy[nextIdx];
      if (!item || !swap) return prev;
      copy[idx] = swap;
      copy[nextIdx] = item;
      return copy;
    });
  };

  const duplicateBlock = (blk: ReportBlock): void => {
    const copy: ReportBlock = { ...blk, id: `blk_${Date.now()}_${Math.random().toString(16).slice(2, 6)}` };
    setBlocks((prev) => [...prev, copy]);
    setSelectedBlockId(copy.id);
  };

  const addBlock = (type: ReportBlock['type']): void => {
    const id = `blk_${Date.now()}_${Math.random().toString(16).slice(2, 6)}`;
    let next: ReportBlock;
    if (type === 'header') {
      next = { id, type: 'header', title: '新章节标题', subtitle: '', showDivider: true };
    } else if (type === 'kpiRow') {
      next = {
        id,
        type: 'kpiRow',
        items: [
          {
            id: `kpi_${Date.now()}`,
            label: `${activeSheet.headers[0] ?? '指标'}汇总`,
            sheetId: activeSheet.sheetId,
            col: activeSheet.headers[0] ?? '',
            agg: 'count',
          },
        ],
      };
    } else if (type === 'chart') {
      const x = activeSheet.headers[0] ?? '';
      const y = activeSheet.headers[1] ?? x;
      next = {
        id,
        type: 'chart',
        title: `${x} × ${y} 趋势`,
        chartSource: {
          sheetId: activeSheet.sheetId,
          queryConfig: {
            chartType: 'bar',
            barStackMode: 'grouped',
            xField: x,
            series: [{ yField: y, renderAs: 'bar', yAxisIndex: 0, agg: 'sum' }],
            maxPoints: 30,
          },
          paletteTheme: 'business',
          lightness: 50,
        },
        svgContent: '',
      };
    } else if (type === 'summaryTable') {
      next = {
        id,
        type: 'summaryTable',
        title: `${activeSheet.name} 摘要表`,
        sheetId: activeSheet.sheetId,
        cols: activeSheet.headers.slice(0, 6),
        maxRows: 100,
        valueMode: activeSheet.hasDisplay ? 'excel' : 'raw',
      };
    } else if (type === 'markdownNotes') {
      next = { id, type: 'markdownNotes', title: '分析说明', markdown: '- 请在此输入分析要点' };
    } else {
      next = { id, type: 'pageBreak' };
    }
    setBlocks((prev) => [...prev, next]);
    setSelectedBlockId(id);
  };

  const updateBlock = (id: string, updater: (prev: ReportBlock) => ReportBlock): void => {
    setBlocks((prev) => prev.map((b) => (b.id === id ? updater(b) : b)));
  };

  const selectedBlock = blocks.find((b) => b.id === selectedBlockId) ?? null;

  return (
    <div className="h-full w-full flex overflow-hidden bg-slate-50 dark:bg-[#0b0f19]">
      {/* Left 360px modular composer */}
      <aside className="w-[360px] shrink-0 h-full flex flex-col border-r border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] overflow-hidden no-print">
        <div className="px-4 py-3 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between shrink-0">
          <div className="flex items-center gap-2 font-semibold text-sm">
            <FileText className="w-4 h-4 text-blue-600 dark:text-blue-400" />
            <span>A4 报告编排器</span>
          </div>
        </div>

        <div className="flex-1 overflow-y-auto p-3.5 space-y-4 text-xs">
          {/* Page setup */}
          <div className="space-y-2 pb-3 border-b border-slate-200 dark:border-slate-800">
            <div className="font-semibold text-slate-700 dark:text-slate-200">页面版式</div>
            <div className="grid grid-cols-2 gap-1.5">
              {(
                [
                  { v: 'portrait', l: 'A4 纵向' },
                  { v: 'landscape', l: 'A4 横向' },
                ] as const
              ).map((o) => (
                <button
                  key={o.v}
                  type="button"
                  onClick={() => setOrientation(o.v)}
                  className={`py-1.5 rounded border font-medium ${
                    orientation === o.v
                      ? 'bg-blue-600 text-white border-blue-600'
                      : 'border-slate-300 dark:border-slate-700 text-slate-700 dark:text-slate-300'
                  }`}
                >
                  {o.l}
                </button>
              ))}
            </div>
            <input
              type="text"
              value={headerText}
              onChange={(e) => setHeaderText(e.target.value)}
              placeholder="页眉文案（留空不显示）"
              className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
            />
            <label className="flex items-center gap-2 cursor-pointer">
              <input
                type="checkbox"
                checked={showPageNumbers}
                onChange={(e) => setShowPageNumbers(e.target.checked)}
              />
              <span>页脚显示「第 X 页 / 共 Y 页」</span>
            </label>
            <div className="space-y-1.5 pt-1">
              <label className="flex items-center justify-between gap-2.5">
                <span className="shrink-0 text-slate-600 dark:text-slate-300 font-medium">
                  标题字体
                </span>
                <select
                  aria-label="标题字体"
                  value={headingFont}
                  onChange={(e) => setHeadingFont(e.target.value as ReportFontFamily)}
                  className="flex-1 min-w-0 px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                >
                  <option value="sans">黑体（思源黑体 + Inter）</option>
                  <option value="serif">宋体（思源宋体 + Source Serif 4）</option>
                </select>
              </label>
              <label className="flex items-center justify-between gap-2.5">
                <span className="shrink-0 text-slate-600 dark:text-slate-300 font-medium">
                  正文字体
                </span>
                <select
                  aria-label="正文字体"
                  value={bodyFont}
                  onChange={(e) => setBodyFont(e.target.value as ReportFontFamily)}
                  className="flex-1 min-w-0 px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                >
                  <option value="sans">黑体（思源黑体 + Inter）</option>
                  <option value="serif">宋体（思源宋体 + Source Serif 4）</option>
                </select>
              </label>
            </div>
          </div>

          {/* Add block palette */}
          <div className="space-y-1.5">
            <div className="font-semibold text-slate-700 dark:text-slate-200">添加模块</div>
            <div className="grid grid-cols-3 gap-1.5">
              {(
                [
                  { t: 'header', l: '标题头', i: Heading1 },
                  { t: 'kpiRow', l: 'KPI 卡片', i: LayoutGrid },
                  { t: 'chart', l: '矢量图表', i: BarChart3 },
                  { t: 'summaryTable', l: '摘要表格', i: Table2 },
                  { t: 'markdownNotes', l: '分析结论', i: FileText },
                  { t: 'pageBreak', l: '强制分页', i: Scissors },
                ] as const
              ).map((btn) => {
                const Icon = btn.i;
                return (
                  <button
                    key={btn.t}
                    type="button"
                    onClick={() => addBlock(btn.t)}
                    className="flex items-center justify-center gap-1 py-1.5 px-1.5 rounded border border-slate-200 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 whitespace-nowrap"
                  >
                    <Icon className="w-3 h-3 text-blue-600 dark:text-blue-400 shrink-0" />
                    <span>{btn.l}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {/* Block sequence list */}
          <div className="space-y-1.5">
            <div className="font-semibold text-slate-700 dark:text-slate-200">
              模块顺序（{blocks.length} 项）
            </div>
            <div className="space-y-1">
              {blocks.map((blk, idx) => {
                const selected = blk.id === selectedBlockId;
                const label =
                  blk.type === 'header'
                    ? `标题：${blk.title}`
                    : blk.type === 'kpiRow'
                      ? `KPI 指标行 (${blk.items.length} 卡)`
                      : blk.type === 'chart'
                        ? `图表：${blk.title}`
                        : blk.type === 'summaryTable'
                          ? `摘要表：${blk.title} (前${blk.maxRows}行)`
                          : blk.type === 'markdownNotes'
                            ? `结论：${blk.title || 'Markdown 备注'}`
                            : '── 强制分页符 ──';
                return (
                  <div
                    key={blk.id}
                    onClick={() => setSelectedBlockId(blk.id)}
                    className={`flex items-center justify-between gap-1 px-2.5 py-2 rounded-lg border cursor-pointer ${
                      selected
                        ? 'border-blue-500 bg-blue-50/70 dark:bg-blue-950/40'
                        : 'border-slate-200 dark:border-slate-800 hover:bg-slate-50 dark:hover:bg-slate-800/60'
                    }`}
                  >
                    <span className="truncate font-medium">{label}</span>
                    <div className="flex items-center gap-0.5 shrink-0">
                      <button
                        type="button"
                        aria-label="上移模块"
                        onClick={(e) => {
                          e.stopPropagation();
                          moveBlock(idx, -1);
                        }}
                        className="p-0.5 text-slate-400 hover:text-slate-700 dark:hover:text-slate-200"
                      >
                        <ArrowUp className="w-3.5 h-3.5" />
                      </button>
                      <button
                        type="button"
                        aria-label="下移模块"
                        onClick={(e) => {
                          e.stopPropagation();
                          moveBlock(idx, 1);
                        }}
                        className="p-0.5 text-slate-400 hover:text-slate-700 dark:hover:text-slate-200"
                      >
                        <ArrowDown className="w-3.5 h-3.5" />
                      </button>
                      <button
                        type="button"
                        aria-label="复制模块"
                        onClick={(e) => {
                          e.stopPropagation();
                          duplicateBlock(blk);
                        }}
                        className="p-0.5 text-slate-400 hover:text-blue-600"
                      >
                        <Copy className="w-3.5 h-3.5" />
                      </button>
                      <button
                        type="button"
                        aria-label="删除模块"
                        onClick={(e) => {
                          e.stopPropagation();
                          setBlocks((prev) => prev.filter((x) => x.id !== blk.id));
                        }}
                        className="p-0.5 text-slate-400 hover:text-rose-500"
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          </div>

          {/* Selected block inline editor */}
          {selectedBlock && selectedBlock.type !== 'pageBreak' && (
            <div className="p-3 rounded-lg border border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827] space-y-2.5">
              <div className="font-semibold text-slate-700 dark:text-slate-200">编辑选中模块</div>
              {selectedBlock.type === 'header' && (
                <>
                  <input
                    type="text"
                    value={selectedBlock.title}
                    onChange={(e) =>
                      updateBlock(selectedBlock.id, (p) =>
                        p.type === 'header' ? { ...p, title: e.target.value } : p,
                      )
                    }
                    placeholder="主标题"
                    className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                  />
                  <input
                    type="text"
                    value={selectedBlock.subtitle ?? ''}
                    onChange={(e) =>
                      updateBlock(selectedBlock.id, (p) =>
                        p.type === 'header' ? { ...p, subtitle: e.target.value } : p,
                      )
                    }
                    placeholder="副标题"
                    className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                  />
                  <div className="grid grid-cols-2 gap-1.5">
                    <input
                      type="text"
                      value={selectedBlock.author ?? ''}
                      onChange={(e) =>
                        updateBlock(selectedBlock.id, (p) =>
                          p.type === 'header' ? { ...p, author: e.target.value } : p,
                        )
                      }
                      placeholder="作者"
                      className="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    />
                    <input
                      type="text"
                      value={selectedBlock.date ?? ''}
                      onChange={(e) =>
                        updateBlock(selectedBlock.id, (p) =>
                          p.type === 'header' ? { ...p, date: e.target.value } : p,
                        )
                      }
                      placeholder="日期"
                      className="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    />
                  </div>
                </>
              )}

              {selectedBlock.type === 'markdownNotes' && (
                <>
                  <input
                    type="text"
                    value={selectedBlock.title ?? ''}
                    onChange={(e) =>
                      updateBlock(selectedBlock.id, (p) =>
                        p.type === 'markdownNotes' ? { ...p, title: e.target.value } : p,
                      )
                    }
                    placeholder="小节标题"
                    className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                  />
                  <textarea
                    rows={5}
                    value={selectedBlock.markdown}
                    onChange={(e) =>
                      updateBlock(selectedBlock.id, (p) =>
                        p.type === 'markdownNotes' ? { ...p, markdown: e.target.value } : p,
                      )
                    }
                    placeholder="支持 # 标题、**粗体**、*斜体*、- 列表与换行"
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] font-mono text-xs"
                  />
                </>
              )}

              {selectedBlock.type === 'summaryTable' && (
                <>
                  <input
                    type="text"
                    value={selectedBlock.title}
                    onChange={(e) =>
                      updateBlock(selectedBlock.id, (p) =>
                        p.type === 'summaryTable' ? { ...p, title: e.target.value } : p,
                      )
                    }
                    placeholder="表格标题"
                    className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                  />
                  <div className="flex items-center justify-between gap-2">
                    <span>导出行数上限 (1~500)</span>
                    <input
                      type="number"
                      min={1}
                      max={500}
                      value={selectedBlock.maxRows}
                      onChange={(e) =>
                        updateBlock(selectedBlock.id, (p) =>
                          p.type === 'summaryTable'
                            ? { ...p, maxRows: Math.max(1, Math.min(500, Number(e.target.value) || 50)) }
                            : p,
                        )
                      }
                      className="w-24 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    />
                  </div>
                </>
              )}

              {selectedBlock.type === 'chart' && (
                <input
                  type="text"
                  value={selectedBlock.title}
                  onChange={(e) =>
                    updateBlock(selectedBlock.id, (p) =>
                      p.type === 'chart' ? { ...p, title: e.target.value } : p,
                    )
                  }
                  placeholder="图表标题"
                  className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                />
              )}
            </div>
          )}
        </div>
      </aside>

      {/* Right A4 preview canvas */}
      <div className="flex-1 min-w-0 flex flex-col overflow-hidden">
        <header className="h-12 px-5 flex items-center justify-between border-b border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] shrink-0 no-print">
          <div className="flex items-center gap-2 text-xs text-slate-600 dark:text-slate-300">
            <Layers className="w-4 h-4 text-blue-600 dark:text-blue-400" />
            <span>
              嵌入式矢量排版引擎预览（{orientation === 'portrait' ? 'A4 纵向 210×297mm' : 'A4 横向 297×210mm'}）
            </span>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={exporting}
              onClick={() => void handleExportPdf(true)}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium border border-slate-300 dark:border-slate-700 text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 whitespace-nowrap"
            >
              <Printer className="w-3.5 h-3.5" />
              打印 (Ctrl+P)
            </button>
            <button
              type="button"
              disabled={exporting}
              onClick={() => void handleExportPdf(false)}
              className="inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-lg text-xs font-medium bg-blue-600 hover:bg-blue-700 text-white disabled:opacity-40 whitespace-nowrap"
            >
              {exporting ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <Download className="w-3.5 h-3.5" />
              )}
              导出矢量 PDF
            </button>
          </div>
        </header>

        <div className="flex-1 overflow-y-auto p-6 bg-slate-200/75 dark:bg-[#0b0f19] flex justify-center">
          <article
            id="report-paper"
            data-heading-font={headingFont}
            data-body-font={bodyFont}
            style={{ fontFamily: PREVIEW_FONT_STACKS[bodyFont] }}
            className={`bg-white text-slate-900 shadow-xl border border-slate-300 dark:border-slate-700 p-10 space-y-6 h-fit ${
              orientation === 'portrait' ? 'w-[794px] min-h-[1123px]' : 'w-[1040px] min-h-[736px]'
            }`}
          >
            {headerText.trim() && (
              <div className="pb-2 border-b border-slate-200 flex items-center justify-between text-[11px] text-slate-400">
                <span>{headerText}</span>
                <span>{new Date().toISOString().slice(0, 10)}</span>
              </div>
            )}

            {blocks.map((blk) => {
              if (blk.type === 'header') {
                return (
                  <div key={blk.id} className="space-y-1.5">
                    <h1
                      className="text-2xl font-bold text-slate-900 tracking-tight"
                      style={{ fontFamily: PREVIEW_FONT_STACKS[headingFont] }}
                    >
                      {blk.title}
                    </h1>
                    {blk.subtitle && <p className="text-sm text-slate-600">{blk.subtitle}</p>}
                    {(blk.author || blk.department || blk.date) && (
                      <div className="flex items-center gap-4 text-xs text-slate-500 pt-1">
                        {blk.author && <span>作者：{blk.author}</span>}
                        {blk.department && <span>部门：{blk.department}</span>}
                        {blk.date && <span>日期：{blk.date}</span>}
                      </div>
                    )}
                    {blk.showDivider && <hr className="border-slate-200 mt-3" />}
                  </div>
                );
              }

              if (blk.type === 'kpiRow') {
                return (
                  <div
                    key={blk.id}
                    className="grid grid-cols-2 sm:grid-cols-3 gap-3"
                  >
                    {blk.items.map((item) => {
                      const res = kpiResults[item.id];
                      return (
                        <div
                          key={item.id}
                          className="rounded-lg border border-slate-200 bg-slate-50 px-4 py-3"
                        >
                          <div className="text-xs text-slate-500">{item.label}</div>
                          <div
                            className="mt-1 text-xl font-bold text-slate-900 tabular-nums"
                            style={{ fontFamily: PREVIEW_MONO_STACK }}
                          >
                            {res ? res.display : '…'}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                );
              }

              if (blk.type === 'chart') {
                return (
                  <ReportChartPreview
                    key={blk.id}
                    title={blk.title}
                    headingFontStack={PREVIEW_FONT_STACKS[headingFont]}
                    source={blk.chartSource}
                    onPayloadReady={(p) => chartPayloadCacheRef.current.set(blk.id, p)}
                  />
                );
              }

              if (blk.type === 'summaryTable') {
                return (
                  <ReportSummaryTablePreview
                    key={blk.id}
                    title={blk.title}
                    headingFontStack={PREVIEW_FONT_STACKS[headingFont]}
                    sheetMeta={sheetById.get(blk.sheetId)}
                    sheetId={blk.sheetId}
                    useWorkingSteps={blk.useWorkingSteps}
                    cols={blk.cols}
                    maxRows={blk.maxRows}
                    valueMode={blk.valueMode}
                  />
                );
              }

              if (blk.type === 'markdownNotes') {
                const nodes = parseSafeMarkdown(blk.markdown);
                return (
                  <div key={blk.id} className="space-y-2 text-sm leading-relaxed text-slate-800">
                    {blk.title && (
                      <h3
                        className="text-sm font-semibold text-slate-900"
                        style={{ fontFamily: PREVIEW_FONT_STACKS[headingFont] }}
                      >
                        {blk.title}
                      </h3>
                    )}
                    {nodes.map((node, ni) => {
                      if (node.kind === 'heading') {
                        const cls =
                          node.level === 1
                            ? 'text-base font-bold text-slate-900'
                            : node.level === 2
                              ? 'text-sm font-semibold text-slate-900'
                              : 'text-xs font-semibold text-slate-800';
                        return (
                          <div
                            key={ni}
                            className={cls}
                            style={{ fontFamily: PREVIEW_FONT_STACKS[headingFont] }}
                          >
                            {renderInlineSpans(node.spans)}
                          </div>
                        );
                      }
                      if (node.kind === 'ul') {
                        return (
                          <ul key={ni} className="list-disc pl-5 space-y-1 text-xs">
                            {node.items.map((spans, ii) => (
                              <li key={ii}>{renderInlineSpans(spans)}</li>
                            ))}
                          </ul>
                        );
                      }
                      if (node.kind === 'ol') {
                        return (
                          <ol key={ni} className="list-decimal pl-5 space-y-1 text-xs">
                            {node.items.map((spans, ii) => (
                              <li key={ii}>{renderInlineSpans(spans)}</li>
                            ))}
                          </ol>
                        );
                      }
                      return (
                        <p key={ni} className="text-xs whitespace-pre-line">
                          {renderInlineSpans(node.spans)}
                        </p>
                      );
                    })}
                  </div>
                );
              }

              return (
                <div
                  key={blk.id}
                  className="py-2 flex items-center gap-2 text-[11px] text-slate-400"
                >
                  <div className="flex-1 border-t border-dashed border-slate-300" />
                  <span>分页符（PDF 导出在此处换页）</span>
                  <div className="flex-1 border-t border-dashed border-slate-300" />
                </div>
              );
            })}

            {showPageNumbers && (
              <div className="pt-4 border-t border-slate-200 text-center text-[11px] text-slate-400">
                第 1 页 / 导出 PDF 时由矢量排版引擎自动计算总页数
              </div>
            )}
          </article>
        </div>
      </div>
    </div>
  );
};

export default ReportView;
