---
name: ui-backend-contract-sync
description: 核对跨层契约的生产者、消费者和验证。Use when a shared API, field, permission, route, or generated client changes across boundaries, or when investigating drift between UI and backend.
---

# UI / Backend Contract Sync

## 目标
避免只改前端或只改后端造成字段不一致、页面假数据、接口漂移、权限缺口、旧字段残留和文档误导。

## 适用场景
- 后端 DTO、VO、实体、数据库字段、错误码、权限码、接口路径、请求/响应结构变化。
- 前端页面字段、表单、表格列、筛选项、路由、权限按钮、API client、TypeScript 类型变化。
- OpenAPI、generated client、mock、测试 fixture、文档示例需要同步。
- 用户感觉“前后端没对齐”“安全措施改了前端接口没跟上”。

## 按变更追踪的同步面
- 数据库字段、实体、DTO、VO、Mapper、迁移脚本、索引、默认值。
- Controller/API 路径、HTTP 方法、请求体、响应体、错误码、分页排序、文件上传下载协议。
- OpenAPI/Swagger、generated client、SDK、TypeScript 类型、枚举、常量。
- 前端 API 调用、页面字段、表单校验、列表列、详情页、筛选项、导入导出。
- 权限码、菜单路由、按钮权限、后端鉴权、网关/拦截器策略。
- 文档、示例、测试、mock 数据、fixture、Playwright 脚本。
- 部署配置、环境变量、开关项、Nginx/gateway 代理路径。

## 契约图谱
从实际定义和调用点画出受影响的路径。例如，一个持久化并展示给用户的 API 字段可能经过以下层：
```text
DB/schema → Entity/Mapper → Service → Controller/API → OpenAPI/generated client → frontend api/types → page/component → tests/docs
```
标明实际变更点的新增、修改、删除、重命名或兼容保留。纯展示派生值留在展示层，服务端内部字段按其用途存储和访问。只有跨边界传递的数据才进入共享契约。

## 硬规则
1. 变更共享契约时，同步更新真实生产者、消费者、生成源、对应测试及示例。对计算值和内部字段，确认边界处的数据暴露范围。
2. 删除字段前核对真实调用、已发布客户端和项目承诺；退役后清理过时的调用、文档和 mock，保留仍有意义的拒绝旧输入或历史数据回归测试。
3. 重命名或替换时，查明是否需要支持旧名称，并按下述兼容条件约束其范围。
4. mock 只能用于开发辅助，不能掩盖真实接口缺失。
5. 前端可见性与服务端授权语义应一致。若使用不同权限标识，核对显式映射；后端必须独立执行业务授权并验证拒绝路径。
6. 生成代码必须从源头重新生成或同步修改生成源，不得只手改 generated 文件。

## 旧契约残留扫描
字段删除、接口替换、权限码调整、错误码调整后，必须全仓扫描旧值：
- 旧字段名、旧 DTO/VO 属性、旧枚举值。
- 旧 API path、旧 HTTP 方法、旧 query/body 参数。
- 旧错误码、旧 i18n key、旧权限码、旧菜单 code、旧按钮 code。
- mock、fixture、测试快照、OpenAPI、generated client、README、部署文档、示例 curl。
- 前端路由、代理配置、Nginx/gateway rewrite、环境变量。

建议命令示例：
```bash
rg -n "oldField|old_field|/old/api/path|OLD_PERMISSION|old.error.code" .
```

## 兼容例外
以下实际约束可构成保留兼容的依据：
- 外部公共 API 已有用户使用；
- 生产多版本客户端并存；
- 数据库 expand-contract 迁移窗口；
- 灰度发布必须短期双读/双写。
- 用户明确要求兼容的格式、工具或历史数据，以及项目已承诺支持的调用方。

说明兼容原因、范围和验证方式。临时兼容记录退出条件和清理计划；长期支持的契约按支持期限和变更约定维护。

## 验收方式
按实际受影响的契约选取验证项：
- API 测试或集成测试覆盖请求/响应。
- 前端 typecheck/build 通过。
- 页面真实调用或代理请求验证。
- OpenAPI/generated client 与实现一致。
- 文档字段与实现一致。
- 旧字段/旧接口/旧权限码全仓扫描无残留，或残留均有解释。

## 输出格式
1. **契约变更点**
2. **契约图谱**
3. **同步修改清单**
4. **删除的旧契约**
5. **兼容支持范围、约定期限或临时退出条件**
6. **验证命令**
7. **残留扫描结果**
