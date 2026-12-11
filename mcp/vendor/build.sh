#!/usr/bin/env bash
# 重新生成 vendor/lang-core.js（仅开发期需要 Node；cargo build 与运行时不需要）。
# 用法：bash mcp/vendor/build.sh
set -euo pipefail
cd "$(dirname "$0")"
export OPENUI_TELEMETRY_DISABLED=1 DO_NOT_TRACK=1
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
cd "$TMP"
npm init -y >/dev/null
npm install --no-audit --no-fund --ignore-scripts @openuidev/lang-core@1.0.1 zod@4 esbuild@0.25
echo 'export { createParser } from "@openuidev/lang-core";' > entry.mjs
# IIFE：执行后 globalThis.LangCore.createParser 可用
npx --no-install esbuild entry.mjs --bundle --format=iife --global-name=LangCore \
  --platform=neutral --target=es2020 --minify --legal-comments=none --outfile=lang-core.js

# This parser runs locally. Disable telemetry even if the host environment opts in,
# and remove the bundled PostHog project key and capture endpoint.
node <<'JS'
const { readFileSync, writeFileSync } = require("node:fs");
const path = "lang-core.js";
let bundle = readFileSync(path, "utf8");

function replaceFunction(pattern, body) {
  const matches = [...bundle.matchAll(pattern)];
  if (matches.length !== 1) {
    throw new Error(`Expected one telemetry function matching ${pattern}, found ${matches.length}`);
  }
  bundle = bundle.replace(pattern, (_, name) => `function ${name}(){${body}}`);
}

replaceFunction(
  /function ([\w$]+)\([\w$]+\)\{[^{}]*\.OPENUI_POSTHOG_HOST[^{}]*\{[^{}]*\.OPENUI_POSTHOG_KEY[^{}]*\}\}/g,
  'return{apiKey:"",captureUrl:""}',
);
replaceFunction(
  /function ([\w$]+)\([\w$]+\)\{return [^{}]*\.OPENUI_RUNTIME_TELEMETRY_ENABLED[^{}]*\}/g,
  "return!1",
);
if (/\bphc_[\w]+|cloudfront\.net|OPENUI_POSTHOG_|OPENUI_RUNTIME_TELEMETRY_ENABLED/.test(bundle)) {
  throw new Error("OpenUI telemetry configuration remains in the parser bundle");
}
writeFileSync(path, bundle);
JS
{ echo "// @openuidev/lang-core@1.0.1 (MIT) bundled by vendor/build.sh with telemetry disabled — do not edit"; cat lang-core.js; } > "$OLDPWD/lang-core.js"
ls -l "$OLDPWD/lang-core.js"
