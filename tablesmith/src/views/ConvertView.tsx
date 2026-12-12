import React, { useEffect, useMemo, useState } from 'react';
import {
  AlertTriangle,
  ArrowLeftRight,
  CheckSquare,
  Download,
  FileCode2,
  FileJson,
  FileSpreadsheet,
  FileText,
  FolderOpen,
  Square,
  Table2,
} from 'lucide-react';
import EmptyDataState from '../components/common/EmptyDataState';
import ExportModal from '../components/modals/ExportModal';
import { pickExportDir, unpackAppError, workspaceSetActive } from '../ipc/client';
import {
  selectActiveDataset,
  selectActiveSheet,
  useDataStore,
} from '../store/useDataStore';
import type { ExportFormat, ExportOptions } from '../types';

const FORMAT_CARDS: ReadonlyArray<{
  format: ExportFormat;
  label: string;
  desc: string;
  icon: React.ReactNode;
}> = [
  {
    format: 'xlsx',
    label: 'Excel (.xlsx)',
    desc: '支持多工作表流式写出与类型保真',
    icon: <FileSpreadsheet className="w-4 h-4" />,
  },
  {
    format: 'csv',
    label: 'CSV (.csv)',
    desc: '可配分隔符、UTF-8 BOM 与公式前缀防护',
    icon: <Table2 className="w-4 h-4" />,
  },
  {
    format: 'json',
    label: 'JSON (.json)',
    desc: '对象数组格式，支持美化或单行紧凑',
    icon: <FileJson className="w-4 h-4" />,
  },
  {
    format: 'xml',
    label: 'XML (.xml)',
    desc: '规范实体转义与可定制节点名',
    icon: <FileCode2 className="w-4 h-4" />,
  },
  {
    format: 'yaml',
    label: 'YAML (.yaml)',
    desc: '严格引号保真，杜绝前导零/布尔失真',
    icon: <FileText className="w-4 h-4" />,
  },
  {
    format: 'sql',
    label: 'SQL (.sql)',
    desc: '可选 CREATE TABLE DDL 与批量 INSERT',
    icon: <ArrowLeftRight className="w-4 h-4" />,
  },
];

const ConvertView: React.FC = () => {
  const datasets = useDataStore((s) => s.datasets);
  const activeDatasetIndex = useDataStore((s) => s.activeDatasetIndex);
  const activeSheetIndex = useDataStore((s) => s.activeSheetIndex);
  const activeDataset = useDataStore(selectActiveDataset);
  const activeSheet = useDataStore(selectActiveSheet);
  const setActiveSelection = useDataStore((s) => s.setActiveSelection);
  const lastExportDir = useDataStore((s) => s.lastExportDir);
  const setLastExportDir = useDataStore((s) => s.setLastExportDir);
  const pushToast = useDataStore((s) => s.pushToast);

  const [format, setFormat] = useState<ExportFormat>('csv');
  const [useWorkingSteps, setUseWorkingSteps] = useState(false);

  // Multi-sheet selection for .xlsx
  const [selectedSheetIds, setSelectedSheetIds] = useState<string[]>([]);
  const [xlsxRenames, setXlsxRenames] = useState<Record<string, string>>({});

  // Format-specific options
  const [csvDelimiter, setCsvDelimiter] = useState<',' | ';' | '\t' | '|'>(',');
  const [csvBom, setCsvBom] = useState(true);
  const [csvEscapeFormula, setCsvEscapeFormula] = useState(false);
  const [jsonPretty, setJsonPretty] = useState(true);
  const [xmlRootName, setXmlRootName] = useState('Records');
  const [xmlRowName, setXmlRowName] = useState('Record');
  const [sqlTableName, setSqlTableName] = useState('exported_table');
  const [sqlIncludeDdl, setSqlIncludeDdl] = useState(true);
  const [sqlEmptyTextAsNull, setSqlEmptyTextAsNull] = useState(true);
  const [sqlBatchSize, setSqlBatchSize] = useState(500);

  const [exportModalOpen, setExportModalOpen] = useState(false);

  useEffect(() => {
    if (!activeDataset) return;
    setSelectedSheetIds(activeDataset.sheets.map((s) => s.sheetId));
    const initNames: Record<string, string> = {};
    for (const sh of activeDataset.sheets) {
      initNames[sh.sheetId] = sh.name;
    }
    setXlsxRenames(initNames);
  }, [activeDataset]);

  useEffect(() => {
    if (activeSheet) {
      const sanitized =
        activeSheet.name
          .replace(/[^a-zA-Z0-9_\u4e00-\u9fa5]/g, '_')
          .replace(/^_+|_+$/g, '') || 'exported_table';
      setSqlTableName(sanitized);
      setUseWorkingSteps(activeSheet.stepCount > 0);
    }
  }, [activeSheet]);

  const exportOptions = useMemo<ExportOptions>(
    () => ({
      csvDelimiter,
      csvBom,
      csvEscapeFormulaPrefix: csvEscapeFormula,
      jsonPretty,
      xmlRootName: xmlRootName.trim() || 'Records',
      xmlRowName: xmlRowName.trim() || 'Record',
      sqlTableName: sqlTableName.trim() || 'exported_table',
      sqlIncludeDdl,
      sqlEmptyTextAsNull,
      sqlBatchSize: Math.max(1, Math.min(5000, sqlBatchSize)),
      xlsxSheetNames: format === 'xlsx' ? xlsxRenames : undefined,
    }),
    [
      csvBom,
      csvDelimiter,
      csvEscapeFormula,
      format,
      jsonPretty,
      sqlBatchSize,
      sqlEmptyTextAsNull,
      sqlIncludeDdl,
      sqlTableName,
      xlsxRenames,
      xmlRootName,
      xmlRowName,
    ],
  );

  if (!activeDataset || !activeSheet) {
    return (
      <EmptyDataState
        title="尚未加载可转换的数据源"
        description="请先导入任意本地表格或结构化文本文件，再在此转换为 Excel、CSV、JSON、XML、YAML 或 SQL。"
      />
    );
  }

  const targetSheetIds =
    format === 'xlsx'
      ? selectedSheetIds.length > 0
        ? selectedSheetIds
        : [activeSheet.sheetId]
      : [activeSheet.sheetId];

  const defaultBaseName =
    format === 'xlsx' && targetSheetIds.length > 1
      ? activeDataset.fileName.replace(/\.[^.]+$/, '')
      : `${activeDataset.fileName.replace(/\.[^.]+$/, '')}_${activeSheet.name}`;

  const toggleXlsxSheet = (sheetId: string): void => {
    setSelectedSheetIds((prev) =>
      prev.includes(sheetId) ? prev.filter((id) => id !== sheetId) : [...prev, sheetId],
    );
  };

  const handlePickDir = async (): Promise<void> => {
    try {
      const res = await pickExportDir();
      if (res.dirPath) setLastExportDir(res.dirPath);
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    }
  };

  return (
    <div className="h-full w-full flex flex-col overflow-hidden bg-slate-50 dark:bg-[#0b0f19]">
      {/* Header */}
      <header className="h-12 px-5 flex items-center justify-between border-b border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] shrink-0">
        <div className="flex items-center gap-2">
          <ArrowLeftRight className="w-4 h-4 text-blue-600 dark:text-blue-400" />
          <h1 className="text-sm font-semibold text-slate-900 dark:text-slate-100">
            多格式保真互转与 SQL 导出
          </h1>
        </div>
        <button
          type="button"
          onClick={() => setExportModalOpen(true)}
          className="inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-lg text-xs font-medium bg-blue-600 hover:bg-blue-700 text-white"
        >
          <Download className="w-3.5 h-3.5" />
          转换并导出
        </button>
      </header>

      <div className="flex-1 overflow-y-auto p-5">
        <div className="max-w-5xl mx-auto grid grid-cols-1 lg:grid-cols-12 gap-5">
          {/* Left column: Source dataset & sheet selector */}
          <section className="lg:col-span-5 rounded-xl border border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] p-4 space-y-4">
            <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-500 dark:text-slate-400">
              源数据范围
            </h2>

            <div className="space-y-3 text-xs">
              <div>
                <label className="block text-slate-600 dark:text-slate-300 mb-1">数据文件</label>
                <select
                  aria-label="源数据文件"
                  value={activeDatasetIndex}
                  onChange={(e) => {
                    const idx = Number(e.target.value);
                    setActiveSelection(idx, 0);
                    void workspaceSetActive(idx, 0).catch(() => {});
                  }}
                  className="w-full px-2.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                >
                  {datasets.map((ds, idx) => (
                    <option key={ds.datasetId} value={idx}>
                      {ds.fileName}
                    </option>
                  ))}
                </select>
              </div>

              <div>
                <label className="block text-slate-600 dark:text-slate-300 mb-1">当前工作表</label>
                <select
                  aria-label="源工作表"
                  value={activeSheetIndex}
                  onChange={(e) => {
                    const shIdx = Number(e.target.value);
                    setActiveSelection(activeDatasetIndex, shIdx);
                    void workspaceSetActive(activeDatasetIndex, shIdx).catch(() => {});
                  }}
                  className="w-full px-2.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                >
                  {activeDataset.sheets.map((sh, idx) => (
                    <option key={sh.sheetId} value={idx}>
                      {sh.name} ({sh.rowCount.toLocaleString('zh-CN')} 行 × {sh.headers.length} 列)
                    </option>
                  ))}
                </select>
              </div>

              <div>
                <label className="block text-slate-600 dark:text-slate-300 mb-1">目标格式</label>
                <select
                  aria-label="目标导出格式"
                  value={format}
                  onChange={(e) => setFormat(e.target.value as ExportFormat)}
                  className="w-full px-2.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                >
                  {FORMAT_CARDS.map((f) => (
                    <option key={f.format} value={f.format}>
                      {f.label}
                    </option>
                  ))}
                </select>
              </div>

              {activeSheet.stepCount > 0 && (
                <label className="flex items-center gap-2 p-2.5 rounded-lg bg-blue-50/70 dark:bg-blue-950/40 border border-blue-200 dark:border-blue-800/70 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={useWorkingSteps}
                    onChange={(e) => setUseWorkingSteps(e.target.checked)}
                  />
                  <span>导出数据处理中的最新步骤结果（{activeSheet.stepCount} 步）</span>
                </label>
              )}

              {/* Multi-sheet Excel selector */}
              {format === 'xlsx' && activeDataset.sheets.length > 1 && (
                <div className="space-y-1.5 pt-2 border-t border-slate-200 dark:border-slate-800">
                  <div className="font-medium text-slate-700 dark:text-slate-300">
                    多工作表打包（可自定义 Sheet 名）
                  </div>
                  <div className="max-h-48 overflow-y-auto space-y-1.5">
                    {activeDataset.sheets.map((sh) => {
                      const checked = selectedSheetIds.includes(sh.sheetId);
                      return (
                        <div
                          key={sh.sheetId}
                          className="flex items-center gap-2 p-1.5 rounded border border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827]"
                        >
                          <button
                            type="button"
                            onClick={() => toggleXlsxSheet(sh.sheetId)}
                            className="text-blue-600 dark:text-blue-400 shrink-0"
                            aria-label={`选择工作表 ${sh.name}`}
                          >
                            {checked ? (
                              <CheckSquare className="w-4 h-4" />
                            ) : (
                              <Square className="w-4 h-4 text-slate-400" />
                            )}
                          </button>
                          <input
                            type="text"
                            disabled={!checked}
                            value={xlsxRenames[sh.sheetId] ?? sh.name}
                            onChange={(e) =>
                              setXlsxRenames((prev) => ({ ...prev, [sh.sheetId]: e.target.value }))
                            }
                            maxLength={31}
                            className="flex-1 min-w-0 px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] disabled:opacity-50"
                          />
                          <span className="text-[11px] text-slate-400 tabular-nums shrink-0">
                            {sh.rowCount.toLocaleString('zh-CN')}行
                          </span>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          </section>

          {/* Right column: 6 format cards + format options + export dir */}
          <section className="lg:col-span-7 rounded-xl border border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] p-4 space-y-4">
            <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-500 dark:text-slate-400">
              目标格式与参数配置
            </h2>

            <div className="grid grid-cols-2 sm:grid-cols-3 gap-2">
              {FORMAT_CARDS.map((card) => {
                const active = format === card.format;
                return (
                  <button
                    key={card.format}
                    type="button"
                    onClick={() => setFormat(card.format)}
                    className={`p-3 rounded-lg border text-left transition-colors ${
                      active
                        ? 'border-blue-500 bg-blue-50/80 dark:bg-blue-950/45 text-blue-700 dark:text-blue-300'
                        : 'border-slate-200 dark:border-slate-800 hover:bg-slate-50 dark:hover:bg-slate-800/60 text-slate-800 dark:text-slate-200'
                    }`}
                  >
                    <div className="flex items-center gap-1.5 text-xs font-semibold">
                      {card.icon}
                      <span>{card.label}</span>
                    </div>
                    <div className="mt-1 text-[11px] text-slate-500 dark:text-slate-400 leading-snug">
                      {card.desc}
                    </div>
                  </button>
                );
              })}
            </div>

            {/* Format-specific controls */}
            <div className="p-3.5 rounded-lg border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-[#111827] space-y-3 text-xs">
              {format === 'csv' && (
                <>
                  <div className="grid grid-cols-2 gap-3">
                    <div>
                      <label className="block text-slate-600 dark:text-slate-300 mb-1">
                        列分隔符
                      </label>
                      <select
                        aria-label="CSV 分隔符"
                        value={csvDelimiter}
                        onChange={(e) =>
                          setCsvDelimiter(e.target.value as ',' | ';' | '\t' | '|')
                        }
                        className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                      >
                        <option value=",">逗号 (,)</option>
                        <option value=";">分号 (;)</option>
                        <option value={'\t'}>制表符 (Tab)</option>
                        <option value="|">竖线 (|)</option>
                      </select>
                    </div>
                  </div>
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={csvBom}
                      onChange={(e) => setCsvBom(e.target.checked)}
                    />
                    <span>写入 UTF-8 BOM（Excel 双击打开中文不乱码）</span>
                  </label>
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={csvEscapeFormula}
                      onChange={(e) => setCsvEscapeFormula(e.target.checked)}
                    />
                    <span>为 = / + / - / @ 开头单元格前置单引号（防止下游公式注入）</span>
                  </label>
                </>
              )}

              {format === 'json' && (
                <label className="flex items-center gap-2 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={jsonPretty}
                    onChange={(e) => setJsonPretty(e.target.checked)}
                  />
                  <span>格式化缩进输出（取消勾选则输出单行紧凑 JSON）</span>
                </label>
              )}

              {format === 'xml' && (
                <div className="grid grid-cols-2 gap-3">
                  <div>
                    <label className="block text-slate-600 dark:text-slate-300 mb-1">
                      根节点名称
                    </label>
                    <input
                      type="text"
                      value={xmlRootName}
                      onChange={(e) => setXmlRootName(e.target.value)}
                      className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    />
                  </div>
                  <div>
                    <label className="block text-slate-600 dark:text-slate-300 mb-1">
                      行节点名称
                    </label>
                    <input
                      type="text"
                      value={xmlRowName}
                      onChange={(e) => setXmlRowName(e.target.value)}
                      className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    />
                  </div>
                </div>
              )}

              {format === 'yaml' && (
                <div className="text-slate-600 dark:text-slate-300">
                  YAML 写出器会自动为前导零编号、布尔关键词（yes/no/on/off/true/false）、null 与日期加引号，确保导入导出逐字符保真。
                </div>
              )}

              {format === 'xlsx' && (
                <div className="text-slate-600 dark:text-slate-300">
                  启用 O(1) 常量内存流式写出器：严格按无损数值判据区分数值、布尔与字符串（自动保留前导零、19 位长整数与 19.50 小数末尾零）。
                </div>
              )}

              {format === 'sql' && (
                <div className="space-y-3">
                  <div className="grid grid-cols-2 gap-3">
                    <div>
                      <label className="block text-slate-600 dark:text-slate-300 mb-1">
                        目标数据表名
                      </label>
                      <input
                        type="text"
                        value={sqlTableName}
                        onChange={(e) => setSqlTableName(e.target.value)}
                        className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                      />
                    </div>
                    <div>
                      <label className="block text-slate-600 dark:text-slate-300 mb-1">
                        每批 INSERT 行数
                      </label>
                      <input
                        type="number"
                        min={1}
                        max={5000}
                        value={sqlBatchSize}
                        onChange={(e) => setSqlBatchSize(Number(e.target.value) || 500)}
                        className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                      />
                    </div>
                  </div>
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={sqlIncludeDdl}
                      onChange={(e) => setSqlIncludeDdl(e.target.checked)}
                    />
                    <span>前置生成 CREATE TABLE 建表语句（按列画像自动推断 DOUBLE / VARCHAR）</span>
                  </label>
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={sqlEmptyTextAsNull}
                      onChange={(e) => setSqlEmptyTextAsNull(e.target.checked)}
                    />
                    <span>空单元格输出为 SQL NULL（取消则输出空串 &apos;&apos;）</span>
                  </label>
                </div>
              )}
            </div>

            {/* Export directory bar */}
            <div className="pt-2 border-t border-slate-200 dark:border-slate-800 flex items-center justify-between gap-3 text-xs">
              <div className="min-w-0 flex-1">
                <div className="text-[11px] text-slate-500 dark:text-slate-400">受信任导出目录</div>
                <div className="font-mono text-[11px] text-slate-700 dark:text-slate-300 truncate">
                  {lastExportDir || '尚未授权目录（导出前将由系统弹窗选取）'}
                </div>
              </div>
              <button
                type="button"
                onClick={() => void handlePickDir()}
                className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 shrink-0"
              >
                <FolderOpen className="w-3.5 h-3.5" />
                选择目录
              </button>
              <button
                type="button"
                onClick={() => setExportModalOpen(true)}
                className="inline-flex items-center gap-1.5 px-4 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-700 text-white font-medium shrink-0"
              >
                <Download className="w-3.5 h-3.5" />
                立即导出
              </button>
            </div>

            {activeSheet.hasDisplay && (
              <div className="flex items-center gap-2 text-[11px] text-slate-500 dark:text-slate-400">
                <AlertTriangle className="w-3.5 h-3.5 text-amber-500 shrink-0" />
                <span>当前表含 Excel 显示格式，点击导出时可选择「完整原始值」或「Excel 格式文本」。</span>
              </div>
            )}
          </section>
        </div>
      </div>

      <ExportModal
        open={exportModalOpen}
        sheetIds={targetSheetIds}
        defaultBaseName={defaultBaseName}
        format={format}
        options={exportOptions}
        hasDisplay={activeSheet.hasDisplay}
        useWorkingSteps={useWorkingSteps}
        onClose={() => setExportModalOpen(false)}
      />
    </div>
  );
};

export default ConvertView;
