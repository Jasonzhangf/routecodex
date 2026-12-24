# RouteCodex V3

RouteCodex V3 是当前唯一主力实现。生产 CLI、配置、运行时、协议投影和生命周期均由 `v3/` Rust workspace 负责；旧 V2 authoring、WebUI、mock provider、samples 和 `rcc init/config` 已退休，不属于构建或运行入口。

## 主入口

- Rust workspace: `v3/Cargo.toml`
- CLI: `v3/crates/routecodex-v3-cli`
- Installed command: `rccv3`
- Default config: `~/.rcc/config.toml`
- Architecture maps: `docs/architecture/v3-*.yml`
- Mainline review: `docs/architecture/wiki/v3-mainline-caller-flow.md`

## 构建与验证

```bash
npm run verify:v3-architecture-ci
npm run test:v3-workspace
npm run install:v3
rccv3 config check -c ~/.rcc/config.toml
rccv3 restart -c ~/.rcc/config.toml
curl http://127.0.0.1:5555/health
```

V3 的完整边界和验证要求见 [`v3/README.md`](v3/README.md)。`routecodex` / `rcc` 仅保留必要的历史兼容壳，不再提供新的 runtime 或配置能力。

## API 示例

```bash
curl http://127.0.0.1:5555/health

curl http://127.0.0.1:5555/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{"model":"provider.model","messages":[{"role":"user","content":"hi"}],"stream":false}'

curl http://127.0.0.1:5555/v1/responses \
  -H 'Content-Type: application/json' \
  -d '{"model":"provider.model","input":[{"role":"user","content":"hi"}],"stream":false}'

curl http://127.0.0.1:5555/v1/messages \
  -H 'Content-Type: application/json' \
  -d '{"model":"provider.model","messages":[{"role":"user","content":"hi"}],"stream":false}'
```

## 配置与认证

V3 的唯一 authoring 文件是 `~/.rcc/config.toml`。Provider、模型、路由池、监听器和认证句柄必须在该配置及其声明的 V3 provider 文件中定义，并由 `rccv3 config check` 编译为 manifest。

API key 通过 V3 配置引用的认证句柄或环境变量提供，例如：

```bash
export OPENAI_API_KEY="your_openai_key"
export ANTHROPIC_API_KEY="your_anthropic_key"
```

`provider/<id>/config.v2.toml` 是当前 V3 provider-directory 输入格式，文件名中的 `v2` 仅为格式兼容保留；它不是 V2 runtime、V2 root config reader 或迁移入口。加载契约见 [`v3/README.md`](v3/README.md#provider-config-contract)。不要创建或恢复 `config.json`、`configsamples/`、`webui/`、仓库 `samples/` 或 V2 root config。

## 文档

- [文档入口](docs/README.md)：当前有效文档的唯一导航
- [AGENTS.md](AGENTS.md)：项目合同、优先级与任务路由
- [AppSDK 治理路由](docs/agent-routing/50-appsdk-governance.md)
- [透明代理与运行时合同](docs/agent-routing/15-transparent-proxy-contract.md)
- [V3 架构与真源路由](docs/agent-routing/10-runtime-ssot-routing.md)
- [V3 workspace 与边界](v3/README.md)
- [rcc-dev-skills](.agents/skills/rcc-dev-skills/SKILL.md)
- [rcc-v3-architecture](.agents/skills/rcc-v3-architecture/SKILL.md)
- [verify-routecodex](.agents/skills/verify-routecodex/SKILL.md)：隔离环境实证验证与 Feature 地图

历史审计、goal 和执行记录保留在 `docs/goals/`、`docs/audits/`、`docs/loops/`；它们不作为当前合同入口，当前约束以 `AGENTS.md` 与 `docs/agent-routing/` 为准。

V2 历史资料已从仓库物理移除，不得恢复 archive、package、build、CI 或默认测试入口。
