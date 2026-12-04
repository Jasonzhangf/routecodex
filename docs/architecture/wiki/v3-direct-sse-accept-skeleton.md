# V3 Direct SSE Accept Skeleton

`v3.direct_sse_accept_skeleton` is the fixed Responses SSE Front transport
boundary shared by Direct and Relay. The historical feature id remains for
map compatibility; the Front does not choose Direct or Relay and never
inspects provider response shape.

```mermaid
sequenceDiagram
  participant C as Client
  participant A as V3DirectSseAccept01ClientChannel
  participant W as V3DirectSseAccept02RuntimeWorker
  participant P as Provider

  C->>A: Responses SSE request
  A-->>C: transport channel + : keepalive only
  A->>W: start the execution-plan-selected Direct or Relay pipeline
  W->>P: provider attempt
  P-->>W: raw provider response
  W->>W: transport decode -> provider codec -> hooks -> client projection
  W->>W: buffer complete attempt until protocol terminal
  W-->>A: complete projected client attempt only
  A-->>C: client SSE frame / keepalive / EOF
```

## Frozen skeleton

The skeleton owner is `routecodex-v3-server/src/client_sse_transport.rs`:

1. `V3DirectSseAccept01ClientChannel` is selected for Responses client SSE
   intent before provider execution completes. The request-stage execution
   plan owns Direct versus Relay; this Front boundary does not select it.
   The concrete shared accept owner is `accept_v3_client_sse_transport` in
   that transport module; the
   request-intent owner is the single `v3_request_wants_sse` helper in the
   server entry module.
2. The channel returns `text/event-stream` and owns the transport-only
   heartbeat through `v3_io_sse_body`.
3. `V3DirectSseAccept02RuntimeWorker` runs the execution-plan-selected pipeline
   in the background. It owns no provider semantics and does not select a
   provider.
4. `V3DirectSseAccept03ProjectedClientFrame` forwards only the response already
   projected by the selected runtime. Provider raw SSE never crosses this edge.

The following are skeleton invariants and may not be changed by later hooks or
compatibility features:

- establishing the HTTP/SSE transport channel is not semantic client commit;
- the runtime owns the complete attempt buffer. Provider business frames cross
  the client-frame edge only after the protocol terminal, response governance
  and complete-result validation;
- provider failure, malformed event, missing terminal, or transport EOF before
  terminal stays in the Error chain. The runtime can reselect another eligible
  identity before any business frame reaches the client;
- a failed attempt buffer is discarded. A replacement provider must produce a
  complete terminal attempt before any business frame is released;
- the client may receive transport-only keepalive comments while the attempt is
  pending; the keepalive is never a committable business frame and never
  fabricates a first-token time;
- after semantic client commitment, provider reroute/rebuild is forbidden;
- heartbeat is an SSE comment, never a Responses event, JSON payload, tool
  result, metadata field, or terminal marker;
- feature work may extend typed hooks inside the runtime projection boundary,
  but may not replace the accept channel, worker, or projected-frame edge;
- Direct and Relay share this Front transport skeleton; only their typed runtime
  codec/projector differs behind the worker edge.

## Allowed extension points

Features may add behavior only in the registered typed protocol hook/catalog or
provider codec owners. They must preserve the three skeleton nodes and both
adjacent edges, add a positive and reverse test, and update the maps before
implementation.

## Full-attempt lifecycle lock

```mermaid
stateDiagram-v2
  state "缓冲本次上游响应" as buffering
  state "校验并封口完整响应" as framing
  state "交付已封口响应" as delivery
  state "丢弃本次尝试并处理错误" as failed
  state "取消本次尝试并释放资源" as cancelled
  [*] --> buffering: 建立客户端通道
  buffering --> framing: 已收到合法终态并完成响应钩子
  buffering --> failed: 上游尝试失败
  buffering --> cancelled: 客户端断开
  framing --> delivery: 真实业务结果通过校验
  framing --> failed: 缺少可交付结果或封口失败
  delivery --> [*]: 客户端收到响应或结束读取
  failed --> [*]: 错误链决定重选或结束请求
  cancelled --> [*]: 取消及资源释放完成
```

Direct 的已投影业务事件进入响应图的 `frame_committed_client_response`
切片。算子完成可交付结果校验并返回封口后的帧流，Server 消费该流。
重选开始独立的新尝试。取消由 Server 中止它持有的 Runtime 工作。

The buffer is request-local and runtime-owned. It is not metadata, payload
control state, session state, or a server-side reconstruction cache. The failed
attempt's frames must not be concatenated with the replacement attempt.

## Gate

Use the client SSE transport, complete-attempt buffering, and candidate recovery
regressions bound in the verification map. The public HTTP regression holds the
Provider terminal and checks the bytes visible to the client before release.
