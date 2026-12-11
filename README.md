# Agentic Kanban

English | [简体中文](README.zh-CN.md)

A shared workspace for teams and AI agents: manage boards, stories and bugs, publish interactive reports and forms, and bring responses back into your agent through MCP.

This repository contains the Team Kanban application and the `tkanban` CLI. The backend binary is still named `relay` for compatibility. Build and release automation runs on GitHub; no private network services are required to build the project.

## What you can do

- Organize work by organization, project and group, with member roles and invite links.
- Publish OpenUI pages or sandboxed HTML: reports, knowledge documents, diagrams, architecture pages, votes and forms.
- Share pages with external guests using expiring links with direct access, a password or email approval.
- Collect submissions, watch live results and export CSV; agents can wait for replies through MCP.
- Manage requirements and BUG / feedback separately, with configurable types and stages and a shared knowledge base.

Requirements (`/stories`) and BUG / feedback (`/bugs`) have separate navigation, lists and creation flows. Requirements include incident investigations and custom non-Bug types; Bug management retains severity, environment, source and defect status. Both use the shared item model and detail components, while requirements lists and statistics exclude Bugs. This business distinction is a core product boundary; see [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md) for maintenance guidelines.

Items use four states: `active`, `done`, `on_hold` and `rejected`. Claiming an item and moving it between stages are separate actions. The web UI and MCP support organization-level item types, project overrides and per-item stages; `tkanban` 2.6 adds `list_item_types`, `set_story_stage` and `update_story_stages`. The knowledge base supports OpenAI-compatible streaming responses, with automatic detection or an explicit streaming setting in the administrator settings.

Bugs now share the item detail page and comments, while legacy Bug URLs and API behavior remain compatible. In `tkanban` 2.8, claiming, pulling or selecting an item sets the repository’s current item. Later `publish_page` calls link to it automatically unless `story: "none"` is supplied. This local context lives in `.tkanban/current-story`; `.tkanban/` is excluded from Git and Docker build contexts.

Organization filters now isolate module data consistently. Page and list permissions use the same project-role rules; legacy `org` visibility remains accepted as project visibility. Message bots support WeCom and Feishu/Lark, including Feishu signing secrets and channel-specific rate limits. Bot URLs are unique across organizations. The refreshed interface improves contrast, touch targets and mobile dialogs; product and design references live in [PRODUCT.md](PRODUCT.md) and [DESIGN.md](DESIGN.md).

`tkanban` 2.9 can report model token usage on pages and items. It uses measured Claude Code usage when it can identify the local session, or an estimate if supplied. The knowledge base also supports adding entries from the browser and importing text from local files. The browser extracts the text and submits only the text in the editor.

`tkanban` 2.10.1 adds repository-level publishing defaults. Item attachments can use local storage or a configured S3-compatible backend, and images open in a preview within the item page.

In 2.12.1, a personal bot can connect to WeCom and Feishu/Lark at the same time. Each channel can have its own background permissions, and actions that need approval can be confirmed in chat. Administrators can save each group of system settings independently.

In 2.13.0, page managers can mention people and groups when publishing or updating a page. Recipients see mentions in their workbench, and page authors see notifications for new submissions. [Notification API](docs/api.md#718-工作台信息流与--提醒)

```text
AI agent → local tkanban MCP → Rust API + embedded React UI → PostgreSQL
                                   ↑
                        browsers and guest share links
```

## Start using it

### 1. Deploy or open your server + create a token

Use an existing Team Kanban instance (such as `https://dash.tkanban.com`) or deploy your own via [Deployment](docs/deployment.md) (`ghcr.io/longmon/tkanban`). Register or sign in, create an organization and project, and generate a Personal Access Token (PAT) at **Settings → Tokens** (`/settings/tokens`):

- `publish` — publish and update pages
- `read_responses` — collect votes and form submissions
- `manage` — create projects/groups and manage stories/bugs

### 2. Install `tkanban` CLI

Open **接入与安装** (`/install`) on your server for pre-filled commands, or choose any method below (replace `https://kanban.example.com` with your server URL):

**macOS / Linux (one-line installer):**

```bash
curl -fsSL https://kanban.example.com/install.sh | sh -s -- --server https://kanban.example.com
```

**Windows PowerShell (one-line installer):**

```powershell
& ([scriptblock]::Create((irm https://kanban.example.com/install.ps1))) -Server https://kanban.example.com
```

**GitHub Releases (prebuilt archive + SHA256 verification):**

Download the archive for your platform (`Linux x86_64/arm64`, `macOS Intel/Apple Silicon`, `Windows x86_64`) and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/longmon/tkanban/releases), verify the checksum, and place `tkanban` on your `PATH`:

```bash
# macOS / Linux checksum verification example
shasum -a 256 -c --ignore-missing SHA256SUMS.txt   # macOS (or: sha256sum -c --ignore-missing SHA256SUMS.txt on Linux)
```

**Cargo install from Git:**

```bash
cargo install --git https://github.com/longmon/tkanban team-kanban
```

**Build locally from source:**

```bash
cargo build --release --locked --manifest-path mcp/Cargo.toml
# Binary: mcp/target/release/tkanban
```

### 3. Add server profile

```bash
tkanban add work --url https://kanban.example.com --default
# Paste your PAT when prompted; it is verified before saving and never written to shell history.
tkanban test
```

### 4. Connect to your AI Agent

Register `tkanban mcp` as a stdio MCP server in your AI coding agent or IDE.

#### CLI one-command registration

1. **Claude Code**

```bash
claude mcp add team-kanban -s user -- tkanban mcp
```

2. **OpenAI Codex CLI**

```bash
codex mcp add team-kanban -- tkanban mcp
```

Or add to `~/.codex/config.toml` (recommended to set `tool_timeout_sec = 60` for `get_responses` long polling):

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

#### JSON `mcpServers` clients

Use this standard `mcpServers` block across desktop & IDE MCP clients:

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

> **Tip for GUI apps:** Desktop clients launched from Finder/Dock/Start Menu may not inherit your shell `PATH`. Replace `"tkanban"` with the full binary path from `command -v tkanban` (macOS/Linux, e.g. `/Users/<user>/.local/bin/tkanban`) or `where.exe tkanban` (Windows).

| Client | Configuration file path / location |
|---|---|
| **Cursor** | `~/.cursor/mcp.json` (global) or `.cursor/mcp.json` (project) |
| **Windsurf** | `~/.codeium/windsurf/mcp_config.json` |
| **Antigravity (AGY)** | `~/.gemini/antigravity/mcp_config.json` |
| **Claude Desktop** | macOS: `~/Library/Application Support/Claude/claude_desktop_config.json`<br>Windows: `%APPDATA%\Claude\claude_desktop_config.json` |
| **Cline / Roo Code** | VS Code extension MCP Settings (`cline_mcp_settings.json` / `mcp_settings.json`) |
| **Kimi Code / Other stdio MCP clients** | Standard `mcpServers` JSON config |

#### Other native formats

- **VS Code / GitHub Copilot** (`.vscode/mcp.json`):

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

- **OpenCode** (`opencode.json`):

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

#### Important configuration tips

- **Tool call timeout (`>= 60s`):** `get_responses` uses server long polling (up to 25 seconds per request). Ensure your MCP client tool timeout is greater than 25s (60s or higher recommended).
- **Windows path escaping:** The Windows installer places the binary at `C:\Users\<user>\AppData\Local\Programs\tkanban\tkanban.exe`. Escape backslashes in JSON (`"C:\\Users\\<user>\\AppData\\Local\\Programs\\tkanban\\tkanban.exe"`), use single quotes in TOML (`command = 'C:\Users\<user>\AppData\Local\Programs\tkanban\tkanban.exe'`), or use forward slashes (`/`).
- **Local / private servers behind a proxy (`NO_PROXY`):** If `tkanban test` returns `502` or times out for a LAN/intranet server, your system proxy is intercepting local traffic. Verify with `NO_PROXY=<host_or_ip> tkanban test`, then pass `NO_PROXY` in your MCP server config (e.g. `-e NO_PROXY=<host_or_ip>` for Claude Code, `"env": { "NO_PROXY": "<host_or_ip>" }` in JSON, or `env = { NO_PROXY = "<host_or_ip>" }` in Codex TOML). Restart your AI client after registering or upgrading.

Once connected, ask your agent, for example:

- “Publish this weekly report to the weekly project.”
- “Make a poll for the design group and collect the replies.”
- “Share this architecture diagram with an external reviewer for seven days.”

The agent calls `get_ui_guide` before writing pages, resolves a destination with `list_targets`, then calls `publish_page`. Read-only page types are `report`, `knowledge`, `flowchart` and `architecture`; `vote` collects responses with `get_responses`. Publishing requires `page_type` and the agent's `model` name. External viewers need `create_share_link` when they cannot access the page directly.

### CLI and profiles

```bash
tkanban list                   # Saved servers
tkanban targets                # Available organizations/projects/groups
tkanban default work           # Select a default server
tkanban rename work team       # Rename a saved profile
tkanban init                   # Set up publishing defaults for this repository
tkanban config                 # Show effective defaults and where they came from
tkanban update --check          # Check GitHub Releases
tkanban update                 # Verify checksum and upgrade
tkanban story use STORY-12      # Select this repository’s current item
tkanban story current           # Show it
tkanban story clear             # Clear it
tkanban --help
```

Profiles live in `$XDG_CONFIG_HOME/team-kanban/config.toml`, defaulting to `~/.config/team-kanban/config.toml`. Files contain tokens and should remain private. A profile can specify `org`, `project` and `groups`; explicit choices in the conversation take priority. Multiple choices without a default cause the agent to ask which destination to use.

### Project publishing defaults

Run `tkanban init` in a repository to create `.tkanban.toml` at its root. The project file can be committed with the server URL, organization, project, groups and publishing preferences. Keep tokens in local profiles. Running `tkanban init` from your home directory creates a user-level `tkanban.toml` in the Team Kanban config directory. Explicit CLI and MCP arguments take priority, followed by project defaults, user defaults and profile defaults. Use `tkanban config` or MCP's `get_project_config` to check effective values. A project file can default to project or group visibility. Request public visibility explicitly or set it in the user-level file.

Existing `TEAM_KANBAN_URL` / `TEAM_KANBAN_TOKEN` environment variables create an additional `env` profile. The option `--gitea` and environment variable `TKANBAN_GITEA` are retained as compatible names for overriding the release repository; their value can be a GitHub URL. Existing users with an old `update_repo` should change it to this repository to receive its releases.

### Chat bots

On Linux or macOS, run `tkanban im setup` in your project directory and follow the prompts to connect your personal bot. Its messages go directly to your computer. Set up an organization bot in your board's organization settings. Use separate credentials for the two bots. [Personal bot guide](docs/personal-im-bot.md) · [Organization bot guide](docs/chat-bot-setup.md)

The personal bot uses the official Claude CLI on your computer and is for its bound owner only. In the setup wizard's shared settings, choose between subscription login and an API key for background replies. Use an API key for unattended operation. [Authentication and usage guidance](docs/personal-im-bot.md#合规说明)

## Build and develop

Use a current stable Rust toolchain with a C compiler, Node.js 24 (matching CI), and PostgreSQL 17. Node.js 22.13 or later in the 22 series is also supported. Run commands from the repository root.

```bash
git clone https://github.com/longmon/tkanban.git
cd tkanban

# Local development database; credentials are for local development only.
docker run -d --name agent-relay-pg \
  -e POSTGRES_PASSWORD=dev -p 127.0.0.1:55432:5432 postgres:17-alpine
docker exec agent-relay-pg psql -U postgres -c 'CREATE DATABASE relay_dev'

# Build web assets before the server: web/dist is embedded in the Rust binary.
npm ci --prefix web
npm run build --prefix web
cargo build --locked --manifest-path server/Cargo.toml

# Save a stable local secret rather than regenerating it on every restart.
export SECRET_KEY="$(openssl rand -hex 32)"
DATABASE_URL=postgres://postgres:dev@127.0.0.1:55432/relay_dev \
PUBLIC_URL=http://127.0.0.1:8080 PAGES_ORIGIN=http://localhost:8080 \
COOKIE_SECURE=0 UPLOAD_DIR="$PWD/.local/uploads" \
server/target/debug/relay
```

Open <http://127.0.0.1:8080>. `localhost` is used as a different origin for sandboxed HTML. Visit the exact `PUBLIC_URL` when logging in.

For frontend hot reload, run `npm run dev --prefix web`. Set the backend's `PUBLIC_URL=http://localhost:5173` and `PAGES_ORIGIN=http://127.0.0.1:5173`, then open <http://localhost:5173>. Vite proxies API and HTML requests to port 8080; override the backend target with `TEAM_KANBAN_DEV_TARGET`.

### Tests

With the local PostgreSQL container running:

```bash
npm run check --prefix web
npm run build --prefix web
cargo test --locked --manifest-path server/Cargo.toml
cargo clippy --locked --manifest-path server/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path mcp/Cargo.toml
```

Server tests create isolated databases and require a PostgreSQL role with `CREATEDB`; override the default development connection with `TEST_DATABASE_URL`. MCP tests use local mock services; live tests run only when configured. `scripts/e2e.sh` drives a temporary database, the real server, MCP calls and a browser. It needs `curl`, `jq`, PostgreSQL access and a Chromium headless shell; set `CHROME` to the browser executable.

## Build, release and deploy with GitHub

See [Deployment](docs/deployment.md) for workflows, GitHub settings, server preparation and rollback. Pushing a `v*` version tag runs CI, publishes the server image to GHCR and automatically deploys its exact digest to your configured production server. CLI archives are published separately to GitHub Releases. Configure the `production` environment before releasing.

Pushes to `main` only run CI. A manual image build does not deploy; manual digest deployment remains available for rollback. Database credentials and application secrets stay on the deployment server.

## Repository layout

| Path | Purpose |
|---|---|
| `server/` | Rust/axum API, PostgreSQL migrations, embedded frontend and Dockerfile |
| `web/` | React, TypeScript, Vite, Tailwind and OpenUI components |
| `mcp/` | Local `tkanban` CLI and stdio MCP server; embedded QuickJS validation |
| `deploy/` | Configuration for deploying prebuilt images |
| `.github/workflows/` | CI, image publishing, CLI releases and automatic/manual deployment |
| `scripts/` | Deployment and end-to-end testing helpers |
| `docs/` | Configuration, deployment, API and design references |
| `site/` | Standalone product site assets |

## Configuration and operations

The required server settings are `DATABASE_URL`, `PUBLIC_URL` and a stable `SECRET_KEY` of at least 32 bytes. Production also needs a separate `PAGES_ORIGIN` for sandboxed HTML. Behind HTTPS use `COOKIE_SECURE=1`; enable `TRUST_PROXY=1` only when the application can be reached exclusively through your trusted reverse proxy.

Persist both PostgreSQL data and `/data/uploads`. Migrations run automatically at startup, so back up before upgrading. Run one application instance per database: notifications and rate limits are held in process. The current database client build does not enable TLS; use a trusted private database connection.

To bootstrap a super administrator, register the user, add their email to `SUPERADMIN_EMAILS`, and restart the application. Without SMTP, regular email content is logged. For approved share requests whose email could not be sent, the approval screen shows the recipient's link once for manual delivery.

- [Server configuration](docs/configuration.md)
- [Deployment and rollback](docs/deployment.md)
- [MCP commands and tools](mcp/README.md)
- [API contract](docs/api.md)
- [Architecture and permission model](docs/design.md)
- [Design system](docs/design-system.md)

## License

Copyright (c) 2026 Agentic Kanban Contributors

Licensed under the [AGPL-3.0-only](LICENSE) license.
