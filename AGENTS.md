# 表匠 Tablesmith (disktopApp) AGENTS.md

继承全局约束规范，本文件定义表匠（Tablesmith）纯本地桌面数据转换、分析与矢量报告工作台（`disktopApp`）的项目级工程规则与架构边界。

## 开始前必读

先核对本文件中的通用要求和任务对应的项目技能。**重负载任务必须先按 [§16](#16-本机资源与磁盘安全防止写崩磁盘或系统) 运行 [预检脚本](tools/dev-preflight.ps1)，预检失败立即暂停。** 重负载任务串行执行，进度要求不能覆盖资源门槛。

[工程与验收规则](tablesmith/docs/工程与验收规则.md) 与本文件同等适用。动手前按任务读取下列章节，范围变化时补读。

| 任务 | 必读章节 |
| --- | --- |
| TypeScript、Rust 或 React 改动 | §5 类型与编码，React 另读 §6 状态管理 |
| Tauri、IPC、权限、SQL、文件导入导出 | §7 安全与契约、§8 列式计算与内存 |
| 表格、图表、UI、主题、键盘与无障碍 | §6、§8–10 渲染、设计与实机回归 |
| 自动化、性能、截图或桌面验收 | §10 验收流程及本文件 §13、§16 |
| 分发、签名、CI 或密钥扫描 | §11 发布与扫描门禁 |

外部规范仅引用有具体可核对条款的官方文档：
- [Tauri 2 Security & Capabilities](https://v2.tauri.app/security/)
- [React Rules of React](https://react.dev/reference/rules)
- [TypeScript Strict Mode Compiler Options](https://www.typescriptlang.org/tsconfig/#strict)
- [AG Grid Infinite Row Model & Theming API](https://www.ag-grid.com/react-data-grid/theming/)
- [Apache ECharts Instance Lifecycle API](https://echarts.apache.org/en/api.html#echartsInstance.dispose)
- [Apple Human Interface Guidelines — Designing for macOS](https://developer.apple.com/design/human-interface-guidelines/designing-for-macos)
- [WCAG 2.1 Level AA Contrast & Focus Visible](https://www.w3.org/TR/WCAG21/)

适用范围：本仓库全部源码、Tauri 2 桌面端（Rust）、React 19 前端、样式与图表、数据处理与导出服务、自动化验收脚本（`tools/`）、GitHub Actions CI/CD 流水线及产品规格文档。精确组件版本清单以 [`SDD.md §1.4`](tablesmith/docs/SDD.md) 为唯一权威基线。

---

## 0. 项目技能库与工作流调度规则（Project Skills Router）

本项目已将面向**编码、设计、审美、文档与工程交付**的高频核心技能沉淀在项目级目录 [`.agents/skills/`](.agents/skills/) 下。执行特定任务时，根据场景主动读取并遵循对应技能规范：

### 0.1 编码、重构与架构演进（Coding & Architecture）
1. **精准局部改动（Surgical Change）**：当用户要求“只修这一个问题”、“不要动其他逻辑”、“按现有风格改”时，遵循 [`surgical-change-guard`](.agents/skills/surgical-change-guard/SKILL.md) 约束，不扩散修改范围，不顺手大重构。
2. **疑难根因排查（Root Cause Debugger）**：遇到 IPC 调用失败、异步竞态、前端白屏、构建报错但原因未知时，遵循 [`root-cause-debugger`](.agents/skills/root-cause-debugger/SKILL.md)，建立“现象收集 → 反馈环复现 → 假设树排除 → 根因证明 → 最小修复”证据链，拒绝靠猜测乱改。
3. **前后端与契约同步（UI / Backend Contract Sync）**：当涉及 Rust IPC 命令修改、数据模型字段增删、TypeScript 类型调整或页面表单变更时，遵循 [`ui-backend-contract-sync`](.agents/skills/ui-backend-contract-sync/SKILL.md)，严格一链到底同步更新前端、Rust 后端、类型定义、文档与测试，并扫描清理旧字段残留。
4. **架构深度演进与重构（Architecture Refactor Strategist）**：涉及复杂模块边界重构、状态机重写、跨端性能瓶颈排查时，遵循 [`architecture-refactor-strategist`](.agents/skills/architecture-refactor-strategist/SKILL.md)，做深模块设计，提供方案对比与演进路径，杜绝大爆炸重写。
5. **安全改动与测试矩阵（Safe Change Validation）**：代码改动后交付前，遵循 [`safe-change-validation`](.agents/skills/safe-change-validation/SKILL.md)，针对受影响链路制定测试矩阵，执行构建、类型检查与端到端验证。
6. **纵切片测试驱动开发（TDD Tracer Bullet）**：对于核心计算引擎、数据解析算法或复杂格式互转，遵循 [`tdd-tracer-bullet`](.agents/skills/tdd-tracer-bullet/SKILL.md)，以红-绿-重构的端到端探路方式快速实现并固化质量。

### 0.2 设计、审美与原型探索（Design & Aesthetics）
7. **一次性交互原型验证（Prototype Spike）**：当界面交互、复杂图表表现或状态机设计尚不明确时，遵循 [`prototype-spike`](.agents/skills/prototype-spike/SKILL.md)，通过可丢弃的隔离原型快速验证可行性，吸收结论后再转入正式实现。
8. **PDF 报表排版与视觉质量（PDF Skill）**：处理表匠模块 5（A4 图文混排报告导出、打印预览、表格与图表嵌入）时，遵循 [`pdf`](.agents/skills/pdf/SKILL.md)，注重版式层次、对齐边距、避免文字截断和图表失真。
9. **成熟设计系统与标杆借鉴**：结合已安装的 **Mobbin** 与 **Figma** 进行审美与交互对标。

### 0.3 需求分析、文档与架构决策（Requirements & Documentation）
10. **需求追问与规格澄清（Requirement Grill With Docs）**：当遇到模糊、重领域或业务规则未决的需求时，遵循 [`requirement-grill-with-docs`](.agents/skills/requirement-grill-with-docs/SKILL.md)，通过“查现状 + 追问 + 推荐方案”将模糊需求收敛为可执行基线并沉淀至文档。
11. **PRD 与软件设计说明书编写（PRD / Spec Writer）**：将讨论共识与代码现状整理为规范的产品规格或架构设计文档时，遵循 [`prd-spec-writer`](.agents/skills/prd-spec-writer/SKILL.md)。
12. **第三方视角文档读者冷读检验（Document Reader Validation）**：在交付正式 PRD、架构方案、ADR 或阶段交接文档前，遵循 [`document-reader-validation`](.agents/skills/document-reader-validation/SKILL.md)，模拟完全不带历史聊天背景的“第三方独立读者”进行冷读检验，排查作者因熟悉背景而遗漏的隐含前提、步骤断层与歧义。
13. **代码审计与文档防漂移（Code Audit & Doc Drift）**：进行阶段 Review 或更新核心功能时，遵循 [`code-audit-doc-drift`](.agents/skills/code-audit-doc-drift/SKILL.md)，检查实现与 [`README.md`](tablesmith/README.md)、[`SRS.md`](tablesmith/docs/SRS.md) 及 [`SDD.md`](tablesmith/docs/SDD.md) 是否保持严格一致。
14. **领域词表与架构决策记录（Domain Glossary & ADR Maintainer）**：维护业务专有名词（如工作表、数据透视表维度/度量、数据切片）并对重大不可逆技术决策编写 ADR，遵循 [`domain-glossary-adr-maintainer`](.agents/skills/domain-glossary-adr-maintainer/SKILL.md)。
15. **大需求纵切片规划（Vertical Slice Planner）**：面对复杂大型功能时，遵循 [`vertical-slice-planner`](.agents/skills/vertical-slice-planner/SKILL.md)，按端到端可独立验证的业务路径拆解为分步切片。
16. **UI 文案与说明去水化（Stop Slop）**：编写界面文案、提示信息或文档时，遵循 [`stop-slop`](.agents/skills/stop-slop/SKILL.md)，剔除机器味套话、虚假主语和空洞标语，保持自然真实的专业工程口吻。
17. **跨轮交接与状态沉淀（Codex Handoff）**：长任务阶段收口或需要跨会话交接时，遵循 [`codex-handoff`](.agents/skills/codex-handoff/SKILL.md)，沉淀事实清单、修改文件、验证命令与下一步建议，严禁泄露私有思考。

### 0.4 安全防护、发布与代码借鉴（Security, Release & References）
18. **密钥与敏感配置守卫（Security & Secret Guard）**：涉及读取配置、导出日志、生成文档或脚本时，遵循 [`security-secret-config-guard`](.agents/skills/security-secret-config-guard/SKILL.md)，严禁打印完整密钥，只展示脱敏摘要。
19. **发布就绪与回滚（Release Readiness）**：涉及 GitHub Actions 打包流水线、版本升级或多平台构建发布时，遵循 [`release-readiness-rollback`](.agents/skills/release-readiness-rollback/SKILL.md)，提前评估跨平台发布与回滚/前滚边界。
20. **参考实现挖掘（Repo Reference Mining）**：开发新特性前，遵循 [`repo-reference-mining`](.agents/skills/repo-reference-mining/SKILL.md)，先对照项目内已有成熟代码或指定参考项目，避免重复造轮子或违背既有架构。

---

## 1. 默认原则与体验三角兼顾

1. **最新现状原则**：文档只保留最新现状与真实实现，历史演进由 Git 追溯；严禁新增按日期命名的临时过程记录，不保留“曾经通过”、“旧口径作废”之类的历史冗余叙述。
2. **改动必验证**：修改代码后必须在对应目录下运行受影响链路的门禁验证——前端（`tablesmith/`）执行 `npx tsc --noEmit`、`npm test`、`npm run build`（依赖变更另加 `node scripts/check-npm-licenses.mjs`）；Rust 后端（`tablesmith/src-tauri/`）执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib`、`cargo deny check`（本地完整检查含 `advisories`；PR CI 运行 `cargo deny check licenses bans sources`，`advisories` 由 `security-audit.yml` 独立定时/发版前审计）；涉及 UI 布局、主题、表格或图表的改动还须在 Windows 环境下编译 `npx tauri build --no-bundle` 后运行 `npm run verify:ui`（及对应的 `npm run verify:e2e`），并在最终回复中明确列出执行命令和输出结果。任何重负载验证必须先通过 [§16 本机资源与磁盘安全](#16-本机资源与磁盘安全防止写崩磁盘或系统) 的预检（`npm run preflight` / `pwsh -NoProfile -File tools/dev-preflight.ps1`）并分步串行执行。
3. **高风险改动前滚修复**：对于核心数据转换引擎、Tauri IPC 接口、文件读写权限（Capabilities）、工作区迁移机制、CI/CD 自动化打包流水线等改动，必须确保方案闭环，测试阶段实行前滚修复，不回退未经验证的旧版本。
4. **文档与代码一致**：当代码实现变更时，必须同步更新 [`README.md`](tablesmith/README.md)、[`SRS.md`](tablesmith/docs/SRS.md) 和 [`SDD.md`](tablesmith/docs/SDD.md)，确保需求基线、架构说明、文件结构与接口契约保持严格一致。
5. **体验三角兼顾原则与 AI 友好度准则（User, Dev & AI-First Experience）**：
   - **用户体验（User Experience）**：操作直观、无假死卡顿、错误提示清晰且附带指引、交互符合系统原生习惯；
   - **开发体验（Developer Experience）**：代码可维护、分层明确、类型严密、无无谓的过度抽象与过度封装；
   - **AI Agent 友好度（AI Agent Experience）**：
     - **不以改动行数最少为目标**：优先选择能完整解决问题、改善使用体验且易于维护的方案，不以追求 diff 行数最少为唯一目标。必要时可以调整相关结构、抽取公共能力或补充内容，但不做无关重构；
     - **最小改动的辩证法**：最小改动只有在不牺牲正确性、可用性、清晰度、完整链路和后续维护时才是优先选择；必要取舍须说明具体收益、代价、影响和验证依据，供用户评估，不擅自省略需求。架构升级、整体替换和完整落地均须完成授权范围内的全部闭环链路；
     - **项目结构清晰易发现**：项目结构、文件命名、数据模型契约、文档说明和构建命令保持稳定、直观、易发现、可操作；
     - **零残留防干扰（拒绝假兼容）**：按 §2 清理已退役的实现、死代码和废弃字段。保留有明确支持依据的外部格式和协议，禁止无依据的双轨逻辑；
     - **证据驱动与追根溯源**：每个改动都应该有理有据，能明确追溯到用户需求、失败用例、代码路径、文档漂移或明确风险，拒绝盲目猜测；
     - **复用优先与适度抽象**：有公用方法时不要重复造轮子；多处类似逻辑可判断是否抽取公共通用方法，但坚决不搞为了抽象而抽象。
6. **文案与信息设计服务任务（删除不必要文案与界面信息降噪规范）**：
   - **操作名称直接具体**：操作名称必须具体明确（如“导出 CSV”、“执行去重”、“导出矢量 PDF”），严禁使用模糊的“确定”、“操作”、“处理”代替真实行为。
   - **重新设计优于叠加解释**：优先通过直观命名、清晰的信息层级、合理布局与交互自身表达意图；若界面依赖大段冗长说明才能被用户理解，应主动重新设计该区域，而不是无休止地叠加解释性文字。
   - **按任务严审信息用途（坚决删除不必要文案）**：
     - 删除装饰性宣传标语、空洞口号、重复啰嗦说明，以及无实际辨识价值的次要标签；
     - 字段与元信息是否展示，以“能否帮助用户辨认数据、选择格式或正确操作”为唯一依据，严禁因为组件模板预留了占位而生搬硬套文字。
   - **必需信息不可随意削减**：保留理解业务、正确操作、判断状态和处理错误所必需的信息；字段真实标签、不可逆操作后果（如“清空历史”）、错误原因及异步转换状态均按实际用途严格保留。
   - **简洁不等于只留图标**：保留可访问名称（`aria-label`）与必要的可见文本标签，严禁用模糊的占位符（Placeholder）或隐藏的悬停提示（Tooltip）替代关键字段标签和操作后果；图标按钮必须具备明确可辨识度与状态反馈。
   - **次要信息不一定多余**：紧凑容器或窄屏下优先调整排列与弹性换行；确需折叠的次要信息必须有清晰、可达的展开入口，不得因空间不足就粗暴隐藏。删除重复文案前，必须确认剩余表达在当前布局、深浅色模式与辅助技术下仍准确自足。
7. **Shell 执行环境**：Windows 下运行 PowerShell 命令统一使用 PowerShell 7（`pwsh.exe` 7.6+）；不要使用 Windows PowerShell 5.1 的 `powershell.exe` 执行项目脚本。
8. **版本锁定与依赖升级规则**：工具链与依赖严格遵循 [`SDD.md §1.4`](tablesmith/docs/SDD.md) 与 `§1.6` 依赖生命周期管理——`rust-toolchain.toml`、`tablesmith/.nvmrc`、`Cargo.lock`、`package-lock.json` 全部纳入版本控制，`package.json` 一律使用不带 `^` / `~` 的精确版本号；升级任何依赖前先按 §16 执行 `cargo clean` 与预检，升级后跑通全量门禁并同步更新 `SDD.md §1.4`。

---

## 2. 无必要不兼容原则

在功能演进或重构过程中，**在无必要条件下，严禁引入兼容判断、兼容字段、兼容分支、兼容方法、兼容入口**。

如果有新的字段、方法、组件或方案来替代旧实现：
1. **彻底替换**：确认调用方已迁移且无支持承诺后，随替换清理失效路径。
2. **五点契约同步**：前端类型（`tablesmith/src/types/*.ts`）、前端 IPC 客户端（`tablesmith/src/ipc/client.ts`）、Rust 类型（`tablesmith/src-tauri/src/types.rs`）、IPC 命令实现与注册（`tablesmith/src-tauri/src/commands/*.rs` 及 `lib.rs`）与规格文档（[`SDD.md §2.5 / §3.2`](tablesmith/docs/SDD.md)）必须在同一提交内同步更新完成。
3. **禁止单侧迁就**：不允许只改动前端或只改动 Rust 后端，另一侧靠兼容代码勉强兜底。
4. **杜绝双轨逻辑**：不允许新增双入口、双字段、双转换逻辑并存。
5. **例外审批**：因跨端协议或外部格式标准确需兼容时，必须在代码注释或文档中明确原因、范围与验证样本。临时双轨写明退出条件和清理计划。长期支持的格式或协议按约定维护，退役前复核真实调用。

---

## 3. 安全保护区（严禁随意削弱）

不要擅自删除或降低以下防御机制，除非任务明确要求且给出充分影响分析：
1. **权限与读写信任边界**：`src-tauri/capabilities/default.json` 仅保留 `core:default`（禁止引入任何前端 `@tauri-apps/plugin-*` 或 `shell` 执行能力）；读取用户磁盘文件必须经 `AuthorizedReadRegistry::verify_read_allowed` 校验，导出写入必须经授权目录白名单、`canonicalize` 防符号链接逃逸与防覆盖递增校验。
2. **数据完整性与安全**：原始值绝对保真（`RL-01`）、脱敏同步清除 `display`/`formula`、文件大小与解压膨胀门禁（`BoundedZipReader`、JSON 深度、YAML/XML 节点配额）。
3. **健壮性策略**：单实例守卫（`tauri-plugin-single-instance`）、工作区打开失败四分类与迁移备份回滚（`DbPool::open_classified`）、异步任务取消（`TaskRegistry` + `InterruptHandle` + `AbortController`）。
4. **代码完整性**：严禁随意删除与当前修改无关的现有注释（尤其是 `// SAFETY:` 不变量证明）、技术说明或测试用例。

---

## 4. 编码与换行要求

1. 所有新增/修改文件必须统一使用 **UTF-8 无 BOM** 编码。
2. 除 Windows 专用批处理脚本（`.bat` / `.cmd`）外，所有前端源码（`.ts`, `.tsx`, `.js`, `.cjs`, `.mjs`, `.css`, `.html`）、Rust 源码（`.rs`）、脚本（`.py`, `.ps1`）、配置文件（`.json`, `.toml`, `.yml`, `.yaml`）和 Markdown 文档统一使用 **LF** 换行符。
3. 严禁无意义的整文件换行符格式化抖动（避免产生大面积无业务含义的 git diff）。

---

## 5–11. 开发与验收细则

按开头的任务索引读取[工程与验收规则](tablesmith/docs/工程与验收规则.md)。原章节编号沿用，涉及多层时合并执行相关要求。

## 12. 源码与官方文档优先排障准则

1. **拒绝盲目试错**：遇到 Tauri、Rust 编译器、DuckDB、Typst、React、AG Grid、ECharts 或 Tailwind CSS 行为异常时，严禁凭猜测连续试错；必须先查阅本仓库现有实现、[`SDD.md §1.4`](tablesmith/docs/SDD.md) 锁定版本及该版本的官方一手文档与迁移指南。
2. **单向排障链条**：严格沿“读取授权与流式解析 → DuckDB 三通道存储与向量化查询 → 强类型 IPC 载荷 → 前端虚拟分页 / 图表 / Typst 矢量排版”单向逐步核验，避免多点并发改动扩大故障面。
3. **杜绝掩盖真实错误**：严禁为换取通过而写 `any`、削弱测试断言、新增 `#[ignore]`、盲目扩大超时或用空 `catch` 吞没异常。

---

## 13. 每轮任务结束前资源清理与进程台账

1. **后台服务清理**：每轮任务完成后，必须检查并停止由本轮启动的 Vite 前端开发服务器（默认端口 1420/5173 等）、Tauri 调试运行实例及可能常驻的 Node/Rust 临时构建进程。
2. **进程台账规约**：启动后台开发服务或长耗时脚本时，在 `.codex/tmp/process-ledger.json` 或 `target/codex-process-ledger.json` 记录进程 PID、监听端口及命令行归属；清理时依据精准 PID 关闭，**严禁全局误杀用户的 `node`、`chrome`、`msedgewebview2`、编辑器或系统开发工具进程**。
3. **透明说明**：在最终回复中，明确告知用户本轮改动执行的验证命令、验证结果，以及后台开发服务是否已清理完毕。
4. **资源安全优先**：启动任何重负载任务前后都必须遵守 §16；§16 与其他条款（包括“改动必验证”和任何 `/goal` 任务的进度要求）冲突时，以 §16 为准。

---

## 14. PowerShell 执行规避与复杂脚本处理准则

在 Windows 环境下使用 `pwsh.exe` 执行命令行任务时，必须严格遵守以下规则：

1. `pwsh.exe -NoProfile -Command` 的脚本中如果包含 `$变量`、`$_`、`$env:*`、`@{}` 或管道对象，外层命令必须优先用**单引号**包裹脚本，防止在调用前被外层环境提前插值展开。
2. **多语言与大段复杂脚本处理**：凡脚本内容包含大段多行文本、JSON/YAML 模板、Python 三引号或复杂管道时，**严禁在 `-Command` 中死磕嵌套转义**；优先写入受控临时 `.ps1`、`.js` 脚本（置于 `.codex/tmp/` 或 `target/`）或通过标准输入（stdin）传递，执行验收完毕后立即清理。
3. `Invoke-RestMethod` 遇到 HTTP 4xx/5xx 会抛异常；需要检查失败响应体时使用 `Invoke-WebRequest -SkipHttpErrorCheck`。
4. Windows 沙箱或并发 shell 偶发 `CreateProcessAsUserW failed: 1920` 时，不要反复重试；改用单条明确的命令顺序执行。
5. 后台服务用 `Start-Process -WindowStyle Hidden -PassThru` 启动时，必须记录进程 PID；排查确认后再进行 `Stop-Process`。
6. PowerShell 会把未加引号的逗号参数解析成数组/参数列表；传递包含逗号的 CLI 参数时必须整体加上引号。
7. **严禁把自定义变量命名为 `$pid`**，因为 PowerShell 内置的 `$PID` 是系统的只读环境变量（且大小写不敏感）；处理进程时统一使用 `$procId` 或 `$processIdValue`。

---

## 15. 交付标准与输出事实原则

最终回复与交接材料必须遵守事实驱动准则：
1. **只输出可交接事实**：列出核心文件变更、具体命令及执行输出、验证状态、残余风险与下一步明确建议。
2. **严禁输出私有思维过程**：不输出大段无意义的内心独白、自我辩解或空洞套话。
3. **状态清晰透明**：若某项验证由于环境或外部阻塞未执行，必须如实明确说明阻塞原因与已完成部分，并给出可直接复现运行的验证命令。

---

## 16. 本机资源与磁盘安全（防止写崩磁盘或系统）

本项目的全量 Rust 构建（内嵌 DuckDB C++ 源码、Typst、Tauri）会长时间占满 CPU、内存和磁盘写入，Cargo target 可以快速涨到数十 GB。磁盘接近写满时又持续高强度写入，会导致固态盘响应超时、分区掉线甚至蓝屏。本节每条都是硬性要求，优先于任何进度要求。

### 16.1 重负载任务的范围
`cargo build / check / clippy / test`（含 `--fix`）、`cargo update`、`npx tauri dev / build`、`npm ci / install`、Vitest 全量、`tools/verify-*.cjs` E2E 与截图走查、性能套件（`perf_sla_tests`）、生成大样例数据的脚本。

### 16.2 开始前必须预检
1. 每次启动重负载任务前运行：`pwsh -NoProfile -File tools/dev-preflight.ps1`。退出码非 0 时禁止开始。要先处理失败项，不得调低阈值、跳过预检或改写脚本绕过。
2. 预检的硬性阈值：仓库所在盘、Cargo target 所在盘、系统临时目录所在盘，剩余空间都不低于 max(40 GB, 该盘容量 10%)；Cargo target 不超过 40 GB；可用物理内存不低于 4 GB；没有其他构建或测试进程在运行。
3. 预检不通过时只允许这些处理：
   - 在 `tablesmith/src-tauri` 执行 `cargo clean`，或删除本仓库的 `tablesmith/dist/`、仓库根 `target/` 里本轮生成的产物；
   - 等待或按 PID 停止**本轮自己启动**的任务。

   不得删除用户文件、`sample-data/`、截图证据、其他项目、全局缓存（`~/.cargo/registry`、npm cache、rustup 工具链）。清理后仍不达标时停下，向用户报告剩余空间和占用大户，由用户决定。

### 16.3 串行与并行度
1. 同一时刻只允许一个重负载任务。禁止把多个 cargo / tauri / npm / E2E 命令放到后台并行；前一个后台任务结束并确认进程退出前，不启动下一个。
2. 会话中断、服务重启或系统重启后恢复工作时，先用预检确认没有残留的构建进程，再重新启动任务，避免同一构建重复运行。
3. 本地 cargo 并行度不超过逻辑核数的一半：重负载命令前按预检输出设置 `$env:CARGO_BUILD_JOBS`。Vitest 使用 `--maxWorkers=50%`。
4. `cargo clippy --fix`、`cargo clippy`、`cargo test` 不要堆在同一条长脚本里连续跑完：每一步结束后先确认结果和剩余空间，再进入下一步。
5. 性能套件、E2E、`npx tauri build` 各自独占运行，不与任何构建同时进行；不同时打开多个表匠实例。

### 16.4 磁盘占用控制
1. 升级依赖、切换 Rust 工具链或 edition、大量修改 features 之后，先 `cargo clean` 再构建，避免新旧两套产物叠加。
2. Release 构建（`npx tauri build`）只在需要真实产物时运行（E2E、体积测量、发版验证），不要反复全量重建。
3. `Cargo.toml` 的 dev/test profile 保持精简调试信息（依赖不生成 debuginfo）。临时调试需要完整调试信息时，用完必须恢复。
4. 测试和脚本生成的大文件（百万行 CSV、临时工作区、PDF 样例）写到系统临时目录下的独立子目录，用完删除；禁止在仓库里生成单个超过 100 MB 的文件。
5. 任务结束时在最终报告中列出开始和结束时的磁盘剩余空间，以及 Cargo target 体积。

### 16.5 运行中监控与止损
1. 重负载任务运行期间，每次查看任务状态时同时复查仓库所在盘的剩余空间（间隔不超过 5 分钟）。剩余空间低于 20 GB 或低于该盘容量 5% 时，立即按 PID 停止该任务，再按 16.2 处理。
2. 出现磁盘 I/O 报错、分区不可访问、系统明显卡顿或意外重启迹象时，停止所有重负载任务并向用户报告，不得自行重试。
3. 禁止修改系统级设置：虚拟内存（页面文件）、电源与休眠、磁盘或存储驱动、固件、TRIM / 磁盘优化、`chkdsk`、分区与卷配置。发现这类问题只报告，由用户处理。
4. 本机磁盘型号、健康状况等机器专属信息记录在全局 Windows 工具手册，不写进本文件。
