# Provider HTTP 400 定位与修复

当公开入口收到 Provider HTTP 400 时，在判定本地请求形状错误、Provider 上游限制或证据不足之前，按本流程保留完整证据。

## 证据采集

按精确 request ID 读取：

- 保留的原始客户端请求与完整末轮/历史
- provider-bound body
- Provider 状态和响应体
- typed Error 与 attempt ordinal
- 同 Provider、model、key 的已成功样本

若原请求或末轮缺失，先从现存原始样本恢复；记录仍缺的证据并继续可行定位，不用另一个 Provider 的成功替代复现。通用 `upstream_error`、单次同 key 成功或另一个 Provider 成功本身都不能证明原因。

## 复现

在同一 Provider 身份上重放原始失败 body，再逐步缩小到仍能复现 400 的最小请求。每次重放记录实际 Provider/model/key 和响应；不得切换 Provider、换 key、fallback 或重启后偶发成功充当复现。

## 裁决与修复

- **确认本地请求形状错误**：先加覆盖该组合的红测，再修唯一 owner；以同一公开入口和同一 Provider/model/key 验证原始组合首次尝试通过，并保留完整请求语义。
- **确认 Provider 上游限制**：记录原始 body 与最小请求在同一身份上的响应，按上游例外记录，不做本地形状修复。
- **证据仍不足**：保持 bug `open`，由 issue owner 继续复现、缩小请求或沿合同记录具体阻塞和恢复信号。切换 Provider、换 key、路由 fallback、重启后偶发成功和其他绕行都不满足根因与修复验收。