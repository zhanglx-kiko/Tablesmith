# 表匠（Tablesmith）软件设计说明书（SDD）

| 文档属性 | 说明 |
| :--- | :--- |
| 产品名称 | 表匠（Tablesmith） |
| 规格版本 | **V1.0 正式产品全量架构与工程设计基线**（Single Source of Truth） |
| 核心技术栈 | Tauri 2.0（Rust 2021）+ 嵌入式 DuckDB + 嵌入式 Typst 矢量排版内核 + React 19 + TypeScript 5（Strict）+ Zustand 5 + AG Grid 33 Community + Apache ECharts 5 + Tailwind CSS 3 |
| 适用对象 | 前端/Rust 研发工程师、系统架构师、安全审计人员、测试自动化工程师、AI 实施代理 |
| 配套文档 | 产品需求、业务口径、性能与安全指标见 [`SRS.md`](SRS.md)；运行构建指南见 [`../README.md`](../README.md) |

---

## 1. 总体架构、目录结构与分层边界

### 1.1 四层单向依赖总体架构

表匠采用 **“薄 UI 表现层 + Rust 本地分析引擎核心层”** 桌面架构：WebView 前端仅负责视图渲染、交互反馈、可视块展示与轻量 UI 状态；所有磁盘安全校验、百万行存储索引、查询排序筛选、数据体检、安全表达式编译求值、多值透视下钻、百万行对比关联、多格式流式导出与多页矢量 PDF 编译均在受信任的 Rust 内核中执行。

```mermaid
flowchart TD
    subgraph L1["表现层 — React 19 + Tailwind CSS (WebView 非受信环境)"]
        Shell["App / Sidebar / GlobalToast / ExportModal"]
        V1["DataSourceView (AG Grid 无限虚拟分页 + 搜索 + 选区复制 + 体检 + 受控纠错)"]
        V2["ConvertView (5格式双向互转 + SQL单向导出 + 多Sheet打包)"]
        V3["ChartView (ECharts 5 6类交互图 + 双轴组合 + SVG/PNG)"]
        V4["ProcessView (清洗 + AST表达式 + 多值透视下钻 + 对比/JOIN + Recipe)"]
        V5["ReportView (6类模块化A4画布 + 多页矢量PDF + 原生打印)"]
    end

    subgraph L2["前端状态与适配层 — Zustand + Typed IPC"]
        Store["useDataStore (仅存轻量元数据 / 激活索引 / 主题 / 缩放 / Toast)"]
        IpcClient["Typed IPC Client (强类型 invoke + taskId 取消协议 + AppError 解包)"]
        Fallback["SheetJS Worker 读取器 (仅用于 ods、异常二进制 xlsb 及 xls/xlsb 公式补充)"]
    end

    subgraph L3["受信任核心引擎层 — Rust (src-tauri/src/)"]
        Cmd["commands/ (IPC 路由 / 参数与路径校验 / TaskRegistry 中断控制)"]
        Ingest["import/ (calamine / xlsx格式与公式 / 编码识别 / 保真文本解析 / 规整器)"]
        Engine["engine/ (DuckDB 写串行+读并发连接池 / 三通道保真表 / 参数化查询)"]
        Ops["ops/ (11类体检 / AST表达式编译器 / 清洗 / 多值透视下钻 / 对比与4类JOIN)"]
        Export["export/ (XLSX多表/CSV/JSON/XML/YAML/SQL流式写出 + 嵌入式Typst矢量PDF)"]
    end

    subgraph L4["本地操作系统与持久化层"]
        DiskDB["$APPDATA/com.zhanglx.tablesmith/ (workspace.duckdb + tmp/溢写目录)"]
        OSFS["受限作用域本地文件系统 (只读源文件路径 + 用户确认导出目录)"]
    end

    L1 --> Store
    L1 --> IpcClient
    L2 --> Fallback
    IpcClient <-->|"Tauri 2 IPC (camelCase JSON / Binary Response)"| Cmd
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

### 1.2 源码目录与职责边界

```text
tablesmith/
├── docs/
│   ├── SRS.md                       # V1.0 全量产品需求规格说明书
│   └── SDD.md                       # V1.0 全量软件设计说明书
├── src/                             # 前端表现层与适配层（TypeScript Strict，零 any）
│   ├── components/                  # 通用与领域 UI 组件（DataTable、ChartPanel、Sidebar 等）
│   ├── hooks/                       # 跨视图业务 Hook（useFileImport、useTaskCancel、useShortcuts）
│   ├── ipc/                         # 强类型 Tauri invoke 封装、错误解包与任务取消协议
│   ├── services/
│   │   ├── import/                  # RawWorkbook 契约与 SheetJS 兜底 Worker（ods / 公式补读）
│   │   ├── chartService.ts          # ECharts Option 构建、调色板、WCAG 光晕标签与 SVG/PNG 导出
│   │   └── reportCanvasService.ts   # 报表块画布编排、Markdown 预览与 ReportDocumentSpec 序列化
│   ├── store/
│   │   └── useDataStore.ts          # Zustand 全局元数据、主题、缩放、值模式与 Toast 状态
│   ├── types/                       # 与 Rust serde 一一对应的强类型跨端契约
│   └── views/                       # 5 大页面路由视图（DataSource / Convert / Chart / Process / Report）
└── src-tauri/                       # 受信任 Rust 后端核心
    ├── capabilities/default.json    # Tauri 2 最小权限声明
    ├── resources/fonts/             # 内置 SIL OFL-1.1 开源中文字体子集
    └── src/
        ├── main.rs / lib.rs         # 应用入口、DuckDB 初始化、状态注入与命令注册
        ├── error.rs                 # 统一 AppError 枚举与结构化 JSON 序列化
        ├── tasks.rs                 # TaskRegistry、CancellationToken 与 InterruptHandle 生命周期管理
        ├── security.rs              # 路径规范化、扩展名白名单、文件名清洗、防覆盖递增
        ├── commands/                # 按域拆分的 Tauri IPC 入口与入参校验
        ├── import/                  # 15格式保真读取器（Excel/CSV/TSV/JSON/YAML/XML/XSD 及伪HTML .xls）与规整器
        ├── engine/                  # DuckDB 连接治理、DDL 迁移、三通道表写入、参数化分页/搜索/复制
        ├── ops/                     # 体检、AST 表达式编译器、清洗算子、多值透视下钻、对比/JOIN/Union
        └── export/                  # 6 种格式流式写出器与嵌入式 Typst 多页矢量 PDF 编译器
```

### 1.3 分层依赖铁律

1. **严格单向依赖**：`Views/Components → Hooks/Store → ipc/ → Rust commands/ → engine/ops/export`。禁止 Rust 引擎层感知前端路由或组件状态；禁止前端直接拼装 SQL 或拼接原始磁盘路径分隔符。
2. **信任边界隔离**：所有来自 WebView 的输入在进入 `commands/` 时视为非受信数据，必须经过类型校验、范围校验、白名单校验与路径规范化后才能传入 `engine/`、`ops/` 或 `export/`。
3. **跨端契约强同步**：所有 Rust 跨端结构体标注 `#[serde(rename_all = "camelCase")]` 并与 `src/types/` 接口字段名、可空性、枚举值 100% 一致；任何字段增删须在同一提交中两端同步更新并补齐单测。

---

## 2. 存储引擎与核心数据模型设计

### 2.1 DuckDB 三通道保真存储架构

为同时达成 **NFR-01（50 万~100 万+行流畅分析）** 与 **RL-01（原始值绝对保真）**，禁止将原始文件交由数据库默认类型推断自动导入（否则会剥离前导零、截断超长整数、改变科学计数法精度或破坏 Excel 空格与日期语义）。

表匠采用 **「表匠受控保真解析 + DuckDB 三通道物理存储」** 架构：

```mermaid
erDiagram
    WORKSPACE_META ||--o{ DATASETS : manages
    DATASETS ||--o{ SHEETS : contains
    SHEETS ||--|| SHEET_RAW_TABLE : "通道1: 原始精确文本+伴生索引"
    SHEETS ||--o{ SHEET_CELL_META : "通道2: 稀疏格式与公式表"
    SHEETS ||--o{ SHEET_CELL_EDITS : "通道3: 受控编辑三态覆写日志"
    SHEETS ||--o{ SHEET_STEPS : "处理步骤快照链"
    SHEETS ||--o{ TEMP_VIEWS : "下钻/对比/关联临时视图"

    WORKSPACE_META {
        int schema_version PK
        int active_dataset_index
        int active_sheet_index
        string last_export_dir "受信任的最近授权导出目录"
        json authorized_export_dirs "原生对话框授权目录白名单"
        bigint updated_at
    }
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
        double n_0 "伴生数值索引(按需生成)"
        bigint d_0 "伴生日期毫秒(按需生成)"
    }
    SHEET_CELL_META {
        bigint row_id PK
        int col_idx PK
        varchar display_text "显示与原值不同时存"
        varchar formula_text "不含前导="
    }
    SHEET_CELL_EDITS {
        bigint edit_id PK
        bigint row_id
        int col_idx
        varchar old_value
        varchar new_value
        double new_num "新值数值索引(可空)"
        bigint new_date "新值日期毫秒(可空)"
        bigint edited_at
        varchar status "active | undone | discarded"
    }
    SHEET_STEPS {
        string sheet_id PK, FK
        int step_index PK
        string op_type
        json step_payload
        string snapshot_table
        json headers
        json column_profiles
        bool has_display
        bool has_formulas
        bigint rows_before
        bigint rows_after
    }
    TEMP_VIEWS {
        string temp_sheet_id PK
        string parent_sheet_id FK
        string kind "drill | compare | join | union"
        string physical_table
        json headers
        json column_profiles
        bigint row_count
        bool has_display
        bool has_formulas
        bigint created_at
    }
```

### 2.2 DuckDB 物理表 DDL 与索引规范

所有物理表名中的 `<id>` 均由 Rust 内部生成 16 字节随机十六进制标识符（`[0-9a-f]{32}`），绝不直接嵌入用户文件名或工作表名，彻底杜绝表名注入与非法字符问题。

```sql
-- 1. 工作区元数据（单行配置，包含受信任的已授权导出目录白名单）
CREATE TABLE IF NOT EXISTS workspace_meta (
    schema_version         INTEGER PRIMARY KEY,
    active_dataset_index   INTEGER NOT NULL DEFAULT 0,
    active_sheet_index     INTEGER NOT NULL DEFAULT 0,
    last_export_dir        VARCHAR,
    authorized_export_dirs JSON    NOT NULL DEFAULT '[]',
    updated_at             BIGINT  NOT NULL
);

-- 2. 数据源登记表
CREATE TABLE IF NOT EXISTS datasets (
    dataset_id       VARCHAR PRIMARY KEY,
    file_name        VARCHAR NOT NULL,
    file_type        VARCHAR NOT NULL,
    source_path_hash VARCHAR NOT NULL, -- SHA-256 摘要，不存敏感路径明文
    import_notes     JSON    NOT NULL DEFAULT '[]',
    created_at       BIGINT  NOT NULL
);

-- 3. 工作表元数据表
CREATE TABLE IF NOT EXISTS sheets (
    sheet_id        VARCHAR PRIMARY KEY,
    dataset_id      VARCHAR NOT NULL REFERENCES datasets(dataset_id),
    name            VARCHAR NOT NULL,
    ordinal         INTEGER NOT NULL,
    headers         JSON    NOT NULL, -- string[]
    column_profiles JSON    NOT NULL, -- Array<'text' | 'number' | 'date'>
    row_count       BIGINT  NOT NULL,
    has_display     BOOLEAN NOT NULL DEFAULT FALSE,
    has_formulas    BOOLEAN NOT NULL DEFAULT FALSE
);

-- 4. 通道 1：工作表原始主表（按 sheet 动态创建）
CREATE TABLE s_<sheet_id> (
    __row_id BIGINT PRIMARY KEY,       -- 0-based 严格保持源文件行序
    c_0      VARCHAR NOT NULL,         -- 精确原始文本（空值存 ''）
    n_0      DOUBLE,                   -- 仅当列满足伴生数值索引阈值时创建
    d_0      BIGINT                    -- 仅当列满足伴生日期索引阈值时创建（UTC 毫秒）
    -- 其余列按 c_<i> / n_<i> / d_<i> 动态生成
);

-- 5. 通道 2：稀疏格式与公式伴生表（仅当 has_display OR has_formulas 为 true 时创建）
CREATE TABLE m_<sheet_id> (
    row_id       BIGINT  NOT NULL,
    col_idx      INTEGER NOT NULL,
    display_text VARCHAR,
    formula_text VARCHAR,
    PRIMARY KEY (row_id, col_idx)
);

-- 6. 通道 3：受控编辑三态覆写日志表（首次编辑时懒创建）
CREATE TABLE e_<sheet_id> (
    edit_id    BIGINT  PRIMARY KEY,
    row_id     BIGINT  NOT NULL,
    col_idx    INTEGER NOT NULL,
    old_value  VARCHAR NOT NULL,
    new_value  VARCHAR NOT NULL,
    new_num    DOUBLE,
    new_date   BIGINT,
    edited_at  BIGINT  NOT NULL,
    status     VARCHAR NOT NULL CHECK (status IN ('active', 'undone', 'discarded'))
);
CREATE INDEX idx_e_<sheet_id>_cell ON e_<sheet_id> (row_id, col_idx, edit_id DESC);
CREATE INDEX idx_e_<sheet_id>_status ON e_<sheet_id> (status, edit_id DESC);

-- 7. 处理步骤快照链（保存每步后的完整列元信息以便 undo_step 精确还原）
CREATE TABLE IF NOT EXISTS sheet_steps (
    sheet_id        VARCHAR NOT NULL REFERENCES sheets(sheet_id),
    step_index      INTEGER NOT NULL,
    op_type         VARCHAR NOT NULL,
    step_payload    JSON    NOT NULL,
    snapshot_table  VARCHAR NOT NULL,
    headers         JSON    NOT NULL,
    column_profiles JSON    NOT NULL,
    has_display     BOOLEAN NOT NULL DEFAULT FALSE,
    has_formulas    BOOLEAN NOT NULL DEFAULT FALSE,
    rows_before     BIGINT  NOT NULL,
    rows_after      BIGINT  NOT NULL,
    PRIMARY KEY (sheet_id, step_index)
);

-- 8. 临时视图注册表（下钻明细、对比、JOIN/Union 结果，自带列元信息供虚拟分页直接渲染）
CREATE TABLE IF NOT EXISTS temp_views (
    temp_sheet_id   VARCHAR PRIMARY KEY,
    parent_sheet_id VARCHAR,
    kind            VARCHAR NOT NULL CHECK (kind IN ('drill', 'compare', 'join', 'union')),
    physical_table  VARCHAR NOT NULL,
    headers         JSON    NOT NULL,
    column_profiles JSON    NOT NULL,
    row_count       BIGINT  NOT NULL,
    has_display     BOOLEAN NOT NULL DEFAULT FALSE,
    has_formulas    BOOLEAN NOT NULL DEFAULT FALSE,
    created_at      BIGINT  NOT NULL
);
```

### 2.3 三通道运行规则、列画像阈值与受控编辑状态机

1. **列画像与伴生索引阈值**：
   - 导入完成入库前，采样每列前 `200` 个非空单元格：
     - 满足财务数值解析器 `parseNumericCell` 占比 `>= 0.8` 判为 `'number'`；
     - 否则满足日期解析器 `parseDateCell` 占比 `>= 0.8` 判为 `'date'`；
     - 其余判为 `'text'`。
   - **伴生索引列按需生成**：凡非空样本中 `parseNumericCell` 可解析占比 `>= 0.7` 即创建 `n_<i> DOUBLE`（确保含少量脏文本的数值列同样享有向量化排序、筛选与聚合性能）；日期占比 `>= 0.7` 即创建 `d_<i> BIGINT`（UTC 毫秒）。
   - **裸数字与带格式数字文本精确区分**：去重（`FR-05`）与对比（`FR-08`）遵循桌面 Excel 口径区分裸数字与带格式数字文本（`1000` ≠ `1,000`，`0.1` ≠ `10%`）。仅当原始文本 `c_<i>` 匹配裸数字正则 `exactNumber`（可选正负号、整数/小数/科学计数，不含千分位/货币符/百分号/括号）时按 `n_<i>` 按值比对，否则按 `c_<i>` 原始文本比对。

2. **受控编辑三态流转状态机（`e_<sheet_id>`）**：

```mermaid
stateDiagram-v2
    [*] --> active : apply_cell_edit\n(先把同表全部 undone 置 discarded)
    active --> undone : undo_cell_edit\n(取 active 中最大 edit_id)
    undone --> active : redo_cell_edit\n(取 undone 中最小 edit_id)
    undone --> discarded : 发生新的 apply_cell_edit\n(截断重做分支)
    active --> discarded : restore_cell_original / clear_all_cell_edits
    undone --> discarded : restore_cell_original / clear_all_cell_edits
    discarded --> [*] : 永久失效不可重做
```

   - **有效值叠加口径**：所有查询、排序、筛选、聚合、导出与数据处理读取工作表时，对每个单元格取最新一条 `status = 'active'` 覆写，通过 `COALESCE(e.new_value, s.c_i)`、`COALESCE(e.new_num, s.n_i)`、`COALESCE(e.new_date, s.d_i)` 动态叠加生效；
   - **唯一单元格计数**：`SheetMeta.editCount = COUNT(DISTINCT (row_id, col_idx)) WHERE status = 'active'`，与审计抽屉 `list_cell_edits` 条目一一对应；
   - **格式与公式角标联动**：存在 `active` 覆写的单元格在视图查询中屏蔽 `m_<sheet_id>` 的 `display_text` 与 `formula_text`（前端隐藏绿色公式角标并显示浅琥珀色修改角标）；一旦该格无任何 `active` 覆写（经撤销、单格还原或整表清空），原始 `m_` 表的显示文本、公式文本与绿色公式角标自动恢复。

3. **DuckDB 运行时参数与存储空间模型**：
   - 启动配置：`memory_limit = min(40% 物理内存, 4GB)`、`temp_directory = $APPDATA/com.zhanglx.tablesmith/tmp`、`threads = max(2, min(CPU逻辑核数, 8))`、`preserve_insertion_order = true`；
   - **百万行存储估算**：100 万行 × 15 列典型 CSV（约 150 MB 原始文本）经 DuckDB 字典/位压缩列式编码存储后，主表 `s_` + 伴生索引列磁盘占用约 `80 ~ 130 MB`（无格式 CSV 不建 `m_` 表）；
   - **空间回收与损坏自愈**：删除数据源、关闭临时视图或重置步骤时立即 `DROP TABLE` 并按阈值触发 `CHECKPOINT`；工作区总大小超过 `2 GB` 时 `workspace_init` 与导入响应回传 `workspaceBytes` 供前端温和提醒；启动打开数据库若检测到磁盘损坏，自动归档为 `workspace.duckdb.corrupt.<ts>` 并重建干净数据库同时提示用户。

### 2.4 跨端强类型契约定义（TypeScript ↔ Rust `serde`）

```typescript
// ---------- 1. 导入中间网格契约 ----------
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
  cellFormats: number[][];                   // 与 cells 同维，指向 formats 下标，-1 为常规
  formulas: Array<[number, number, string]>; // [row, col, formula] 不含前导 =
}

export interface RawWorkbook {
  sheets: RawSheet[];
  notices: string[];
  date1904: boolean;
  formulasPending?: boolean;                 // xls/xlsb 需经 SheetJS 补读稀疏公式
  recalcOnOpen?: boolean;                    // <calcPr fullCalcOnLoad="1"> 提示
}

// ---------- 2. 工作区、分页、搜索与错误契约 ----------
export type ValueMode = 'excel' | 'raw';

export interface SheetMeta {
  sheetId: string;
  name: string;
  headers: string[];
  rowCount: number;
  columnProfiles: Array<'text' | 'number' | 'date'>;
  hasDisplay: boolean;
  hasFormulas: boolean;
  editCount: number;                         // 当前存在 active 覆写的唯一单元格数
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
  lastExportDir?: string;
  workspaceBytes: number;
}

export type ImportOutcomePayload =
  | { kind: 'imported'; dataset: DatasetMeta; workspaceBytes: number }
  | { kind: 'needsFallback'; fileName: string; fileType: string; reason: string }
  | { kind: 'needsFormulaBytes'; dataset: DatasetMeta; workspaceBytes: number };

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
  value?: string;                            // 区间筛选由同列两条 AND 条件表达
}

export interface PageRow {
  rowId: number;
  cells: string[];                           // 叠加 active 覆写后的当前原始文本
  display?: Record<number, string>;          // 稀疏：Excel 显示文本（被编辑格不返回）
  formulas?: Record<number, string>;         // 稀疏：不含前导 = 的公式文本（被编辑格不返回）
  edited?: Record<number, string>;           // 稀疏：colIdx -> 最初原始值 originalValue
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
  originalValue: string;                     // 主表 s_ 中的最初原值
  currentValue: string;                      // 当前最新 active 覆写值
  lastEditId: number;
  editedAt: number;
}

export type AppErrorCode =
  | 'INVALID_INPUT' | 'FILE_TOO_LARGE' | 'ENCRYPTED_FILE'
  | 'MALICIOUS_CONTENT' | 'EXPRESSION_ERROR' | 'MISSING_COLUMN'
  | 'CANCELLED' | 'FILE_LOCKED' | 'PERMISSION_DENIED'
  | 'IO_ERROR' | 'DB_ERROR';

export interface AppErrorPayload {
  code: AppErrorCode;
  message: string;                           // 面向用户的中文可操作指引
  detail?: Record<string, unknown>;          // 结构化定位（如 { stepIndex, column, line, col }）
}

// ---------- 3. 体检、透视、步骤（Recipe）、对比/JOIN、图表、导出与报表契约 ----------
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
  sampleRows: number[];                      // 1-based 行号样例
  suggestedStep?: RecipeStep;                // 7 类可确定性修复项附带一键清洗模板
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
  rowFields: string[];                       // 1~3 级行维度
  colField?: string;                         // 可选列交叉维度
  metrics: PivotMetric[];                    // >= 1 项度量指标
  preFilters?: Array<{ col: string; selectedValues: string[] }>;
  sortBy?: { kind: 'default' | 'row_asc' | 'row_desc' | 'metric_asc' | 'metric_desc'; metricId?: string };
  showRowTotals: boolean;
  showColTotals: boolean;
}

export type DrillRowTarget =
  | { kind: 'total' }                        // 行总计 / 右下角总计
  | { kind: 'keys'; values: string[] };      // 1~3 级行维度精确取值（可含空串）

export type DrillColTarget =
  | { kind: 'total' }                        // 无列维度或列总计
  | { kind: 'value'; value: string };        // 交叉列精确取值（与总计严格区分，允许空串）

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

export interface Recipe {
  version: 1;
  name: string;
  sourceHeaders: string[];
  steps: RecipeStep[];                       // 仅单表可复用步骤；不含跨表操作与受控编辑 Overlay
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
  duplicateMode: 'first_match' | 'all_matches';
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
  series: Array<{
    yField: string;
    renderAs: 'bar' | 'line' | 'area' | 'pie' | 'scatter';
    yAxisIndex: 0 | 1;
    agg?: 'none' | 'sum' | 'avg' | 'count';
  }>;
  maxPoints: number;                         // 默认 2000，超限时走分组聚合或等距采样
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
  xlsxSheetNames?: Record<string, string>;
}

export interface ReportKpiItem {
  label: string;
  sheetId: string;
  col: string;
  agg: 'sum' | 'avg' | 'count' | 'max' | 'min';
  unit?: string;
}

export type ReportBlock =
  | { id: string; type: 'header'; title: string; subtitle?: string; author?: string; department?: string; date?: string }
  | { id: string; type: 'kpiRow'; items: ReportKpiItem[] }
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

### 2.5 本地持久化介质分工

| 存储介质 | 物理位置 | 持久化数据 | 容量与生命周期规则 |
| :--- | :--- | :--- | :--- |
| 本地 DuckDB 数据库 | `$APPDATA/com.zhanglx.tablesmith/workspace.duckdb` | 打开的数据源元数据、三通道工作表、稀疏格式/公式表、受控编辑日志、步骤快照、受信任的已授权导出目录白名单 | 关闭数据源即删表回收；超 `2 GB` 温和提示；Schema 升级前自动备份 `workspace.duckdb.bak` |
| DuckDB 临时溢写目录 | `$APPDATA/com.zhanglx.tablesmith/tmp/` | 大表外部排序/聚合时的 Out-of-Core 临时块文件 | 应用启动与正常退出时自动清空残余临时块 |
| WebView `localStorage` | 应用私有本地存储 | 纯 UI 外观偏好：`tablesmith_theme_mode`、`tablesmith_table_zoom`、`tablesmith_value_mode`、`tablesmith_recent_history`（上限 25 条元数据） | 严格限定纯 UI 偏好，严禁存入业务行数据或导出目录权限白名单 |
| 处理步骤文件 | 用户选定导出目录 `*.tablesmith-steps.json` | `Recipe`（`version: 1`）单表可复用步骤 JSON | 按 UTF-8 无 BOM 落盘，加载时严格执行 Schema 与缺列校验 |

---

## 3. Tauri 2.0 Rust IPC 完整契约表

所有前后端通信统一经 Tauri `invoke` 触发，错误统一返回 `AppErrorPayload`。下表按 7 个功能域列出 V1.0 全部 **41 个强类型 IPC 命令**（1 行对应 1 命令），并发模式标注约定如下：
- `W`：专用写连接串行提交（耗时写入同步登记 `CancellationToken` 与写连接 `InterruptHandle`）；
- `R`：`Connection::try_clone()` 独立短生命周期读连接并发执行；
- `RW`：先在独立读连接执行重计算（可精准取消），再经专用写连接短事务注册临时视图表；
- `FS`：受限作用域文件系统或操作系统原生资源管理器调用（`R+FS` 表示流式读库并防覆盖落盘，`W+FS` 表示原生目录选择并持久化受信任目录白名单）。

| 域 | 命令名 | 并发 | 入参 | 返回值 | 安全校验与核心说明 |
| :--- | :--- | :---: | :--- | :--- | :--- |
| **工作区与导入** | `workspace_init` | `W` | `()` | `WorkspaceSnapshot` | 打开或初始化 `workspace.duckdb`，清理孤立 `temp_views`，秒级恢复元数据与磁盘体积 |
| | `workspace_set_active` | `W` | `{ activeDatasetIndex: number, activeSheetIndex: number }` | `()` | 持久化当前激活数据源与工作表索引至 `workspace_meta` |
| | `import_file_to_workspace` | `W` | `{ path: string, taskId: string }` | `ImportOutcomePayload` | 15 种扩展名白名单、≤ 200 MB 大小与加密/恶意特征拦截；原生入库并返回 `workspaceBytes` 或返回兜底/补公式指示 |
| | `import_raw_workbook` | `W` | `{ fileName: string, fileType: string, workbook: RawWorkbook, taskId: string, sessionId?: string, chunkIndex?: number, isLastChunk?: boolean }` | `{ sessionId: string, dataset?: DatasetMeta, workspaceBytes?: number }` | 接收剪贴板（≤ 20 MB）或 SheetJS 兜底网格；近 200 MB 按 50,000 行分片追加，末片原子提交并返回 `dataset` 与 `workspaceBytes` |
| | `read_file_bytes` | `FS` | `{ path: string }` | `tauri::ipc::Response`（`ArrayBuffer`） | 仅允许电子表格白名单扩展名且 ≤ 200 MB，用于 SheetJS 兜底解析及 xls/xlsb 稀疏公式提取 |
| | `append_sheet_formulas` | `W` | `{ datasetId: string, patches: Array<{ sheetIndex: number, formulas: Array<[number, number, string]> }> }` | `{ updatedCount: number }` | 校验 `datasetId` 合法性，将 xls/xlsb 提取的稀疏公式批量回写至对应 `m_<sheet_id>` 并更新 `has_formulas` |
| | `dataset_remove` | `W` | `{ datasetId: string }` | `{ workspaceBytes: number }` | 事务级 `DROP` 主表、伴生表、覆写表、步骤快照表及关联 `temp_views`，按需 `CHECKPOINT` 并返回最新空间占用 |
| | `workspace_vacuum` | `W` | `()` | `{ workspaceBytes: number }` | 手动执行 `CHECKPOINT` 与临时溢写目录清理，返回最新工作区占用字节数 |
| **分页、检索与复制** | `query_sheet_page` | `R` | `{ sheetId: string, startRow: number, endRow: number, sortModel: SortSpec[], filterModel: ColumnFilterSpec[], valueMode: ValueMode, useWorkingSteps?: boolean, taskId: string }` | `{ rows: PageRow[], totalRows: number, filteredRows: number }` | 参数化查询（支持正式表、`temp_views` 及 `useWorkingSteps=true` 时的未提交步骤预览），叠加 `active` 覆写与稀疏 `m_` |
| | `query_column_distinct_values` | `R` | `{ sheetId: string, colIdx: number, search?: string, limit: number, valueMode: ValueMode, useWorkingSteps?: boolean, taskId: string }` | `{ values: string[], totalDistinct: number, truncated: boolean }` | 后端分页返回指定列去重取值，支撑列头筛选弹层与多值透视切片器的关键字搜索与多选 |
| | `search_sheet` | `R` | `{ sheetId: string, query: string, colIdx?: number, caseSensitive: boolean, exact: boolean, sortModel?: SortSpec[], filterModel?: ColumnFilterSpec[], valueMode: ValueMode, useWorkingSteps?: boolean, limit: number, taskId: string }` | `{ totalMatches: number, hits: Array<{ rowIndex: number, rowId: number, colIdx: number }> }` | 在与当前排序/筛选一致的视图序上执行 DuckDB 向量化检索，返回可视行序 `rowIndex`（用于滚屏定位）与稳定 `rowId`（用于高亮/纠错） |
| | `copy_sheet_range` | `R` | `{ sheetId: string, rowIds?: number[], range?: { r1: number, c1: number, r2: number, c2: number }, colIndices: number[], sortModel?: SortSpec[], filterModel?: ColumnFilterSpec[], valueMode: ValueMode, includeHeaders: boolean, useWorkingSteps?: boolean, taskId: string }` | `{ tsv: string, stats: { count: number, numericCount: number, sum: number, avg: number } }` | 后端按与当前排序/筛选一致的视图序对逻辑选区（含跨虚拟块选区）生成标准 TSV 与状态栏快速汇总统计 |
| **体检与受控纠错** | `run_health_check` | `R` | `{ sheetId: string, taskId: string }` | `HealthReport` | 纯只读向量化扫描 11 类缺陷（含报表小标题行豁免）并为 7 类可修复项生成 `suggestedStep` |
| | `apply_cell_edit` | `W` | `{ sheetId: string, rowId: number, colIdx: number, newValue: string }` | `{ edit: CellEditActionResult, editCount: number }` | 将该表 `undone` 置 `discarded`，插入 `active` 覆写并同步计算 `new_num`/`new_date` |
| | `undo_cell_edit` | `W` | `{ sheetId: string }` | `{ undoneEdit: CellEditActionResult \| null, editCount: number }` | 将 `status = 'active'` 中最大 `edit_id` 置 `'undone'` |
| | `redo_cell_edit` | `W` | `{ sheetId: string }` | `{ redoneEdit: CellEditActionResult \| null, editCount: number }` | 将 `status = 'undone'` 中最小 `edit_id` 恢复 `'active'` |
| | `restore_cell_original` | `W` | `{ sheetId: string, rowId: number, colIdx: number }` | `{ restoredCount: number, editCount: number }` | 将目标格全部 `active`/`undone` 置 `'discarded'`，自动恢复原公式与显示文本 |
| | `clear_all_cell_edits` | `W` | `{ sheetId: string }` | `{ clearedCount: number }` | 将整表全部 `active`/`undone` 置 `'discarded'`（前端须二次确认） |
| | `list_cell_edits` | `R` | `{ sheetId: string }` | `CellEditRecord[]` | 按最新 `editedAt DESC` 返回所有存在 `active` 覆写的唯一单元格清单 |
| **加工、表达式与透视** | `preview_expression` | `R` | `{ sheetId: string, expr: string, sampleSize: number, useWorkingSteps?: boolean }` | `{ ok: boolean, samples?: string[], error?: AppErrorPayload }` | 白名单 AST 语法与列名校验 + 前 `sampleSize`（默认 5）行实时求值预览 |
| | `apply_step` | `W` | `{ sheetId: string, step: RecipeStep, taskId: string }` | `{ stepSummary: StepSummary, nextSheetMeta: SheetMeta }` | 在 DuckDB 中物化单步操作并将快照表及列元信息写入 `sheet_steps` |
| | `replay_recipe` | `W` | `{ sheetId: string, steps: RecipeStep[], taskId: string }` | `{ stepSummaries: StepSummary[], nextSheetMeta: SheetMeta }` | 先全链静态缺列预检（原子阻断），再按序执行全部步骤并返回逐步汇总 |
| | `read_recipe_file` | `FS` | `{ path: string }` | `Recipe` | 仅允许 `.tablesmith-steps.json` 且 ≤ 5 MB；校验 `version: 1` 与每步参数合法性，损坏精确报错 |
| | `undo_step` | `W` | `{ sheetId: string }` | `{ undoneStep: StepSummary \| null, currentSheetMeta: SheetMeta }` | 撤销步骤链最后一步、删除该步快照并依据上一步 `sheet_steps`（或原 `sheets`）精确恢复列元信息 |
| | `reset_steps` | `W` | `{ sheetId: string }` | `{ currentSheetMeta: SheetMeta }` | 清空当前表全部未提交步骤快照并退回源表状态 |
| | `commit_steps_to_sheet` | `W` | `{ sheetId: string }` | `{ committedSheetMeta: SheetMeta }` | 单事务以最新步骤快照替换 `s_<sheet_id>`、同步迁移/清理 `m_<sheet_id>`、**清空 `e_<sheet_id>`（`editCount` 归零防行号错位）**并清除 `sheet_steps`（前端须二次确认，磁盘源文件永不修改） |
| | `pivot_drill_detail` | `RW` | `{ sourceSheetId: string, sourceStepIndex?: number, pivotConfig: PivotConfig, rowTarget: DrillRowTarget, colTarget: DrillColTarget, taskId: string }` | `{ label: string, resultSheet: SheetMeta }` | 基于 `pivotSource`（基表或指定 `sourceStepIndex` 快照）按确定性过滤谓词与 `__row_id ASC` 构建只读下钻临时视图，返回完整 `SheetMeta` |
| | `save_result_as_sheet` | `W` | `{ source: { kind: 'temp'; tempSheetId: string } \| { kind: 'workingSteps'; sheetId: string }, targetDatasetId: string, sheetName: string }` | `{ newSheetMeta: SheetMeta }` | 将 `temp_views`（下钻明细/对比/关联结果）或当前未提交加工/透视步骤快照持久化为目标数据源下的独立工作表 |
| | `close_temp_sheet` | `W` | `{ tempSheetId: string }` | `()` | 销毁指定 `temp_views` 物理表并注销登记 |
| **对比、关联与图表** | `compare_sheets` | `RW` | `{ leftSheetId: string, rightSheetId: string, config: CompareConfig, taskId: string }` | `{ summary: DiffOrJoinSummary, resultSheet: SheetMeta }` | 引擎级 `FULL OUTER JOIN` 差异对比，返回结构化统计与带完整列元信息的差异临时表 |
| | `join_or_union_sheets` | `RW` | `{ leftSheetId: string, rightSheetIds: string[], config: JoinConfig \| UnionConfig, taskId: string }` | `{ summary: DiffOrJoinSummary, resultSheet: SheetMeta }` | 引擎级 4 类标准 JOIN（支持 `first_match` / `all_matches`）与多表 Union，返回完整 `SheetMeta` |
| | `query_chart_series` | `R` | `{ sheetId: string, config: ChartQueryConfig, useWorkingSteps?: boolean, taskId: string }` | `ChartSeriesPayload` | 后端按 X 轴分组聚合或等距采样至 ≤ `maxPoints`（2,000），空白/非数值保留 `null` |
| | `query_kpi_metrics` | `R` | `{ items: ReportKpiItem[], taskId: string }` | `{ results: Array<{ value: number \| null, display: string }> }` | 批量计算报表画布 `kpiRow` 各指标卡的实时聚合数值与展示文本 |
| **导出与文件安全** | `pick_export_dir` | `W+FS` | `()` | `{ dirPath: string \| null }` | 由受信任 Rust 侧唤起系统原生文件夹选择框，选中后直接登记入 `workspace_meta.last_export_dir` 与 `authorized_export_dirs` |
| | `export_dataset` | `R+FS` | `{ sheetIds: string[], format: 'xlsx' \| 'csv' \| 'json' \| 'xml' \| 'yaml' \| 'sql', targetPath: string, valueMode: ValueMode, options: ExportOptions, useWorkingSteps?: boolean, taskId: string }` | `{ savedPath: string, bytesWritten: number }` | 校验目标目录属于受信任授权白名单、清洗文件名并调 `get_unique_filepath` 防覆盖，后端流式写出（支持多 Sheet `.xlsx` 与 SQL DDL） |
| | `export_vector_pdf` | `R+FS` | `{ reportSpec: ReportDocumentSpec, targetPath: string, taskId: string }` | `{ savedPath: string, pageCount: number }` | 从 DuckDB 拉取 KPI/摘要表数据，经安全转义编译为 Typst 输出多页原生矢量 PDF 并防覆盖落盘 |
| | `save_file` | `FS` | `{ path: string, content: string }` | `{ savedPath: string }` | 仅允许受控文本导出扩展名（`.tablesmith-steps.json` / `.svg`），校验导出目录范围、文件名清洗并通过 `get_unique_filepath` 防覆盖落盘 |
| | `save_binary_file` | `FS` | `{ path: string, data: number[] }` | `{ savedPath: string }` | 仅允许受控二进制导出扩展名（`.png`），校验导出目录范围、文件名清洗并通过 `get_unique_filepath` 防覆盖落盘 |
| | `get_unique_filepath` | `FS` | `{ path: string }` | `string` | 跨平台 `PathBuf` 同名探测与 `(1)` / `(2)` 智能递增，避免 `(1) (1)` 与静默覆盖，上限 10,000 次 |
| | `show_in_folder` | `FS` | `{ path: string }` | `()` | 校验文件真实存在后，Windows 调 `explorer /select,`，macOS 调 `open -R` |
| **任务控制** | `cancel_task` | `R` | `{ taskId: string }` | `boolean` | 精准触发对应 `taskId` 的 `CancellationToken` 与所属连接 `InterruptHandle::interrupt()`（未登记则写入短期预取消表防竞态） |

---

## 4. 五大核心子系统详细设计

### 4.1 统一双路径导入与流式入库引擎

```mermaid
sequenceDiagram
    participant U as 用户 (拖放/选择/粘贴)
    participant FE as React / useFileImport
    participant RS as Rust commands & import
    participant SJ as SheetJS Worker (仅 ods / 异常xlsb / 公式补读)
    participant DB as 嵌入式 DuckDB (写连接)

    U->>FE: 选择或拖入多文件
    FE->>FE: 生成唯一 taskId 并初始化进度条
    loop 逐文件隔离处理 (单文件失败不阻断其余文件)
        FE->>RS: invoke("import_file_to_workspace", { path, taskId })
        RS->>RS: 扩展名白名单 + 大小 <= 200MB + 加密头与恶意特征拦截
        alt 原生 Rust 路径 (xlsx/xlsm/xlsb/xls[含伪HTML]/csv/tsv/txt/json/jsonl/ndjson/yaml/yml/xml/xsd)
            RS->>RS: calamine / 格式与公式解析 / 编码探测 / 保真文本解析 / 表头与分块规整
            RS->>DB: DuckDB Appender 每 10,000 行批量提交 s_表 + 稀疏 m_表 (逐批查取消令牌)
            DB-->>RS: 提交事务并返回 DatasetMeta + workspaceBytes
            RS-->>FE: { kind: "imported", dataset, workspaceBytes }
        else SheetJS 兜底路径 (ods 或 calamine 不支持的二进制容器)
            RS-->>FE: { kind: "needsFallback", fileName, fileType, reason }
            FE->>RS: invoke("read_file_bytes", { path })
            FE->>SJ: Worker 解析为标准 RawWorkbook (近 200MB 按 50,000 行分片)
            FE->>RS: invoke("import_raw_workbook", { ..., sessionId, chunkIndex, isLastChunk })
            RS->>DB: 写入三通道表并在末片原子提交
            RS-->>FE: { sessionId, dataset, workspaceBytes }
        else xls / xlsb 稀疏公式补充 (见 ADR-04)
            RS-->>FE: { kind: "needsFormulaBytes", dataset, workspaceBytes }
            FE->>RS: invoke("read_file_bytes", { path })
            FE->>SJ: 提取稀疏公式坐标 [row, col, formula]
            FE->>RS: invoke("append_sheet_formulas", { datasetId, patches })
            RS->>DB: 批量补写 m_表并置 has_formulas = true
        end
    end
    FE->>FE: 刷新 Zustand 元数据并展示导入说明或错误 Toast
```

- **双路径一致性防回归**：原生 Rust 读取器与 SheetJS 兜底读取器严格产出同一套 `RawWorkbook` / `GridCell` 中间契约并进入同一规整逻辑，由 `parity.test.ts` 与 23 份难点语料单测逐格校验表名、列名、行数与原始值零偏差。
- **解析器安全限流实现**：
  - **JSON**：流式状态机解析器直接切片保留数字原文（超长整数 > $2^{53}$、尾随零、科学计数法）与对象键序；维护显式嵌套计数器，深度 > `512` 立即返回 `MALICIOUS_CONTENT`；
  - **YAML**：禁用隐式类型转换（`failsafe` 标量语义），在展开别名引用时实时累计展开节点计数，超出 `200,000 + text.len() × 20` 立即中止；
  - **XML / XSD**：词法扫描期遇 `DOCTYPE` 含 `SYSTEM` / `PUBLIC` 立即拒绝；内部 DTD 实体展开同样计入节点预算上限；数字字符引用按 Unicode 码点安全解码。
- **超大兜底文件分片机制**：对于接近 `200 MB` 的 `.ods` 或罕见二进制兜底文件，Worker 按每批 `50,000` 行分片发送 `import_raw_workbook`（携带同一 `sessionId`、递增 `chunkIndex` 及末片标志 `isLastChunk: true`），后端流式追加至暂存表，末片提交注册元数据；中途取消或报错时自动销毁暂存表，杜绝前端/IPC 双份巨型内存峰值。

### 4.2 百万行虚拟表格、参数化查询引擎、搜索与选区复制

```mermaid
sequenceDiagram
    participant AG as AG Grid 33 Community (infinite)
    participant FE as DataTable.tsx
    participant RS as Rust query_sheet_page
    participant DB as DuckDB 独立读连接 (s_表 + m_表 + e_表)

    AG->>FE: getRows({ startRow: 2000, endRow: 2200, sortModel, filterModel })
    FE->>RS: invoke("query_sheet_page", { sheetId, ..., taskId })
    RS->>DB: try_clone() 读连接 + 登记 InterruptHandle
    RS->>DB: SELECT 主表 LEFT JOIN 最新 active 覆写表 WHERE 参数化筛选 ORDER BY 索引/文本列 LIMIT 200 OFFSET 2000
    RS->>DB: 若 has_display/has_formulas：SELECT m_表 WHERE row_id IN (本页200个ID)
    DB-->>RS: 200 行 PageRow + totalRows + filteredRows
    RS-->>FE: PageResponse (RAII 释放读连接与句柄)
    FE->>AG: successCallback(rowsThisBlock, filteredRows)
```

- **动态参数化 SQL 构造与覆写叠加模板**：
  - 每次查询按已校验列索引动态拼装受控物理列名（`s.c_0`、`s.n_0`），所有用户筛选值与搜索词严格以 DuckDB 占位符（`?`）绑定，杜绝任何字符串拼接；
  - 若该表存在 `active` 覆写记录，构造轻量 CTE `active_edits`（按 `(row_id, col_idx)` 取最大 `edit_id`），在 `SELECT`、`WHERE` 与 `ORDER BY` 中统一通过 `COALESCE(e.new_value, s.c_i)` / `COALESCE(e.new_num, s.n_i)` 透明叠加；若该表 `editCount == 0`，直接跳过 `LEFT JOIN` 实现零额外开销；
  - 排序空值始终使用 `NULLS LAST`（以及空串置尾），确保视觉与习惯一致。
- **AG Grid Community 零付费依赖与内存天花板**：
  - 采用 `rowModelType="infinite"`、`cacheBlockSize={200}`、`maxBlocksInCache={25}`、`maxConcurrentDatasourceRequests={2}`，前端内存严格封顶在约 5,000 行以内；
  - 列 `colId` 统一编码为 `c0`、`c1`…，规避 AG Grid 把含点号列名（如 `address.city`）解析为嵌套对象路径。
- **跨块搜索、框选复制与列冻结**：
  - `Ctrl/Cmd+F` 调用 `search_sheet`（透传当前 `sortModel`/`filterModel`）返回与当前视图序一致的命中列表 `{ rowIndex, rowId, colIdx }`；跳转某命中格时先由 `gridApi.ensureIndexVisible(rowIndex, 'middle')` 触发目标块加载，加载完成后通过 `rowId` 匹配渲染 `.ts-located-cell` 描边高亮；
  - 前端仅记录选区视图逻辑坐标范围 `(r1, c1) ~ (r2, c2)`（无需目标行位于 DOM 内），触发 `Ctrl/Cmd+C` 或状态栏快算汇总时连同当前 `sortModel`/`filterModel` 传给后端 `copy_sheet_range` 流式计算精准汇总并组装 RFC 兼容 TSV；
  - 列冻结通过列定义 `pinned: 'left'` 实现，状态按 `sheetId` 维护。

### 4.3 安全 AST 表达式编译器、11 类向量化体检与受控编辑

1. **安全 AST 表达式编译器（`src-tauri/src/ops/expr.rs`）**：
   - **四阶段编译管线**：`词法扫描（Lexer） → 递归下降语法分析（Parser） → 语义与白名单静态校验（Validator） → 参数化 DuckDB SQL 生成器（Codegen）`。
   - **静态校验**：验证全部 `[列名]` 存在于当前阶段工作表头中、全部函数名位于 27 个白名单函数表中且参数个数合法、嵌套括号深度 ≤ `64`；校验失败返回带字符偏移位置的 `EXPRESSION_ERROR`。
   - **Excel 算术容错 SQL 宏与文本列财务数值解析**：对于已生成伴生 `n_<i>` 的列直接复用 `n_<i>`；对于未生成 `n_<i>` 的文本列，在 DuckDB 初始化时注册自定义标量函数/宏 `ts_parse_num(VARCHAR) -> DOUBLE`（严格实现 `SRS.md §4.5.1` 财务数值语法：货币符号、严格三位千分位、小数、科学计数、结尾 `%`、会计括号负数及 `9.99999999999999e307` 上限），保证表达式、筛选与排序对文本列与数值列口径完全一致。每个二元算术运算编译为确定性 `CASE` 表达式：优先透传 `#DIV/0!`/`#VALUE!`/`#N/A`/`#REF!`/`#NAME?`/`#NUM!`/`#NULL!` 错误码；将空串 `''` 映射为 `0.0`，将 `TRUE`/`FALSE` 映射为 `1.0`/`0.0`，将仅含空格字符串或非数值文本标记为 `#VALUE!`；除法分母为 `0` 返回 `#DIV/0!`；结果 `ISNAN`/`ISINF` 或超 `9.99999999999999e307` 返回 `#NUM!`。`DATEDIFF(d1, d2, unit)` 统一按 `d2 - d1` 方向求差（`d2` 晚于 `d1` 为正数）。
   - **前 5 行实时预览**：`preview_expression` 复用同一编译器对目标表前 5 行执行只读求值，确保预览与最终全表生成结果 100% 一致。

2. **11 类只读数据体检的向量化扫描引擎（`src-tauri/src/ops/health.rs`）**：
   - 先通过单次轻量查询计算列画像统计与「报表结构小标题行掩码」（≥ 3 个数值列且该行 > 80% 为非数字的行集）；
   - 将 11 类规则按列类型分组下推至 DuckDB 向量化聚合与窗口查询（例如 `duplicateKey` / `duplicateRow` 走哈希分组 `GROUP BY ... HAVING COUNT(*) > 1`，`outlier` 走 `QUANTILE_CONT(ABS(n_i), 0.99)` 计算 P99 并在单次扫描中筛出超限占比 ≤ 1% 的极端值，`variantSpelling` 对基数 ≤ 100 的列按规范化键聚合识别少数派变体）；
   - 7 类可确定性修复缺陷同步构造对应的 `suggestedStep: RecipeStep`（`duplicateRow`/`duplicateKey` → `dedupe`、`whitespace` → `trim`、`numberAsText` → `normalizeNumbers`、`mixedDateFormat` → `normalizeDates`、`variantSpelling` → `unifyVariants` 模板、`missing` → `fillMissing` 模板），供前端一键带入 `ProcessView` 执行。

3. **受控编辑覆写与事务一致性**：
   - 全部 5 个覆写命令（`apply_cell_edit`、`undo_cell_edit`、`redo_cell_edit`、`restore_cell_original`、`clear_all_cell_edits`）在专用写连接上按 ACID 事务提交；
   - `apply_cell_edit` 写入前校验 `rowId ∈ [0, rowCount)` 与 `colIdx ∈ [0, headers.len())`，从主表与覆写层读取当前生效值作为 `old_value`，同步调用 `parseNumericCell` / `parseDateCell` 生成 `new_num` / `new_date`，保证纠错后排序/筛选/聚合语义零分裂；
   - 执行 `commit_steps_to_sheet` 覆写工作区副本时，在单事务内将已吸收先前有效覆写的最新步骤快照替换为 `s_<sheet_id>`，同步迁移或清理失效的 `m_<sheet_id>` 元信息，并**清空 `e_<sheet_id>`（`editCount` 归零）**，彻底避免因去重、筛选、删列或透视导致原 `row_id`/`col_idx` 覆写坐标错位污染结果表。

### 4.4 多值数据透视表、确定性下钻与百万行对比/JOIN

1. **多值数据透视表引擎（`src-tauri/src/ops/pivot.rs`）**：
   - 输入 `PivotConfig` 先经静态列校验，应用多选切片器 `preFilters` 过滤出逻辑源视图；
   - 基于 DuckDB 单遍分组聚合（分别计算主体格、行总计、列总计、右下总计，全部直接聚合原始明细源值，严禁对小计做二次平均）生成结果物理表；
   - **列名生成规则**：6 种聚合中文显示名固定为 `SUM → 求和项`、`AVG → 平均值项`、`COUNT → 计数项`、`DISTINCT → 去重计数项`、`MAX → 最大值项`、`MIN → 最小值项`；无 `colField` 时按 `{聚合名}:{字段名}` 命名；有 `colField` 且 `metrics.len() == 1` 时保持 `{列取值}`；有 `colField` 且 `metrics.len() > 1` 时按 `{列取值} · {聚合名}:{字段名}` 命名；百分比模式末尾追加 `（占总计/行合计/列合计）`；重名列自动消歧；
   - **源表绑定与调参边界**：`ProcessView` 维护透视前工作表标识 `pivotSource`（包含基表 `sheetId` 及透视前最近一步 `sourceStepIndex`）；仅当 `sheet_steps` 最后一步 `op_type == 'pivot'` 时，调整参数再次生成会先回退该最后一步再基于 `pivotSource` 重算替换；若透视后已追加其他步骤，则阻断原地覆盖并提示先撤销后续步骤。

2. **确定性下钻明细（Show Details）**：
   - 不在内存中缓存源行索引数组；每个透视单元格与唯一确定性谓词 `(preFilters ∧ rowTarget ∧ colTarget)` 一一对应，其中 `rowTarget` 与 `colTarget` 采用强区分联合类型（`{ kind: 'total' }` vs `{ kind: 'keys' / 'value' }`），彻底区分“总计格”与“空串取值维度桶”；
   - 双击触发 `pivot_drill_detail` 时，传入精确的 `sourceSheetId` 与 `sourceStepIndex?`（确保透视前已执行的清洗/筛选/计算列生效），Rust 在 DuckDB 中按原表行序 `ORDER BY __row_id ASC` 创建只读临时表登记于 `temp_views`（带完整 `headers`/`column_profiles`/`row_count` 及关联原表的 `display`/`formula` 稀疏映射）并返回 `SheetMeta`，弹窗直接挂载虚拟滚动表格拉取分页；用户点「另存为新工作表」（或主界面点击「以透视表绘制图表」将透视步骤转存新表）均统一调用 `save_result_as_sheet` 持久化为正式工作表，关闭弹窗调 `close_temp_sheet` 立即回收临时表。

3. **百万行跨文件对比与 4 类 JOIN（`src-tauri/src/ops/compare.rs` & `join.rs`）**：
   - **对比差异**：为左右表构造统一规范化主键表达式（裸数字列值取标准化数值串、带格式数字文本与普通文本按原值加可选 `TRIM`/`LOWER`）；利用窗口函数 `COUNT(*) OVER (PARTITION BY norm_key)` 单遍标记左右表重复键与空键，再以 `FULL OUTER JOIN` 一次扫描输出 `修改`/`新增`/`删除`/`重复键（旧表）`/`重复键（新表）` 差异表并产出完整 `DiffOrJoinSummary`；
   - **4 类 JOIN**：直接下推 DuckDB `INNER / LEFT / RIGHT / FULL OUTER JOIN`；当 `duplicateMode == 'first_match'`（VLOOKUP 模式）时，对右表按 `ROW_NUMBER() OVER (PARTITION BY norm_key ORDER BY __row_id ASC) = 1` 去重后关联，同时单独统计右表重复键总数与前 5 个样例反馈给前端。

### 4.5 交互图表与 Rust 嵌入式 Typst 多页矢量 PDF 引擎

#### 1. 交互图表（ECharts 5）
- **大表保护**：前端检测 `rowCount > 2000` 或聚合模式开启时，调用 `query_chart_series` 由 DuckDB 按 X 轴分组聚合或等距采样至最多 `2,000` 点位，避免百万数据点传给 Canvas 导致卡死；
- **实例与内存治理**：ECharts 实例严格存放在 `useRef<echarts.EChartsType | null>(null)` 中，严禁放入 React `useState`；数据或主题变更调用 `chart.setOption(option, true)` 原地更新，组件卸载在 `useEffect` 清理函数中 100% 调用 `dispose()` 并断开 `ResizeObserver`；
- **矢量 SVG 导出**：界面主图采用 `canvas` 渲染器保障大点位流畅交互与 2x 高清 PNG 导出；导出 SVG 或生成 PDF 图表时，按需创建临时离屏容器并以 `renderer: 'svg'` 渲染一帧，读取完整无损 `<svg>` 字符串后立即调用 `dispose()` 并移除离屏 DOM，杜绝内存泄漏。

#### 2. 多页矢量 PDF 排版引擎（Rust 嵌入式 Typst 内核）

```mermaid
flowchart LR
    Spec["ReportDocumentSpec JSON\n(方向/页眉页码/6类有序模块)"] --> Charts["ECharts 离屏渲染\n无损矢量 SVG 字符串"]
    Spec --> Tables["DuckDB 拉取\nKPI 指标与摘要表数据\n(默认 Excel 显示格式)"]
    Charts --> Sanitizer["安全清洗与转义层\n(剥离HTML / 校验SVG / 转义Typst特殊符)"]
    Tables --> Sanitizer
    Sanitizer --> Compiler["Rust 嵌入式 Typst 编译器\n(沙箱 World: 禁用外部文件读取)"]
    Fonts["内置 SIL OFL-1.1 中文字体\n+ 系统字体回退"] --> Compiler
    Compiler --> PDF["多页原生矢量 PDF\n(文字可选中/跨页重复表头/图表无损矢量)"]
    PDF --> Save["get_unique_filepath 防覆盖落盘"]
```

- **沙箱化自定义 `typst::World` 与错误处理**：Rust 后端实现纯内存只读 `TypstWorld`，仅向编译器暴露动态生成的模板源码、以虚拟内存路径 `/charts/<block_id>.svg` 挂载的已校验矢量 SVG 字节及受控字体库，**彻底禁用对本机任意磁盘路径的 `#read()` / `#image()` 文件读取能力**；任何 Typst 排版或字体异常均映射为结构化 `AppErrorCode::INVALID_INPUT`（内容非法）或 `IO_ERROR`（落盘失败）并附带中文可操作提示，严禁向前端透传原始编译器堆栈。
- **受限 Markdown 词法转换**：`markdownNotes` 块先经独立安全 Markdown 解析器（仅识别 `#`–`###` 标题、`**加粗**`、`*斜体*`、`-` / `1.` 列表与段落，剥离一切原生 HTML 标签与内联事件），再对每个纯文本节点逐字符转义 Typst 控制符（`# \ * _ [ ] < > $ @`）后输出至模板。
- **原生分页与中文字体保证**：
  - 摘要长表编译为 Typst `#table(header: table.header(repeat: true, ...))`，跨页自动在下一页顶部重复表头行；图表与标题使用 `block(breakable: false)` 严防腰斩或标题与图表分离；
  - 应用资源包内嵌 SIL OFL-1.1 许可的开源中文字体子集（Noto Sans CJK SC），同时扫描系统字体作为补充回退，100% 离线保障 Windows 与 macOS 输出一致锐利排版；编译 10 页含图表与长表的 PDF 耗时稳定低于 `500 ms`。

---

## 5. 性能工程与并发治理架构

### 5.1 全量 SLA 端到端性能预算拆解

完整承接 [`SRS.md`](SRS.md) `NFR-01` 全部 13 项延迟/帧率 SLA 及主线程阻塞红线（单次阻塞 `< 50 ms`），以典型 **100 万行 × 15 列（~150 MB）** 数据集为基准拆解各层预算：

| 链路环节 | 总 SLA 目标 | Rust / DuckDB 预算 | IPC 传输预算 | 前端渲染预算 | 核心工程优化手段 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| 应用冷启动至界面可交互 | `≤ 1.5 s` | `≤ 0.4 s` | `≤ 0.05 s`（仅元数据） | `≤ 1.05 s` | `workspace_init` 仅读元数据不读行数据；启动清理 `temp_views` |
| 10 万行 CSV 导入至首屏 | `≤ 2.0 s` | `≤ 1.6 s` | `≤ 0.1 s` | `≤ 0.3 s` | 流式 `Appender` 批量写入；零整表序列化传输 |
| 100 万行 CSV 导入至首屏 | `≤ 12.0 s` | `≤ 11.2 s` | `≤ 0.1 s` | `≤ 0.3 s` | 多线程向量化解析 + `Appender` 10k 批提交 |
| 100 万行虚拟滚屏 | `≥ 55 fps`（单块 `≤ 80 ms`） | `≤ 45 ms` | `≤ 15 ms` | `≤ 20 ms` | 主键 `__row_id` 顺序扫 + 稀疏 `m_` 仅查本页 200 ID |
| 100 万行全表关键词搜索 | `≤ 800 ms` | `≤ 700 ms` | `≤ 50 ms` | `≤ 50 ms` | DuckDB 向量化列扫描 + `limit` 命中截断防响应膨胀 |
| 100 万行单列筛选 / 排序 | `≤ 1.5 s` | `≤ 1.35 s` | `≤ 0.05 s` | `≤ 0.1 s` | 伴生 `n_<i>`/`d_<i>` 原生列式向量化计算 |
| 100 万行多值透视聚合 | `≤ 1.5 s` | `≤ 1.35 s` | `≤ 0.05 s` | `≤ 0.1 s` | DuckDB 并行哈希分组聚合 + Out-of-Core 磁盘溢写 |
| 50 万行双表对比 / 4 类 JOIN | `≤ 3.5 s` | `≤ 3.2 s` | `≤ 0.1 s` | `≤ 0.2 s` | 规范化键单遍窗口计数 + 向量化 `FULL OUTER JOIN` |
| 100 万行 11 类只读体检 | `≤ 4.0 s` | `≤ 3.8 s` | `≤ 0.1 s` | `≤ 0.1 s` | 列画像前置裁剪 + 报表小标题行掩码单遍下推 |
| 100 万行图表分组聚合渲染 | `≤ 1.0 s` | `≤ 0.75 s` | `≤ 0.05 s` | `≤ 0.2 s` | 后端分组聚合/采样上限 `2,000` 点位，Canvas 极速绘制 |
| 10 页含图表与长表矢量 PDF | `≤ 500 ms` | `≤ 350 ms` | `≤ 80 ms`（矢量 SVG） | `≤ 70 ms` | 内存态 Typst 沙箱编译 + 字体缓存常驻内存 |
| 任意长任务取消响应 | `≤ 300 ms` | `≤ 250 ms` | `≤ 20 ms` | `≤ 30 ms` | `CancellationToken` + 专属连接 `InterruptHandle::interrupt()` |
| 恶意文件快速拒绝 | `≤ 5.0 s` | `≤ 4.9 s` | `≤ 20 ms` | `≤ 80 ms` | 流式深度/节点预算门禁，超限立刻中止不构建完整 AST |
| 前端单帧主线程阻塞 | `< 50 ms` | — | — | `< 50 ms` | 所有 `> 300 ms` 计算下沉 Rust 异步线程池，零同步大循环 |

### 5.2 DuckDB 写串行 + 读并发连接治理、全链路取消与竞态防护

```mermaid
flowchart LR
    subgraph Registry["TaskRegistry (Mutex: active_tasks + cancelled_before_register TTL 60s)"]
        T1["taskId-A (R / RW 独立读连接)\nCancellationToken + InterruptHandle-R1"]
        T2["taskId-B (W 长写入导入/物化)\nCancellationToken + InterruptHandle-W"]
    end

    WriteReq["写操作 IPC (W)\n(导入/编辑/步骤物化/删表)"] --> WriteMu["Mutex<Connection>\n专用写连接 (ACID 串行提交)"]
    ReadReq["读操作 / RW 计算段"] --> Clone1["Connection::try_clone()\n独立短生命周期读连接"]

    Cancel["cancel_task(taskId)"] -->|"精准命中并触发"| Registry
    T1 -.->|"interrupt()"| Clone1
    T2 -.->|"interrupt() + ROLLBACK"| WriteMu
    WriteMu --> DB[("workspace.duckdb\n进程内单一数据库实例")]
    Clone1 --> DB
```

- **写串行与 `W` 长任务取消**：所有 `W` 命令在专用写连接上按 ACID 事务串行提交，彻底消除元数据锁冲突；导入与步骤物化等长写命令在进入事务前向 `TaskRegistry` 登记 `CancellationToken` 与写连接当前 `InterruptHandle`，流式 `Appender` 每 10,000 行检查一次令牌，取消时立即 `interrupt()` 当前 SQL 并 `ROLLBACK` 回滚事务、删除未提交暂存表；
- **读并发与 `RW` 两段隔离**：所有 `R` 命令及 `RW`（下钻、对比、JOIN/Union）的重计算阶段均在 `Connection::try_clone()` 独立读连接上执行，取消目标 `taskId` 仅中断其专属读连接而绝不误杀并行运行的滚屏分页；`RW` 进入短写事务注册 `temp_views` 前二次检查 `token.is_cancelled()`，若已取消则直接丢弃结果不写盘；
- **先取消后注册竞态防护**：`TaskRegistry` 维护短期预取消集合 `cancelled_before_register: HashMap<String, Instant>`（TTL 60 秒）。若前端在后台线程尚未完成 `register(taskId)` 前即发出 `cancel_task(taskId)`，先将其记录入该集合；当任务线程随后调用 `register(taskId)` 时若命中则立即返回 `CANCELLED`，杜绝取消信号丢失；所有句柄通过 Rust RAII Drop Guard 在返回或 `panic` 时 100% 自动注销与释放。

### 5.3 前端零卡顿与内存防泄漏约束

1. **恒定内存模型**：Zustand 全局 Store 绝不存行数组，仅存轻量元数据；AG Grid `maxBlocksInCache = 25` 将 DOM 与行缓存锁死在 ~5,000 行；前端堆内存恒定 `< 250 MB`。
2. **React 19 渲染性能纪律**：组件渲染主体保持纯函数；派生数据（当前激活表、字段冲突提示、差异统计汇总）直接在 Render 阶段即时推导，禁止使用冗余 `useState + useEffect` 二次同步引发额外重绘；AG Grid `columnDefs`、`defaultColDef`、`getRowId` 与回调统一使用 `useMemo`/`useCallback` 稳定引用；严禁在单元格渲染器内嵌套 ECharts 实例。
3. **异步卸载清理**：所有前端异步请求在组件卸载或用户快速切换表时主动调用 `cancel_task(taskId)` 并通过取消标志忽略过期回调，彻底杜绝竞态覆盖与卸载后状态更新告警。

---

## 6. 安全架构、纵深防御与异常处理

### 6.1 信任边界与校验关卡数据流

```mermaid
flowchart LR
    Untrusted["非受信输入源\n(本地外部文件 / 剪贴板 / WebView IPC 参数 / 报表 Markdown)"] --> G1["关卡 1: 入口门禁\n扩展名白名单 + 大小上限\nPathBuf 规范化 + 加密头拒绝"]
    G1 --> G2["关卡 2: 解析器防爆\nJSON<=512层 / YAML节点预算\nXML禁XXE+DTD预算 / 流式取消"]
    G2 --> G3["关卡 3: 查询与表达式安全\n物理表ID隔离 + 参数化SQL\nAST 27函数白名单(零eval)"]
    G3 --> G4["关卡 4: 输出与沙箱隔离\n文件名清洗 + 防覆盖递增\nTypst无读盘沙箱 + 脱敏日志"]
    G4 --> SafeOut["安全工作区与防覆盖产物"]
```

### 6.2 Tauri 2 Capabilities 与 WebView CSP 安全基线

- **最小权限配置（`src-tauri/capabilities/default.json`）**：
  - 仅授予主窗口 `core:default`、`dialog:default`、`shell:default`（仅允许受控打开资源，**严格不包含 `shell:allow-execute` 任意命令执行权限**）及严格限定作用域（`$APPDATA/**`、`$DOWNLOAD/**`、`$DOCUMENT/**` 与用户对话框授权路径）的 `fs:default`；
  - 严禁配置 `fs:allow-all`、`shell:allow-execute` 或开放远程 HTTP `fetch` 权限。
- **WebView 内容安全策略（CSP）**：禁止加载远程脚本与外链资源（`default-src 'self'`、`connect-src 'self' ipc: http://ipc.localhost`、`object-src 'none'`），确保离线运行且阻断第三方脚本注入。

### 6.3 十大攻击面纵深防御实现细节

| 序号 | 攻击面 | 工程级防御实现 |
| :---: | :--- | :--- |
| 1 | **路径穿越与目录越界** | 拒绝含 `..` 穿越段、非法控制字符或未在白名单内的路径；导出文件名经 `sanitize_export_file_name` 过滤 `[\\/:*?"<>|]` 与空字节，所有写入（含 `export_dataset`/`export_vector_pdf`/`save_file`/`save_binary_file`）仅允许写入 `$APPDATA`、系统默认下载/文档目录，或经 `pick_export_dir` 写入受信任 `workspace_meta.authorized_export_dirs` 的用户授权目录（绝不采信前端 `localStorage` 伪造路径） |
| 2 | **SQL 注入** | 所有物理表名由随机十六进制 ID 构造，列名映射为内部编号 `c_<i>`/`n_<i>`/`d_<i>`；所有筛选条件、搜索词、替换值、单元格编辑值全部走 DuckDB 绑定参数，零字符串拼接 |
| 3 | **表达式代码注入** | 白名单词法+语法 AST 解析器；拒绝一切未注册函数、属性访问与系统调用；完全不使用 JS `eval`、`new Function` 或动态 SQL 执行 |
| 4 | **XML XXE 与 DTD 实体放大** | 解析前阻断含 `DOCTYPE ... SYSTEM/PUBLIC` 的文档；解析器禁用外部实体回源与网络解析；内部 DTD 实体展开强制累计节点预算上限（`200,000 + text.len() × 20`，嵌套深度 `≤ 64`），超限立即报 `MALICIOUS_CONTENT` |
| 5 | **YAML 别名炸弹** | `failsafe` 模式 + 递归别名展开计数器，节点预算超过 `200,000 + text.len() × 20` 立即中断并释放缓冲 |
| 6 | **JSON 深嵌套栈溢出** | 手写迭代/深度受控解析器，显式维护 `depth <= 512`，超过立即中止返回明确错误 |
| 7 | **文件伪装与加密容器 DoS** | 读取前先查 `std::fs::metadata().len() <= 200 MB`；解析 OLE/ZIP 容器头检测加密标记直接返回 `ENCRYPTED_FILE`；剪贴板文本限制 `<= 20 MB` |
| 8 | **报表 XSS 与 Typst 模板注入** | 前端禁 `dangerouslySetInnerHTML`；受限 Markdown 剥离全部 HTML 标签；Typst 编译前转义全部控制字符，并在自定义 `TypstWorld` 沙箱中禁止任意磁盘读取 |
| 9 | **导出静默覆盖与数据损毁** | 磁盘源文件仅以只读句柄打开；导出路径经 `get_unique_filepath` 原子探测防覆盖递增（最多 10,000 次），并先写临时文件再原子重命名防半写损坏 |
| 10 | **敏感数据与密钥泄露** | Rust 错误与日志严禁打印业务单元格明文或完整磁盘敏感路径（`datasets.source_path_hash` 仅存 SHA-256）；提交前强制通过本地 `gitleaks git --staged --redact=100` 零泄露扫描 |

### 6.4 结构化错误处理映射表（`AppError`）

禁止空 `try-catch` 吞错或直接向用户暴露底层 Rust Panic/SQL 堆栈。所有命令统一返回 `AppErrorPayload`：

| 错误码（`AppErrorCode`） | 典型触发场景 | 前端交互与恢复指引 |
| :--- | :--- | :--- |
| `INVALID_INPUT` | 不支持的扩展名、损坏 Recipe JSON、列重名、删光全部列 | 非自动消失错误提示，精确指出非法参数或步骤编号 |
| `FILE_TOO_LARGE` | 单文件 > `200 MB` 或剪贴板文本 > `20 MB` | 明确提示大小上限，建议拆分文件或改用文件导入 |
| `ENCRYPTED_FILE` | 受密码保护或加密的 Excel/WPS 工作簿 | 提示在 Excel 中取消密码保护后重新导入 |
| `MALICIOUS_CONTENT` | JSON > 512 层、YAML 别名炸弹、XML XXE/DTD 超限 | 立即阻断并给出具体安全拦截原因，不污染工作区 |
| `EXPRESSION_ERROR` | AST 语法错、未知列名、未注册函数、参数个数错 | 表达式输入框内联标红与位置定位，实时禁用生成按钮 |
| `MISSING_COLUMN` | Recipe 重放预检发现第 N 步缺少依赖列 | 整批原子取消不改动表，提示「第 N 步缺少列『…』」 |
| `CANCELLED` | 用户主动点击取消或切换视图中止长任务 | 静默复位进度态并清理临时资源，不弹报错弹窗 |
| `FILE_LOCKED` | 目标文件正被 Excel 等外部进程独占锁定 | 提示关闭占用程序或另存副本后重试 |
| `PERMISSION_DENIED` | 导出目录只读或无写入权限 | 提示无写入权限并引导一键切换其他导出目录 |
| `IO_ERROR` / `DB_ERROR` | 磁盘空间不足、读取中断或数据库引擎异常 | 回滚未提交事务，展示友好中文原因与重试/空间清理引导 |

---

## 7. 前端状态治理、视觉体系与自动化视觉验收

### 7.1 分层状态管理（React 19 架构）

- **Zustand 全局 Store（`useDataStore.ts`）**：仅维护全局共享元数据与偏好——`datasets: DatasetMeta[]`、`activeDatasetIndex`、`activeSheetIndex`、`recentHistory`、`theme`、`systemDark`、`tableZoom`、`valueMode`、`toasts`、`workspaceBytes`、`isInitialized`。
- **局部组件 State**：搜索框内容、矩形选区坐标、筛选草稿、表达式编辑草稿、弹窗显隐与表单输入全部下沉至组件局部 `useState` / `useReducer`。
- **副作用边界**：`useEffect` 仅用于同步外部系统（ECharts 挂载销毁、键盘快捷键监听、Tauri 原生文件拖放事件订阅、AG Grid API 联动），100% 返回清理函数。

### 7.2 暗黑模式 CSS Tokens 与 AG Grid 深度穿透

- 全局通过 `html.dark` 驱动，色阶固定：主背景 `#0b0f19`、容器 `#0e1524` / `#111827`、表头 `#162032`、边框 `#1e293b` / `#334155`、主文字 `#f1f5f9`、次文字 `#94a3b8`。
- `src/index.css` 完整覆盖 AG Grid 33 `--ag-*` 主题变量及原生表单控件 `color-scheme`，保证零局部白块；表头列宽拖拽热区完全内置于表头格内（`10px`，`ew-resize`）；筛选按钮使用独立 SVG `mask-image`，筛选输入框左留白 `26px` 防图标文字重叠。

### 7.3 工业级桌面端视觉自动化验收流水线

每次涉及界面布局、配色、排版或图表改动前必须通过桌面端真机视觉门禁：

- **运行方式**：先执行 `cd tablesmith && npx tauri build --no-bundle` 构建 Release 桌面可执行文件，再运行全局命令 `tablesmith-verify`（脚本 [`tools/verify-ui.cjs`](../../tools/verify-ui.cjs)，底层复用 [`tools/lib/desktop-app.cjs`](../../tools/lib/desktop-app.cjs)）。
- **强隔离执行**：为 `tablesmith.exe` 自动分配临时 WebView2 用户目录与随机 CDP 调试端口，通过原生拖放载入脱敏测试文件，验证结束强保证关闭进程并删除临时目录，绝不污染用户真实工作区。
- **五大 P0 必查截屏场景**（须完成像素级人工/AI 逐图检查）：
  1. `01_datasource_grid_dark.png`（`/` 暗黑模式）：AG Grid 纯黑背景、垂直网格线、高对比度斑马纹、底部状态栏；
  2. `02_chart_view_dark.png`（`/chart` 暗黑模式）：多序列柱状/组合图 + 3px WCAG AA 动态光晕数值标签；
  3. `03_pivot_view_dark.png`（`/process` 暗黑模式）：四象限多值透视配置、源表字段绑定、结果表与无遮挡状态栏；
  4. `04_report_view_dark.png`（`/report` 暗黑模式）：暗黑操作台 + 标准 A4 纸张分页预览、KPI 与矢量图表层次；
  5. `05_chart_view_light.png`（`/chart` 浅色复测）：浅色灰底白卡对比度与侧边栏 Icon 分段控制器回归。

---

## 8. 关键架构决策记录（ADR）

| 编号 | 决策主题 | 最终选型 | 备选方案对比与核心权衡理由 | 已知代价与重新评估条件 |
| :--- | :--- | :--- | :--- | :--- |
| **ADR-01** | 应用运行形态 | **纯 Tauri 2.0 桌面应用** | 同时支持浏览器端会引入大量环境嗅探分支、浏览器文件下载限制与内存天花板，破坏本地隐私与百万行能力 | 无法通过浏览器 URL 直接打开；除非独立立项云端 SaaS 产品，否则不重新评估 |
| **ADR-02** | 百万行本地引擎 | **Rust 嵌入式 DuckDB + 三通道保真表** | SQLite 面向行存储，在百万行宽表透视聚合与大表对比下性能显著落后；Polars 对持久化工作区与随机单行覆写更新支持较弱；DuckDB 原生列式向量化引擎兼顾 ACID 持久化与 Out-of-Core 防 OOM | 安装包体积增加约 15~25 MB、Rust 首次全量编译时间较长；若极端包体受限可评估裁剪扩展特性 |
| **ADR-03** | 百万行前端表格 | **AG Grid 33 Community `infinite` 块级虚拟分页** | AG Grid Enterprise Server-Side Row Model 需要商业授权费；自研百万行表格开发与列宽/筛选/无障碍细节维护成本过高 | `infinite` 模式不支持原生树状分组行折叠，多层级透视结果在后端按展平维度表输出 |
| **ADR-04** | Excel 公式双读取策略 | **xlsx 由 Rust `calamine` 原生读取；xls / xlsb 由 SheetJS 补充稀疏公式** | `calamine` 在 xlsx 上公式解析与桌面 Excel 实测 100% 一致，但对二进制 xls/xlsb 的共享公式、`_xlfn.` 前缀与跨表引用存在缺陷 | 需维护 `needsFormulaBytes` + `append_sheet_formulas` 补写通道；当上游 `calamine` 完整修复 xls/xlsb 公式解码后统一收口至 Rust |
| **ADR-05** | 多页矢量 PDF 引擎 | **Rust 嵌入式 Typst 矢量排版内核 + 内嵌 ECharts SVG** | 浏览器页面位图截图（Canvas 截屏拼图）会导致文字不可选中、文件体积大且跨页硬截断；调用系统 Chrome/WebView2 Print-to-PDF 跨平台页眉页脚与分页行为不一致且依赖外部运行时 | 需维护报表模块到 Typst 的安全转义生成器并内嵌 SIL OFL-1.1 开源中文字体子集；若未来需求扩展至自由矢量图形编辑再行评估 |
| **ADR-06** | 半结构化文本保真策略 | **手写 JSON 保真解析 + YAML `failsafe` + XML/HTML 纯文本保真** | 标准 `JSON.parse` 会不可逆丢失 > $2^{53}$ 整数精度与 `1.50` 尾随零；YAML 默认 Schema 会静默篡改邮编/十六进制/布尔词/日期；HTML 表格自动转数字会损坏前导零 | 需自行维护保真解析器与 512 层深度/节点展开预算安全限流，由难点语料单测锁死正确性 |
| **ADR-07** | 表达式计算列实现 | **白名单 AST 解析 → 编译为参数化 DuckDB SQL** | 动态脚本文本 `eval` 存在严重安全注入风险且无法下推百万行引擎；直拼 SQL 存在 SQL 注入风险 | 新增函数须在 AST 白名单显式注册，换取零注入风险、静态位置报错与百万行向量化求值 |
| **ADR-08** | 引擎并发与取消架构 | **单实例 DuckDB：专用写连接串行 + `try_clone()` 独立读连接隔离中断** | 全局单连接加锁会导致长耗时透视阻塞表格滚屏；多进程/多数据库实例会产生复杂同步锁与内存翻倍 | 写操作严格串行（导入/保存单表毫秒~秒级可接受），换取零元数据锁冲突与单查询毫秒级精准取消 |
| **ADR-09** | 跨平台零成本分发 | **Windows NSIS/MSI/便携版 + macOS 免费 Ad-hoc 签名通用 `.dmg`** | 购买 Apple Developer 账号需持续年费并增加 CI 私钥托管安全风险 | macOS 首次启动需按指南右键打开或 `xattr -cr` 绕过 Gatekeeper；若面向大规模商业公开发行再评估接入 Apple 公证 |

---

## 9. 质量保障、测试金字塔与 CI/CD 发布架构

### 9.1 五类自动化验证体系

1. **底层单元测试（Vitest + Rust `cargo test --lib`）**：
   - 前端单测覆盖 `RawWorkbook` 契约、显示格式、公式提取、图表构建、报表画布与 UI 人体工学；
   - Rust 单测覆盖 15 格式读取与安全拦截、编码探测、DuckDB 三通道写入与覆写三态状态机、AST 27 函数与注入拒绝、11 类体检、多值透视下钻、4 类 JOIN/对比、6 格式流式导出与嵌入式 Typst PDF 输出校验。
2. **真实桌面 Excel COM 真值基准与变异测试**：
   - 通过 PowerShell 7（`pwsh.exe`）驱动本机桌面 Excel（手动计算模式导出 `Value2`、`Range.Text`、公式列表、去重/筛选/透视/`ShowDetail` 参考真值集），逐格比对零偏差；
   - 运行 `scripts/check-raw-value-guard.py` 变异测试，证明任意四舍五入、剥离前导零、替换显示值或日期偏移篡改 100% 被测试捕获。
3. **百万行性能压测与安全攻击面套件**：
   - 自动化基准生成 10 万行与 100 万行 × 15 列脱敏业务表，逐项验证 `SRS.md NFR-01` 全部延迟、帧率与内存预算；
   - 安全专项测试注入 5,000 层 JSON、YAML 别名炸弹、XML XXE/DTD 炸弹、SQL 注入列名、路径穿越文件名、HTML/Typst 恶意 Markdown 与加密工作簿，验证 100% 精准拦截。
4. **真实桌面端 WebView2 CDP 端到端测试（`tools/verify-*-e2e.cjs`）**：
   - 直接驱动编译后的 Release 可执行文件执行全链路用户交互测试（导入、23 份难点语料、格式与公式、百万行搜索复制、体检与受控编辑、步骤与表达式、多值透视下钻、对比/JOIN、人体工学与矢量 PDF）。
5. **P0 视觉回归与密钥安全门禁**：
   - `tablesmith-verify` 5 大 P0 场景像素级截图核查 + `gitleaks git --staged --redact=100` 零泄露扫描 + 测试结束零残留进程核查。

### 9.2 CI/CD 持续集成与跨平台发布策略

- **持续集成（`.github/workflows/ci.yml`）**：每次推送或 PR 至 `main` 自动执行：
  - 前端：`npx tsc --noEmit -p .`、`npm test`、`npm run build`；
  - 后端：`cargo test --lib`、`cargo clippy -- -D warnings`；
  - 安全：`gitleaks` 密钥泄露检测与编码/换行符规范检查（UTF-8 无 BOM + LF）。
- **多平台发布流水线（`.github/workflows/release.yml`）**：
  - 推送语义化版本标签 `v*`（如 `v1.0.0`）或手动 `workflow_dispatch`（显式传入目标版本号参数）触发矩阵构建：
    - `windows-latest`：构建 NSIS `.exe`、MSI 安装包与绿色免安装便携压缩包；
    - `macos-latest`：构建 `universal-apple-darwin` 通用架构 `.dmg`（同时支持 Apple Silicon 与 Intel Mac），并在 Release Notes 中自动附带全部产物 SHA-256 校验码与 macOS 首次打开指引。
- **版本一致性与前滚发布纪律**：
  - 发版前强制校验 `tablesmith/package.json`、`tablesmith/src-tauri/tauri.conf.json` 与 `tablesmith/src-tauri/Cargo.toml` 三处版本号严格一致；
  - 线上安装包若发现阻断缺陷，实行前滚修复快速发布新补丁版本（如 `v1.0.1`），同时保留上一稳定版本 Release 供用户临时下载回退；本地工作区 DuckDB Schema 演进仅执行向前幂等迁移，迁移前自动备份 `workspace.duckdb.bak`。

---

## 10. 读者检验记录

- **检验范围与隔离方式**：由不接触源码、测试、Git 历史与前置讨论的独立隔离评审代理（产品/性能/安全视角、全栈/数据库架构视角、终验复测视角）仅基于 [`SRS.md`](SRS.md) 与 [`SDD.md`](SDD.md) 执行多轮冷读核查。
- **已闭环的关键审校项**：
  - 为 `temp_views` 与 `sheet_steps` 补全 `headers`、`column_profiles`、`has_display`、`has_formulas` 及 `row_count` 列元信息；下钻/对比/关联均直接返回 `SheetMeta`，`dataset_remove` 同步清理关联 `temp_views`；
  - 完成 7 域精确 **41 个强类型 IPC 命令**逐项核对（含 `workspace_set_active`、`query_column_distinct_values`、`read_recipe_file`、`query_kpi_metrics`、`pick_export_dir`、`save_result_as_sheet`、`useWorkingSteps` 与 `workspaceBytes` 回传），并将受信任导出目录白名单持久化至 DuckDB `workspace_meta` 彻底消除 `localStorage` 信任缺口；
  - 补齐排序/筛选态下 `search_sheet`（返回 `{ rowIndex, rowId, colIdx }`）与 `copy_sheet_range` 的 `sortModel`/`filterModel` 对齐、`commit_steps_to_sheet` 单事务清空 `e_<sheet_id>` 与清理 `m_<sheet_id>`、`W`/`RW`/`R` 全链路取消及 `cancelled_before_register`（60s TTL）防竞态；
  - 补全 `ts_parse_num` 文本列财务数值解析宏、`DrillRowTarget`/`DrillColTarget` 区分总计与空串、`TypstWorld` 虚拟路径 `/charts/<block_id>.svg` 沙箱错误映射及 `§5.1` 全部 13 项 SLA 端到端预算拆解。
- **终验结论**：**PASS**（全部核查项通过，无 P0/P1 阻断问题，可直接指导 V1.0 工程研发与验收）。
- **需在运行期实证的事项**：100 万行实测吞吐与内存工作集、嵌入式 Typst CJK 字体子集跨页渲染回归、macOS 通用架构 `.dmg` 真机验证。
