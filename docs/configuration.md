# Server configuration

Read by the server (`server/src/config.rs`):

| Variable | Default | Description |
|---|---|---|
| `DATABASE_URL` | required | PostgreSQL connection string |
| `PUBLIC_URL` | required | Main site URL without trailing `/`; used to build links and check `Origin` |
| `PAGES_ORIGIN` | empty | Separate origin (another host name or port) for html pages. If empty, html pages share the main origin and rely on the sandbox alone — **required in production** |
| `SECRET_KEY` | required | Random string ≥ 32 bytes; signs `frame_url`s, share-link grants, etc. Keep it stable |
| `BIND` | `0.0.0.0:8080` | Listen address |
| `COOKIE_SECURE` | `1` | Set `0` for plain-http access (local, intranet); the cookie name then changes from `__Host-relay_session` to `relay_session` (historical name, kept for compatibility) |
| `TRUST_PROXY` | `0` | Set `1` behind a reverse proxy to take the client IP from `X-Forwarded-For` (for rate limiting); keep `0` for direct access |
| `ALLOW_SIGNUP` | `1` | `0` = invite-only registration |
| `SUPERADMIN_EMAILS` | empty | Comma-separated emails; on every start, those already registered become super admins (grant only, see [new installations](deployment.md#new-installations)) |
| `SMTP_URL` / `SMTP_FROM` | empty | Verification, invite, password reset and share approval emails. Without SMTP, ordinary messages are logged and approved share requests return a link to the approver for manual delivery |
| `WECOM_API_BASE` | `https://qyapi.weixin.qq.com` | WeCom API origin; bot webhook URLs must start with `<it>/cgi-bin/webhook/send?key=`. The server must reach it directly or via `HTTPS_PROXY` |
| `FEISHU_API_BASE` | `https://open.feishu.cn,https://open.larksuite.com` | Comma-separated Feishu/Lark origins; bot webhook URLs must start with `<one of them>/open-apis/bot/v2/hook/`. The server must reach the origin directly or via `HTTPS_PROXY` |
| `UPLOAD_DIR` | `/data/uploads` | Local attachments and temporary upload files; mount a volume here |
| `UPLOAD_MAX_MB` | `50` | Max size of one attachment (MB), 1..1024 |
| `ANTHROPIC_API_KEY` | empty | API key for the knowledge base's automatic summaries; only used with the Anthropic native provider (`/v1/messages`), where it takes precedence over the key entered in Admin → System settings. The OpenAI-compatible provider (`/v1/chat/completions`) only uses the gateway key entered in System settings and never this variable. The feature is off by default; a super admin picks the provider, enables it there, and can verify the config with "Test connection" |
| `HTTPS_PROXY` / `NO_PROXY` | empty | Proxy for the server's outbound calls to the model API and message-bot channels |
| `RUST_LOG` | `info` | Log level |

Boolean variables are off for `0` / `false` / `no` / `off`, on for any other non-empty value, and default when empty.


The frontend build argument `VITE_TKANBAN_REPO` selects the repository used for installer and upgrade links. It defaults to `https://github.com/longmon/tkanban`; set it when building a fork. The CLI and installers retain `--gitea` / `TKANBAN_GITEA` as compatible option names; GitHub URLs are supported.

PostgreSQL migrations run at startup. The database account needs permission to create and alter tables. The current server build does not enable sqlx database TLS; use a trusted private database connection. Run one application instance per database because notifications and rate limiting are in process.

Message-bot webhooks and Feishu signing secrets are encrypted using a key derived from `SECRET_KEY`; keep it stable. Organization/project administrators manage bots in settings. Webhook URLs cannot be reused across organizations; after migration 0022, a background backfill disables pre-existing cross-organization duplicate URLs rather than sending duplicate notifications.

Attachments use local storage by default. Super admins can configure an S3-compatible backend in system settings. A backend change affects new uploads. Existing attachments stay in their original location, and existing S3 attachments continue to need compatible credentials and an accessible endpoint. Keep `SECRET_KEY` stable for the encrypted storage secret and email-approval share links. [API contract](api.md)
