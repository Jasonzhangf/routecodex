---
name: rcc-v3-architecture
description: "查询 RouteCodex V3 的唯一 owner、模块边界、相邻调用边、资源流与必需验收。"
---

# RouteCodex V3 架构查询

## P0: 禁止脚本批量替换与 Architecture Guard

- P0 禁止脚本批量替换：严禁用 Python / Node / Perl / sed / awk 等临时脚本、shell loop、正则替换命令、编辑器宏或 transformation script 做跨文件或同一文件多位置的语义批量替换。必须逐文件读取并核实上下文，用 apply_patch hunk 修改；formatter 或 canonical generator 只处理声明的机械生成产物，不得做语义改写。
- P0 控制面 / Architecture Guard：控制面与业务数据面物理隔离；typed control resource / MetadataCenter 控制资源绝不能进入 request/response payload；payload 不得重建控制状态。请求侧 cleanup（request-side cleanup）必须 fail-fast，禁止 silent strip；改动严格限制在对应 handler/SSE/outbound 或 transport/handler/outbound owner。
- P0 模块边界前置：先锁定模块定义、owner、allowed/forbidden paths、相邻调用边和 resource relations 资源关系，再核对方案越界与 diff 越界。功能验证 -> live 闭环 -> code review（code review 最后执行）。

## 查询顺序

1. 先读项目合同 [AGENTS.md](../../../AGENTS.md) 与文档导航 [docs/README.md](../../../docs/README.md)。
2. 从[架构入口](../../../docs/architecture/README.md)确认当前 map 与 Wiki：
   - 资源读写：`docs/architecture/v3-resource-operation-map.yml`
   - feature owner 与 allowed/forbidden paths：`docs/architecture/v3-function-map.yml`
   - caller/callee 与请求/响应/错误边：`docs/architecture/v3-mainline-call-map.yml`
   - required tests 与运行证据：`docs/architecture/v3-verification-map.yml`
   - 人工审阅面：`docs/architecture/wiki/v3-mainline-caller-flow.md`
3. 按 feature 查询绑定，不按搜索命中数量推断 owner：

   ```bash
   rcc_task_feature='<feature_id>'
   rg -n "feature_id: ${rcc_task_feature}" \
     docs/architecture/v3-resource-operation-map.yml \
     docs/architecture/v3-function-map.yml \
     docs/architecture/v3-mainline-call-map.yml \
     docs/architecture/v3-verification-map.yml
   ```

4. 同时核对受影响 DAG、相邻调用边和资源关系；绑定缺失或冲突只阻止依赖它的修改，不扩大排查范围。
5. 需要开发、排障或交付动作时转到 [rcc-dev-skills](../rcc-dev-skills/SKILL.md)；需要隔离实证时使用 [verify-routecodex](../verify-routecodex/SKILL.md)。

## 当前事实边界

- V3 是唯一生产实现；V2 已退役；V4 是独立重构域，不代表当前 V3 接线。
- 透明代理、错误链和运行时所有权以 [透明代理合同](../../../docs/agent-routing/15-transparent-proxy-contract.md) 为准。
- Provider 健康只有 `v3.provider.health_state` 单状态/单表 owner（`routecodex-v3-provider-responses/src/health/single_state.rs`）；用户配置只保留 `provider.health.enabled`，旧健康字段、旧 policy DSL 和旧 probe/score/cooldown owner 已移除。需要修改时按 [Provider 健康单状态/单表](../rcc-dev-skills/references/15-provider-health-single-state.md) 核对 owner 与门禁。
- 历史 map、Wiki 或 goal 只有在当前入口显式引用时才能作为任务依据。