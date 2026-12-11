import { fileURLToPath } from "node:url";
import { readFileSync } from "node:fs";
import { readFile, readdir, stat } from "node:fs/promises";
import path from "node:path";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// Vditor 运行时按 cdn 动态加载的资源白名单（路径相对 node_modules/vditor/dist）。
// 编辑器 JS / CSS 本体由 Vite 打包进站内 bundle，index.js、method.js、*.min.js、*.d.ts、ts/、types/ 都不需要。
// - js/lute/lute.min.js：Markdown 解析内核，必需（3.9M，占大头）。
// - js/i18n/zh_CN.js：lang 固定 zh_CN。
// - js/icons/ant.js：工具栏图标 sprite；MdEditor 先用 <script src> 预载，避免 Vditor 用 XHR + 内联 script 注入（违反 CSP）。
// - css/content-theme/{light,dark}.css：setTheme 亮 / 暗内容主题。
// - js/highlight.js/styles/{github,github-dark}.min.css：hljs 关闭时 Vditor 仍会挂代码主题样式。
// - images/emoji：Lute 的 emojiSite，少量自定义表情图片（约 100K）。
// 不拷：highlight.js 本体（站内 Md 渲染不做代码高亮，编辑器 hljs.enable=false）、katex / mathjax（站内 Md 不渲染公式，
// 编辑器关闭行内公式并把公式块当普通代码）、mermaid / echarts / graphviz / plantuml / markmap / abcjs / flowchart /
// smiles-drawer / mindmap（站内 Md 不渲染图表，编辑器把这些语言改成普通代码块），其余 i18n 与内容主题。
const VDITOR_RUNTIME = [
  "js/lute/lute.min.js", "js/i18n/zh_CN.js", "js/icons/ant.js",
  "css/content-theme/light.css", "css/content-theme/dark.css",
  "js/highlight.js/styles/github.min.css", "js/highlight.js/styles/github-dark.min.css",
  "images/emoji",
];

// Vditor 的 cdn 是包根路径，库内部会追加 /dist。开发和构建共用同一份离线资源。
function vditorAssets(): Plugin {
  const root = fileURLToPath(new URL("./node_modules/vditor/dist", import.meta.url));
  let base = "/";
  // 以下替换对应锁定的 3.11.2：Constants.CDN、帮助页 logo、Lute 默认 emojiPath。
  const offline = (source: string) => source
    .replace(/(["'])https:\/\/unpkg\.com\/vditor@\1\.concat\(["']3\.11\.2["']\)/g, JSON.stringify(`${base}vditor`))
    .replaceAll("https://unpkg.com/vditor/dist/", `${base}vditor/dist/`)
    .replaceAll("https://cdn.jsdelivr.net/npm/vditor/dist/", `${base}vditor/dist/`)
    // markmap.min.js 的外部插件 / webfont 与 sre_browser.js 的 SRE 回退未随发行包提供。
    // 同时清除 third-languages.js 中已内联语言的 CDN 来源注释；许可证保持原样。
    // 编辑器使用本地 KaTeX，并关闭这些需要外部服务的扩展。
    .replaceAll("https://cdn.jsdelivr.net/npm/", "data:,");
  const asset = async (relative: string) => {
    const content = await readFile(path.join(root, relative));
    return /\.(js|css)$/.test(relative) ? Buffer.from(offline(content.toString())) : content;
  };
  return {
    name: "vditor-offline-assets",
    enforce: "pre",
    configResolved(config) { base = config.base; },
    transform(source, id) {
      if (id.replaceAll("\\", "/").includes("/node_modules/vditor/dist/") && /\.(js|css)$/.test(id)) {
        return { code: offline(source), map: null };
      }
    },
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const prefix = `${base}vditor/dist/`;
        const pathname = (req.url ?? "").split("?")[0];
        if (!pathname.startsWith(prefix)) return next();
        let relative: string;
        try { relative = decodeURIComponent(pathname.slice(prefix.length)); } catch { res.statusCode = 400; res.end(); return; }
        if (relative.split(/[\\/]/).includes("..") || path.isAbsolute(relative)) { res.statusCode = 403; res.end(); return; }
        if (!VDITOR_RUNTIME.some((p) => relative === p || relative.startsWith(`${p}/`))) { res.statusCode = 404; res.end(); return; }
        try {
          const content = await asset(relative);
          const mime: Record<string, string> = { ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".woff": "font/woff", ".woff2": "font/woff2", ".ttf": "font/ttf" };
          res.setHeader("Content-Type", mime[path.extname(relative)] ?? "application/octet-stream");
          res.end(content);
        } catch { res.statusCode = 404; res.end(); }
      });
    },
    async generateBundle() {
      const copy = async (directory = "") => {
        for (const entry of await readdir(path.join(root, directory), { withFileTypes: true })) {
          const relative = path.posix.join(directory, entry.name);
          if (entry.isDirectory()) await copy(relative);
          else this.emitFile({ type: "asset", fileName: `vditor/dist/${relative}`, source: await asset(relative) });
        }
      };
      for (const p of VDITOR_RUNTIME) {
        if ((await stat(path.join(root, p))).isDirectory()) await copy(p);
        else this.emitFile({ type: "asset", fileName: `vditor/dist/${p}`, source: await asset(p) });
      }
    },
  };
}

// 知识库「从文件导入」解析 PDF 时，非内嵌中文字体要靠 Adobe CMap（*.bcmap）才能还原文字。
// pdf.js 按 cMapUrl 目录按需取，所以原样拷到 /pdfjs/cmaps/（约 1.7M，只在解析到这类字体时才下载），不走外网。
function pdfjsCmaps(): Plugin {
  const root = fileURLToPath(new URL("./node_modules/pdfjs-dist/cmaps", import.meta.url));
  let base = "/";
  return {
    name: "pdfjs-cmaps",
    configResolved(config) { base = config.base; },
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const name = (req.url ?? "").split("?")[0].slice(`${base}pdfjs/cmaps/`.length - 1);
        if (!(req.url ?? "").startsWith(`${base}pdfjs/cmaps/`) || !/^\/[\w.-]+\.bcmap$/.test(name)) return next();
        try { res.setHeader("Content-Type", "application/octet-stream"); res.end(await readFile(path.join(root, name))); } catch { res.statusCode = 404; res.end(); }
      });
    },
    async generateBundle() {
      for (const f of await readdir(root)) this.emitFile({ type: "asset", fileName: `pdfjs/cmaps/${f}`, source: await readFile(path.join(root, f)) });
    },
  };
}

// tkanban 当前版本（mcp/Cargo.toml），「接入与安装」页据此拼下载链接；读不到时页面只给 Releases 页链接
let tkanbanVersion = "";
try { tkanbanVersion = readFileSync(new URL("../mcp/Cargo.toml", import.meta.url), "utf8").match(/^version\s*=\s*"([^"]+)"/m)?.[1] ?? ""; } catch { /* 构建上下文里没有 mcp/ */ }

// 开发期把后端路径代理到 Rust 服务（design §7.5）；mock 也监听同一端口
const target = process.env.TEAM_KANBAN_DEV_TARGET ?? "http://127.0.0.1:8080";

export default defineConfig({
  plugins: [vditorAssets(), pdfjsCmaps(), react(), tailwindcss()],
  define: { "import.meta.env.VITE_TKANBAN_VERSION": JSON.stringify(tkanbanVersion) },
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  server: {
    proxy: Object.fromEntries(["/api", "/openui", "/h"].map((p) => [p, { target, changeOrigin: false }])),
  },
  build: { outDir: "dist", emptyOutDir: true, chunkSizeWarningLimit: 4000 },
});
