# Agentic Kanban

[English](README.md) | 简体中文

[官网](https://tkanban.com) · [GitHub Releases](https://github.com/longmon/tkanban/releases) · [AGPL-3.0-only](LICENSE)

面向团队与 AI Agent 的协作工作台：管理看板、需求与 Bug，让 Agent 发布交互式 OpenUI 报告、架构图、投票与任务树，并通过 MCP 将团队决策实时回传给 Agent。

本仓库包含 Team Kanban Web 应用与 `tkanban` CLI（`v2.17.0`）。为兼容已有部署，后端二进制仍叫 `relay`。构建和发布通过 GitHub Actions 完成，无需依赖私有内网服务。

<p align="center">
  <img src="docs/screenshots/mcp-workflow.gif" width="100%" alt="MCP 闭环工作流：Claude Code 通过 tkanban mcp 发布投票，团队在浏览器实时投票，结果经 get_responses 回传" />
</p>

<p align="center">
  <sub><strong>MCP 端到端闭环（13.5s）：</strong>1. 对话触发需求 → 2. Agent 调用 <code>get_ui_guide</code>、<code>list_targets</code> 与 <code>publish_page</code> 发布 → 3. 团队在浏览器实时投票拍板 → 4. <code>get_responses</code> 长轮询回传结果并生成任务树。</sub>
</p>

## 核心功能截图

### 项目文档中心（8+1 文档树）

<p align="center">
  <img src="docs/screenshots/01-documents-hub.png" width="100%" alt="项目文档中心：V2-1 两级导航、悬浮毛玻璃侧岛、8+1 项目文档目录树与任务树进度卡" />
</p>

<sub>V2-1 两级「工作区 → 项目」架构，搭配悬浮毛玻璃侧岛、8 大文档子类与 AI 提炼知识库、任务树进度卡，以及投票/表单/接口/知识文档聚合视图。</sub>

### Agent 交互式报告（亮 / 暗双主题）

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/02-interactive-report.png" width="100%" alt="浅色模式下的 OpenUI 交互式性能报告" /><br />
      <sub><strong>浅色模式（Sunlit Studio Canvas）</strong> — Agent 发布的 OpenUI 报告，包含 KPI 指标卡、月度分组柱状图、占比环形图、分位延迟表、收藏与 <code>@</code> 提醒，页面信息栏默认折叠。</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/10-dark-mode.png" width="100%" alt="深色模式下的 OpenUI 交互式性能报告" /><br />
      <sub><strong>深色模式（Sunlit Studio Canvas Dark）</strong> — 同一份交互式报告在深色主题下的效果，图表、表格与表面层级均保持清晰对比度。</sub>
    </td>
  </tr>
</table>

### 层级任务树与评审工作流

<p align="center">
  <img src="docs/screenshots/05-task-tree.png" width="100%" alt="层级任务树与评审工作流：里程碑、子任务、完成进度条、待我评审筛选、完成说明与 CI 证据链接" />
</p>

<sub>支持里程碑与子任务拆解、完成进度条、待评审筛选、发布者评审与一键直接完成，以及完成说明和 CI 证据链接。</sub>

### 架构图与实时投票结果

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/03-architecture-diagram.png" width="100%" alt="Mermaid 实时渲染的系统架构图，支持分区子图与放大查看" /><br />
      <sub><strong>系统架构图与流程图</strong> — Mermaid 实时渲染，支持分区子图与放大查看。</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/04-vote-results.png" width="100%" alt="团队投票实时结果页：SSE 实时更新、选项占比条、成员理由明细、CSV 导出与 Zen 侧栏收折" /><br />
      <sub><strong>团队投票与实时结果</strong> — SSE 实时更新、选项占比条、成员理由明细、CSV 导出与 Zen 侧栏收折。</sub>
    </td>
  </tr>
</table>

### 需求与 BUG / 反馈严格分治

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/06-stories.png" width="100%" alt="需求管理独立入口 /stories，严格排除 Bug" /><br />
      <sub><strong>需求管理（<code>/stories</code>）</strong> — 严格排除 Bug，支持需求、异常排查与自定义类型，提供阶段进度点、优先级、成员/群组指派与收藏。</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/07-bugs.png" width="100%" alt="BUG / 反馈独立入口 /bugs，含状态统计卡、严重程度、Git 分支与 Commit 信息、外部 MCP/API 反馈筛选" /><br />
      <sub><strong>BUG / 反馈（<code>/bugs</code>）</strong> — 独立缺陷工作区，包含顶部状态统计卡、严重程度分级、Git 分支/Commit 环境信息与外部 MCP/API 反馈筛选。</sub>
    </td>
  </tr>
</table>

### AI 提炼知识库与数据统计

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/08-knowledge-base.png" width="100%" alt="AI 提炼知识库：事实要点卡片、来源类型筛选与关键词搜索" /><br />
      <sub><strong>AI 提炼知识库</strong> — 事实要点卡片支持按来源（需求、Bug、文档、成员提交）筛选与关键词搜索，支持网页新建与本地文件导入文本。</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/09-stats.png" width="100%" alt="个人与项目数据统计：发布量、回复数、投票参与率、文档类型分布与按周趋势图" /><br />
      <sub><strong>项目与个人数据统计</strong> — 汇总发布量、回复数、投票参与率、按文档类型分布与按周趋势图，需求与 Bug 分口径统计。</sub>
    </td>
  </tr>
</table>

## 核心能力架构

### 1. 两级组织结构与 8+1 文档中心

- **工作区 → 项目层级：** 按组织、项目、群组管理协作，支持成员角色、邀请链接与一致的组织级数据隔离。单页与列表采用相同的项目权限规则；旧 `org` 可见性仍兼容接受，行为等同项目可见。
- **规范化路径与阅读体验：** 路由统一使用工作区与项目前缀（`/{org}/{project}/{id}`、`/{org}/{project}`、`/{org}/{project}/kb/{kb_id}`），同时兼容旧链接；页面信息栏默认折叠（`v2.16.0`），聚焦正文内容。
- **8+1 文档分类与 OpenUI 页面：** 可发布 OpenUI 组件或沙箱 HTML，覆盖报告、流程图/架构图、知识文档、接口文档、投票、表单、任务树、已归档与 AI 提炼知识库。
- **批量管理、跨区转移与个人收藏：** 支持项目、看板文档与知识库的批量操作及跨项目/跨工作区转移；个人收藏夹（`/favorites`，`v2.15.0`）统一收藏文档、需求与 Bug。
- **Sunlit Studio Canvas 与 Logo G：** 适配亮/暗双主题（`#4a5cf0` 长春花靛蓝、Double-Bezel 卡片、悬浮毛玻璃侧岛），配备 CSP 安全的 SVG/PNG/ICO/touch Logo G 图标，并优化对比度、触控热区与手机弹窗；详见 [PRODUCT.md](PRODUCT.md) 与 [DESIGN.md](DESIGN.md)。
- **外部分享与结果收集：** 通过带有效期的临时链接分享给外部用户（支持直接访问、密码访问或邮箱申请审批），实时查看 SSE 提交结果并导出 CSV。

### 2. MCP 双向协同与任务树工作流

- **发布与回传闭环：** Agent 写作前先调 `get_ui_guide`，通过 `list_targets` 确认目标位置，调用 `publish_page` 发布，再经 `get_responses` 长轮询等待团队回复。
- **任务树评审与直接完成：** 拆解里程碑与子任务并实时跟踪进度；任务树发布者可直接评审与一键完成任务（`v2.14.1`），附带完成说明与证据链接。
- **`@` 提醒与工作台动态：** 发布或更新页面时可 `@` 成员和群组（`v2.13.0`）。接收人在工作台查看提醒，发布者也能看到页面的新提交。[提醒接口说明](docs/api.md#718-工作台信息流与--提醒)
- **仓库当前事项与 Token 记录：** 认领、拉取或选定事项后自动写入 `.tkanban/current-story`（`tkanban` `2.8+`），后续 `publish_page` 自动关联它，传 `story: "none"` 可跳过（`.tkanban/` 已排除在 Git 与 Docker 构建上下文之外）。`tkanban` `2.9+` 支持记录模型名与 token 消耗（可识别本地 Claude Code 会话时优先用实测值，否则用估算值）。

### 3. 需求管理与 BUG / 反馈严格分治

需求管理（`/stories`）与 BUG / 反馈（`/bugs`）拥有独立入口、列表、统计口径与新建流程。需求侧包含异常排查与自定义非 Bug 类型，Bug 侧保留严重程度、环境、来源与缺陷处理状态。两者共享统一事项底层、阶段、附件、评论及详情组件，而需求列表和统计严格排除 Bug。这一业务边界是本项目的核心产品约定，协作与维护规范见 [AGENTS.md](AGENTS.md) 与 [CONTRIBUTING.md](CONTRIBUTING.md)。

- **四态、自定义类型与阶段：** 事项分为 `active`（进行中）、`done`（已完成）、`on_hold`（已搁置）、`rejected`（已驳回）四态，认领与阶段切换分别记录。网页与 MCP 支持组织级事项类型、项目覆盖和单个事项阶段配置（`tkanban` `2.6` 新增 `list_item_types`、`set_story_stage`、`update_story_stages`）。
- **环境关联与向后兼容：** 通过 MCP 提交的 Bug 可自动携带 Git 分支与 Commit 信息；旧 `/bugs/:id` 链接、Bug API 及 MCP/CLI 行为保持兼容。

### 4. AI 知识库、消息机器人与企业运维

- **AI 提炼知识库：** 同时支持 Anthropic Messages API（`/v1/messages`）与 OpenAI 兼容 Chat Completions（`/v1/chat/completions`，管理后台可配置 `auto` / `on` / `off` 流式策略）。也支持在网页直接添加条目或从本地文件提取文字导入编辑器。
- **企业微信与飞书 / Lark 机器人：** 组织机器人支持企业微信和飞书/Lark（含飞书签名密钥、按通道限速、机器人链接跨组织唯一）。个人机器人（`2.12.1+`）可同时连接双通道，各自配置后台权限并通过 IM 卡片审批。
- **附件与 S3/R2 SigV4 存储：** 事项附件支持本地磁盘或 S3 兼容 / Cloudflare R2 对象存储，采用 SigV4 请求头签名并透出可排查错误（`v2.15.0`），图片支持在详情页内预览。
- **超管存储管理（`v2.17.0`）：** 访问 `/admin?tab=storage` 查看存储容量与 9 张核心大表统计、永久清理已删除页面、管理上传文件，以及扫描/清理孤儿文件（写审计日志并并发清理物理文件）。系统设置也支持按分组独立保存。

```text
AI Agent → 本机 tkanban MCP → Rust API + 内嵌 React 页面 → PostgreSQL
                                    ↑
                              浏览器与外部分享链接
```

## 开始使用

### 最快上手：直接发给 AI Agent 一键部署服务端与安装客户端

把下面任意一段提示语直接发给 Claude Code、Codex CLI、Gemini CLI 或其他 AI 编程 Agent。使用客户端提示语时，请将 `https://kanban.example.com` 替换为你的自建看板地址。

#### ① 用 AI 部署服务端提示语

```text
请帮我按 https://github.com/longmon/tkanban 官方部署文件（deploy/compose.yml 和 deploy/.env.example），使用 Docker Compose 部署 Agentic Kanban（Team Kanban）服务端。按顺序执行，不要跳过任何安全检查：

1. 先向我确认以下参数：
   - 部署目录（默认 /opt/tkanban）
   - 主域名 PUBLIC_URL（如 https://kanban.example.com）
   - 独立沙箱域名 PAGES_ORIGIN（如 https://pages.example.com）
   - 部署形态：公网 HTTPS 反向代理（Caddy / Nginx）还是内网 HTTP 直连
2. 检查环境依赖：Docker Engine、Docker Compose v2、openssl、curl；缺什么先告诉我再继续。
3. 获取配置：从 https://github.com/longmon/tkanban 拉取 deploy/compose.yml 和 deploy/.env.example 到部署目录。如果 .env 已存在，绝不覆盖；任何情况下都绝不执行 `docker compose down -v`。
4. 首次安装写入 .env：
   - 用 `openssl rand -hex 24` 生成 PG_PASSWORD、用 `openssl rand -hex 32` 生成 SECRET_KEY，写入 .env 并执行 `chmod 600 .env`（不要在对话中打印这两个密钥）。
   - 配置 KANBAN_IMAGE=ghcr.io/longmon/tkanban:latest（或我指定的版本标签 / @sha256:... 摘要），以及 PUBLIC_URL 和 PAGES_ORIGIN。
   - 若为公网 HTTPS 反代：保持 BIND_HOST=127.0.0.1、COOKIE_SECURE=1、TRUST_PROXY=1，并给出将 PUBLIC_URL -> 127.0.0.1:8080、PAGES_ORIGIN -> 127.0.0.1:8081 的反代示例（保留 Host 头并由反代覆盖 X-Forwarded-For）。
   - 若为内网 HTTP 直连：设 BIND_HOST=0.0.0.0、COOKIE_SECURE=0、TRUST_PROXY=0。
5. 启动并验证：
   - 执行：docker compose -f compose.yml config --quiet && docker compose -f compose.yml pull && docker compose -f compose.yml up -d --no-build --wait --wait-timeout 180
   - 用 `curl -sf http://127.0.0.1:8080/openui/prompt.md` 验证服务就绪。
6. 引导初始化超级管理员：
   - 临时将 .env 设为 `ALLOW_SIGNUP=1`（如需生效先执行 `docker compose -f compose.yml up -d --no-deps --wait mcp-server`），让我在浏览器注册首个账号。
   - 我提供注册邮箱后，将其写入 SUPERADMIN_EMAILS（如无需开放注册可改回 ALLOW_SIGNUP=0），然后执行 `docker compose -f compose.yml up -d --no-deps --wait mcp-server` 重建生效。
7. 最后提醒我妥善备份 .env（保持 PG_PASSWORD 与 SECRET_KEY 不变），并提示我参考 docs/deployment.md 了解基于 GHCR digest 的自动升级与备份回滚流程。
```

#### ② 用 AI 安装 / 升级客户端提示语

```text
请帮我安装或升级 tkanban（Team Kanban 的本机命令行 + MCP 程序），并接入看板 https://kanban.example.com。按顺序做，每步做完再做下一步。只用下面给出的地址下载预编译包，不要从源码编译（不要 cargo install），不要换成别的域名或下载源；地址是内网 IP 时不要走代理（curl 加 --noproxy '*'）。

1. 查最新版本：请求 https://api.github.com/repos/longmon/tkanban/releases/latest，取返回 JSON 里的 tag_name（形如 v2.17.0）。本机已装的话运行 `tkanban --version` 对比，版本一致就直接跳到第 5 步；版本较旧且 `tkanban --help` 里有 update 命令时，直接运行 `tkanban update -y`（它会下载本机平台的包、校验 SHA256 并替换当前程序），成功后跳到第 4 步。
2. 下载：先取 https://github.com/longmon/tkanban/releases/download/<标签>/SHA256SUMS.txt，按本机系统和 CPU 从里面选包（macOS Apple 芯片选 aarch64-apple-darwin，macOS Intel 选 x86_64-apple-darwin，Linux 选 x86_64-unknown-linux-musl 或 aarch64-unknown-linux-musl，Windows 选名字带 windows 的 .zip），再下载 https://github.com/longmon/tkanban/releases/download/<标签>/<包名>，核对 SHA256 与清单一致。
3. 安装：解压得到 tkanban（Windows 为 tkanban.exe）。已装过就替换 `command -v tkanban` 指向的那个文件：必须先删除旧文件、再把新文件放到同一路径（或用 mv 替换），不要用 cp 原地覆盖——macOS 上原地覆盖会让程序一启动就被系统强制结束（没有任何输出，退出码 137）；没装过就放到 ~/.local/bin（不在 PATH 里就告诉我怎么加）。macOS 上再执行 `xattr -d com.apple.quarantine <路径>`（提示没有这个属性可忽略）。
4. 验证：`tkanban --version` 输出的版本应与第 1 步的标签一致。
5. 接入（已接入就跳过）：运行 `tkanban list`，如果没有指向 https://kanban.example.com 的服务器，请让我自己在终端执行 `tkanban add team-kanban --url https://kanban.example.com --default` 并粘贴令牌——不要替我输入令牌，也不要把令牌写进命令行或文件。然后按我当前使用的 AI 客户端注册 stdio MCP 服务（命令为 tkanban 绝对路径，参数 mcp，工具超时建议设 >= 60s 以覆盖 get_responses 长轮询）：
   - Claude Code：`claude mcp add team-kanban -s user -- "$(command -v tkanban)" mcp`
   - OpenAI Codex CLI：`codex mcp add team-kanban -- "$(command -v tkanban)" mcp`（或写入 ~/.codex/config.toml 的 [mcp_servers.team-kanban]，设 `tool_timeout_sec = 60`）
   - Gemini CLI：`gemini mcp add -s user team-kanban "$(command -v tkanban)" mcp`
   - Cursor / Windsurf / Antigravity / Claude Desktop / Cline / Roo Code / Kimi Code：写入对应配置文件的 mcpServers.team-kanban（command 为 tkanban 绝对路径，args 为 ["mcp"]）
   - VS Code / GitHub Copilot（.vscode/mcp.json）：写入 servers.team-kanban（type: "stdio", command, args: ["mcp"]）；OpenCode（opencode.json）：写入 mcp.team-kanban（type: "local", command: ["<tkanban路径>", "mcp"], enabled: true）
6. 最后运行 `tkanban test` 确认连通。如果看板是内网地址而测试报 502 或连不上，多半是请求走了本机代理：在命令前加 `NO_PROXY=<看板的主机或 IP>` 再试；确认是这个原因后，注册 MCP 时也带上它（Claude Code 加 `-e NO_PROXY=<看板的主机或 IP>`，JSON/TOML 配置写入 env.NO_PROXY）。全部完成后提醒我重启 AI 客户端（重启后新版本的工具才会生效）。
```

如果想手动逐步配置，请按下面 4 步操作。

### 1. 部署或打开看板并创建令牌

按[部署说明](docs/deployment.md)基于 `ghcr.io/longmon/tkanban` 部署自建 Team Kanban 实例。注册登录后创建组织与项目，并前往「设置 → 令牌」（`/settings/tokens`）创建个人访问令牌（PAT）：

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
