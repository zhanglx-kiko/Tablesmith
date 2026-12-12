# 表匠（Tablesmith V1.0.0）— 本地离线桌面数据转换、处理与可视化工具

基于 **Tauri 2 + Rust + DuckDB 1.2 + React 19 + AG Grid 33 + ECharts 5.6 + Typst 0.15** 的纯本地离线桌面应用（Windows / macOS）。不提供 Web 浏览器版，不向任何外部服务器上传用户业务数据。

---

## 核心能力

1. **多源保真导入与百万行虚拟看表**
   - 支持 **15 种本地格式**（`.xlsx` / `.xlsm` / `.xlsb` / `.xls` / `.ods`、`.csv` / `.tsv` / `.txt`、`.json` / `.jsonl` / `.ndjson`、`.yaml` / `.yml`、`.xml` / `.xsd`）以及系统剪贴板导入；单文件上限 `200 MB`、单表上限 `1,024` 列 / `5,000,000` 行。
   - **三通道本地列式存储（DuckDB 1.2）**：
     - 通道 1（`s_<sheet_id>`）：原始字符串通道 `c_<i>` + 伴生数值/日期排序索引列 `n_<i>` / `d_<i>`；
     - 通道 2（`m_<sheet_id>`）：稀疏 Excel 显示文本 `display_text` 与公式原文 `formula_text`；
     - 通道 3（`e_<sheet_id>`）：受控单元格纠错审计覆写表（`active` / `undone` / `discarded` 三态状态机）。
   - **原始值红线**：严格保留双精度原始值、前导零编码、19 位长整数与小数尾随零；通过纯 Rust ECMA-376 数字格式渲染器与桌面中文 Excel `Range.Text` 保持一致；状态栏支持一键切换「Excel 格式 / 原始值」。
   - **高性能虚拟表格**：AG Grid 33 Community `infinite` 虚拟行模型（每块 `200` 行），支持跨块框选与 Kahan `FSUM` 实时汇总、`Ctrl+C` Excel 规范 TSV 复制、列冻结（最多 6 列）、列头多选与条件筛选、表内搜索（`Ctrl+F`）以及 70%–160% 缩放。

2. **11 类只读数据体检与受控纠错**
   - 单遍向量化扫描 11 类数据质量问题（唯一列重复、公式错误、整行重复、首尾空白、文本型数字、非数值脏值、混合日期格式、分类拼写变体、公式列手工覆盖、空值缺失、数量级离群值，内置报表小标题行豁免），提供 1-based 样本行一键定位与 7 类一键修复模板跳转。
   - 默认只读锁定防误改；开启「纠错编辑」后支持单格修改、`Ctrl+Z`/`Ctrl+Y` 撤销重做、修改审计抽屉、单格还原与二次确认全表还原，并自动联动刷新未提交加工步骤链。

3. **多格式无损互转与 SQL 导出**
   - 支持 **5 格式双向无损互转**（`.xlsx` / `.csv` / `.json` / `.xml` / `.yaml`）与 **SQL 建表/批量插入导出**（可选 `CREATE TABLE` DDL 与多值 `INSERT INTO`）。
   - `.xlsx` 导出基于 `rust_xlsxwriter` `constant_memory` 流式写出器，支持同源多工作表打包与自定义 Sheet 名；所有导出经 Rust 受信任目录白名单、防符号链接逃逸校验、文件名清洗、防覆盖递增编号与原子临时文件重命名落盘。

4. **高级加工、27 函数白名单 AST 计算列、多值透视与跨表对比关联**
   - **步骤链（Recipe）持久化与重放**：按顺序记录清洗规整、复合筛选、公式计算列、5 类 PII 合规脱敏与透视步骤；支持撤销、重置、导出/加载 `.tablesmith-steps.json`、全链静态列名预检（缺列零执行报错）、另存为新工作表与二次确认覆盖当前表。
   - **白名单 AST 计算列**：手写四阶段词法/语法/静态校验/参数化 DuckDB SQL 编译器，内置 27 个纯计算函数（逻辑、数学、Unicode 字符文本与日期），提供 150 ms 防抖前 5 行实时预览与精准行列报错，零 `eval`、零 SQL 注入面。
   - **多值透视与确定性下钻**：支持 1–3 级行维度、可选列交叉（上限 200 唯一值）、1–8 个并发度量、6 类聚合与 4 类占比、无截断后端搜索切片器；基于 DuckDB `GROUPING SETS` 与 `__is_total_row` 实现单遍精确汇总与双击源明细下钻。
   - **跨表对比与关联**：百万行级基准/对比（`FULL OUTER JOIN` 差异状态与重复/空键隔离）、4 类 JOIN（`INNER`/`LEFT`/`RIGHT`/`FULL`，支持 VLOOKUP 首条匹配与 500 万行防膨胀保护）及多表纵向合并（Union）。

5. **双轴交互图表与嵌入式 Typst 原生矢量 PDF 报告**
   - **图表工作台**：原生 `echarts 5.6`（React `useRef` 受控生命周期），覆盖柱状（并排/堆叠/百分比堆叠）、折线、面积、双轴组合、饼/环形、散点 6 大图型；8 套专业色板 + 20%–80% HSL 明度滑杆 + WCAG AA 3px 光晕数值标签；超 2,000 行自动后端分组聚合或等距采样；支持 2x 高清 PNG 与矢量 SVG 导出。
   - **矢量 PDF 报告**：左侧模块化 A4 编排器（标题头、KPI 指标行、矢量图表、跨页摘要表、安全 Markdown 结论、分页符），右侧实时预览（零 `dangerouslySetInnerHTML`）；由 Rust 嵌入式 `Typst 0.15.1` 无读盘内存沙箱（`SandboxedReportWorld`）结合内嵌 `SIL OFL-1.1` 中文字体子集毫秒级编译可搜索、可复制、跨页自动重复表头的矢量 PDF，并支持与导出完全一致的系统原生打印（`Ctrl/Cmd+P`）。

---

## 快速上手与开发命令

需要 **Node.js 22.14+**、**Rust 1.92+**（Windows 需 MSVC Build Tools 与 WebView2 Runtime）。

```bash
cd tablesmith
npm install

# 开发模式（启动 Vite 前端并拉起 Tauri 原生桌面窗口）
npm run tauri dev

# 编译 Release 桌面二进制（产物：src-tauri/target/release/tablesmith.exe）
npx tauri build --no-bundle
```

---

## 质量验证命令

```bash
# 1. 前端类型检查、单元测试与生产构建
cd tablesmith
npx tsc --noEmit
npm test
npm run build

# 2. Rust 静态检查与全量单元测试（含 23 份难点语料、Excel COM 真值对拍与 12 类红队载荷）
cd tablesmith/src-tauri
cargo clippy --all-targets -- -D warnings
cargo test --lib

# 3. 原始值红线四类变异测试守卫
cd tablesmith
python -I scripts/check-raw-value-guard.py

# 4. 真实 Release 二进制桌面 E2E 与 5 大 P0 场景视觉回归（需先执行 npx tauri build --no-bundle）
node tools/verify-import-e2e.cjs
node tools/verify-corpus-e2e.cjs
node tools/verify-ergonomics-e2e.cjs
node tools/verify-steps-e2e.cjs
node tools/verify-ui.cjs
```

---

## 项目目录结构

```text
tablesmith/
├── src/
│   ├── components/
│   │   ├── common/          # GlobalToast / TaskProgressBanner / EmptyDataState / ConfirmDialog
│   │   ├── drawers/         # HealthCheckDrawer / CellEditAuditDrawer
│   │   ├── grid/            # VirtualDataGrid / FormulaBar / FloatingSearchBar / ColumnFilterPopover
│   │   ├── layout/          # Sidebar / TopContextBar / BottomStatusBar
│   │   └── modals/          # ExportModal / PivotDrillModal / RecentHistoryModal
│   ├── hooks/               # useWorkspaceInit / useFileImport / useCancelableTask / useGlobalShortcuts
│   ├── ipc/                 # 43 个强类型 IPC 客户端与 Channel 进度流封装
│   ├── services/
│   │   ├── fallback/        # 仅作罕见兜底与 xls/xlsb 公式补读的隔离 SheetJS Worker
│   │   ├── chartOptionBuilder.ts
│   │   ├── markdownSanitizer.ts
│   │   └── svgChartExporter.ts
│   ├── store/               # useDataStore.ts（轻量级元数据与 UI 偏好）
│   ├── types/               # domain / process / report / ipc 严格类型定义
│   ├── views/               # DataSourceView / ConvertView / ChartView / ProcessView / ReportView
│   ├── App.tsx
│   ├── index.css            # Light / Dark 语义 Token 与 AG Grid 33 样式覆写
│   └── main.tsx             # MemoryRouter 与 AG Grid Community 模块注册
├── src-tauri/
│   ├── capabilities/        # default.json 最小权限声明
│   ├── resources/fonts/     # 内嵌 SIL OFL-1.1 Noto Sans CJK SC Regular/Bold 子集
│   ├── src/
│   │   ├── commands/        # 7 大功能域共 43 个 Tauri IPC 命令处理器
│   │   ├── engine/          # DuckDB 单写多读连接池、15 个向量化 VScalar UDF、Schema、分页与入库
│   │   ├── export/          # 流式 XLSX / CSV / JSON / XML / YAML / SQL 与 Typst 矢量 PDF 沙箱引擎
│   │   ├── import/          # BoundedZipReader、5 级编码探测、ECMA-376 numfmt、表头规整与 15 格式解析器
│   │   ├── ops/             # 数值日期核心、清洗脱敏、27 函数 AST、11 类体检、透视下钻、步骤与对比关联
│   │   ├── error.rs / logging.rs / security.rs / tasks.rs / types.rs / lib.rs
│   ├── Cargo.toml
│   ├── deny.toml
│   └── tauri.conf.json
├── docs/
│   ├── SRS.md               # V1.0 产品需求规格与性能/安全基线
│   └── SDD.md               # V1.0 系统架构、三通道模型、43 个 IPC 契约与 ADR
├── sample-data/             # 示例数据、edge-cases、excel-reference 与 23 份 import-corpus 语料
└── scripts/                 # 语料生成与原始值红线变异测试脚本
```

---

## 权威规格文档

- 产品需求规格说明书：[`docs/SRS.md`](docs/SRS.md)
- 软件架构与详细设计说明书：[`docs/SDD.md`](docs/SDD.md)
