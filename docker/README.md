# Agentic Kanban container image

The server image contains the Rust API and the compiled React frontend. It uses PostgreSQL and stores uploaded attachments at `/data/uploads`.

Images are published by [GitHub Actions](https://github.com/longmon/tkanban/actions) to `ghcr.io/longmon/tkanban` for Linux amd64 and arm64. Version tags publish `vX.Y.Z`, stable versions also update `latest`, and each build publishes `sha-<full commit SHA>`. Use an image digest for deployment.

See [deployment instructions](../docs/deployment.md) for the image-based Compose setup, HTTPS, GitHub deployment secrets and rollback. See [server configuration](../docs/configuration.md) for environment variables. A GHCR package may require authentication unless made public.

To build locally, use the repository root as the Docker build context:

```bash
docker build -f server/Dockerfile -t agentic-kanban .
```

The frontend build argument `VITE_TKANBAN_REPO` sets the repository used by installer and upgrade links. It defaults to `https://github.com/longmon/tkanban`.

Persist PostgreSQL data and mount `/data/uploads`. Configure a separate `PAGES_ORIGIN` for sandboxed HTML. Migrations run at startup; back up before upgrading and keep `SECRET_KEY` stable. Run a single application instance per database.

## 简体中文

镜像包含 Rust 后端和编译后的 React 前端，发布到 `ghcr.io/longmon/tkanban`，支持 Linux amd64 / arm64。发布由 GitHub Actions 自动构建并推送到 GHCR。

使用 [部署说明](../docs/deployment.md)中的预构建镜像 Compose 配置。生产环境建议指定镜像摘要，数据库和 `/data/uploads` 均需持久化，HTML 页面配置独立源，升级前备份。推送 `v*` 标签会在 CI 和镜像构建成功后自动部署到配置的服务器；手动构建镜像不会部署。
