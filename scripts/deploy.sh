#!/bin/bash
# 本机一键部署：scripts/deploy.sh user@host（或设置 DEPLOY_HOST），打包 HEAD（只含已提交内容）上传到 DEPLOY_DIR（默认 /opt/tkanban）并构建重启。
# 服务器上部署目录中的 deploy.sh 是本文件的软链，带 --remote 时就地构建重启。
set -euo pipefail
DIR=${DEPLOY_DIR:-/opt/tkanban}
case "${DIR%/}/" in
	/|*//*|*/./*|*/../*)
		echo "DEPLOY_DIR 必须是绝对路径，且不能指向根目录或包含 . 或 .. 路径段" >&2
		exit 1
		;;
	/*) ;;
	*)
		echo "DEPLOY_DIR 必须是绝对路径" >&2
		exit 1
		;;
esac

if [ "${1:-}" = "--remote" ]; then
	cd "$DIR"
	ln -sf scripts/deploy.sh deploy.sh
	ln -sf scripts/cf-firewall.sh cf-firewall.sh
	[ -f cf-trusted.caddy ] || ./cf-firewall.sh
	docker compose up -d --build --remove-orphans
	docker image prune -f >/dev/null
	docker compose ps
	exit 0
fi

HOST=${1:-${DEPLOY_HOST:?用法：scripts/deploy.sh user@host，或设置 DEPLOY_HOST}}
cd "$(git rev-parse --show-toplevel)"
[ -z "$(git status --porcelain)" ] || echo "警告：有未提交改动，不会被部署（只打包 HEAD）" >&2
# 先清掉源码目录，避免改名/删除的文件残留（.env、备份等服务器本地文件不在这些目录里）
# 转义目录中的单引号，使路径能作为远程 shell 的单个参数。
remote_dir=${DIR//\'/\'\\\'\'}
git archive --format=tar.gz HEAD | ssh "$HOST" "mkdir -p -- '$remote_dir' && cd -- '$remote_dir' && test \"\$(pwd -P)\" != / && rm -rf docs mcp scripts server web && tar xzf - && DEPLOY_DIR='$remote_dir' ./scripts/deploy.sh --remote"
