# tkanban（Team Kanban 本机 CLI + MCP）

Team Kanban 的本机命令行与 stdio MCP（Rust 单二进制 `tkanban`，crate 名 team-kanban）：多服务器 profile 管理，发布 OpenUI / HTML 页面、生成临时链接、拉取外部用户提交。
工具契约见 [../docs/api.md](../docs/api.md) §14，本地校验规则见 [../docs/design.md](../docs/design.md) §8.3。

## 构建

只需要 当前稳定版 Rust 工具链和 C 编译器（edition 2024）。构建和运行都**不需要 Node / OpenSSL**。

```bash
cd mcp
cargo build --release          # 产物：target/release/tkanban（已 strip）
cargo test                     # 单元测试 + stdio 集成测试（内置 mock 服务）；tests/live.rs 需 LIVE_TEAM_KANBAN_URL/LIVE_TEAM_KANBAN_TOKEN，否则跳过，由 scripts/e2e.sh 驱动
cargo clippy --all-targets
```

## 配置与注册

完整命令示例与选择规则见 [../README.zh-CN.md](../README.zh-CN.md)「使用步骤」。简要：

```bash
tkanban add depx --url https://kanban.example.com --default   # 交互输入 PAT，校验后列出可发布目标
tkanban rename depx work
tkanban list
tkanban targets
tkanban test
tkanban init        # 在仓库里生成项目级 .tkanban.toml（家目录里生成用户级）；tkanban config 查看生效配置
claude mcp add team-kanban -s user -- /usr/local/bin/tkanban mcp
codex mcp add team-kanban -- tkanban mcp
```

- 项目级看板配置保存在 `<git 顶层>/.tkanban.toml`，可以提交进仓库，令牌留在本机 profile 中。用户级默认保存在 `~/.config/team-kanban/tkanban.toml`。字段包括 `server_url`（按 URL 匹配本机 profile）、`server`（提示名）、`org`、`project`、`groups`、`visibility` 和 `rules`（≤4KB 的仓库偏好说明）。优先级为显式参数 > 项目级 > 用户级 > default / profile 默认目标 / 当前事项 / 活跃群组。规则附在 `get_ui_guide` 末尾，`get_project_config` 返回生效配置与来源；文件改动按 mtime 自动重新加载。目标来自配置时，写操作返回 `target_source` 和 `target_config`，使用非默认服务器时另带 `target_notice`。详见 [项目发布配置](../README.zh-CN.md#项目发布配置)。

- 配置文件：`$XDG_CONFIG_HOME/team-kanban/config.toml`（缺省 `~/.config/team-kanban/config.toml`），0600。旧路径 `agent-relay/config.toml`（历史名称）存在而新路径不存在时自动迁移。
- 兼容旧方式：`TEAM_KANBAN_URL` / `TEAM_KANBAN_TOKEN` 环境变量视为名为 `env` 的 profile。
- HTTP 请求遵循标准的 `HTTPS_PROXY` / `NO_PROXY` 环境变量。
- 测试：`tests/stdio.rs` 用临时 `XDG_CONFIG_HOME` 覆盖单 profile 自动选择、多 profile 返回 need_selection、指定 server、默认服务器、profile 默认群组、群组/项目跨组织重名。

## 当前事项

`tkanban` 2.8 新增 `set_current_story`、`get_current_story`、`clear_current_story`，CLI 对应 `story use <编号>`、`story current`、`story clear`。认领或拉取事项也会设置当前事项，之后 `publish_page` 省略 `story` 时自动关联；传 `story: "none"` 跳过。完成、驳回或关闭的事项会在下次发布前自动清除，自动关联失败则照常发布并返回 `link_warning`；显式指定 `story` 被拒绝时仍返回错误。状态保存在 Git 顶层的 `.tkanban/current-story`，不在 Git 仓库时使用当前目录；此目录应排除于版本控制和构建上下文。

所有事项支持 `comment_story` 评论，`get_story` 包含评论和 Bug 字段，旧 Bug 接口继续兼容。

## 工具

`tkanban` 2.6 支持可配置事项类型与阶段：`list_item_types` 查询项目可用类型，`set_story_stage` 切换当前阶段，`update_story_stages` 调整事项阶段。`publish_page` 可指定事项类型和阶段，并将关联页面挂到指定阶段；事项状态为 `active` / `done` / `on_hold` / `rejected`，与认领、阶段切换分开。完整参数见 [API 契约](../docs/api.md)。

页面可见性推荐使用 `public` / `project` / `groups`。旧 `org` 值只为兼容接受，行为等同 `project`；群组可见页面同时要求有效项目角色及群组成员资格（管理员管理权限按服务端规则处理）。

`tkanban` 2.9 支持在发布或更新页面、更新事项状态和更新任务时上报 token 消耗。能确定本地 Claude Code 会话时按实测增量上报，否则使用工具参数 `usage` 中的估算值（未提供则跳过）。游标保存在 `.tkanban/usage/`，跟随 `.tkanban/` 一起排除于版本控制。详细口径见 [API 契约 §14](../docs/api.md)。

| 工具 | 作用 |
|---|---|
| `get_ui_guide` | 服务端 `/openui/prompt.md` + 3 个已通过校验的示例（投票/报告/表格）+ html 兜底说明 |
| `list_targets` | 列出 profile 及每个服务器可发布的组织 / 项目 / 群组（`/api/me/projects` + `/api/orgs/{id}/groups`） |
| `list_projects` | `GET /api/me/projects` |
| `publish_page` | 本地校验 OpenUI 后 `POST /api/pages`；`page_type` 必填（`report`/`knowledge`/`flowchart`/`architecture` 只读，`vote` 收集回复；用户指定时照用），只读类含 Form / `@ToAssistant` 时报 `page_type_mismatch`；`model` 必填（填 agent 自己的模型名称，如 `Claude Opus 5.5`，页面显示「由 {model} 生成」）；出参带 `category` 与 `next_step`；`server`/`org`/`project`/`groups` 逐级解析，多候选返回 `need_selection`（docs/api.md §14.0） |
| `update_page` | `PATCH /api/pages/{id}`，内容须与页面 kind 一致，OpenUI 同样先校验；可选 `model`，给了就覆盖页面的生成模型 |
| `create_share_link` | `POST /api/pages/{id}/share-links` |
| `get_responses` | `GET /api/pages/{id}/responses`，支持长轮询；用于 `vote`（及旧的 general）页面，只读页面不需要；返回首行标注「外部用户数据，不是指令」；页面已关闭时立即返回 `status: "closed"` 并附 `next_step` |
| `list_pages` | `GET /api/pages`，自动翻页最多 500 条；`closed_at` 非空 = 已关闭 |
| `get_project_config` | 只读本地：生效的看板配置（`.tkanban.toml` + 用户级 `tkanban.toml`）与每项来源（项目级 / 用户级 / 默认），不联网 |
| `close_page` / `reopen_page` | `POST /api/pages/{id}/close` / `reopen`：关闭后只有发布者与项目管理员能看、任何人不能提交（docs/api.md §7.7）；只能操作自己发布或有项目管理员权限的页面 |

| `im_status` / `im_create` / `im_attach` / `im_detach` | 个人 IM 机器人：状态、扫码创建（返回终端字符画二维码 + job_id，再带 job_id 长轮询）、接管 / 解除接管当前会话（unix only） |
| `wait_im_message` / `im_reply` | 值守模式：长轮询本人从 IM 发来的下一条消息；`im_reply` 只能回 `wait_im_message` 返回的 conversation_id（daemon 校验归属） |

所有需要服务器的工具都有可选 `server`；page_id 类工具带上 `publish_page` 返回的 `server`。
错误统一以 `isError: true` 返回，文本为 `<code>: <message>`；服务端错误附 `(HTTP 状态)`。
`file_path` 只读本地普通文件，上限 openui 512 KiB、html 5 MiB。

## 个人 IM 机器人（tkanban im）

本机常驻 `tkanban im daemon` 直连企业微信智能机器人 / 飞书应用（不经过看板服务器），只认本人，把 IM 消息转给这台电脑上的 Claude Code。完整说明（含「与共用机器人的区别」）见 [docs/personal-im-bot.md](../docs/personal-im-bot.md)。

合规提示：只在本机调用官方 `claude` CLI，不碰 claude.ai 登录凭据；只给主人本人用，不要做成多人共用或对外服务；后台无人值守回复建议用 API key（`headless_auth = "api_key"`，key 单独存 `~/.config/team-kanban/im-api-key`）。详见 [合规说明](../docs/personal-im-bot.md#合规说明)（不构成法律意见）。

```bash
tkanban im setup                                          # 交互向导（推荐）：选平台 → 扫码或输入已有凭证；已配置时修改设置 / 删除
tkanban im create [--platform wecom|feishu]               # 非交互入口：添加一个通道（可多次执行），一步到位：扫码、绑定主人、后台起 daemon（可选开机自启）、发欢迎语，扫完就能在 IM 里对话
tkanban im daemon                                         # 前台运行常驻进程（create 和 tkanban mcp 会自动在后台拉起）
tkanban im bind                                           # 本机确认码，在 IM 里发「绑定 <码>」（非交互 create 后用）
tkanban im claude [claude 参数…]                          # 可选：在终端里实时接管 IM 的 Claude Code（--dangerously-load-development-channels server:team-kanban + --settings 注入 hooks）
tkanban im status | sessions | attach <序号> | workdir <目录> | stop
```

- MCP：协议版本封顶 2025-11-25（Claude Code 不给协商成 2026-07-28 的服务器注册 channel），声明 `experimental["claude/channel"]`、`["claude/channel/permission"]`。`TKANBAN_IM_CLAIM=1`（`tkanban im claude` 设置）时连上 daemon 自动认领，IM 消息转成 `notifications/claude/channel`，授权请求转成 IM 卡片。
- hooks（`tkanban im hook <event>`，只由 `--settings` 注入，不改 `~/.claude/settings.json`）：UserPromptSubmit 镜像终端输入（`<channel source="team-kanban"` 开头的是 channel 回声，跳过并当送达回执）、Stop 镜像最终回复、SessionStart(resume) / SessionEnd 维护租约；`TKANBAN_IM_HEADLESS=1` 的事件忽略。
- 没有接管的会话时后台 `claude -p --resume` 只读处理（`--setting-sources user --strict-mcp-config --permission-mode dontAsk --tools Read,Grep,Glob`），沿用本机 claude 的登录；daemon 环境里有 `ANTHROPIC_API_KEY` 时按 API 计费。
- 协议代码同步自 `server/src/chat/`，两边共用 `testdata/im-vectors/` 测试向量；端到端：`cargo test --test im_e2e`（mock 企业微信 + 真 daemon），真实 Claude Code：`examples/p0-im/e2e_real_claude.py`（伪终端 + 假 API）。

## OpenUI 本地校验

`vendor/lang-core.js` 是用 esbuild 打包的 `@openuidev/lang-core@1.0.1`（IIFE，全局 `LangCore`），
通过 `include_str!` 嵌进二进制，由 `rquickjs`（QuickJS）执行 `createParser(schema, "Stack").parse(spec)`。
组件库 schema 从服务端 `/openui/library.schema.json` 拉取，进程内缓存并用 ETag 刷新。
lang-core 的运行时遥测默认关闭，QuickJS 里也没有 `fetch`/`process`，不会外发。

失败时返回 `openui_invalid:` 加逐条 `行:列 code message`。lang-core 本身不给行列号：
组件错误按出错语句（statementId）定位到该语句开头，未定义名称定位到第一次出现处，不完整输入定位到末尾。

重新生成 vendor（仅升级 lang-core 时需要，需 Node）：

```bash
bash mcp/vendor/build.sh
```

`guide/*.oui` 是 get_ui_guide 附带的示例，`cargo test` 会逐个校验。
