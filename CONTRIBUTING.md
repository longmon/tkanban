# Contributing to Agentic Kanban

Thank you for contributing to Agentic Kanban!

## Prerequisites

To build and test the full stack locally, install:

- **Rust** (current stable toolchain with a C compiler)
- **Node.js 24** (matching CI; Node.js 22.13+ is also supported) and **npm**
- **PostgreSQL 17** (for example via `postgres:17-alpine` in Docker)

## Local Development Setup

Run all commands from the repository root:

```bash
# 1. Start a local PostgreSQL 17 instance (development credentials only)
docker run -d --name agent-relay-pg \
  -e POSTGRES_PASSWORD=dev -p 127.0.0.1:55432:5432 postgres:17-alpine
docker exec agent-relay-pg psql -U postgres -c 'CREATE DATABASE relay_dev'

# 2. Build frontend assets (embedded into the Rust binary by rust-embed)
npm ci --prefix web
npm run build --prefix web

# 3. Build and run the server
cargo build --locked --manifest-path server/Cargo.toml
export SECRET_KEY="$(openssl rand -hex 32)"
DATABASE_URL=postgres://postgres:dev@127.0.0.1:55432/relay_dev \
PUBLIC_URL=http://127.0.0.1:8080 PAGES_ORIGIN=http://localhost:8080 \
COOKIE_SECURE=0 UPLOAD_DIR="$PWD/.local/uploads" \
server/target/debug/relay
```

For frontend hot reload during UI work, run `npm run dev --prefix web` and start the server with `PUBLIC_URL=http://localhost:5173` and `PAGES_ORIGIN=http://127.0.0.1:5173`.

## Testing & Verification

Before opening a pull request, run the relevant checks (and full CI checks for cross-cutting changes):

```bash
npm run check --prefix web
npm run build --prefix web
cargo test --locked --manifest-path server/Cargo.toml
cargo clippy --locked --manifest-path server/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path mcp/Cargo.toml
```

Server integration tests create isolated temporary databases and require a PostgreSQL role with `CREATEDB` permission (override via `TEST_DATABASE_URL`).

## Product & Code Guidelines

- **Keep Requirements (`/stories`) and Bugs (`/bugs`) Separate**: Although stories and bugs share underlying storage, stages, attachments, comments, and detail components, their business entry points must remain distinct:
  - `/stories` is **Requirements Management** (`builtin=bug` excluded on the server before counting and pagination).
  - `/bugs` is **BUG / Feedback** (retaining severity, environment, source, and defect status).
  - Navigation, creation flows, workbench counts, and statistics must preserve their separate business semantics, and legacy `/bugs/:id`, API, and MCP/CLI behaviors must remain compatible. See [AGENTS.md](AGENTS.md) for the complete boundary specification.
- **No External Runtime Assets**: The web UI runs under a strict CSP; keep fonts, icons, Markdown editors, and diagramming libraries self-hosted in `web/`.
- **Database Migrations**: Keep new migrations under `server/migrations/` backward-compatible with existing data and never edit already-applied migrations.

## Pull Request Guidelines

1. Keep pull requests focused and include clear reproduction or verification notes.
2. Do not commit secrets, local `.env` files, `.DS_Store`, or personal workspace artifacts.
3. Ensure `npm run check`, `npm run build`, `cargo clippy`, and all affected tests pass.
4. All contributions are licensed under the project's [AGPL-3.0-only](LICENSE) license.
