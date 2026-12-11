# GitHub build and deployment

[English README](../README.md) · [中文 README](../README.zh-CN.md) · [中文说明](#中文说明)

A pushed `v*` version tag runs CI, builds the server container image for Linux amd64 and arm64, publishes a GHCR manifest, and deploys that exact image digest over SSH to your configured production server. A failed check, build, backup, or health check aborts the deployment. Pushes to `main` run CI without deploying.

## Workflows

| File | Trigger | Result |
|---|---|---|
| `.github/workflows/ci.yml` | PR, push to `main`, manual or reusable call | Web build/checks, PostgreSQL server tests, MCP tests, and Rust Clippy |
| `.github/workflows/docker.yml` | Push `v*` tag or manual run | CI → native amd64/arm64 image builds → GHCR manifest; pushed version tags then deploy automatically |
| `.github/workflows/release.yml` | Push `v*` tag or manual run | Five-platform `tkanban` archives; pushed tags publish a GitHub Release and checksums |
| `.github/workflows/deploy.yml` | Called by the image workflow or manually on the default branch | Deploy an immutable GHCR digest through the `production` environment |

The default image is `ghcr.io/longmon/tkanban`; forks derive it from the lowercase `<owner>/<repo>`. Each image is tagged with `sha-<full-commit-SHA>`. A version tag also publishes the corresponding image tag, such as `v2.14.2`, and stable versions update `latest`. Both stable and prerelease `v*` tags trigger deployment when the `production` environment is configured. A manual **Docker image** run publishes an image without deploying it.

The image workflow serializes its check/build/publish/deploy chain, and the deployment workflow serializes manual and automatic deployments. The deploy job consumes the manifest digest produced by its own build rather than resolving `latest`.

CLI release publishing runs in a separate workflow. Verify both runs before considering a full server + CLI release complete.

## GitHub configuration

Create a GitHub environment named **production**. If you configure deployment branch/tag rules, allow `v*` version tags for automatic deployment and the default branch for manual rollbacks. Required reviewer rules pause the job until approved.

Required environment secrets in **production**:

| Secret | Value |
|---|---|
| `DEPLOY_SSH_KEY` | SSH private key authorized for the deployment user on the target host (usable non-interactively) |
| `DEPLOY_KNOWN_HOSTS` | Verified OpenSSH `known_hosts` entry for the target server; use `[host]:port` for a nonstandard port |

Required or configurable variables in **production** (configure `DEPLOY_HOST` and `DEPLOY_USER` before enabling automatic deployment):

| Variable | Example / Default | Purpose |
|---|---|---|
| `DEPLOY_HOST` | `deploy.example.com` (required) | Target server hostname or IP address |
| `DEPLOY_USER` | `deploy` (required) | Non-root SSH user with Docker access and write permission to `DEPLOY_PATH` |
| `DEPLOY_PORT` | `22` | SSH port on the target server |
| `DEPLOY_PATH` | `/opt/tkanban` | Absolute path to the deployment directory on the server (no spaces) |
| `DEPLOY_COMPOSE_FILE` | `compose.yml` | Base Compose filename inside `DEPLOY_PATH` (`.yml` or `.yaml`, no path separators) |

> `DEPLOY_HOST` and `DEPLOY_USER` may also be supplied as environment secrets if preferred, though repository/environment variables are recommended. Always verify SSH host keys through a trusted channel; the workflow enforces strict host key checking.

Image publishing uses `GITHUB_TOKEN` with `packages: write`. Deployment uses the job token with `packages: read`. The token and registry username are passed over SSH stdin; the remote script authenticates via `docker login --password-stdin` using a temporary private `DOCKER_CONFIG` directory that is removed on exit. No long-lived registry PAT or Docker Hub credentials are required. Never print credentials or enable shell tracing around these steps.

The workflow transfers only the deployment script (`scripts/deploy-image.sh`), not source code, application secrets, or database credentials. Server `.env` and the base Compose file are prepared on the host ahead of time and are never overwritten by the workflow.

## Server setup (new installations)

`deploy/compose.yml` is the prebuilt-image Compose configuration for self-hosted deployments.

1. Install Docker Engine / Docker Compose v2, Bash, Python 3, `gzip`, and OpenSSH on the target server. Create a deployment user (for example `deploy`) with permission to run Docker and write to `/opt/tkanban`.
2. Copy `deploy/compose.yml` to `/opt/tkanban/compose.yml` and `deploy/.env.example` to `/opt/tkanban/.env`. Fill in all placeholders and restrict permissions with `chmod 600 .env`.
3. Set `KANBAN_IMAGE` to a published image digest (for example `ghcr.io/longmon/tkanban@sha256:...`). Generate `PG_PASSWORD` with `openssl rand -hex 24` and `SECRET_KEY` with `openssl rand -hex 32`. Keep both stable—changing `.env` later does not update an already-initialized PostgreSQL password.
4. Configure `PUBLIC_URL` and a distinct `PAGES_ORIGIN` for sandboxed HTML pages. Default bindings listen on `127.0.0.1:8080` and `127.0.0.1:8081` for a host reverse proxy (such as Caddy or Nginx) terminating HTTPS and preserving the `Host` header. For direct HTTP testing on a private network, set `BIND_HOST=0.0.0.0`, `TRUST_PROXY=0`, and `COOKIE_SECURE=0` with appropriate firewall rules.
5. Bootstrap PostgreSQL and the application manually (logging into GHCR first if the package is private):

```bash
cd /opt/tkanban
docker compose -f compose.yml config --quiet
docker compose -f compose.yml pull
docker compose -f compose.yml up -d --no-build --wait --wait-timeout 180
```

Register your first user, add their email to `SUPERADMIN_EMAILS` in `.env`, and recreate the application container to grant super-admin access. See [Server configuration](configuration.md) for SMTP, OAuth/LLM knowledge-base, and S3-compatible attachment storage options.

A host-installed Caddy instance can proxy `kanban.example.com` to `127.0.0.1:8080` and `pages.example.com` to `127.0.0.1:8081`. A containerized proxy needs a shared Docker network rather than `127.0.0.1`. Only enable `TRUST_PROXY=1` when direct access to the app ports is blocked and traffic enters solely through the trusted reverse proxy.

After automated deployments run, `scripts/deploy-image.sh` persists `KANBAN_IMAGE` in `.env` and writes `deploy-image.override.yml`. Include this override file in any subsequent manual Compose commands:

```bash
cd /opt/tkanban
docker compose -f compose.yml -f deploy-image.override.yml ps
docker compose -f compose.yml -f deploy-image.override.yml logs --tail 100 mcp-server
docker compose -f compose.yml -f deploy-image.override.yml up -d --no-build --no-deps --wait mcp-server
```

## Release and automatic deployment

Keep `mcp/Cargo.toml`, `mcp/Cargo.lock`, and the version tag synchronized. Commit and push your source changes before tagging:

```bash
git tag v2.14.2
git push origin v2.14.2
```

Use a new version tag for each release. The image workflow runs the reusable CI workflow first, then builds both architectures. Only a successful manifest publication triggers deployment.

To build and publish an image without deploying, run **Actions → Docker image → Run workflow** instead.

The CLI workflow packages Linux x86_64/arm64 musl, macOS x86_64/arm64, and Windows x86_64 MSVC binaries along with `SHA256SUMS.txt`. A CLI publishing failure does not roll back a server deployment.

## Backups and rollback

Before replacing the application container, `scripts/deploy-image.sh` pulls the candidate image and writes a timestamped private directory (`0700`) under `backups/` containing:

- `app.env` (`0600`): snapshot of the current `.env` configuration and secrets.
- `database.sql.gz`: dump from the running `pg` service via `pg_dump -U postgres -d relay`.
- `uploads.tar.gz`: archive of the existing application's upload mount captured via an isolated, read-only `tar` container using the currently installed image (works even if the app container is stopped or crashed).
- `COMPLETE`: marker written only after all backup steps succeed.

Any login, pull, or backup failure aborts the update before touching the running container. PostgreSQL must be running and the previous app container/image must be present. Plan disk capacity and off-host backup retention accordingly.

Database migrations run automatically on startup. If a new container fails its health check, the deployment fails and `KANBAN_IMAGE` / `deploy-image.override.yml` remain at the previous version, though the container and database schema may already have changed. There is **no automatic container or database rollback**; inspect logs before retrying.

To roll back the application, run **Actions → Deploy → Run workflow** on the default branch and provide a previously successful `ghcr.io/longmon/tkanban@sha256:<64 hex digits>` digest (or `ghcr.io/<owner>/<repo>@sha256:<64 hex digits>` for forks). Only images from the same repository are accepted. Never run `docker compose down -v` on data you need to keep.

### Before rolling back across schema migrations (e.g., pre-v2.10.1)

1. Pause traffic and writes before downgrading to an image older than migrations 0025 and 0026. Export any post-upgrade data you need to retain, and locate the matching pre-upgrade `database.sql.gz` and `uploads.tar.gz` backups.
2. Restore the matching database and uploads backups before starting the older image—sqlx refuses to boot an older binary against a database with newer applied migrations. If rolling back an image without restoring the database, verify migration compatibility first and revoke any email-approval share links if the older image predates email-approval link handling.
3. If S3-compatible attachment storage was enabled, preserve the bucket objects, metadata, and `SECRET_KEY`. The automated backup only covers the local uploads volume; keep separate backups of object storage.

## GitHub reference

- [Publishing Docker images with GitHub Actions](https://docs.github.com/en/actions/publishing-packages/publishing-docker-images)
- [Deployment environments and protection rules](https://docs.github.com/en/actions/reference/deployments-and-environments)
- [GitHub-hosted runner images](https://github.com/actions/runner-images/blob/main/README.md)

## 中文说明

推送 `v*` 版本标签后，GitHub Actions 自动执行 **CI → amd64/arm64 镜像构建 → GHCR 镜像清单 → SSH 部署到配置的生产服务器**。推送到 `main` 只运行 CI，不触发部署；预发布标签同样会触发部署；手动运行 **Docker image** 工作流只构建并推送镜像，不部署。

### GitHub 环境配置

在仓库中创建名为 **production** 的 GitHub Environment（若启用保护规则，允许 `v*` 标签自动部署，并允许默认分支用于手动回滚）。需在 `production` 环境中配置以下配置项：

- **Secrets**：
  - `DEPLOY_SSH_KEY`：目标服务器部署账号的非交互式 SSH 私钥
  - `DEPLOY_KNOWN_HOSTS`：经过核验的目标服务器 OpenSSH `known_hosts` 指纹（非 22 端口使用 `[host]:port`）
- **Variables**（部署前必须配置主机与账号）：
  - `DEPLOY_HOST`：目标服务器域名或 IP（如 `deploy.example.com`）
  - `DEPLOY_USER`：具有 Docker 权限且可读写部署目录的部署用户名（如 `deploy`，建议使用非 root 账号）
  - `DEPLOY_PORT`：SSH 端口（默认 `22`）
  - `DEPLOY_PATH`：服务器部署目录绝对路径（默认 `/opt/tkanban`，不可含空格）
  - `DEPLOY_COMPOSE_FILE`：基础 Compose 文件名（默认 `compose.yml`，须为 `.yml` 或 `.yaml` 且不含路径分隔符）

私有 GHCR 镜像使用当次 job 的 `GITHUB_TOKEN` 临时登录，凭据通过 SSH 标准输入传入远程临时 `DOCKER_CONFIG`，脚本退出即清理，无需持久化 PAT。工作流只传输 `scripts/deploy-image.sh`，不会覆盖服务器上的 `.env` 或基础 Compose 文件。

### 首次自托管安装

`deploy/compose.yml` 为预构建镜像的全新部署配置：

1. 在目标服务器安装 Docker Engine / Compose v2、Bash、Python 3、`gzip` 和 OpenSSH，准备部署账号并授予 `/opt/tkanban` 读写权限及 Docker 执行权限。
2. 将 `deploy/compose.yml` 复制到 `/opt/tkanban/compose.yml`，将 `deploy/.env.example` 复制为 `.env`，填好所有占位符并执行 `chmod 600 .env`。
3. 使用 `openssl rand -hex 24` 生成 `PG_PASSWORD`、使用 `openssl rand -hex 32` 生成 `SECRET_KEY`（均需长期固定）。配置 `PUBLIC_URL` 和独立的沙箱页面源 `PAGES_ORIGIN`。
4. 首次手动拉取镜像并启动服务（私有镜像需先登录 GHCR）：

```bash
cd /opt/tkanban
docker compose -f compose.yml config --quiet
docker compose -f compose.yml pull
docker compose -f compose.yml up -d --no-build --wait --wait-timeout 180
```

注册首个账号后，将其邮箱加入 `SUPERADMIN_EMAILS` 并重建应用容器即可授予超管权限。自动化部署运行后，会在部署目录持久化 `KANBAN_IMAGE` 并生成 `deploy-image.override.yml`；后续人工执行 Compose 命令时须同时带上 `-f compose.yml -f deploy-image.override.yml`。

### 备份与回滚

每次更新应用前，`scripts/deploy-image.sh` 会自动将 `.env`（`0600`）、`pg_dump` 数据库导出（`database.sql.gz`）和附件卷归档（`uploads.tar.gz`）备份到 `backups/` 下的 `0700` 私有目录，全部完成后写入 `COMPLETE`。任一备份失败都会中止更新。

回滚通过 **Actions → Deploy → Run workflow** 在默认分支填入此前发布成功的镜像摘要（`ghcr.io/longmon/tkanban@sha256:...`，Fork 仓库使用对应 `ghcr.io/<owner>/<repo>@sha256:...`）。注意数据库迁移与健康检查失败不会自动回退容器或数据库；跨版本降级前须先停流备份，必要时恢复与目标镜像版本匹配的数据库和附件备份。
