# 工作树与 LayerFS 同步

本页是 [AGENTS.md](../../AGENTS.md) 的工作树与同步合同拆页。硬性根目录约束同时保留在 `AGENTS.md` 顶部，便于任务入口直接看到。

## Git Worktree and LayerFS Sync Workflow

RouteCodex issue code work uses an issue-owned Git worktree and branch from the latest `origin/main`. Create a new worktree only when the resulting project total is at most 20. Reuse an existing workline only after an explicit owner handoff and confirmation that it is idle with no undelivered content. A clean state alone is not a separate admission gate.

- Each issue workline has one writer. New issue worktrees start from the latest `origin/main`; create one only when the resulting total is at most 20. Reuse requires explicit owner handoff and confirmation that the line is idle with no undelivered content.
- Git main 由 master 管理。Git 同步工作线只负责 Git main 与 LayerFS main 之间的同步（从 Git 获取主线变化，保存 LayerFS commit，并 publish 到 LayerFS main）。具体同步步骤以 `layerfs` Skill 为准。
- 每次 LayerFS publish 前，在实际待发布候选上运行并通过项目本地 CI。CI 失败时保留原错，修复并重新验证后再 publish；不得 publish 或绕过失败。
- master 管理独立 Git 元数据与任务提交捕获；多个任务提交可汇合为一个 PR。PR 合并并核对远端后，由 Git 同步工作线更新 LayerFS main。
- 已有 Git worktree 继续由原 owner 完成原任务和 PR；合并后按规则关闭。不强删、不覆盖、不中断活动、dirty 或尚有未交付内容的工作树；不动他人资源或共享 base。
- 项目专属事实（`rccv3`、4444/7777、`~/.rcc/config.toml`）记录于本规则；通用分支复用、publish、Git 同步流程引用 `layerfs` Skill，不写入其他项目的路径、Store 或运行入口。
- 运行入口使用通用 `layerfs --project routecodex`（或 `LAYERFS_PROJECT=routecodex`），项目的 Store 与运行环境差异由项目配置承载；不再写入项目专用命令包装或其他项目的固定路径。

## Worktree Root Constraint (hard)

- 所有 Git 工作树必须建在 `/Volumes/extension/playground/routecodex/` 之下（唯一根，已实测可写）。
- 禁止在 `/tmp`、`/private/tmp` 或 home 盘（`/Users/fanzhang/github/` 与经符号链接的 `/Users/fanzhang/Documents/github/`）下新建工作树或临时目录。
- 临时目录必须指向树内 `build-control/temp` 或显式 `RCC_TMP_ROOT`；禁止 `delete` `TMPDIR`/`TMP`/`TEMP` 后交给系统默认。
- 迁移日期与依据：2026-12-16 用户全局硬要求，`FEAT-proj--Users-fanzha-0021` / `tkt-ceo-0023`。