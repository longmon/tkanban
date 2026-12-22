# Agentic Kanban

English | [简体中文](README.zh-CN.md)

[Website](https://tkanban.com) · [GitHub Releases](https://github.com/longmon/tkanban/releases) · [AGPL-3.0-only](LICENSE)

A shared workspace for teams and AI agents: manage boards, requirements and bugs, publish interactive OpenUI reports, diagrams, votes and task trees, and bring team decisions back into your agent through MCP.

This repository contains the Team Kanban web application and the `tkanban` CLI (`v2.17.0`). For compatibility with existing deployments, the backend binary is still named `relay`. Build and release automation runs on GitHub Actions; no private network services are required to build the project.

<p align="center">
  <img src="docs/screenshots/mcp-workflow.gif" width="100%" alt="MCP closed-loop workflow: Claude Code publishes a poll via tkanban mcp, teammates vote in Team Kanban, and results return via get_responses" />
</p>

<p align="center">
  <sub><strong>End-to-end MCP loop (13.5s):</strong> 1. Prompt in chat → 2. Agent calls <code>get_ui_guide</code>, <code>list_targets</code> &amp; <code>publish_page</code> → 3. Team votes live in Team Kanban → 4. <code>get_responses</code> long-polls results back to generate a task tree.</sub>
</p>

## Feature Screenshots

### Project Documents Hub (8+1 Document Tree)

<p align="center">
  <img src="docs/screenshots/01-documents-hub.png" width="100%" alt="Project Documents Hub showing V2-1 two-tier workspace-project navigation, floating studio island sidebar, 8+1 document categories, and task tree progress card" />
</p>

<sub>V2-1 two-tier workspace → project architecture with a floating frosted sidebar island, 8 document subcategories plus the AI-distilled knowledge base, task tree progress card, and aggregated cards for votes, forms, API specs and knowledge docs.</sub>

### Interactive Reports — Light & Dark Modes

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/02-interactive-report.png" width="100%" alt="OpenUI interactive performance report in Sunlit Studio Canvas light mode" /><br />
      <sub><strong>Light Mode (Sunlit Studio Canvas)</strong> — Agent-published OpenUI report with KPI cards, monthly grouped bar chart, channel share donut chart, percentile latency table, favorites, <code>@</code> mentions and page info collapsed by default.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/10-dark-mode.png" width="100%" alt="OpenUI interactive performance report in Sunlit Studio Canvas dark mode" /><br />
      <sub><strong>Dark Mode (Sunlit Studio Canvas Dark)</strong> — The exact same interactive report rendered in dark theme with calibrated contrast for charts, tables and surface hierarchy.</sub>
    </td>
  </tr>
</table>

### Hierarchical Task Tree & Review Workflow

<p align="center">
  <img src="docs/screenshots/05-task-tree.png" width="100%" alt="Hierarchical task tree with milestones, subtasks, completion progress bar, pending review filter, completion notes, and CI evidence links" />
</p>

<sub>Milestones and subtasks with completion progress bars, pending-review filters, publisher review and direct-complete actions, completion summaries and CI evidence links.</sub>

### Architecture Diagrams & Live Vote Results

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/03-architecture-diagram.png" width="100%" alt="System architecture diagram rendered with Mermaid subgraphs and zoom preview" /><br />
      <sub><strong>Architecture &amp; Flowcharts</strong> — Live Mermaid rendering with grouped subgraphs and full-screen zoom preview.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/04-vote-results.png" width="100%" alt="Team vote results with live SSE updates, option share bars, rationale breakdown, CSV export, and collapsed Zen sidebar" /><br />
      <sub><strong>Team Voting &amp; Live Results</strong> — Real-time SSE updates, option share bars, member rationale breakdown, CSV export and a collapsed Zen sidebar.</sub>
    </td>
  </tr>
</table>

### Separate Requirements & BUG / Feedback Management

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/06-stories.png" width="100%" alt="Requirements management page at /stories strictly excluding Bugs" /><br />
      <sub><strong>Requirements (<code>/stories</code>)</strong> — Strictly excludes Bugs. Supports requirements, incident investigations and custom types with stage progress dots, priority, member/group assignees and favorites.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/07-bugs.png" width="100%" alt="BUG / Feedback management page at /bugs with status cards, severity tiers, Git metadata, and MCP/API feedback filter" /><br />
      <sub><strong>BUG / Feedback (<code>/bugs</code>)</strong> — Dedicated defect workspace with status summary cards, severity tiers, Git branch/commit metadata and an external MCP/API feedback filter.</sub>
    </td>
  </tr>
</table>

### AI Knowledge Base & Analytics

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/08-knowledge-base.png" width="100%" alt="AI-distilled knowledge base with fact cards, source-type filters, and keyword search" /><br />
      <sub><strong>AI Knowledge Base</strong> — Distilled fact cards filtered by source (story, Bug, document, member submission) with keyword search, web editing and local file text import.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/09-stats.png" width="100%" alt="Personal and project analytics showing published pages, replies, vote participation, type distribution, and weekly trends" /><br />
      <sub><strong>Personal &amp; System Analytics</strong> — Tracks published pages, replies, vote participation rate, breakdown by document type and weekly trends, keeping story and Bug metrics separate.</sub>
    </td>
  </tr>
</table>

## Core Capabilities

### 1. Two-Tier Structure & 8+1 Documents Hub

- **Workspace → Project hierarchy:** Organize work by organization, project and group with member roles, invite links and consistent organization-level isolation. Page and list permissions share the same project-role rules; legacy `org` visibility remains accepted as project visibility.
- **Canonical URLs & navigation:** Routes use workspace and project prefixes (`/{org}/{project}/{id}`, `/{org}/{project}`, `/{org}/{project}/kb/{kb_id}`), while legacy links stay compatible. Page info panels collapse by default (`v2.16.0`) to keep reading focused.
- **8+1 document categories & OpenUI pages:** Publish OpenUI components or sandboxed HTML across reports, flowcharts/architecture diagrams, knowledge docs, API specs, votes, forms, task trees and archived pages, plus the project knowledge base.
- **Batch management, transfer & favorites:** Perform batch actions and transfer projects, boards or knowledge entries across projects and workspaces. Personal favorites (`/favorites`, `v2.15.0`) bookmark documents, requirements and bugs in one place.
- **Sunlit Studio Canvas & Logo G:** Calibrated light and dark themes (`#4a5cf0` periwinkle indigo, Double-Bezel surfaces, floating studio island) with CSP-safe SVG/PNG/ICO/touch Logo G icons, improved contrast, touch targets and mobile dialogs. See [PRODUCT.md](PRODUCT.md) and [DESIGN.md](DESIGN.md).
- **External guest sharing:** Share pages via expiring links with direct access, a password or email approval; collect submissions, watch live SSE results and export CSV.

### 2. MCP Two-Way Collaboration & Task Trees

- **Closed-loop publishing:** Agents call `get_ui_guide` before authoring, resolve destinations with `list_targets`, publish with `publish_page`, and wait for replies via `get_responses` long polling.
- **Task tree review workflow:** Break work into milestones and subtasks with progress tracking. Task tree publishers can review submissions and mark tasks done directly (`v2.14.1`), with completion notes and evidence links.
- **`@` mentions & workbench feed:** Mention people and groups when publishing or updating pages (`v2.13.0`). Recipients see mentions in their workbench, and page authors receive new submission notifications. [Notification API](docs/api.md#718-工作台信息流与--提醒)
- **Repository context & token accounting:** Claiming, pulling or selecting an item sets `.tkanban/current-story` (`tkanban` `2.8+`), so subsequent `publish_page` calls link to it automatically unless `story: "none"` is supplied (`.tkanban/` is excluded from Git and Docker build contexts). `tkanban` `2.9+` records model names and token usage (measured Claude Code session usage when detectable, or supplied estimates).

### 3. Strict Separation of Requirements & BUG / Feedback

Requirements (`/stories`) and BUG / feedback (`/bugs`) have separate navigation, lists, statistics and creation flows. Requirements include incident investigations and custom non-Bug types; Bug management retains severity, environment, source and defect status. Both reuse the shared item model, stage system, attachments, comments and detail components, while requirement lists and statistics strictly exclude Bugs. This business distinction is a core product boundary; see [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md) for maintenance guidelines.

- **States, types & stages:** Items use four states — `active`, `done`, `on_hold` and `rejected` — and claiming is separate from moving between stages. Web UI and MCP support organization-level item types, project overrides and per-item stages (`list_item_types`, `set_story_stage`, `update_story_stages` added in `tkanban` `2.6`).
- **Context & compatibility:** Bugs created via MCP capture Git branch and commit metadata when available. Legacy `/bugs/:id` links, Bug APIs and MCP/CLI behavior remain compatible.

### 4. AI Knowledge Base, Chat Bots & Enterprise Operations

- **AI-distilled knowledge base:** Supports both the Anthropic Messages API (`/v1/messages`) and OpenAI-compatible Chat Completions (`/v1/chat/completions`, with `auto` / `on` / `off` streaming detection in administrator settings). Team members can also add entries directly in the browser or import text extracted locally from files.
- **WeCom & Feishu/Lark bots:** Organization bots support WeCom and Feishu/Lark with signing secrets, channel-specific rate limits and cross-org unique bot URLs. Personal bots (`2.12.1+`) can connect to both WeCom and Feishu/Lark simultaneously, with independent background permissions and IM card approvals.
- **Attachments & S3/R2 SigV4 storage:** Item attachments support local disk storage or S3-compatible / Cloudflare R2 backends using SigV4 header signing with actionable error reporting (`v2.15.0`); images preview inline inside item details.
- **Super-admin storage management (`v2.17.0`):** Visit `/admin?tab=storage` to inspect storage capacity and 9 core table statistics, permanently purge soft-deleted pages, manage uploaded files, and scan/clean orphan objects with audit logging and concurrent physical deletion. System settings are also grouped so administrators can save each section independently.

```text
AI agent → local tkanban MCP → Rust API + embedded React UI → PostgreSQL
                                   ↑
                        browsers and guest share links
```

## Start using it

### Quickest way: Let your AI Agent deploy & install

Paste either prompt below directly into Claude Code, Codex CLI, Gemini CLI, or your AI coding agent. For the client prompt, replace `https://kanban.example.com` with your self-hosted server URL.

#### 1. Deploy Server Prompt

```text
Please help me deploy the Agentic Kanban (Team Kanban) server with Docker Compose using the official configuration from https://github.com/longmon/tkanban (deploy/compose.yml and deploy/.env.example). Follow these steps in order and do not skip safety checks:

1. Confirm parameters with me first:
   - Deployment directory (default: /opt/tkanban)
   - Primary URL PUBLIC_URL (e.g. https://kanban.example.com)
   - Separate sandbox origin PAGES_ORIGIN (e.g. https://pages.example.com)
   - Network mode: public HTTPS behind a reverse proxy (Caddy / Nginx) OR private LAN HTTP direct access
2. Check prerequisites: Docker Engine, Docker Compose v2, openssl, and curl. Tell me if anything is missing before continuing.
3. Prepare files: fetch deploy/compose.yml and deploy/.env.example from https://github.com/longmon/tkanban into the deployment directory. If .env already exists, NEVER overwrite it. NEVER run `docker compose down -v`.
4. Configure .env (first install only):
   - Generate PG_PASSWORD with `openssl rand -hex 24` and SECRET_KEY with `openssl rand -hex 32`. Write them into .env and run `chmod 600 .env`. Do NOT print either secret in chat.
   - Set KANBAN_IMAGE=ghcr.io/longmon/tkanban:latest (or a specific release tag / @sha256:... digest I provide), plus PUBLIC_URL and PAGES_ORIGIN.
   - For public HTTPS reverse proxy: keep BIND_HOST=127.0.0.1, COOKIE_SECURE=1, TRUST_PROXY=1, and show me the reverse proxy rules forwarding PUBLIC_URL -> 127.0.0.1:8080 and PAGES_ORIGIN -> 127.0.0.1:8081 (preserving Host and overwriting X-Forwarded-For).
   - For private LAN HTTP direct access: set BIND_HOST=0.0.0.0, COOKIE_SECURE=0, TRUST_PROXY=0.
5. Start and verify:
   - Run: docker compose -f compose.yml config --quiet && docker compose -f compose.yml pull && docker compose -f compose.yml up -d --no-build --wait --wait-timeout 180
   - Verify readiness with: curl -sf http://127.0.0.1:8080/openui/prompt.md
6. Bootstrap the first super administrator:
   - Temporarily set ALLOW_SIGNUP=1 in .env and run `docker compose -f compose.yml up -d --no-deps --wait mcp-server` if needed, then ask me to register the first account in the browser.
   - After I give you the registered email, add it to SUPERADMIN_EMAILS (and set ALLOW_SIGNUP=0 if I want signup closed), then run `docker compose -f compose.yml up -d --no-deps --wait mcp-server` to apply.
7. Remind me to back up .env (keep PG_PASSWORD and SECRET_KEY stable) and point me to docs/deployment.md for automated GHCR digest upgrades and backups.
```

#### 2. Install / Upgrade Client Prompt

```text
Please help me install or upgrade tkanban (the local Team Kanban CLI + stdio MCP server) and connect it to https://kanban.example.com. Follow these steps in order. Download prebuilt binaries ONLY from the official GitHub URLs below — do NOT compile from source (no cargo install) and do NOT switch domains or mirrors. For private LAN IPs, bypass proxies (add --noproxy '*' to curl).

1. Check latest version: fetch https://api.github.com/repos/longmon/tkanban/releases/latest and read tag_name (e.g. v2.17.0). If tkanban is already installed, run `tkanban --version` to compare; if it already matches, skip to Step 5. If it is older and `tkanban --help` includes `update`, run `tkanban update -y` (downloads the matching archive, verifies SHA256, and replaces the binary) and skip to Step 4.
2. Download: fetch https://github.com/longmon/tkanban/releases/download/<tag>/SHA256SUMS.txt, pick the archive matching this OS/CPU (macOS Apple Silicon: aarch64-apple-darwin, macOS Intel: x86_64-apple-darwin, Linux: x86_64-unknown-linux-musl or aarch64-unknown-linux-musl, Windows: the windows .zip), download https://github.com/longmon/tkanban/releases/download/<tag>/<archive>, and verify its SHA256 checksum matches SHA256SUMS.txt.
3. Install: extract tkanban (tkanban.exe on Windows). If already installed, replace the file returned by `command -v tkanban` by removing the old file first and then moving the new file into place (or using `mv`) — do NOT overwrite in place with `cp` (on macOS, in-place overwrite causes the binary to be killed with exit code 137). If not installed, place it in ~/.local/bin (and tell me how to add it to PATH if needed). On macOS, run `xattr -d com.apple.quarantine <path>` (ignore if the attribute is absent).
4. Verify: confirm `tkanban --version` matches <tag> from Step 1.
5. Connect (skip if already configured): run `tkanban list`. If https://kanban.example.com is not listed, ask me to run `tkanban add team-kanban --url https://kanban.example.com --default` myself in the terminal and paste my PAT — do NOT enter my token for me and do NOT write tokens into shell commands or files. Then register the stdio MCP server for my current AI client using the absolute path to tkanban and tool timeout >= 60s (for get_responses long polling):
   - Claude Code: `claude mcp add team-kanban -s user -- "$(command -v tkanban)" mcp`
   - OpenAI Codex CLI: `codex mcp add team-kanban -- "$(command -v tkanban)" mcp` (or add `[mcp_servers.team-kanban]` to ~/.codex/config.toml with `tool_timeout_sec = 60`)
   - Gemini CLI: `gemini mcp add -s user team-kanban "$(command -v tkanban)" mcp`
   - Cursor / Windsurf / Antigravity / Claude Desktop / Cline / Roo Code / Kimi Code: add `mcpServers.team-kanban` (`command` = absolute path, `args` = `["mcp"]`) in the client's config file
   - VS Code / GitHub Copilot (.vscode/mcp.json): add `servers.team-kanban` (`type: "stdio"`, `command`, `args: ["mcp"]`); OpenCode (opencode.json): add `mcp.team-kanban` (`type: "local"`, `command: ["<tkanban-path>", "mcp"]`, `enabled: true`)
6. Run `tkanban test` to verify connectivity. If a private/LAN URL fails with 502 or timeout, retry with `NO_PROXY=<host_or_ip> tkanban test`; once confirmed, pass NO_PROXY in the MCP config too (`-e NO_PROXY=<host_or_ip>` for Claude Code, or `env.NO_PROXY` in JSON/TOML). Finally, remind me to restart my AI client so the new/updated tools take effect.
```

Prefer manual setup? Follow the four steps below.

### 1. Deploy or open your server + create a token

Deploy your own Team Kanban instance via [Deployment](docs/deployment.md) (`ghcr.io/longmon/tkanban`). Register or sign in, create an organization and project, and generate a Personal Access Token (PAT) at **Settings → Tokens** (`/settings/tokens`):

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
