# 表匠（Tablesmith）软件设计说明书（SDD）

| 项目 | 说明 |
| :--- | :--- |
| 产品名称 | 表匠（Tablesmith） |
| 基线版本 | **V1.0 完整架构与工程设计基线**（Single Source of Truth） |
| 技术栈 | Tauri 2.0（Rust 2021）+ 嵌入式 DuckDB + React 19 + TypeScript 5（Strict）+ Zustand 5 + AG Grid 33 Community + Apache ECharts 5 + Tailwind CSS 3 |
| 目标读者 | 前端/Rust 开发工程师、架构评审者、QA 自动化工程师、AI 实施代理 |
| 配套文档 | 产品需求、红线口径与验收矩阵见 [`SRS.md`](SRS.md)；运行与目录指南见 [`../README.md`](../README.md) |

> **状态标签与替换原则**：本文档定义 V1.0 完整目标架构，状态标签与 [`SRS.md`](SRS.md) 保持完全一致，统一使用 `[已达成]`、`[待升级]`、`[V1.0 新增]`。按照项目「无必要不兼容原则」，当新架构（如 Rust DuckDB 存储、AG Grid 无限虚拟分页、矢量 PDF 引擎）在对应纵切片落地后，**彻底删除被替代的旧实现**（如前端全量 `string[][]` IndexedDB 缓存、旧 TS 侧计算引擎副本、`html2canvas` 截图 PDF），不保留双轨兼容分支。

---

## 1. 总体架构与模块依赖方向

### 1.1 四层单向依赖架构

表匠采用 **“薄 UI 表现层 + Rust 本地分析引擎核心层”** 架构：前端只负责交互、可视区渲染与轻量 UI 状态，所有大数据存储、索引、查询、体检、表达式求值、透视、对比、关联与矢量 PDF 编译均下沉至受信任的 Rust 后端。

```mermaid
flowchart TD
    subgraph L1["表现层 — React 19 + Tailwind CSS (WebView 非受信环境)"]
        Shell["App / Sidebar / GlobalToast / ExportModal"]
        V1["DataSourceView (AG Grid 无限虚拟分页 + 搜索 + 体检 + 纠错)"]
        V2["ConvertView (5格式双向互转 + SQL单向导出 + 多Sheet打包)"]
        V3["ChartView (ECharts 5 交互图表 + SVG/PNG)"]
        V4["ProcessView (清洗/表达式/多值透视/对比/Recipe)"]
        V5["ReportView (模块化A4报表画布 + 矢量PDF)"]
    end

    subgraph L2["前端状态与适配层 — Zustand + TypeScript Services"]
        Store["useDataStore (数据集元数据 / 激活表 / 主题 / 缩放 / Toast)"]
        IpcClient["Typed IPC Client (强类型 invoke + Abort/Cancel 协议)"]
        Fallback["SheetJS 兜底读取器 (仅限 ods、异常 xlsb 及 xls/xlsb 公式补充)"]
    end

    subgraph L3["受信任核心引擎层 — Rust (src-tauri/src/)"]
        Cmd["commands.rs (IPC 路由 / 参数与路径校验 / TaskRegistry)"]
        Ingest["import/ (calamine / xlsx_formats / binary_formats / 保真文本解析)"]
        Engine["engine/ (嵌入式 DuckDB 读写连接治理 / 三通道保真表 / 分页查询)"]
        Ops["ops/ (体检 / AST表达式编译器 / 清洗 / 多值透视与下钻 / 对比与JOIN)"]
        Export["export/ (XLSX多表/CSV/JSON/XML/YAML/SQL + 矢量PDF排版引擎)"]
    end

    subgraph L4["本地操作系统与持久化层"]
        DiskDB["AppData 本地工作区 (workspace.duckdb + 偏好配置)"]
        OSFS["受限作用域本地文件系统 (只读源文件路径 + 用户确认导出目录)"]
    end

    L1 --> Store
    L1 --> IpcClient
    L2 --> Fallback
    IpcClient <-->|"Tauri 2 IPC (JSON / Binary Response)"| Cmd
    Cmd --> Ingest
    Cmd --> Engine
    Cmd --> Ops
    Cmd --> Export
    Ingest --> Engine
    Ops --> Engine
    Export --> Engine
    Engine <--> DiskDB
    Ingest -->|"只读"| OSFS
    Export -->|"防覆盖写入"| OSFS
```

### 1.2 依赖方向与分层红线

1. **严格单向依赖**：`Views/Components → Hooks/Store → IPC Client → Rust Commands → Engine/Ops/Export`。禁止底层引擎反向依赖 UI 结构；禁止前端视图直接拼装 SQL 或操作原始磁盘路径。
2. **前后端职责划分**：
   - **前端（Untrusted）**：可视窗口（Viewport）渲染、即时交互反馈、快捷键、图表绘制（Canvas/SVG）、模态框与表单草稿。
   - **Rust 后端（Trusted）**：所有磁盘读写校验、文件大小与安全防御、DuckDB 生命周期管理、百万行查询与聚合、受控编辑覆写层持久化、矢量 PDF 编译与防覆盖落盘。
3. **跨层契约同步**：Rust 结构体（`#[serde(rename_all = "camelCase")]`）与 TypeScript 接口必须一一对应；字段增删须在同一提交内两端同步更新并清理旧字段。

---

## 2. 核心数据模型与持久化设计

### 2.1 DuckDB 三通道保真存储架构 `[V1.0 新增 — 替换前端全量 string[][] 与 IndexedDB]`

为同时满足 **NFR-01（50 万~100 万+行流畅分析）** 与 **RL-01（原始值零失真）**，禁止将原始文件交由 DuckDB 默认类型推断直接导入（否则会丢失前导零、截断超长数字并破坏 Excel 空格与日期规则）。

表匠采用 **「表匠受控解析 + DuckDB 三通道存储」**：

```mermaid
erDiagram
    WORKSPACES ||--o{ DATASETS : contains
    DATASETS ||--o{ SHEETS : contains
    SHEETS ||--|| SHEET_RAW_TABLE : "主数据表 (原始文本+伴生索引)"
    SHEETS ||--o{ SHEET_CELL_META : "稀疏格式/公式表"
    SHEETS ||--o{ SHEET_CELL_EDITS : "受控编辑覆写日志"
    SHEETS ||--o{ SHEET_STEPS : "处理步骤快照链"

    DATASETS {
        string dataset_id PK
        string file_name
        string file_type
        string source_path_hash
        json import_notes
        bigint created_at
    }
    SHEETS {
        string sheet_id PK
        string dataset_id FK
        string name
        int ordinal
        json headers
        json column_profiles
        bigint row_count
        bool has_display
        bool has_formulas
    }
    SHEET_RAW_TABLE {
        bigint __row_id PK
        varchar c_0 "原始精确文本"
        double n_0 "伴生数值索引 (可空)"
        bigint d_0 "伴生日期毫秒 (可空)"
    }
    SHEET_CELL_META {
        bigint row_id PK
        int col_idx PK
        varchar display_text "与原值不同时存"
        varchar formula_text "不含前导="
    }
    SHEET_CELL_EDITS {
        bigint edit_id PK
        bigint row_id
        int col_idx
        varchar old_value
        varchar new_value
        double new_num "新值数值索引 (可空)"
        bigint new_date "新值日期毫秒 (可空)"
        bigint edited_at
        varchar status "active | undone | discarded"
    }
    SHEET_STEPS {
        string sheet_id PK, FK
        int step_index PK
        string op_type
        json step_payload
        string snapshot_table
        bigint rows_before
        bigint rows_after
    }
```

#### 三通道分工与列画像规则
1. **通道 1 — 原始精确文本主表（`s_<sheet_id>`）**：
   - 主键 `__row_id BIGINT` 严格保持源文件行序（0-based），用于稳定定位、AG Grid `getRowId`、下钻回溯与覆写叠加；
   - 每个字段列 `c_<i> VARCHAR` 保存经表匠规整器产出的精确原始文本（完整双精度、前导零、长编号、标准日期文本、原始错误码）；
   - **列画像判定阈值**：采样该列前 200 个非空单元格，满足 `parseNumericCell` 财务数值口径占比 `>= 0.8` 判为 `'number'`，否则满足 `parseDateCell` 占比 `>= 0.8` 判为 `'date'`，其余为 `'text'`；
   - **伴生索引生成条件**：凡非空样本中 `parseNumericCell` 占比 `>= 0.7` 即生成 `n_<i> DOUBLE`（兼容含少量脏文本的数值列加速排序/筛选/聚合），日期占比 `>= 0.7` 即生成 `d_<i> BIGINT`（UTC 毫秒）；
   - **纯数字与带格式数字文本区分**：去重（`FR-05`）与对比（`FR-08`）严格区分裸数字与带格式数字文本（`1000` ≠ `1,000`，`0.1` ≠ `10%`）；仅当原文本 `c_<i>` 匹配裸数字正则 `exactNumber`（可选符号、整数/小数/科学计数，无千分位/货币/百分号/括号）时按 `n_<i>` 数值比对，否则按 `c_<i>` 原文本比对。
2. **通道 2 — 稀疏格式与公式伴生表（`m_<sheet_id>`）**：
   - 仅记录 `display_text IS NOT NULL OR formula_text IS NOT NULL` 的稀疏单元格，在 `(row_id, col_idx)` 上建复合主键；
   - 对纯 CSV/JSON 等无格式表不创建该表，避免百万行场景下的空间浪费。
3. **通道 3 — 受控编辑覆写日志表（`e_<sheet_id>`）与撤销/重做状态机**：
   - 在 `(row_id, col_idx, edit_id DESC)` 上建索引；写入新覆写时同步用 `parseNumericCell` / `parseDateCell` 计算 `new_num` 与 `new_date`；
   - **三态流转（`status: 'active' | 'undone' | 'discarded'`）**：
     - `apply_cell_edit`：先将该表所有 `status = 'undone'` 记录置 `'discarded'`（截断重做栈），再插入新记录（`status = 'active'`）；
     - `undo_cell_edit`：取 `status = 'active'` 中 `edit_id` 最大者置 `'undone'`；
     - `redo_cell_edit`：取 `status = 'undone'` 中 `edit_id` 最小者（即最近刚撤销的栈顶记录）恢复为 `'active'`；
     - `restore_cell_original`：将该 `(row_id, col_idx)` 全部 `status IN ('active', 'undone')` 记录置 `'discarded'`，不可再重做；
     - `clear_all_cell_edits`：将该表全部 `status IN ('active', 'undone')` 记录置 `'discarded'`，不可再重做；
   - **有效值叠加与计数口径**：
     - 查询、排序、筛选、聚合、导出与加工时，对每个单元格取最新一条 `status = 'active'` 的记录，通过 `COALESCE(e.new_value, s.c_i)`、`COALESCE(e.new_num, s.n_i)`、`COALESCE(e.new_date, s.d_i)` 叠加生效；
     - `SheetMeta.editCount` 定义为当前存在 `status = 'active'` 覆写的**唯一单元格数**（`COUNT(DISTINCT (row_id, col_idx))`），与 `list_cell_edits` 展示的「已改单元格列表」逐条对应；
     - 存在 `active` 覆写的单元格在查询视图中强制置空 `display_text` 与 `formula_text`（隐藏绿色公式角标，改为显示浅琥珀色「已手动修改」角标并悬停展示最初原值）；当该格不再有任何 `active` 覆写时，原始 `m_<sheet_id>` 的 `display_text`、`formula_text` 与绿色公式角标自动恢复。

### 2.2 跨端核心契约结构（TypeScript ↔ Rust）

#### 1. 导入原始网格契约 `RawWorkbook` `[已达成]`
前后端共用统一导入中间网格（`src-tauri/src/commands.rs` ↔ `src/services/import/types.ts`）：

```typescript
export interface DateCell { date: string; serial?: number; }
export interface ErrorCell { error: string; }
export type GridCell = null | string | number | boolean | DateCell | ErrorCell;
export type MergeRange = [number, number, number, number];

export interface RawSheet {
  name: string;
  hidden: boolean;
  origin: [number, number];
  cells: GridCell[][];
  merges: MergeRange[];
  uncachedFormulas: number;
  formats: string[];
  cellFormats: number[][];             // 与 cells 同维，指向 formats 下标，-1 为常规
  formulas: Array<[number, number, string]>; // [row, col, formula] 不含前导 =
}

export interface RawWorkbook {
  sheets: RawSheet[];
  notices: string[];
  date1904: boolean;
  formulasPending?: boolean;           // xls/xlsb 需经 SheetJS 补充稀疏公式
  recalcOnOpen?: boolean;              // <calcPr fullCalcOnLoad="1"> 提示
}
```

#### 2. 工作区、分页、纠错与结构化错误契约 `[V1.0 新增]`
V1.0 中 Zustand `useDataStore` 不再存放整张表的 `rows: string[][]`，所有跨端数据严格使用下列强类型结构：

```typescript
export type ValueMode = 'excel' | 'raw';

export interface SheetMeta {
  sheetId: string;
  name: string;
  headers: string[];
  rowCount: number;
  columnProfiles: Array<'text' | 'number' | 'date'>;
  hasDisplay: boolean;
  hasFormulas: boolean;
  editCount: number;                   // 当前存在 active 覆写的唯一单元格数
}

export interface DatasetMeta {
  datasetId: string;
  fileName: string;
  fileType: string;
  sheets: SheetMeta[];
  importNotes?: string[];
}

export interface WorkspaceSnapshot {
  datasets: DatasetMeta[];
  activeDatasetIndex: number;
  activeSheetIndex: number;
  workspaceBytes: number;
}

export type ImportOutcomePayload =
  | { kind: 'imported'; dataset: DatasetMeta }
  | { kind: 'needsFallback'; fileName: string; fileType: string; reason: string }
  | { kind: 'needsFormulaBytes'; dataset: DatasetMeta };

export interface SortSpec {
  colIdx: number;
  direction: 'asc' | 'desc';
}

export type FilterOperator =
  | 'contains' | 'not_contains' | 'eq' | 'neq'
  | 'gt' | 'lt' | 'gte' | 'lte'
  | 'is_empty' | 'not_empty';

export interface ColumnFilterSpec {
  colIdx: number;
  kind: 'number' | 'text' | 'date';
  op: FilterOperator;
  value?: string;                      // 区间筛选由同列两条 AND 条件表达
}

export interface PageRow {
  rowId: number;
  cells: string[];                     // 叠加有效覆写后的当前原始文本
  display?: Record<number, string>;    // 稀疏：Excel 显示文本（被编辑格不返回）
  formulas?: Record<number, string>;   // 稀疏：不含前导 = 的公式文本（被编辑格不返回）
  edited?: Record<number, string>;     // 稀疏：colIdx -> 最初原始值 originalValue
}

export type CellEditStatus = 'active' | 'undone' | 'discarded';

export interface CellEditActionResult {
  editId: number;
  rowId: number;
  colIdx: number;
  oldValue: string;
  newValue: string;
  editedAt: number;
}

export interface CellEditRecord {
  rowId: number;
  colIdx: number;
  header: string;
  originalValue: string;               // 原始主表 s_ 中的最初原值
  currentValue: string;                // 当前最新 active 覆写值
  lastEditId: number;
  editedAt: number;
}

export type AppErrorCode =
  | 'INVALID_INPUT' | 'FILE_TOO_LARGE' | 'ENCRYPTED_FILE'
  | 'MALICIOUS_CONTENT' | 'EXPRESSION_ERROR' | 'MISSING_COLUMN'
  | 'CANCELLED' | 'IO_ERROR' | 'DB_ERROR';

export interface AppErrorPayload {
  code: AppErrorCode;
  message: string;                     // 面向用户的中文可操作指引
  detail?: Record<string, unknown>;    // 如 { stepIndex, column, line, col }
}
```

#### 3. 体检、透视、Recipe、对比/关联、图表、导出与报表契约 `[待升级]`

```typescript
export type HealthFindingType =
  | 'duplicateKey' | 'formulaError' | 'duplicateRow' | 'whitespace'
  | 'numberAsText' | 'nonNumeric' | 'mixedDateFormat' | 'variantSpelling'
  | 'typedInFormulaColumn' | 'missing' | 'outlier';

export interface HealthFinding {
  id: string;
  type: HealthFindingType;
  severity: 'error' | 'warn' | 'info';
  column?: string;
  colIdx?: number;
  count: number;
  message: string;
  sampleRows: number[];                // 1-based 行号样例，点击可清除筛选并定位
  suggestedStep?: RecipeStep;          // 可确定性修复项附带一键清洗模板
}

export interface HealthReport {
  sheetId: string;
  totalRows: number;
  errorCount: number;
  warnCount: number;
  infoCount: number;
  findings: HealthFinding[];
}

export interface PivotMetric {
  id: string;
  valueField: string;
  aggType: 'sum' | 'avg' | 'count' | 'distinct' | 'max' | 'min';
  valueMode: 'raw' | 'percent_total' | 'percent_row' | 'percent_col';
}

export interface PivotConfig {
  rowFields: string[];                 // 1~3 级行维度
  colField?: string;                   // 可选列交叉维度
  metrics: PivotMetric[];              // >=1 项度量指标
  preFilters?: Array<{ col: string; selectedValues: string[] }>; // 多选切片器
  sortBy?: { kind: 'default' | 'row_asc' | 'row_desc' | 'metric_asc' | 'metric_desc'; metricId?: string };
  showRowTotals: boolean;
  showColTotals: boolean;
}

export type RecipeStep =
  | { type: 'dedupe'; cols?: string[] }
  | { type: 'removeEmptyRows' }
  | { type: 'trim'; cols?: string[] }
  | { type: 'normalizeNumbers'; cols: string[] }
  | { type: 'normalizeDates'; cols: string[] }
  | { type: 'unifyVariants'; col: string; canonical: string; variants: string[] }
  | { type: 'replaceText'; col: string; find: string; replace: string; caseSensitive: boolean }
  | { type: 'splitColumn'; col: string; delimiter: string; newCols: string[] }
  | { type: 'fillMissing'; col: string; strategy: 'drop_row' | 'default_value'; defaultValue?: string }
  | { type: 'filter'; logic: 'AND' | 'OR'; conditions: Array<{ col: string; op: FilterOperator; value?: string }> }
  | { type: 'computeExpr'; newCol: string; expr: string }
  | { type: 'mask'; col: string; strategy: 'phone' | 'id_card' | 'name' | 'email' | 'all' }
  | { type: 'deleteColumns'; cols: string[] }
  | { type: 'pivot'; config: PivotConfig };

export interface RecipeV2 {
  version: 2;
  name: string;
  sourceHeaders: string[];
  steps: RecipeStep[];                 // 仅含单表可复用步骤；不含跨表操作与受控编辑 Overlay
}

export interface StepSummary {
  stepIndex: number;
  opType: RecipeStep['type'];
  label: string;
  rowsBefore: number;
  rowsAfter: number;
  colsBefore: number;
  colsAfter: number;
}

export interface CompareConfig {
  keyCols: string[];
  ignoreTrim: boolean;
  ignoreCase: boolean;
}

export interface JoinConfig {
  kind: 'join';
  joinType: 'inner' | 'left' | 'right' | 'full';
  leftKeys: string[];
  rightKeys: string[];
  duplicateMode: 'first_match' | 'all_matches'; // VLOOKUP 首条匹配 vs 关系连接全展开
}

export interface UnionConfig {
  kind: 'union';
  includeSourceColumn: boolean;
}

export interface DiffOrJoinSummary {
  leftRows: number;
  rightRows: number;
  resultRows: number;
  modified?: number;
  added?: number;
  removed?: number;
  unchanged?: number;
  dupLeftKeys?: number;
  dupRightKeys?: number;
  emptyKeys?: number;
  onlyLeftCols?: string[];
  onlyRightCols?: string[];
  duplicateRightSamples?: string[];
}

export interface ChartQueryConfig {
  chartType: 'line' | 'bar' | 'area' | 'pie' | 'scatter' | 'combo';
  xField: string;
  series: Array<{ yField: string; renderAs: 'bar' | 'line' | 'area' | 'pie' | 'scatter'; yAxisIndex: 0 | 1; agg?: 'none' | 'sum' | 'avg' | 'count' }>;
  maxPoints: number;                   // 默认 2000，超限时走聚合或等距采样
}

export interface ChartSeriesPayload {
  categories: string[];
  series: Array<{ name: string; renderAs: string; yAxisIndex: 0 | 1; values: Array<number | null> }>;
  aggregatedOrSampled: boolean;
  sourceRowCount: number;
}

export interface ExportOptions {
  csvDelimiter?: ',' | ';' | '\t' | '|';
  csvBom?: boolean;
  jsonPretty?: boolean;
  sqlTableName?: string;
  sqlIncludeDdl?: boolean;
  xlsxSheetNames?: Record<string, string>; // 多工作表打包导出时的自定义表名映射
}

export type ReportBlock =
  | { id: string; type: 'header'; title: string; subtitle?: string; author?: string; department?: string; date?: string }
  | { id: string; type: 'kpiRow'; items: Array<{ label: string; sheetId: string; col: string; agg: 'sum' | 'avg' | 'count' | 'max' | 'min'; unit?: string }> }
  | { id: string; type: 'chart'; title: string; svgContent: string; aspectRatio?: number }
  | { id: string; type: 'summaryTable'; title: string; sheetId: string; cols: string[]; maxRows: number; valueMode: ValueMode }
  | { id: string; type: 'markdownNotes'; title?: string; markdown: string }
  | { id: string; type: 'pageBreak' };

export interface ReportDocumentSpec {
  orientation: 'portrait' | 'landscape';
  headerText?: string;
  showPageNumbers: boolean;
  blocks: ReportBlock[];
}
```

#### 4. 持久化与配置存储规划

| 存储介质 | 位置 | 存放内容 | 演进清理策略 |
| :--- | :--- | :--- | :--- |
| 本地 DuckDB 数据库 | `$APPDATA/com.zhanglx.tablesmith/workspace.duckdb` | 打开的数据集、三通道工作表、稀疏格式/公式、受控编辑日志、步骤快照表 | Slice 1 落地后**删除** `src/services/storageService.ts` 的全量 IndexedDB 缓存实现 |
| `localStorage` | WebView 本地存储 | 轻量 UI 偏好：`tablesmith_theme_mode`、`tablesmith_table_zoom`、`tablesmith_value_mode`、`tablesmith_last_export_dir`、`tablesmith_recent_history`（仅最近 25 条元数据） | 保持轻量键值，严禁写入行级业务数据 |
| 处理步骤文件 | 用户导出目录 `*.tablesmith-steps.json` | `RecipeV2` JSON（仅可复用单表步骤；数据源受控编辑独立于步骤文件） | Slice 3 落地后替换旧版步骤格式，严格校验版本号与每步 Schema |

---

## 3. Tauri 2.0 Rust IPC 契约全表

所有前端到后端的调用统一走 `invoke`，Rust 侧对每个命令做入参校验、权限范围核查并返回结构化 `AppErrorPayload`。

### 3.1 现有已落地 IPC 命令 `[已达成]`

| 命令名 | 入参 | 返回值 | 安全校验与说明 |
| :--- | :--- | :--- | :--- |
| `read_file_data` | `{ path: string }` | `ReadPayload`（`Workbook` / `Text` / `Unparsed`） | 校验扩展名白名单、文件存在性、≤ 200 MB；`spawn_blocking` 避免阻塞异步运行时 |
| `read_file_bytes` | `{ path: string }` | `tauri::ipc::Response`（二进制 `ArrayBuffer`） | 仅允许电子表格扩展名，用于 `Unparsed`（ods/异常 xlsb）及 xls/xlsb 公式兜底读取 |
| `save_file` | `{ path: string, content: string }` | `()` | 自动创建父目录，写入 UTF-8 文本 |
| `save_binary_file` | `{ path: string, data: Vec<u8> }` | `()` | 写入二进制导出（`.xlsx` / `.png` / `.pdf`） |
| `get_unique_filepath` | `{ path: string }` | `string` | 同名检测与 `(1)` / `(2)` 智能递增，避免 `(1) (1)` 与静默覆盖，上限 10,000 次防死循环 |
| `show_in_folder` | `{ path: string }` | `()` | Windows 调 `explorer /select,`，macOS 调 `open -R`，校验目标存在 |

### 3.2 V1.0 引擎级核心 IPC 命令契约 `[V1.0 新增]`

> **现状迁移说明**：当前原型版本中的体检、透视、对比、加工、导出与 JSON/YAML/XML 解析运行在前端 TypeScript / Web Worker 中；在 V1.0 纵切片 1~5 中将按以下 IPC 契约统一下沉至 Rust DuckDB 后端，并在每片验证通过后**删除旧 TS 计算副本**，消除双轨逻辑。

| 分类 | 命令名 | 核心入参 | 返回值 | 说明 |
| :--- | :--- | :--- | :--- | :--- |
| **工作区与导入** | `workspace_init` | `()` | `WorkspaceSnapshot` | 打开本地 `workspace.duckdb` 并秒级恢复元数据与体积统计，不加载行数据 |
| | `import_file_to_workspace` | `{ path: string, taskId: string }` | `ImportOutcomePayload` | Rust 原生解析并流式入库 DuckDB（支持 `taskId` 取消）；若返回 `needsFallback` 或 `needsFormulaBytes` 则走 SheetJS 兜底/公式补充路径 |
| | `import_raw_workbook` | `{ fileName: string, fileType: string, workbook: RawWorkbook, taskId: string, sessionId?: string, chunkIndex?: number, isLastChunk?: boolean }` | `{ sessionId: string, dataset?: DatasetMeta }` | 接收剪贴板或 SheetJS 兜底网格；大文件按 50,000 行分片追加，最后一片提交并返回 `DatasetMeta` |
| | `append_sheet_formulas` | `{ datasetId: string, patches: Array<{ sheetIndex: number, formulas: Array<[number, number, string]> }> }` | `{ updatedCount: number }` | 专用于 `needsFormulaBytes`（xls/xlsb）路径，将 SheetJS 提取的稀疏公式批量回写至对应 `m_<sheet_id>` 并更新 `hasFormulas` |
| | `dataset_remove` | `{ datasetId: string }` | `()` | 事务级清理对应物理表、伴生表、覆写表并回收空间 |
| **分页与搜索** | `query_sheet_page` | `{ sheetId: string, startRow: number, endRow: number, sortModel: SortSpec[], filterModel: ColumnFilterSpec[], valueMode: ValueMode, taskId: string }` | `{ rows: PageRow[], totalRows: number, filteredRows: number }` | 供 AG Grid `IDatasource` 拉取块级数据（叠加覆写层、附带 `display`/`formulas`/`edited` 稀疏映射，支持取消） |
| | `search_sheet` | `{ sheetId: string, query: string, colIdx?: number, caseSensitive: boolean, exact: boolean, valueMode: ValueMode, limit: number, taskId: string }` | `{ totalMatches: number, hits: Array<{ rowId: number, colIdx: number }> }` | 后端 DuckDB 快速全文/单列检索，返回可跳转命中坐标 |
| | `copy_sheet_range` | `{ sheetId: string, rowIds?: number[], range?: { r1: number, c1: number, r2: number, c2: number }, colIndices: number[], valueMode: ValueMode, includeHeaders: boolean, taskId: string }` | `{ tsv: string, stats: { count: number, numericCount: number, sum: number, avg: number } }` | 后端按选区生成 TSV 剪贴板文本与状态栏快速汇总 |
| **体检与纠错** | `run_health_check` | `{ sheetId: string, taskId: string }` | `HealthReport` | 纯只读向量化扫描 11 类缺陷并生成 `suggestedStep`（支持 100 万行与取消） |
| | `apply_cell_edit` | `{ sheetId: string, rowId: number, colIdx: number, newValue: string }` | `{ edit: CellEditActionResult, editCount: number }` | 将该表 `undone` 置 `discarded`，写入 `active` 覆写并同步计算 `new_num`/`new_date` |
| | `undo_cell_edit` | `{ sheetId: string }` | `{ undoneEdit: CellEditActionResult \| null, editCount: number }` | 将最大 `edit_id` 的 `active` 记录置为 `undone` |
| | `redo_cell_edit` | `{ sheetId: string }` | `{ redoneEdit: CellEditActionResult \| null, editCount: number }` | 将最小 `edit_id` 的 `undone` 记录恢复为 `active` |
| | `restore_cell_original` | `{ sheetId: string, rowId: number, colIdx: number }` | `{ restoredCount: number, editCount: number }` | 将目标格全部 `active`/`undone` 置 `discarded`，一步还原最初原值及原公式/显示文本 |
| | `clear_all_cell_edits` | `{ sheetId: string }` | `{ clearedCount: number }` | 将整表全部 `active`/`undone` 置 `discarded`（前端须二次确认） |
| | `list_cell_edits` | `{ sheetId: string }` | `CellEditRecord[]` | 按最新 `editedAt DESC` 返回当前存在 `active` 覆写的唯一单元格清单 |
| **加工与透视** | `preview_expression` | `{ sheetId: string, expr: string, sampleSize: number }` | `{ ok: boolean, samples?: string[], error?: AppErrorPayload }` | 白名单 AST 校验 + 前 5 行实时预览 |
| | `apply_step` | `{ sheetId: string, step: RecipeStep, taskId: string }` | `{ stepSummary: StepSummary, nextSheetMeta: SheetMeta }` | 执行单步清洗/筛选/表达式/脱敏/删列/多值透视并写入 `SHEET_STEPS` 快照 |
| | `replay_recipe` | `{ sheetId: string, steps: RecipeStep[], taskId: string }` | `{ stepSummaries: StepSummary[], nextSheetMeta: SheetMeta }` | 先静态缺列校验（原子阻断），再按序重放全部步骤并返回逐步汇总数组 |
| | `undo_step` | `{ sheetId: string }` | `{ undoneStep: StepSummary \| null, currentSheetMeta: SheetMeta }` | 撤销当前步骤链最后一步并清理其快照表 |
| | `reset_steps` | `{ sheetId: string }` | `{ currentSheetMeta: SheetMeta }` | 清空全部步骤快照并恢复至未加工源表视图 |
| | `commit_steps_to_sheet` | `{ sheetId: string }` | `{ committedSheetMeta: SheetMeta }` | 「覆盖当前表」工作区副本（前端须二次确认；磁盘原文件始终只读不改） |
| | `pivot_drill_detail` | `{ sourceSheetId: string, pivotConfig: PivotConfig, rowKeys: string[], colKey?: string, taskId: string }` | `{ label: string, detailSheetId: string, rowCount: number }` | 按确定性源行条件构建只读下钻明细临时视图（复用 `query_sheet_page` 虚拟分页） |
| | `save_detail_as_sheet` | `{ detailSheetId: string, targetDatasetId: string, sheetName: string }` | `{ newSheetMeta: SheetMeta }` | 将下钻明细持久化另存为目标数据源的新工作表 |
| | `close_temp_sheet` | `{ tempSheetId: string }` | `()` | 关闭下钻弹窗或废弃对比/关联临时视图时释放临时表 |
| | `compare_sheets` | `{ leftSheetId: string, rightSheetId: string, config: CompareConfig, taskId: string }` | `{ summary: DiffOrJoinSummary, resultSheetId: string }` | 引擎级百万行双表差异对比 |
| | `join_or_union_sheets` | `{ leftSheetId: string, rightSheetIds: string[], config: JoinConfig \| UnionConfig, taskId: string }` | `{ summary: DiffOrJoinSummary, resultSheetId: string }` | 引擎级 4 类 JOIN（Inner/Left/Right/Full）与多表 Union |
| **图表与导出** | `query_chart_series` | `{ sheetId: string, config: ChartQueryConfig, taskId: string }` | `ChartSeriesPayload` | 超大表在后端按 X 轴分组聚合或采样（上限 2,000 点），避免向前端传递百万数据点 |
| | `export_dataset` | `{ sheetIds: string[], format: 'xlsx' \| 'csv' \| 'json' \| 'xml' \| 'yaml' \| 'sql', targetPath: string, valueMode: ValueMode, options: ExportOptions, taskId: string }` | `{ savedPath: string, bytesWritten: number }` | 后端流式写出单表 5 格式双向导出、SQL 单向导出或多工作表 `.xlsx`，不占前端内存 |
| | `export_vector_pdf` | `{ reportSpec: ReportDocumentSpec, targetPath: string, taskId: string }` | `{ savedPath: string, pageCount: number }` | Rust 矢量排版引擎直接编译多页可选中文本 PDF |
| **任务控制** | `cancel_task` | `{ taskId: string }` | `boolean` | 触发对应 `taskId` 的 `CancellationToken` 与专属 DuckDB `InterruptHandle::interrupt()`，不影响其他并发查询 |

---

## 4. 五大核心子系统详细设计

### 4.1 统一双路径导入与流式入库管线

```mermaid
sequenceDiagram
    participant U as 用户 (拖放/选择/粘贴)
    participant FE as React / useFileImport
    participant RS as Rust commands & import
    participant SJ as SheetJS 兜底 (仅 ods/异常xlsb/公式补充)
    participant DB as 嵌入式 DuckDB

    U->>FE: 选择或拖入多文件
    FE->>FE: 创建 taskId 与进度状态
    loop 逐文件隔离处理 (单文件失败不阻断批次)
        FE->>RS: invoke("import_file_to_workspace", { path, taskId })
        RS->>RS: 扩展名白名单 + 文件大小 <= 200MB + 安全拦截
        alt 原生路径完成 (xlsx/xlsm/csv/json/yaml/xml/xsd)
            RS->>RS: calamine / 格式与公式解析 / 保真文本解析 / 规整器
            RS->>DB: Appender 流式批量写入 s_表 + 稀疏 m_表
            DB-->>RS: 返回 DatasetMeta
            RS-->>FE: { kind: "imported", dataset }
        else 需要 SheetJS 兜底 (ods / 特殊 xlsb)
            RS-->>FE: { kind: "needsFallback", fileName, fileType, reason }
            FE->>RS: invoke("read_file_bytes", { path })
            FE->>SJ: Web Worker 解析为 RawWorkbook (近200MB按5万行分片)
            FE->>RS: invoke("import_raw_workbook", { ..., sessionId, chunkIndex, isLastChunk })
            RS->>DB: 写入三通道表
            RS-->>FE: { sessionId, dataset }
        else xls/xlsb 需补公式 (ADR-04)
            RS-->>FE: { kind: "needsFormulaBytes", dataset }
            FE->>RS: invoke("read_file_bytes", { path })
            FE->>SJ: 提取公式稀疏坐标
            FE->>RS: invoke("append_sheet_formulas", { datasetId, patches })
            RS->>DB: 批量回写 m_表并更新 hasFormulas
        end
    end
    FE->>FE: 更新 Store 元数据 & 展示导入说明/错误 Toast
```

- **解析迁移与双路径一致性防回归**：当前原型中 `jsonText.ts`、`js-yaml` 与 `fast-xml-parser` 运行在前端 TypeScript 层；Slice 1 将相同的保真语义与安全门禁完整迁入 Rust `src-tauri/src/import/` 以支撑百兆级文件流式入库并删除旧 TS 副本。桌面原生路径（Rust）与兜底路径（SheetJS）继续共用统一 `RawWorkbook` 契约与 `parity.test.ts` + 46 项语料单测逐格锁死零偏差。
- **解析安全门禁**：JSON 递归深度限制 512 层；YAML 采用 failsafe schema + 节点展开预算 `200_000 + text.length * 20` 拦截别名炸弹；XML 禁止 `DOCTYPE SYSTEM/PUBLIC` 外部实体加载，并对内部 DTD 实体展开实施同等节点预算上限以防实体放大攻击，同时完整解码数字字符引用；流式写入每 10,000 行检查一次 `CancellationToken`。
- **超大兜底文件内存保护**：对于接近 200 MB 的 `.ods` 或罕见异常二进制兜底文件，前端在独立 Web Worker 解析后按 50,000 行分片调用 `import_raw_workbook`（携带 `sessionId`、`chunkIndex` 与 `isLastChunk`）追加写入，避免单次巨型 IPC JSON 载荷导致内存翻倍。

### 4.2 百万行虚拟表格、DuckDB 并发连接、搜索与选区复制

```mermaid
sequenceDiagram
    participant AG as AG Grid 33 Community (infinite)
    participant FE as DataTable.tsx
    participant RS as Rust query_sheet_page
    participant DB as DuckDB 独立读连接 (s_表 + m_表 + e_表)

    AG->>FE: getRows({ startRow: 2000, endRow: 2200, sortModel, filterModel })
    FE->>RS: invoke("query_sheet_page", { ..., taskId })
    RS->>DB: 分配短生命周期读连接 + 登记 taskId InterruptHandle
    RS->>DB: SELECT 主表 LEFT JOIN 有效覆写表(status='active') WHERE 参数化筛选 ORDER BY 伴生索引/文本列 LIMIT 200 OFFSET 2000
    RS->>DB: SELECT 稀疏 m_表 WHERE row_id IN (...) AND 未被覆写
    DB-->>RS: 返回 200 行 PageRow + totalRows / filteredRows
    RS-->>FE: PageResponse
    FE->>AG: successCallback(rowsThisBlock, filteredRows)
```

- **DuckDB 读写并发与精准中断模型**：应用进程内持有单一 DuckDB 数据库实例：
  - **写连接串行**：所有变更操作（导入入库、覆写记录、步骤物化、删除数据集与 `CHECKPOINT`）经专用写连接串行执行，彻底消除元数据锁冲突；
  - **读连接隔离**：分页、搜索、体检、图表、导出等只读操作各通过 `Connection::try_clone()` 获得独立短生命周期读连接，并将专属 `InterruptHandle` 登记进 `TaskRegistry`；取消某长查询时仅中断该连接，绝不误杀并发运行的表格滚动分页。
- **AG Grid Community 零付费依赖方案**：采用 Community 原生 `rowModelType="infinite"`、`cacheBlockSize={200}`、`maxBlocksInCache={25}`、`maxConcurrentDatasourceRequests={2}`，前端内存恒定在 ~5,000 行以内。
- **列名安全规避**：列 `colId` 统一使用索引编码 `c0`、`c1`…，规避 AG Grid 把含点号的 JSON 列名（如 `address.city`）错解为嵌套属性。
- **搜索与定位**：`Ctrl/Cmd+F` 调用 `search_sheet` 返回命中行坐标列表，跳转目标行时先通过 `ensureIndexVisible` 触发块加载，再以 `.ts-located-cell` 高亮描边。
- **区域框选与复制**：前端维护锚点与选区范围（`(r1, c1) ~ (r2, c2)`，支持跨可视块选区）；执行 `Ctrl/Cmd+C` 或计算状态栏汇总时，直接把选区范围传给后端 `copy_sheet_range`（不依赖 DOM 已渲染的虚拟行），既能准确复制 5 万行选区，又能即时算出精确汇总值。
- **列冻结**：使用 AG Grid 原生列 `pinned: 'left'` 属性实现冻结首列或冻结至当前列，状态按工作表临时记录。

### 4.3 安全表达式引擎、体检闭环与受控编辑覆写

1. **安全 AST 表达式编译器（`src-tauri/src/ops/expr.rs`）**：
   - **文法**：支持字面量（数值、单/双引号字符串、布尔）、列引用（`[列名]`，支持含中文/空格/特殊符号的任意列名）、一元/二元运算符（`+ - * / = != > >= < <=`）、括号优先级与白名单函数调用（`IF`、`AND`、`OR`、`NOT`、`COALESCE` / `IFBLANK`、`ROUND`、`ABS`、`FLOOR`、`CEIL`、`MIN`、`MAX`、`CONCAT`、`TRIM`、`UPPER`、`LOWER`、`LEFT`、`RIGHT`、`MID`、`LEN`、`REPLACE`、`CONTAINS`、`YEAR`、`MONTH`、`DAY`、`FORMAT_DATE`、`DATEDIFF`）；
   - **安全与口径保证**：绝不直接拼接原始字符串进 SQL，所有常量绑定为 SQL 参数，所有列名映射为已校验的物理列 `c_<i>` / `n_<i>` / `d_<i>`；算术子表达式封装表匠 Excel 语义规则（空串→0、仅空格→文本→`#VALUE!`、`TRUE/FALSE`→1/0、除零→`#DIV/0!`、溢出→`#NUM!`、已有错误码透传）。
2. **体检到清洗闭环**：
   - `HealthFinding` 包含可选字段 `suggestedStep?: RecipeStep`（对应 7 类可确定性修复项，含 `variantSpelling → unifyVariants`、`missing → fillMissing`）；
   - 点击「生成清洗步骤」将推荐步骤（其中 `variantSpelling` 与 `missing` 先在卡片内就地确认规范写法/填充策略）带入 `ProcessView` 并调用 `apply_step` 按正常步骤链执行，用户可预览变化、单步撤销或保存进 `RecipeV2`。
3. **受控编辑覆写层（与 Recipe 解耦）**：
   - 编辑写入 `e_<sheet_id>`（三态 `active` / `undone` / `discarded`）不改原表 `s_<sheet_id>`，并同步写入 `new_num` / `new_date` 索引使排序/筛选/透视实时反映新值；
   - 撤销/重做栈（`undo_cell_edit` / `redo_cell_edit`）仅作用于当前数据源表的编辑记录，与 `ProcessView` 的处理步骤撤销栈（`undo_step`）完全隔离；**受控编辑记录绝不混入跨月重放的 `RecipeV2` 文件**；
   - 将表导出或进入数据处理步骤链时，以「原始表 + `status = 'active'` 覆写层」作为逻辑输入源（磁盘原文件始终只读零修改）。

### 4.4 多值数据透视表、下钻与跨文件对比/关联

1. **多值透视配置模型与列名规则**：
   - 后端接收 `§2.2` 定义的 `PivotConfig`（1~3 级行维度 × 可选列交叉维度 × `metrics: PivotMetric[]` × 多选 `preFilters`），在 DuckDB 一次性算出主体格、行总计、列总计与右下总计（全部由原始明细独立聚合，绝不对小计二次求均值）；
   - **多值透视列名规范**：无列交叉维度时列名为 `{聚合名}:{字段名}`（如 `求和项:销售额`）；有列交叉且多指标时列名为 `{列取值} · {聚合名}:{字段名}`（单指标保持 `{列取值}` 与 Excel 一致）；百分比显示模式在末尾追加 `（占总计/行/列）`；
   - **源表绑定与调参边界**：保持 `pivotInputSheet = pivotSource ?? workingSheet` 机制；**仅当当前最后一步为 `pivot` 步骤时**，修改维度/指标再点击生成直接基于 `pivotSource` 重算并替换该透视步骤；若透视后已追加其他步骤，前端提示用户先撤销后续步骤再调整，避免静默覆盖中间步骤。
2. **下钻明细（Show Details）**：
   - 不在前端存百万行索引数组；每个透视格记录其确定性过滤谓词（`rowKeys + colKey + preFilters`），多值透视中同一单元格所在行列的源明细集合对全部度量项一致；
   - 双击时调用 `pivot_drill_detail` 由 DuckDB 按原表行序 `__row_id ASC` 生成只读明细临时视图（`detailSheetId`），弹窗内表格直接复用 `query_sheet_page` 虚拟分页；用户点击「另存为新工作表」调用 `save_detail_as_sheet`，关闭弹窗时调用 `close_temp_sheet` 释放临时视图。
3. **引擎级跨文件对比与 4 类 JOIN**：
   - 利用 DuckDB `FULL OUTER JOIN` 搭配统一键规范化表达式（裸数字键走 `n_<i>` 按值比对，带格式数字文本与普通文本按原文本及 `ignoreTrim`/`ignoreCase` 选项比对），单次扫描即可精准分流 `修改`、`新增`、`删除`、`重复键（旧表）`、`重复键（新表）`、`空键`，50 万行对比耗时降至亚秒级；
   - 横向关联支持全部 4 类标准连接（Inner / Left / Right / Full）及右表重复键的 `first_match`（VLOOKUP 首条匹配）与 `all_matches`（关系连接全展开）双模式。

### 4.5 工业级交互图表与多页矢量 PDF 报表引擎 `[待升级]`

#### 1. 交互图表（ECharts 5）
- **大表保护**：前端不直接拉取百万行点位；若 `rowCount > 2000`，默认提示并调用 `query_chart_series` 在 DuckDB 侧按 X 轴分组聚合（`SUM/AVG/COUNT`）或等距采样（上限 2,000 点）后返回给 ECharts 渲染。
- **双轴组合图与矢量导出**：支持为每个 Y 轴序列指定图形类型（柱/折线）与左右轴归属；开启 `dataZoom: [{ type: 'inside' }, { type: 'slider' }]`；PNG 导出沿用 `canvas` 2x 高清渲染，SVG 导出按需临时创建离屏 `renderer: 'svg'` 实例导出无损矢量字符串并立即 `dispose()`，杜绝内存泄漏。

#### 2. 多页矢量 PDF 报表引擎（彻底替换 `html2canvas`）

```mermaid
flowchart LR
    Spec["ReportDocumentSpec JSON\n(封面/多组KPI/多图表配置/表格列与行限/多段结论)"] --> Charts["ECharts 离屏导出\n矢量 SVG 字符串"]
    Spec --> Tables["DuckDB 拉取\nKPI统计与摘要表数据\n(按Excel显示格式)"]
    Charts --> Builder["Rust 矢量报表编译器\n(嵌入式 Typst 内核)"]
    Tables --> Builder
    Fonts["内置 SIL OFL-1.1 中文字体\n+ 系统字体回退"] --> Builder
    Builder --> PDF["多页原生矢量 PDF\n(文字可选中/表格跨页重复表头/图表无损缩放)"]
    PDF --> Save["get_unique_filepath 防覆盖落盘"]
```

- **模块化文档模型 `ReportDocumentSpec`**：由有序 `blocks: ReportBlock[]` 组成（`header`、`kpiRow`、`chart`、`summaryTable`、`markdownNotes`、`pageBreak`），支持拖拽排序、增删与预览。
- **`markdownNotes` 安全受限子集**：仅支持一级至三级标题（`#`–`###`）、加粗/斜体、无序/有序列表与段落换行；编译器在转换为 Typst 源码前对输入做严格转义并**剥离所有原始 HTML 标签与脚本**，避免排版注入。
- **为什么用 Rust 嵌入式 Typst 内核编译 PDF（见 ADR-05）**：
  - 零外部进程（不依赖系统安装 Chrome/LibreOffice/LaTeX）；
  - 随应用打包一款 SIL OFL-1.1 许可开源中文字体（如 Noto Sans CJK SC 子集）并支持系统字体回退，100% 离线保证跨平台一致字形；
  - 原生 A4 排版与智能分页（自动规避孤行/寡行、避免图表被腰斩、`table.header(repeat: true)` 跨页自动重复表头）；
  - 直接将 ECharts 导出的矢量 SVG 内嵌进 PDF，文字与图表 100% 矢量清晰且文字可选中搜索；
  - 编译 10 页含图表与长表的报告耗时 < 300 ms，完成后删除旧依赖 `html2canvas` 与 `jspdf`。

---

## 5. 前端状态治理与视觉验收体系

### 5.1 分层状态管理（React 19 Rules）

- **Zustand 全局 Store（`useDataStore.ts`）**：仅保存全局共享的 `datasets: DatasetMeta[]`、`activeDatasetIndex`、`activeSheetIndex`、`recentHistory`、`theme`、`systemDark`、`tableZoom`、`valueMode`、`toasts`、`isInitialized`。
- **局部组件 State**：表单草稿、筛选条件草稿、弹窗开关、搜索框输入、当前选区坐标一律下沉至对应视图/组件的 `useState` / `useReducer`。
- **派生数据与副作用边界**：一切可由现有状态推导的数据（如当前工作表、差异统计、字段冲突校验）在 Render 中即时推导；`useEffect` 仅用于外部系统同步（ECharts 挂载/销毁、键盘监听、Tauri 原生拖放订阅、AG Grid API 联动），100% 配备清理函数。
- **零 `any` 静态类型守则**：严格禁用 `any`；未知输入一律声明为 `unknown` 并通过显式 Type Guard 收窄；公共服务与 Hook 显式标注返回类型。

### 5.2 暗黑模式 Tokens 与 AG Grid 深度穿透 `[已达成]`

- 全局以 `html.dark` 驱动，色阶固定：主背景 `#0b0f19`、容器 `#0e1524` / `#111827`、表头 `#162032`、边框 `#1e293b` / `#334155`、主文字 `#f1f5f9`、次文字 `#94a3b8`。
- `src/index.css` 穿透覆盖全部 AG Grid v33 `--ag-*` 变量与原生 `<select>/<option>/<input>` 的 `color-scheme`，保证 100% 无局部白块；表头列宽拖拽热区完全内置于表头单元格内（`10px`，`ew-resize`），避免越界误触发列拖拽；筛选图标使用独立 SVG `mask-image`，输入框左侧留白 `26px` 防与放大镜图标重叠。

### 5.3 工业级桌面端视觉自动化验收流水线 `[已达成]`

吸收原前端视觉验收规范，固化为每次涉及 UI/布局/图表改动的强制前置门禁：

- **运行方式**：先执行 `cd tablesmith && npx tauri build --no-bundle` 编译 release 可执行文件，再运行写入系统 PATH 的全局命令 `tablesmith-verify`（源码 [`tools/verify-ui.cjs`](../../tools/verify-ui.cjs)，底层复用 [`tools/lib/desktop-app.cjs`](../../tools/lib/desktop-app.cjs)）。
- **隔离机制**：脚本自动为 `tablesmith.exe` 分配临时 WebView2 配置目录与随机 CDP 调试端口，通过原生拖放事件载入脱敏样例，测试结束强保证关闭进程并清理临时目录，不污染用户真实工作区。
- **五大 P0 必查截屏场景**（须由开发者/AI 亲自像素级自检）：
  1. `01_datasource_grid_dark.png`（`/` 暗黑模式）：AG Grid 纯黑背景、垂直网格线、斑马纹、底部状态栏；
  2. `02_chart_view_dark.png`（`/chart` 暗黑模式）：多序列对比柱状图 + 3px 高反差光晕数值标签；
  3. `03_pivot_view_dark.png`（`/process` 暗黑模式）：四象限透视配置、源表字段保持、结果表格与无遮挡状态栏；
  4. `04_report_view_dark.png`（`/report` 暗黑模式）：暗黑操作台 + 标准 A4 纸张预览层次、KPI 与图表；
  5. `05_chart_view_light.png`（`/chart` 浅色复测）：浅色灰底白卡对比度与侧边栏分段控制器回归。

---

## 6. 安全边界、异常处理、并发取消与路径治理

1. **Tauri 2 Capabilities 最小权限**：`src-tauri/capabilities/default.json` 仅授予主窗口 `core:default`、`dialog:default`、`shell:default`（该默认权限集合**不包含** `shell:allow-execute` 任意命令执行权限）及受限目录的 `fs:default`；「在文件夹中显示」由受信任的 Rust 命令 `show_in_folder` 校验路径存在后调用系统文件管理器，绝不开放 `fs:allow-all` 或前端 Shell 命令执行。
2. **跨平台路径安全**：所有导出路径拼接统一在 Rust 侧使用 `std::path::PathBuf::join`（或前端调 `@tauri-apps/api/path` 的 `join`），彻底消除 Windows 硬编码 `\` 在 macOS 上拼接错误的问题；文件名经 `sanitizeExportFileName` 过滤 `[\\/:*?"<>|]` 与控制字符，并剥离重复后缀。
3. **长耗时任务隔离取消机制**：Rust 维护全局 `TaskRegistry: Mutex<HashMap<String, TaskHandle>>`（每个 `TaskHandle` 持有独立的 `CancellationToken` 与该查询所属 DuckDB 读连接的 `Arc<InterruptHandle>`）；前端发起耗时操作附带唯一 `taskId`，组件卸载或用户点击「取消」时调用 `cancel_task(taskId)`，仅精准触发该任务的取消令牌与对应连接中断，绝不干扰并行执行的其他视图请求，任务结束经 RAII guard 自动清理。
4. **结构化错误处理**：自定义 `AppError` 枚举（映射 `§2.2` 中的 `AppErrorPayload`，包含 `INVALID_INPUT`、`FILE_TOO_LARGE`、`ENCRYPTED_FILE`、`MALICIOUS_CONTENT`、`EXPRESSION_ERROR`、`MISSING_COLUMN`、`CANCELLED`、`IO_ERROR`、`DB_ERROR`），序列化为稳定错误码、中文可操作指引与结构化 `detail`，禁止空 `try-catch` 吞错。
5. **敏感信息防护**：提交前使用本机持久化 Gitleaks（`gitleaks git --staged --redact=100`）扫描，禁止任何凭据或未脱敏业务文件入库。

---

## 7. 关键架构决策记录（ADR）

| 编号 | 决策主题 | 最终选择 | 备选方案与取舍理由 | 已知代价与重新评估条件 |
| :--- | :--- | :--- | :--- | :--- |
| **ADR-01** | 运行形态 | **只做 Tauri 2.0 桌面端**，彻底删除浏览器降级分支 | 保留 Web + Desktop 双轨会滋生大量环境嗅探与双套文件 I/O 代码，大幅增加维护成本与测试漂移 | 无法通过浏览器 URL 直接访问；除非未来立项 SaaS 云版，否则不重新评估 |
| **ADR-02** | 百万行本地引擎 | **Rust 嵌入式 DuckDB + 三通道保真表** | Polars 对随机单行覆写与持久化工作区支持弱；SQLite 在百万行宽表列式透视聚合下显著慢于 DuckDB | 二进制安装包体积增加约 15~25 MB、Rust 首次编译变慢；若后续包体积受极端限制再评估精简编译特性 |
| **ADR-03** | 虚拟表格方案 | **AG Grid 33 Community `infinite` 块级分页** | AG Grid Enterprise Server-Side Row Model 需商业授权费用；自研虚拟表格开发与筛选/列宽交互成本过高 | `infinite` 模式不支持分组树状行展开，需在透视层级展平时采用后端预展平结果表 |
| **ADR-04** | Excel 公式双读取路径 | **xlsx 由 Rust `calamine` 读取；xls / xlsb 由前端 SheetJS 读取** | `calamine` 对 xls/xlsb 的共享公式、新函数前缀（`_xlfn.`）与工作表名解码存在缺陷，而 xlsx 上与 SheetJS 实测 3,329 个公式 100% 一致 | 需保留 `needsFormulaBytes` + `append_sheet_formulas` 补写路径；当上游 `calamine` 修复二进制公式解码后可统一收口至 Rust |
| **ADR-05** | 多页矢量 PDF 引擎 | **Rust 嵌入式 Typst 矢量排版内核 + 内嵌 ECharts SVG** | `html2canvas + jsPDF` 是位图截图（文字不可选中、分页硬截断）；调用系统 Chrome/WebView2 Print-to-PDF 跨平台页眉页脚行为不一致 | 需维护报表块 → Typst 模板生成代码并随应用打包 SIL OFL-1.1 开源中文字体（附系统字体回退）；若需复杂所见即所得自由拖拽画板再评估补充 |
| **ADR-06** | 文本保真解析策略 | **手写 JSON 保真解析 + YAML Failsafe + XML/HTML 保真解析（原型位于 TS，Slice 1 迁入 Rust 流式入库并删旧副本）** | `JSON.parse` 不可逆丢失 > $2^{53}$ 整数与 `1.50` 尾随零；YAML 默认 Schema 会误改邮编/十六进制/日期；标准 HTML 表格转数字会破坏前导零 | 需自行维护约 170 行 JSON 解析器及 512 层深度、YAML 别名预算与 XML 内部 DTD 预算防护，由 46 项语料单测锁死正确性 |
| **ADR-07** | 表达式计算列实现 | **白名单 AST 解析 → 编译为参数化 DuckDB SQL** | JS `eval` 有严重安全注入风险且无法下推到百万行引擎；直拼 SQL 存在 SQL 注入漏洞 | 新增函数需在 AST 白名单显式注册，换取绝对安全与可静态预览报错 |
| **ADR-08** | 零成本跨平台分发 | **Windows NSIS/便携版 + macOS 免费 Ad-hoc 签名通用 `.dmg`** | 购买 Apple Developer 账号需每年 \$99 且依赖私钥 CI 托管 | macOS 首次启动需按指南右键打开或 `xattr -cr` 绕过 Gatekeeper；若后续面向大众商业公开发售再接入 Apple 公证 |

---

## 8. 质量保障、测试金字塔与发布设计

### 8.1 四层自动化验证体系

1. **底层单元测试（Vitest + Rust `cargo test --lib`）**：
   - 前端单元测试覆盖导入规整、原始值红线、Excel 显示格式、公式提取、11 类体检、去重/筛选/计算列/透视/下钻/对比/关联/Recipe、5 格式往返 + SQL 导出与人体工学（当前 16 文件 341 项）；
   - Rust 单测覆盖单元格与格式解析、公式提取、编码识别、DuckDB 三通道写入与查询、AST 表达式引擎与矢量 PDF 产出校验。
2. **真实桌面 Excel COM 基准与变异测试**：
   - 通过本机 `pwsh` 7 脚本驱动真实 Excel（手动计算模式导出 `Value2`、`Range.Text`、公式列表、去重/筛选/透视/ShowDetail 参考集）作为独立真值基准；
   - 运行 `scripts/check-raw-value-guard.py` 变异测试，证明任意四舍五入、去前导零、替显示值或日期偏移篡改必被测试捕获。
3. **真实桌面端 WebView2 CDP 端到端测试（`tools/verify-*-e2e.cjs`）**：
   - 直接驱动编译后的 `tablesmith.exe`，当前已覆盖 `import`、`corpus`、`display`、`health`、`steps`、`compare`、`formulas`、`pivot-drill`、`ergonomics` 9 大套件，V1.0 随各纵切片补齐百万行/搜索复制、表达式、受控编辑与矢量 PDF 套件。
4. **P0 视觉回归与安全门禁**：
   - `tablesmith-verify`（`verify-ui.cjs`）5 大 P0 场景像素级截图自检 + `gitleaks` 密钥扫描 + 残留进程清零核查。

### 8.2 CI/CD 跨平台发布与回滚/前滚策略

- **日常 CI（`.github/workflows/ci.yml`，`[V1.0 新增]`）**：`push` / `pull_request` 到 `main` 时自动运行 `npm test`、`npm run build`、`cargo test --lib` 与 `cargo clippy -- -D warnings`。
- **多平台发布流水线（`.github/workflows/release.yml`，`[待升级]`）**：
  - 推送版本标签 `v*`（如 `v1.0.0`）触发矩阵构建：
    - `windows-latest`：构建 NSIS `.exe` 安装包、MSI 与绿色便携版；
    - `macos-latest`：构建 `universal-apple-darwin` 通用架构 `.dmg`（同时覆盖 Apple Silicon 与 Intel Mac），并在 Release Notes 中附带 SHA256 校验值及首次打开说明；
  - `workflow_dispatch` 手动触发时需显式输入版本号参数，避免误以 `main` 作为 tag 名称。
- **发布验证与前滚策略**：
  - 每次发版前必须同步核对 `tablesmith/package.json`、`tablesmith/src-tauri/tauri.conf.json` 与 `tablesmith/src-tauri/Cargo.toml` 三处版本号一致；
  - 若线上安装包发现阻断问题，实行快速前滚修复发布新补丁版本（如 `v1.0.1`），并保留上一稳定 Release 供用户临时回退安装；本地工作区 DuckDB Schema 升级采用向前版本号迁移并在迁移前自动备份 `workspace.duckdb.bak`。

---

## 9. 读者检验记录

- **检验范围与隔离方式**：由不接触源码、测试、Git 历史与前置讨论的独立隔离代理（产品验收读者、研发架构读者、终验复测读者）仅基于 [`SRS.md`](SRS.md) 与 [`SDD.md`](SDD.md) 开展三轮冷读验证。
- **已闭环修订的关键问题**：
  - 补全 `§2.2` 全部跨端强类型契约（`RawWorkbook`/`GridCell`、`ImportOutcomePayload`、`PageRow`、`SortSpec`、`ColumnFilterSpec`、`CellEditRecord`/`CellEditActionResult`、`AppErrorPayload`、`HealthReport`/`HealthFinding`、`PivotConfig`/`PivotMetric`、`RecipeV2`/`RecipeStep` 含 `unifyVariants`、`StepSummary`、`CompareConfig`/`JoinConfig`/`UnionConfig`/`DiffOrJoinSummary`、`ChartQueryConfig`/`ChartSeriesPayload`、`ExportOptions`、`ReportDocumentSpec`/`ReportBlock`）并与真实 `src/services/import/types.ts` 对齐；
  - 补齐 `§3.2` 关键 IPC：`append_sheet_formulas`（`needsFormulaBytes` 回写）、`import_raw_workbook` 分片参数、`undo_step`/`reset_steps`/`commit_steps_to_sheet`、`save_detail_as_sheet`/`close_temp_sheet` 及 `query_sheet_page.taskId`；
  - 修复 `SHEET_STEPS` 复合主键 `(sheet_id, step_index)`；将 `SHEET_CELL_EDITS` 升级为 `active`/`undone`/`discarded` 三态并明确 `undo_cell_edit`/`redo_cell_edit` 栈序及 `editCount`（唯一活跃单元格数）口径；
  - 明确列画像（200 样本 `>=0.8`/`>=0.7`）与 `exactNumber` 裸数字判定、DuckDB 写串行+独立读连接 `InterruptHandle` 取消隔离、原型 TS 解析器在 Slice 1 迁入 Rust 并删旧副本的演进路径、以及 `markdownNotes` 安全受限子集。
- **终验结论**：**PASS**（第三轮隔离复测 6 大工程闭环全部通过，无 P0/P1 阻断问题，可直接作为纵切片实施蓝图）。
- **需在后续实施切片中通过运行时验证的事项**：DuckDB 100 万行实测内存与查询吞吐、嵌入式 Typst CJK 字体子集包体与跨页渲染回归、macOS 真机 `.dmg` 构建与运行验证。
