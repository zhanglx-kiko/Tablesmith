# 表匠（Tablesmith）软件设计说明书（SDD）

| 文档属性 | 工程规格内容 |
| :--- | :--- |
| 产品名称 | 表匠（`Tablesmith`，应用唯一标识符 `com.zhanglx.tablesmith`） |
| 软件版本 | `V1.0.0`（首发正式版全量架构与工程设计基线，Single Source of Truth） |
| 架构模式 | Tauri 2 原生桌面壳层 + Rust 受信任分析内核 + 嵌入式 DuckDB 三通道列式存储 + 嵌入式 Typst 矢量排版器 + React 19 薄表现层 |
| 目标平台 | Windows 10/11 `x86_64`（WebView2）、macOS 10.15+ `universal-apple-darwin`（WebKit） |
| 目标读者 | Rust 后端工程师、前端研发工程师、系统架构师、安全评审工程师、QA 自动化工程师、AI 研发代理 |
| 配套需求基线 | 业务规则、功能边界、性能 SLA 与安全合规指标见 [`SRS.md`](SRS.md)；本地运行指引见 [`../README.md`](../README.md) |

---

## 1. 总体架构、目录拓扑与全量组件版本锁定清单

### 1.1 四层单向依赖总体架构与进程线程模型

表匠采用 **“薄前端渲染交互 + 重后端本地列式计算”** 四层单向依赖架构。WebView 渲染进程严格限制为非受信表现层，仅持有轻量工作区元数据、当前可视窗口的 `200` 行分页数据块（上限缓存 `25` 块）与局部表单状态；所有磁盘文件访问、安全门禁校验、百万行存储索引、向量化排序筛选、11 类数据体检、白名单 AST 表达式编译求值、多值透视下钻、百万行跨表对比关联、6 种结构化格式流式写出以及多页矢量 PDF 编译均在受信任的 Rust 原生进程内完成。

```mermaid
flowchart TD
    subgraph L1["L1 表现层 — React 19.3 + Tailwind CSS 3.4 (WebView 非受信渲染进程)"]
        Shell["AppShell / Sidebar / SheetTabs / StatusBar / GlobalToast / ShortcutRouter"]
        V1["DataSourceView (AG Grid 33.3 infinite 虚拟表 + 搜索条 + 框选复制 + 体检抽屉 + 纠错审计抽屉)"]
        V2["ConvertView (5格式双向互转 + SQL建表导出 + 多工作表打包 .xlsx)"]
        V3["ChartView (ECharts 5.6 6大图型 + 双轴组合 + 8套色板 + 3px光晕标签 + SVG/2xPNG)"]
        V4["ProcessView (清洗/脱敏/复合筛选/AST表达式/四象限多值透视下钻/对比JOIN/Recipe流水线)"]
        V5["ReportView (6类模块编排面板 + A4纵横向实时预览 + 矢量PDF导出 + 原生打印)"]
    end

    subgraph L2["L2 前端状态与通信适配层 — TypeScript 5.9 Strict"]
        Store["useDataStore (Zustand 5.0: 元数据 / 激活索引 / 外观主题 / 缩放密度 / Toast)"]
        Ipc["Typed IPC Client (强类型 invoke + Channel<TaskProgressPayload> 进度流 + AppError 解包)"]
        Worker["Spreadsheet Fallback Worker (SheetJS 0.20.3 沙箱: 仅处理异常二进制容器兜底与 xls/xlsb 稀疏公式提取)"]
    end

    subgraph L3["L3 受信任核心引擎层 — Rust (Tokio 多线程运行时 + DuckDB 向量化线程池)"]
        Cmd["commands/ (43 个强类型 IPC 入口 / 参数与目录白名单守卫 / TaskRegistry 取消协调器)"]
        Ingest["import/ (15格式+剪贴板保真解析 / ZIP解压限流 / ECMA-376数字格式器 / 表头与多块规整器)"]
        Engine["engine/ (DuckDB 1.2 单写多读连接池 / 三通道保真表 / 参数化分页检索 / Kahan FSUM 汇总)"]
        Ops["ops/ (11类向量化体检 / 27函数AST编译器 / 清洗脱敏 / 多值透视与下钻 / 基准对比与4类JOIN)"]
        Export["export/ (rust_xlsxwriter 常量内存写出 / CSV/JSON/XML/YAML/SQL 流式器 / 沙箱 Typst 0.15 矢量PDF)"]
        Diag["logging & security (PathBuf 符号链接规范化 / 防覆盖递增 / 5MB×3 本地脱敏滚动日志)"]
    end

    subgraph L4["L4 本地操作系统与持久化层 (100% 离线零外联)"]
        AppDir["$APPDATA/com.zhanglx.tablesmith/ (workspace.duckdb + tmp/ 外部溢写 + logs/ 脱敏日志)"]
        UserFS["系统受控文件域 (共享只读输入源 + 原生对话框授权导出目录白名单)"]
    end

    L1 --> Store
    L1 --> Ipc
    L2 --> Worker
    Ipc <-->|"Tauri 2 IPC (JSON / Uint8Array Binary / Channel Stream)"| Cmd
    Cmd --> Ingest
    Cmd --> Engine
    Cmd --> Ops
    Cmd --> Export
    Cmd --> Diag
    Ingest --> Engine
    Ops --> Engine
    Export --> Engine
    Engine <--> AppDir
    Ingest -->|"只读共享句柄"| UserFS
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
│   ├── ci.yml                              # Push/PR 类型检查、单测、Clippy、版本一致性与 Gitleaks 门禁
│   └── release.yml                         # Windows (NSIS/MSI/便携包) 与 macOS (Universal DMG) 矩阵构建发布
├── tools/
│   ├── lib/desktop-app.cjs                 # 真实桌面二进制启动器、隔离 WebView2 目录与进程回收封装
│   ├── verify-ui.cjs                       # tablesmith-verify 全局命令入口：5 大 P0 场景像素级截图自检
│   └── verify-*-e2e.cjs                    # 导入/难点语料/格式公式/体检/步骤/透视下钻/对比/人体工学 E2E 套件
└── tablesmith/
    ├── docs/
    │   ├── SRS.md                          # V1.0.0 全量软件需求规格说明书
    │   └── SDD.md                          # V1.0.0 全量软件设计说明书
    ├── sample-data/                        # 100% 合成脱敏样例、edge-cases/ 边界集与 import-corpus/ 23 份难点语料
    ├── scripts/                            # check-raw-value-guard.py 变异测试及桌面 Excel COM 真值快照生成脚本
    ├── src/                                # 前端工程（TypeScript 5.9 Strict，零 any，同目录附 *.test.ts 单测）
    │   ├── main.tsx                        # React 19 根挂载入口与全局样式引入
    │   ├── App.tsx                         # 桌面四区壳层、路由容器、全局拖放遮罩与快捷键挂载
    │   ├── index.css                       # Tailwind 入口、明暗 CSS Tokens 与 AG Grid 33 深度变量覆盖
    │   ├── types/
    │   │   ├── domain.ts                   # 工作区、数据源、工作表、分页、统计与偏好类型
    │   │   ├── ipc.ts                      # 43 个 IPC 命令请求/响应、进度流与 AppError 契约
    │   │   ├── process.ts                  # 14 类 RecipeStep、体检、多值透视、下钻、对比与 JOIN 契约
    │   │   └── report.ts                   # 图表查询配置、8 套色板枚举与 6 类报表模块规格契约
    │   ├── ipc/
    │   │   ├── client.ts                   # 强类型 invoke 封装、二进制传输与结构化错误解包
    │   │   └── progress.ts                 # Channel<TaskProgressPayload> 进度订阅与 taskId 生成器
    │   ├── store/
    │   │   └── useDataStore.ts             # Zustand 全局轻量元数据、激活索引、外观主题、缩放与 Toast
    │   ├── hooks/
    │   │   ├── useWorkspaceInit.ts         # 启动恢复工作区快照与系统深浅色联动监听
    │   │   ├── useFileImport.ts            # 对话框/原生拖放/剪贴板三入口统一导入编排与取消控制
    │   │   ├── useCancelableTask.ts        # 组件卸载与视图切换自动触发 cancel_task 的生命周期 Hook
    │   │   └── useGlobalShortcuts.ts       # 全站快捷键焦点仲裁分发器（严格遵循 SRS §4.4）
    │   ├── services/
    │   │   ├── fallback/
    │   │   │   ├── spreadsheetFallback.worker.ts # SheetJS 0.20.3 隔离解析与 50,000 行分片发送器
    │   │   │   └── fallbackClient.ts       # Worker 懒加载、取消中断与空闲自动回收管理
    │   │   ├── chartOptionBuilder.ts       # ECharts 6 大图型 Option 纯函数构造、8 套色板与 3px 光晕计算
    │   │   ├── svgChartExporter.ts         # 离屏 SVG 渲染提取与即时 dispose 零泄漏封装
    │   │   └── markdownSanitizer.ts        # 报告预览受限安全 Markdown 词法解析器（零 HTML 注入）
    │   ├── components/
    │   │   ├── layout/                     # Sidebar、TopContextBar、BottomStatusBar、GlobalToast
    │   │   ├── grid/                       # VirtualDataGrid、FormulaBar、FloatingSearchBar、ColumnFilterPopover
    │   │   ├── drawers/                    # HealthCheckDrawer、CellEditAuditDrawer、PivotDrillModal
    │   │   ├── modals/                     # ExportModal、ConfirmDialog、RecentHistoryModal
    │   │   └── common/                     # TaskProgressBanner、EmptyDataState、SegmentedControl、FileTypeIcon
    │   └── views/
    │       ├── DataSourceView.tsx          # `/` 数据源虚拟看表、搜索、选区复制、体检与受控纠错视图
    │       ├── ConvertView.tsx             # `/convert` 5 格式互转、SQL 建表导出与多表打包视图
    │       ├── ChartView.tsx               # `/chart` 交互图表探索、双轴配置与高清 PNG/SVG 导出视图
    │       ├── ProcessView.tsx             # `/process` 清洗、筛选、AST 公式、多值透视、对比关联与 Recipe 视图
    │       └── ReportView.tsx              # `/report` 6 类模块编排、A4 分页预览与矢量 PDF 导出视图
    └── src-tauri/                          # Rust 受信任后端核心
        ├── Cargo.toml                      # 锁定版本与最小编译特性声明
        ├── tauri.conf.json                 # 窗口规格、严格 CSP 与多平台打包配置
        ├── capabilities/
        │   └── default.json                # Tauri 2 最小权限声明（禁 fs:allow-all 与任意命令执行）
        ├── resources/
        │   └── fonts/                      # 离线内嵌 Noto Sans CJK SC Regular/Bold 子集 (SIL OFL-1.1)
        └── src/
            ├── main.rs                     # Windows GUI 子系统入口 (#![windows_subsystem = "windows"])
            ├── lib.rs                      # 状态装配、日志初始化、DuckDB 启动自检与 43 个命令注册
            ├── error.rs                    # AppError / AppErrorCode 统一错误模型与 serde 序列化
            ├── logging.rs                  # 5MB × 3 本地环形脱敏诊断日志器（严禁输出业务行数据）
            ├── security.rs                 # 路径 canonicalize + symlink_metadata 防逃逸、防覆盖递增
            ├── tasks.rs                    # TaskRegistry、CancellationToken、InterruptHandle 与预取消表
            ├── commands/                   # 按 7 大功能域拆分的 IPC 入参校验与路由层
            │   ├── workspace.rs            # 工作区初始化、切换、移除数据源与空间整理
            │   ├── import.rs               # 文件导入、剪贴板导入、分片兜底入库与稀疏公式补写
            │   ├── query.rs                # 虚拟分页、列去重值、表内搜索与选区 TSV 复制快算
            │   ├── health_edit.rs          # 11 类只读体检与受控编辑覆写五命令
            │   ├── process.rs              # AST 预览、单步执行、Recipe 读写重放、透视下钻与转存工作表
            │   ├── compare_chart.rs        # 基准/对比差异、4 类 JOIN/Union、图表聚合与 KPI 指标查询
            │   └── export.rs               # 原生目录授权、6 格式流式导出、矢量 PDF 导出/打印与目录定位
            ├── import/                     # 多源保真解析子系统
            │   ├── detector.rs             # 扩展名白名单、魔数嗅探、加密头识别与 5 级编码探测
            │   ├── bounded_io.rs           # 文件大小门禁、Windows 共享只读打开与 ZIP 解压比限流读取器
            │   ├── excel.rs                # calamine 网格读取 + OOXML 样式/公式/calcPr + quick-xml 容错 HTML 表解析
            │   ├── numfmt.rs               # ECMA-376 四段式数字格式与中文内置日期格式渲染引擎
            │   ├── delimited.rs            # CSV/TSV/剪贴板流式解析（sep=、混合换行、="001" 保护）
            │   ├── json_stream.rs          # 保真数字字面量与键序的流式 JSON/JSONL 解析器（512 层上限）
            │   ├── yaml_safe.rs            # saphyr-parser failsafe 标量保真与别名节点预算限流器
            │   ├── xml_xsd.rs              # quick-xml 禁 XXE/DTD 预算限流解析与 XSD 5 表结构化器
            │   └── normalize.rs            # 真实表头打分、多级合并拼接、纵向填充、一表多块拆分与列画像
            ├── engine/                     # DuckDB 存储与参数化查询内核
            │   ├── pool.rs                 # 单专用写连接 + try_clone 并发读连接池与损坏隔离自愈
            │   ├── schema.rs               # 元数据表、三通道表 DDL 生成器与内置标量解析宏注册
            │   ├── ingest.rs               # Appender 10,000 行分批事务写入与取消检查
            │   └── query_builder.rs        # 参数化筛选/排序/覆写 COALESCE 叠加/搜索/选区 FSUM 生成器
            ├── ops/                        # 核心业务计算引擎
            │   ├── numeric_date.rs         # 统一财务数值解析器 parseNumericCell 与公历日期解析器
            │   ├── clean_mask.rs           # 9 类清洗算子、5 类脱敏与关联 display/formula 同步擦除
            │   ├── expr_ast.rs             # 词法/递归下降语法/27 函数白名单校验与参数化 SQL 编译器
            │   ├── health.rs               # 11 类只读数据体检向量化扫描器与报表小标题行豁免掩码
            │   ├── pivot.rs                # 四象限多值透视聚合、__is_total_row 标记与确定性下钻引擎
            │   ├── recipe.rs               # Recipe v1 JSON 校验与全链静态列名演化预检器
            │   └── compare_join.rs         # 基准/对比窗口去重 FULL JOIN、4 类 JOIN 双模式与多表 Union
            └── export/                     # 流式无损导出与矢量排版子系统
                ├── xlsx_writer.rs          # rust_xlsxwriter constant_memory 单表/多表流式保真写出器
                ├── text_writers.rs         # CSV / JSON / XML / YAML / SQL(含 DDL) 流式缓冲写出器
                └── pdf_typst.rs            # 沙箱化 SandboxedReportWorld、安全 Markdown 转译器与矢量 PDF 编译器
```

### 1.3 分层依赖铁律

1. **单向无环调用**：严格遵循 `views → components/hooks/store → ipc → commands → import/ops/export → engine`。底层 `engine` 与 `ops` 模块不反向依赖 Tauri 窗口对象，保证核心算法 100% 可脱离 GUI 在纯 `cargo test` 下高速单测。
2. **单一解析与计算真值源**：所有文件解析、剪贴板表格解析、数值/日期判定、筛选排序、清洗、表达式与透视全部收敛在 Rust 内核实现，前端不重复维护第二套 CSV/JSON/XML/YAML 解析器或前端全表聚合逻辑，从根源消除前后端口径漂移。
3. **零双轨遗留**：全栈严格按 `V1.0.0` 单一正式架构实现，不引入浏览器环境嗅探分支、IndexedDB 全表缓存分支或位图截图导出 PDF 分支。

---

### 1.4 全量技术栈与核心组件版本锁定清单（Pinned Component Matrix）

本节锁定全工程编译环境、后端 Crate、前端 NPM 包与安全测试工具的精确版本、启用特性（Features）与开源许可证。工程 `Cargo.toml`、`Cargo.lock`、`package.json` 与 `package-lock.json` 必须与此清单保持一致，升级任何主/次版本须经全套回归门禁验证并同步更新本节。

#### 表 1.4-A：编译工具链与系统运行环境锁定基线

| 环境组件 | 精确锁定版本 | 用途与兼容性约束说明 |
| :--- | :--- | :--- |
| **Rust 编译器与工具链** | 基准锁定 `1.92.0`（`rust-toolchain.toml`，Edition `2021`，兼容 `1.92.0 ~ 1.99.x`） | `typst 0.15.1` 最低要求 Rust `1.92`；`Cargo.toml` 显式声明 `rust-version = "1.92"` |
| **Windows C/C++ 工具链** | `MSVC 19.40+`（Visual Studio 2022 v17.10+ Build Tools）+ Windows 11 SDK `10.0.22621.0` | 编译 `duckdb` 静态内嵌 C++ 引擎与 Windows 原生 API 链接必需 |
| **macOS 编译工具链** | `Xcode Command Line Tools 16.0`（Apple Clang `16.0.0`） | 编译 `aarch64-apple-darwin` 与 `x86_64-apple-darwin` 并合并 `universal-apple-darwin` 二进制 |
| **Node.js 与 npm** | 基准锁定 `22.14.0`（`.nvmrc`，兼容 `22.12+ ~ 24.x`），npm `10.9.2+` | 前端构建、Vitest 单元测试与桌面端 WebView2 CDP 测试运行环境 |
| **系统内置 WebView 内核** | Windows：Edge `WebView2 Evergreen Runtime`（`120.0+`，NSIS/MSI 内置标准下载引导器）；macOS：`WKWebView`（macOS 10.15+） | 免打包 Chromium 内核，保持安装包 `≤ 35 MB`（Win）/ `≤ 60 MB`（Mac Universal） |
| **本地验证与真值对拍环境** | PowerShell `pwsh 7.6.0+`；Python `3.12.8`（仅开发/测试环境使用，不打入用户安装包）；Microsoft Excel `2021 / Microsoft 365 (16.0+)` | `pwsh` 驱动本地桌面 Excel COM 生成真值快照（生成的 JSON 真值快照入库供云端无 Office 的 GitHub Actions Runner 直接运行对拍单测） |

#### 表 1.4-B：Rust 后端核心依赖版本锁定清单（`src-tauri/Cargo.toml`）

| Crate 名称 | 精确锁定版本 | 显式启用 Features（禁用冗余默认项） | 开源许可证 | 核心工程职责 |
| :--- | :--- | :--- | :---: | :--- |
| `tauri` | `2.12.5` | `default`（`wry`, `compression`, `common-controls-v6`） | MIT OR Apache-2.0 | 桌面窗口宿主、原生文件拖放、强类型 IPC 与二进制/流式通道 |
| `tauri-build` | `2.5.0` | `[]` | MIT OR Apache-2.0 | 编译期资源打包、图标嵌入与权限 Schema 生成 |
| `tauri-plugin-dialog` | `2.8.4` | `default` | MIT OR Apache-2.0 | 操作系统原生多选文件导入框与导出目录选择框（与前端 `2.8.4` 精确同版本） |
| `tauri-plugin-fs` | `2.7.1` | `default` | MIT OR Apache-2.0 | 受限作用域文件系统基础能力声明（与前端 `2.7.1` 精确同版本；**不引入 `plugin-shell` 减少攻击面**） |
| `duckdb` | `1.20001.0` | `["bundled"]` | MIT | 静态源码内嵌 DuckDB 1.2 列式分析引擎（零外部动态库依赖） |
| `tokio` | `1.54.1` | `["rt-multi-thread", "sync", "time", "macros"]` | MIT | 异步任务调度、阻塞线程池隔离与连接互斥并发控制 |
| `tokio-util` | `0.7.20` | `["rt"]` | MIT | 提供线程安全层级 `CancellationToken` 实现毫秒级任务取消 |
| `calamine` | `0.39.0` | `["dates"]` | MIT | 纯 Rust 高速读取 `.xlsx` / `.xlsm` / `.xlsb` / `.xls` / `.ods` 单元格与合并范围 |
| `rust_xlsxwriter` | `0.105.0` | `["constant_memory", "zlib"]` | MIT OR Apache-2.0 | O(1) 常量内存流式写出单工作表及多工作表打包 `.xlsx` |
| `csv` | `1.4.0` | `default` | MIT OR Unlicense | RFC 4180 标准流式 CSV/TSV 读写基础组件 |
| `quick-xml` | `0.37.5` | `default` | MIT | 流式解析/写出 XML、XSD、提取 OOXML 样式/公式，并以容错模式（`check_end_names(false)`）解析伪 HTML `.xls` 与剪贴板 HTML `<table>` |
| `saphyr-parser` | `0.4.1` | `default` | MIT OR Apache-2.0 | YAML 1.2 事件流解析器，支撑 `failsafe` 标量原文保留与别名展开计数熔断 |
| `encoding_rs` | `0.8.44` | `default` | MIT OR Apache-2.0 | 高性能 UTF-8 / UTF-16 LE/BE / GB18030 流式字符集解码 |
| `codepage` | `0.1.3` | `default` | MIT OR Apache-2.0 | OLE2 BIFF `.xls` 代码页编号至 `encoding_rs` 映射 |
| `zip` | `4.6.1` | `default-features = false, features = ["deflate"]` | MIT | OOXML / ODS 压缩包读取与解压字节流上限包裹校验 |
| `cfb` | `0.14.0` | `default` | MIT | OLE2 复合文档容器解析与加密流（`EncryptedPackage`）前置识别 |
| `typst` | `0.15.1` | `default` | Apache-2.0 | 本地嵌入式多页排版编译器核心 |
| `typst-pdf` | `0.15.1` | `default` | Apache-2.0 | 将编译后的 Typst 文档树无损输出为原生矢量 PDF 1.7 字节流 |
| `typst-kit` | `0.15.1` | `["embed-fonts"]`（禁用网络包下载器） | Apache-2.0 | 内存字体槽位索引与字体回退加载辅助 |
| `serde` | `1.0.229` | `["derive"]` | MIT OR Apache-2.0 | 跨端数据结构强类型序列化与反序列化 |
| `serde_json` | `1.0.154` | `["raw_value", "preserve_order"]` | MIT OR Apache-2.0 | 保真保留任意精度数字原文与 JSON 对象键出现顺序 |
| `ryu` | `1.0.20` | `default` | Apache-2.0 OR BSL-1.0 | IEEE-754 双精度最短精确无损十进制字符串格式化（按 `Apache-2.0` 分支满足合规白名单） |
| `thiserror` | `2.0.21` | `default` | MIT OR Apache-2.0 | 零样板定义领域 `AppError` 枚举与错误源链转换 |
| `chrono` | `0.4.45` | `default-features = false, features = ["std", "clock"]` | MIT OR Apache-2.0 | 无闰年偏差公历日期计算、1900/1904 序列转换与 `DATEDIFF` 运算 |
| `sha2` | `0.11.3` | `default` | MIT OR Apache-2.0 | 计算源文件路径 SHA-256 脱敏摘要与发布产物完整性哈希 |
| `uuid` | `1.29.3` | `["v4", "fast-rng"]` | MIT OR Apache-2.0 | 生成不可预测的 128 位十六进制物理表标识符（`[0-9a-f]{32}`） |

#### 表 1.4-C：前端运行时、工程构建与测试安全工具版本锁定清单（`package.json` 及 QA 工具链）

| 包名 / 工具名 | 精确锁定版本 | 依赖分类 | 开源许可证 | 核心工程职责与版本约束 |
| :--- | :--- | :---: | :---: | :--- |
| `react` / `react-dom` | `19.3.1` | Runtime | MIT | 现代函数式 UI 渲染引擎（严格并发安全与纯函数渲染） |
| `@types/react` / `@types/react-dom` | `19.3.0` | Dev | MIT | React 19 官方静态类型定义包 |
| `react-router-dom` | `7.18.5` | Runtime | MIT | 客户端内存路由（MemoryRouter）驱动 5 大视图切换 |
| `zustand` | `5.0.16` | Runtime | MIT | 极简全局元数据与界面偏好状态库 |
| `ag-grid-community` | `33.3.2` | Runtime | MIT | 社区版高性能数据网格内核（`infinite` 块级虚拟滚动模型） |
| `ag-grid-react` | `33.3.2` | Runtime | MIT | AG Grid 官方 React 渲染桥接层（**与 `ag-grid-community` 精确锁定同补丁版本**） |
| `@ag-grid-community/locale` | `33.3.2` | Runtime | MIT | 简体中文官方本地化词条包（**三包严格同版本 `33.3.2`**） |
| `echarts` | `5.6.0` | Runtime | Apache-2.0 | Canvas 交互图表、2x PNG 导出及离屏无损矢量 SVG 渲染引擎 |
| `lucide-react` | `0.460.0` | Runtime | ISC | 统一视觉字重的线性矢量图标集（支持按需 Tree-shaking） |
| `xlsx`（SheetJS CE） | `0.20.3` | Runtime | Apache-2.0 | 锁定官方 tarball + SHA-512 校验值，**仅限在隔离 Worker 内用于异常容器兜底与 xls/xlsb 稀疏公式提取** |
| `@tauri-apps/api` | `2.12.4` | Runtime | MIT OR Apache-2.0 | 前端 Tauri IPC 接口（Tauri 2.12 系列中 JS 包 `2.12.4` 与 Rust `tauri 2.12.5` 为官方配套锁定版本） |
| `@tauri-apps/plugin-dialog` | `2.8.4` | Runtime | MIT OR Apache-2.0 | 与后端 `tauri-plugin-dialog 2.8.4` 精确对称锁定 |
| `@tauri-apps/plugin-fs` | `2.7.1` | Runtime | MIT OR Apache-2.0 | 与后端 `tauri-plugin-fs 2.7.1` 精确对称锁定 |
| `typescript` | `5.9.3` | Dev | Apache-2.0 | 静态类型编译器（开启 `strict`、`noUncheckedIndexedAccess`、`noUnusedLocals`） |
| `vite` / `@vitejs/plugin-react` | `6.4.5` / `4.7.0` | Dev | MIT | 极速前端模块打包与按路由代码分割（Code Splitting） |
| `tailwindcss` / `postcss` / `autoprefixer` | `3.4.19` / `8.5.32` / `10.6.2` | Dev | MIT | 原子化样式构建与 CSS Token 主题映射 |
| `@tauri-apps/cli` | `2.12.4` | Dev | MIT OR Apache-2.0 | 桌面开发联调与跨平台安装包构建 CLI |
| `vitest` / `jsdom` | `3.2.7` / `26.0.0` | Dev | MIT | 前端单元、组件 DOM 与跨端契约一致性测试运行环境 |
| `puppeteer` | `25.16.0` | Dev | Apache-2.0 | 驱动 `tools/verify-ui.cjs`（`tablesmith-verify`）与 E2E 脚本连接真实桌面 `exe` 执行像素级验收 |
| `pypdf` / `pdfplumber` | `5.3.0` / `0.11.5` | Python QA | BSD-3-Clause / MIT | 自动化解析编译产出的矢量 PDF，断言页数、中文可提取性与跨页重复表头 |
| `cargo-deny` | `0.18.0` | CI Gate | MIT OR Apache-2.0 | CI 自动审计 Rust 依赖树开源许可证白名单（支持 `OR` 表达式）与禁用包黑名单 |
| `gitleaks` | `8.30.1` | Security Gate | MIT | 提交前与 CI 阶段仓库敏感凭证扫描门禁 |
| `Noto Sans CJK SC`（子集） | `2.004`（Regular + Bold 子集） | Bundled Asset | SIL OFL-1.1 | 随 `src-tauri/resources/fonts/` 离线打包（完整覆盖《通用规范汉字表》8,105 字、GB2312、ASCII 及 `¥$€£₩฿%‰` 财务符号，体积约 7.5 MB） |

#### 1.4.4 明确禁用的依赖与技术黑名单

1. **禁止引入位图截图式 PDF 库**（如 `jspdf`、`html2canvas`、`dom-to-image`）：避免导出模糊位图、文字不可检索与长表跨页腰斩。
2. **禁止引入过时的第三方图表封装壳**（如 `echarts-for-react`）：直接基于原生 `echarts 5.6.0` 与 React `useRef` 精确受控生命周期，杜绝 React 19 严格模式下的双实例泄漏。
3. **禁止在前端包保留重复数据解析库**（如 `papaparse`、`fast-xml-parser`、`js-yaml`）：所有文本与结构化文件统一由 Rust 内核解析，减小前端包体积并保证唯一保真口径。
4. **禁止引入任何传染性许可证组件**（GPL / LGPL 动态链接受限项 / AGPL / SSPL / 商业付费授权组件如 `ag-grid-enterprise`）。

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
        int schema_version PK "固定为 1"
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
-- 1. 工作区控制表（单行记录，schema_version 固定为 1）
CREATE TABLE IF NOT EXISTS workspace_meta (
    schema_version         INTEGER PRIMARY KEY CHECK (schema_version = 1),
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

**数据库连接初始化标量函数注册**：在打开每个 DuckDB 连接时，通过 `Connection::create_scalar_function` 注册两个零副作用纯 Rust 向量化标量函数——`ts_parse_num(VARCHAR) -> DOUBLE` 与 `ts_parse_date(VARCHAR) -> BIGINT`，直接调用 `src-tauri/src/ops/numeric_date.rs` 中的统一解析器，保证即使用户对未生成伴生 `n_<i>`/`d_<i>` 的混合文本列执行数值筛选、排序或 AST 算术计算，其解析语义也与入库期 100% 严格一致。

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

### 2.4 DuckDB 运行时安全锁、内存配额与损坏自愈

1. **引擎级安全与内存初始化配置**：
   ```sql
   SET enable_external_access = false;               -- 物理锁死 DuckDB SQL 直接读写本地磁盘或发起 HTTP 请求的能力
   SET autoinstall_known_extensions = false;         -- 禁止任何联网自动下载扩展行为
   SET autoload_known_extensions = false;
   SET memory_limit = '<min(40% RAM, 4GB)>';
   SET temp_directory = '<$APPDATA/com.zhanglx.tablesmith/tmp>';
   SET threads = <clamp(num_cpus, 2, 8)>;
   SET preserve_insertion_order = true;
   ```
2. **空间回收与完整性自愈**：
   - 每次执行 `dataset_remove`、`reset_steps`、`commit_steps_to_sheet` 或 `close_temp_sheet` 删除底层表后，若累计释放行数超过 `100,000` 行则自动执行 `FORCE CHECKPOINT` 收缩 WAL 日志并归还空闲页；
   - `workspace_init` 启动时验证数据库可正常打开且 `workspace_meta.schema_version == 1`，同时自动遍历清理上一次异常退出可能遗留的 `temp_views` 临时物理表与 `tmp/` 溢写残片；若数据库文件头损坏无法挂载，自动将其重命名为 `workspace.duckdb.corrupt.<unix_ms>`，原地创建全新数据库并在返回载荷中附带 `recoveredFromCorruption: true` 供界面弹出温和提示。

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

export interface ReportDocumentSpec {
  orientation: 'portrait' | 'landscape';
  headerText?: string;
  showPageNumbers: boolean;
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
| 工作区列式库 | `$APPDATA/com.zhanglx.tablesmith/workspace.duckdb` | 数据源元数据、三通道工作表、步骤快照、受信任授权导出目录白名单 | 关闭数据源实时 `DROP TABLE` + 按阈值 `CHECKPOINT`；体积 `> 2 GB` 温和提醒；启动完整性校验与损坏自动隔离重建 |
| 外部计算溢写池 | `$APPDATA/com.zhanglx.tablesmith/tmp/` | 超出内存配额时外部归并排序与哈希分组临时块 | 应用启动及正常退出时自动清空目录 |
| 本地环形诊断日志 | `$APPDATA/com.zhanglx.tablesmith/logs/tablesmith.log` | 启动环境、IPC 耗时指标、空间水位与错误码摘要 | 滚动上限 `5 MB × 3` 个文件；**绝对禁止写入单元格数据与明文敏感路径** |
| WebView `localStorage` | 窗口本地存储 | 纯 UI 偏好：`theme_mode`、`sidebar_collapsed`、`table_zoom`、`value_mode`、`recent_history`（上限 25 条元数据） | 严禁存储任何业务行数据或用于权限判定的目录白名单 |
| 可复用步骤文件 | 用户选定导出路径 `*.tablesmith-steps.json` | `Recipe`（`version: 1`）单表算子序列 JSON | UTF-8 无 BOM 编码，读取时强制大小限制（`≤ 5 MB`）与 Schema 校验 |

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

### 3.2 七大功能域全量 43 个强类型 IPC 命令详表

| 域 | 序号 | 命令名称 | 并发 | 请求入参（`camelCase`） | 成功返回值 | 前置安全校验与核心职责 |
| :--- | :---: | :--- | :---: | :--- | :--- | :--- |
| **1. 工作区管理** | 1 | `workspace_init` | `W` | `()` | `WorkspaceSnapshot` | 打开/自愈数据库、清理孤立 `temp_views` 与 `tmp/`，秒级返回工作区元数据与磁盘字节数 |
| | 2 | `workspace_set_active` | `W` | `{ activeDatasetIndex: number, activeSheetIndex: number }` | `()` | 校验索引越界并更新 `workspace_meta` 激活位置 |
| | 3 | `dataset_remove` | `W` | `{ datasetId: string }` | `{ workspaceBytes: number }` | 事务级 `DROP` 该数据源全部 `s_`、`m_`、`e_`、步骤快照与关联 `temp_views`，按需 `CHECKPOINT` |
| | 4 | `workspace_vacuum` | `W` | `()` | `{ workspaceBytes: number }` | 执行 `FORCE CHECKPOINT` 压缩空闲页并清理溢写目录，返回最新体积 |
| **2. 多源保真导入** | 5 | `import_file_to_workspace` | `W` | `{ path: string, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `ImportOutcomePayload` | 校验 15 种白名单扩展名、`≤ 200 MB`、共享只读打开、ZIP 解压 `≤ 1 GB`、加密头与恶意结构拦截，流式入库三通道表 |
| | 6 | `import_clipboard_text` | `W` | `{ text: string, html?: string, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ dataset: DatasetMeta, workspaceBytes: number }` | 校验总大小 `≤ 20 MB`，优先走 Rust HTML 纯文本表格保真解析，否则走分隔符解析并入库 |
| | 7 | `read_file_bytes` | `FS` | `{ path: string }` | `tauri::ipc::Response`（`ArrayBuffer`） | 仅放行电子表格白名单扩展名且 `≤ 200 MB`；**若文件为 ZIP 容器强制先经 `BoundedZipReader` 预检总解压 `≤ 1 GB` / 单流 `≤ 512 MB`**，严防压缩炸弹流入隔离 Worker |
| | 8 | `import_raw_workbook` | `W` | `{ fileName: string, fileType: string, workbook: RawWorkbook, taskId: string, sessionId?: string, chunkIndex?: number, isLastChunk?: boolean }` | `{ sessionId: string, dataset?: DatasetMeta, workspaceBytes?: number }` | 校验单表 `≤ 1,024` 列与 `≤ 5,000,000` 行；支持 `50,000` 行分片追加，末片原子提交注册元数据 |
| | 9 | `append_sheet_formulas` | `W` | `{ datasetId: string, patches: Array<{ sheetIndex: number, formulas: Array<[number, number, string]> }> }` | `{ updatedCount: number }` | 校验坐标合法性，批量补写 `xls`/`xlsb` 稀疏公式至 `m_<sheet_id>` 并更新 `has_formulas` |
| **3. 虚拟看表与检索复制** | 10 | `query_sheet_page` | `R` | `{ sheetId: string, startRow: number, endRow: number, sortModel: SortSpec[], filterModel: ColumnFilterSpec[], valueMode: ValueMode, useWorkingSteps?: boolean, taskId: string }` | `{ rows: PageRow[], totalRows: number, filteredRows: number }` | 单页限制 `endRow - startRow <= 500`；参数化筛选排序、透明叠加 `active` 覆写与稀疏 `m_` |
| | 11 | `query_column_distinct_values` | `R` | `{ sheetId: string, colIdx: number, search?: string, limit: number, valueMode: ValueMode, useWorkingSteps?: boolean, taskId: string }` | `{ values: string[], totalDistinct: number, truncated: boolean }` | 参数化查询指定列去重取值（`limit <= 2000`），支撑列头多选筛选与透视无截断切片器搜索 |
| | 12 | `search_sheet` | `R` | `{ sheetId: string, query: string, colIdx?: number, caseSensitive: boolean, exact: boolean, sortModel: SortSpec[], filterModel: ColumnFilterSpec[], filterValueMode: ValueMode, searchValueMode: ValueMode, useWorkingSteps?: boolean, limit: number, taskId: string }` | `{ totalMatches: number, hits: Array<{ rowIndex: number, rowId: number, colIdx: number }> }` | `filterValueMode` 保障列头筛选行集与主表一致，`searchValueMode` 独立支撑搜索条「按原始值匹配」开关，返回可视 `rowIndex` 与物理 `rowId`（`limit <= 10000`） |
| | 13 | `copy_sheet_range` | `R` | `{ sheetId: string, range: { r1: number, c1: number, r2: number, c2: number }, colIndices: number[], sortModel: SortSpec[], filterModel: ColumnFilterSpec[], valueMode: ValueMode, includeHeaders: boolean, statsOnly?: boolean, useWorkingSteps?: boolean, taskId: string }` | `{ tsv?: string, statsTruncated: boolean, stats: { count: number, numericCount: number, sum: number, avg: number } }` | 快算窗口 `200,000` 格（超限 `statsTruncated=true`）；复制时限制 `≤ 200,000` 行且 `≤ 32 MB` UTF-8 体积，Kahan `FSUM` 精确汇总并输出 Excel 规范 TSV |
| **4. 体检与受控纠错** | 14 | `run_health_check` | `R` | `{ sheetId: string, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `HealthReport` | 纯只读向量化扫描 11 类规则（含报表内嵌小标题行豁免）并返回 7 类一键修复步骤模板 |
| | 15 | `apply_cell_edit` | `W` | `{ sheetId: string, rowId: number, colIdx: number, newValue: string, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ edit: CellEditActionResult \| null, editCount: number, stepCount: number, stepReplayWarning?: string }` | 先独立提交 `active` 覆写事务；若存在 `sheet_steps` 则重放刷新快照链，若第 `k` 步失效则截断删除 `>= k` 失效快照并返回 `stepReplayWarning`（绝不回滚源表编辑） |
| | 16 | `undo_cell_edit` | `W` | `{ sheetId: string, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ undoneEdit: CellEditActionResult \| null, editCount: number, stepCount: number, stepReplayWarning?: string }` | 独立提交最新 `active` 转 `undone` 事务；若存在 `sheet_steps` 按同规则重放刷新或截断告警 |
| | 17 | `redo_cell_edit` | `W` | `{ sheetId: string, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ redoneEdit: CellEditActionResult \| null, editCount: number, stepCount: number, stepReplayWarning?: string }` | 独立提交最早 `undone` 转 `active` 事务；若存在 `sheet_steps` 按同规则重放刷新或截断告警 |
| | 18 | `restore_cell_original` | `W` | `{ sheetId: string, rowId: number, colIdx: number, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ restoredCount: number, editCount: number, stepCount: number, stepReplayWarning?: string }` | 独立提交目标格覆写置 `discarded` 事务并恢复原格式/公式；若存在 `sheet_steps` 同步重放刷新或截断告警 |
| | 19 | `clear_all_cell_edits` | `W` | `{ sheetId: string, taskId?: string, onProgress?: Channel<TaskProgressPayload> }` | `{ clearedCount: number, stepCount: number, stepReplayWarning?: string }` | 独立提交整表覆写置 `discarded` 事务（前端必经二次确认）；若存在 `sheet_steps` 同步重放刷新或截断告警 |
| | 20 | `list_cell_edits` | `R` | `{ sheetId: string }` | `CellEditRecord[]` | 按最新修改时间倒序返回当前所有存在 `active` 覆写的唯一单元格审计明细 |
| **5. 加工、AST、透视与步骤** | 21 | `get_sheet_steps` | `R` | `{ sheetId: string }` | `SheetStepsState` | 读取指定工作表当前持久化的未提交步骤链摘要、最新快照 `SheetMeta` 与 `pivotSourceStepIndex` |
| | 22 | `preview_expression` | `R` | `{ sheetId: string, expr: string, sampleSize: number, useWorkingSteps?: boolean }` | `{ ok: boolean, samples?: string[], error?: AppErrorPayload }` | 执行 AST 词法/语法/27 函数白名单校验，并对前 `sampleSize`（默认 5）行实时求值预览 |
| | 23 | `apply_step` | `W` | `{ sheetId: string, step: RecipeStep, replaceLastPivot?: boolean, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `SheetStepsState` | 物化单步算子至快照表（若 `replaceLastPivot` 且末步为 `pivot` 则基于 `pivotSource` 原子替换末步） |
| | 24 | `undo_step` | `W` | `{ sheetId: string }` | `SheetStepsState` | 销毁最后一步快照表并精确回退至上一步（或源表）状态 |
| | 25 | `reset_steps` | `W` | `{ sheetId: string }` | `SheetStepsState` | 销毁当前表全部未提交步骤快照并退回源表状态 |
| | 26 | `commit_steps_to_sheet` | `W` | `{ sheetId: string }` | `{ committedSheetMeta: SheetMeta }` | 单事务以最新步骤快照替换 `s_`/`m_`、清空 `pivot_col_meta`、清空基于旧行号的 `e_`（`editCount = 0`）并清空 `sheet_steps` |
| | 27 | `read_recipe_file` | `FS` | `{ path: string }` | `Recipe` | 校验扩展名 `.tablesmith-steps.json` 且 `<= 5 MB`，严格验证 `version: 1` 与每步参数结构 |
| | 28 | `replay_recipe` | `W` | `{ sheetId: string, steps: RecipeStep[], taskId: string, onProgress: Channel<TaskProgressPayload> }` | `SheetStepsState` | 先执行全链静态列名演化预检（缺列返 `MISSING_COLUMN`、列重名冲突返 `INVALID_INPUT`，零改动阻断），通过后顺序执行全部步骤 |
| | 29 | `pivot_drill_detail` | `RW` | `{ sourceSheetId: string, sourceStepIndex?: number, pivotConfig: PivotConfig, rowTarget: DrillRowTarget, colTarget: DrillColTarget, taskId: string }` | `{ label: string, resultSheet: SheetMeta }` | 在 `pivotSource` 上按精确谓词筛选匹配源行（严格隔离空串维度桶与总计），按 `__row_id ASC` 注册 `temp_views` |
| | 30 | `save_result_as_sheet` | `W` | `{ source: { kind: 'temp'; tempSheetId: string } \| { kind: 'workingSteps'; sheetId: string }, targetDatasetId: string, sheetName: string }` | `{ newSheetMeta: SheetMeta }` | 将临时视图或当前步骤链快照深拷贝注册为目标数据源下的独立静态工作表（解除 `pivotCols` 下钻绑定） |
| | 31 | `close_temp_sheet` | `W` | `{ tempSheetId: string }` | `()` | 销毁指定 `temp_views` 物理表与稀疏元数据表 |
| **6. 跨表对比、关联与图表** | 32 | `compare_sheets` | `RW` | `{ baselineSheetId: string, targetSheetId: string, config: CompareConfig, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ summary: DiffOrJoinSummary, resultSheet: SheetMeta }` | 引擎级规范化键窗口去重 + `FULL OUTER JOIN` 差异比对，注册差异临时视图表 |
| | 33 | `join_or_union_sheets` | `RW` | `{ leftSheetId: string, rightSheetIds: string[], config: JoinConfig \| UnionConfig, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ summary: DiffOrJoinSummary, resultSheet: SheetMeta }` | 执行 4 类 JOIN（任一配对键为空不匹配，含首条匹配与全展开双模式，防 500 万行爆炸）或多表 Union |
| | 34 | `query_chart_series` | `R` | `{ sheetId: string, config: ChartQueryConfig, useWorkingSteps?: boolean, taskId: string }` | `ChartSeriesPayload` | 后端按 X 轴分组聚合或等距采样至 `<= maxPoints`（2,000），缺失/非数值格输出 `null` |
| | 35 | `query_kpi_metrics` | `R` | `{ items: ReportKpiItem[], taskId: string }` | `{ results: Array<{ id: string, value: number \| null, display: string }> }` | 支持按卡片 `useWorkingSteps` 批量向量化计算报告画布 `kpiRow` 各指标卡聚合值并拼接前后缀 |
| **7. 安全导出与任务控制** | 36 | `pick_export_dir` | `W+FS` | `()` | `{ dirPath: string \| null }` | 由 Rust 唤起原生文件夹选择框，将规范化真实路径写入 `workspace_meta.authorized_export_dirs` |
| | 37 | `export_dataset` | `R+FS` | `{ sheetIds: string[], format: 'xlsx' \| 'csv' \| 'json' \| 'xml' \| 'yaml' \| 'sql', targetPath: string, valueMode: ValueMode, options: ExportOptions, useWorkingSteps?: boolean, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ savedPath: string, bytesWritten: number }` | 校验受信任目录白名单与防符号链接逃逸、清洗文件名、防覆盖递增、流式写出临时文件后原子重命名 |
| | 38 | `export_vector_pdf` | `R+FS` | `{ reportSpec: ReportDocumentSpec, targetPath?: string, printPreview?: boolean, taskId: string, onProgress: Channel<TaskProgressPayload> }` | `{ savedPath: string, pageCount: number }` | 拉取 KPI 与摘要表数据编译原生矢量 PDF；当 `printPreview=true` 时落盘至 `$APPDATA/tmp/` 并唤起系统原生打印面板，确保打印与导出 PDF 分页 100% 一致 |
| | 39 | `save_text_artifact` | `FS` | `{ targetPath: string, content: string }` | `{ savedPath: string }` | 仅放行 `.tablesmith-steps.json` 与 `.svg`（上限 `20 MB`），执行目录白名单与防覆盖原子落盘 |
| | 40 | `save_binary_file` | `FS` | 二进制请求体 `Uint8Array` + 头部 `x-target-path` | `{ savedPath: string }` | 仅放行 `.png`（上限 `50 MB`）且校验 PNG 文件魔数 `\x89PNG\r\n\x1a\n`，防覆盖原子落盘 |
| | 41 | `get_unique_filepath` | `FS` | `{ path: string }` | `string` | 预览计算防覆盖递增后的目标路径（`name (1).ext`，探测上限 10,000 次） |
| | 42 | `show_in_folder` | `FS` | `{ path: string }` | `()` | 校验文件真实存在后，Windows 调 `explorer.exe /select,`（参数隔离传递非拼接 shell），macOS 调 `open -R` |
| | 43 | `cancel_task` | `R` | `{ taskId: string }` | `boolean` | 命中运行中任务立即触发中断，未登记任务记入 `cancelled_before_register` 预取消表，两种情况均返回 `true` |

---

## 4. 核心后端子系统算法与工程设计

### 4.1 多源保真导入管线、ECMA-376 格式器与表头规整器

```mermaid
sequenceDiagram
    participant U as 用户 (选择/拖放/粘贴)
    participant FE as React / useFileImport
    participant RS as Rust import & security
    participant WK as 隔离 Worker (仅罕见兜底/xls公式补读)
    participant DB as DuckDB 专用写连接

    U->>FE: 触发单文件/批量文件或剪贴板导入
    FE->>FE: 分配 taskId + 创建 Channel<TaskProgressPayload>
    FE->>RS: invoke("import_file_to_workspace", { path, taskId, onProgress })
    RS->>RS: 扩展名白名单 + 文件 <=200MB + 共享只读句柄 + 加密头嗅探
    alt 主路径: Rust 原生流式解析 (xlsx/xlsm/xlsb/xls[BIFF+伪HTML+XML]/ods/csv/tsv/txt/json/jsonl/ndjson/yaml/yml/xml/xsd)
        RS->>RS: BoundedReader(ZIP<=1GB) + 5级编码探测 + 保真解析 + ECMA-376格式渲染 + 表头与多块规整
        RS->>DB: 校验列数<=1024 / 行数<=500万, Appender 每10,000行写入 s_与稀疏 m_ 并推送进度
        DB-->>RS: ACID 事务提交返回 DatasetMeta + workspaceBytes
        alt xls / xlsb 含待补读复杂公式 (formulasPending == true)
            RS-->>FE: { kind: "needsFormulaBytes", dataset, workspaceBytes }
            FE->>RS: invoke("read_file_bytes", { path })
            FE->>WK: 仅提取稀疏公式坐标 [row, col, formula]
            FE->>RS: invoke("append_sheet_formulas", { datasetId, patches })
        else 常规直接完成
            RS-->>FE: { kind: "imported", dataset, workspaceBytes }
        end
    else 罕见非标容器兜底路径
        RS-->>FE: { kind: "needsFallback", fileName, fileType, reason }
        FE->>RS: invoke("read_file_bytes", { path })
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
2. **沙箱化 `TypstWorld` 多页矢量 PDF 编译器（`pdf_typst.rs`）**：
   - 实现 `typst::World` Trait 的纯内存沙箱结构体 `SandboxedReportWorld`：
     - `library()`：标准排版库实例；
     - `book()` & `font()`：进程首次进入报告预览或导出 PDF 时通过 `OnceLock` 懒加载内嵌的 `Noto Sans CJK SC` Regular/Bold 字体子集及本机无版权风险系统回退字体（不阻塞应用冷启动！）；
     - `source(FileId)` 与 `file(FileId)`：**仅映射根虚拟文档 `/main.typ` 以及内存哈希表中已通过 XML 良构校验的虚拟图表文件 `/charts/<block_id>.svg`（移除任何外部 `xlink:href` / `<script>` / `<foreignObject>` 标签）**；任何其他路径访问直接返回 `FileError::AccessDenied`，从底层物理根除模板读取本地磁盘文件的可能性；
   - **跨页长表与防孤行模板生成规范**：
     - 页面设定 `#set page(paper: "a4", flipped: <landscape>, margin: (top: 20mm, bottom: 18mm, x: 16mm), header: ..., footer: context [...])`；
     - 数据摘要表生成 `#table(columns: ..., stroke: 0.5pt + rgb("#cbd5e1"), table.header(repeat: true, ...), ...)`，天然实现任意跨页自动重复表头且同行单元格不跨页撕裂；
     - 图表块包裹 `#block(breakable: false, width: 100%)[...]`，小节标题设定 `#set heading(hanging-indent: 0pt); #show heading: set block(sticky: true)` 杜绝标题孤悬页尾。


---

## 5. 前端架构、五大业务视图组件设计与视觉 Token 体系

### 5.1 路由拓扑、按需代码分割与应用壳层树

前端采用 `MemoryRouter` 管理五个顶层路由，首屏仅同步加载壳层与数据源看表核心模块（`DataSourceView`），其余四个重型业务视图（特别是包含 `echarts 5.6` 的图表与报告视图）通过 `React.lazy` + `Suspense` 按路由拆包懒加载，确保冷启动首包解析执行耗时最小化（支撑 `PERF-01 ≤ 1.5 s`）：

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
   - 左侧 `360px` 模块编排栏管理全局页面参数（纵/横向、页眉文案、页码开关）与可上下排序的模块卡片流（首次打开自动初始化 `header + kpiRow + chart + summaryTable` 四段式模板）；
   - 右侧灰底画布按 `210 : 297`（或横向 `297 : 210`）比例实时预览各模块内容（`kpiRow` 调 `query_kpi_metrics`、`summaryTable` 调 `query_sheet_page`、`chart` 直接挂载受控 ECharts 组件实例而非注入原始 SVG HTML 字符串、`markdownNotes` 经 `markdownSanitizer` 渲染纯安全 React 节点树，全程零 `dangerouslySetInnerHTML`）；
   - 点击「导出矢量 PDF」或按 `Ctrl/Cmd+P` 打印时，先对报告中所有 `chart` 模块调用 `svgChartExporter` 提取纯净 `<svg>` 字符串填入 `ReportDocumentSpec`，随后调用 `export_vector_pdf`（打印时传 `printPreview: true`）在 Rust Typst 沙箱内毫秒级编译多页矢量 PDF 并落盘或唤起系统原生打印面板。

### 5.4 全站快捷键焦点仲裁状态机

```mermaid
flowchart TD
    Key["全局 keydown 事件捕获"] --> EscTop{"按键为 Esc?"}
    EscTop -->|"是"| EscStack["按浮层栈自顶向下关闭最顶层并 stopPropagation:\n二次确认框 -> 导出/明细模态框 -> 体检/审计抽屉\n-> 浮动搜索条 -> 正在编辑的单元格"]
    EscTop -->|"否"| ModalCheck{"存在顶层二次确认框 / 模态框?"}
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

全局样式在 `:root`（浅色）与 `html.dark`（深色）上定义语义化 CSS 变量，同步绑定 Tailwind 配置、AG Grid 33 `--ag-*` 变量及 ECharts 主题参数，确保切换瞬间零白块闪烁：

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
- **后端 Out-of-Core 外部溢写**：DuckDB `memory_limit` 严格锁定不超过 `min(40% 物理内存, 4 GB)`，当在 8 GB 内存轻薄本上对 100 万行宽表执行多级透视或 `FULL OUTER JOIN` 时，自动向 `$APPDATA/com.zhanglx.tablesmith/tmp/` 溢写压缩块完成计算，绝不引发系统级内存枯竭。

---

## 7. 安全架构、STRIDE 威胁模型与纵深防御实现

### 7.1 信任边界与四道强制校验关卡

```mermaid
flowchart LR
    Untrusted["非受信输入面\n1. 外部异构文件/压缩包\n2. 系统剪贴板文本/HTML\n3. WebView IPC 参数\n4. 报告 Markdown 与图表 SVG"] --> Gate1["关卡 1: I/O 与路径边界守卫\n扩展名白名单 / 文件<=200MB\ncanonicalize 防符号链接越界\n加密头拦截 / 防覆盖递增"]
    Gate1 --> Gate2["关卡 2: 流式解析防爆门禁\nBoundedZipReader <=1GB\nJSON<=512层 / YAML节点配额\nXML禁XXE+内部DTD配额 / 列<=1024"]
    Gate2 --> Gate3["关卡 3: 存储与计算隔离\nDuckDB 禁外部访问\n随机十六进制表名 + 100%参数化SQL\n27函数白名单 AST 编译器 (零eval)"]
    Gate3 --> Gate4["关卡 4: 交付沙箱与隐私防泄\nTypstWorld 纯内存无读盘沙箱\n脱敏同步擦除 display/formula\n日志零业务数据 + Gitleaks 门禁"]
    Gate4 --> Trusted["受保护本地工作区与安全交付产物"]
```

### 7.2 `tauri.conf.json` CSP 与 `capabilities/default.json` 精确安全基线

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
   （注：显式设置 `withGlobalTauri: false`，所有 Tauri 能力仅允许通过编译期打包的受控 ES Module 导入，阻断运行时控制台或注入脚本直接读取全局 `window.__TAURI__` 对象；`connect-src` 物理封死一切公网 HTTP/WebSocket 外联。）

2. **最小权限声明（`src-tauri/capabilities/default.json`）**：
   ```json
   {
     "$schema": "../gen/schemas/desktop-schema.json",
     "identifier": "default",
     "description": "Least-privilege capability baseline for Tablesmith V1.0.0",
     "windows": ["main"],
     "permissions": [
       "core:default",
       "dialog:allow-open",
       "dialog:allow-save",
       {
         "identifier": "fs:scope",
         "allow": [
           { "path": "$APPDATA/**" },
           { "path": "$DOWNLOAD/**" },
           { "path": "$DOCUMENT/**" }
         ]
       }
     ]
   }
   ```
   （注：所有业务文件导入、导出与「在文件夹中显示」均收敛通过 Rust `commands/` 受控函数执行，不向前端开放宽泛的 `$HOME/**` 任意直接读写或 `shell:allow-execute`。）

### 7.3 STRIDE 十二大攻击面纵深防御实现矩阵

| 序号 | STRIDE 类别 | 具体威胁与攻击向量 | Rust / 前端硬性防御实现细节（`security.rs` 及各子系统） |
| :---: | :---: | :--- | :--- |
| 1 | Tampering / Elevation | **导出目录穿越与符号链接（Symlink / NTFS Junction）逃逸** | `validate_export_target(target_path)` 先校验 `target_path` 本身若已存在 `std::fs::symlink_metadata` 且 `file_type().is_symlink()`（包含悬空文件级 Symlink）立即拒绝返回 `PERMISSION_DENIED`；再提取父目录调用 `std::fs::canonicalize()` 解析全部目录级符号链接/NTFS Junction 后的真实物理路径，验证其严格位于 `$APPDATA`、系统默认 `Downloads`/`Documents` 或 `workspace_meta.authorized_export_dirs` 真实路径前缀之下；拒绝任何 `..` 段、UNC 远程网络路径（`\\server\share`）及未授权目录。 |
| 2 | Tampering | **覆盖用户磁盘源文件或已有导出报表** | 源文件句柄强制只读；当合法普通 `target_path` 已存在同名普通文件时，`resolve_unique_path` 使用 `std::fs::symlink_metadata` 探测递增候选名 `name (k).ext`（若某递增候选名恰为文件或符号链接则一并跳过至下一序号）；落盘时使用 `OpenOptions::new().write(true).create_new(true)` 创建同目录随机后缀 `.tablesmith.tmp`、`sync_all()` 刷盘并在重命名前二次核验目标路径不存在符号链接后原子重命名。 |
| 3 | Tampering / Info Disclosure | **SQL 注入与数据库本地文件旁路读取** | 启动连接强制执行 `SET enable_external_access = false`（彻底锁死 `read_csv_auto`、`read_parquet`、`COPY TO` 等 DuckDB 外部访问指令）；表名校验 `^[0-9a-f]{32}$`，列名固定 `c_<i>`，用户输入值 100% 走 `params_from_iter` 参数绑定。 |
| 4 | Elevation | **表达式公式代码注入（RCE）** | `expr_ast.rs` 手写词法与递归下降解析器，仅允许 `27` 个纯计算函数枚举，括号嵌套 `≤ 64` 层，前端与后端零 `eval`、零 `new Function`。 |
| 5 | Denial of Service | **压缩包炸弹（`.xlsx`/`.ods` ZIP Bomb）** | `BoundedZipReader` 对单工作簿累计解压流硬限 `1 GB`、单内部条目硬限 `512 MB`，超限在流读取中途即时熔断。 |
| 6 | Info Disclosure / DoS | **XML 外部实体（XXE）与内部 DTD 指数放大** | `xml_xsd.rs` 扫描到 `<!DOCTYPE` 含 `SYSTEM` 或 `PUBLIC` 立即返回 `MALICIOUS_CONTENT`；无网络客户端依赖；内部实体替换维护累计展开节点预算 `200,000 + len * 20` 与最大递归深度 `64`。 |
| 7 | Denial of Service | **YAML 锚点别名指数放大（Billion Laughs）** | `yaml_safe.rs` 基于 `saphyr-parser` 事件流在 `failsafe` 模式下展开锚点时累加节点计数器，超出 `200,000 + len * 20` 立即终止。 |
| 8 | Denial of Service | **JSON 超深嵌套栈溢出与动态键宽表爆炸** | `json_stream.rs` 使用显式堆栈代替调用栈递归并限制嵌套深度 `≤ 512`；所有格式规整器限制单表最大列数 `≤ 1,024`、最大行数 `≤ 5,000,000`、单格最大字节 `≤ 1 MB`。 |
| 9 | Tampering | **前端 JS 原型链污染（Prototype Pollution）** | 当外部数据包含列名为 `"__proto__"`、`"constructor"` 或 `"prototype"` 时，表格行数据以数组 `cells: string[]` 传输，AG Grid 列绑定使用 `"c0"`, `"c1"` 索引键，稀疏映射表使用 `Map<number, string>` 或 `Object.create(null)`。 |
| 10 | Elevation / Info Disclosure | **报告 Markdown XSS 与 Typst 模板任意文件读取** | 前端禁用 `dangerouslySetInnerHTML`；`markdownSanitizer` 剥离全部 HTML 标签；嵌入 SVG 剥离 `<script>`/`<foreignObject>`/外部 `href`；Typst 编译前转义 `# \ * _ [ ] < > $ @ ~` 全部语法符，且 `SandboxedReportWorld::file()` 物理拒绝虚拟内存表以外的任何路径。 |
| 11 | Tampering | **CSV 导出在下游电子表格触发公式命令注入** | 表匠自身永不执行公式；CSV 导出提供显式 `csvEscapeFormulaPrefix` 选项供对外分发不可信数据时为 `= + - @` 前置单引号防护。 |
| 12 | Info Disclosure | **PII 脱敏残留、诊断日志泄密与命令参数注入** | 清洗/脱敏算子更新值时同步删除对应 `(row_id, col_idx)` 的 `m_` 显示与公式记录；`show_in_folder` 使用 `std::process::Command::new("explorer.exe").arg(format!("/select,{}", canonical_path))` 参数级调用而非 `cmd /c` 拼接；日志严禁写入单元格内容。 |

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
| `PERMISSION_DENIED` | 403 目录无写权限或越界 | 删除未完成临时文件（若有） | 提示目标目录只读或未经授权，提供「重新选择导出目录」快捷按钮 |
| `IO_ERROR` | 500 磁盘满或设备断开 | 删除 `.tablesmith.tmp` 残片 | 提示磁盘剩余空间不足或存储介质不可用，不残留 0 字节损坏文件 |
| `DB_ERROR` | 500 本地存储引擎异常 | 回滚事务并记录错误码至诊断日志 | 展示可操作恢复指引（如执行工作区空间整理或重试） |

### 7.5 本地环形脱敏诊断日志设计（`logging.rs`）

- 日志文件固定位于 `$APPDATA/com.zhanglx.tablesmith/logs/tablesmith.log`，单文件写满 `5 MB` 自动轮转为历史归档 `.log.1`、`.log.2`（连同当前活跃文件共最多保留 `3` 个日志文件，日志总磁盘占用严格封顶 `≤ 15 MB`，超出自动覆盖最旧的 `.log.2`）；
- 每条日志格式为：`[ISO8601_UTC] [LEVEL] [target] cmd=<cmd_name> task=<task_id> rows=<count> elapsed_ms=<ms> status=<ok|err_code>`；
- **编译期类型防泄密约束**：日志宏封装器不接收 `RawSheet`、`PageRow`、`RecipeStep` 等携带业务文本的结构体，仅允许传入数值统计量、脱敏哈希（`source_path_hash[..12]`）与枚举错误码。

---

## 8. 关键架构决策记录（ADR-01 ~ ADR-10）

| ADR 编号 | 决策议题 | 选定方案 | 备选方案对比与核心工程权衡 | 已知代价与重评触发条件 |
| :--- | :--- | :--- | :--- | :--- |
| **ADR-01** | 产品运行宿主 | **纯 Tauri 2.12 原生桌面应用** | Electron 安装包超 150 MB 且基础内存高；同时维护 Web 浏览器版受限于浏览器内存上限与文件沙箱且需写大量双轨分支 | 不支持网页端免安装即开；仅当未来单独立项云端协作产品线时另建工程 |
| **ADR-02** | 本地分析与持久化内核 | **Rust 静态内嵌 DuckDB 1.2 + 三通道保真表** | 前端 JS 数组在 >10 万行即卡顿 OOM；SQLite 行存模式在百万行多维透视与双表 `FULL JOIN` 上慢一个数量级；纯内存 Polars 缺乏单格覆写事务与持久化工作区 | 二进制体积增加约 18 MB、Rust 首次冷编译耗时较长；通过 CI 缓存编译产物化解 |
| **ADR-03** | 百万行数据表格组件 | **AG Grid 33.3 Community `infinite` 虚拟行模型** | `ag-grid-enterprise` 存在商业授权成本与合规限制；自研虚拟Canvas/DOM 表格在列宽拖拽、无障碍与复杂剪贴板上维护成本极高 | 社区版 `infinite` 不含原生树形折叠行，透视多级行维度采用展平维度列 + 底部 `__is_total_row` 标记呈现 |
| **ADR-04** | 电子表格解析与公式提取分工 | **Rust `calamine 0.39` + `quick-xml` 为主，隔离 Worker `SheetJS 0.20.3` 仅作罕见兜底与 `xls`/`xlsb` 公式补读** | 纯 SheetJS 在接近 200 MB 大文件上 JS 堆峰值高且慢；纯 `calamine` 对老旧二进制 BIFF8 `.xls`/`.xlsb` 中的共享公式与跨表引用暂未全量解码 | 需保留受限 Worker 补写通道（`append_sheet_formulas`）；待上游纯 Rust 库完整覆盖 BIFF 公式后可彻底移除 Worker |
| **ADR-05** | 多页报告 PDF 生成方案 | **Rust 嵌入式 `Typst 0.15.1` 沙箱内核 + 内嵌 ECharts 矢量 SVG** | `html2canvas + jsPDF` 输出栅格位图导致文字模糊不可搜索、文件巨大且长表跨页硬切断；调用系统打印转 PDF 跨操作系统分页与页眉页脚不一致 | 需维护 `ReportDocumentSpec` 到 Typst 标记的安全转义编译器并随包携带约 6~8 MB 开源中文字体子集 |
| **ADR-06** | 半结构化格式原始值保真 | **自研流式 JSON 文本解析 + `saphyr-parser` `failsafe` YAML + 纯文本 HTML `.xls`** | 标准 `JSON.parse` 丢失 > $2^{53}-1$ 整数精度与小数尾随零；常规 YAML 解析器篡改前导零邮编与 `yes`/`no` 布尔词 | 需自行维护深度与节点展开配额计数器，由 23 份难点语料与变异测试套件持续守护 |
| **ADR-07** | 计算列求值引擎 | **自研白名单 AST 解析并编译为参数化 DuckDB 向量化 SQL** | 动态 JS `eval` 有严重 RCE 风险且百万行逐行跨语言调用极慢；允许用户手写裸 SQL 存在注入与破坏保真通道风险 | 用户只能使用白名单内的 `27` 个标准函数，换取百万行 `< 2 s` 向量化执行与 100% 安全可控 |
| **ADR-08** | 数据库并发与任务中断模型 | **单实例 DuckDB：1 个 `Mutex` 专用写连接 + 按请求 `try_clone()` 独立读连接** | 全局单连接互斥锁会导致后台体检或透视期间表格滚屏完全卡死；多进程打开同一库文件会产生文件锁竞争 | 并发写请求需串行排队，但单用户桌面交互下写操作低频且快速，读操作实现 100% 无阻塞并行与单任务精准取消 |
| **ADR-09** | 百万行 `.xlsx` 导出方案 | **Rust `rust_xlsxwriter 0.105` 开启 `constant_memory` 流式写出** | 在内存构建完整工作簿 DOM 树导出 50 万行 `.xlsx` 会消耗超过 2 GB 内存导致崩溃 | `constant_memory` 模式要求按行顺序自上而下依次写入单元格，完全契合数据库游标顺序扫描导出模型 |
| **ADR-10** | 图表组件集成方式 | **原生 `echarts 5.6.0` + React `useRef` 受控生命周期** | 第三方 `echarts-for-react` 长期未跟进 React 19 并发渲染规范，易触发多余销毁重建与 Resize 泄漏 | 需在组件内编写约 40 行标准 `useEffect` + `ResizeObserver` 封装，换取完全可控的内存释放与离屏 SVG 导出 |

---

## 9. 质量保障体系、五层测试金字塔与 CI/CD 发布架构

### 9.1 五层自动化测试金字塔

1. **第一层：高覆盖率单元与契约测试（`npm test` + `cargo test --lib`）**
   - Rust 单元全覆盖：15 种格式解析、5 级编码探测、ECMA-376 数字格式渲染、`BoundedZipReader` 炸弹拦截、YAML/XML/JSON 恶意载荷阻断、财务数值与公历日期解析器、15 位裸数字判据、三通道覆写 `COALESCE` 查询、受控编辑三态状态机、AST 27 函数全部正常/空值/错误传播用例、11 类体检与小标题行豁免、多值透视 `GROUPING SETS` 与确定性下钻、Recipe 静态列名推演、基准/对比与 4 类 JOIN、6 格式流式写出器、`SandboxedReportWorld` 无读盘验证及 `security.rs` 符号链接逃逸拦截；
   - 前端单元测试覆盖：`chartOptionBuilder`（6 图型、双轴、8 色板、3px 光晕、缺失值 `null`）、`markdownSanitizer` XSS 剥离、快捷键焦点仲裁逻辑与跨端 TypeScript 类型契约校验。
2. **第二层：桌面 Excel COM 真值对拍与保真红线变异测试**
   - 在本机 Windows 验证环境通过 `pwsh 7.6+` 脚本调用真实桌面 Microsoft Excel `2021 / Microsoft 365`（禁用自动重算）导出复杂财务工作簿与 `sample-data/import-corpus/` 下 23 份难点语料的 `Value2`、`Range.Text`、公式列表、去重结果、透视表结果及 `ShowDetail` 明细表为受控 JSON 真值快照入库（使未预装 Office 的 GitHub Actions 云端托管 Runner 亦可每次提交全量执行逐格零偏差断言，浮点聚合误差 `< 10^-9`）；
   - 运行变异测试守卫 `scripts/check-raw-value-guard.py`：在受控测试分支分别注入「四舍五入末位浮点」「剥离前导零」「用 display 覆盖 raw」「1900 闰年日期偏移 1 天」四类典型缺陷，验证测试套件 100% 标红捕获。
3. **第三层：百万行 SLA 性能基准与 12 类安全红队套件**
   - 自动化压测运行器合成 `100,000` 行与 `1,000,000` 行 × `15` 列标准数据集，逐条计时断言 `PERF-01 ~ PERF-15`（含后台运行 `PERF-11` 双表对比并发下的 `PERF-05` 滚屏帧率）全部满足 P95 上限且前端 JS Heap `< 250 MB`；
   - 安全红队测试集自动投喂：10 MB 压缩至 2 GB 的 `.xlsx` ZIP 炸弹（返回 `MALICIOUS_CONTENT`）、1,500 列动态键 JSON（返回 `INVALID_INPUT`）、600 层嵌套 JSON（返回 `MALICIOUS_CONTENT`）、YAML 十亿笑声锚点、XML `SYSTEM "file:///..."` XXE 与内部实体炸弹、加密 `.xlsx`/`.xls`（返回 `ENCRYPTED_FILE`）、列名 `a"; DROP TABLE datasets;--`、`__proto__` 列名、导出目录内指向系统目录的目录级与悬空文件级符号链接（返回 `PERMISSION_DENIED`）、含 `<script>` 与 `#read("/etc/passwd")` 的报告结论块，断言 100% 在 `≤ 5 s` 内安全阻断且工作区零污染。
4. **第四层：真实桌面二进制 WebView2 CDP 端到端测试（`tools/verify-*-e2e.cjs`）**
   - 先编译真实桌面产物 `npx tauri build --no-bundle`，再由测试运行器（`tools/lib/desktop-app.cjs`）分配隔离的临时 `$APPDATA` 与 WebView2 用户数据目录启动 `tablesmith.exe`，完整跑通导入、搜索、框选复制、体检转清洗、受控编辑撤销还原、AST 公式、多值透视双击下钻、跨表对比关联、多表导出与矢量 PDF 落盘（并用 `pdfplumber 0.11.5` / `pypdf 5.3.0` 自动解析生成的 PDF 校验页数、可提取中文文本与跨页重复表头），结束后强制回收进程并核查系统零残留进程。
5. **第五层：工业级 5 大 P0 场景像素级视觉回归门禁（`tablesmith-verify`，对应 `tools/verify-ui.cjs`）**
   - 自动驱动真实桌面应用在固定 `1440 × 900` 视口下截取并逐项校验 DOM 计算样式对比度（无白块、文字对比度 `≥ 4.5:1`、窄容器零折行）及 5 张基准截图：
     1. `01_datasource_grid_dark.png`：深色模式数据源虚拟表格、清晰格网线、公式/编辑角标与底部状态栏；
     2. `02_chart_view_dark.png`：深色模式双轴组合图、8 套色板对比度与 3px 高反差光晕数值标签；
     3. `03_pivot_view_dark.png`：深色模式四象限多值透视面板、步骤链横条与加粗总计行；
     4. `04_report_view_dark.png`：深色模式报告编排台 + 右侧高还原度 A4 纸面多模块分页预览；
     5. `05_chart_view_light.png`：浅色模式灰底白面微边框层次与侧边栏 `[ ☀️ | 🌙 | 💻 ]` 紧凑分段器零折行验证。

### 9.2 CI/CD 自动化流水线与跨平台发布规约

1. **持续集成门禁（`.github/workflows/ci.yml`）**：每次 Push 或 Pull Request 自动并行执行：
   - **版本与格式一致性门禁**：校验 `tablesmith/package.json`、`tablesmith/src-tauri/Cargo.toml` 与 `tablesmith/src-tauri/tauri.conf.json` 三处版本号完全一致（如 `1.0.0`），校验全仓源码符合 UTF-8 无 BOM 与 LF 换行规范；
   - **安全与许可证门禁**：运行 `gitleaks dir . --redact=100` 密钥零泄露检查，运行 `cargo deny check licenses bans` 与前端禁用包检查脚本校验开源合规；
   - **前端与 Rust 质量门禁**：执行 `npm ci`、`npx tsc --noEmit`、`npm test`、`npm run build`，以及 `cargo clippy --all-targets -- -D warnings` 与 `cargo test --lib`。
2. **多平台矩阵打包发布流水线（`.github/workflows/release.yml`）**：
   - 推送语义化标签 `v*`（如 `v1.0.0`）或手动触发 `workflow_dispatch` 时启动双平台矩阵构建：
     - `windows-latest`（Node `22.14.0` + Rust `1.92.0+` + MSVC）：产出 `Tablesmith_1.0.0_x64-setup.exe`（NSIS）、`Tablesmith_1.0.0_x64_zh-CN.msi` 与绿色免安装便携包 `Tablesmith_1.0.0_x64-portable.zip`；
     - `macos-latest`（Node `22.14.0` + Rust `1.92.0+` `aarch64-apple-darwin` & `x86_64-apple-darwin`）：构建 Ad-hoc 签名通用架构镜像 `Tablesmith_1.0.0_universal.dmg`；
   - 自动计算全部安装包产物的 `SHA256SUMS.txt` 连同开源字体 `SIL OFL-1.1` 声明及 macOS 首次启动 Gatekeeper 放行指引一并发布至 GitHub Release。
3. **问题修复与语义化补丁前滚策略**：发现线上缺陷一律在主干补齐复现单测后前滚发布语义化补丁版本（如 `v1.0.1`），绝不覆写已发布标签产物。
