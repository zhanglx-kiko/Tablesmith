import React, { useState } from 'react';
import { useNavigate } from 'react-router-dom';
import {
  AlertCircle,
  AlertTriangle,
  CheckCircle2,
  Info,
  Loader2,
  MapPin,
  RefreshCw,
  Wrench,
  X,
} from 'lucide-react';
import { useDataStore } from '../../store/useDataStore';
import type { HealthFinding, HealthReport, RecipeStep } from '../../types';

interface HealthCheckDrawerProps {
  open: boolean;
  loading: boolean;
  report: HealthReport | null;
  onRefresh: () => void;
  onLocateRow: (row1Based: number, colIdx?: number) => void;
  onClose: () => void;
}

const HealthCheckDrawer: React.FC<HealthCheckDrawerProps> = ({
  open,
  loading,
  report,
  onRefresh,
  onLocateRow,
  onClose,
}) => {
  const navigate = useNavigate();
  const setPendingStepTemplate = useDataStore((s) => s.setPendingStepTemplate);

  // Per-finding inline parameter drafts for variantSpelling & missing
  const [canonicalMap, setCanonicalMap] = useState<Record<string, string>>({});
  const [missingStrategyMap, setMissingStrategyMap] = useState<
    Record<string, { strategy: 'drop_row' | 'default_value'; defaultValue: string }>
  >({});

  if (!open) return null;

  const handleApplyFix = (finding: HealthFinding): void => {
    let step: RecipeStep | null = finding.suggestedStep ?? null;

    if (finding.type === 'variantSpelling' && finding.column && finding.variantCandidates?.length) {
      const canonical = canonicalMap[finding.id] ?? finding.variantCandidates[0]?.value ?? '';
      const variants = finding.variantCandidates
        .map((c) => c.value)
        .filter((v) => v !== canonical);
      step = {
        type: 'unifyVariants',
        col: finding.column,
        canonical,
        variants,
      };
    } else if (finding.type === 'missing' && finding.column) {
      const cfg = missingStrategyMap[finding.id] ?? {
        strategy: 'default_value' as const,
        defaultValue: '0',
      };
      step = {
        type: 'fillMissing',
        col: finding.column,
        strategy: cfg.strategy,
        defaultValue: cfg.strategy === 'default_value' ? cfg.defaultValue : undefined,
      };
    }

    if (step) {
      setPendingStepTemplate(step);
      navigate('/process');
    }
  };

  return (
    <aside
      data-testid={loading ? 'health-panel-loading' : 'health-panel'}
      className="w-[380px] shrink-0 h-full flex flex-col border-l border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] text-slate-900 dark:text-slate-100 no-print"
    >
      <div className="px-4 py-3 flex items-center justify-between border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#162032] shrink-0">
        <div className="font-semibold text-sm">数据体检（只读）</div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            disabled={loading}
            onClick={onRefresh}
            title="重新体检"
            className="p-1.5 rounded hover:bg-slate-200/70 dark:hover:bg-slate-800 text-slate-600 dark:text-slate-300 disabled:opacity-40"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
          </button>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭数据体检"
            className="p-1.5 rounded hover:bg-slate-200/70 dark:hover:bg-slate-800 text-slate-500 hover:text-slate-900 dark:hover:text-slate-100"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      </div>

      {/* Summary strip */}
      {report && (
        <div
          data-testid="health-summary"
          className="px-4 py-2.5 flex items-center justify-between border-b border-slate-200 dark:border-slate-800 text-xs bg-slate-50/60 dark:bg-[#111827] shrink-0 tabular-nums"
        >
          <span className="text-slate-500 dark:text-slate-400">
            扫描 {report.totalRows.toLocaleString('zh-CN')} 行
          </span>
          <div className="flex items-center gap-2.5">
            <span className="text-rose-600 dark:text-rose-400 font-semibold">
              {report.errorCount} 个错误
            </span>
            <span className="text-amber-600 dark:text-amber-400 font-semibold">
              {report.warnCount} 个注意
            </span>
            <span className="text-blue-600 dark:text-blue-400 font-semibold">
              {report.infoCount} 个提示
            </span>
          </div>
        </div>
      )}

      {/* Findings list */}
      <div className="flex-1 overflow-y-auto divide-y divide-slate-200 dark:divide-slate-800">
        {loading ? (
          <div className="h-48 flex items-center justify-center gap-2 text-xs text-slate-500 dark:text-slate-400">
            <Loader2 className="w-4 h-4 animate-spin text-blue-600 dark:text-blue-400" />
            <span>正在扫描 11 类数据质量规则…</span>
          </div>
        ) : !report || report.findings.length === 0 ? (
          <div className="p-8 text-center">
            <CheckCircle2 className="w-8 h-8 text-emerald-500 mx-auto" />
            <div className="mt-2.5 text-sm font-medium">未发现数据质量异常</div>
            <div className="mt-1 text-xs text-slate-500 dark:text-slate-400">
              11 类只读体检规则全部通过。
            </div>
          </div>
        ) : (
          report.findings.map((f) => {
            const sevIcon =
              f.severity === 'error' ? (
                <AlertCircle className="w-4 h-4 text-rose-500 shrink-0 mt-0.5" />
              ) : f.severity === 'warn' ? (
                <AlertTriangle className="w-4 h-4 text-amber-500 shrink-0 mt-0.5" />
              ) : (
                <Info className="w-4 h-4 text-blue-500 shrink-0 mt-0.5" />
              );

            const canFix =
              Boolean(f.suggestedStep) ||
              (f.type === 'variantSpelling' && Boolean(f.variantCandidates?.length)) ||
              f.type === 'missing';

            const missingCfg = missingStrategyMap[f.id] ?? {
              strategy: 'default_value' as const,
              defaultValue: '0',
            };

            return (
              <div
                key={f.id}
                data-testid="health-issue"
                data-kind={f.type}
                className="p-3.5 space-y-2 text-xs"
              >
                <div className="flex items-start gap-2">
                  {sevIcon}
                  <div className="flex-1 min-w-0">
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-semibold text-slate-900 dark:text-slate-100 truncate">
                        {f.column ? `列「${f.column}」` : '全表检查'}
                      </span>
                      <span className="text-[11px] font-medium text-slate-500 dark:text-slate-400 tabular-nums shrink-0">
                        {f.count.toLocaleString('zh-CN')} 处
                      </span>
                    </div>
                    <p className="mt-0.5 text-slate-600 dark:text-slate-300 leading-relaxed">
                      {f.message}
                    </p>
                  </div>
                </div>

                {/* Variant spelling inline canonical selector */}
                {f.type === 'variantSpelling' && f.variantCandidates && f.variantCandidates.length > 0 && (
                  <div className="pl-6 space-y-1">
                    <label className="text-[11px] text-slate-500 dark:text-slate-400 block">
                      统一为规范写法：
                    </label>
                    <select
                      value={canonicalMap[f.id] ?? f.variantCandidates[0]?.value ?? ''}
                      onChange={(e) =>
                        setCanonicalMap((prev) => ({ ...prev, [f.id]: e.target.value }))
                      }
                      className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] text-xs"
                    >
                      {f.variantCandidates.map((cand) => (
                        <option key={cand.value} value={cand.value}>
                          {cand.value}（出现 {cand.count} 次）
                        </option>
                      ))}
                    </select>
                  </div>
                )}

                {/* Missing value inline strategy selector */}
                {f.type === 'missing' && (
                  <div className="pl-6 flex items-center gap-1.5">
                    <select
                      value={missingCfg.strategy}
                      onChange={(e) =>
                        setMissingStrategyMap((prev) => ({
                          ...prev,
                          [f.id]: {
                            ...missingCfg,
                            strategy: e.target.value as 'drop_row' | 'default_value',
                          },
                        }))
                      }
                      className="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] text-xs"
                    >
                      <option value="default_value">填充默认值</option>
                      <option value="drop_row">删除空值行</option>
                    </select>
                    {missingCfg.strategy === 'default_value' && (
                      <input
                        type="text"
                        value={missingCfg.defaultValue}
                        onChange={(e) =>
                          setMissingStrategyMap((prev) => ({
                            ...prev,
                            [f.id]: { ...missingCfg, defaultValue: e.target.value },
                          }))
                        }
                        placeholder="填充值"
                        className="flex-1 min-w-0 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] text-xs"
                      />
                    )}
                  </div>
                )}

                {/* Sample row locator chips (1-based row numbers) */}
                {f.sampleRows.length > 0 && (
                  <div className="pl-6 flex flex-wrap items-center gap-1">
                    <span className="text-[11px] text-slate-400 dark:text-slate-500 mr-0.5">
                      样本行:
                    </span>
                    {f.sampleRows.slice(0, 8).map((rowNum) => (
                      <button
                        key={rowNum}
                        type="button"
                        onClick={() => onLocateRow(rowNum, f.colIdx)}
                        className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded bg-slate-100 dark:bg-slate-800 hover:bg-blue-100 dark:hover:bg-blue-900/50 text-slate-700 dark:text-slate-300 hover:text-blue-700 dark:hover:text-blue-300 tabular-nums text-[11px]"
                      >
                        <MapPin className="w-2.5 h-2.5" />
                        第 {rowNum} 行
                      </button>
                    ))}
                  </div>
                )}

                {canFix && (
                  <div className="pl-6 pt-0.5">
                    <button
                      type="button"
                      onClick={() => handleApplyFix(f)}
                      className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md bg-blue-50 dark:bg-blue-950/60 text-blue-700 dark:text-blue-300 hover:bg-blue-100 dark:hover:bg-blue-900/60 font-medium border border-blue-200 dark:border-blue-800/70"
                    >
                      <Wrench className="w-3 h-3" />
                      一键修复（前往数据处理）
                    </button>
                  </div>
                )}
              </div>
            );
          })
        )}
      </div>
    </aside>
  );
};

export default HealthCheckDrawer;
