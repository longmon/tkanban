#!/usr/bin/env bash
# Run on deployment host. Keep the original compose, .env, PostgreSQL and uploads.
set -euo pipefail
DEPLOY_DIR=${1:?Usage: deploy-image.sh DEPLOY_DIR IMAGE_DIGEST [COMPOSE_FILE]}
IMAGE=${2:?Image digest required}
COMPOSE_FILE=${3:-compose.yml}
[[ "$IMAGE" =~ ^ghcr\.io/[a-z0-9._/-]+@sha256:[a-f0-9]{64}$ ]] || { echo 'Expected GHCR image digest' >&2; exit 1; }
[[ "$COMPOSE_FILE" =~ ^[a-zA-Z0-9_-]+\.ya?ml$ ]] || { echo 'Expected a compose filename' >&2; exit 1; }
cd "$DEPLOY_DIR"
[[ -f "$COMPOSE_FILE" && -f .env ]] || { echo 'Prepare the base compose and .env first' >&2; exit 1; }
export KANBAN_IMAGE="$IMAGE"
OVERRIDE=
AUTH_DIR=
cleanup() {
  [[ -z "$OVERRIDE" ]] || rm -f "$OVERRIDE"
  [[ -z "$AUTH_DIR" ]] || rm -rf "$AUTH_DIR"
}
trap cleanup EXIT
if [[ -n "${GHCR_TOKEN:-}" ]]; then
  [[ -n "${GHCR_USERNAME:-}" ]] || { echo 'Registry username required' >&2; exit 1; }
  AUTH_DIR=$(mktemp -d -t tkanban-registry.XXXXXX)
  chmod 700 "$AUTH_DIR"
  export DOCKER_CONFIG="$AUTH_DIR"
  printf '%s' "$GHCR_TOKEN" | docker login ghcr.io --username "$GHCR_USERNAME" --password-stdin
  unset GHCR_TOKEN
fi
# An override also works with existing installations whose base service has only
# a build section. Never rewrite that base file or change its project/volume names.
OVERRIDE=$(mktemp .deploy-image-override.XXXXXX)
cat > "$OVERRIDE" <<'YAML'
services:
  mcp-server:
    image: ${KANBAN_IMAGE:?Set KANBAN_IMAGE to a GHCR image digest}
YAML
COMPOSE=(-f "$COMPOSE_FILE" -f "$OVERRIDE")
# The script is streamed to bash over SSH stdin. Docker commands must not read
# that stream; registry login above deliberately receives its own token pipe.
docker compose "${COMPOSE[@]}" config --quiet </dev/null
docker compose "${COMPOSE[@]}" pull mcp-server </dev/null
# Keep recoverable data before an image can run new database migrations. These
# PostgreSQL must be running. Read uploads through the existing application's
# mounts even if that container has crashed, so a failed rollout can be reversed.
umask 077
mkdir -p backups
chmod 700 backups
BACKUP_DIR=$(mktemp -d "backups/deploy-$(date -u +%Y%m%dT%H%M%SZ)-${IMAGE##*sha256:}.XXXXXX")
chmod 700 "$BACKUP_DIR"
install -m 600 .env "$BACKUP_DIR/app.env"
docker compose "${COMPOSE[@]}" exec -T pg pg_dump -U postgres -d relay </dev/null | gzip > "$BACKUP_DIR/database.sql.gz.tmp"
mv "$BACKUP_DIR/database.sql.gz.tmp" "$BACKUP_DIR/database.sql.gz"
APP_CONTAINER=$(docker compose "${COMPOSE[@]}" ps --all --quiet mcp-server </dev/null)
[[ "$APP_CONTAINER" =~ ^[a-f0-9]+$ ]] || { echo 'Expected one existing application container' >&2; exit 1; }
OLD_IMAGE=$(docker inspect --format '{{.Image}}' "$APP_CONTAINER" </dev/null)
[[ "$OLD_IMAGE" =~ ^sha256:[a-f0-9]{64}$ ]] || { echo 'Existing application image unavailable' >&2; exit 1; }
docker run --rm --pull never --network none --read-only --volumes-from "$APP_CONTAINER:ro" \
  --entrypoint tar "$OLD_IMAGE" -C /data/uploads -cf - . </dev/null | gzip > "$BACKUP_DIR/uploads.tar.gz.tmp"
mv "$BACKUP_DIR/uploads.tar.gz.tmp" "$BACKUP_DIR/uploads.tar.gz"
touch "$BACKUP_DIR/COMPLETE"
echo "Pre-deployment backup: $BACKUP_DIR"
# Dependencies must already be running. Only replace the application container.
docker compose "${COMPOSE[@]}" up -d --no-build --no-deps --wait --wait-timeout 180 mcp-server </dev/null
# Persist only a healthy image selection. Manual operations must include the
# generated deploy-image.override.yml alongside the original base compose.
python3 - "$IMAGE" "$OVERRIDE" <<'PY'
from pathlib import Path
import os, sys, tempfile

def atomic_write(path, content):
    fd, name = tempfile.mkstemp(prefix='.' + path.name + '-', dir='.')
    try:
        with os.fdopen(fd, 'w') as f:
            f.write(content)
        os.replace(name, path)
    finally:
        if os.path.exists(name):
            os.unlink(name)

p = Path('.env')
lines = [line for line in p.read_text().splitlines() if not line.lstrip().startswith('KANBAN_IMAGE=')]
lines.append('KANBAN_IMAGE=' + sys.argv[1])
atomic_write(Path('deploy-image.override.yml'), Path(sys.argv[2]).read_text())
atomic_write(p, '\n'.join(lines) + '\n')
PY
docker compose "${COMPOSE[@]}" ps </dev/null
