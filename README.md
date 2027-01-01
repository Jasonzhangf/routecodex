# RouteCodex V4

RouteCodex V4 是当前唯一生产实现：基于 Rust（`v4/` workspace）构建的透明多协议 AI 代理网关，单二进制 `rccv4`（附带 `rcc` 与 `routecodex` 兼容软链）提供 OpenAI Chat、OpenAI Responses（HTTP/SSE/WebSocket）、Anthropic Messages、Gemini 与 OpenAI Images 的无损转发、故障切换、并发控制、彩色日志观察与内置 WebUI。

当前版本：`0.91.0`

## 安装渠道

### 1. GitHub Releases 预编译包（推荐）

从 [GitHub Releases](https://github.com/Jasonzhangf/routecodex/releases) 下载对应平台产物与 `.sha256` 校验文件（支持 `darwin-arm64`、`linux-x86_64`）：

```bash
VERSION=0.91.0
ARCH=darwin-arm64 # Linux x86_64 请改为 linux-x86_64
ARCHIVE="routecodex-v4-${VERSION}-${ARCH}.tar.gz"

curl -fsSLO "https://github.com/Jasonzhangf/routecodex/releases/download/v${VERSION}/${ARCHIVE}"
curl -fsSLO "https://github.com/Jasonzhangf/routecodex/releases/download/v${VERSION}/${ARCHIVE}.sha256"
shasum -a 256 -c "${ARCHIVE}.sha256" # Linux 可使用 sha256sum -c

mkdir -p ~/.local/bin
tar -xzf "${ARCHIVE}" -C ~/.local/bin
rccv4 --help
```

压缩包内含 `rccv4` 二进制以及 `rcc -> rccv4`、`routecodex -> rccv4` 符号链接。确保 `~/.local/bin` 在 `PATH` 中。

### 2. Rust Git 安装（`cargo install --git`）

```bash
cargo install --git https://github.com/Jasonzhangf/routecodex.git --tag v0.91.0 v4-runtime
```

安装完成后 `rccv4` 位于 `~/.cargo/bin/rccv4`。

注：`crates.io` 发布渠道（`cargo install routecodex`）待上游 `appsdk` 相关 crate 完成 `crates.io` 发布后启用（crates.io 不允许直接依赖 Git 源 crate）。

### 3. 从源码构建与打包

```bash
bash scripts/v4/pack-release.sh
# 等价于：npm run pack:v4:release
```

产物输出至 `v4/artifacts/release/routecodex-v4-<version>-<os>-<arch>.tar.gz` 及同名 `.sha256`。本机更新已安装二进制时建议原子替换并执行一次热重启：

```bash
cp "${CARGO_TARGET_DIR:-v4/target}/release/rccv4" ~/.local/bin/rccv4.new
chmod +x ~/.local/bin/rccv4.new
mv ~/.local/bin/rccv4.new ~/.local/bin/rccv4
rccv4 restart -c ~/.rcc/config.toml
```

## 快速开始与配置

默认配置文件路径为 `~/.rcc/config.toml`（`version = 2` TOML 格式）。以下为最小可用示例：

```toml
version = 2

[providers.openai]
protocol = "openai-chat"
base_url = "https://api.openai.com/v1"
models = ["gpt-4o", "gpt-4o-mini"]
# 可选：首帧 SSE 超时（毫秒）
sse_first_frame_timeout_ms = 30000

[providers.openai.auth]
type = "api_key"
# 支持 env / api_key / token_file / secret_file
env = "OPENAI_API_KEY"

# 可选：并发槽位与排队退避
# [providers.openai.concurrency]
# max_in_flight = 8
# acquire_timeout_ms = 10000
# stale_lease_ms = 120000
# wait_until_slot = true
# backoff_ladder_ms = [100, 250, 500, 1000]

# 可选：多 key 轮换与模型级故障切换
# [providers.openai.v3.account_rotation]
# members = ["key_a", "key_b"]
# period_ms = 60000
# active_size = 1
#
# [providers.openai.v3.model_failover]
# models = ["gpt-4o", "gpt-4o-mini"]

[servers.main]
enabled = true
bind = "127.0.0.1"
port = 4444
endpoints = [
  "openai-chat",
  "openai-responses",
  "anthropic-messages",
  "gemini-chat",
]
expose_models = ["gpt-4o", "gpt-4o-mini"]

[servers.main.routes.default]
tiers = [[{ provider = "openai", model = "gpt-4o" }]]
```

校验并启动：

```bash
export OPENAI_API_KEY="your_openai_key"
rccv4 config check -c ~/.rcc/config.toml
rccv4 start -c ~/.rcc/config.toml
curl http://127.0.0.1:4444/health
```

## CLI 命令参考

所有子命令也可通过兼容入口 `rcc` 或 `routecodex` 调用：

| 命令 | 说明 |
| --- | --- |
| `rccv4 config check -c <config>` | 校验 TOML 配置与编译期 manifest |
| `rccv4 start [-c <config>] [--foreground] [--port <port>] [--state-dir <dir>] [--timeout-ms <ms>]` | 启动 supervisor 与全部启用端口（默认后台运行；`--port` 可仅启单端口） |
| `rccv4 restart [-c <config>] [--state-dir <dir>] [--timeout-ms <ms>]` | 通过 `SIGUSR1` 在原 supervisor 内热重启子进程（代数 +1）；重载配置或新构建时只用 `restart`，不要用 `stop` + `start` 代替 |
| `rccv4 status [-c <config>] [--state-dir <dir>]` | 打印 supervisor 与子进程运行状态 JSON |
| `rccv4 stop [-c <config>] [--state-dir <dir>] [--timeout-ms <ms>]` | 优雅停止 supervisor 与子进程 |
| `rccv4 watch [-c <config>] [-n 50] [--no-wait] [--json] [--no-color] [--state-dir <dir>]` | 查看并跟踪 `server.log`（默认按会话/cache key 彩色三列输出；`--json` 输出原始 JSONL） |
| `rccv4 webui [--bind 127.0.0.1:8777] [-c <config>] [--upstream http://127.0.0.1:4444] [--state-dir <dir>]` | 启动独立端口 WebUI 工作台（可指向运行中的代理实例） |
| `rccv4 ontology inspect` | 输出 V4 受管 10 大 Ontology 对象与状态表摘要 |
| `rccv4 server <start\|serve\|status\|restart\|stop>` | 底层 supervisor / 子进程控制入口 |

## HTTP / SSE / WebSocket 接口

| 路径 | 方法 | 说明 |
| --- | --- | --- |
| `/health` | `GET` | 健康检查，返回 `status`、`version`、`generation`、`supervisor_pid`、`server_id`、`port` |
| `/v1/models` | `GET` | 返回当前监听器的 `expose_models` 列表 |
| `/_routecodex/inspect` | `GET` | 返回受管 Ontology 摘要与运行期 `provider_health` |
| `/v1/chat/completions` | `POST` | OpenAI Chat Completions（支持 `stream: true` SSE） |
| `/v1/responses` | `POST` / `GET` | OpenAI Responses（HTTP/SSE 与 WebSocket） |
| `/v1/messages` | `POST` | Anthropic Messages（支持 SSE） |
| `/v1beta/models/<model>:<action>` | `POST` | Gemini Chat / Stream |
| `/v1/images/generations` | `POST` | OpenAI Images 生成透传 |

示例：

```bash
curl http://127.0.0.1:4444/health

curl http://127.0.0.1:4444/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{"model":"gpt-4o","messages":[{"role":"user","content":"reply with exactly OK"}],"stream":false}'

curl http://127.0.0.1:4444/v1/responses \
  -H 'Content-Type: application/json' \
  -d '{"model":"gpt-4o","input":"reply with exactly OK","stream":true}'

curl http://127.0.0.1:4444/v1/messages \
  -H 'Content-Type: application/json' \
  -d '{"model":"gpt-4o","max_tokens":32,"messages":[{"role":"user","content":"hi"}],"stream":false}'
```

## 内置 WebUI 与 Provider 管理

启动 `rccv4` 后可直接访问 `http://<host>:<port>/_routecodex/ui/`（如通过 Tailscale 访问，将对应 `[servers.<id>]` 的 `bind` 设为 `0.0.0.0` 或 Tailscale 地址）：

- `GET /_routecodex/api/overview`：实例概览、健康统计与运行时间
- `GET /_routecodex/api/providers`：Provider 列表、状态与并发占位
- `GET /_routecodex/api/providers/:id`：查看 Provider 配置（敏感 key 自动脱敏为 `***`）
- `PUT /_routecodex/api/providers/:id`：dry-run 校验、生成 `.bak-*` 备份并原子保存（`0600`）
- `POST /_routecodex/api/providers/:id/test`：隔离探测单个 Provider 连通性（不污染生产健康状态）
- `GET /_routecodex/api/routes`：路由池配置快照
- `GET /_routecodex/api/requests`：最近请求事件环形缓冲
- `GET /_routecodex/api/ontology`：Ontology 与状态机定义快照

也可使用 `rccv4 webui --bind 127.0.0.1:8777 --upstream http://127.0.0.1:4444` 在独立端口运行控制台。

## 日志与失败请求采样

- 实时请求日志：`rccv4 watch -c ~/.rcc/config.toml`（加 `--no-color` 去色，加 `--json` 输出结构化 JSONL）。
- 失败请求采样落盘：默认异步限流写入 `~/.rcc/codex-samples/<protocol>/`（权限 `0600`，按边界脱敏 `sk-` / `Bearer` 凭证，单文件 16KB UTF-8 截断，每协议最多保留 200 份，HTTP 200 零磁盘 IO）。可通过环境变量 `ROUTECODEX_V4_SAMPLES_DIR` 覆盖目录。

## 开发验证与发布

```bash
# 本地单元与门禁验证
cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins
cargo run --manifest-path v4/Cargo.toml -p v4-ast-gate -- --root v4
bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all

# 或一键执行本地验证
npm run verify:local

# 触发双平台 GitHub Release（ubuntu-latest + macos-latest）
gh workflow run release.yml --repo Jasonzhangf/routecodex --ref main -f tag=v0.91.0
```

发布流程定义在 [`.github/workflows/release.yml`](.github/workflows/release.yml) 与 [`scripts/v4/pack-release.sh`](scripts/v4/pack-release.sh)。

## 相关文档

- [文档导航](docs/README.md)
- [根项目合同 AGENTS.md](AGENTS.md)
- [V4 合同与红线 v4/AGENTS.md](v4/AGENTS.md)
- [V4 架构与 Ontology 蓝图](v4/docs/architecture/v4-architecture-and-ontology-blueprint.md)
- [V4 设计规范 v4/DESIGN.md](v4/DESIGN.md)
- [V4 隔离实证验证 Skill](v4/.agents/skills/verify-routecodex-v4/SKILL.md)
- [构建、测试与发布路由](docs/agent-routing/20-build-test-release-routing.md)
- [透明代理合同](docs/agent-routing/15-transparent-proxy-contract.md)
- [共享表引擎说明](crates/appsdk-table-engine/README.md)
