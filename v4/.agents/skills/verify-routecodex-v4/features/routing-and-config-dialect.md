# Config dialect and affinity routing

用户可以通过 RouteCodex V2/V3 配置方言与 `provider/*/config.v2.toml` 目录加载多 Provider 配置，由分类电路自动将请求路由至对应池（如 `image` 视觉池或自动合成的 `default` 池），并享受会话亲和绑定、失败切换与多静态 Key 轮询。

## Sub-features

- `dialect-provider-dir` loads `<dir>/config.toml` together with `provider/{p_main,p_sub,p_img}/config.v2.toml`, resolving `use = "p_main.m1"`, auto-synthesizing `default` from `routes.main` + `routes.sub`, honoring provider `interfaces` override, and parsing dict `models` with `supportsVision: true`.
- `route-classify-image` routes requests containing `image_url` to vision-capable `p_img`, while plain text requests route to `p_main` (through its `interfaces.alt` override).
- `session-affinity` pins two consecutive requests sharing `x-session-id: sess-42` to the same provider and static key alias, and clears the pin while failing over cleanly to `p_sub` on upstream HTTP 500.
- `multi-key-rotation` rotates consecutive unpinned requests deterministically across `p_main`'s enabled static keys (`k1` -> `Bearer sk-k1`, `k2` -> `Bearer sk-k2`).

## How to get to it (user POV)

- 编写 `config.toml` 与同级 `provider/<id>/config.v2.toml`，运行 `rccv4 config check -c <config.toml>` 与 `rccv4 server start -c <config.toml> --state-dir <dir>`。
- 通过 `POST /v1/chat/completions` 发送带 `x-session-id`、无 `x-session-id` 或含 `image_url` 的请求并观测上游转发目标与鉴权头。

## Driving it with verify-routecodex-v4

Preconditions:

- `verify-v4.sh launch` 与 `verify-v4.sh doctor` 已完成隔离 `HOME`、`scratch` 与候选二进制校验。
- 隔离 `mock_upstream.py` 已在空闲回环端口启动并记录 `mock-requests.jsonl`。

- **Run all M4 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/dialect-config-check.stdout`、`dialect-*.body`、`dialect-*.meta`、`mock-requests.jsonl` 与 `summary.json`。

## Gotchas

- `type = "oauth"` 在目录方言中同样必须被 `CFG_AUTH_OAUTH_UNSUPPORTED` 严格拒绝。
- 多 Key 轮询按 `(pool, tier)` 内候选集合生效，不会打破 `tiers` 的优先级顺序。
- 若请求需要视觉能力但所有视觉候选已耗尽，路由规划会回退到 `default`/`main` 候选而非直接报错。
