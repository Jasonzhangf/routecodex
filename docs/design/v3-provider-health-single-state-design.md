# V3 Provider Request-Local Failover Design (Health Subsystem Removed)

状态：removed（2026-12-30，整块删除 provider health 子系统）
相关合同：[透明代理合同](../agent-routing/15-transparent-proxy-contract.md)、`.appsdk/requirements.json` 的 `routecodex-provider-health-subsystem-removed`

## 1. 结论

跨请求 provider health 子系统已整块删除，不再存在第二套状态或配置：

- 没有 health state store、四态状态机（Healthy/Cooling/Probing/Blocked）、故障处置表、冷却、恢复 trial、探测、持久化、probe ladder、score/EWMA 或 correlation signature。
- 没有 `provider.health.enabled`、旧 `health_policy`、`provider_error_action_policy` 或其他健康调参字段；旧字段一律 fail-fast 拒绝，不保留兼容层。
- 没有 admin cooldown/probe 操作入口；诊断 probe 只保留显式 ad-hoc 上游诊断，结果内联返回、不写入任何 provider 状态。
- 没有 account-rotation 健康同步；active-key/account rotation 队列状态独立于请求内失败排除。

## 2. 当前唯一的失败与切换语义

- 单次请求内，一个业务尝试失败会排除该 Provider ID 的全部 key、model 与 interface，只在当前请求内生效；只要声明路径内还有未尝试的合规候选，立即选择下一候选。
- 最后一个或唯一合规候选失败时保留真实 typed Error（含实际上游状态、body 和原因）作为内部证据，并按 `routecodex-client-provider-error-decoupling` 终止客户端传输：不返回 Provider 错误、代理错误或伪造成功。
- 当前请求内的失败不改变任何其他请求、listener 或后续请求的候选资格；Provider 的 `enabled` 配置、路由/优先级声明是唯一的 provider 域静态资格来源。
- 重复失败模式通过显式配置变更（禁用、调整路由或优先级）与真实业务开关解决，不再由跨请求健康记忆自动限制。

## 3. 历史

本文原描述的单状态/单表实现（PR #986/#989）已在 2026-12-30 删除；`v3.provider.health_state`、`v3.provider.key_health_state`、`v3.provider.cooldown_probe_state`、`v3.provider.global_cooldown_persistence`、`v3.provider.health_persistence_queue` 等资源不再存在。旧的 scoring/cooldown 与 failure-policy 设计文档仅作历史记录。
