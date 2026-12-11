# Security Policy

## Supported Versions

Security updates are applied to the latest release on `main` (currently the `v2.14.x` series). Please upgrade to the latest release before reporting an issue when possible.

| Version | Supported |
|---|---|
| `v2.14.x` (`main`) | Yes |
| `< v2.14.0` | No (upgrade to latest) |

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report suspected vulnerabilities privately via [GitHub Security Advisories](https://github.com/longmon/tkanban/security/advisories/new). Include:

- A clear description of the vulnerability and its potential impact.
- Step-by-step reproduction instructions, proof-of-concept payloads, or affected endpoints/components.
- Any relevant configuration context (such as `PAGES_ORIGIN`, reverse-proxy setup, or storage backend).

We aim to acknowledge reports within 3 business days and provide an initial assessment or remediation timeline within 7 business days. Coordinated disclosure is appreciated so users have time to patch before public details are released.

## Security Architecture Highlights

Agentic Kanban is designed around strict origin, tenant, and credential isolation:

- **Isolated Sandboxed HTML Origin (`PAGES_ORIGIN`)**: User-published HTML pages (`/h/*`) are served from a dedicated `PAGES_ORIGIN` distinct from `PUBLIC_URL`, wrapped in a sandboxed iframe without same-origin cookies, and protected by strict Content Security Policy headers (`script-src 'self'`, no `eval` or inline scripts from untrusted templates).
- **Cryptographic Secret Handling (`SECRET_KEY`)**:
  - Session cookies, Personal Access Tokens (PATs), invite tokens, email tokens, and temporary share tokens are 32-byte random values stored exclusively as SHA-256 digests in PostgreSQL; passwords use Argon2id.
  - Stored integration secrets (IM webhook URLs, Feishu signing secrets, knowledge-base LLM API keys, and S3 credentials) are encrypted at rest with AES-256-GCM using purpose-separated keys derived via HMAC-SHA256 from `SECRET_KEY`.
- **Transport & Proxy Boundaries**: Production deployments should terminate TLS at a trusted reverse proxy with `COOKIE_SECURE=1` (`__Host-relay_session` cookie prefix) and set `TRUST_PROXY=1` only when direct network access to the application port is blocked.
- **Multi-Tenant Authorization & SSRF Protection**: Organization, project, and PAT scope checks are enforced server-side (`server/src/authz.rs`), and outbound IM webhook / LLM calls validate allowed origin prefixes and disable automatic redirects.
