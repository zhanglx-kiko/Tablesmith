import type { ValueMode } from './domain';

export type PaletteTheme =
  | 'business'
  | 'tech'
  | 'morandi'
  | 'sunset'
  | 'ocean'
  | 'purple'
  | 'emerald'
  | 'amber';

export type ChartType = 'line' | 'bar' | 'area' | 'pie' | 'scatter' | 'combo';
export type BarStackMode = 'grouped' | 'stacked' | 'percent_stacked';
export type ChartAggType = 'none' | 'sum' | 'avg' | 'count' | 'max' | 'min';

export interface ChartSeriesSpec {
  yField: string;
  renderAs: 'bar' | 'line' | 'area' | 'pie' | 'scatter';
  yAxisIndex: 0 | 1;
  agg?: ChartAggType;
}

export interface ChartQueryConfig {
  chartType: ChartType;
  barStackMode?: BarStackMode;
  xField: string;
  series: ChartSeriesSpec[];
  maxPoints: number;
}

export interface ChartSeriesPayload {
  categories: string[];
  series: Array<{
    name: string;
    renderAs: string;
    yAxisIndex: 0 | 1;
    values: Array<number | null>;
  }>;
  aggregatedOrSampled: boolean;
  appliedStrategy: 'raw' | 'grouped_agg' | 'stride_sample';
  sourceRowCount: number;
}

export type ExportFormat = 'xlsx' | 'csv' | 'json' | 'xml' | 'yaml' | 'sql';

export interface ExportOptions {
  csvDelimiter?: ',' | ';' | '\t' | '|';
  csvBom?: boolean;
  csvEscapeFormulaPrefix?: boolean;
  jsonPretty?: boolean;
  xmlRootName?: string;
  xmlRowName?: string;
  sqlTableName?: string;
  sqlIncludeDdl?: boolean;
  sqlEmptyTextAsNull?: boolean;
  sqlBatchSize?: number;
  xlsxSheetNames?: Record<string, string>;
}

export interface ReportKpiItem {
  id: string;
  label: string;
  sheetId: string;
  useWorkingSteps?: boolean;
  col: string;
  agg: 'sum' | 'avg' | 'count' | 'max' | 'min';
  prefix?: string;
  suffix?: string;
}

export interface ReportChartSource {
  sheetId: string;
  useWorkingSteps?: boolean;
  queryConfig: ChartQueryConfig;
  paletteTheme: PaletteTheme;
  lightness: number;
}

export type ReportBlock =
  | {
      id: string;
      type: 'header';
      title: string;
      subtitle?: string;
      author?: string;
      department?: string;
      date?: string;
      showDivider?: boolean;
    }
  | { id: string; type: 'kpiRow'; items: ReportKpiItem[] }
  | {
      id: string;
      type: 'chart';
      title: string;
      chartSource?: ReportChartSource;
      svgContent: string;
      aspectRatio?: number;
    }
  | {
      id: string;
      type: 'summaryTable';
      title: string;
      sheetId: string;
      useWorkingSteps?: boolean;
      cols: string[];
      maxRows: number;
      valueMode: ValueMode;
    }
  | { id: string; type: 'markdownNotes'; title?: string; markdown: string }
  | { id: string; type: 'pageBreak' };

export type ReportFontFamily = 'sans' | 'serif';

export interface ReportDocumentSpec {
  orientation: 'portrait' | 'landscape';
  headerText?: string;
  showPageNumbers: boolean;
  headingFont: ReportFontFamily;
  bodyFont: ReportFontFamily;
  blocks: ReportBlock[];
}
