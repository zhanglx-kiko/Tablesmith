# 表匠 Tablesmith (disktopApp) AGENTS.md

继承全局约束规范，本文件定义表匠（Tablesmith）纯本地桌面数据转换、分析与矢量报告工作台（`disktopApp`）的项目级工程规则与架构边界。

外部规范仅引用有具体可核对条款的官方文档：
- [Tauri 2 Security & Capabilities](https://v2.tauri.app/security/)
- [React Rules of React](https://react.dev/reference/rules)
- [TypeScript Strict Mode Compiler Options](https://www.typescriptlang.org/tsconfig/#strict)
- [AG Grid Infinite Row Model & Theming API](https://www.ag-grid.com/react-data-grid/theming/)
- [Apache ECharts Instance Lifecycle API](https://echarts.apache.org/en/api.html#echartsInstance.dispose)
- [Apple Human Interface Guidelines — Designing for macOS](https://developer.apple.com/design/human-interface-guidelines/designing-for-macos)
- [WCAG 2.1 Level AA Contrast & Focus Visible](https://www.w3.org/TR/WCAG21/)

适用范围：本仓库全部源码、Tauri 2 桌面端（Rust）、React 19 前端、样式与图表、数据处理与导出服务、自动化验收脚本（`tools/`）、GitHub Actions CI/CD 流水线及产品规格文档。精确组件版本清单以 [`SDD.md §1.4`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md) 为唯一权威基线。

---

## 0. 项目技能库与工作流调度规则（Project Skills Router）

本项目已将面向**编码、设计、审美、文档与工程交付**的高频核心技能沉淀在项目级目录 [`.agents/skills/`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/) 下。执行特定任务时，根据场景主动读取并遵循对应技能规范：

### 0.1 编码、重构与架构演进（Coding & Architecture）
1. **精准局部改动（Surgical Change）**：当用户要求“只修这一个问题”、“不要动其他逻辑”、“按现有风格改”时，遵循 [`surgical-change-guard`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/surgical-change-guard/SKILL.md) 约束，不扩散修改范围，不顺手大重构。
2. **疑难根因排查（Root Cause Debugger）**：遇到 IPC 调用失败、异步竞态、前端白屏、构建报错但原因未知时，遵循 [`root-cause-debugger`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/root-cause-debugger/SKILL.md)，建立“现象收集 → 反馈环复现 → 假设树排除 → 根因证明 → 最小修复”证据链，拒绝靠猜测乱改。
3. **前后端与契约同步（UI / Backend Contract Sync）**：当涉及 Rust IPC 命令修改、数据模型字段增删、TypeScript 类型调整或页面表单变更时，遵循 [`ui-backend-contract-sync`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/ui-backend-contract-sync/SKILL.md)，严格一链到底同步更新前端、Rust 后端、类型定义、文档与测试，并扫描清理旧字段残留。
4. **架构深度演进与重构（Architecture Refactor Strategist）**：涉及复杂模块边界重构、状态机重写、跨端性能瓶颈排查时，遵循 [`architecture-refactor-strategist`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/architecture-refactor-strategist/SKILL.md)，做深模块设计，提供方案对比与演进路径，杜绝大爆炸重写。
5. **安全改动与测试矩阵（Safe Change Validation）**：代码改动后交付前，遵循 [`safe-change-validation`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/safe-change-validation/SKILL.md)，针对受影响链路制定测试矩阵，执行构建、类型检查与端到端验证。
6. **纵切片测试驱动开发（TDD Tracer Bullet）**：对于核心计算引擎、数据解析算法或复杂格式互转，遵循 [`tdd-tracer-bullet`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/tdd-tracer-bullet/SKILL.md)，以红-绿-重构的端到端探路方式快速实现并固化质量。

### 0.2 设计、审美与原型探索（Design & Aesthetics）
7. **一次性交互原型验证（Prototype Spike）**：当界面交互、复杂图表表现或状态机设计尚不明确时，遵循 [`prototype-spike`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/prototype-spike/SKILL.md)，通过可丢弃的隔离原型快速验证可行性，吸收结论后再转入正式实现。
8. **PDF 报表排版与视觉质量（PDF Skill）**：处理表匠模块 5（A4 图文混排报告导出、打印预览、表格与图表嵌入）时，遵循 [`pdf`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/pdf/SKILL.md)，注重版式层次、对齐边距、避免文字截断和图表失真。
9. **成熟设计系统与标杆借鉴**：结合已安装的 **Mobbin** 与 **Figma** 进行审美与交互对标。

### 0.3 需求分析、文档与架构决策（Requirements & Documentation）
10. **需求追问与规格澄清（Requirement Grill With Docs）**：当遇到模糊、重领域或业务规则未决的需求时，遵循 [`requirement-grill-with-docs`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/requirement-grill-with-docs/SKILL.md)，通过“查现状 + 追问 + 推荐方案”将模糊需求收敛为可执行基线并沉淀至文档。
11. **PRD 与软件设计说明书编写（PRD / Spec Writer）**：将讨论共识与代码现状整理为规范的产品规格或架构设计文档时，遵循 [`prd-spec-writer`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/prd-spec-writer/SKILL.md)。
12. **第三方视角文档读者冷读检验（Document Reader Validation）**：在交付正式 PRD、架构方案、ADR 或阶段交接文档前，遵循 [`document-reader-validation`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/document-reader-validation/SKILL.md)，模拟完全不带历史聊天背景的“第三方独立读者”进行冷读检验，排查作者因熟悉背景而遗漏的隐含前提、步骤断层与歧义。
13. **代码审计与文档防漂移（Code Audit & Doc Drift）**：进行阶段 Review 或更新核心功能时，遵循 [`code-audit-doc-drift`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/code-audit-doc-drift/SKILL.md)，检查实现与 [`README.md`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/README.md)、[`SRS.md`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SRS.md) 及 [`SDD.md`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md) 是否保持严格一致。
14. **领域词表与架构决策记录（Domain Glossary & ADR Maintainer）**：维护业务专有名词（如工作表、数据透视表维度/度量、数据切片）并对重大不可逆技术决策编写 ADR，遵循 [`domain-glossary-adr-maintainer`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/domain-glossary-adr-maintainer/SKILL.md)。
15. **大需求纵切片规划（Vertical Slice Planner）**：面对复杂大型功能时，遵循 [`vertical-slice-planner`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/vertical-slice-planner/SKILL.md)，按端到端可独立验证的业务路径拆解为分步切片。
16. **UI 文案与说明去水化（Stop Slop）**：编写界面文案、提示信息或文档时，遵循 [`stop-slop`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/stop-slop/SKILL.md)，剔除机器味套话、虚假主语和空洞标语，保持自然真实的专业工程口吻。
17. **跨轮交接与状态沉淀（Codex Handoff）**：长任务阶段收口或需要跨会话交接时，遵循 [`codex-handoff`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/codex-handoff/SKILL.md)，沉淀事实清单、修改文件、验证命令与下一步建议，严禁泄露私有思考。

### 0.4 安全防护、发布与代码借鉴（Security, Release & References）
18. **密钥与敏感配置守卫（Security & Secret Guard）**：涉及读取配置、导出日志、生成文档或脚本时，遵循 [`security-secret-config-guard`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/security-secret-config-guard/SKILL.md)，严禁打印完整密钥，只展示脱敏摘要。
19. **发布就绪与回滚（Release Readiness）**：涉及 GitHub Actions 打包流水线、版本升级或多平台构建发布时，遵循 [`release-readiness-rollback`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/release-readiness-rollback/SKILL.md)，提前评估跨平台发布与回滚/前滚边界。
20. **参考实现挖掘（Repo Reference Mining）**：开发新特性前，遵循 [`repo-reference-mining`](file:///d:/code/zhanglx-index/disktopApp/.agents/skills/repo-reference-mining/SKILL.md)，先对照项目内已有成熟代码或指定参考项目，避免重复造轮子或违背既有架构。

---

## 1. 默认原则与体验三角兼顾

1. **最新现状原则**：文档只保留最新现状与真实实现，历史演进由 Git 追溯；严禁新增按日期命名的临时过程记录，不保留“曾经通过”、“旧口径作废”之类的历史冗余叙述。
2. **改动必验证**：修改代码后必须在对应目录下运行受影响链路的门禁验证——前端（`tablesmith/`）执行 `npx tsc --noEmit`、`npm test`、`npm run build`（依赖变更另加 `node scripts/check-npm-licenses.mjs`）；Rust 后端（`tablesmith/src-tauri/`）执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --lib`、`cargo deny check`（本地完整检查含 `advisories`；PR CI 运行 `cargo deny check licenses bans sources`，`advisories` 由 `security-audit.yml` 独立定时/发版前审计）；涉及 UI 布局、主题、表格或图表的改动还须在 Windows 环境下编译 `npx tauri build --no-bundle` 后运行 `npm run verify:ui`（及对应的 `npm run verify:e2e`），并在最终回复中明确列出执行命令和输出结果。任何重负载验证必须先通过 [§16 本机资源与磁盘安全](#16-本机资源与磁盘安全防止写崩磁盘或系统) 的预检（`npm run preflight` / `pwsh -NoProfile -File tools/dev-preflight.ps1`）并分步串行执行。
3. **高风险改动前滚修复**：对于核心数据转换引擎、Tauri IPC 接口、文件读写权限（Capabilities）、工作区迁移机制、CI/CD 自动化打包流水线等改动，必须确保方案闭环，测试阶段实行前滚修复，不回退未经验证的旧版本。
4. **文档与代码一致**：当代码实现变更时，必须同步更新 [`README.md`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/README.md)、[`SRS.md`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SRS.md) 和 [`SDD.md`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md)，确保需求基线、架构说明、文件结构与接口契约保持严格一致。
5. **体验三角兼顾原则与 AI 友好度准则（User, Dev & AI-First Experience）**：
   - **用户体验（User Experience）**：操作直观、无假死卡顿、错误提示清晰且附带指引、交互符合系统原生习惯；
   - **开发体验（Developer Experience）**：代码可维护、分层明确、类型严密、无无谓的过度抽象与过度封装；
   - **AI Agent 友好度（AI Agent Experience）**：
     - **不以改动行数最少为目标**：优先选择能完整解决问题、改善使用体验且易于维护的方案，不以追求 diff 行数最少为唯一目标。必要时可以调整相关结构、抽取公共能力或补充内容，但不做无关重构；
     - **最小改动的辩证法**：最小改动只有在不牺牲正确性、可用性、清晰度、完整链路和后续维护时才是优先选择；必要取舍须说明具体收益、代价、影响和验证依据，供用户评估，不擅自省略需求。架构升级、整体替换和完整落地均须完成授权范围内的全部闭环链路；
     - **项目结构清晰易发现**：项目结构、文件命名、数据模型契约、文档说明和构建命令保持稳定、直观、易发现、可操作；
     - **零残留防干扰（拒绝假兼容）**：彻底清理被合理替换的旧实现、死代码、废弃字段与兼容分支，严禁在工程中留下双轨逻辑，避免对后续 AI 的代码理解与上下文推理造成严重误导；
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
8. **版本锁定与依赖升级规则**：工具链与依赖严格遵循 [`SDD.md §1.4`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md) 与 `§1.6` 依赖生命周期管理——`rust-toolchain.toml`、`tablesmith/.nvmrc`、`Cargo.lock`、`package-lock.json` 全部纳入版本控制，`package.json` 一律使用不带 `^` / `~` 的精确版本号；升级任何依赖前先按 §16 执行 `cargo clean` 与预检，升级后跑通全量门禁并同步更新 `SDD.md §1.4`。

---

## 2. 无必要不兼容原则

在功能演进或重构过程中，**在无必要条件下，严禁引入兼容判断、兼容字段、兼容分支、兼容方法、兼容入口**。

如果有新的字段、方法、组件或方案来替代旧实现：
1. **彻底替换**：旧实现应直接删除并清理干净，坚决不搞“先留着兼容一段时间”。
2. **五点契约同步**：前端类型（`tablesmith/src/types/*.ts`）、前端 IPC 客户端（`tablesmith/src/ipc/client.ts`）、Rust 类型（`tablesmith/src-tauri/src/types.rs`）、IPC 命令实现与注册（`tablesmith/src-tauri/src/commands/*.rs` 及 `lib.rs`）与规格文档（[`SDD.md §2.5 / §3.2`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md)）必须在同一提交内同步更新完成。
3. **禁止单侧迁就**：不允许只改动前端或只改动 Rust 后端，另一侧靠兼容代码勉强兜底。
4. **杜绝双轨逻辑**：不允许新增双入口、双字段、双转换逻辑并存。
5. **例外审批**：如果确实因跨端协议或外部格式标准必须兼容，必须明确在代码注释或文档中写出：为什么必须兼容、兼容范围、以及清理淘汰计划。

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

## 5. TypeScript 严格静态类型与 Rust 编码守则

### 5.1 TypeScript 严格静态类型（零 `any`）
1. **绝对禁止使用 `any`**：严禁在任何代码中使用 `any`；外部未知输入统一声明为 `unknown`，消费前必须通过显式类型守卫（`typeof`、`Array.isArray`、自定义 Type Guard）收窄为具名类型。
2. **类型断言规范**：避免滥用 `as Type`；确因推导限制需双重断言时，只能通过 `unknown` 过渡（`val as unknown as TargetType`），严禁 `as any`。
3. **参数化字典与公共签名**：字典键值对显式使用 `Record<string, T>`；暴露给跨模块调用的公共 Service、IPC 客户端、Hook 与工具函数必须显式标注返回值类型，保持 `strict`、`noUncheckedIndexedAccess`、`noUnusedLocals` 零告警。

### 5.2 Rust 编码规范要点（详见 [`SDD.md §1.5`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md)）
1. **`unsafe` 模块封禁**：`Cargo.toml` 全局声明 `[lints.rust] unsafe_code = "deny"` 与 `[lints.clippy] undocumented_unsafe_blocks = "deny"`；全仓仅允许 `src-tauri/src/engine/pool.rs` 为 DuckDB `VScalar` 向量切片访问开启受控豁免，且每一处 `unsafe` 块必须附带完整证明类型、长度与非空前置条件的 `// SAFETY:` 注释。
2. **零生产 `unwrap`**：生产业务与 IPC 命令路径禁止 `.unwrap()` / 无依据 `.expect()`（`unwrap_used = "warn"`），统一以 `Result<T, AppError>` 传播错误。
3. **格式与 Clippy 硬门禁**：遵循 Rust Edition `2024`，每次修改必须通过 `cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings`。

---

## 6. React 19 纯渲染与分层状态管理约束

1. **纯粹渲染（Pure Rendering）**：组件 Render 主体必须是纯函数，严禁在渲染期修改 Props/State/全局变量、直接操作 DOM 或直接发起 Tauri IPC 调用。
2. **分层状态管理（Stratified State Management）**：
   - **全局轻量元数据与偏好**：已打开数据源与工作表元数据（`DatasetMeta` / `SheetMeta`，严禁包含单元格行数据）、当前激活索引、外观主题、表格缩放、值模式与 Toast，归属 **Zustand 全局 Store**（`src/store/useDataStore.ts`）；
   - **局部 UI 交互状态**：弹窗/抽屉开关、搜索词、选区矩形坐标、表达式与透视表单草稿，一律下沉至对应组件自身的 `useState` / `useReducer`；
   - **路由视图状态**：五大顶层视图路径归属 `react-router-dom`（`MemoryRouter`）；
   - **派生状态即时推导**：凡可由现有 State 计算得出的派生值（如 `effectiveDark`、当前激活表对象），必须在 Render 中通过纯函数即时推导，严禁新建镜像 State 用 `useEffect` 同步。
3. **严格的副作用边界与清理**：`useEffect` 仅用于与外部系统同步（如 ECharts 挂载与 `ResizeObserver`、原生窗口事件监听、DOM 焦点控制），且必须在 cleanup 函数中 100% 释放订阅与外部实例。
4. **异步卸载取消**：组件卸载或快速切换工作表/视图时，必须通过 `useCancelableTask` / `cancel_task` 或取消标志中止在途计算与后续状态更新。

---

## 7. Tauri 2 安全基线、IPC 契约与 DuckDB SQL 准则

1. **信任边界与读取侧授权路径登记（`AuthorizedReadRegistry`）**：
   - **WebView 前端视为非受信环境（Untrusted）**，**Rust 后端视为受信任核心（Trusted）**；
   - `src-tauri/capabilities/default.json` 仅保留 `core:default`，严禁开放任何前端文件系统插件、前端对话框直接调用权限或 `shell` 命令执行权限；
   - **新增或修改任何按路径读取用户文件的 Rust IPC 命令时，必须先调用 `state.authorized_paths.verify_read_allowed(path)`**，确保只读取本次会话中经 Rust 原生打开框（`pick_open_files`）或主窗口原生 `DragDrop` 事件登记的常规真实文件（E2E 测试仅在同时设置 `TABLESMITH_APP_DATA_DIR` 与 `TABLESMITH_E2E_GRANT_DIR` 时对测试授权目录生效，详见 [`SDD.md §7.2`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md)）。
2. **IPC 契约五点同步**：增删改任何 IPC 命令或载荷字段时，必须同步修改 `tablesmith/src/types/*.ts`、`tablesmith/src/ipc/client.ts`、`tablesmith/src-tauri/src/types.rs`、`tablesmith/src-tauri/src/commands/*.rs` 与 `lib.rs` 注册表及 [`SDD.md §2.5 / §3.2`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md)。
3. **DuckDB SQL 安全铁律**：
   - 所有连接初始化强制执行 `SET enable_external_access = false`、`SET autoinstall_known_extensions = false`、`SET autoload_known_extensions = false`；
   - 动态物理表名必须通过 `validate_physical_table_name` 白名单校验（固定前缀 `s_`/`m_`/`e_`/`st_`/`stm_`/`tv_`/`tvm_` + 32 位小写十六进制 ID），物理列名固定为 `c_<i>`/`n_<i>`/`d_<i>`，绝不将用户文件名、表名或列名拼入 SQL 标识符；
   - 所有用户输入的筛选词、搜索词、替换串与单元格编辑值 100% 使用参数化绑定（`params_from_iter`），零字符串拼接。
4. **只做桌面端（Desktop Only）**：产品仅交付 Tauri 桌面应用，不维护浏览器版本；前端直接调用强类型 Tauri IPC，严禁编写 `window.__TAURI_INTERNALS__` 环境嗅探、浏览器下载、`<input type="file">` 或 HTML 文件拖放降级分支。

---

## 8. V1 列式计算架构、AG Grid 与 ECharts 内存治理规范

1. **单一计算真值源与三通道分页契约（详见 [`SDD.md §2.1 & §5.3`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md)）**：
   - **Rust + DuckDB 是唯一解析、存储与计算真值源**：15 种文件格式与剪贴板统一在 Rust 层保真解析并写入本地 DuckDB 三通道物理表（`s_` 原始值与伴生索引、`m_` 稀疏显示格式与公式、`e_` 受控编辑三态覆写）；
   - **前端严禁持有全表行数据**：前端不维护全表 `columns/rows` 数组或前端解析/聚合副本，仅通过 `query_sheet_page` 按 `200` 行分块拉取 `PageRow`（`rowId: number`、`cells: string[]` 及稀疏 `display`/`formulas`/`edited`），AG Grid 列 `colId` 固定采用 `"c0"`、`"c1"`… 下标键，彻底杜绝列名含 `.` 或 `__proto__` 引发的解析错误与原型链污染。
2. **Apache ECharts 实例治理与防泄漏**：
   - ECharts 实例必须保存在 `useRef<echarts.EChartsType | null>(null)` 中，严禁放入 React `useState` 或全局 Store；
   - 数据、色板或明暗主题更新时调用 `chartInstance.setOption(option, { notMerge: true })` 覆盖更新，避免频繁重建实例；
   - 组件卸载的 `useEffect` cleanup（以及 `svgChartExporter` 离屏导出结束时）必须断开 `ResizeObserver` 并显式调用 `chartInstance.dispose()`。
3. **AG Grid `infinite` 虚拟渲染准则**：
   - 必须提供稳定的唯一行标识：`getRowId={(params) => String(params.data.rowId)}`；
   - `columnDefs`、`defaultColDef`、`theme` 对象与网格事件回调必须使用 `useMemo` 或 `useCallback` 缓存，防止父组件重绘触发网格重建；
   - 严禁在单元格渲染器（Cell Renderer）中内嵌 ECharts 实例。
4. **重计算全量下沉后端**：所有文件解析、百万行筛选排序、清洗脱敏、27 函数 AST 计算列、多值透视下钻、跨表对比关联、6 格式流式写出与 Typst 矢量 PDF 编译均在 Rust 阻塞工作线程执行（通过 `Channel<TaskProgressPayload>` 推送进度并支持 `cancel_task` 毫秒级中断）；隔离 Web Worker 仅用于罕见电子表格容器兜底与 `xls`/`xlsb` 稀疏公式补读，保持界面交互恒定流畅。

---

## 9. 苹果人机交互指南（macOS HIG）与视觉设计原则

### 9.1 核心设计原则与交互基准
1. **统一面优于碎片卡片**：同类条目置于统一规整底板中，用 `1px` 微边框或分隔线划分，严禁堆砌厚重投影卡片或装饰性彩色侧边线。
2. **材质克制（毛玻璃仅作浮层点缀）**：`backdrop-filter` 仅用于顶部悬浮栏、弹窗遮罩与拖放引导层；数据表格、透视表、配置面板与 A4 报告纸面一律采用实色底。
3. **克制留白与语义用色**：页面骨架采用中性 Slate/Zinc 灰阶，主操作色使用克制科技蓝，红/绿/琥珀色严格专用于错误/成功或公式角标/受控编辑角标语义。
4. **交互闭环**：保持空间位置可感知、操作控件就近放置、公式与输入就地实时校验（持续反馈耗时任务阶段与真实行数）、常规操作可即时撤销而仅对毁灭性不可逆操作弹出二次确认框。

### 9.2 明暗主题、AG Grid Theming API、无障碍与快捷键
1. **三态主题与 AG Grid Theming API**：
   - 支持 **浅色（Light）/ 深色（Dark）/ 跟随系统（System）** 三态切换并持久化；
   - AG Grid 统一采用官方 Theming API（`themeQuartz.withPart(isDark ? colorSchemeDark : colorSchemeLight).withParams(...)`）联动明暗 Token，**严禁使用已废弃的 `theme="legacy"` 或 `.ag-theme-alpine*` CSS 类覆盖**；切换主题时侧边栏、表格、筛选浮层、弹窗与 ECharts 图表 100% 无缝同步，零局部刺眼白块。
2. **弹窗与视口自适应**：模态框居中展示，外框高度自适应视口，正文区独立滚动，顶栏标题与底栏操作按钮常驻可见。
3. **无障碍、动效与全站快捷键单一真值源**：
   - 点击热区尺寸、WCAG 2.1 AA 对比度（正文与图表 3px 光晕数值标签）、纯图标按钮中文 `aria-label`、`:focus-visible` 焦点环及过渡动效参数（含 `prefers-reduced-motion` 响应），统一以 [`SRS.md NFR-03`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SRS.md) 为准，本文件不重复维护第二套数值；
   - 全站键盘快捷键清单与焦点仲裁优先级统一以 [`SRS.md §4.4`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SRS.md) 与 [`SDD.md §5.4`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md) 为准（不额外发明未在 `SRS.md §4.4` 定义的快捷键）。

---

## 10. 桌面端自动化验收与视觉回归测试体系

详细验收指标见 [`SRS.md NFR-03 / §8`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SRS.md) 与 [`SDD.md §9.1`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md)：

1. **前置像素级自检原则（Windows WebView2 CDP 桌面会话）**：涉及界面布局、主题配色、AG Grid 样式、排版或 ECharts 渲染改动后，必须先按 §16 预检并在 Windows 桌面环境编译真实产物（`npx tauri build --no-bundle`），再在 `tablesmith/` 下运行 `npm run verify:ui`（调用 [`tools/verify-ui.cjs`](file:///d:/code/zhanglx-index/disktopApp/tools/verify-ui.cjs)，通过 Chromium CDP 连接真实 WebView2 窗口），对五大 P0 场景在**深色与浅色两种模式**下生成的 10 张截图逐张核验：
   1. 数据源虚拟表格视图（`01_datasource_grid_{dark,light}.png`）；
   2. 多格式转换导出视图（`02_convert_view_{dark,light}.png`）；
   3. 双轴组合图表视图（`03_chart_view_{dark,light}.png`，含 3px 高反差光晕数值标签）；
   4. 四象限多值数据透视视图（`04_pivot_view_{dark,light}.png`）；
   5. 模块化报告生成视图（`05_report_view_{dark,light}.png`，含标题/正文字体选择器与 A4 纸面预览）。
2. **暗黑模式与紧凑排版红线**：严禁出现局部白块、亮白边框或窄宽容器（`< 180px`）内的中文单字竖向挤压折行。
3. **项目本地化自动化脚本（零全局路径依赖）**：
   - `puppeteer` 已锁定为 `tablesmith/package.json` 的本地 `devDependencies`，[`tools/lib/desktop-app.cjs`](file:///d:/code/zhanglx-index/disktopApp/tools/lib/desktop-app.cjs) 直接从 `tablesmith/node_modules` 解析，不依赖全局 npm 目录或额外路径环境变量；
   - 在 `tablesmith/` 目录下统一通过标准 npm scripts 执行：
     - `npm run preflight`：运行 [`tools/dev-preflight.ps1`](file:///d:/code/zhanglx-index/disktopApp/tools/dev-preflight.ps1) 资源与磁盘安全预检；
     - `npm run verify:ui`：5 大 P0 场景明暗双模式截图与 DOM 对比度自检；
     - `npm run verify:e2e`：串行执行全部 `tools/verify-*-e2e.cjs` 桌面端到端验收套件；
     - `npm run perf`：本地 Release 下独占运行 `perf_sla_tests`（`#[ignore]`）百万行 SLA 基准套件。

---

## 11. 桌面端分发产物、签名说明与密钥扫描门禁

1. **目标平台与分发产物（详见 [`SRS.md NFR-06`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SRS.md)）**：
   - **Windows 10 (1809+) / 11 `x86_64`**：打包产出 NSIS 安装程序（`*-setup.exe`）、企业级 `.msi` 安装包与免安装便携压缩包（`*-portable.zip`）；不做商业代码签名，随 Release 提供 `SHA256SUMS.txt` 校验方法与 Windows Defender SmartScreen 首次运行放行指引（「更多信息 → 仍要运行」）；
   - **macOS 13.3+（仅支持 Apple Silicon `aarch64-apple-darwin`）**：采用零年费 Ad-hoc 签名构建单架构 `.dmg` 镜像，随附 `SHA256SUMS.txt` 与首次 Gatekeeper 放行指引（按住 `Control`/右键点击「打开」或执行 `xattr -cr /Applications/Tablesmith.app`）。
2. **GitHub Actions 流水线**：
   - `.github/workflows/ci.yml`：每次 Push/PR 在 Ubuntu、Windows x64 与 macOS Apple Silicon 上执行版本/UTF-8+LF 编码、前后端许可证白名单、`gitleaks 8.30.1`、前端类型/单测/构建、Rust `fmt`/`clippy`/`test`/`cargo deny` 及原始值变异测试门禁；
   - `.github/workflows/security-audit.yml`：每周定时及发版前手动运行 `cargo deny check advisories` 与 `npm audit --omit=dev`；
   - `.github/workflows/release.yml`：构建前先重跑完整质量门禁，汇总双端产物、字体 `SIL OFL-1.1` 许可证文件与 `SHA256SUMS.txt`，统一创建为草稿 Release（`--draft`）由人工核验发布。
3. **敏感凭证绝不入库与 Gitleaks 8.30.1 扫描**：
   - 严禁提交真实密钥、Token 或真实个人/企业敏感数据；`sample-data/` 下所有语料 100% 为脱敏合成数据（`sample-data/performance/` 为本地压测临时生成目录，已被 `.gitignore` 忽略，禁止入库）；
   - 密钥扫描固定使用 **Gitleaks `8.30.1`**，从环境变量 `GITLEAKS_BIN` 或系统 `PATH` 解析可执行文件，同时覆盖工作区文件（`dir`）与 Git 历史（`git`），报告必须输出至仓库 ignored 目录（如 `target/`）并强制添加 `--redact=100`：
     ```powershell
     $gitleaks = if ($env:GITLEAKS_BIN) { $env:GITLEAKS_BIN } else { 'gitleaks' }
     & $gitleaks dir . --redact=100 --no-banner --report-format json --report-path 'target/gitleaks-dir-report.json'
     & $gitleaks git . --redact=100 --no-banner --report-format json --report-path 'target/gitleaks-git-report.json'
     ```

---

## 12. 源码与官方文档优先排障准则

1. **拒绝盲目试错**：遇到 Tauri、Rust 编译器、DuckDB、Typst、React、AG Grid、ECharts 或 Tailwind CSS 行为异常时，严禁凭猜测连续试错；必须先查阅本仓库现有实现、[`SDD.md §1.4`](file:///d:/code/zhanglx-index/disktopApp/tablesmith/docs/SDD.md) 锁定版本及该版本的官方一手文档与迁移指南。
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
