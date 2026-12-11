# Agentic Kanban

[English](README.md) | 简体中文

面向团队和 AI Agent 的协作工作台：管理看板、需求与 Bug，让 Agent 发布交互报告、表单和图表，并通过 MCP 取回用户回复。

本仓库包含 Team Kanban 应用和 `tkanban` CLI。为兼容已有部署，后端二进制仍叫 `relay`。构建和发布通过 GitHub Actions 完成，无需依赖私有内网服务。

## 主要能力

- 组织、项目、群组与成员权限，支持邀请加入。
- 发布 OpenUI 或沙箱 HTML 页面：报告、知识文档、流程图、架构图、投票与表单。
- 用有有效期的临时链接分享给外部用户，可选择直接访问、密码访问或邮箱申请审批。
- 收集提交、实时查看结果、导出 CSV；Agent 可通过 MCP 长轮询等待回复。
- 分别管理需求与 BUG / 反馈，支持可配置类型与阶段，并沉淀到知识库。

需求管理（`/stories`）与 BUG / 反馈（`/bugs`）保留独立入口、列表和新建流程。需求侧包含异常排查与自定义非 Bug 类型，Bug 侧管理缺陷的严重程度、环境、来源与处理状态。两者共享统一事项底层及详情组件，需求列表和统计仍排除 Bug。这一业务边界是本项目的核心产品约定，协作与维护规范见 [AGENTS.md](AGENTS.md) 与 [CONTRIBUTING.md](CONTRIBUTING.md)。

事项分为 `active`（进行中）、`done`（已完成）、`on_hold`（已搁置）、`rejected`（已驳回）四种状态，认领和阶段切换分别记录。网页与 MCP 已支持组织事项类型、项目覆盖和单个事项的阶段配置；`tkanban` 2.6 新增 `list_item_types`、`set_story_stage`、`update_story_stages`。知识库支持 OpenAI 兼容流式响应，可在管理设置中自动检测或指定是否使用流式。

Bug 已使用统一事项详情页和评论，旧 Bug 地址及接口行为保持兼容。`tkanban` 2.8 支持“当前事项”：认领、拉取或选定事项后，后续 `publish_page` 自动关联它，传 `story: "none"` 可跳过。本地上下文保存在 `.tkanban/current-story`，`.tkanban/` 已排除在 Git 和 Docker 构建上下文之外。

各模块现按当前组织隔离数据，单页与列表采用一致的项目权限；旧 `org` 可见性仍兼容接受，行为等同项目可见。消息机器人支持企业微信和飞书/Lark，包括飞书签名与按通道限速，机器人链接跨组织唯一。界面同步改进了对比度、触控热区和手机弹窗；产品定位与设计规范见 [PRODUCT.md](PRODUCT.md) 和 [DESIGN.md](DESIGN.md)。

`tkanban` 2.9 支持在页面和事项上记录模型 token 消耗。能确认本地 Claude Code 会话时优先使用实测值，否则可使用传入的估算值。知识库可直接在网页添加条目，也可从文件导入文字。文件在浏览器里解析，提交的是正文框中的文本。

`tkanban` 2.10.1 支持按仓库设置默认发布位置。事项附件可使用本地存储或配置 S3 兼容的对象存储，图片可以在详情页内预览。

2.12.1 的个人机器人可同时连接企业微信和飞书／Lark。每个通道可单独设置后台权限，需确认的操作可在 IM 卡片上审批。管理员可以在重新分组的系统设置页按组保存配置。

2.13.0 支持页面管理者在发布或更新页面时 @ 成员和群组。接收人可在工作台查看提醒，发布者也能在工作台看到页面的新提交。[提醒接口说明](docs/api.md#718-工作台信息流与--提醒)

```text
AI Agent → 本机 tkanban MCP → Rust API + 内嵌 React 页面 → PostgreSQL
                                    ↑
                              浏览器与外部分享链接
```

## 开始使用

### 1. 部署或打开看板并创建令牌

使用已有 Team Kanban 实例（如 `https://dash.tkanban.com`），或按[部署说明](docs/deployment.md)基于 `ghcr.io/longmon/tkanban` 自建实例。注册登录后创建组织与项目，并前往「设置 → 令牌」（`/settings/tokens`）创建个人访问令牌（PAT）：

- `publish` — 发布与更新页面
- `read_responses` — 读取投票和表单提交
- `manage` — 创建项目/群组及管理需求/缺陷

### 2. 安装 `tkanban` CLI

打开看板的「接入与安装」（`/install`）页可直接复制带当前域名的命令，也可按下面任一方式安装（将 `https://kanban.example.com` 替换为你的看板地址）：

**macOS / Linux（一键安装）：**

```bash
curl -fsSL https://kanban.example.com/install.sh | sh -s -- --server https://kanban.example.com
```

**Windows PowerShell（一键安装）：**

```powershell
& ([scriptblock]::Create((irm https://kanban.example.com/install.ps1))) -Server https://kanban.example.com
```

**GitHub Releases 预编译包 + SHA256 校验：**

从 [GitHub Releases](https://github.com/longmon/tkanban/releases) 下载对应平台压缩包（`Linux x86_64/arm64`、`macOS Intel/Apple Silicon`、`Windows x86_64`）与 `SHA256SUMS.txt`，核对校验和后将 `tkanban` 放入 `PATH`：

```bash
# macOS / Linux 校验示例
shasum -a 256 -c --ignore-missing SHA256SUMS.txt   # macOS（Linux 使用 sha256sum -c --ignore-missing SHA256SUMS.txt）
```

**通过 Cargo 从 Git 安装：**

```bash
cargo install --git https://github.com/longmon/tkanban team-kanban
```

**从本地源码构建：**

```bash
cargo build --release --locked --manifest-path mcp/Cargo.toml
# 产物：mcp/target/release/tkanban
```

### 3. 添加服务器配置

```bash
tkanban add work --url https://kanban.example.com --default
# 按提示粘贴令牌（不回显、不进 shell 历史），校验通过后保存。
tkanban test
```

### 4. 接入主流 AI Agent 工具

将 `tkanban mcp` 作为标准 stdio MCP 服务注册到你使用的 AI Agent 或 IDE 客户端。

#### CLI 一键注册

1. **Claude Code**

```bash
claude mcp add team-kanban -s user -- tkanban mcp
```

2. **OpenAI Codex CLI**

```bash
codex mcp add team-kanban -- tkanban mcp
```

或手动编辑 `~/.codex/config.toml`（建议设 `tool_timeout_sec = 60` 以覆盖长轮询）：

```toml
[mcp_servers.team-kanban]
command = "tkanban"
args = ["mcp"]
tool_timeout_sec = 60
```

3. **Gemini CLI**

```bash
gemini mcp add -s user team-kanban tkanban mcp
```

#### 标准 `mcpServers` JSON 客户端

以下桌面应用与 IDE 均支持标准 `mcpServers` JSON 配置：

```json
{
  "mcpServers": {
    "team-kanban": {
      "command": "tkanban",
      "args": ["mcp"]
    }
  }
}
```

> **桌面客户端提示：** 从图形界面启动的应用可能不继承终端 `PATH`。建议用 `command -v tkanban`（macOS/Linux，如 `/Users/<用户名>/.local/bin/tkanban`）或 `where.exe tkanban`（Windows）查出绝对路径并填到 `"command"` 中。

| 客户端 | 配置文件路径 / 位置 |
|---|---|
| **Cursor** | `~/.cursor/mcp.json`（全局）或 `.cursor/mcp.json`（项目） |
| **Windsurf** | `~/.codeium/windsurf/mcp_config.json` |
| **Antigravity (AGY)** | `~/.gemini/antigravity/mcp_config.json` |
| **Claude Desktop** | macOS：`~/Library/Application Support/Claude/claude_desktop_config.json`<br>Windows：`%APPDATA%\Claude\claude_desktop_config.json` |
| **Cline / Roo Code** | VS Code 扩展 MCP 设置（`cline_mcp_settings.json` / `mcp_settings.json`） |
| **Kimi Code / 其他 stdio MCP 客户端** | 标准 `mcpServers` JSON 配置 |

#### 其他原生格式客户端

- **VS Code / GitHub Copilot**（`.vscode/mcp.json`）：

```json
{
  "servers": {
    "team-kanban": {
      "type": "stdio",
      "command": "tkanban",
      "args": ["mcp"]
    }
  }
}
```

- **OpenCode**（`opencode.json`）：

```json
{
  "mcp": {
    "team-kanban": {
      "type": "local",
      "command": ["tkanban", "mcp"],
      "enabled": true
    }
  }
}
```

#### 关键配置提示

- **工具调用超时（建议 `>= 60s`）：** `get_responses` 长轮询单次最多等待 25 秒，客户端超时设置需大于 25 秒（建议 60 秒以上）。
- **Windows 绝对路径转义：** 一键安装默认路径为 `C:\Users\<用户名>\AppData\Local\Programs\tkanban\tkanban.exe`。JSON 中反斜杠需双写（`"C:\\Users\\<用户名>\\AppData\\Local\\Programs\\tkanban\\tkanban.exe"`），TOML 中用单引号（`command = 'C:\Users\<用户名>\AppData\Local\Programs\tkanban\tkanban.exe'`），或统一改用正斜杠 `/`。
- **内网 / 本地服务器代理排查（`NO_PROXY`）：** 若 `tkanban test` 报 `502` 或超时，多半是本地代理拦截了内网请求。先用 `NO_PROXY=<主机或IP> tkanban test` 验证；确认后在 MCP 配置中补充 `NO_PROXY` 环境变量（Claude Code 加 `-e NO_PROXY=<主机或IP>`，JSON 加 `"env": { "NO_PROXY": "<主机或IP>" }`，Codex TOML 加 `env = { NO_PROXY = "<主机或IP>" }`）。配置或升级完成后请重启 AI 客户端。

接入后可直接对 Agent 说：

- 「把这份周报发布到 weekly 项目。」
- 「给设计群组做个投票，收集大家的回复。」
- 「把这张架构图分享给外部评审，链接七天有效。」

Agent 先调用 `get_ui_guide`，通过 `list_targets` 确认发布位置，再调用 `publish_page`。`report`、`knowledge`、`flowchart`、`architecture` 是只读页面；`vote` 用于收集回复，再调用 `get_responses`。发布时需要 `page_type` 和 Agent 自己的 `model` 名称。外部用户无直接访问权限时，应创建 `create_share_link`。

### 常用命令与多服务器配置

```bash
tkanban list                   # 已保存的服务器
tkanban targets                # 可用组织、项目、群组
tkanban default work           # 设置默认服务器
tkanban rename work team       # 给已保存的服务器配置改名
tkanban init                   # 初始化本仓库的发布配置
tkanban config                 # 查看生效配置和来源
tkanban update --check          # 检查 GitHub Releases
tkanban update                 # 校验 SHA256 后升级
tkanban story use STORY-12      # 选择本仓库当前事项
tkanban story current           # 查看当前事项
tkanban story clear             # 清除当前事项
tkanban --help
```

配置保存在 `$XDG_CONFIG_HOME/team-kanban/config.toml`，默认是 `~/.config/team-kanban/config.toml`。其中包含令牌，应限制访问权限。每个 profile 可设置默认 `org`、`project`、`groups`；对话中明确指定的位置优先。有多个候选且没有默认值时，Agent 会询问选择。

### 项目发布配置

在仓库里运行 `tkanban init`，会在仓库根目录生成 `.tkanban.toml`。可以把服务器地址、组织、项目、群组和发布偏好随项目提交，令牌留在本机 profile 中。在家目录运行该命令，会在 Team Kanban 配置目录写入用户级 `tkanban.toml`。显式 CLI 或 MCP 参数优先，其次是项目级、用户级和 profile 默认值。通过 `tkanban config` 或 MCP 的 `get_project_config` 查看生效值。项目文件可默认发布给项目或群组，公开发布可通过显式参数或用户级配置指定。

兼容旧环境变量 `TEAM_KANBAN_URL` / `TEAM_KANBAN_TOKEN`，它们会追加一个 `env` profile。发布仓库覆盖参数仍使用兼容名称 `--gitea`、`TKANBAN_GITEA`，也接受 GitHub 地址。已有配置若写了旧 `update_repo`，需改成本仓库地址才能获取这里的版本。

### 对话机器人

在 Linux 或 macOS 的项目目录运行 `tkanban im setup`，按提示连接个人机器人，消息直接转给本机。组织共用机器人在看板的组织设置里配置，两边各用一套凭据。[个人机器人指南](docs/personal-im-bot.md) · [组织机器人指南](docs/chat-bot-setup.md)

个人机器人通过本机官方 Claude CLI 处理消息，仅供绑定的主人使用。在向导的「公共设置」中可为后台回复选择订阅登录或 API key。无人值守时建议使用 API key。[认证与合规说明](docs/personal-im-bot.md#合规说明)

## 本地开发

需要当前稳定版 Rust、C 编译器、Node.js 24（与 CI 一致）和 PostgreSQL 17。Node.js 22 系列需使用 22.13 或更新版本。以下命令均从仓库根目录执行。

```bash
git clone https://github.com/longmon/tkanban.git
cd tkanban

# 开发用数据库，以下密码仅用于本地开发。
docker run -d --name agent-relay-pg \
  -e POSTGRES_PASSWORD=dev -p 127.0.0.1:55432:5432 postgres:17-alpine
docker exec agent-relay-pg psql -U postgres -c 'CREATE DATABASE relay_dev'

# 先构建前端，后端会将 web/dist 嵌进二进制。
npm ci --prefix web
npm run build --prefix web
cargo build --locked --manifest-path server/Cargo.toml

# 保留同一个本地密钥，不要在每次重启时重新生成。
export SECRET_KEY="$(openssl rand -hex 32)"
DATABASE_URL=postgres://postgres:dev@127.0.0.1:55432/relay_dev \
PUBLIC_URL=http://127.0.0.1:8080 PAGES_ORIGIN=http://localhost:8080 \
COOKIE_SECURE=0 UPLOAD_DIR="$PWD/.local/uploads" \
server/target/debug/relay
```

打开 <http://127.0.0.1:8080>。这里用 `localhost` 作为沙箱 HTML 的独立源。登录时必须使用与 `PUBLIC_URL` 完全一致的地址。

前端热更新运行 `npm run dev --prefix web`。后端改为 `PUBLIC_URL=http://localhost:5173`、`PAGES_ORIGIN=http://127.0.0.1:5173`，浏览器访问 <http://localhost:5173>。Vite 默认将 API 和 HTML 请求代理到 8080，可用 `TEAM_KANBAN_DEV_TARGET` 改后端地址。

### 验证

启动上述 PostgreSQL 容器后：

```bash
npm run check --prefix web
npm run build --prefix web
cargo test --locked --manifest-path server/Cargo.toml
cargo clippy --locked --manifest-path server/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path mcp/Cargo.toml
```

后端测试会创建独立测试库，数据库账号需有 `CREATEDB` 权限；用 `TEST_DATABASE_URL` 覆盖默认开发连接串。MCP 测试使用本地 mock 服务，live 测试仅在配置后执行。`scripts/e2e.sh` 串起临时数据库、真实服务、MCP 调用和浏览器测试，需要 `curl`、`jq`、PostgreSQL 和 Chromium headless shell；用 `CHROME` 指定浏览器路径。

## GitHub 构建、发布与部署

[部署说明](docs/deployment.md)列出了工作流、GitHub 配置、服务器准备和回滚步骤。推送 `v*` 版本标签后，自动执行 CI、发布 GHCR 服务端镜像，并将该镜像摘要部署到配置的生产服务器。CLI 安装包由独立工作流发布到 GitHub Releases；发版前需先配置 `production` 部署环境。

`main` 提交只运行 CI；手动构建镜像不部署，手动指定摘要的部署工作流仍可用于回滚。数据库凭据和应用密钥保存在服务器上。

## 代码结构

| 路径 | 内容 |
|---|---|
| `server/` | Rust/axum API、数据库迁移、内嵌前端和 Dockerfile |
| `web/` | React、TypeScript、Vite、Tailwind 和 OpenUI 组件 |
| `mcp/` | 本机 `tkanban` CLI、stdio MCP 与 QuickJS 校验 |
| `deploy/` | 使用预构建镜像的部署配置 |
| `.github/workflows/` | CI、镜像发布、CLI 发布及自动/手动部署 |
| `scripts/` | 部署和端到端测试辅助脚本 |
| `docs/` | 配置、部署、API 与设计文档 |
| `site/` | 独立产品站点资源 |

## 配置与运维要点

后端必填 `DATABASE_URL`、`PUBLIC_URL`、至少 32 字节且固定不变的 `SECRET_KEY`。生产环境还应设置独立 `PAGES_ORIGIN` 隔离沙箱 HTML。HTTPS 使用 `COOKIE_SECURE=1`；只有应用入口受可信反向代理保护时才开启 `TRUST_PROXY=1`。

PostgreSQL 数据和 `/data/uploads` 都要持久化。启动时自动运行数据库迁移，升级前应备份。通知与限流保存在进程内，一个数据库只运行一个应用实例。当前数据库客户端未启用 TLS，应通过可信私网连接数据库。

设置首个超管时，先注册账号，再将邮箱写入 `SUPERADMIN_EMAILS` 并重启应用。未配置 SMTP 时，普通邮件正文写入日志。邮箱申请通过但邮件未能发出时，审批页面仅显示一次专属链接，供管理者手动转发。

- [完整服务配置](docs/configuration.md)
- [部署与回滚](docs/deployment.md)
- [MCP 命令与工具](mcp/README.md)
- [API 契约](docs/api.md)
- [架构与权限设计](docs/design.md)
- [视觉规范](docs/design-system.md)

## 许可证

Copyright (c) 2026 Agentic Kanban Contributors

本项目基于 [AGPL-3.0-only](LICENSE) 许可证开源。
