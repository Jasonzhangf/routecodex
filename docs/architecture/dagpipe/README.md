# V3 DAGPipe 接入入口

业务目标与首轮差异审计见 [v3-proxy-pipeline-target.md](v3-proxy-pipeline-target.md)。该图描述应有的代理语义，不以现有 Rust 接线反推目标。现有资源、owner、调用边和验证仍分别以 `../v3-resource-operation-map.yml`、`../v3-function-map.yml`、`../v3-mainline-call-map.yml`、`../v3-verification-map.yml` 为真源；锁定骨架遵守 `../wiki/v3-mainline-skeleton-sop.md`。

## 逐模块登记

`modules.json` 只记录 DAGPipe 静态图登记状态，不复制节点或 owner 真相。请求、响应、错误是三个独立业务对象源，各自必须有单一输入 ARC 和单一输出 ARC。`provider_interface` 是配置到 target 候选接线的辅助对象流，单独登记在 `graphs/`，不替代三个业务对象源。治理命令递归扫描本目录下所有 `.graph.json`。生命周期由 Runtime/Server 持有，重试启动新尝试，不在静态图中回边。三个 `v3.operation_runner.*.graph.json` 和 provider interface 图已登记。

当前运行接线：
- **Request**：HTTP、Responses WebSocket 和 Runtime 生成的 refill 共用 Capture 算子。新请求的 Direct 和 Relay 通过入口子图执行 Normalize 和 Resolve。Responses Direct 接收 Server 预规划时消费已归一化的请求和已规划目标，并在派发前重验候选。Relay 首轮以准备子图执行 Plan 和 Chat Process 治理。四协议 Direct 与 Relay 每次构造 Provider 请求均使用同一图的出站子图执行 Project、Compat、Wire、Transport。Direct codec 提供固定阶段的 hook，由共享骨架执行。Runtime 持有请求生命周期、候选准备、重选和网络发送。完整九节点的单次执行仍是测试入口。
- **Response**：四协议 Relay JSON 走完整响应图，已归一化的 Anthropic 响应从治理节点进入同一图的后段。Relay 四协议 SSE 和 Direct 原生 JSON、SSE 在完整尝试通过治理后复用 Frame 算子。Direct Chat 按声明读取上游 SSE 时，JSON 客户端的完整响应也在同一 Frame 算子收口。SSE 保留独立的缓冲预算和协议终态。Direct 缓冲 JSON 的 Provider 兼容、Responses 完整响应治理与回射使用对应节点。兼容的原生工具内容经过正常协议投影，正式运行验收仍单独跟踪。
- **Error**：生产错误来源通过已编译的 Err01 切片进入。决策执行同一张图的 Err02–Err05 切片，阶段间传递类型化状态。可恢复结果在 Err05 交还 Runtime 发起下一次尝试。通过终态判定后执行 Err06 切片。HTTP witness 继续由 Runtime 持有，Server 按现有协议合同处理合格的终态。健康分类和 Direct 耗尽重新判定复用对应的单节点切片。

每次只推进一个模块，按以下顺序留下证据：

1. 从目标业务图和真实入口核对该模块的对象源、成功/失败出口、节点责任、ARC、Direct/Relay 分支与透明代理边界；缺口先修图，独立审查通过后再变更锁定骨架或产品代码。
2. 建立该模块项目图 JSON，填入 Operator 名称/版本、ARC schema、依赖边和唯一出口；把 `modules.json` 的该模块改为 `graph` 并填图路径。运行 `npm run verify:v3-dagpipe-governance`，再用 `dagpipe graph inspect <graph.json>` 审阅拓扑。CLI 仅证明静态图格式、SESE 与声明绑定。
3. 在该模块原 owner 下实现并注册 Operator，借 SDK `compile()` 验证合同、ARC 权限及 effect；再核对真实入口和旧样本的成功、错误、取消或流终结证据。只有这些证据齐备，才能报告 SDK 编译或 runtime 接入。状态登记为 `graph` 也不表示后两项完成。

`pending` 模块不会被静态图校验冒充为 PASS；命令会逐项打印 PENDING。图文件出现后必须在 `modules.json` 登记，否则治理命令失败。模块先后由请求、响应、错误的依赖及真实证据决定，不对所有模块一次性改造。额外校验不能拒绝原本可兼容传递的请求或拦截可兼容响应。candidate 13/20 的 scoped acceptance 和证据见 `../../design/v3-unified-operation-runner-design.md` 和 `npm run verify:v3-operation-runner-dagpipe`。

执行 V3 DAGPipe 治理 CI 的环境须安装 `dagpipe` CLI；缺少 CLI 时治理命令显式失败。CLI 安装本身不代表图通过，更不代表 SDK 或 runtime 接线。
