// 「接入与安装」页（/install）：一键安装命令、手动下载、分步说明；令牌页的「安装 / 升级提示词」在页尾复用
import { useState, type ReactNode } from "react";
import { Download, ExternalLink } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Link } from "../router";
import { Page, PageHeader, Panel } from "../ui";
import { McpSnippet, TKANBAN_REPO } from "./settings";
import { CodeBlock } from "@/components/code-block";

/** install.sh / install.ps1 里写死的默认仓库；站点构建用的仓库不同时，命令里要显式带上 */
const SCRIPT_REPO = "https://github.com/longmon/tkanban";
const VERSION = (import.meta.env.VITE_TKANBAN_VERSION as string | undefined) || "";
const GITHUB = new URL(TKANBAN_REPO).hostname === "github.com";
const PLATFORMS: [string, string][] = [
  ["macOS Apple 芯片（M 系列）", "aarch64-apple-darwin"],
  ["macOS Intel", "x86_64-apple-darwin"],
  ["Linux x86_64", "x86_64-unknown-linux-musl"],
  ["Linux arm64", "aarch64-unknown-linux-musl"],
  ["Windows x86_64", GITHUB ? "x86_64-pc-windows-msvc" : "x86_64-pc-windows-gnu"],
];

function Snippet({ children }: { children: string }) {
  return <CodeBlock className="rounded-lg border bg-muted/60" preClassName="py-2.5 pl-3 font-mono text-[12.5px] leading-relaxed">{children}</CodeBlock>;
}

function Step({ n, title, children }: { n: number; title: string; children: ReactNode }) {
  return (
    <li className="grid min-w-0 grid-cols-[28px_minmax(0,1fr)] gap-x-3 gap-y-2">
      <span className="grid size-7 place-items-center rounded-full bg-primary/10 text-[13px] font-bold text-primary">{n}</span>
      <h3 className="self-center text-[15px] font-bold">{title}</h3>
      <div className="col-start-2 grid min-w-0 gap-2.5 text-sm [overflow-wrap:anywhere] text-muted-foreground [&_code]:font-mono [&_code]:text-[12.5px] [&_code]:text-foreground">{children}</div>
    </li>
  );
}

export function InstallPage() {
  const o = location.origin;
  const repoArg = TKANBAN_REPO === SCRIPT_REPO ? "" : TKANBAN_REPO;
  const sh = `curl -fsSL ${o}/install.sh | sh -s -- --server ${o}${repoArg && ` --gitea ${repoArg}`}`;
  const ps = `& ([scriptblock]::Create((irm ${o}/install.ps1))) -Server ${o}${repoArg && ` -Gitea ${repoArg}`}`;
  const [os, setOs] = useState(() => (/Windows/i.test(navigator.userAgent) ? "windows" : "unix"));
  const [clientTab, setClientTab] = useState("cli");
  const dl = (name: string) => `${TKANBAN_REPO}/releases/download/v${VERSION}/${name}`;
  const winExe = String.raw`C:\Users\<用户名>\AppData\Local\Programs\tkanban\tkanban.exe`;
  const mcpJson = `{\n  "mcpServers": {\n    "team-kanban": {\n      "command": "tkanban",\n      "args": ["mcp"]\n    }\n  }\n}`;
  const vscodeJson = `{\n  "servers": {\n    "team-kanban": {\n      "type": "stdio",\n      "command": "tkanban",\n      "args": ["mcp"]\n    }\n  }\n}`;
  const opencodeJson = `{\n  "mcp": {\n    "team-kanban": {\n      "type": "local",\n      "command": ["tkanban", "mcp"],\n      "enabled": true\n    }\n  }\n}`;
  return (
    <Page>
      <PageHeader title="接入与安装"
        desc={<>在自己电脑上装好 <code>tkanban</code>（命令行 + MCP 服务器），AI agent 就能把页面发布到这个看板、处理需求和 BUG。</>} />

      {/* 宽屏两栏：左边一键安装、手动下载、agent 代装，右边分步说明（跨行，多出的高度落在最后的 1fr 行）；窄屏按原顺序堆叠 */}
      <div className="grid items-start gap-6 min-[1500px]:grid-cols-2 min-[1500px]:grid-rows-[auto_auto_auto_1fr] [&>*]:min-w-0">
      <Panel title="一键安装" desc="下载最新版、校验 SHA256、安装，再引导你接入本站并注册到主流 AI Agent 客户端。以后升级再执行一遍即可。">
        <Tabs value={os} onValueChange={setOs} className="min-w-0 gap-3">
          <TabsList><TabsTrigger value="unix">macOS / Linux</TabsTrigger><TabsTrigger value="windows">Windows</TabsTrigger></TabsList>
          <TabsContent value="unix" className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-2">
            <Snippet>{sh}</Snippet>
            <p className="text-xs text-muted-foreground [overflow-wrap:anywhere]">在终端执行。默认装到 <code>~/.local/bin</code>；可在命令末尾加 <code>--dir &lt;目录&gt;</code>、<code>--version v{VERSION || "X.Y.Z"}</code>、<code>--yes</code>（提问全部取默认）。</p>
          </TabsContent>
          <TabsContent value="windows" className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-2">
            <Snippet>{ps}</Snippet>
            <p className="text-xs text-muted-foreground [overflow-wrap:anywhere]">在 PowerShell（5.1 或 7）里执行。装到 <code>%LOCALAPPDATA%\Programs\tkanban</code> 并加进用户 PATH；可加 <code>-Dir</code>、<code>-Version</code>、<code>-Yes</code>。</p>
          </TabsContent>
        </Tabs>
      </Panel>

      <Panel title={VERSION ? `手动下载 v${VERSION}` : "手动下载"} desc="解压后把 tkanban（Windows 为 tkanban.exe）放进 PATH 里的目录。"
        actions={<Button size="sm" variant="outline" asChild><a href={`${TKANBAN_REPO}/releases`} target="_blank" rel="noreferrer"><ExternalLink />全部版本</a></Button>}>
        {VERSION ? (
          <div className="grid grid-cols-[minmax(0,1fr)] gap-2">
            <ul className="grid grid-cols-[minmax(0,1fr)] gap-x-4 gap-y-1 sm:grid-cols-2">
              {PLATFORMS.map(([label, target]) => {
                const file = `tkanban-v${VERSION}-${target}.${target.includes("windows") ? "zip" : "tar.gz"}`;
                return (
                  <li key={target} className="min-w-0">
                    <a href={dl(file)} className="flex min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-sm hover:bg-muted">
                      <Download className="size-4 shrink-0 text-muted-foreground" />
                      <span className="shrink-0 font-medium">{label}</span>
                      <span className="truncate font-mono text-xs text-muted-foreground">{target}</span>
                    </a>
                  </li>
                );
              })}
            </ul>
            <p className="text-xs text-muted-foreground">校验：<a className="underline underline-offset-2 hover:text-foreground" href={dl("SHA256SUMS.txt")}>SHA256SUMS.txt</a>。上面的链接对应本站构建时的版本，找不到文件时到「全部版本」下载最新的。</p>
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">到「全部版本」页面按平台下载。</p>
        )}
      </Panel>

      <Panel title="分步说明" className="min-[1500px]:col-start-2 min-[1500px]:row-span-4 min-[1500px]:row-start-1" desc="一键安装做的就是第 1、3、4、5 步；手动安装或排查问题时照这里做。">
        <ol className="grid gap-6">
          <Step n={1} title="安装">
            <p>用上面的一键安装，或手动下载解压后放进 PATH。确认安装成功：</p>
            <Snippet>tkanban --version</Snippet>
          </Step>
          <Step n={2} title="生成令牌">
            <p>到 <Link to="/settings/tokens" className="font-medium text-primary underline-offset-2 hover:underline">访问令牌</Link> 页新建令牌：发布页面要 <code>publish</code>，读提交要 <code>read_responses</code>，建项目和群组要 <code>manage</code>。令牌只显示一次。</p>
          </Step>
          <Step n={3} title="添加服务器">
            <p>不写 <code>--token</code> 时在终端里粘贴令牌（不回显，不进 shell 历史）。名称可以自己起。</p>
            <Snippet>{`tkanban add lan --url ${o} --default`}</Snippet>
          </Step>
          <Step n={4} title="注册到 AI 客户端">
            <Tabs value={clientTab} onValueChange={setClientTab} className="min-w-0 gap-3">
              <TabsList className="h-auto w-fit max-w-full flex-wrap justify-start gap-1">
                <TabsTrigger value="cli" className="flex-none px-2.5 py-1 text-xs sm:text-sm">CLI 工具</TabsTrigger>
                <TabsTrigger value="json" className="flex-none px-2.5 py-1 text-xs sm:text-sm">IDE / 桌面端</TabsTrigger>
                <TabsTrigger value="native" className="flex-none px-2.5 py-1 text-xs sm:text-sm">Copilot / OpenCode</TabsTrigger>
                <TabsTrigger value="win" className="flex-none px-2.5 py-1 text-xs sm:text-sm">Windows 路径</TabsTrigger>
              </TabsList>

              <TabsContent value="cli" className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-2.5">
                <p><b className="text-foreground">Claude Code</b>（<code>-s user</code> 全局生效）：</p>
                <Snippet>{`claude mcp add team-kanban -s user -- "$(command -v tkanban)" mcp`}</Snippet>
                <p><b className="text-foreground">OpenAI Codex CLI</b>，命令行注册：</p>
                <Snippet>codex mcp add team-kanban -- tkanban mcp</Snippet>
                <p>或编辑 <code>~/.codex/config.toml</code>（推荐设 <code>tool_timeout_sec = 60</code>）：</p>
                <Snippet>{`[mcp_servers.team-kanban]\ncommand = "tkanban"          # 或绝对路径\nargs = ["mcp"]\ntool_timeout_sec = 60        # get_responses 长轮询最长 25 秒`}</Snippet>
                <p><b className="text-foreground">Gemini CLI</b>（<code>-s user</code> 全局生效）：</p>
                <Snippet>gemini mcp add -s user team-kanban tkanban mcp</Snippet>
              </TabsContent>

              <TabsContent value="json" className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-2.5">
                <p>适用于 <b className="text-foreground">Cursor、Windsurf、Antigravity、Claude Desktop、Cline / Roo Code、Kimi Code</b> 等标准 <code>mcpServers</code> 客户端：</p>
                <Snippet>{mcpJson}</Snippet>
                <p className="text-xs text-muted-foreground">桌面端从图形界面启动时可能不继承终端 <code>PATH</code>，建议用 <code>command -v tkanban</code> 查出绝对路径填入 <code>command</code>；工具超时建议设为 60 秒以上。</p>
                <ul className="grid min-w-0 gap-1.5 rounded-lg border bg-muted/40 p-3 text-xs [overflow-wrap:anywhere]">
                  <li><b className="text-foreground">Cursor</b>：<code>~/.cursor/mcp.json</code>（全局）或 <code>.cursor/mcp.json</code>（项目）</li>
                  <li><b className="text-foreground">Windsurf</b>：<code>~/.codeium/windsurf/mcp_config.json</code></li>
                  <li><b className="text-foreground">Antigravity (AGY)</b>：<code>~/.gemini/antigravity/mcp_config.json</code></li>
                  <li><b className="text-foreground">Claude Desktop</b>：macOS <code>~/Library/Application Support/Claude/claude_desktop_config.json</code> / Windows <code>%APPDATA%\Claude\claude_desktop_config.json</code></li>
                  <li><b className="text-foreground">Cline / Roo Code</b>：VS Code 扩展 MCP 设置（<code>cline_mcp_settings.json</code> / <code>mcp_settings.json</code>）</li>
                  <li><b className="text-foreground">Kimi Code / 其他客户端</b>：标准 <code>mcpServers</code> JSON 配置</li>
                </ul>
              </TabsContent>

              <TabsContent value="native" className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-2.5">
                <p><b className="text-foreground">VS Code / GitHub Copilot</b>（项目根目录 <code>.vscode/mcp.json</code>）：</p>
                <Snippet>{vscodeJson}</Snippet>
                <p><b className="text-foreground">OpenCode</b>（<code>opencode.json</code>）：</p>
                <Snippet>{opencodeJson}</Snippet>
              </TabsContent>

              <TabsContent value="win" className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-2.5">
                <p>一键安装放在 <code>{winExe}</code>。JSON 里反斜杠要写两个，TOML 用单引号字符串（或都改用正斜杠 <code>/</code>）：</p>
                <Snippet>{`# PowerShell (Claude Code)\nclaude mcp add team-kanban -s user -- "$env:LOCALAPPDATA\\Programs\\tkanban\\tkanban.exe" mcp\n\n# JSON (Cursor / Windsurf / Claude Desktop / VS Code)\n"command": "${winExe.replaceAll("\\", "\\\\")}"\n\n# TOML (~/.codex/config.toml)\ncommand = '${winExe}'`}</Snippet>
              </TabsContent>
            </Tabs>
          </Step>
          <Step n={5} title="验证">
            <Snippet>tkanban test</Snippet>
            <p>通过后重启 AI 客户端，对 agent 说「看看我能发到哪些地方」试试。</p>
          </Step>
          <Step n={6} title="升级">
            <p><code>tkanban --help</code> 里有 update 的版本直接执行下面的命令：查最新版、校验 SHA256 后替换当前程序（<code>--check</code> 只检查，<code>--version vX.Y.Z</code> 指定版本；装在需要 root 的目录时加 <code>sudo</code>）。tkanban 每天会自动查一次新版并提醒。</p>
            <Snippet>tkanban update</Snippet>
            <p>更早的版本没有这个命令：再执行一遍一键安装即可，已有的服务器配置和客户端注册会保留。手动升级时，<b className="text-foreground">先删除旧文件再放新文件</b>（或用 <code>mv</code> 替换）：macOS 上用 <code>cp</code> 原地覆盖，程序一启动就会被系统结束（没有输出，退出码 137）。升级后重启 AI 客户端。</p>
          </Step>
          <Step n={7} title="常见问题">
            <p><b className="text-foreground">macOS 提示无法打开 / 已损坏</b>：去掉下载隔离属性（提示没有这个属性可以忽略）：</p>
            <Snippet>xattr -d com.apple.quarantine "$(command -v tkanban)"</Snippet>
            <p><b className="text-foreground">提示找不到 tkanban</b>：安装目录不在 PATH 里。macOS / Linux 把下面这行加进 <code>~/.zshrc</code> 或 <code>~/.bashrc</code> 后重开终端；Windows 一键安装已加进用户 PATH，重开 PowerShell 即可。</p>
            <Snippet>{`export PATH="$HOME/.local/bin:$PATH"`}</Snippet>
            <p><b className="text-foreground">开了代理连不上内网</b>：<code>tkanban test</code> 报 502 或超时，多半是请求走了本机代理。命令前加 <code>NO_PROXY</code> 再试；确认是这个原因后，注册 MCP 时也带上（Claude Code 加 <code>-e NO_PROXY=…</code>，其他客户端在配置的 env 里加）：</p>
            <Snippet>{`NO_PROXY=${location.hostname} tkanban test\nclaude mcp add team-kanban -s user -e NO_PROXY=${location.hostname} -- "$(command -v tkanban)" mcp`}</Snippet>
          </Step>
        </ol>
      </Panel>

      <Panel title="让 AI agent 代装" desc="不想自己敲命令：复制下面的提示词发给 agent，它会下载、校验、安装并接入（令牌仍由你自己输入）。">
        <McpSnippet installLink={false} />
      </Panel>
      </div>
    </Page>
  );
}
