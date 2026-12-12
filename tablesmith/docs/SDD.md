# 表匠（Tablesmith）软件设计说明书（SDD）

| 文档属性 | 工程规格内容 |
| :--- | :--- |
| 产品名称 | 表匠（`Tablesmith`，应用唯一标识符 `com.zhanglx.tablesmith`） |
| 软件版本 | `V1.0.0`（首发正式版全量架构与工程设计基线，Single Source of Truth） |
| 架构模式 | Tauri 2 原生桌面壳层 + Rust 受信任分析内核 + 嵌入式 DuckDB 三通道列式存储 + 嵌入式 Typst 矢量排版器 + React 19 薄表现层 |
| 目标平台 | Windows 10（1809+）/ 11 `x86_64`（WebView2 Evergreen）、macOS 13.3+ Apple Silicon `aarch64-apple-darwin`（Safari 16.4+ WKWebView） |
| 目标读者 | Rust 后端工程师、前端研发工程师、系统架构师、安全评审工程师、QA 自动化工程师、AI 研发代理 |
| 配套需求基线 | 业务规则、功能边界、性能 SLA 与安全合规指标见 [`SRS.md`](SRS.md)；本地运行指引见 [`../README.md`](../README.md) |

---

## 1. 总体架构、目录拓扑与全量组件版本锁定清单

### 1.1 四层单向依赖总体架构与进程线程模型

表匠采用 **“薄前端渲染交互 + 重后端本地列式计算”** 四层单向依赖架构。WebView 渲染进程严格限制为非受信表现层，仅持有轻量工作区元数据、当前可视窗口的 `200` 行分页数据块（上限缓存 `25` 块）与局部表单状态；所有磁盘文件访问、安全门禁校验、百万行存储索引、向量化排序筛选、11 类数据体检、白名单 AST 表达式编译求值、多值透视下钻、百万行跨表对比关联、6 种结构化格式流式写出以及多页矢量 PDF 编译均在受信任的 Rust 原生进程内完成。

```mermaid
flowchart TD
    subgraph L1["L1 表现层 — React 19.3 + Tailwind CSS 4.3 (WebView 非受信渲染进程)"]
        Shell["AppShell / Sidebar / SheetTabs / StatusBar / GlobalToast / ShortcutRouter"]
        V1["DataSourceView (AG Grid 37.0 infinite 虚拟表 + Theming API + 搜索条 + 框选复制 + 体检/纠错抽屉)"]
        V2["ConvertView (5格式双向互转 + SQL建表导出 + 多工作表打包 .xlsx)"]
        V3["ChartView (ECharts 6.1 6大图型 + 双轴组合 + 8套色板 + 3px光晕标签 + SVG/2xPNG)"]
        V4["ProcessView (清洗/脱敏/复合筛选/AST表达式/四象限多值透视下钻/对比JOIN/Recipe流水线)"]
        V5["ReportView (6类模块编排 + 黑体/宋体选择器 + A4纵横向实时预览 + 矢量PDF导出 + 原生打印)"]
    end

    subgraph L2["L2 前端状态与通信适配层 — TypeScript 7.0 Strict"]
        Store["useDataStore (Zustand 5.1: 元数据 / 激活索引 / 外观主题 / 缩放密度 / Toast)"]
        Ipc["Typed IPC Client (44 个强类型 invoke + Channel<TaskProgressPayload> 进度流 + AppError 解包)"]
        Worker["Spreadsheet Fallback Worker (SheetJS 0.20.3 沙箱: 仅处理异常二进制容器兜底与 xls/xlsb 稀疏公式提取)"]
    end

    subgraph L3["L3 受信任核心引擎层 — Rust 1.100.1 Edition 2024 (Tokio 多线程运行时 + 单实例守卫 + DuckDB 向量化线程池)"]
        Cmd["commands/ (44 个强类型 IPC 入口 / 读取授权表与导出目录白名单守卫 / TaskRegistry 取消协调器)"]
        Ingest["import/ (15格式+剪贴板保真解析 / ZIP解压限流 / ECMA-376数字格式器 / 表头与多块规整器)"]
        Engine["engine/ (DuckDB 2.0.1 LTS 单写多读池 / 打开失败四分类与事务迁移 / 40%物理内存动态配额 / 15个VScalar UDF)"]
        Ops["ops/ (11类向量化体检 / 27函数AST编译器 / 清洗脱敏 / 多值透视与下钻 / 基准对比与4类JOIN)"]
        Export["export/ (rust_xlsxwriter 常量内存写出 / CSV/JSON/XML/YAML/SQL 流式器 / 沙箱 Typst 0.15.1 + 9个内置静态字体)"]
        Diag["logging & security (AuthorizedReadRegistry / PathBuf 符号链接规范化 / 防覆盖递增 / 5MB×3 脱敏滚动日志)"]
    end

    subgraph L4["L4 本地操作系统与持久化层 (100% 离线零外联)"]
        AppDir["$APPDATA/com.zhanglx.tablesmith/ (workspace.duckdb + .bak备份 + tmp/ 外部溢写 + logs/ 脱敏日志)"]
        UserFS["系统受控文件域 (Rust 原生对话框/拖放授权只读输入源 + 授权导出目录白名单)"]
    end

    L1 --> Store
    L1 --> Ipc
    L2 --> Worker
    Ipc <-->|"Tauri 2.13 IPC (JSON / Uint8Array Binary / Channel Stream)"| Cmd
    Cmd --> Ingest
    Cmd --> Engine
    Cmd --> Ops
    Cmd --> Export
    Cmd --> Diag
    Ingest --> Engine
    Ops --> Engine
    Export --> Engine
    Engine <--> AppDir
    Ingest -->|"经 AuthorizedReadRegistry 核验的共享只读句柄"| UserFS
    Export -->|"临时文件+原子重命名防覆盖"| UserFS
```

**运行时线程分工**：
1. **原生主线程（Main Window Thread）**：仅负责操作系统窗口事件循环、原生菜单/文件对话框调度与 WebView 宿主桥接，严禁执行任何文件 I/O 或数据库查询。
2. **Tokio 异步任务池（`tokio::runtime`）**：接收前端异步 `invoke` 请求，通过 `tokio::task::spawn_blocking` 将 CPU/磁盘密集型解析、查询与排版任务投递至受控阻塞工作线程，同时通过 `tauri::ipc::Channel` 向前端实时推送阶段与行数进度。
3. **DuckDB 内部向量化线程池**：限制线程数为 `clamp(逻辑核数, 2, 8)`，对百万行扫描、分组聚合与连接运算执行 SIMD 列式并行加速。
4. **前端受限 Web Worker（`spreadsheetFallback.worker.ts`）**：按需懒启动，仅当遇到极少数非标准 `.ods` 或需提取 BIFF `.xls`/`.xlsb` 稀疏公式时在独立线程运行，用毕空闲 `30 秒` 自动销毁释放内存。

---

### 1.2 全量源码目录拓扑与模块职责矩阵

```text
disktopApp/
├── .github/workflows/
│   ├── ci.yml                              # Push/PR 门禁：版本与编码、npm/cargo-deny 许可、Gitleaks 8.30.1、Windows+macOS arm64 构建单测
│   ├── security-audit.yml                  # 每周定时与手动触发：cargo deny check advisories + npm audit --omit=dev
│   └── release.yml                         # 预跑完整门禁后构建 Windows x64 (NSIS/MSI/便携包) 与 macOS arm64 DMG 草稿 Release
├── AGENTS.md                               # 项目工程规范、架构边界与 §16 本机资源及磁盘安全约束
├── rust-toolchain.toml                     # 仓库级 Rust 编译器精确锁定（1.100.1，含 clippy 与 rustfmt）
├── tools/
│   ├── dev-preflight.ps1                   # 重负载构建/测试前置磁盘空间、Cargo target 体积、内存与进程冲突预检脚本
│   ├── lib/desktop-app.cjs                 # 真实桌面二进制启动器（本地 puppeteer 解析、双环境变量 E2E 授权与 PID 进程回收）
│   ├── run-all-e2e.cjs                     # npm run verify:e2e 入口：串行执行全部 10 个桌面 WebView2 E2E 套件
│   ├── verify-ui.cjs                       # npm run verify:ui 入口：5 大 P0 场景明暗双模式（10 张截图）像素与对比度回归
│   ├── verify-import-e2e.cjs               # 15 格式保真导入与安全门禁 E2E
│   ├── verify-corpus-e2e.cjs               # 23 份异构难点语料端到端对拍 E2E
│   ├── verify-display-e2e.cjs              # ECMA-376 显示格式与原始值切换 E2E
│   ├── verify-formulas-e2e.cjs             # 公式角标、只读公式栏与缓存提示 E2E
│   ├── verify-health-e2e.cjs               # 11 类只读体检定位与一键转清洗步骤 E2E
│   ├── verify-steps-e2e.cjs                # 14 类加工步骤链、27 函数 AST 预览、导出与跨表原子重放 E2E
│   ├── verify-pivot-drill-e2e.cjs          # 四象限多值透视、总计隔离与双击源明细下钻 E2E
│   ├── verify-compare-e2e.cjs              # 基准/对比差异、4 类 JOIN 双模式与多表 Union E2E
│   ├── verify-ergonomics-e2e.cjs           # 快捷键焦点仲裁、表内搜索、框选 TSV 复制与缩放密度 E2E
│   └── verify-v1-report-edit-e2e.cjs       # 受控编辑三态审计、多页矢量 PDF 字体选择与冷启动耗时 E2E
└── tablesmith/
    ├── .nvmrc                              # Node.js LTS 精确版本锁定（26.15.0）
    ├── package.json / package-lock.json    # 精确版本锁定（无 ^/~）、engines 约束与 preflight/verify:ui/verify:e2e/perf 脚本
    ├── tsconfig.json / vite.config.ts      # TypeScript 7.0 严格编译与 Vite 8 + @tailwindcss/vite 4.3 构建配置
    ├── docs/
    │   ├── SRS.md                          # V1.0.0 全量软件需求规格说明书
    │   └── SDD.md                          # V1.0.0 全量软件设计说明书
    ├── sample-data/                        # 100% 合成脱敏样例、edge-cases/、excel-reference/ 与 import-corpus/ 23 份难点语料
    ├── scripts/
    │   ├── check-npm-licenses.mjs          # 前端依赖精确版本锁定与开源许可证白名单门禁
    │   ├── check-raw-value-guard.py        # 原始值红线四类故障注入变异测试守卫
    │   └── excel-*.ps1 / generate-*.py     # 桌面 Excel COM 真值快照与合成测试语料生成脚本
    ├── src/                                # 前端工程（TypeScript 7.0 Strict，零 any）
    │   ├── main.tsx                        # React 19 根挂载入口、MemoryRouter 与 AG Grid Community 模块注册
    │   ├── App.tsx                         # 桌面四区壳层、路由容器、全局拖放遮罩与快捷键挂载
    │   ├── index.css                       # Tailwind CSS 4 @import 入口与明暗语义 CSS Tokens
    │   ├── vite-env.d.ts                   # Vite 客户端静态类型声明
    │   ├── types/
    │   │   ├── index.ts                    # 统一类型导出桶
    │   │   ├── domain.ts                   # 工作区、数据源、工作表、分页、统计与偏好类型
    │   │   ├── ipc.ts                      # 44 个 IPC 命令请求/响应、文件选择用途、进度流与 AppError 契约
    │   │   ├── process.ts                  # 14 类 RecipeStep、体检、多值透视、下钻、对比与 JOIN 契约
    │   │   └── report.ts                   # 图表查询配置、8 套色板、ReportFontFamily 与 6 类报表模块规格契约
    │   ├── ipc/
    │   │   ├── client.ts                   # 44 个强类型 invoke 封装、二进制传输与结构化错误解包
    │   │   └── progress.ts                 # Channel<TaskProgressPayload> 进度订阅与 taskId 生成器
    │   ├── store/
    │   │   └── useDataStore.ts             # Zustand 全局轻量元数据、激活索引、外观主题、缩放与 Toast
    │   ├── hooks/
    │   │   ├── useWorkspaceInit.ts         # 启动恢复工作区快照与系统深浅色联动监听
    │   │   ├── useFileImport.ts            # Rust 托管对话框（pick_open_files）/原生拖放/剪贴板三入口导入与取消控制
    │   │   ├── useCancelableTask.ts        # 组件卸载与视图切换自动触发 cancel_task 的生命周期 Hook
    │   │   ├── useCancelableTask.test.tsx  # 任务取消生命周期单元测试
    │   │   ├── useGlobalShortcuts.ts       # 全站快捷键焦点仲裁分发器（严格遵循 SRS §4.4）
    │   │   └── useGlobalShortcuts.test.ts  # 快捷键焦点优先级与 Esc 栈仲裁单元测试
    │   ├── services/
    │   │   ├── fallback/
    │   │   │   ├── spreadsheetFallback.worker.ts # SheetJS 0.20.3 隔离解析与 50,000 行分片发送器
    │   │   │   └── fallbackClient.ts       # Worker 懒加载、取消中断与空闲自动回收管理
    │   │   ├── chartOptionBuilder.ts       # ECharts 6.1 6 大图型 Option 纯函数构造、8 套色板与 3px 光晕计算
    │   │   ├── chartOptionBuilder.test.ts  # 图表色板、缺失值 null 断点与双轴配置单元测试
    │   │   ├── svgChartExporter.ts         # 离屏 SVG 渲染提取与即时 dispose 零泄漏封装
    │   │   ├── markdownSanitizer.ts        # 报告预览受限安全 Markdown 词法解析器（零 HTML 注入）
    │   │   └── markdownSanitizer.test.ts   # Markdown XSS 剥离与语法边界单元测试
    │   ├── components/
    │   │   ├── layout/                     # Sidebar.tsx、TopContextBar.tsx、BottomStatusBar.tsx
    │   │   ├── grid/                       # VirtualDataGrid.tsx（AG Grid 37 Theming API）、FormulaBar.tsx、FloatingSearchBar.tsx、ColumnFilterPopover.tsx
    │   │   ├── drawers/                    # HealthCheckDrawer.tsx、CellEditAuditDrawer.tsx
    │   │   ├── modals/                     # ExportModal.tsx、PivotDrillModal.tsx、RecentHistoryModal.tsx
    │   │   └── common/                     # ConfirmDialog.tsx、EmptyDataState.tsx、GlobalToast.tsx、TaskProgressBanner.tsx
    │   └── views/
    │       ├── DataSourceView.tsx          # `/` 数据源虚拟看表、搜索、选区复制、体检与受控纠错视图
    │       ├── ConvertView.tsx             # `/convert` 5 格式互转、SQL 建表导出与多表打包视图
    │       ├── ChartView.tsx               # `/chart` 交互图表探索、双轴配置与高清 PNG/SVG 导出视图
    │       ├── ProcessView.tsx             # `/process` 清洗、筛选、AST 公式、多值透视、对比关联与 Recipe 视图
    │       └── ReportView.tsx              # `/report` 6 类模块编排、黑体/宋体选择、A4 分页预览与矢量 PDF 导出视图
    └── src-tauri/                          # Rust 受信任后端核心（Edition 2024）
        ├── build.rs                        # tauri_build 编译钩子
        ├── Cargo.toml / Cargo.lock         # 精确依赖、unsafe_code = "deny" lint 门禁与精简 dev debuginfo 配置
        ├── deny.toml                       # cargo-deny 许可证白名单、禁用包黑名单与上游传递通告审计台账
        ├── tauri.conf.json                 # 窗口规格、严格 CSP、应用图标清单与 macOS 13.3+ 最低系统要求
        ├── capabilities/
        │   └── default.json                # Tauri 2 极小权限基线（仅保留 core:default，前端零文件/对话框直接权限）
        ├── resources/
        │   └── fonts/                      # 9 个完整版官方静态字体文件（Noto Sans/Serif SC、Inter、Source Serif 4、JetBrains Mono）+ 4 份 OFL-1.1 许可证原文
        └── src/
            ├── main.rs                     # Windows GUI 子系统入口 (#![windows_subsystem = "windows"])
            ├── lib.rs                      # 单实例守卫、打包字体目录绑定、DuckDB 分类挂载/弹窗保护、DragDrop 授权登记与 44 个命令注册
            ├── types.rs                    # 全栈跨端强类型契约结构体与枚举（与 src/types/*.ts 一一对称）
            ├── error.rs                    # AppError / AppErrorCode 统一错误模型与 serde 序列化
            ├── logging.rs                  # 5MB × 3 本地环形脱敏诊断日志器（严禁输出业务行数据）
            ├── security.rs                 # AuthorizedReadRegistry 读取侧路径登记核验、导出目录白名单、防符号链接逃逸与防覆盖递增
            ├── tasks.rs                    # TaskRegistry、CancellationToken、InterruptHandle 与预取消表
            ├── integration_tests.rs        # 跨模块集成测试、Excel COM 真值对拍、12 类红队载荷与 PDF 生僻字内嵌单测
            ├── perf_sla_tests.rs           # 百万行 PERF-02 ~ PERF-15 Release 基准压测套件（#[ignore]，由 npm run perf 触发）
            ├── commands/                   # 按 7 大功能域拆分的 IPC 入参校验与路由层
            │   ├── mod.rs                  # AppState（DbPool + TaskRegistry + AuthorizedReadRegistry + FallbackSessions）
            │   ├── workspace.rs            # 工作区初始化、切换、移除数据源与空间整理
            │   ├── import.rs               # 原生文件选择授权（pick_open_files）、文件/剪贴板导入、分片兜底与稀疏公式补写
            │   ├── query.rs                # 虚拟分页、列去重值、表内搜索与选区 TSV 复制快算
            │   ├── health_edit.rs          # 11 类只读体检与受控编辑覆写六命令
            │   ├── process.rs              # AST 预览、单步执行、Recipe 授权读取与重放、透视下钻与转存工作表
            │   ├── compare_chart.rs        # 基准/对比差异、4 类 JOIN/Union、图表聚合与 KPI 指标查询
            │   └── export.rs               # 原生目录授权、6 格式流式导出、矢量 PDF 导出/打印与目录定位
            ├── import/                     # 多源保真解析子系统
            │   ├── mod.rs                  # 多源导入分发入口与稀疏公式回填编排
            │   ├── detector.rs             # 扩展名白名单、魔数嗅探、加密头识别与 5 级编码探测
            │   ├── bounded_io.rs           # 文件大小门禁、Windows 共享只读打开与 ZIP 解压比限流读取器
            │   ├── excel.rs                # calamine 0.40 网格读取 + OOXML 样式/公式/calcPr + quick-xml 0.42 容错 HTML 表解析
            │   ├── numfmt.rs               # ECMA-376 四段式数字格式与中文内置日期格式渲染引擎
            │   ├── delimited.rs            # CSV/TSV/剪贴板流式解析（sep=、混合换行、="001" 保护）
            │   ├── json_stream.rs          # 保真数字字面量与键序的流式 JSON/JSONL 解析器（512 层上限）
            │   ├── yaml_safe.rs            # saphyr-parser failsafe 标量保真与别名节点预算限流器
            │   ├── xml_xsd.rs              # quick-xml 0.42 禁 XXE/DTD 预算限流解析与 XSD 5 表结构化器
            │   ├── normalize.rs            # 真实表头打分、多级合并拼接、纵向填充、一表多块拆分与列画像
            │   └── parity_tests.rs         # 23 份难点语料、25 万+单元格 Excel Value2 与 Range.Text 真值对拍单测
            ├── engine/                     # DuckDB 存储与参数化查询内核
            │   ├── mod.rs                  # 存储引擎模块导出
            │   ├── pool.rs                 # 单专用写连接 + try_clone 读池、15 个 VScalar UDF（唯一受控 unsafe 模块）、40% 内存换算与打开失败四分类迁移
            │   ├── schema.rs               # 元数据表、三通道表 DDL 生成器与 WORKSPACE_MIGRATIONS 有序迁移注册表
            │   ├── ingest.rs               # Appender 10,000 行分批事务写入与取消检查
            │   └── query_builder.rs        # 参数化筛选/排序/覆写 COALESCE 叠加/搜索/选区 FSUM 生成器
            ├── ops/                        # 核心业务计算引擎
            │   ├── mod.rs                  # 业务算子模块导出
            │   ├── numeric_date.rs         # 统一财务数值解析器 parseNumericCell 与公历日期解析器
            │   ├── cell_edits.rs           # 受控单元格编辑三态（active/undone/discarded）事务与未提交步骤链联动重放
            │   ├── clean_mask.rs           # 9 类清洗算子、5 类脱敏与关联 display/formula 同步擦除
            │   ├── expr_ast.rs             # 词法/递归下降语法/27 函数白名单校验与参数化 SQL 编译器
            │   ├── health.rs               # 11 类只读数据体检向量化扫描器与报表小标题行豁免掩码
            │   ├── pivot.rs                # 四象限多值透视聚合、__is_total_row 标记与确定性下钻引擎
            │   ├── recipe.rs               # Recipe v1 JSON 校验与全链静态列名演化预检器
            │   └── compare_join.rs         # 基准/对比窗口去重 FULL JOIN、4 类 JOIN 双模式与多表 Union
            └── export/                     # 流式无损导出与矢量排版子系统
                ├── mod.rs                  # 导出模块统一入口
                ├── xlsx_writer.rs          # rust_xlsxwriter constant_memory 单表/多表流式保真写出器
                ├── text_writers.rs         # CSV / JSON / XML / YAML / SQL(含 DDL) 流式缓冲写出器
                └── pdf_typst.rs            # 沙箱化 SandboxedReportWorld、打包静态字体加载器、黑体/宋体排版链与矢量 PDF 编译器
```

### 1.3 分层依赖铁律

1. **单向无环调用**：严格遵循 `views → components/hooks/store → ipc → commands → import/ops/export → engine`。底层 `engine` 与 `ops` 模块不反向依赖 Tauri 窗口对象，保证核心算法 100% 可脱离 GUI 在纯 `cargo test` 下高速单测。
2. **单一解析与计算真值源**：所有文件解析、剪贴板表格解析、数值/日期判定、筛选排序、清洗、表达式与透视全部收敛在 Rust 内核实现，前端不重复维护第二套 CSV/JSON/XML/YAML 解析器或前端全表聚合逻辑，从根源消除前后端口径漂移。
3. **零双轨遗留**：全栈严格按 `V1.0.0` 单一正式架构实现，不引入浏览器环境嗅探分支、IndexedDB 全表缓存分支或位图截图导出 PDF 分支。

---

### 1.4 全量技术栈与核心组件版本锁定清单（Pinned Component Matrix）

本节锁定全工程编译环境、后端 Crate、前端 NPM 包、内置静态字体与安全测试工具的精确版本、启用特性（Features）与开源许可证。工程 `rust-toolchain.toml`、`tablesmith/.nvmrc`、`Cargo.toml`、`Cargo.lock`、`package.json` 与 `package-lock.json` 必须与此清单保持严格一致；全部直接依赖均锁定各自官方发布源最新稳定版本。

#### 表 1.4-A：编译工具链、引擎基线与系统运行环境锁定清单

| 环境组件 | 精确锁定版本 | 选型依据、官方来源与兼容性约束 |
| :--- | :--- | :--- |
| **Rust 编译器与工具链** | `1.100.1`（`rust-toolchain.toml`，组件含 `clippy`、`rustfmt`，Edition `2024`） | 锁定官方稳定通道精确补丁版本（来源：https://static.rust-lang.org/dist/channel-rust-stable.toml ）；`Cargo.toml` 同步声明 `rust-version = "1.100"` 与 `edition = "2024"`，本地与 CI 统一由 `rustup` 自动读取激活 |
| **Node.js 与 npm** | `26.15.0`（`Lithium` LTS，`tablesmith/.nvmrc`），npm `11.21.3` | 依据 https://nodejs.org/dist/index.json 选择最新活跃 LTS 大版本（`v26.x`）最新补丁；`package.json` `engines` 限定 `"node": ">=26.0.0 <27.0.0"`、`"npm": ">=11.0.0 <12.0.0"` |
| **DuckDB 嵌入式内核** | **DuckDB `2.0.1` LTS**（对应 Rust Crate `duckdb = "1.20001.0"`） | 依据官方发布日历与 LTS 生命周期策略（https://duckdb.org/docs/stable/dev/release_calendar 及 https://github.com/duckdb/duckdb/releases/tag/v2.0.1 ），`DuckDB 1.4 LTS` 已于 2026-11-17 结束支持，现行活跃 LTS 线为 `DuckDB 2.0 LTS`（至少支持至 2027 年 10 月），最新补丁为 `2.0.1`。按 `duckdb-rs` 的 `1.MAJOR_MINOR_PATCH` 编码规则（`2 × 10000 + 0 × 100 + 1 = 20001`）精确换算为 `1.20001.0` |
| **Windows C/C++ 工具链** | `MSVC 19.40+`（Visual Studio 2022 v17.10+ Build Tools）+ Windows 11 SDK `10.0.22621.0+` | 编译 `duckdb` 静态内嵌 C++ 引擎与 Windows `x86_64-pc-windows-msvc` 原生 API 链接必需 |
| **macOS 编译工具链** | `Xcode Command Line Tools 16+`（Apple Clang `16+`，仅构建 `aarch64-apple-darwin`）+ 本地开发预检 `pwsh 7.6+` | 仅构建 Apple Silicon 原生包，最低系统版本 `macOS 13.3 Ventura`（`tauri.conf.json` `bundle.macOS.minimumSystemVersion = "13.3"`）；macOS 本地运行 `npm run preflight` 需安装 PowerShell 7（`brew install --cask powershell`） |
| **系统内置 WebView 内核** | Windows：Edge `WebView2 Evergreen Runtime`（`120.0+`）；macOS：`WKWebView`（`Safari 16.4+`，随 macOS 13.3+ 内置） | 与 `vite.config.ts` `build.target: ["chrome120", "edge120", "safari16.4"]` 严格对齐；免打包 Chromium 内核，保持含完整静态字体的安装包体积控制在预算上限内（Windows NSIS `≤ 57 MB`、MSI `≤ 74 MB`、便携 `.zip` `≤ 74 MB`；macOS Apple Silicon `.dmg` `≤ 75 MB`，均按 `ceil(实测 MiB × 1.15)` 锁定） |
| **本地验证与真值对拍环境** | PowerShell `pwsh 7.6+`；Python `3.11+`（仅开发/测试在 `target/venv` 隔离环境使用，不打入安装包）；Microsoft Excel `2021 / Microsoft 365`（Windows 简体中文 `zh-CN` 区域设置） | `pwsh` 驱动本地 `zh-CN` 区域桌面 Excel COM 生成受控 JSON 真值快照入库，使无 Office 的 GitHub Actions Runner 亦可直接执行逐格零偏差对拍单测 |

#### 表 1.4-B：Rust 后端直接依赖精确版本锁定清单（`src-tauri/Cargo.toml`）

| Crate 名称 | 精确锁定版本 | 显式启用 Features（禁用冗余默认项） | 开源许可证 | 核心工程职责与 Feature 必要性核验 |
| :--- | :--- | :--- | :---: | :--- |
| `tauri` | `2.13.0` | `features = []`（启用框架默认核心窗口与 Wry 宿主） | MIT OR Apache-2.0 | 桌面窗口宿主、原生 `DragDrop` 窗口事件捕获、强类型 IPC 与二进制/流式通道 |
| `tauri-build` | `2.8.0` | `features = []` | MIT OR Apache-2.0 | `[build-dependencies]` 编译期资源打包、图标嵌入与权限 Schema 生成 |
| `tauri-plugin-dialog` | `2.9.0` | `default` | MIT OR Apache-2.0 | 仅在受信任 Rust 侧调用原生文件打开框、目录选择框与启动错误阻塞弹窗（前端不安装对应 JS 包） |
| `tauri-plugin-single-instance` | `2.5.5` | `default` | MIT OR Apache-2.0 | 单实例运行守卫：二次启动时自动还原聚焦已有 `main` 窗口并退出新进程 |
| `duckdb` | `1.20001.0` | `["bundled", "vscalar", "json"]` | MIT | 静态内嵌 DuckDB `2.0.1 LTS` 列式引擎；3 个 Feature 全部经源码核验必需：`bundled` 静态编译 C++ 内核，`vscalar` 注册 `engine/pool.rs` 全部 15 个向量化标量函数，`json` 在 `enable_external_access = false` 离线锁下静态提供 `engine/schema.rs` 元数据表所需的 `JSON` 列类型 |
| `tokio` | `1.54.2` | `["rt-multi-thread", "sync", "time", "macros"]` | MIT | 异步任务调度、阻塞线程池隔离与连接互斥并发控制 |
| `tokio-util` | `0.7.20` | `["rt"]` | MIT | 提供线程安全层级 `CancellationToken` 实现毫秒级任务取消 |
| `calamine` | `0.40.0` | `["dates"]` | MIT | 纯 Rust 高速读取 `.xlsx` / `.xlsm` / `.xlsb` / `.xls` / `.ods` 单元格与合并范围 |
| `rust_xlsxwriter` | `0.105.0` | `["constant_memory", "zlib"]` | MIT OR Apache-2.0 | O(1) 常量内存流式写出单工作表及多工作表打包 `.xlsx` |
| `csv` | `1.4.0` | `default` | Unlicense OR MIT | RFC 4180 标准流式 CSV/TSV 读写基础组件 |
| `quick-xml` | `0.42.0` | `default` | MIT | 流式解析/写出 XML、XSD、提取 OOXML 样式/公式，并以容错模式解析伪 HTML `.xls` 与剪贴板 HTML `<table>` |
| `saphyr-parser` | `0.4.1` | `default` | MIT OR Apache-2.0 | YAML 1.2 事件流解析器，支撑 `failsafe` 标量原文保留与别名展开计数熔断 |
| `encoding_rs` | `0.8.44` | `default` | Apache-2.0 OR MIT | 高性能 UTF-8 / UTF-16 LE/BE / GB18030 流式字符集解码 |
| `codepage` | `0.1.3` | `default` | MIT OR Apache-2.0 | OLE2 BIFF `.xls` 代码页编号至 `encoding_rs` 映射 |
| `zip` | `9.9.0` | `default-features = false, features = ["deflate"]` | MIT | OOXML / ODS 压缩包读取与解压字节流上限包裹校验 |
| `cfb` | `0.17.0` | `default` | MIT | OLE2 复合文档容器解析与加密流（`EncryptedPackage`）前置识别 |
| `typst` | `0.15.1` | `default` | Apache-2.0 | 本地嵌入式多页排版编译器核心 |
| `typst-pdf` | `0.15.1` | `default` | Apache-2.0 | 将编译后的 Typst 文档树无损输出为原生矢量 PDF 1.7 字节流 |
| `typst-kit` | `0.15.1` | `default-features = false, features = ["scan-fonts"]` | Apache-2.0 | 仅保留 `scan-fonts` 扫描应用打包 `resources/fonts/` 目录，彻底剔除 `embed-fonts` 内置西文字体、系统字体回退与网络包下载器 |
| `serde` | `1.0.230` | `["derive"]` | MIT OR Apache-2.0 | 跨端数据结构强类型序列化与反序列化 |
| `serde_json` | `1.0.157` | `["raw_value", "preserve_order"]` | MIT OR Apache-2.0 | 保真保留任意精度数字原文与 JSON 对象键出现顺序 |
| `ryu` | `1.0.23` | `default` | Apache-2.0 OR BSL-1.0 | IEEE-754 双精度最短精确无损十进制字符串格式化 |
| `thiserror` | `2.0.21` | `default` | MIT OR Apache-2.0 | 零样板定义领域 `AppError` 枚举与错误源链转换 |
| `chrono` | `0.4.46` | `default-features = false, features = ["std", "clock"]` | MIT OR Apache-2.0 | 无闰年偏差公历日期计算、1900/1904 序列转换与 `DATEDIFF` 运算 |
| `sha2` | `0.11.3` | `default` | MIT OR Apache-2.0 | 计算源文件路径 SHA-256 脱敏摘要 |
| `uuid` | `1.29.3` | `["v4", "fast-rng"]` | Apache-2.0 OR MIT | 生成不可预测的 128 位十六进制物理表标识符（`[0-9a-f]{32}`） |

#### 表 1.4-C：前端依赖、QA 工具链与内置静态字体精确清单（`package.json` 及 `resources/fonts/`）

| 包名 / 资源名 | 精确锁定版本 | 分类 | 开源许可证 | 核心工程职责、官方来源与完整性摘要 |
| :--- | :--- | :---: | :---: | :--- |
| `react` / `react-dom` | `19.3.1` / `19.3.1` | Runtime | MIT | 函数式 UI 渲染引擎（严格并发安全与纯函数渲染） |
| `@types/react` / `@types/react-dom` | `19.3.3` / `19.3.0` | Dev | MIT | React 19 官方静态类型定义包 |
| `react-router-dom` | `7.18.7` | Runtime | MIT | 客户端内存路由（`MemoryRouter`）驱动 5 大视图切换 |
| `zustand` | `5.1.0` | Runtime | MIT | 全局轻量元数据与界面偏好状态库 |
| `ag-grid-community` | `37.0.0` | Runtime | MIT | 社区版高性能数据网格内核（`infinite` 虚拟滚动 + Theming API `themeQuartz`） |
| `ag-grid-react` | `37.0.0` | Runtime | MIT | AG Grid 官方 React 渲染桥接层（与 `ag-grid-community` 精确同版本 `37.0.0`） |
| `@ag-grid-community/locale` | `37.0.0` | Runtime | MIT | 简体中文官方本地化词条包（三包严格锁定同版本 `37.0.0`） |
| `echarts` | `6.1.0` | Runtime | Apache-2.0 | Canvas 交互图表、8 套色板、3px 光晕标签、2x PNG 及离屏矢量 SVG 渲染引擎 |
| `lucide-react` | `1.91.0` | Runtime | ISC | 统一视觉字重的线性矢量图标集（按需 Tree-shaking） |
| `xlsx`（SheetJS CE） | `0.20.3` | Runtime | Apache-2.0 | 锁定官方 CDN tarball（https://cdn.sheetjs.com/xlsx-0.20.3/xlsx-0.20.3.tgz ）+ `package-lock.json` SHA-512 校验，仅限在隔离 Worker 内用于罕见容器兜底与 `xls`/`xlsb` 稀疏公式补读 |
| `@tauri-apps/api` | `2.13.0` | Runtime | Apache-2.0 OR MIT | 前端 Tauri 核心 IPC 接口（与后端 `tauri 2.13.0` 配套；前端零 `@tauri-apps/plugin-*` 依赖） |
| `@tauri-apps/cli` | `2.13.0` | Dev | Apache-2.0 OR MIT | 桌面开发联调与跨平台安装包构建 CLI |
| `typescript` | `7.0.2` | Dev | Apache-2.0 | 静态类型编译器（开启 `strict`、`noUncheckedIndexedAccess`、`noUnusedLocals`） |
| `vite` / `@vitejs/plugin-react` | `8.4.2` / `6.3.1` | Dev | MIT | 前端模块构建与按路由代码分割（`build.target: ["chrome120", "edge120", "safari16.4"]`） |
| `tailwindcss` / `@tailwindcss/vite` | `4.3.5` / `4.3.5` | Dev | MIT | Tailwind CSS 4 原生 Vite 插件构建与 CSS Token 主题映射（无需冗余 `postcss` / `autoprefixer`） |
| `vitest` / `jsdom` | `5.1.2` / `31.2.0` | Dev | MIT | 前端单元、Hook 生命周期与跨端契约测试运行环境（`--maxWorkers=50%`） |
| `puppeteer` | `26.1.0` | Dev | Apache-2.0 | 项目本地 `tablesmith/node_modules` 解析，驱动 `tools/verify-ui.cjs` 与 10 个 `verify-*-e2e.cjs` 连接真实 WebView2 桌面进程验收 |
| `pypdf` / `pdfplumber` | `7.3.1` / `0.11.11` | Python QA | BSD-3-Clause / MIT | 在仓库 ignored `target/venv` 中校验生成 PDF 的内嵌字体名、中文与 GB18030 生僻字提取及跨页重复表头 |
| `cargo-deny` | `0.22.3` | CI Gate | MIT OR Apache-2.0 | 审计 Rust 依赖树许可证白名单、禁用包黑名单、Registry 来源与 RustSec 安全通告 |
| `gitleaks` | `8.30.1` | Security Gate | MIT | 本地与 CI 官方二进制（校验 SHA-256）全仓与 Git 历史密钥扫描门禁（`--redact=100`） |
| `NotoSansSC-Regular.otf` | `Sans2.004` | Bundled Font | SIL OFL-1.1 | 思源黑体简体中文完整版常规静态字重（`31,036` 字形 / `30,890` 码位，`8,331,336` B）；来源：https://github.com/notofonts/noto-cjk/releases/download/Sans2.004/09_NotoSansCJKsc.zip ；SHA-256：`faa6c9df652116dde789d351359f3d7e5d2285a2b2a1f04a2d7244df706d5ea9` |
| `NotoSansSC-Bold.otf` | `Sans2.004` | Bundled Font | SIL OFL-1.1 | 思源黑体简体中文完整版粗体静态字重（`31,036` 字形 / `30,890` 码位，`8,543,168` B）；来源同上；SHA-256：`c6cb5a93abaa9edc8ee7463b7ebb7f42d618d40e6ed2f7a5371c97b0b64767c0` |
| `NotoSerifSC-Regular.otf` | `Serif2.003` | Bundled Font | SIL OFL-1.1 | 思源宋体简体中文完整版常规静态字重（`31,058` 字形 / `30,928` 码位，`11,625,800` B）；来源：https://github.com/notofonts/noto-cjk/releases/download/Serif2.003/09_NotoSerifCJKsc.zip ；SHA-256：`e8f396decc1f0963a016a989c3d8852e863d1350996f573860a80767c83a1cd3` |
| `NotoSerifSC-Bold.otf` | `Serif2.003` | Bundled Font | SIL OFL-1.1 | 思源宋体简体中文完整版粗体静态字重（`31,058` 字形 / `30,928` 码位，`12,094,336` B）；来源同上；SHA-256：`24693d48bdb9152f0a06b02af625638a1097abd6de4010ebba027f6e82710527` |
| `Inter-Regular.ttf` | `v4.1` | Bundled Font | SIL OFL-1.1 | 黑体模式西文配对常规静态字体（`2,937` 字形 / `2,852` 码位，`411,640` B）；来源：https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip ；SHA-256：`40d692fce188e4471e2b3cba937be967878f631ad3ebbbdcd587687c7ebe0c82` |
| `Inter-Bold.ttf` | `v4.1` | Bundled Font | SIL OFL-1.1 | 黑体模式西文配对粗体静态字体（`2,937` 字形 / `2,852` 码位，`420,428` B）；来源同上；SHA-256：`288316099b1e0a47a4716d159098005eef7c0066921f34e3200393dbdb01947f` |
| `SourceSerif4-Regular.otf` | `4.005R` | Bundled Font | SIL OFL-1.1 | 宋体模式西文配对常规静态字体（`1,464` 字形 / `920` 码位，`241,392` B）；来源：https://github.com/adobe-fonts/source-serif/releases/download/4.005R/source-serif-4.005R.zip ；SHA-256：`edf160d0d584deee8a3bb2c3371b2a7624ca63580fbe02c57c1f4c91e84d8787` |
| `SourceSerif4-Bold.otf` | `4.005R` | Bundled Font | SIL OFL-1.1 | 宋体模式西文配对粗体静态字体（`1,464` 字形 / `920` 码位，`251,844` B）；来源同上；SHA-256：`f5fb9a7b1611353fdfebcf8b1e46c7d9108470f25999b841816d8b643b1856ff` |
| `JetBrainsMono-Regular.ttf` | `v2.304` | Bundled Font | SIL OFL-1.1 | 报告代码与等宽数字静态字体（`1,743` 字形 / `1,363` 码位，`273,900` B）；来源：https://github.com/JetBrains/JetBrainsMono/releases/download/v2.304/JetBrainsMono-2.304.zip ；SHA-256：`a0bf60ef0f83c5ed4d7a75d45838548b1f6873372dfac88f71804491898d138f` |

#### 表 1.4-D：`Cargo.lock` 中采用非 `MIT`/`Apache-2.0`/`BSD`/`ISC` 单一许可证的传递依赖台账（经 `cargo deny list` 核验）

> 双许可或多许可 `OR` 依赖（如 `ryu` `Apache-2.0 OR BSL-1.0`、`csv` `Unlicense OR MIT`、`adler2` `0BSD OR MIT OR Apache-2.0`、`encoding_rs` `Apache-2.0 OR MIT`、`simd-adler32` `MIT`）均直接通过 `MIT` 或 `Apache-2.0` 分支满足合规。以下完整列出 `Cargo.lock` 中仅采用白名单内其他宽松协议或 `MPL-2.0` 的全部传递 Crate：

| 传递 Crate 名称与版本 | SPDX 许可证标识 | 依赖阶段 | 引入链路与工程用途说明 |
| :--- | :---: | :---: | :--- |
| `cssparser 0.38.0`、`cssparser-macros 0.7.1`、`selectors 0.41.0` | `MPL-2.0` | Runtime | 经 `tauri` / `kuchikiki` 引入的 CSS 选择器解析器；**100% 原样依赖上游 crates.io 发布包，未修改任何源码文件** |
| `dtoa-short 0.3.5` | `MPL-2.0` | Runtime | 经 `typst -> usvg / resvg` 引入的 SVG 短浮点数序列化器；**100% 原样依赖，零源码修改** |
| `option-ext 0.2.0` | `MPL-2.0` | Runtime | 经 `dirs -> dirs-sys` 引入的 `Option` 扩展辅助库；**100% 原样依赖，零源码修改** |
| `foldhash 0.1.5`、`foldhash 0.2.0` | `Zlib` | Runtime | 经 `hashbrown` / `typst` 引入的高性能非加密哈希表算法 |
| `slotmap 1.1.1` | `Zlib` | Runtime | 经 `typst` / `kurbo` 引入的紧凑世代索引容器 |
| `zlib-rs 0.6.8` | `Zlib` | Runtime | 经 `zip 9.9.0` / `flate2` 引入的纯 Rust 高速 DEFLATE 压缩与解压引擎 |
| `icu_* 2.4.0`（共 16 个 ICU4X 组件）、`litemap 0.8.3`、`potential_utf 0.1.6`、`tinystr 0.8.5`、`writeable 0.6.4`、`yoke 0.8.4`（及 `-derive`）、`zerofrom 0.1.8`（及 `-derive`）、`zerotrie 0.2.5`、`zerovec 0.11.9`（及 `-derive 0.11.7`） | `Unicode-3.0` | Runtime | 经 `url -> idna` 与 `typst` 引入的 Unicode 官方 ICU4X 国际化属性、双向文本与域名编码基础库 |
| `roman-numerals-rs 3.1.0` | `0BSD OR CC0-1.0` | Runtime | 经 `typst` 引入的页码与标题罗马数字格式化组件 |
| `ar_archive_writer 0.5.5` | `Apache-2.0 WITH LLVM-exception` | **仅编译期（Build-Dep）** | 经 `typst -> stacker -> psm` 的 `build.rs` 引入的 LLVM 静态归档写出器，**不进入最终用户发行二进制** |
| `webpki-roots 1.0.12` | `CDLA-Permissive-2.0` | **仅编译期（Build-Dep）** | 经 `libduckdb-sys` 的 `build.rs -> ureq` 引入的 Mozilla CA 根证书集（`bundled` 本地源码编译模式下不触发网络下载，**且不进入最终用户发行二进制**） |

#### 1.4.5 明确禁用的依赖与技术黑名单

1. **禁止引入位图截图式 PDF 库**（如 `jspdf`、`html2canvas`、`dom-to-image`）：避免导出模糊位图、文字不可检索与长表跨页腰斩。
2. **禁止引入过时的第三方图表封装壳**（如 `echarts-for-react`）：直接基于原生 `echarts 6.1.0` 与 React `useRef` 精确受控生命周期，杜绝 React 19 严格模式下的双实例泄漏。
3. **禁止在前端包保留重复数据解析库或任何前端 Tauri 插件包**（如 `papaparse`、`fast-xml-parser`、`js-yaml`、`@tauri-apps/plugin-*`）：所有文件对话框、磁盘读写与结构化解析统一由受信任 Rust 内核完成。
4. **禁止引入任何强传染性或商业专有许可证组件**（GPL / AGPL / SSPL / 修改源码的 MPL 组件 / 商业付费授权组件如 `ag-grid-enterprise`）。

---

### 1.5 Rust 编码规范（Rust Coding Standards）

1. **工程级 `unsafe` 封禁与唯一豁免模块边界**：
   - `src-tauri/Cargo.toml` 全局开启 `[lints.rust] unsafe_code = "deny"` 与 `[lints.clippy] undocumented_unsafe_blocks = "deny"`，默认在全仓所有模块物理禁止编写任何 `unsafe` 代码；
   - **唯一受控豁免模块**：仅允许 `src-tauri/src/engine/pool.rs` 顶部声明 `#![allow(unsafe_code)]`，且用途严格限定于 `duckdb::vscalar::VScalar` 向量化标量函数的底层列缓冲切片访问（`as_slice_with_len` / `as_mut_slice_with_len`）；
   - **强制 `// SAFETY:` 不变量证明**：每一处 `unsafe` 块上方必须紧邻编写 `// SAFETY:` 注释，逐条证明：① `VScalar::signatures()` 声明的 DuckDB 物理列类型与 Rust 目标切片类型（`duckdb_string_t` / `f64` / `i64` / `bool`）严格一致；② 访问长度不超过当前 `DataChunkHandle::len()`（`<= STANDARD_VECTOR_SIZE`）；③ 读取前已通过 `row_is_null` 排除空值槽位。严禁在 `commands/`、`import/`、`ops/`、`export/` 或 `security.rs` 中引入任何 `unsafe`。
2. **零生产路径 `unwrap` 与结构化错误传播**：
   - `Cargo.toml` 开启 `[lints.clippy] unwrap_used = "warn"`；除 `#[cfg(test)]` 单元测试模块外，业务与命令处理代码禁止使用 `.unwrap()` 或无恢复依据的 `.expect()`，一律通过 `Result<T, AppError>`（`?` 操作符）向上传播并触发事务回滚与临时表 RAII 清理。
3. **静态检查与代码格式硬门禁**：
   - 全仓 Rust 源码采用 **Rust Edition 2024** 语法与格式标准；
   - 本地提交前与 CI 流水线强制执行 `cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings`，任何格式偏差或单条 Clippy 告警均直接阻断合并。

---

### 1.6 依赖生命周期管理（Dependency Lifecycle）

1. **精确版本锁定原则**：
   - `rust-toolchain.toml` 锁定精确三维编译器版本（`1.100.1`），`tablesmith/.nvmrc` 锁定精确 Node.js LTS 版本（`26.15.0`）；
   - `tablesmith/package.json` 的 `dependencies` 与 `devDependencies` 强制使用不带 `^` 或 `~` 前缀的精确版本号（由 `scripts/check-npm-licenses.mjs` 在 CI 自动拦截浮动区间）；`Cargo.lock` 与 `package-lock.json` 必须随源码完整提交版本库，本地与 CI 统一使用 `npm ci` 确保构建可重现。
2. **依赖升级与兼容性回退流程**：
   - 升级依赖、切换工具链或调整 Cargo Features 前，先按 `AGENTS.md §16` 执行 `cargo clean` 与 `tools/dev-preflight.ps1`；
   - 升级后必须顺序跑通全量门禁：`npx tsc --noEmit`、`npm test`、`npm run build`、`node scripts/check-npm-licenses.mjs`、`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib`、`cargo deny check`、`python -I scripts/check-raw-value-guard.py`、`npm run verify:e2e` 与 `npm run verify:ui`，并在同一提交中同步重生成本文件 `§1.4` 锁定表；
   - 若某上游最新主版本与配套生态存在确凿 API 不兼容，允许回退至可兼容的最高稳定版本，但必须在本节书面记录不兼容技术点、上游 Issue/PR 链接及后续升级触发条件。
3. **安全漏洞扫描节奏与上游传递通告台账**：
   - **扫描节奏**：`.github/workflows/security-audit.yml` 每周一 `02:00 UTC` 自动定时运行（同时支持 `workflow_dispatch` 手动触发），执行 `cargo deny check advisories`（RustSec 漏洞库）与 `npm audit --omit=dev`（前端运行时依赖漏洞库）；该任务不阻塞日常文档/功能 PR，但**每次正式打标发版前必须手动触发并核验通过**。
   - **当前受控跟踪的上游传递通告（`src-tauri/deny.toml` `[advisories].ignore`）**：
     - `RUSTSEC-2026-0194` & `RUSTSEC-2026-0195`：位于传递链路 `typst 0.15.1 -> hayagriva 0.10.1 -> citationberg 0.7.0 -> quick-xml 0.38.4`（表匠自身 XML/XSD/HTML 解析器已直接升级至修复版 `quick-xml 0.42.0`；而 `SandboxedReportWorld` 物理封锁一切外部文件与 CSL 参考文献读取，`citationberg` 代码路径不可达）。**移除条件**：待 `typst` / `citationberg` 发布升级 `quick-xml >= 0.41` 的新版本后立即升级并从 `deny.toml` 移除；
     - `RUSTSEC-2026-0543`：`chrono 0.4.46` 的信息级维护状态通告（非安全漏洞），由 `duckdb 1.20001.0 -> arrow 60.2.0` 与 `calamine 0.40.0` 共同依赖。**重评条件**：待 `arrow` 与 `calamine` 迁移至新一代时间库后同步替换。
4. **核心运行时到期（EOL）跟踪基线**：
   - **Node.js `26.x LTS (Lithium)`**：跟踪 https://nodejs.org/dist/index.json 与官方 Release Schedule，在进入 Maintenance 末期前切换至下一代偶数 LTS；
   - **DuckDB `2.0 LTS`**：跟踪 https://duckdb.org/docs/stable/dev/release_calendar （支持期至少至 2027-10），在下一代 LTS 发布稳定补丁后评估迁移并验证跨版本 `workspace.duckdb` 挂载策略；
   - **Rust `stable` 工具链**：每季度随依赖升级同步滚动至最新稳定版补丁并更新 `rust-toolchain.toml` 与 `Cargo.toml` `rust-version`。

---

## 2. 存储引擎架构与核心数据模型设计

### 2.1 DuckDB 三通道保真存储原理与 ER 模型

若直接将外部 CSV/Excel/JSON 交由数据库原生自动推断导入，数据库会将 `"00892"` 转为整数 `892`、将 `"9007199254740993"` 截断精度、将 `"19.50"` 抹去尾随零，直接违反 `SRS.md` **RL-01（原始值绝对保真）**。为此，表匠设计了 **「Rust 保真规整入库 + DuckDB 三通道物理隔离存储」** 模型：

- **通道 1（原始文本与伴生向量化索引主表 `s_<sheet_id>`）**：每一业务列必存 `c_<i> VARCHAR NOT NULL` 精确原始文本；当该列可解析数值或日期占比达到伴生阈值时，同表并排物化 `n_<i> DOUBLE` 或 `d_<i> BIGINT`（UTC 毫秒时间戳），兼顾 100% 文本无损还原与百万行原生 SIMD 数值/日期加速。
- **通道 2（稀疏显示格式与公式伴生表 `m_<sheet_id>`）**：仅存储 `display_text != raw_value` 的格式化文本及非空 `formula_text`；对于纯 CSV/JSON/日志类无格式大表，**完全不创建 `m_` 表**，实现零冗余磁盘与查询开销。
- **通道 3（受控编辑三态覆写日志表 `e_<sheet_id>`）**：按操作流水号记录用户在纠错编辑态提交的修改，主表 `s_` 永不原地改写，支持毫秒级多步撤销、重做、单格还原与整表还原。

```mermaid
erDiagram
    WORKSPACE_META ||--o{ DATASETS : manages
    DATASETS ||--o{ SHEETS : contains
    SHEETS ||--|| SHEET_RAW_TABLE : "通道1: s_<sheet_id>"
    SHEETS ||--o| SHEET_CELL_META : "通道2: m_<sheet_id> (稀疏按需)"
    SHEETS ||--o| SHEET_CELL_EDITS : "通道3: e_<sheet_id> (首次编辑懒建)"
    SHEETS ||--o{ SHEET_STEPS : "未提交加工步骤快照链"
    SHEETS ||--o{ TEMP_VIEWS : "下钻/对比/JOIN/Union 临时结果表"

    WORKSPACE_META {
        int schema_version PK "有序迁移版本号 (V1.0 基线为 1)"
        int active_dataset_index
        int active_sheet_index
        varchar last_export_dir "最近一次原生授权导出目录"
        json authorized_export_dirs "经原生对话框授权的目录真实路径白名单"
        bigint updated_at
    }
    DATASETS {
        varchar dataset_id PK "32位十六进制UUID"
        varchar file_name
        varchar file_type
        varchar source_path_hash "SHA-256摘要, 零明文路径泄露"
        json import_notes "string[]"
        bigint created_at
    }
    SHEETS {
        varchar sheet_id PK "32位十六进制UUID"
        varchar dataset_id FK
        varchar name
        int ordinal
        json headers "string[]"
        json column_profiles "Array<text|number|date>"
        json companion_flags "Array<{hasNum:bool, hasDate:bool}>"
        json pivot_col_meta "透视结果表列角色元数据(可空)"
        bigint row_count
        bool has_display
        bool has_formulas
    }
    SHEET_RAW_TABLE {
        bigint __row_id PK "0-based 源文件严格行序"
        bool __is_total_row "仅透视快照表含该列: 区分总计行与普通维度行"
        varchar c_0 "第0列精确原始文本"
        double n_0 "第0列伴生双精度数值(按需)"
        bigint d_0 "第0列伴生UTC毫秒(按需)"
    }
    SHEET_CELL_META {
        bigint row_id PK
        int col_idx PK
        varchar display_text
        varchar formula_text
    }
    SHEET_CELL_EDITS {
        bigint edit_id PK
        bigint row_id
        int col_idx
        varchar old_value
        varchar new_value
        double new_num
        bigint new_date
        bigint edited_at
        varchar status "active | undone | discarded"
    }
    SHEET_STEPS {
        varchar sheet_id PK, FK
        int step_index PK "0-based 递增步号"
        varchar op_type
        varchar label "面向界面的中文步骤摘要"
        json step_payload "RecipeStep JSON"
        varchar snapshot_table "st_<uuid> 快照主表名"
        varchar snapshot_meta_table "stm_<uuid> 稀疏格式快照表(可空)"
        json headers
        json column_profiles
        json companion_flags
        json pivot_col_meta
        bool has_display
        bool has_formulas
        bigint rows_before
        bigint rows_after
    }
    TEMP_VIEWS {
        varchar temp_sheet_id PK "32位十六进制UUID"
        varchar parent_sheet_id
        varchar kind "drill | compare | join | union"
        varchar physical_table "tv_<uuid>"
        varchar physical_meta_table "tvm_<uuid>(可空)"
        json headers
        json column_profiles
        json companion_flags
        bigint row_count
        bool has_display
        bool has_formulas
        bigint created_at
    }
```

### 2.2 物理表完整 DDL 与引擎内置解析宏

所有动态表名中的 `<id>` 均强制校验匹配 `^[0-9a-f]{32}$`，绝不将用户文件名、工作表名或列名拼入物理标识符：

```sql
-- 1. 工作区控制表（单行记录，schema_version 由有序迁移注册表 WORKSPACE_MIGRATIONS 管理，V1.0 基线为 1）
CREATE TABLE IF NOT EXISTS workspace_meta (
    schema_version         INTEGER PRIMARY KEY,
    active_dataset_index   INTEGER NOT NULL DEFAULT 0,
    active_sheet_index     INTEGER NOT NULL DEFAULT 0,
    last_export_dir        VARCHAR,
    authorized_export_dirs JSON    NOT NULL DEFAULT '[]',
    updated_at             BIGINT  NOT NULL
);

-- 2. 数据源表
CREATE TABLE IF NOT EXISTS datasets (
    dataset_id       VARCHAR PRIMARY KEY,
    file_name        VARCHAR NOT NULL,
    file_type        VARCHAR NOT NULL,
    source_path_hash VARCHAR NOT NULL,
    import_notes     JSON    NOT NULL DEFAULT '[]',
    created_at       BIGINT  NOT NULL
);

-- 3. 工作表注册表
CREATE TABLE IF NOT EXISTS sheets (
    sheet_id        VARCHAR PRIMARY KEY,
    dataset_id      VARCHAR NOT NULL REFERENCES datasets(dataset_id),
    name            VARCHAR NOT NULL,
    ordinal         INTEGER NOT NULL,
    headers         JSON    NOT NULL,
    column_profiles JSON    NOT NULL,
    companion_flags JSON    NOT NULL,
    pivot_col_meta  JSON,
    row_count       BIGINT  NOT NULL,
    has_display     BOOLEAN NOT NULL DEFAULT FALSE,
    has_formulas    BOOLEAN NOT NULL DEFAULT FALSE
);

-- 4. 通道 1：工作表数据主表（列数上限 1,024 业务列）
CREATE TABLE s_<sheet_id> (
    __row_id BIGINT PRIMARY KEY,
    c_0      VARCHAR NOT NULL,
    n_0      DOUBLE,   -- 当 companion_flags[0].hasNum == true 时创建
    d_0      BIGINT    -- 当 companion_flags[0].hasDate == true 时创建
    -- 依次生成至 c_<k-1>
);

-- 5. 通道 2：稀疏显示文本与公式表（仅当 has_display OR has_formulas 时创建）
CREATE TABLE m_<sheet_id> (
    row_id       BIGINT  NOT NULL,
    col_idx      INTEGER NOT NULL,
    display_text VARCHAR,
    formula_text VARCHAR,
    PRIMARY KEY (row_id, col_idx)
);

-- 6. 通道 3：受控编辑覆写三态日志表（首次触发 apply_cell_edit 时懒创建）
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
CREATE INDEX idx_e_<sheet_id>_lookup ON e_<sheet_id> (status, row_id, col_idx, edit_id DESC);

-- 7. 未提交处理步骤快照链
CREATE TABLE IF NOT EXISTS sheet_steps (
    sheet_id            VARCHAR NOT NULL REFERENCES sheets(sheet_id),
    step_index          INTEGER NOT NULL,
    op_type             VARCHAR NOT NULL,
    label               VARCHAR NOT NULL,
    step_payload        JSON    NOT NULL,
    snapshot_table      VARCHAR NOT NULL,
    snapshot_meta_table VARCHAR,
    headers             JSON    NOT NULL,
    column_profiles     JSON    NOT NULL,
    companion_flags     JSON    NOT NULL,
    pivot_col_meta      JSON,
    has_display         BOOLEAN NOT NULL DEFAULT FALSE,
    has_formulas        BOOLEAN NOT NULL DEFAULT FALSE,
    rows_before         BIGINT  NOT NULL,
    rows_after          BIGINT  NOT NULL,
    PRIMARY KEY (sheet_id, step_index)
);

-- 8. 临时结果视图注册表
CREATE TABLE IF NOT EXISTS temp_views (
    temp_sheet_id       VARCHAR PRIMARY KEY,
    parent_sheet_id     VARCHAR,
    kind                VARCHAR NOT NULL CHECK (kind IN ('drill', 'compare', 'join', 'union')),
    physical_table      VARCHAR NOT NULL,
    physical_meta_table VARCHAR,
    headers             JSON    NOT NULL,
    column_profiles     JSON    NOT NULL,
    companion_flags     JSON    NOT NULL,
    row_count           BIGINT  NOT NULL,
    has_display         BOOLEAN NOT NULL DEFAULT FALSE,
    has_formulas        BOOLEAN NOT NULL DEFAULT FALSE,
    created_at          BIGINT  NOT NULL
);
```

**数据库连接初始化向量化标量函数注册（15 个 `VScalar` UDF）**：在打开每个 DuckDB 连接时，通过 `Connection::register_scalar_function`（`vscalar` 特性）注册 15 个零副作用纯 Rust 向量化标量函数——`ts_parse_num`、`ts_parse_date`、`ts_format_num`、`ts_trim_ws`、`ts_normalize_num`、`ts_normalize_date`、`ts_dedupe_key`、`ts_norm_key`、`ts_datediff`、`ts_format_date`、`ts_mask_cell`、`ts_is_exact_num`、`ts_is_excel_error`、`ts_date_shape`、`ts_spelling_key`，直接调用 `src-tauri/src/ops/numeric_date.rs` 与 `engine/pool.rs` 中的统一解析与清洗内核，保证筛选、排序、AST 算术日期计算、11 类体检与跨表键规范化的计算语义与入库期 100% 严格一致。

### 2.3 列画像、15 位有效数字裸数字判据与受控编辑状态机

1. **列画像采样与伴生列创建阈值**：
   - 入库或生成加工快照时，均匀采样每列最多 `500` 个非空单元格：严格调用与 `SRS.md §5.5.1` 一致的 `parseNumericCell`（已前置排除多位前导零编码串如 `'00892'` 及有效十进制位数 `> 15` 位的超长整数如 19 位雪花 ID）与 `parseDateCell`（含 `YYYY-MM-DD`/`YYYY/M/D`/`M/D/YYYY`/中文日期/`YYYYMMDD`）：若 `parseNumericCell` 可解析占比 `≥ 80%` 标为 `'number'`，否则若 `parseDateCell` 可解析占比 `≥ 80%` 标为 `'date'`，其余标为 `'text'`；
   - 当非空样本中 `parseNumericCell` 命中率 `≥ 60%` 时即生成伴生列 `n_<i> DOUBLE`；`parseDateCell` 命中率 `≥ 60%` 时即生成伴生列 `d_<i> BIGINT`；使掺杂少量脏文本的财务金额列直接享有原生列式数值扫描，同时保证前导零商品编码列与 19 位超长订单号列保持纯文本画像，绝不因 `DOUBLE` 53 位尾数截断而在排序或数值筛选中产生误匹配。
2. **纯净裸数字与格式数字文本边界判据（`isExactComparableNumber`）**：
   - 满足正则 `^[+-]?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$`（无前导零如 `0012`、无千分位逗号、无货币符、无百分号、无括号），且非科学计数下有效十进制数字位数 `≤ 15` 位，且绝对值 `≤ 9.99999999999999e307`；
   - 去重（`dedupe`）、对比（`compare`）、关联（`join`）及 `.xlsx` 数值格写出均严格使用该判据：既区分裸数字 `1000` 与带千分位文本 `1,000`，又确保 `199` 与 `199.00` 按数值等价，同时守护前导零与超 15 位长编号逐字精确比对。
3. **受控编辑三态流转状态机（`e_<sheet_id>`）**：

```mermaid
stateDiagram-v2
    [*] --> active : apply_cell_edit\n(同事务先将该表全部 undone 置为 discarded)
    active --> undone : undo_cell_edit\n(取 status='active' 中最大 edit_id)
    undone --> active : redo_cell_edit\n(取 status='undone' 中最小 edit_id)
    undone --> discarded : 触发新的 apply_cell_edit\n(截断历史未重做分支)
    active --> discarded : restore_cell_original / clear_all_cell_edits
    undone --> discarded : restore_cell_original / clear_all_cell_edits
    discarded --> [*] : 终态归档不可恢复
```

### 2.4 DuckDB 运行时安全锁、40% 物理内存动态配额与打开失败四分类迁移

1. **引擎级安全与动态内存初始化配置**：
   ```sql
   SET enable_external_access = false;               -- 物理锁死 DuckDB SQL 直接读写本地磁盘或发起 HTTP 请求的能力
   SET autoinstall_known_extensions = false;         -- 禁止任何联网自动下载扩展行为
   SET autoload_known_extensions = false;
   SET memory_limit = '<compute_memory_limit_mib(physical_ram) MiB>'; -- 本机实际物理内存 × 40%（无固定 GB 封顶）
   SET temp_directory = '<$APPDATA/com.zhanglx.tablesmith/tmp>';
   SET threads = '<clamp(available_parallelism, 2, 8)>';
   SET preserve_insertion_order = true;
   ```
   - **跨平台物理内存探测与换算（零新增依赖）**：依据 DuckDB 官方配置规范，新建未修改的 DuckDB 实例默认 `memory_limit` 为本机物理内存的 `80%`（`DUCKDB_DEFAULT_MEMORY_RATIO = 0.80`）。`engine/pool.rs` 在进程首次建立连接时通过 `SELECT current_setting('memory_limit')` 读取默认字节数并反推出本机实际物理内存，再交由纯函数 `compute_memory_limit_mib(physical_ram_bytes)` 按具名常量 `DUCKDB_MEMORY_LIMIT_RATIO = 0.40`（`40%`，仅设最低安全下限 `256 MiB`，不设固定 GB 上限封顶）换算为 `MiB`，并通过脱敏启动日志记录计算出的数值（`cmd=memory_limit_mib rows=<limit_mib>`）。
2. **单实例守卫、打开失败四分类（`DbPool::open_classified`）与事务化迁移（`WORKSPACE_MIGRATIONS`）**：
   - **单实例前置聚焦**：`lib.rs` 注册 `tauri-plugin-single-instance`，二次启动时自动还原聚焦已有主窗口并立即退出新进程；
   - **四分类精准处置（严禁将锁冲突、I/O 故障或版本差异误作损坏隔离；凡返回 `Err(WorkspaceOpenError)` 的分支统一在 `setup` 中弹出阻塞式原生中文错误对话框告知用户并立即调用 `std::process::exit(1)` 安全终止进程，绝不在无有效 `DbPool` 状态下挂载主窗口）**：
     1. **被占用或锁定 / 磁盘 I/O 受阻（`WorkspaceOpenError::Locked` / `Io`）**：匹配 DuckDB 锁冲突错误并通过操作系统排他文件探测（Windows `share_mode(0)` 错误码 `32/33`、Unix 锁或权限错误）区分占用与损坏；绝不重命名或改动现有数据库文件，弹窗告知用户后 `exit(1)` 退出；
     2. **低版本平滑备份与事务迁移（`found_version < CURRENT_SCHEMA_VERSION`）**：关闭当前连接，先将 `workspace.duckdb`（及存在的 `workspace.duckdb.wal`）完整复制备份为 `workspace.duckdb.bak-v<found_version>-<unix_ms>`（及 `.wal`），重开连接后在单个 `BEGIN TRANSACTION ... COMMIT` 事务内按 `WORKSPACE_MIGRATIONS`（`SchemaMigration { from_version, to_version, description, apply }`，V1.0 基线版本为 `1`）逐步升级并更新 `schema_version`；任一步报错立即 `ROLLBACK`、保留完整备份文件，弹窗提示用户备份路径与原因后 `exit(1)` 退出；
     3. **高版本 Schema 或 DuckDB 存储版本不兼容拒绝防破坏（`WorkspaceOpenError::NewerSchemaVersion` / `IncompatibleStorageVersion`）**：当 `found_version > CURRENT_SCHEMA_VERSION`，或 `Connection::open` 检出 DuckDB 底层存储格式版本、序列化版本或 WAL 版本不兼容错误时，立即拒绝打开，**不改名、不隔离、不改动任何本地磁盘文件**，弹窗提示用户升级表匠至最新版本后 `exit(1)` 退出；
     4. **确认文件损坏隔离自愈（`OpenProbeFailure::Corrupt`）**：仅当确认文件存在、无外部进程锁、具备正常读写权限且已排除上述存储格式版本不兼容，但因掉电损坏文件头/块校验和或非空库缺失 `workspace_meta` 核心表无法挂载时，才将其重命名隔离为 `workspace.duckdb.corrupt.<unix_ms>`（含 `.wal`），原地初始化全新工作区并在 `WorkspaceSnapshot` 中置 `recoveredFromCorruption: true` 通知前端提示用户。
3. **运行期空间回收**：
   - 每次执行 `dataset_remove`、`reset_steps`、`commit_steps_to_sheet` 或 `close_temp_sheet` 删除底层表后，若累计释放行数超过 `100,000` 行则自动执行 `FORCE CHECKPOINT` 收缩 WAL 日志并归还空闲页；`workspace_init` 启动时自动遍历清理上一次异常退出可能遗留的 `temp_views` 临时物理表与 `tmp/` 溢写残片。

---

### 2.5 跨端强类型契约完整定义（`src/types/` ↔ Rust `serde`）

所有 Rust 跨端结构体统一标记 `#[derive(Serialize, Deserialize)]` 与 `#[serde(rename_all = "camelCase")]`：

```typescript
// ==================== 1. 导入中间网格契约 ====================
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
  cellFormats: number[][];
  formulas: Array<[number, number, string]>;
}

export interface RawWorkbook {
  sheets: RawSheet[];
  notices: string[];
  date1904: boolean;
  formulasPending?: boolean;
  recalcOnOpen?: boolean;
}

// ==================== 2. 工作区、工作表元数据与进度流契约 ====================
export type ValueMode = 'excel' | 'raw';
export type ColumnProfile = 'text' | 'number' | 'date';

export interface PivotColDescriptor {
  colIdx: number;
  role: 'rowDim' | 'bucketMetric' | 'rowTotalMetric';
  colDimValue?: string;                      // role === 'bucketMetric' 时精确记录列交叉取值（可为空串 ''）
  metricId?: string;
}

export interface SheetMeta {
  sheetId: string;
  name: string;
  headers: string[];
  rowCount: number;
  columnProfiles: ColumnProfile[];
  hasDisplay: boolean;
  hasFormulas: boolean;
  editCount: number;                         // 当前存在 active 覆写的唯一单元格数
  stepCount: number;                         // 当前存在未提交加工步骤的数量
  pivotCols?: PivotColDescriptor[];          // 透视结果表列角色描述，保证前端双击精确构造 DrillColTarget
}

export interface DatasetMeta {
  datasetId: string;
  fileName: string;
  fileType: string;
  sheets: SheetMeta[];
  importNotes: string[];
}

export interface WorkspaceSnapshot {
  datasets: DatasetMeta[];
  activeDatasetIndex: number;
  activeSheetIndex: number;
  lastExportDir?: string;
  workspaceBytes: number;
  recoveredFromCorruption: boolean;
}

export interface TaskProgressPayload {
  taskId: string;
  phase: 'reading' | 'normalizing' | 'ingesting' | 'computing' | 'exporting' | 'compiling_pdf';
  processedRows: number;
  totalRows?: number;
  percent?: number;
  message: string;
}

export type ImportOutcomePayload =
  | { kind: 'imported'; dataset: DatasetMeta; workspaceBytes: number }
  | { kind: 'needsFallback'; fileName: string; fileType: string; reason: string }
  | { kind: 'needsFormulaBytes'; dataset: DatasetMeta; workspaceBytes: number };

// ==================== 3. 虚拟分页、排序筛选、搜索与复制契约 ====================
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
  kind: ColumnProfile;
  op?: FilterOperator;
  value?: string;
  selectedValues?: string[];                 // 列头按枚举值多选筛选
}

export interface PageRow {
  rowId: number;
  isTotalRow?: boolean;                      // 透视结果表底部「总计」行专用强类型标记（防与字面值 "总计" 混淆）
  cells: string[];                           // 叠加 active 覆写后的精确原始值
  display?: Record<number, string>;          // 稀疏：Excel 显示文本（被编辑格不返回）
  formulas?: Record<number, string>;         // 稀疏：不含 = 的公式文本（被编辑格不返回）
  edited?: Record<number, string>;           // 稀疏：colIdx -> 主表最初原始值 originalValue
}

// ==================== 4. 体检、受控编辑、步骤链、透视、对比与关联契约 ====================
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
  sampleRows: number[];                      // 1-based 样本行号（最多 20 个）
  variantCandidates?: Array<{ value: string; count: number }>; // variantSpelling 就地选规范写法候选集
  suggestedStep?: RecipeStep;
}

export interface HealthReport {
  sheetId: string;
  totalRows: number;
  errorCount: number;
  warnCount: number;
  infoCount: number;
  findings: HealthFinding[];
}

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
  originalValue: string;
  currentValue: string;
  lastEditId: number;
  editedAt: number;
}

export interface PivotMetric {
  id: string;
  valueField: string;
  aggType: 'sum' | 'avg' | 'count' | 'distinct' | 'max' | 'min';
  valueMode: 'raw' | 'percent_total' | 'percent_row' | 'percent_col';
}

export interface PivotConfig {
  rowFields: string[];                       // 1 ~ 3 级行分组字段
  colField?: string;                         // 可选列交叉字段（唯一值上限 <= 200）
  metrics: PivotMetric[];                    // 1 ~ 8 个并行度量指标
  preFilters?: Array<{ col: string; selectedValues: string[] }>;
  sortBy?: { kind: 'default' | 'row_asc' | 'row_desc' | 'metric_asc' | 'metric_desc'; metricId?: string };
  showRowTotals: boolean;
  showColTotals: boolean;
}

export type DrillRowTarget =
  | { kind: 'total' }
  | { kind: 'keys'; values: string[] };

export type DrillColTarget =
  | { kind: 'total' }
  | { kind: 'value'; value: string };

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
  steps: RecipeStep[];
}

export interface StepSummary {
  stepIndex: number;
  opType: RecipeStep['type'];
  label: string;
  step: RecipeStep;
  rowsBefore: number;
  rowsAfter: number;
  colsBefore: number;
  colsAfter: number;
}

export interface SheetStepsState {
  sheetId: string;
  steps: StepSummary[];
  workingSheetMeta: SheetMeta;               // 无步骤时即基表 SheetMeta，有步骤时为最新一步快照 SheetMeta
  pivotSourceStepIndex?: number;             // 若末尾步骤为 pivot，记录其前序输入步号供原地重算透视
}

export interface CompareConfig {
  keyPairs: Array<{ baselineCol: string; targetCol: string }>;
  ignoreTrim: boolean;
  ignoreCase: boolean;
}

export interface JoinConfig {
  kind: 'join';
  joinType: 'inner' | 'left' | 'right' | 'full';
  keyPairs: Array<{ leftCol: string; rightCol: string }>;
  duplicateMode: 'first_match' | 'all_matches';
}

export interface UnionConfig {
  kind: 'union';
  includeSourceColumn: boolean;
}

export interface DiffOrJoinSummary {
  baselineRows: number;
  targetRows: number;
  resultRows: number;
  unchanged?: number;
  modified?: number;
  added?: number;                            // 仅对比表存在
  removed?: number;                          // 仅基准表存在
  dupBaselineKeys?: number;
  dupTargetKeys?: number;
  emptyKeys?: number;
  onlyBaselineCols?: string[];
  onlyTargetCols?: string[];
  duplicateRightSamples?: string[];
}

// ==================== 5. 图表、导出、矢量报表与统一错误契约 ====================
export type PaletteTheme =
  | 'business' | 'tech' | 'morandi' | 'sunset'
  | 'ocean' | 'purple' | 'emerald' | 'amber';

export interface ChartQueryConfig {
  chartType: 'line' | 'bar' | 'area' | 'pie' | 'scatter' | 'combo';
  barStackMode?: 'grouped' | 'stacked' | 'percent_stacked';
  xField: string;
  series: Array<{
    yField: string;
    renderAs: 'bar' | 'line' | 'area' | 'pie' | 'scatter';
    yAxisIndex: 0 | 1;
    agg?: 'none' | 'sum' | 'avg' | 'count' | 'max' | 'min';
  }>;
  maxPoints: number;                         // 默认 2000
}

export interface ChartSeriesPayload {
  categories: string[];
  series: Array<{ name: string; renderAs: string; yAxisIndex: 0 | 1; values: Array<number | null> }>;
  aggregatedOrSampled: boolean;
  appliedStrategy: 'raw' | 'grouped_agg' | 'stride_sample';
  sourceRowCount: number;
}

export interface ExportOptions {
  csvDelimiter?: ',' | ';' | '\t' | '|';
  csvBom?: boolean;
  csvEscapeFormulaPrefix?: boolean;          // 默认 false 严守 RL-01；用户显式勾选时对 = + - @ 前置单引号
  jsonPretty?: boolean;
  xmlRootName?: string;                      // 默认 'Dataset'
  xmlRowName?: string;                       // 默认 'Row'
  sqlTableName?: string;
  sqlIncludeDdl?: boolean;
  sqlEmptyTextAsNull?: boolean;              // 默认 true 输出 NULL；false 时文本列空串输出 ''
  sqlBatchSize?: number;                     // 默认 500 行/条 INSERT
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
  | { id: string; type: 'header'; title: string; subtitle?: string; author?: string; department?: string; date?: string; showDivider?: boolean }
  | { id: string; type: 'kpiRow'; items: ReportKpiItem[] }
  | { id: string; type: 'chart'; title: string; chartSource?: ReportChartSource; svgContent: string; aspectRatio?: number }
  | { id: string; type: 'summaryTable'; title: string; sheetId: string; useWorkingSteps?: boolean; cols: string[]; maxRows: number; valueMode: ValueMode }
  | { id: string; type: 'markdownNotes'; title?: string; markdown: string }
  | { id: string; type: 'pageBreak' };

export type OpenFilePurpose = 'import' | 'recipe';

export interface PickFilesResult {
  paths: string[];
}

export const TRUSTED_FILES_DROPPED_EVENT = 'tablesmith://files-dropped';

export interface TrustedFilesDroppedPayload {
  paths: string[];
  errors: string[];
}

export type ReportFontFamily = 'sans' | 'serif';

export interface ReportDocumentSpec {
  orientation: 'portrait' | 'landscape';
  headerText?: string;
  showPageNumbers: boolean;
  headingFont: ReportFontFamily;             // 默认 'sans'（Inter + Noto Sans SC）；可选 'serif'（Source Serif 4 + Noto Serif SC）
  bodyFont: ReportFontFamily;                // 默认 'sans'；可选 'serif'；等宽固定配对 JetBrains Mono
  blocks: ReportBlock[];
}

export type AppErrorCode =
  | 'INVALID_INPUT' | 'FILE_TOO_LARGE' | 'ENCRYPTED_FILE'
  | 'MALICIOUS_CONTENT' | 'EXPRESSION_ERROR' | 'MISSING_COLUMN'
  | 'CANCELLED' | 'FILE_LOCKED' | 'PERMISSION_DENIED'
  | 'IO_ERROR' | 'DB_ERROR';

export interface AppErrorPayload {
  code: AppErrorCode;
  message: string;
  detail?: Record<string, unknown>;
}
```

### 2.6 本地持久化介质与生命周期分工

| 存储介质 | 物理路径 | 存储内容 | 容量配额与安全治理规则 |
| :--- | :--- | :--- | :--- |
| 工作区列式库 | `$APPDATA/com.zhanglx.tablesmith/workspace.duckdb` | 数据源元数据、三通道工作表、步骤快照、受信任授权导出目录白名单 | 关闭数据源实时 `DROP TABLE` + 按阈值 `CHECKPOINT`；体积 `> 2 GB` 温和提醒；启动四分类校验、迁移前 `.bak-v<old>-<ts>` 完整备份与确认损坏时隔离重建 |
| 进程级读取授权表 | Rust 进程内存 `AuthorizedReadRegistry` | 本次运行中经 Rust 原生对话框或主窗口原生 `DragDrop` 选中的常规文件 `canonicalize` 真实路径 | **仅驻留进程内存，绝不落盘**；进程退出即销毁，前端无法伪造或注入未授权路径 |
| 外部计算溢写池 | `$APPDATA/com.zhanglx.tablesmith/tmp/` | 超出 `40%` 物理内存配额时外部归并排序与哈希分组临时块 | 应用启动及正常退出时自动清空目录 |
| 本地环形诊断日志 | `$APPDATA/com.zhanglx.tablesmith/logs/tablesmith.log` | 启动环境、计算出的 `memory_limit_mib`、IPC 耗时指标、空间水位与错误码摘要 | 滚动上限 `5 MB × 3` 个文件；**绝对禁止写入单元格数据与明文敏感路径** |
| WebView `localStorage` | 窗口本地存储 | 纯 UI 偏好：`theme_mode`、`sidebar_collapsed`、`table_zoom`、`value_mode`、`recent_history`（上限 25 条脱敏文件元信息，不含磁盘路径） | 严禁存储任何业务行数据、源文件路径或用于权限判定的目录白名单 |
| 可复用步骤文件 | 用户选定路径 `*.tablesmith-steps.json` | `Recipe`（`version: 1`）单表算子序列 JSON | UTF-8 无 BOM 编码；读取前须经 `pick_open_files('recipe')` 登记授权，强制大小限制（`≤ 5 MB`）与 Schema 校验 |

---

## 3. Tauri 2.0 IPC 通信协议、实时进度流与全量命令契约

### 3.1 IPC 传输协议与实时进度流规范

1. **流式进度推送（`tauri::ipc::Channel<TaskProgressPayload>`）**：所有耗时可能超过 `300 ms` 的导入、加工物化、体检、对比关联与导出命令，均接收一个可选或必选的 Tauri 2 原生类型化 `Channel<TaskProgressPayload>` 参数 `onProgress`。Rust 工作线程每处理 `10,000` 行（或状态阶段切换且距上次推送 `≥ 80 ms` 节流）推送一次实时行数与阶段描述，彻底杜绝无反馈假死感。
2. **零膨胀二进制传输**：
   - Rust 向前端返回兜底文件字节流（`read_file_bytes`）直接返回 `tauri::ipc::Response::new(Vec<u8>)`，前端直接收到原生 `ArrayBuffer`；
   - 前端向 Rust 提交 2x 高清 PNG 图表字节流（`save_binary_file`）采用 Tauri 2 二进制请求体（`Uint8Array` + 头部路径元数据 `x-target-path`），严禁将二进制字节序列化为 JSON `number[]` 数组，消除 4 倍序列化体积膨胀。
3. **并发访问分类标记**：
   - `W`：获取专用写连接 `Mutex<Connection>` 串行执行 ACID 事务（长写任务同步注册取消令牌与写连接 `InterruptHandle`）；
   - `R`：克隆独立短生命周期读连接 `Connection::try_clone()` 无锁并发执行；
   - `RW`：重计算段在独立读连接并发运行（支持无损取消），结果落表注册阶段进入毫秒级短写事务；
   - `FS`：受控文件系统或系统资源管理器操作。

### 3.2 七大功能域全量 44 个强类型 IPC 命令详表

| 域 | 序号 | 命令名称 | 并发 | 请求入参（`camelCase`） | 成功返回值 | 前置安全校验与核心职责 |
| :--- | :---: | :--- | :---: | :--- | :--- | :--- |
| **1. 工作区管理** | 1 | `workspace_init` | `W` | `()` | `WorkspaceSnapshot` | 返回已分类挂载的工作区快照、清理孤立 `temp_views` 与 `tmp/`，秒级返回元数据、磁盘字节数与 `recoveredFromCorruption` |
| | 2 | `workspace_set_active` | `W` | `{ activeDatasetIndex: number, activeSheetIndex: number }` | `()` | 校验索引越界并更新 `workspace_meta` 激活位置 |
| | 3 | `dataset_remove` | `W` | `{ datasetId: string }` | `{ workspaceBytes: number }` | 事务级 `DROP` 该数据源全部 `s_`、`m_`、`e_`、步骤快照与关联 `temp_views`，按需 `CHECKPOINT` |
| | 4 | `workspace_vacuum` | `W` | `()` | `{ workspaceBytes: number }` | 执行 `FORCE CHECKPOINT` 压缩空闲页并清理溢写目录，返回最新体积 |
| **2. 多源保真导入** | 5 | `pick_open_files` | `FS` | `{ purpose: 'import' \| 'recipe' }` | `{ paths: string[] }` | 由受信任 Rust 调用 `tauri-plugin-dialog` 弹出原生多选导入框或单选步骤配方框，对用户选中的常规文件执行 `canonicalize`、拒绝符号链接并写入 `AuthorizedReadRegistry` 后返回路径列表 |
| | 6 | `import_file_to_workspace` | `W` | `{ path: string, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `ImportOutcomePayload` | **前置 `AuthorizedReadRegistry::verify_read_allowed` 核验授权路径**；校验 15 种白名单扩展名、`≤ 200 MB`、共享只读打开、ZIP 解压 `≤ 1 GB`、加密头与恶意结构拦截，流式入库三通道表 |
| | 7 | `import_clipboard_text` | `W` | `{ text: string, html?: string, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ dataset: DatasetMeta, workspaceBytes: number }` | 校验总大小 `≤ 20 MB`，优先走 Rust HTML 纯文本表格保真解析，否则走分隔符解析并入库 |
| | 8 | `read_file_bytes` | `FS` | `{ path: string }` | `tauri::ipc::Response`（`ArrayBuffer`） | **前置 `AuthorizedReadRegistry::verify_read_allowed` 核验授权路径**；仅放行电子表格白名单扩展名且 `≤ 200 MB`；若为 ZIP 容器强制先经 `BoundedZipReader` 预检总解压 `≤ 1 GB` / 单流 `≤ 512 MB` |
| | 9 | `import_raw_workbook` | `W` | `{ fileName: string, fileType: string, workbook: RawWorkbook, taskId: string, sessionId?: string, chunkIndex?: number, isLastChunk?: boolean }` | `{ sessionId: string, dataset?: DatasetMeta, workspaceBytes?: number }` | 校验单表 `≤ 1,024` 列与 `≤ 5,000,000` 行；支持 `50,000` 行分片追加，末片原子提交注册元数据 |
| | 10 | `append_sheet_formulas` | `W` | `{ datasetId: string, patches: Array<{ sheetIndex: number, formulas: Array<[number, number, string]> }> }` | `{ updatedCount: number }` | 校验坐标合法性，批量补写 `xls`/`xlsb` 稀疏公式至 `m_<sheet_id>` 并更新 `has_formulas` |
| **3. 虚拟看表与检索复制** | 11 | `query_sheet_page` | `R` | `{ sheetId: string, startRow: number, endRow: number, sortModel: SortSpec[], filterModel: ColumnFilterSpec[], valueMode: ValueMode, useWorkingSteps?: boolean, taskId: string }` | `{ rows: PageRow[], totalRows: number, filteredRows: number }` | 单页限制 `endRow - startRow <= 500`；参数化筛选排序、透明叠加 `active` 覆写与稀疏 `m_` |
| | 12 | `query_column_distinct_values` | `R` | `{ sheetId: string, colIdx: number, search?: string, limit: number, valueMode: ValueMode, useWorkingSteps?: boolean, taskId: string }` | `{ values: string[], totalDistinct: number, truncated: boolean }` | 参数化查询指定列去重取值（`limit <= 2000`），支撑列头多选筛选与透视无截断切片器搜索 |
| | 13 | `search_sheet` | `R` | `{ sheetId: string, query: string, colIdx?: number, caseSensitive: boolean, exact: boolean, sortModel: SortSpec[], filterModel: ColumnFilterSpec[], filterValueMode: ValueMode, searchValueMode: ValueMode, useWorkingSteps?: boolean, limit: number, taskId: string }` | `{ totalMatches: number, hits: Array<{ rowIndex: number, rowId: number, colIdx: number }> }` | `filterValueMode` 保障列头筛选行集与主表一致，`searchValueMode` 独立支撑搜索条「按原始值匹配」开关，返回可视 `rowIndex` 与物理 `rowId`（`limit <= 10000`） |
| | 14 | `copy_sheet_range` | `R` | `{ sheetId: string, range: { r1: number, c1: number, r2: number, c2: number }, colIndices: number[], sortModel: SortSpec[], filterModel: ColumnFilterSpec[], valueMode: ValueMode, includeHeaders: boolean, statsOnly?: boolean, useWorkingSteps?: boolean, taskId: string }` | `{ tsv?: string, statsTruncated: boolean, stats: { count: number, numericCount: number, sum: number, avg: number } }` | 快算窗口 `200,000` 格（超限 `statsTruncated=true`）；复制时限制 `≤ 200,000` 行且 `≤ 32 MB` UTF-8 体积，Kahan `FSUM` 精确汇总并输出 Excel 规范 TSV |
| **4. 体检与受控纠错** | 15 | `run_health_check` | `R` | `{ sheetId: string, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `HealthReport` | 纯只读向量化扫描 11 类规则（含报表内嵌小标题行豁免）并返回 7 类一键修复步骤模板 |
| | 16 | `apply_cell_edit` | `W` | `{ sheetId: string, rowId: number, colIdx: number, newValue: string, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ edit: CellEditActionResult \| null, editCount: number, stepCount: number, stepReplayWarning?: string }` | 先独立提交 `active` 覆写事务；若存在 `sheet_steps` 则重放刷新快照链，若第 `k` 步失效则截断删除 `>= k` 失效快照并返回 `stepReplayWarning`（绝不回滚源表编辑） |
| | 17 | `undo_cell_edit` | `W` | `{ sheetId: string, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ undoneEdit: CellEditActionResult \| null, editCount: number, stepCount: number, stepReplayWarning?: string }` | 独立提交最新 `active` 转 `undone` 事务；若存在 `sheet_steps` 按同规则重放刷新或截断告警 |
| | 18 | `redo_cell_edit` | `W` | `{ sheetId: string, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ redoneEdit: CellEditActionResult \| null, editCount: number, stepCount: number, stepReplayWarning?: string }` | 独立提交最早 `undone` 转 `active` 事务；若存在 `sheet_steps` 按同规则重放刷新或截断告警 |
| | 19 | `restore_cell_original` | `W` | `{ sheetId: string, rowId: number, colIdx: number, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ restoredCount: number, editCount: number, stepCount: number, stepReplayWarning?: string }` | 独立提交目标格覆写置 `discarded` 事务并恢复原格式/公式；若存在 `sheet_steps` 同步重放刷新或截断告警 |
| | 20 | `clear_all_cell_edits` | `W` | `{ sheetId: string, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ clearedCount: number, stepCount: number, stepReplayWarning?: string }` | 独立提交整表覆写置 `discarded` 事务（前端必经二次确认）；若存在 `sheet_steps` 同步重放刷新或截断告警 |
| | 21 | `list_cell_edits` | `R` | `{ sheetId: string }` | `CellEditRecord[]` | 按最新修改时间倒序返回当前所有存在 `active` 覆写的唯一单元格审计明细 |
| **5. 加工、AST、透视与步骤** | 22 | `get_sheet_steps` | `R` | `{ sheetId: string }` | `SheetStepsState` | 读取指定工作表当前持久化的未提交步骤链摘要、最新快照 `SheetMeta` 与 `pivotSourceStepIndex` |
| | 23 | `preview_expression` | `R` | `{ sheetId: string, expr: string, sampleSize: number, useWorkingSteps?: boolean }` | `{ ok: boolean, samples?: string[], error?: AppErrorPayload }` | 执行 AST 词法/语法/27 函数白名单校验，并对前 `sampleSize`（默认 5）行实时求值预览 |
| | 24 | `apply_step` | `W` | `{ sheetId: string, step: RecipeStep, replaceLastPivot?: boolean, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `SheetStepsState` | 物化单步算子至快照表（若 `replaceLastPivot` 且末步为 `pivot` 则基于 `pivotSource` 原子替换末步） |
| | 25 | `undo_step` | `W` | `{ sheetId: string }` | `SheetStepsState` | 销毁最后一步快照表并精确回退至上一步（或源表）状态 |
| | 26 | `reset_steps` | `W` | `{ sheetId: string }` | `SheetStepsState` | 销毁当前表全部未提交步骤快照并退回源表状态 |
| | 27 | `commit_steps_to_sheet` | `W` | `{ sheetId: string }` | `{ committedSheetMeta: SheetMeta }` | 单事务以最新步骤快照替换 `s_`/`m_`、清空 `pivot_col_meta`、清空基于旧行号的 `e_`（`editCount = 0`）并清空 `sheet_steps` |
| | 28 | `read_recipe_file` | `FS` | `{ path: string }` | `Recipe` | **前置 `AuthorizedReadRegistry::verify_read_allowed` 核验授权路径**；校验扩展名 `.tablesmith-steps.json` 且 `<= 5 MB`，严格验证 `version: 1` 与每步参数结构 |
| | 29 | `replay_recipe` | `W` | `{ sheetId: string, steps: RecipeStep[], taskId: string, onProgress: Channel<TaskProgressPayload> }` | `SheetStepsState` | 先执行全链静态列名演化预检（缺列返 `MISSING_COLUMN`、列重名冲突返 `INVALID_INPUT`，零改动阻断），通过后顺序执行全部步骤 |
| | 30 | `pivot_drill_detail` | `RW` | `{ sourceSheetId: string, sourceStepIndex?: number, pivotConfig: PivotConfig, rowTarget: DrillRowTarget, colTarget: DrillColTarget, taskId: string }` | `{ label: string, resultSheet: SheetMeta }` | 在 `pivotSource` 上按精确谓词筛选匹配源行（严格隔离空串维度桶与总计），按 `__row_id ASC` 注册 `temp_views` |
| | 31 | `save_result_as_sheet` | `W` | `{ source: { kind: 'temp'; tempSheetId: string } \| { kind: 'workingSteps'; sheetId: string }, targetDatasetId: string, sheetName: string }` | `{ newSheetMeta: SheetMeta }` | 将临时视图或当前步骤链快照深拷贝注册为目标数据源下的独立静态工作表（解除 `pivotCols` 下钻绑定） |
| | 32 | `close_temp_sheet` | `W` | `{ tempSheetId: string }` | `()` | 销毁指定 `temp_views` 物理表与稀疏元数据表 |
| **6. 跨表对比、关联与图表** | 33 | `compare_sheets` | `RW` | `{ baselineSheetId: string, targetSheetId: string, config: CompareConfig, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ summary: DiffOrJoinSummary, resultSheet: SheetMeta }` | 引擎级规范化键窗口去重 + `FULL OUTER JOIN` 差异比对，注册差异临时视图表 |
| | 34 | `join_or_union_sheets` | `RW` | `{ leftSheetId: string, rightSheetIds: string[], config: JoinConfig \| UnionConfig, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ summary: DiffOrJoinSummary, resultSheet: SheetMeta }` | 执行 4 类 JOIN（任一配对键为空不匹配，含首条匹配与全展开双模式，防 500 万行爆炸）或多表 Union |
| | 35 | `query_chart_series` | `R` | `{ sheetId: string, config: ChartQueryConfig, useWorkingSteps?: boolean, taskId: string }` | `ChartSeriesPayload` | 后端按 X 轴分组聚合或等距采样至 `<= maxPoints`（2,000），缺失/非数值格输出 `null` |
| | 36 | `query_kpi_metrics` | `R` | `{ items: ReportKpiItem[], taskId: string }` | `{ results: Array<{ id: string, value: number \| null, display: string }> }` | 支持按卡片 `useWorkingSteps` 批量向量化计算报告画布 `kpiRow` 各指标卡聚合值并拼接前后缀 |
| **7. 安全导出与任务控制** | 37 | `pick_export_dir` | `W+FS` | `()` | `{ dirPath: string \| null }` | 由 Rust 唤起原生文件夹选择框，将规范化真实路径写入 `workspace_meta.authorized_export_dirs` |
| | 38 | `export_dataset` | `R+FS` | `{ sheetIds: string[], format: 'xlsx' \| 'csv' \| 'json' \| 'xml' \| 'yaml' \| 'sql', targetPath: string, valueMode: ValueMode, options: ExportOptions, useWorkingSteps?: boolean, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ savedPath: string, bytesWritten: number }` | 校验受信任目录白名单与防符号链接逃逸、清洗文件名、防覆盖递增、流式写出临时文件后原子重命名 |
| | 39 | `export_vector_pdf` | `R+FS` | `{ reportSpec: ReportDocumentSpec, targetPath?: string, printPreview?: boolean, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ savedPath: string, pageCount: number }` | 校验 `headingFont`/`bodyFont` 枚举，拉取 KPI 与摘要表数据并仅使用打包静态字体编译原生矢量 PDF；当 `printPreview=true` 时落盘至 `$APPDATA/com.zhanglx.tablesmith/tmp/` 并唤起系统原生打印面板 |
| | 40 | `save_text_artifact` | `FS` | `{ targetPath: string, content: string }` | `{ savedPath: string }` | 仅放行 `.tablesmith-steps.json` 与 `.svg`（上限 `20 MB`），执行目录白名单与防覆盖原子落盘 |
| | 41 | `save_binary_file` | `FS` | 二进制请求体 `Uint8Array` + 头部 `x-target-path` | `{ savedPath: string }` | 仅放行 `.png`（上限 `50 MB`）且校验 PNG 文件魔数 `\x89PNG\r\n\x1a\n`，防覆盖原子落盘 |
| | 42 | `get_unique_filepath` | `FS` | `{ path: string }` | `string` | 预览计算防覆盖递增后的目标路径（`name (1).ext`，探测上限 10,000 次） |
| | 43 | `show_in_folder` | `FS` | `{ path: string }` | `()` | 校验文件真实存在后，Windows 调 `explorer.exe /select,`（参数隔离传递非拼接 shell），macOS 调 `open -R` |
| | 44 | `cancel_task` | `R` | `{ taskId: string }` | `boolean` | 命中运行中任务立即触发中断，未登记任务记入 `cancelled_before_register` 预取消表，两种情况均返回 `true` |

---

## 4. 核心后端子系统算法与工程设计

### 4.1 多源保真导入管线、ECMA-376 格式器与表头规整器

```mermaid
sequenceDiagram
    participant U as 用户 (选择/拖放/粘贴)
    participant FE as React / useFileImport
    participant RS as Rust import & AuthorizedReadRegistry
    participant WK as 隔离 Worker (仅罕见兜底/xls公式补读)
    participant DB as DuckDB 专用写连接

    alt 文件导入 (原生对话框或原生窗口拖放)
        U->>RS: pick_open_files("import") 或原生 Window DragDropEvent::Drop
        RS->>RS: canonicalize + 拒符号链接 -> 写入进程级 AuthorizedReadRegistry
        RS-->>FE: 返回路径列表或登记完成后 emit("tablesmith://files-dropped")
    end
    FE->>FE: 分配 taskId + 创建 Channel<TaskProgressPayload>
    FE->>RS: invoke("import_file_to_workspace", { path, taskId, onProgress })
    RS->>RS: verify_read_allowed(path) + 扩展名白名单 + 文件<=200MB + 共享只读句柄 + 加密头嗅探
    alt 主路径: Rust 原生流式解析 (xlsx/xlsm/xlsb/xls[BIFF+伪HTML+XML]/ods/csv/tsv/txt/json/jsonl/ndjson/yaml/yml/xml/xsd)
        RS->>RS: BoundedReader(ZIP<=1GB) + 5级编码探测 + 保真解析 + ECMA-376格式渲染 + 表头与多块规整
        RS->>DB: 校验列数<=1024 / 行数<=500万, Appender 每10,000行写入 s_与稀疏 m_ 并推送进度
        DB-->>RS: ACID 事务提交返回 DatasetMeta + workspaceBytes
        alt xls / xlsb 含待补读复杂公式 (formulasPending == true)
            RS-->>FE: { kind: "needsFormulaBytes", dataset, workspaceBytes }
            FE->>RS: invoke("read_file_bytes", { path }) [二次核验 verify_read_allowed]
            FE->>WK: 仅提取稀疏公式坐标 [row, col, formula]
            FE->>RS: invoke("append_sheet_formulas", { datasetId, patches })
        else 常规直接完成
            RS-->>FE: { kind: "imported", dataset, workspaceBytes }
        end
    else 罕见非标容器兜底路径
        RS-->>FE: { kind: "needsFallback", fileName, fileType, reason }
        FE->>RS: invoke("read_file_bytes", { path }) [二次核验 verify_read_allowed]
        FE->>WK: SheetJS 解析并按 50,000 行分片发送 RawWorkbook
        FE->>RS: invoke("import_raw_workbook", { ..., sessionId, chunkIndex, isLastChunk })
        RS->>DB: 流式写入并在末片原子提交
        RS-->>FE: { sessionId, dataset, workspaceBytes }
    end
```

**关键工程实现细节**：
1. **Windows 共享只读句柄与 ZIP 解压比熔断（`bounded_io.rs`）**：
   - 在 Windows 平台使用 `std::os::windows::fs::OpenOptionsExt::share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)` 打开源文件，使用户无需关闭正在桌面 Excel 中查看的表格即可直接导入表匠；
   - 读取 `.xlsx`/`.xlsm`/`.xlsb`/`.ods` 内每个 ZIP 成员流（含走 `needsFallback` / `needsFormulaBytes` 调用 `read_file_bytes` 前的 ZIP 整包预检）时，统一套入自定义 `BoundedZipReader`（维护工作簿级 `Arc<AtomicU64>` 累计解压字节数上限 `1 GB` 及单文件流上限 `512 MB`），在 `Read::read` 每次返回时原子累加，一旦越界立即返回 `AppError::MaliciousContent`，确保任何压缩炸弹均无法越过 Rust 边界进入前端 Worker。
2. **ECMA-376 数字格式渲染引擎（`numfmt.rs`）**：
   - 将格式串按未引号包裹的 `;` 拆分为最多 4 段（`正数;负数;零;文本`），提取条件谓词如 `[>=10000]`、剥离色彩标记 `[Red]` 与区域货币前缀 `[$¥-804]`（保留货币字面符 `¥`）；
   - 通过词法令牌流精确区分日期时间格式（含未转义的 `y`/`m`/`d`/`h`/`s`/`AM/PM`/`aaa`/`aaaa`，且紧邻 `h` 后或紧邻 `s` 前的 `m` 识别为分钟而非月份）与数值格式（`0`、`#`、`?`、`.`、千分位 `,`、缩放末尾 `,`、`%`、`E+`/`E-`）；
   - 内置完整 zh-CN Excel 格式编号查表（`14 -> "yyyy/m/d"`、`27/28/29/30/31/55/56/57/58` 中文年月日及 `32/33` 中文时分秒），确保格式化结果与中文版桌面 Excel `Range.Text` 逐字符一致。
3. **JSON/YAML/XML 列数上限早停保护**：在展平嵌套 JSON 对象、多文档 YAML 或不规则 XML 树时，哈希表维护有序唯一列名集合；一旦单表列数触及 `1,024` 列硬上限或行数触及 `5,000,000` 行硬上限，立即终止解析并返回带明确维度说明的 `INVALID_INPUT` 错误，杜绝动态 UUID 键名引发超宽表 DDL 崩溃。

---

### 4.2 百万行虚拟分页、透明覆写叠加 SQL 与 Kahan 选区汇总

1. **零开销 / 按需覆写叠加 SQL 构造器（`query_builder.rs`）**：
   - 当目标表 `editCount == 0` 时，直接查询基表 `s_<id>`，完全不生成 `WITH` 子句或 `LEFT JOIN`，保持最快扫描路径；
   - 当 `editCount > 0` 时，生成仅针对存在活跃编辑行的紧凑 CTE，并在投影、筛选与排序表达式中统一使用覆盖值：
     ```sql
     WITH active_edits AS (
         SELECT row_id, col_idx,
                arg_max(new_value, edit_id) AS val,
                arg_max(new_num,   edit_id) AS num,
                arg_max(new_date,  edit_id) AS dt
         FROM e_<sheet_id>
         WHERE status = 'active'
         GROUP BY row_id, col_idx
     )
     SELECT s.__row_id,
            COALESCE(e0.val, s.c_0) AS c_0,
            -- 其余列按需展开
     FROM s_<sheet_id> s
     LEFT JOIN active_edits e0 ON e0.row_id = s.__row_id AND e0.col_idx = 0
     WHERE <参数化绑定过滤谓词 (?)>
     ORDER BY
         -- 空值恒排尾: 先排非空标识 (CASE WHEN val = '' THEN 1 ELSE 0 END ASC), 再排索引值, 最后 __row_id ASC 保稳定排序
         CASE WHEN COALESCE(e0.val, s.c_0) = '' THEN 1 ELSE 0 END ASC,
         COALESCE(e0.num, s.n_0) DESC NULLS LAST,
         s.__row_id ASC
     LIMIT ? OFFSET ?;
     ```
   - 拿到当前页 `200` 个 `__row_id` 后，若 `has_display || has_formulas`，执行单条主键点查 `SELECT row_id, col_idx, display_text, formula_text FROM m_<sheet_id> WHERE row_id IN (...)`，并在 Rust 内存中对已出现在 `edited` 映射中的 `(row_id, col_idx)` 自动剔除其 `display_text` 与 `formula_text`，严格落实 `SRS.md §5.2.2` 五态单元格真值表。
2. **排序/筛选视图序一致的表内搜索与选区复制**：
   - `search_sheet` 与 `copy_sheet_range` 均复用与 `query_sheet_page` 完全相同的 `WHERE` 与 `ORDER BY` 子查询，通过 `ROW_NUMBER() OVER (<当前 ORDER BY>) - 1 AS view_row_idx` 计算每一行在当前排序筛选视图中的精确 0-based 行号；
   - 选区数值汇总统一调用 DuckDB 内置 Kahan 补偿求和函数 `FSUM(eff_num)` 与 `AVG(eff_num)`，消除百万行浮点数累加舍入漂移。

---

### 4.3 安全 AST 表达式编译器与 11 类向量化体检引擎

1. **四阶段白名单 AST 编译器（`expr_ast.rs`）**：
   - **阶段 1（Lexer）**：识别 `[列名]`（支持 `]]` 转义）、数字字面量、单双引号字符串、布尔字面量、标识符、算术与比较算子、括号与逗号，记录每个 Token 的起止字符偏移量；
   - **阶段 2（Recursive Descent Parser）**：构建强类型 `ExprNode` 语法树，强制最大递归深度 `≤ 64`；
   - **阶段 3（Static Validator）**：核验所有列引用均在当前表 `headers` 中（映射为内部安全列下标 `col_idx`），核验所有函数名均属于固定枚举的 `27` 个白名单函数并校验参数个数区间；
   - **阶段 4（Typed SQL Codegen）**：将每个 `ExprNode` 编译为携带 `ValBundle { text_sql, num_sql, err_sql }` 三元组的内联参数化 DuckDB SQL 表达式（所有字符串常量一律压入参数数组 `params: Vec<Value>` 并输出 `?` 占位符，**生成 SQL 中零用户输入字面量**）。
   - **27 函数向量化 SQL 映射要点**：
     - 字符截取与长度函数（`LEFT`、`RIGHT`、`MID`、`LEN`）统一映射至 DuckDB Unicode 字符级函数 `left(s, n)`、`right(s, n)`、`substring(s, start, len)`、`length(s)`（DuckDB 原生按 UTF-8 码点而非字节计数，天然保证中文不截断乱码）；
     - `ROUND(x, d)` 实现 Excel 对称远离零四舍五入：`CASE WHEN x >= 0 THEN floor(x * pow(10, d) + 0.5) / pow(10, d) ELSE ceil(x * pow(10, d) - 0.5) / pow(10, d) END`；
     - `DATEDIFF(d1, d2, unit)` 基于 `ts_parse_date` 转换的公历日期在标量函数中精确计算 `d2 - d1` 的整日差、整月差或整年差。
2. **11 类只读数据体检单遍合并扫描（`health.rs`）**：
   - 预计算行级豁免布尔列 `is_section_row`（数值画像列 `≥ 3` 且同行 `> 80%` 数值画像列为空或非数值）；
   - 将单列统计型体检（`formulaError`、`whitespace`、`numberAsText`、`nonNumeric`、`mixedDateFormat`、`typedInFormulaColumn`、`missing`）合并进单次全表向量化聚合扫描收集计数与 `reservoir / min(__row_id)` 前 20 个样本行号；对候选主键列与全列哈希执行并行 `GROUP BY` 检出 `duplicateKey` 与 `duplicateRow`；对数值列用 `quantile_cont(abs(n_i), 0.99)` 单遍检出 `outlier`；确保 100 万行 × 15 列全量 11 项体检总耗时稳定 `< 4.0 s`。

---

### 4.4 多值透视下钻与百万行基准/对比及 4 类 JOIN 引擎

1. **多值透视表与 `__is_total_row` 防歧义机制（`pivot.rs`）**：
   - 若存在列交叉字段 `colField`，先执行 `SELECT DISTINCT col_val ... LIMIT 201`：若返回 `201` 条立即中断报超 `200` 唯一值限制；否则按自然序固定列桶序列；
   - 使用 DuckDB `GROUPING SETS ((row_dims..., col_dim), (row_dims...), (col_dim), ())` 在**单次全表扫描**中同时基于原始明细计算主体交叉格、右侧行总计、底部列总计与右下角全表总计（求和统一用 `FSUM`），绝不对中间小计二次聚合；
   - 生成的透视物理表包含隐藏布尔列 `__is_total_row BOOLEAN NOT NULL`（仅底部列总计行由 `GROUPING(row_dim_0) == 1` 置为 `TRUE`，源数据中维度值恰为 `"总计"` 的业务行其 `__is_total_row` 为 `FALSE`），同时在 `sheets` / `sheet_steps` 的 `pivot_col_meta` 中精确记录每一输出列对应的 `colDimValue`（含空串 `""`）或 `'rowTotalMetric'`；
   - 前端双击单元格时，直接读取行数据 `row.isTotalRow` 构造 `DrillRowTarget`、读取列描述 `pivotCols[colIdx]` 构造 `DrillColTarget`，实现空串维度桶、字面 `"总计"` 业务行与系统总计格之间的 **100% 零歧义下钻**。
2. **跨表差异对比（`compare_sheets`）与 4 类 JOIN（`join_or_union_sheets`）**：
   - **规范化比较键生成**：对每个配对键列构造 `norm_key`——满足 15 位有效数字裸数字判据者格式化为标准十进制串（消除 `100` 与 `100.00` 形式差异），其余按文本叠加可选 `trim` / `lower`；
   - **差异对比单遍窗口分类**：左右两表（基准表 `B`、对比表 `T`）各自先过滤出空键行计数，再通过 `COUNT(*) OVER (PARTITION BY norm_key)` 将 `cnt > 1` 的行直接分离标记为 `重复键（基准表）` / `重复键（对比表）`；对两侧唯一键子集执行向量化 `FULL OUTER JOIN`，逐一比对共有非键列生成变更列名串，将未变化行计入 `summary.unchanged` 并仅将差异行写入 `tv_<uuid>` 物理结果表；
   - **4 类 JOIN 行数安全门禁**：在 `duplicateMode == 'all_matches'` 下，先通过轻量键频次内积 `SUM(left_cnt * right_cnt)` 预估连接结果总行数；若预估超过 `5,000,000` 行上限则立即在毫秒内拒绝并提示多对多笛卡尔膨胀风险，防止写爆磁盘。

---

### 4.5 流式多格式写出器与沙箱化嵌入式 Typst 矢量 PDF 引擎

1. **O(1) 常量内存 `.xlsx` 多工作表写出器（`xlsx_writer.rs`）**：
   - 启用 `rust_xlsxwriter::Workbook` 的 `add_worksheet_with_constant_memory()` 模式，每写满一行即流式压缩刷入临时磁盘文件，不在内存中缓存整表单元格对象；导出 50 万行 × 15 列 `.xlsx` 额外内存稳定低于 `60 MB`；
   - 单元格与 JSON 无损往返类型分流：定义 `isLosslessNumericLiteral(s)` 为「满足 `isExactComparableNumber(s)` 且将该值解析为 `f64` 再经与导入层一致的 `format_f64_raw` 函数格式化（基于 `ryu` 且整数浮点剥离 `.0`、`-0.0` 归一为 `0`）所得字符串与原串 `s` 逐字符全等（自动排除 `"19.50"` 小数末尾零、`"+123"` 正号前缀与 `"1.5E+02"` 科学计数变体）」。在 `valueMode == 'raw'` 时，`.xlsx` 写出器对满足 `isLosslessNumericLiteral(s)` 的值调 `write_number(row, col, f64)`，精确匹配 `"TRUE"` / `"FALSE"` 的值调 `write_boolean(row, col, bool)`（导回标准化还原为 `"TRUE"` / `"FALSE"`），其余一切值一律调 `write_string(row, col, s)`；`valueMode == 'excel'` 时全列统一调 `write_string`；JSON 写出器同样仅对满足 `isLosslessNumericLiteral(s)` 的值输出 JSON Number，其余一律输出精确 JSON String，从数学上保证 5 格式往返逐字符 100% 全等。
2. **沙箱化 `TypstWorld` 与打包静态字体多页矢量 PDF 编译器（`pdf_typst.rs`）**：
   - **虚拟文档内存沙箱与打包静态字体隔离加载（`SandboxedReportWorld`）**：
     - `library()`：标准排版库实例（`OnceLock` 全局单次构建）；
     - `book()` & `font()`：进程首次编译 PDF 时通过 `OnceLock<FontStore>` **仅扫描并加载应用安装包内置 `resources/fonts/` 目录（仅在 `#[cfg(debug_assertions)]` 调试构建中保留 `CARGO_MANIFEST_DIR/resources/fonts` 源码目录兜底，Release 生产构建彻底剔除源码路径兜底）下的 9 个官方静态 `SIL OFL-1.1` 字体文件**（`typst_kit::fonts::scan`），彻底禁用 `typst_kit::fonts::system()` 操作系统字体扫描、启发式系统字体路径猜测以及 `typst-kit` 的 `embed-fonts` 内置西文字体，确保同一份 `ReportDocumentSpec` 在任何机器上产出的 PDF 字形与分页位置 100% 一致；
     - `source(FileId)` 与 `file(FileId)`：**仅映射纯内存中的根虚拟文档 `/main.typ` 以及内存哈希表中已通过 XML 良构与安全净化的虚拟图表文件 `/charts/<block_id>.svg`（移除外部 `xlink:href` / `<script>` / `<foreignObject>` 标签）**；模板编译期间任何其他路径访问一律直接返回 `FileError::AccessDenied`，物理阻断 Typst 标记指令读取任意用户磁盘文件；
   - **标题/正文字体回退链、跨页长表与防孤行模板生成规范**：
     - 依据 `ReportDocumentSpec` 的 `headingFont` 与 `bodyFont` 枚举（`'sans'` | `'serif'`，默认均为 `'sans'`）生成西文优先、中文紧随的确定性字体链：`sans → ("Inter", "Noto Sans SC")`、`serif → ("Source Serif 4", "Noto Serif SC")`，代码与等宽数字场景统一生成 `("JetBrains Mono", <当前西文>, <当前中文>)`，并显式设置 `#set text(..., fallback: false)` 锁定仅使用内置字体；
     - 页面设定 `#set page(paper: "a4", flipped: <landscape>, margin: (top: 20mm, bottom: 18mm, x: 16mm), header: ..., footer: context [...])`；
     - 数据摘要表生成 `#table(columns: ..., stroke: 0.5pt + rgb("#cbd5e1"), table.header(repeat: true, ...), ...)`，天然实现任意跨页自动重复表头且同行单元格不跨页撕裂；
     - 图表块包裹 `#block(breakable: false, width: 100%)[...]`，小节标题设定 `#set heading(hanging-indent: 0pt); #show heading: set block(sticky: true)` 杜绝标题孤悬页尾。


---

## 5. 前端架构、五大业务视图组件设计与视觉 Token 体系

### 5.1 路由拓扑、按需代码分割与应用壳层树

前端采用 `MemoryRouter` 管理五个顶层路由，首屏仅同步加载壳层与数据源看表核心模块（`DataSourceView`），其余四个重型业务视图（特别是包含 `echarts 6.1` 的图表与报告视图）通过 `React.lazy` + `Suspense` 按路由拆包懒加载，确保冷启动首包解析执行耗时最小化（支撑 `PERF-01 ≤ 1.5 s`）：

| 路由路径 | 视图组件 | 捆绑分包策略 | 顶栏上下文联动行为 |
| :--- | :--- | :---: | :--- |
| `/` | `DataSourceView` | 首屏核心包（Eager） | 切换数据源/工作表重置临时列筛选、搜索条与选区；按需渲染公式栏与导入说明条 |
| `/convert` | `ConvertView` | 异步分包（Lazy） | 实时同步当前激活数据源与工作表；支持单表导出或同源多工作表勾选打包 `.xlsx` |
| `/chart` | `ChartView` | 异步分包（Lazy，含 ECharts） | 切换工作表时依据 `columnProfiles` 自动推导默认 X/Y 轴，可选读取未提交加工预览 |
| `/process` | `ProcessView` | 异步分包（Lazy） | 挂载时调 `get_sheet_steps` 恢复当前表持久化步骤链；支持带入体检一键修复模板 |
| `/report` | `ReportView` | 异步分包（Lazy，含 ECharts） | 跨数据源自由引用多张工作表构建 KPI、矢量图表与跨页摘要表，实时渲染 A4 分页预览 |

### 5.2 分层状态管理模型（严格遵守 React 19 纯渲染准则）

1. **Zustand 全局 Store（`src/store/useDataStore.ts`）精确状态边界**：
   - 仅存放跨视图共享的轻量级元数据与持久化偏好，**严禁在全局 Store 中存放任何单元格行数组、ECharts 实例或 AG Grid API 引用**：
   ```typescript
   export interface DataStoreState {
     isInitialized: boolean;
     datasets: DatasetMeta[];
     activeDatasetIndex: number;
     activeSheetIndex: number;
     lastExportDir?: string;
     workspaceBytes: number;
     themeMode: 'light' | 'dark' | 'system';
     systemPrefersDark: boolean;
     sidebarCollapsed: boolean;
     tableZoom: number;                         // 70 ~ 160
     valueMode: ValueMode;                      // 'excel' | 'raw'
     recentHistory: RecentFileRecord[];         // 上限 25 条元数据
     pendingStepTemplate: RecipeStep | null;    // 体检抽屉跳转至数据处理视图的一次性待执行步骤信箱
     lastRecordedRecipe: RecipeStep[] | null;   // 供切换同结构表后顶部浮现快捷重放入口
     toasts: ToastItem[];
   }
   ```
   - 所有派生属性（如 `effectiveDark = themeMode === 'system' ? systemPrefersDark : themeMode === 'dark'`、当前激活 `activeDataset` 与 `activeSheet`）均通过纯函数选择器在 Render 阶段即时计算，禁止使用 `useEffect` 同步镜像状态。
2. **局部视图状态与外部实例治理**：
   - 搜索关键词、选区逻辑坐标 `{ r1, c1, r2, c2 }`、列冻结列表、表达式输入草稿、透视维度草稿、弹窗开关全部内聚于对应视图或子组件的 `useState` / `useReducer`；
   - ECharts 实例统一保存在 `useRef<echarts.EChartsType | null>(null)` 中：挂载时初始化并绑定 `ResizeObserver`，配置或主题变化时调用 `chartRef.current.setOption(option, { notMerge: true })`，卸载时在 `useEffect` 清理函数中依次断开 `ResizeObserver` 并调用 `chartRef.current.dispose()`。

### 5.3 五大业务视图详细交互与数据流规格

1. **`DataSourceView`（数据源看表、体检与受控纠错）**：
   - **虚拟表格数据源桥接**：`VirtualDataGrid` 配置 `rowModelType="infinite"`、`cacheBlockSize={200}`、`maxBlocksInCache={25}`、`maxConcurrentDatasourceRequests={2}`、`blockLoadDebounceMillis={40}`；列 `colId` 固定采用下标字符串 `"c0"`, `"c1"`…（彻底免疫列名含 `.` 或 `__proto__` 导致的路径解析故障）；`getRowId` 固定取 `String(params.data.rowId)`；
   - **受控编辑链路**：默认 `editable={false}`；开启「纠错编辑」开关后，单元格提交编辑触发 `apply_cell_edit`，成功后调用 `gridApi.refreshInfiniteCache()` 局部刷新当前缓存块并同步更新 `SheetMeta.editCount` 徽标；打开右侧 `HealthCheckDrawer` 或 `CellEditAuditDrawer` 采用非阻塞侧滑抽屉，主表保持可滚屏对照定位。
2. **`ConvertView`（多格式互转与 SQL 建表导出）**：
   - 左侧展示源表信息卡片与工作表范围选择器（导出 `.xlsx` 时开放当前数据源多工作表复选列表及单表重命名输入），中部为 6 种目标格式卡片网格与格式专属参数表单（CSV 分隔符/BOM/公式前缀防护、JSON 缩进、SQL 表名/DDL 开关/批次大小、值模式切换），底部常驻目标目录预览与「立即导出」主操作按钮。
3. **`ChartView`（双轴交互图表工作台）**：
   - 左侧配置栏分四组：图型选择（6 大图型 + 柱状并排/堆叠/百分比堆叠分段器）、维度与多序列绑定（双轴组合模式下每条序列独立渲染 `[柱|线]` 与 `[左轴|右轴]` 胶囊切换器）、聚合采样策略（`> 2,000` 行默认分组聚合）、视觉外观（8 套色板卡片、20%~80% 明度滑杆、数值标签开关、网格线开关、X 轴旋转角）；右侧画布顶部展示聚合状态提示与「导出 2x PNG」「导出矢量 SVG」按钮。
4. **`ProcessView`（高级数据加工与多值透视工作台）**：
   - 顶部常驻「步骤链（Recipe）流水线横条」（展示步骤胶囊序列、撤销、重置、导出步骤、加载步骤、另存为新工作表、二次确认覆盖当前工作表；当 `lastRecordedRecipe` 非空且当前表 `steps.length === 0` 时展示「在当前表重放刚才的 N 个步骤」横幅）；
   - 左侧工具栏划分为 6 个紧凑功能页签：`清洗规整`、`复合筛选`、`公式计算列`（双模式编辑器 + 150 ms 防抖 `preview_expression` 前 5 行预览表）、`合规脱敏`、`数据透视表`（四象限选择器 + 无截断搜索切片器）、`对比与关联`（基准/对比 Compare、4 类 JOIN 双模式、多表 Union）；
   - 右侧主预览区复用 `VirtualDataGrid`（传入 `useWorkingSteps: true` 或临时视图 `tempSheetId`）：处于透视表预览时，底部 `isTotalRow === true` 的列总计行自动套用加粗顶边线样式，双击任一数值格根据 `row.isTotalRow` 与 `sheetMeta.pivotCols` 调 `pivot_drill_detail` 打开 `PivotDrillModal`。
5. **`ReportView`（模块化 A4 多页矢量报告工作台）**：
   - 左侧 `360px` 模块编排栏管理全局页面参数（纵/横向、页眉文案、页码开关，以及均带可见标签与 `aria-label` 的 **「标题字体」** 与 **「正文字体」** 选择器：`黑体 [Inter + 思源黑体]` / `宋体 [Source Serif 4 + 思源宋体]`，默认均为黑体）与可上下排序的模块卡片流（首次打开自动初始化 `header + kpiRow + chart + summaryTable` 四段式模板）；
   - 右侧灰底画布按 `210 : 297`（或横向 `297 : 210`）比例实时预览各模块内容并同步反映所选标题与正文字体族（`kpiRow` 调 `query_kpi_metrics`、`summaryTable` 调 `query_sheet_page`、`chart` 直接挂载受控 ECharts 组件实例而非注入原始 SVG HTML 字符串、`markdownNotes` 经 `markdownSanitizer` 渲染纯安全 React 节点树，全程零 `dangerouslySetInnerHTML`）；
   - 点击「导出矢量 PDF」或按 `Ctrl/Cmd+P` 打印时，先对报告中所有 `chart` 模块调用 `svgChartExporter` 提取纯净 `<svg>` 字符串填入 `ReportDocumentSpec`，随后调用 `export_vector_pdf`（打印时传 `printPreview: true`）在 Rust Typst 沙箱内仅使用内置静态字体毫秒级编译多页矢量 PDF 并落盘或唤起系统原生打印面板。

### 5.4 全站快捷键焦点仲裁状态机

```mermaid
flowchart TD
    Key["全局 keydown 事件捕获"] --> EscTop{"按键为 Esc?"}
    EscTop -->|"是"| EscStack["按浮层栈自顶向下关闭最顶层并 stopPropagation:\n二次确认框 -> 导出/明细模态框 -> 体检/审计抽屉\n-> 浮动搜索条 -> 正在编辑的单元格"]
    EscTop -->|"否"| ModalCheck{"存在顶层阻塞模态框 [data-modal-blocking=true]?"}
    ModalCheck -->|"是"| IgnoreGlobal["交由弹窗内部处理"]
    ModalCheck -->|"否"| KeyKind{"按具体组合键精细化焦点仲裁 (严格对齐 SRS §4.4)"}
    KeyKind -->|"Ctrl/Cmd + O"| OpenFile["preventDefault + 触发原生多选导入对话框 (不受输入框或文本选区影响)"]
    KeyKind -->|"Ctrl/Cmd + P (处于 /report)"| PrintReport["preventDefault + 调 export_vector_pdf(printPreview:true) 唤起系统打印"]
    KeyKind -->|"Ctrl/Cmd + F (含表格视图)"| OpenSearch["preventDefault + 展开并聚焦当前表格浮动搜索条"]
    KeyKind -->|"Ctrl/Cmd + C"| CopyCheck{"焦点在 input/textarea/contenteditable\n或 window.getSelection() 非折叠选区?"}
    CopyCheck -->|"是"| NativeCopy["放行系统默认文本复制 (如复制公式栏文本)"]
    CopyCheck -->|"否"| CopyRange["若存在表格逻辑选区 -> 调 copy_sheet_range 写剪贴板"]
    KeyKind -->|"Ctrl/Cmd + Z / Y / Cmd+Shift+Z"| UndoCheck{"焦点在可编辑 input/textarea/contenteditable?"}
    UndoCheck -->|"是"| NativeUndo["放行输入框原生文本撤销/重做"]
    UndoCheck -->|"否"| UndoCtx["DataSourceView(编辑态) -> undo/redo_cell_edit\nProcessView -> undo_step"]
```

### 5.5 视觉设计 Token 体系与明暗无缝映射

全局样式在 `:root`（浅色）与 `html.dark`（深色）上定义语义化 CSS 变量，同步驱动 Tailwind CSS 4 样式、AG Grid 37 Theming API（`themeQuartz.withPart(isDark ? colorSchemeDark : colorSchemeLight).withParams(...)`）及 ECharts 6.1 主题参数，确保切换瞬间零白块闪烁：

| 语义 Token 名称 | 浅色模式（Light）色值 | 深色模式（Dark）色值 | 应用组件范围 |
| :--- | :---: | :---: | :--- |
| `--ts-bg-canvas` | `#f8fafc`（Slate 50） | `#0b0f19` | 应用底层背景、报告预览底衬 |
| `--ts-bg-surface` | `#ffffff` | `#0e1524` | 主工作区面板、表格实底背景、配置面板 |
| `--ts-bg-elevated` | `#f1f5f9`（Slate 100） | `#111827` | 侧边栏、状态栏、模态弹窗主体、偶斑马纹行（`#0f172a`） |
| `--ts-bg-header` | `#f1f5f9` | `#162032` | AG Grid 表头、分组栏、筛选浮层头部 |
| `--ts-border-subtle` | `#e2e8f0`（Slate 200） | `#1e293b` | 单元格水平/垂直格网分割线、列表内分隔线 |
| `--ts-border-strong` | `#cbd5e1`（Slate 300） | `#334155` | 输入框边框、弹窗外框、冻结列分隔线 |
| `--ts-text-primary` | `#0f172a`（Slate 900） | `#f1f5f9` | 单元格正文、标题、主按钮标签（对比度 `> 13:1`） |
| `--ts-text-secondary` | `#475569`（Slate 600） | `#94a3b8` | 辅助说明、状态栏次要信息、行号（对比度 `≥ 5.2:1`） |
| `--ts-accent-primary` | `#2563eb`（Blue 600） | `#3b82f6`（Blue 500） | 主操作按钮、当前命中搜索描边、选区边框 |
| `--ts-badge-formula` | `#16a34a`（Green 600） | `#22c55e`（Green 500） | 未修改公式单元格右上角三角标记 |
| `--ts-badge-edited` | `#d97706`（Amber 600） | `#f59e0b`（Amber 500） | 受控编辑覆写单元格右上角三角标记 |

**8 套内置专业图表调色板基准色序（`chartOptionBuilder.ts`）**：
- `business`（商务经典）：`#2563eb`, `#0ea5e9`, `#14b8a6`, `#6366f1`, `#8b5cf6`, `#f59e0b`
- `tech`（科技青靛）：`#06b6d4`, `#3b82f6`, `#8b5cf6`, `#10b981`, `#f43f5e`, `#eab308`
- `morandi`（莫兰迪雅致）：`#6b8e9b`, `#8fa89b`, `#c49a84`, `#9e8fb2`, `#b8a88a`, `#7c8b99`
- `sunset`（日落暖调）：`#ea580c`, `#f97316`, `#f59e0b`, `#e11d48`, `#d946ef`, `#8b5cf6`
- `ocean`（深海蔚蓝）：`#0284c7`, `#0369a1`, `#0891b2`, `#0d9488`, `#2563eb`, `#4f46e5`
- `purple`（极光紫韵）：`#7c3aed`, `#9333ea`, `#c026d3`, `#6366f1`, `#ec4899`, `#3b82f6`
- `emerald`（森林翠绿）：`#059669`, `#10b981`, `#0d9488`, `#65a30d`, `#0284c7`, `#eab308`
- `amber`（琥珀流金）：`#d97706`, `#f59e0b`, `#ea580c`, `#ca8a04`, `#0d9488`, `#2563eb`
（所有色板支持按 HSL 明度通道在 `20% ~ 80%` 范围动态插值计算，并统一为 `series.label` 注入 `textBorderWidth: 3`、`textBorderColor: isDark ? '#0f172a' : '#ffffff'`、`color: isDark ? '#f8fafc' : '#0f172a'`。）

---

## 6. 性能工程、并发控制与内存治理架构

### 6.1 全量 15 项性能 SLA 分层耗时预算拆解

严格对齐 [`SRS.md §6.1.1`](SRS.md) `PERF-01 ~ PERF-15` 指标，将每一条端到端耗时拆解至后端执行层、IPC 序列化层与前端渲染层进行硬预算管控：

| SLA 编号 | 业务场景（15 列基准数据集） | 总预算上限 | Rust / DuckDB 层预算 | IPC 传输预算 | 前端渲染预算 | 核心技术保障手段 |
| :--- | :--- | :---: | :---: | :---: | :---: | :--- |
| **PERF-01** | 应用冷启动至首屏可交互 | `≤ 1.5 s` | `≤ 350 ms` | `≤ 40 ms` | `≤ 1,110 ms` | `workspace_init` 仅读元数据表；次级重型视图与 Typst 字体库全部懒加载 |
| **PERF-02** | 10 万行 CSV 流式导入至首屏 | `≤ 2.0 s` | `≤ 1,650 ms` | `≤ 50 ms` | `≤ 300 ms` | 零拷贝字节切片解析 + DuckDB `Appender` 每 10,000 行批刷盘 |
| **PERF-03** | 100 万行 CSV（150 MB）导入至首屏 | `≤ 12.0 s` | `≤ 11,400 ms` | `≤ 100 ms` | `≤ 500 ms` | 流式扫描列画像 + `Appender` 批量写入，前端仅拉首屏 200 行 |
| **PERF-04** | 5 万行带格式公式 `.xlsx` 导入 | `≤ 3.5 s` | `≤ 3,150 ms` | `≤ 80 ms` | `≤ 270 ms` | `calamine` + `quick-xml` 单遍提取格式表，仅不相等格写入稀疏 `m_` 表 |
| **PERF-05** | 100 万行连续快速虚拟滚屏 | `≥ 55 fps` / 块 `≤ 80 ms` | `≤ 45 ms` | `≤ 15 ms` | `≤ 20 ms` | `__row_id` 主键定位 + 本页 200 行 `m_` 点查；AG Grid DOM 行池复用 |
| **PERF-06** | 100 万行全表关键词搜索 | `≤ 800 ms` | `≤ 700 ms` | `≤ 50 ms` | `≤ 50 ms` | DuckDB 多线程向量化字符串扫描 + `LIMIT 10000` 命中坐标截断 |
| **PERF-07** | 100 万行单列筛选或多列排序 | `≤ 1.5 s` | `≤ 1,350 ms` | `≤ 40 ms` | `≤ 110 ms` | 直接在伴生 `n_<i> DOUBLE` / `d_<i> BIGINT` 列上执行 SIMD 比较与归并排序 |
| **PERF-08** | 100 万行 AST 复合表达式物化 | `≤ 2.0 s` | `≤ 1,850 ms` | `≤ 40 ms` | `≤ 110 ms` | AST 直接编译为原生 DuckDB 向量化列算子，零逐行脚本解释器开销 |
| **PERF-09** | 100 万行 2 级行 × 列交叉 × 3 度量透视 | `≤ 1.5 s` | `≤ 1,350 ms` | `≤ 40 ms` | `≤ 110 ms` | `GROUPING SETS` 单遍并行哈希聚合同时产出主体格与三类总计 |
| **PERF-10** | 100 万行透视双击源明细下钻 | `≤ 600 ms` | `≤ 480 ms` | `≤ 30 ms` | `≤ 90 ms` | 确定性谓词下推物化 `tv_<uuid>` 并立即返回首页 200 行虚拟页 |
| **PERF-11** | 50 万 vs 50 万行基准对比 / 4 类 JOIN | `≤ 3.5 s` | `≤ 3,250 ms` | `≤ 50 ms` | `≤ 200 ms` | 规范化键分区窗口计数 + 并行哈希 `FULL OUTER JOIN` |
| **PERF-12** | 100 万行 11 类只读体检扫描 | `≤ 4.0 s` | `≤ 3,800 ms` | `≤ 60 ms` | `≤ 140 ms` | 多规则合并为单遍向量化聚合表达式 + 近似/精确分位数下推 |
| **PERF-13** | 100 万行图表分组聚合绘制 | `≤ 1.0 s` | `≤ 750 ms` | `≤ 40 ms` | `≤ 210 ms` | 后端分组压缩至 `≤ 2,000` 点位后交由 ECharts Canvas 渲染 |
| **PERF-14** | 10 页含 4 矢量图与 300 行表 PDF 编译 | `≤ 500 ms` | `≤ 360 ms` | `≤ 70 ms` | `≤ 70 ms` | 字体槽位内存常驻缓存 + 增量编译生成 PDF 字节流 |
| **PERF-15** | 任意长耗时任务点击取消响应 | `≤ 300 ms` | `≤ 240 ms` | `≤ 20 ms` | `≤ 40 ms` | `CancellationToken` + 专属数据库连接 `InterruptHandle::interrupt()` |

### 6.2 DuckDB 单写多读连接池与零竞态任务取消架构

```mermaid
flowchart LR
    subgraph TR["TaskRegistry (Mutex: active_tasks + cancelled_before_register [TTL 60s])"]
        EntryR["读任务条目 (R / RW计算段)\nCancellationToken + 克隆读连接 InterruptHandle"]
        EntryW["写任务条目 (W 导入/步骤物化)\nCancellationToken + 专用写连接 InterruptHandle"]
    end

    CmdW["W 命令 (导入/编辑/步骤/删表)"] --> WriteConn["Mutex<Connection>\n唯一专用写连接 (ACID 串行)"]
    CmdR["R 命令 / RW 重计算段"] --> ReadClone["Connection::try_clone()\n每请求独立读连接"]
    CmdCancel["cancel_task(taskId)"] --> TR

    EntryR -.->|"精准 interrupt() 目标读连接\n不影响其他并发滚屏请求"| ReadClone
    EntryW -.->|"interrupt() + Appender 丢弃 + ROLLBACK"| WriteConn
    WriteConn --> DuckFile[("workspace.duckdb\n进程内共享存储实例")]
    ReadClone --> DuckFile
```

1. **读写隔离零锁阻塞**：所有分页滚屏、表内搜索、列去重值、体检、图表聚合及对比/关联的重计算阶段均通过 `Connection::try_clone()` 创建独立轻量连接并发执行；即使后台正在执行耗时 3 秒的 50 万行双表对比，用户在另一标签页滚动表格依然零等待（`≤ 80 ms`）。
2. **三类任务精准取消机制**：
   - **`R` 类任务**：调用专属克隆连接的 `InterruptHandle::interrupt()`，DuckDB 内核在当前向量批次（2,048 行）边界立即抛出中断错误，RAII 守卫释放连接；
   - **`RW` 类任务**：由于进程内 `Connection::try_clone()` 共享同一 DuckDB MVCC 实例，第一阶段直接在专属克隆连接上通过 `CREATE TABLE tv_<uuid> AS SELECT ...` 流式物化互不冲突的私有未登记表（零 Rust 内存行缓冲，若收到取消信号立即中断并由 `TempTableGuard` 执行 `DROP TABLE IF EXISTS tv_<uuid>`）；第二阶段获取专用写连接互斥锁仅用 `< 2 ms` 向 `temp_views` 元数据表插入一行登记记录（进入写锁前二次检查 `token.is_cancelled()`），实现零内存峰值与零读锁阻塞；
   - **`W` 类长事务任务**：流式解析与 `Appender` 循环每写入 `10,000` 行检查 `token.is_cancelled()`，同时向 `TaskRegistry` 挂载当前写连接 `InterruptHandle`；一旦触发取消，立即执行 `ROLLBACK` 销毁未提交表块。
3. **先取消后注册竞态防护（`cancelled_before_register`）**：当用户在极短时间内（如 `< 5 ms` 快速连切工作表）先发出了 `cancel_task(taskId)` 而工作线程尚未执行到 `registry.register(taskId)` 时，`cancel_task` 将该 `taskId` 记入带 `60 秒` 过期清理的 `cancelled_before_register` 哈希表；随后工作线程调用 `register(taskId)` 检测到命中即刻短路返回 `AppError::Cancelled`，实现 100% 确定性取消。

### 6.3 内存封顶与反压治理

- **前端恒定内存天花板（`< 250 MB`）**：Zustand 仅存表级描述；AG Grid `maxBlocksInCache: 25` 超出窗口自动驱逐旧块；ECharts 导出 SVG 使用离屏 `<div>` 渲染提取字符串后同步 `dispose()` 并移出 DOM；兜底 Worker 每 `50,000` 行等待后端 `import_raw_workbook` 确认落盘后再解析下一片（流控反压），空闲 `30 秒` 自动 `worker.terminate()`。
- **后端 Out-of-Core 外部溢写**：DuckDB `memory_limit` 按 `本机实际物理内存 × 40%` 动态设定（不设 4 GB 固定上限封顶），既在大内存工作站上充分利用列式缓存吞吐，又能在 8 GB 内存轻薄本上对 100 万行宽表执行多级透视或 `FULL OUTER JOIN` 时自动向 `$APPDATA/com.zhanglx.tablesmith/tmp/` 溢写压缩块完成计算，绝不引发系统级内存枯竭。

---

## 7. 安全架构、STRIDE 威胁模型与纵深防御实现

### 7.1 信任边界与四道强制校验关卡

```mermaid
flowchart LR
    Untrusted["非受信输入面\n1. 外部异构文件/压缩包\n2. 系统剪贴板文本/HTML\n3. WebView IPC 参数\n4. 报告 Markdown 与图表 SVG"] --> Gate1["关卡 1: 读写路径边界与单实例守卫\nAuthorizedReadRegistry 读取授权核验\n导出目录白名单 + canonicalize 防符号链接\n扩展名白名单 / 文件<=200MB / 防覆盖递增"]
    Gate1 --> Gate2["关卡 2: 流式解析防爆门禁\nBoundedZipReader <=1GB\nJSON<=512层 / YAML节点配额\nXML禁XXE+内部DTD配额 / 列<=1024"]
    Gate2 --> Gate3["关卡 3: 存储与计算隔离\nDuckDB 禁外部访问\n随机十六进制表名 + 100%参数化SQL\n27函数白名单 AST 编译器 (零eval)"]
    Gate3 --> Gate4["关卡 4: 交付沙箱与隐私防泄\nSandboxedReportWorld 虚拟内存文档+仅内置字体\n脱敏同步擦除 display/formula\n日志零业务数据 + Gitleaks 8.30.1 门禁"]
    Gate4 --> Trusted["受保护本地工作区与安全交付产物"]
```

### 7.2 `tauri.conf.json` CSP、`capabilities/default.json`、授权路径登记与测试边界

1. **生产级内容安全策略（`src-tauri/tauri.conf.json`）**：
   ```json
   {
     "app": {
       "withGlobalTauri": false,
       "security": {
         "csp": "default-src 'self'; script-src 'self'; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' asset: https://asset.localhost data: blob:; connect-src 'self' ipc: http://ipc.localhost; object-src 'none'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'"
       }
     }
   }
   ```
   （显式设置 `withGlobalTauri: false`，所有 Tauri 核心 IPC 仅允许通过编译期打包的受控 ES Module 导入，阻断运行时控制台或注入脚本读取全局 `window.__TAURI__`；`connect-src` 物理封死一切公网 HTTP/WebSocket 外联。）

2. **极小权限声明（`src-tauri/capabilities/default.json`）**：
   ```json
   {
     "$schema": "../gen/schemas/desktop-schema.json",
     "identifier": "default",
     "description": "Least-privilege capability baseline for Tablesmith V1.0.0",
     "windows": ["main"],
     "permissions": [
       "core:default"
     ]
   }
   ```
   （前端 WebView 不拥有任何直接文件系统访问权限，也不拥有直接调用原生文件打开/保存对话框的权限；所有对话框唤起、文件读取、文件导出与资源管理器定位均完全收敛在受信任 Rust `commands/` 层执行。）

3. **读取侧受信任路径登记表（`AuthorizedReadRegistry`）**：
   - `AppState` 在进程内存中维护 `AuthorizedReadRegistry`（内部为 `Mutex<HashSet<PathBuf>>`，仅存储 `std::fs::canonicalize` 后的常规文件真实物理路径，生命周期仅限本次运行，绝不落盘）；
   - **唯一合法登记途径（共 3 条，全部在 Rust 内完成，前端无法伪造）**：
     1. `pick_open_files({ purpose: 'import' })`：Rust 调用原生多选文件框，用户确认后逐个拒绝符号链接、执行 `canonicalize` 写入登记表并返回路径；
     2. `pick_open_files({ purpose: 'recipe' })`：Rust 调用原生单选文件框选择 `.tablesmith-steps.json`，登记后返回路径；
     3. 主窗口原生 `WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. })`：Rust 在窗口事件回调中同步完成 `canonicalize` 与 `AuthorizedReadRegistry` 登记后，再向前端发出 `tablesmith://files-dropped` 事件触发导入（前端 `onDragDropEvent` 仅处理拖放遮罩显隐，彻底根除 Tauri 内置 `tauri://drag-drop` 先于 `.setup()` 回调到达前端的登记时序竞态）；
   - **全覆盖读取拦截**：所有按路径读取用户磁盘文件的 IPC 命令（`import_file_to_workspace`、`read_file_bytes`、`read_recipe_file`）在打开文件前统一调用 `AuthorizedReadRegistry::verify_read_allowed(path)`——拒绝相对路径、`..` 与 UNC 路径，通过 `symlink_metadata` 拒绝一切符号链接，校验传入路径各段大小写与 `canonicalize` 真实路径逐段完全一致（防止大小写变体绕过），并核验路径存在于登记表内；未登记路径一律立即返回 `PERMISSION_DENIED`。「最近打开」历史仅存脱敏元信息，重新读取历史文件必须重新经过上述原生对话框或拖放登记。

4. **`TABLESMITH_APP_DATA_DIR` 与双环境变量 E2E 测试授权边界**：
   - `TABLESMITH_APP_DATA_DIR`：用于在本地桌面自动化测试时将工作区数据库 `workspace.duckdb`、外部溢写 `tmp/` 与诊断日志重定向至独立临时目录，避免测试污染用户日常工作区；单独设置该变量**不会**放宽任何文件读取或导出权限；
   - `TABLESMITH_E2E_GRANT_DIR`（E2E 测试读取授权口子）：**仅当进程同时设置了非空的 `TABLESMITH_APP_DATA_DIR` 与 `TABLESMITH_E2E_GRANT_DIR` 两个环境变量时**，`verify_read_allowed` 才将经 `canonicalize` 后严格位于 `TABLESMITH_E2E_GRANT_DIR` 目录树内部的常规非符号链接文件视同已登记（只设置其中任意一个变量时完全不生效）；
   - **安全边界论证**：操作系统环境变量只能在启动表匠子进程前由本机同一操作系统登录用户（如本地测试运行器 `tools/lib/desktop-app.cjs`）注入，渲染层 WebView 前端无法在运行期修改宿主 Rust 进程环境变量，因此该测试口子不跨越任何操作系统用户或进程信任边界，不构成越权攻击面。

5. **单实例运行与未签名发行包校验规约**：
   - 应用启动最外层挂载 `tauri-plugin-single-instance`，阻止同一用户会话并发拉起多个实例争抢 `workspace.duckdb` 写锁；
   - Windows 发行包（NSIS `.exe`、`.msi`、`-portable.zip`）不做商业 Authenticode 代码签名，macOS Apple Silicon（`aarch64-apple-darwin` `.dmg`）采用零年费 Ad-hoc 签名；所有官方 GitHub Release 草稿均随附覆盖全部产物的 `SHA256SUMS.txt` 与四套字体的 `LICENSE-*-OFL-1.1.txt`，引导用户在首次放行 Windows SmartScreen（「更多信息 → 仍要运行」）或 macOS Gatekeeper（右键「打开」或 `xattr -cr /Applications/Tablesmith.app`）前先校验 SHA-256 哈希。

### 7.3 STRIDE 十三大攻击面纵深防御实现矩阵

| 序号 | STRIDE 类别 | 具体威胁与攻击向量 | Rust / 前端硬性防御实现细节（`security.rs` 及各子系统） |
| :---: | :---: | :--- | :--- |
| 1 | Info Disclosure / Elevation | **前端被注入后伪造任意本地路径越权读取用户敏感文件** | `AuthorizedReadRegistry::verify_read_allowed` 在 `import_file_to_workspace`、`read_file_bytes`、`read_recipe_file` 入口强制拒绝相对路径、符号链接、大小写篡改路径及一切未经本次会话 Rust 原生对话框/窗口拖放登记的文件路径，直接返回 `PERMISSION_DENIED`；前端 `capabilities/default.json` 仅含 `core:default`。 |
| 2 | Tampering / Elevation | **导出目录穿越与符号链接（Symlink / NTFS Junction）逃逸** | `validate_export_target(target_path)` 先校验 `target_path` 本身若已存在 `std::fs::symlink_metadata` 且 `file_type().is_symlink()`（包含悬空文件级 Symlink）立即拒绝返回 `PERMISSION_DENIED`；再提取父目录调用 `std::fs::canonicalize()` 解析全部目录级符号链接/NTFS Junction 后的真实物理路径，验证其严格位于 `$APPDATA`、系统默认 `Downloads`/`Documents` 或 `workspace_meta.authorized_export_dirs` 真实路径前缀之下；拒绝任何 `..` 段、UNC 远程网络路径（`\\server\share`）及未授权目录。 |
| 3 | Tampering | **覆盖用户磁盘源文件或已有导出报表** | 源文件句柄强制只读；当合法普通 `target_path` 已存在同名普通文件时，`resolve_unique_path` 使用 `std::fs::symlink_metadata` 探测递增候选名 `name (k).ext`（若某递增候选名恰为文件或符号链接则一并跳过至下一序号）；落盘时使用 `OpenOptions::new().write(true).create_new(true)` 创建同目录随机后缀 `.tablesmith.tmp`、`sync_all()` 刷盘并在重命名前二次核验目标路径不存在符号链接后原子重命名。 |
| 4 | Tampering / Info Disclosure | **SQL 注入与数据库本地文件旁路读取** | 启动连接强制执行 `SET enable_external_access = false`（彻底锁死 `read_csv_auto`、`read_parquet`、`COPY TO` 等 DuckDB 外部访问指令）；表名校验 `^[0-9a-f]{32}$`，列名固定 `c_<i>`，用户输入值 100% 走 `params_from_iter` 参数绑定。 |
| 5 | Elevation | **表达式公式代码注入（RCE）** | `expr_ast.rs` 手写词法与递归下降解析器，仅允许 `27` 个纯计算函数枚举，括号嵌套 `≤ 64` 层，前端与后端零 `eval`、零 `new Function`。 |
| 6 | Denial of Service | **压缩包炸弹（`.xlsx`/`.ods` ZIP Bomb）** | `BoundedZipReader` 对单工作簿累计解压流硬限 `1 GB`、单内部条目硬限 `512 MB`，超限在流读取中途即时熔断。 |
| 7 | Info Disclosure / DoS | **XML 外部实体（XXE）与内部 DTD 指数放大** | `xml_xsd.rs` 扫描到 `<!DOCTYPE` 含 `SYSTEM` 或 `PUBLIC` 立即返回 `MALICIOUS_CONTENT`；无网络客户端依赖；内部实体替换维护累计展开节点预算 `200,000 + len * 20` 与最大递归深度 `64`。 |
| 8 | Denial of Service | **YAML 锚点别名指数放大（Billion Laughs）** | `yaml_safe.rs` 基于 `saphyr-parser` 事件流在 `failsafe` 模式下展开锚点时累加节点计数器，超出 `200,000 + len * 20` 立即终止。 |
| 9 | Denial of Service | **JSON 超深嵌套栈溢出与动态键宽表爆炸** | `json_stream.rs` 使用显式堆栈代替调用栈递归并限制嵌套深度 `≤ 512`；所有格式规整器限制单表最大列数 `≤ 1,024`、最大行数 `≤ 5,000,000`、单格最大字节 `≤ 1 MB`。 |
| 10 | Tampering | **前端 JS 原型链污染（Prototype Pollution）** | 当外部数据包含列名为 `"__proto__"`、`"constructor"` 或 `"prototype"` 时，表格行数据以数组 `cells: string[]` 传输，AG Grid 列绑定使用 `"c0"`, `"c1"` 索引键，稀疏映射表使用 `Map<number, string>` 或 `Object.create(null)`。 |
| 11 | Elevation / Info Disclosure | **报告 Markdown XSS 与 Typst 模板任意文件读取** | 前端禁用 `dangerouslySetInnerHTML`；`markdownSanitizer` 剥离全部 HTML 标签；嵌入 SVG 剥离 `<script>`/`<foreignObject>`/外部 `href`；Typst 编译前转义 `# \ * _ [ ] < > $ @ ~` 全部语法符，且 `SandboxedReportWorld::file()` 物理拒绝虚拟内存表以外的任何路径。 |
| 12 | Tampering | **CSV 导出在下游电子表格触发公式命令注入** | 表匠自身永不执行公式；CSV 导出提供显式 `csvEscapeFormulaPrefix` 选项供对外分发不可信数据时为 `= + - @` 前置单引号防护。 |
| 13 | Info Disclosure | **PII 脱敏残留、诊断日志泄密与命令参数注入** | 清洗/脱敏算子更新值时同步删除对应 `(row_id, col_idx)` 的 `m_` 显示与公式记录；`show_in_folder` 使用 `std::process::Command::new("explorer.exe").arg(format!("/select,{}", canonical_path))` 参数级调用而非 `cmd /c` 拼接；日志严禁写入单元格内容。 |

### 7.4 结构化异常处理、事务回滚与错误码映射（`error.rs`）

后端严禁在业务路径使用 `.unwrap()` 或 `.expect()`（Clippy 启用 `clippy::unwrap_used` 检查），所有异常通过 `Result<T, AppError>` 向上传播，自动触发未提交数据库事务回滚与 `TempTableGuard` 清理，并向前端输出确定性的 `AppErrorPayload`：

| `AppErrorCode` | HTTP 类比语义 | 后端自动清理动作 | 前端展示行为与用户恢复入口 |
| :--- | :---: | :--- | :--- |
| `INVALID_INPUT` | 400 参数或格式不合规 | 丢弃临时解析缓冲 | 常驻错误 Toast，指明不支持的扩展名、列重名、超 1,024 列或语法错误行列号 |
| `FILE_TOO_LARGE` | 413 体积超限 | 不读取文件正文直接返回 | 提示单文件 `200 MB` 或剪贴板 `20 MB` 上限，引导拆分或改走文件导入 |
| `ENCRYPTED_FILE` | 422 加密受保护容器 | 关闭只读文件句柄 | 提示文件受密码保护，引导在 Excel 中取消密码保护后重新导入 |
| `MALICIOUS_CONTENT` | 403 安全策略熔断 | 立即中断流、销毁半成品暂存表 | 清晰说明触发的安全门禁（ZIP 膨胀、JSON 深度、YAML/XML 实体超限） |
| `EXPRESSION_ERROR` | 400 公式编译错误 | 无状态只读返回 | 在表达式输入框内联高亮报错字符区间并显示原因，不弹全局打断式 Toast |
| `MISSING_COLUMN` | 409 步骤预检冲突 | 零执行，原表状态 100% 保持不变 | 常驻错误 Toast 精确提示「第 k 步缺少所需列『列名』」 |
| `CANCELLED` | 499 用户主动取消 | 中断查询、回滚写事务、删暂存表 | 隐藏进度横幅，恢复操作前界面状态，不展示错误告警 |
| `FILE_LOCKED` | 423 外部排他写锁 | 关闭句柄 | 提示文件正被外部程序排他写入锁定，建议保存关闭外部占用后重试 |
| `PERMISSION_DENIED` | 403 读取未授权或导出越界 | 阻断文件打开或删除未完成临时文件（若有） | 读取侧提示文件路径未经本轮会话授权（或含符号链接/大小写不匹配）并引导通过原生文件框/拖放选取；导出侧提示目标目录只读或未经授权并提供「重新选择导出目录」入口 |
| `IO_ERROR` | 500 磁盘满或设备断开 | 删除 `.tablesmith.tmp` 残片 | 提示磁盘剩余空间不足或存储介质不可用，不残留 0 字节损坏文件 |
| `DB_ERROR` | 500 本地存储引擎异常 | 回滚事务并记录错误码至诊断日志 | 展示可操作恢复指引（如执行工作区空间整理或重试） |

### 7.5 本地环形脱敏诊断日志设计（`logging.rs`）

- 日志文件固定位于 `$APPDATA/com.zhanglx.tablesmith/logs/tablesmith.log`，单文件写满 `5 MB` 自动轮转为历史归档 `.log.1`、`.log.2`（连同当前活跃文件共最多保留 `3` 个日志文件，日志总磁盘占用严格封顶 `≤ 15 MB`，超出自动覆盖最旧的 `.log.2`）；
- 每条日志格式为：`[ISO8601_UTC] [LEVEL] [target] cmd=<cmd_name> task=<task_id> rows=<count> elapsed_ms=<ms> status=<ok|err_code>`；
- **编译期类型防泄密约束**：日志宏封装器不接收 `RawSheet`、`PageRow`、`RecipeStep` 等携带业务文本的结构体，仅允许传入数值统计量、脱敏哈希（`source_path_hash[..12]`）与枚举错误码。

---

## 8. 关键架构决策记录（ADR-01 ~ ADR-13）

| ADR 编号 | 决策议题 | 选定方案 | 备选方案对比与核心工程权衡 | 已知代价与重评触发条件 |
| :--- | :--- | :--- | :--- | :--- |
| **ADR-01** | 产品运行宿主 | **纯 Tauri 2.13 原生桌面应用（已批准）** | Electron 安装包超 150 MB 且基础内存高；同时维护 Web 浏览器版受限于浏览器内存上限与文件沙箱且需写大量双轨分支 | 不支持网页端免安装即开；仅当未来单独立项云端协作产品线时另建工程 |
| **ADR-02** | 本地分析与持久化内核 | **Rust 静态内嵌 DuckDB 2.0.1 LTS（`duckdb 1.20001.0`，启用 `bundled` / `vscalar` / `json`）+ 三通道保真表（已批准）** | 依据官方发布日历（https://duckdb.org/docs/stable/dev/release_calendar ），`1.4 LTS` 已于 2026-11-17 EOL，`2.0 LTS` 为当前受支持 LTS 线；SQLite 行存模式在百万行多维透视与双表 `FULL JOIN` 上慢一个数量级；纯内存 Polars 缺乏单格覆写事务与持久化工作区 | 内嵌 C++ 引擎使首次冷编译耗时较长且 Cargo target 较大；通过 CI 编译缓存与本地 `[profile.dev.package."*"] debug = false` + `dev-preflight.ps1` 化解；下一代 DuckDB LTS 稳定后重评升级 |
| **ADR-03** | 百万行数据表格组件与主题 | **AG Grid 37.0 Community `infinite` 虚拟行模型 + 官方 Theming API `themeQuartz`（已批准）** | `ag-grid-enterprise` 存在商业授权限制；相比传统全局 CSS 类选择器覆盖，官方结构化 Theming API（`themeQuartz.withPart(colorSchemeDark / colorSchemeLight)`）消除样式优先级脆弱性与升级断裂风险，实现明暗无缝同步 | 社区版 `infinite` 不含原生树形折叠行，透视多级行维度采用展平维度列 + 底部 `__is_total_row` 标记呈现 |
| **ADR-04** | 电子表格解析与公式提取分工 | **Rust `calamine 0.40` + `quick-xml 0.42` 为主，隔离 Worker `SheetJS 0.20.3` 仅作罕见兜底与 `xls`/`xlsb` 公式补读（已批准）** | 纯 SheetJS 在接近 200 MB 大文件上 JS 堆峰值高且慢；纯 `calamine` 对老旧二进制 BIFF8 `.xls`/`.xlsb` 中的共享公式与跨表引用暂未全量解码 | 需保留受限 Worker 补写通道（`append_sheet_formulas`）；待上游纯 Rust 库完整覆盖 BIFF 公式后可彻底移除 Worker |
| **ADR-05** | 多页报告 PDF 与机器无关内置静态字体 | **Rust 嵌入式 `Typst 0.15.1` 沙箱内核 + 9 个内置完整版 `SIL OFL-1.1` 静态字体 + 黑体/宋体选择（已批准）** | `html2canvas + jsPDF` 输出模糊位图；若仅携带汉字子集并回退操作系统字体，会导致不同机器生成的 PDF 字形不一致甚至缺生僻字；仅扫描打包完整版静态 `Noto Sans/Serif SC`、`Inter`、`Source Serif 4` 与 `JetBrains Mono` 并禁用一切系统字体回退，保证跨机器一致性 | 安装包包含约 42 MB 静态字体资源（实测 Windows NSIS `49.09 MiB` / MSI `63.48 MiB` / 便携 `.zip` `64.13 MiB`，macOS Apple Silicon `.dmg` `65.21 MiB`，预算分别锁定为 `57 MB` / `74 MB` / `74 MB` / `75 MB`）；换取跨平台 100% 确定性排版与 GB18030 扩展区生僻字零缺字 |
| **ADR-06** | 半结构化格式原始值保真 | **自研流式 JSON 文本解析 + `saphyr-parser 0.4` `failsafe` YAML + 纯文本 HTML `.xls`（已批准）** | 标准 `JSON.parse` 丢失 > $2^{53}-1$ 整数精度与小数尾随零；常规 YAML 解析器篡改前导零邮编与 `yes`/`no` 布尔词 | 需自行维护深度与节点展开配额计数器，由 23 份难点语料与变异测试套件持续守护 |
| **ADR-07** | 计算列求值引擎 | **自研白名单 AST 解析并编译为参数化 DuckDB 向量化 SQL（已批准）** | 动态 JS `eval` 有严重 RCE 风险且百万行逐行跨语言调用极慢；允许用户手写裸 SQL 存在注入与破坏保真通道风险 | 用户只能使用白名单内的 `27` 个标准函数，换取百万行 `< 2 s` 向量化执行与 100% 安全可控 |
| **ADR-08** | 数据库并发与任务中断模型 | **单进程 DuckDB：1 个 `Mutex` 专用写连接 + 按请求 `try_clone()` 独立读连接（已批准）** | 全局单连接互斥锁会导致后台体检或透视期间表格滚屏完全卡死；多进程打开同一库文件会产生文件锁竞争 | 并发写请求需串行排队，但单用户桌面交互下写操作低频且快速，读操作实现 100% 无阻塞并行与单任务精准取消 |
| **ADR-09** | 百万行 `.xlsx` 导出方案 | **Rust `rust_xlsxwriter 0.105` 开启 `constant_memory` 流式写出（已批准）** | 在内存构建完整工作簿 DOM 树导出 50 万行 `.xlsx` 会消耗超过 2 GB 内存导致崩溃 | `constant_memory` 模式要求按行顺序自上而下依次写入单元格，完全契合数据库游标顺序扫描导出模型 |
| **ADR-10** | 图表组件集成方式 | **原生 `echarts 6.1.0` + React `useRef` 受控生命周期（已批准）** | 第三方 `echarts-for-react` 未跟进 React 19 并发渲染规范，易触发多余销毁重建与 Resize 泄漏 | 需在组件内编写标准 `useEffect` + `ResizeObserver` 封装，换取完全可控的内存释放与离屏 SVG 导出 |
| **ADR-11** | 目标平台基线与 macOS 最低版本推导 | **仅支持 Windows 10 (1809+)/11 `x86_64` 与 macOS 13.3+ Apple Silicon `aarch64-apple-darwin`（已批准）** | 核查前端技术栈官方浏览器支持下限：Tailwind CSS 4 官方兼容性规范（https://tailwindcss.com/docs/compatibility ）依赖原生 `@property`、`color-mix()` 与级联层，最低要求 **Safari 16.4+**；Vite 8 默认 `baseline-widely-available` 构建目标（https://vite.dev/guide/build ）同样要求 **Safari 16.4+** / Chrome 111+ / Edge 111+；AG Grid 37 与 ECharts 6 均支持现代常青 Safari（`< 16.4`）。取最严格下限 **Safari 16.4**，首个系统自带 Safari 16.4 的 macOS 版本为 **macOS 13.3 Ventura**（高于 Apple Silicon 硬件起始下限 11.0）；同时停止构建已进入淘汰尾声的 Intel Mac 包，消除双架构编译体积翻倍与跨架构盲测风险 | 不再支持 Intel Mac 与 macOS 13.2 及更早系统；`tauri.conf.json` `minimumSystemVersion = "13.3"` 与 `vite.config.ts` `build.target` 保持严格同步，未来 Tailwind / Vite 提升基线时同步重评 |
| **ADR-12** | 读取侧信任边界与前端零插件权限 | **移除前端文件/对话框权限，建立 Rust 进程内存 `AuthorizedReadRegistry`（已批准）** | 若允许前端直接调用对话框或直接传任意路径给后端读取，一旦 WebView 出现脚本注入即可静默窃取本机任意敏感文件；改为由 Rust 独占控制原生打开框与窗口 `DragDrop` 事件并在内存集合登记 `canonicalize` 真实路径，所有读文件 IPC 命令强制核验登记表（E2E 仅在双环境变量同时存在时放行受控测试目录） | 「最近打开」不再支持跳过对话框静默重读磁盘路径（已打开未关闭的数据源直接由工作区库秒级恢复）；新增任何读用户文件的 IPC 命令必须接入 `verify_read_allowed` |
| **ADR-13** | 单实例守卫、打开失败分类迁移与动态内存配额 | **`tauri-plugin-single-instance` + `DbPool::open_classified` 五类细分处置与 `.bak` 事务迁移 + 40% 物理内存动态换算（已批准）** | 若对任何打开失败一律视作损坏隔离重建，遇到双开锁冲突、临时权限受阻、高版本库或 DuckDB 存储版本不兼容时会静默丢失用户的编辑覆写与未提交步骤；采用单实例聚焦 + 锁/I/O 报错安全退出 + 低版本先备份 `.bak-v<old>-<ts>` 再单事务迁移（失败回滚保备份）+ 高版本 `schema_version` 与 DuckDB 存储格式版本不兼容统一拒绝打开、零修改原文件并提示升级程序 + 仅确认真实损坏才隔离重建；同时取消 `4 GB` 内存硬封顶，通过读取新建连接默认 `80%` 物理内存设置换算为 `40%` 实际物理内存 | 若未来升级 DuckDB 大版本引入不兼容存储格式，旧版程序打开新版工作区会安全拒绝并提示升级而绝不误删/隔离数据；引擎大版本升级前须在发布检查中专项验证旧库向新引擎的读取与迁移兼容性 |

---

## 9. 质量保障体系、五层测试金字塔与 CI/CD 发布架构

### 9.1 五层自动化测试金字塔

1. **第一层：高覆盖率单元与契约测试（`npm test` + `cargo test --lib`）**
   - Rust 单元与集成测试（共 35 个测试函数）：覆盖 15 种格式解析、5 级编码探测、ECMA-376 数字格式渲染、`BoundedZipReader` 炸弹拦截、YAML/XML/JSON 恶意载荷阻断、财务数值与公历日期解析器、15 位裸数字判据、三通道覆写 `COALESCE` 查询、受控编辑三态状态机与步骤链联动、AST 27 函数全部正常/空值/错误传播用例、11 类体检与小标题行豁免、多值透视 `GROUPING SETS` 与确定性下钻、Recipe 静态列名推演、基准/对比与 4 类 JOIN、6 格式流式写出器、`SandboxedReportWorld` 无读盘与黑体/宋体及 GB18030 生僻字 PDF 编译、`AuthorizedReadRegistry` 路径绕过拦截、工作区打开失败分类与 DuckDB 存储版本不兼容保护及迁移回滚、40% 物理内存纯函数换算；
   - 前端单元测试（4 个测试文件共 11 个用例）：覆盖 `chartOptionBuilder.test.ts`（6 图型、双轴、8 色板、3px 光晕、缺失值 `null`）、`markdownSanitizer.test.ts` XSS 剥离、`useGlobalShortcuts.test.ts` 快捷键焦点仲裁与 `useCancelableTask.test.tsx` 卸载自动取消。
2. **第二层：桌面 Excel COM 真值对拍与保真红线变异测试**
   - 通过 `pwsh 7.6+` 脚本调用桌面 Microsoft Excel `2021 / Microsoft 365`（禁用自动重算）导出复杂财务工作簿与 `sample-data/import-corpus/` 下 23 份难点语料的 `Value2`、`Range.Text`、公式列表、去重结果、透视表结果及 `ShowDetail` 明细表为受控 JSON 真值快照入库（使未预装 Office 的 GitHub Actions Runner 每次提交均可执行逐格零偏差断言，浮点聚合误差 `< 10^-9`）；
   - 运行变异测试守卫 `python -I scripts/check-raw-value-guard.py`：依次注入「四舍五入末位浮点」「剥离前导零」「用 display 覆盖 raw」「1900 闰年日期偏移 1 天」四类缺陷，验证测试套件 100% 标红捕获。
3. **第三层：百万行 SLA 性能基准（本地手动 Release 执行）与 12 类安全红队套件**
   - 性能基准套件 `src-tauri/src/perf_sla_tests.rs`（标记 `#[ignore]`，不进入常规 CI 共享虚拟机，避免云端虚拟核抖动；在本地通过预检 `npm run preflight` 后执行 `npm run perf` 独占运行）动态合成 `100,000` 行与 `1,000,000` 行 × `15` 列标准数据集，逐项计时验证 `PERF-02 ~ PERF-15`（`PERF-01` 冷启动耗时由真实桌面二进制 E2E 实测）；
   - 安全红队测试集 `security_red_team_12_payloads_blocked_under_5s` 自动投喂 12 类恶意载荷（ZIP 炸弹、1,500 列 JSON、600 层嵌套 JSON、YAML 别名炸弹、XML XXE 与内部实体炸弹、加密工作簿、SQL 注入列名、`__proto__` 列名、导出目录内目录级与悬空文件级符号链接、含 `<script>` 与 `#read(...)` 的报告块），断言 100% 在 `≤ 5 s` 内安全阻断且工作区零污染。
4. **第四层：真实桌面二进制 WebView2 CDP 端到端测试（`npm run verify:e2e`）**
   - 先编译真实桌面产物 `npx tauri build --no-bundle`，再由 `tools/run-all-e2e.cjs` 顺序调用 `tools/lib/desktop-app.cjs`（从本地 `tablesmith/node_modules/puppeteer` 加载驱动，同时注入隔离的 `TABLESMITH_APP_DATA_DIR` 与受控 `TABLESMITH_E2E_GRANT_DIR`）串行跑通全部 10 个 `tools/verify-*-e2e.cjs` 套件，并在 `target/venv` 中用 `pypdf 7.3.1` / `pdfplumber 0.11.11` 校验生成的矢量 PDF 内嵌静态字体、中文与 GB18030 生僻字提取及跨页重复表头，结束后按精确 PID 回收进程树。
5. **第五层：5 大 P0 场景明暗双模式像素级视觉回归门禁（`npm run verify:ui`，对应 `tools/verify-ui.cjs`）**
   - 自动驱动真实桌面应用在默认 `1280 × 800` 桌面窗口尺寸下逐项校验 DOM 计算样式对比度（零白块、正文对比度 `≥ 4.5:1`、窄容器零单字折行、报告字体下拉框零文字截断、JS Heap `< 250 MB`）并输出明暗双模式共 **10 张基准截图**至仓库根目录 `screenshots/`：
     1. `01_datasource_grid_dark.png` / `01_datasource_grid_light.png`：数据源虚拟表格（AG Grid 37 Theming API）、清晰格网线、公式角标与底部状态栏；
     2. `02_convert_view_dark.png` / `02_convert_view_light.png`：多格式无损互转、SQL DDL 配置与受信任导出目录栏；
     3. `03_chart_view_dark.png` / `03_chart_view_light.png`：ECharts 6.1 双轴组合图、8 套色板与 3px 高反差光晕数值标签；
     4. `04_pivot_view_dark.png` / `04_pivot_view_light.png`：四象限多值透视面板、步骤链横条与加粗总计行；
     5. `05_report_view_dark.png` / `05_report_view_light.png`：报告编排台（含标题/正文字体选择器）与右侧 A4 多模块分页预览。

### 9.2 CI/CD 自动化流水线与跨平台草稿发布规约

1. **持续集成门禁（`.github/workflows/ci.yml`）**：每次 Push 到 `main` 或发起 Pull Request 自动执行 4 个门禁任务：
   - **`version-encoding-security`（Ubuntu）**：校验 `package.json`、`Cargo.toml`、`tauri.conf.json` 三处版本号一致及 `rust-toolchain.toml` 与 `Cargo.toml` `rust-version` 对齐；校验禁止引入黑名单包与任何前端 `@tauri-apps/plugin-*` 包；扫描全仓源码及 `docs`、`tools`、`scripts` 全部文本文件符合 **UTF-8 无 BOM + LF** 换行规范；运行 `node tablesmith/scripts/check-npm-licenses.mjs` 校验前端依赖精确版本锁定与许可证白名单；下载固定版本 `gitleaks 8.30.1` 官方二进制并校验 SHA-256 后执行 `gitleaks dir . --redact=100` 与 `gitleaks git . --redact=100`；
   - **`frontend-check`（Ubuntu，Node `26.15.0` from `.nvmrc`）**：执行 `npm ci`、`node scripts/check-npm-licenses.mjs`、`npx tsc --noEmit`、`npm test`、`npm run build`；
   - **`rust-check-windows`（Windows x64）**：自动激活 `rust-toolchain.toml` 锁定的 `1.100.1` 工具链，下载并校验 SHA-256 安装 `cargo-deny 0.22.3`，依次执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib`、`python -I ../scripts/check-raw-value-guard.py` 与 `cargo deny check licenses bans sources`；
   - **`macos-apple-silicon-check`（macOS arm64）**：断言 Runner 架构为 `arm64`，执行前端生产构建 `npm run build`，激活 `rust-toolchain.toml` 执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib`、`cargo deny check licenses bans sources`，并实际编译打包 `aarch64-apple-darwin` `.dmg` 测量包体体积，确保 macOS Apple Silicon 每次提交均经过完整编译与打包验证。
2. **每周定时与发版前安全通告审计（`.github/workflows/security-audit.yml`）**：
   - 每周一 `02:00 UTC` 自动执行，并支持 `workflow_dispatch` 手动触发；
   - 运行 `cargo deny check advisories` 与 `npm audit --omit=dev`；日常不阻塞 PR，作为每次正式发版前的必查门禁项。
3. **双平台打包与草稿发布流水线（`.github/workflows/release.yml`）**：
   - 推送语义化标签 `v*`（或手动触发 `workflow_dispatch`）时启动，构建安装包前**先在双平台完整重跑前端（`check-npm-licenses` / `tsc` / `test` / `build`）与 Rust（`fmt` / `clippy` / `test` / `cargo deny check licenses bans sources`）全部质量门禁**；
   - 构建矩阵：
     - `windows-latest`（`x86_64-pc-windows-msvc`）：产出 `Tablesmith_<ver>_x64-setup.exe`（NSIS）、`Tablesmith_<ver>_x64_en-US.msi` 与包含内置字体资源的绿色便携包 `Tablesmith_<ver>_x64-portable.zip`；
     - `macos-latest`（仅 `aarch64-apple-darwin` Apple Silicon）：产出 Ad-hoc 签名镜像 `Tablesmith_<ver>_aarch64.dmg`；
   - `publish-draft-release` 汇总双平台全部安装包（含便携 `.zip`）、附带 `src-tauri/resources/fonts/LICENSE-*.txt` 四份开源字体许可证原文，统一计算覆盖全部发布文件的 `SHA256SUMS.txt`，在标签触发时一律创建/更新为 **GitHub Release 草稿（`--draft` / `releaseDraft: true`）** 并附上 Windows SmartScreen、SHA-256 校验与 macOS Apple Silicon Gatekeeper 放行说明，由人工按下列发版核对清单逐项复核无误后手动公开：
     1. 主干 `ci.yml` 全部 4 个任务（Ubuntu / Windows x64 / macOS arm64）绿灯；
     2. 手动触发 `security-audit.yml`（`cargo deny check advisories` + `npm audit --omit=dev`）绿灯；
     3. 本地 Windows Release 实机完成 `npm run perf`（`PERF-01 ~ PERF-15`）、`npm run verify:e2e`（10 个套件）与 `npm run verify:ui`（10 张明暗截图视觉核验）；
     4. 下载草稿 Release 产物核对 `SHA256SUMS.txt` 一致且安装包体积符合 `SRS.md NFR-06` 预算。
4. **问题修复与语义化补丁前滚策略**：发现缺陷一律在主干补齐复现单测后前滚发布语义化补丁版本（如 `v1.0.1`），绝不覆写已正式公开的历史标签产物。
