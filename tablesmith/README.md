# 表匠（Tablesmith V1.0.0）— 本地离线桌面数据转换、处理与可视化工具

基于 **Tauri 2.13 + Rust 1.100 (Edition 2024) + DuckDB 2.0.1 LTS + React 19 + AG Grid 37 + ECharts 6.1 + Tailwind CSS 4.3 + Typst 0.15.1** 的纯本地离线桌面应用。仅支持 **Windows 10 (1809+) / 11 x64** 与 **macOS 13.3+ Apple Silicon（`aarch64-apple-darwin`）**，不提供 Web 浏览器版，不向任何外部服务器上传用户业务数据。

---

## 核心能力

1. **多源保真导入与百万行虚拟看表**
   - 支持 **15 种本地格式**（`.xlsx` / `.xlsm` / `.xlsb` / `.xls` / `.ods`、`.csv` / `.tsv` / `.txt`、`.json` / `.jsonl` / `.ndjson`、`.yaml` / `.yml`、`.xml` / `.xsd`）以及系统剪贴板导入；单文件上限 `200 MB`、单表上限 `1,024` 列 / `5,000,000` 行。
   - **读取侧信任边界与单实例保护**：前端零直接文件系统或原生对话框权限；所有用户文件读取均经由 Rust 托管的原生打开框或主窗口原生拖放登记至进程内存 `AuthorizedReadRegistry` 后方可读取；`tauri-plugin-single-instance` 保证单用户会话单实例运行，启动挂载工作区严格区分锁冲突、低版本备份事务迁移、高版本拒绝与真实损坏隔离。
   - **三通道本地列式存储（DuckDB 2.0.1 LTS，内存配额按本机实际物理内存 × 40% 动态设定）**：
     - 通道 1（`s_<sheet_id>`）：原始字符串通道 `c_<i>` + 伴生数值/日期排序索引列 `n_<i>` / `d_<i>`；
     - 通道 2（`m_<sheet_id>`）：稀疏 Excel 显示文本 `display_text` 与公式原文 `formula_text`；
     - 通道 3（`e_<sheet_id>`）：受控单元格纠错审计覆写表（`active` / `undone` / `discarded` 三态状态机）。
   - **原始值红线**：严格保留双精度原始值、前导零编码、19 位长整数与小数尾随零；通过纯 Rust ECMA-376 数字格式渲染器与桌面中文 Excel `Range.Text` 保持一致；状态栏支持一键切换「Excel 格式 / 原始值」。
   - **高性能虚拟表格**：AG Grid Community `infinite` 虚拟行模型（每块 `200` 行，基于官方 Theming API `themeQuartz` 无缝联动明暗外观），支持跨块框选与 Kahan `FSUM` 实时汇总、`Ctrl/Cmd+C` Excel 规范 TSV 复制、列冻结（最多 6 列）、列头多选与条件筛选、表内搜索（`Ctrl/Cmd+F`）以及 70%–160% 缩放。

2. **11 类只读数据体检与受控纠错**
   - 单遍向量化扫描 11 类数据质量问题（唯一列重复、公式错误、整行重复、首尾空白、文本型数字、非数值脏值、混合日期格式、分类拼写变体、公式列手工覆盖、空值缺失、数量级离群值，内置报表小标题行豁免），提供 1-based 样本行一键定位与 7 类一键修复模板跳转。
   - 默认只读锁定防误改；开启「纠错编辑」后支持单格修改、`Ctrl/Cmd+Z` 撤销与 `Ctrl/Cmd+Y`（或 `Ctrl/Cmd+Shift+Z`）重做、修改审计抽屉、单格还原与二次确认全表还原，并自动联动刷新未提交加工步骤链。

3. **多格式无损互转与 SQL 导出**
   - 支持 **5 格式双向无损互转**（`.xlsx` / `.csv` / `.json` / `.xml` / `.yaml`）与 **SQL 建表/批量插入导出**（可选 `CREATE TABLE` DDL 与多值 `INSERT INTO`）。
   - `.xlsx` 导出基于 `rust_xlsxwriter` `constant_memory` 流式写出器，支持同源多工作表打包与自定义工作表名；所有导出经 Rust 受信任目录白名单、防符号链接逃逸校验、文件名清洗、防覆盖递增编号与原子临时文件重命名落盘。

4. **高级加工、27 函数白名单 AST 计算列、多值透视与跨表对比关联**
   - **步骤链（Recipe）持久化与重放**：按顺序记录清洗规整、复合筛选、公式计算列、5 类 PII 合规脱敏与透视步骤；支持撤销、重置、导出/加载 `.tablesmith-steps.json`、全链静态列名预检（缺列或重名零执行报错）、另存为新工作表与二次确认覆盖当前表。
   - **白名单 AST 计算列**：手写四阶段词法/语法/静态校验/参数化 DuckDB SQL 编译器，内置 27 个纯计算函数（逻辑、数学、Unicode 字符文本与日期），提供 150 ms 防抖前 5 行实时预览与精准行列报错，零 `eval`、零 SQL 注入面。
   - **多值透视与确定性下钻**：支持 1–3 级行维度、可选列交叉（上限 200 唯一值）、1–8 个并发度量、6 类聚合与 4 类占比、无截断后端搜索切片器；基于 DuckDB `GROUPING SETS` 与 `__is_total_row` 实现单遍精确汇总与双击源明细下钻。
   - **跨表对比与关联**：百万行级基准/对比（`FULL OUTER JOIN` 差异状态与重复/空键隔离）、4 类 JOIN（`INNER`/`LEFT`/`RIGHT`/`FULL`，支持 VLOOKUP 首条匹配与 500 万行防膨胀保护）及多表纵向合并（Union）。

5. **双轴交互图表与内置静态字体的嵌入式 Typst 原生矢量 PDF 报告**
   - **图表工作台**：原生 `echarts`（React `useRef` 受控生命周期），覆盖柱状（并排/堆叠/百分比堆叠）、折线、面积、双轴组合、饼/环形、散点 6 大图型；8 套专业色板 + 20%–80% HSL 明度滑杆 + WCAG AA 3px 光晕数值标签；超 2,000 行自动后端分组聚合或等距采样；支持 2x 高清 PNG 与矢量 SVG 导出。
   - **矢量 PDF 报告与字体选择**：左侧模块化 A4 编排器（支持独立选择 **标题字体** 与 **正文字体**：「黑体」[`Inter` + `Noto Sans SC`] /「宋体」[`Source Serif 4` + `Noto Serif SC`]，默认黑体，等宽配对 `JetBrains Mono`），右侧实时预览（零 `dangerouslySetInnerHTML`）；由 Rust 嵌入式 `Typst 0.15.1` 沙箱（`SandboxedReportWorld`）仅加载安装包内置的 9 个完整版 `SIL OFL-1.1` 静态字体（禁用一切系统字体回退，完整覆盖常见字与 GB18030 扩展区人名生僻字）编译与机器无关、可搜索、跨页自动重复表头的矢量 PDF，并支持与导出完全一致的系统原生打印（`Ctrl/Cmd+P`）。

---

## 环境要求与快速上手

- **Node.js**：锁定 `26.15.0` LTS（见 [`.nvmrc`](.nvmrc)，`package.json` `engines` 限定 `>=26.0.0 <27.0.0`，`npm` `>=11.0.0 <12.0.0`）
- **Rust**：精确版本 `1.100.1`（Edition `2024`，由仓库根目录 [`../rust-toolchain.toml`](../rust-toolchain.toml) 自动安装并启用 `clippy` 与 `rustfmt`）
- **本地验证与安全门禁工具**：
  - **PowerShell 7（`pwsh 7.6+`）**：执行资源预检脚本 `npm run preflight`（macOS 本地开发可通过 `brew install --cask powershell` 安装）
  - **Python `3.11+`**：运行原始值变异守卫 `scripts/check-raw-value-guard.py`，并在仓库 ignored 目录 `../target/venv` 安装 `pypdf==7.3.1` 与 `pdfplumber==0.11.11` 校验 PDF 内嵌字体（禁止安装到全局 Python 环境）
  - **合规与密钥门禁工具**：`cargo-deny 0.22.3`（官方 Release 二进制）与 `gitleaks 8.30.1`（通过环境变量 `GITLEAKS_BIN` 或系统 `PATH` 提供）
- **平台构建依赖**：
  - Windows 10 (1809+) / 11 `x86_64`：Visual Studio 2022 C++ Build Tools（MSVC）、Windows 11 SDK、WebView2 Evergreen Runtime
  - macOS 13.3+ Apple Silicon（`aarch64-apple-darwin`）：Xcode Command Line Tools 16+

> **重负载任务资源预检与串行执行（必跑）**：由于静态编译内嵌 DuckDB C++ 引擎与 Typst 对磁盘空间和内存压力较大，在本地执行任何重负载编译、全量测试、打包、E2E 或性能压测前，**必须先运行 `npm run preflight`**（调用 [`../tools/dev-preflight.ps1`](../tools/dev-preflight.ps1)），按预检输出的建议值设置 `$env:CARGO_BUILD_JOBS`（不超过本机逻辑核数的一半），**分步串行执行并在每一步完成后复查磁盘剩余空间**（严禁后台并行或把多条重负载命令盲目堆在同一长脚本里连跑，详见 [`../AGENTS.md`](../AGENTS.md) `§16`）。

```powershell
cd tablesmith
npm run preflight
npm ci

# 开发模式（启动 Vite 前端并拉起 Tauri 原生桌面窗口）
npm run tauri dev

# 编译 Release 桌面二进制（Windows 产物：src-tauri/target/release/tablesmith.exe）
npm run preflight
# 按预检输出设置 CARGO_BUILD_JOBS（不超过逻辑核数的一半，例如 16 逻辑核设为 8，8 逻辑核设为 4）
$env:CARGO_BUILD_JOBS = 8
npx tauri build --no-bundle
```

---

## 质量门禁、E2E 与性能验证命令（请按步骤逐项串行执行并复查磁盘空间）

```powershell
# 0. 重负载任务前置资源与磁盘预检（退出码必须为 0）
cd tablesmith
npm run preflight

# 1. 前端许可证白名单、严格类型检查、单元测试（--maxWorkers=50%）与生产构建
node scripts/check-npm-licenses.mjs
npx tsc --noEmit
npm test
npm run build

# 2. Rust 格式、Clippy 静态门禁、单元/集成测试与 cargo-deny 审计（分步执行，每步后确认结果与剩余磁盘空间）
cd src-tauri
$env:CARGO_BUILD_JOBS = 8 # 按预检输出调整，不超过逻辑核数一半
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --lib
# 本地完整检查（含 licenses/bans/sources/advisories；PR CI 执行 cargo deny check licenses bans sources）
cargo deny check
cd ..

# 3. 原始值红线四类变异测试守卫
python -I scripts/check-raw-value-guard.py

# 4. 初始化隔离 Python venv（首次或清理 target/ 后执行，用于 PDF 字体内嵌与生僻字提取校验）
python -m venv ../target/venv
../target/venv/Scripts/pip install pypdf==7.3.1 pdfplumber==0.11.11

# 5. Windows 桌面 WebView2 CDP 全量 E2E 与 5 大 P0 场景明暗双模式（10 张截图）视觉回归
# （需在 Windows 有界面桌面会话下先完成 npx tauri build --no-bundle；截图输出至 ../screenshots/）
npm run verify:e2e
npm run verify:ui

# 6. 本地手动运行百万行 SLA 性能压测套件（PERF-02 ~ PERF-15，#[ignore] 独占运行）
npm run preflight
$env:CARGO_BUILD_JOBS = 8
npm run perf

# 7. 全仓与 Git 历史密钥泄露扫描（固定 Gitleaks 8.30.1，从 GITLEAKS_BIN 或 PATH 获取，报告写入 ignored 目录）
$gitleaks = if ($env:GITLEAKS_BIN) { $env:GITLEAKS_BIN } else { 'gitleaks' }
& $gitleaks dir .. --redact=100 --no-banner --report-format json --report-path '../target/gitleaks-dir-report.json'
& $gitleaks git .. --redact=100 --no-banner --report-format json --report-path '../target/gitleaks-git-report.json'
```

---

## 支持平台、安装包校验、首次运行放行与开源合规

### 1. 支持平台与分发产物
- **Windows 10 (1809+) / Windows 11 `x86_64`**：NSIS 安装包（`*-setup.exe`）、企业 MSI 安装包（`*.msi`）、免安装便携压缩包（`*-portable.zip`）
- **macOS 13.3 Ventura 及以上（仅 Apple Silicon `aarch64-apple-darwin`）**：标准拖拽安装镜像（`*_aarch64.dmg`）

### 2. SHA-256 校验与首次启动放行说明
所有 GitHub Release 均随附覆盖全部安装包的 `SHA256SUMS.txt` 与内置字体许可证原文 `LICENSE-*-OFL-1.1.txt`。安装前请先校验文件哈希：
- **Windows（未附加商业代码签名证书）**：
  1. 在 PowerShell 7 中核对哈希：`Get-FileHash -Algorithm SHA256 .\Tablesmith_1.0.0_x64-setup.exe`，确认与 `SHA256SUMS.txt` 完全一致；
  2. 首次运行遇 Windows Defender SmartScreen「Windows 已保护你的电脑」蓝色弹窗时，点击 **「更多信息」** → 点击 **「仍要运行」** 完成放行。
- **macOS（仅 Apple Silicon，Ad-hoc 签名）**：
  1. 在终端核对哈希：`shasum -a 256 -c SHA256SUMS.txt --ignore-missing`；
  2. 将 `Tablesmith.app` 拖入 `/Applications` 后，按住 `Control` 键（或右键）点击 `Tablesmith.app` → 选择 **「打开」** → 在确认框中再次点击 **「打开」**；或在终端执行：`xattr -cr /Applications/Tablesmith.app`。

### 3. 开源许可证合规基线
- **第三方代码依赖白名单**：`MIT`、`Apache-2.0`、`Apache-2.0 WITH LLVM-exception`、`BSD-2-Clause`、`BSD-3-Clause`、`ISC`、`Unlicense`、`Zlib`、`Unicode-3.0`、`Unicode-DFS-2016`、`BSL-1.0`、`CC0-1.0`、`0BSD`、`CDLA-Permissive-2.0`、`MPL-2.0`（其中 `MPL-2.0` 仅允许原样依赖上游发布包，禁止修改其源码文件；由 `src-tauri/deny.toml` 与 `scripts/check-npm-licenses.mjs` 双重门禁强制守护）。
- **内置报告静态字体**：`src-tauri/resources/fonts/` 内置 `Noto Sans SC`、`Noto Serif SC`、`Inter`、`Source Serif 4`、`JetBrains Mono` 共 9 个官方静态字体文件，均采用 `SIL Open Font License 1.1`（许可证原文同目录随包分发）。

---

## 项目目录结构

```text
tablesmith/
├── .nvmrc                   # Node.js 26.15.0 LTS 锁定
├── src/
│   ├── components/
│   │   ├── common/          # ConfirmDialog / EmptyDataState / GlobalToast / TaskProgressBanner
│   │   ├── drawers/         # HealthCheckDrawer / CellEditAuditDrawer
│   │   ├── grid/            # VirtualDataGrid (AG Grid 37 Theming API) / FormulaBar / FloatingSearchBar / ColumnFilterPopover
│   │   ├── layout/          # Sidebar / TopContextBar / BottomStatusBar
│   │   └── modals/          # ExportModal / PivotDrillModal / RecentHistoryModal
│   ├── hooks/               # useWorkspaceInit / useFileImport / useCancelableTask / useGlobalShortcuts (+ 单元测试)
│   ├── ipc/                 # 44 个强类型 IPC 客户端与 Channel 进度流封装
│   ├── services/
│   │   ├── fallback/        # 仅作罕见兜底与 xls/xlsb 公式补读的隔离 SheetJS Worker
│   │   ├── chartOptionBuilder.ts (+ .test.ts)
│   │   ├── markdownSanitizer.ts (+ .test.ts)
│   │   └── svgChartExporter.ts
│   ├── store/               # useDataStore.ts（轻量级元数据与 UI 偏好）
│   ├── types/               # index / domain / process / report / ipc 严格类型定义
│   ├── views/               # DataSourceView / ConvertView / ChartView / ProcessView / ReportView
│   ├── App.tsx
│   ├── index.css            # Tailwind CSS 4 入口与 Light / Dark 语义 Token
│   └── main.tsx             # MemoryRouter 与 AG Grid Community 模块注册
├── src-tauri/
│   ├── capabilities/        # default.json 极小权限声明（仅 core:default）
│   ├── resources/fonts/     # 9 个完整版 SIL OFL-1.1 静态字体文件与 4 份 OFL-1.1 许可证原文
│   ├── src/
│   │   ├── commands/        # 7 大功能域共 44 个 Tauri IPC 命令处理器
│   │   ├── engine/          # DuckDB 2.0.1 LTS 单写多读池、15 个 VScalar UDF、40% 内存换算、打开失败四分类与事务迁移
│   │   ├── export/          # 流式 XLSX / CSV / JSON / XML / YAML / SQL 与仅用内置字体的 Typst 矢量 PDF 沙箱引擎
│   │   ├── import/          # BoundedZipReader、5 级编码探测、ECMA-376 numfmt、表头规整、15 格式解析器与 parity_tests.rs
│   │   ├── ops/             # 数值日期核心、受控编辑 cell_edits.rs、清洗脱敏、27 函数 AST、11 类体检、透视下钻、步骤与对比关联
│   │   ├── error.rs / logging.rs / security.rs / tasks.rs / types.rs / lib.rs
│   │   ├── integration_tests.rs / perf_sla_tests.rs
│   ├── Cargo.toml / Cargo.lock
│   ├── deny.toml
│   └── tauri.conf.json
├── docs/
│   ├── SRS.md               # V1.0 产品需求规格与性能/安全/许可证基线
│   └── SDD.md               # V1.0 系统架构、版本锁定矩阵、三通道模型、44 个 IPC 契约与 ADR-01~13
├── sample-data/             # 合成示例数据、edge-cases、excel-reference 与 23 份 import-corpus 语料
└── scripts/                 # check-npm-licenses.mjs、check-raw-value-guard.py 与真值/语料生成脚本
```

---

## 权威规格文档

- 产品需求规格说明书：[`docs/SRS.md`](docs/SRS.md)
- 软件架构与详细设计说明书：[`docs/SDD.md`](docs/SDD.md)
