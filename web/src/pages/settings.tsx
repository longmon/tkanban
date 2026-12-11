// PAT 管理（api.md §6）与账号设置（§3）
import { useState, type FormEvent } from "react";
import { KeyRound } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { del, get, patch, post, qs } from "../api";
import { Link } from "../router";
import { CodeBlock } from "@/components/code-block";
import { CheckField, CopyText, Empty, ErrorBox, Field, fmtTime, FormDialog, NativeSelect, Notice, Page, PageHeader, Panel, TableCard, toast, useAction, useLoad, useSession, useTheme } from "../ui";
import type { Paged, Pat, Project, Scope, UserFull } from "../types";
import { ImBindingPanel } from "../components/chat-bots";

/** tkanban 发布包所在仓库的网页地址（构建期 VITE_TKANBAN_REPO，可覆盖为自建 Gitea），不带结尾斜杠 */
export const TKANBAN_REPO = ((import.meta.env.VITE_TKANBAN_REPO as string | undefined) || "https://github.com/longmon/tkanban").replace(/\/+$/, "");

/** 由仓库网页地址推出「查最新版本」的接口地址：github.com 用 api.github.com，其余按 Gitea 处理 */
function repoApi(repo: string) {
  const u = new URL(repo);
  const path = u.pathname.replace(/\/+$/, "");
  return u.hostname === "github.com" ? `https://api.github.com/repos${path}` : `${u.protocol}//${u.host}/api/v1/repos${path}`;
}

/** 安装 / 升级提示词：发给 AI agent 由它下载、校验、安装并接入；服务器地址取当前站点，令牌不写进提示词 */
export const installPrompt = () => {
  const repo = TKANBAN_REPO;
  const api = repoApi(repo);
  const origin = location.origin;
  return `请帮我安装或升级 tkanban（Team Kanban 的本机命令行 + MCP 程序），并接入看板 ${origin}。按顺序做，每步做完再做下一步。只用下面给出的地址下载预编译包，不要从源码编译（不要 cargo install），不要换成别的域名或下载源；地址是内网 IP 时不要走代理（curl 加 --noproxy '*'）。

1. 查最新版本：请求 ${api}/releases/latest，取返回 JSON 里的 tag_name（形如 v2.2.1）。本机已装的话运行 tkanban --version 对比，版本一致就直接跳到第 5 步；版本较旧且 tkanban --help 里有 update 命令时，直接运行 tkanban update -y（它会下载本机平台的包、校验 SHA256 并替换当前程序），成功后跳到第 4 步。
2. 下载：先取 ${repo}/releases/download/<标签>/SHA256SUMS.txt，按本机系统和 CPU 从里面选包（macOS Apple 芯片选 aarch64-apple-darwin，macOS Intel 选 x86_64-apple-darwin，Linux 选 x86_64-unknown-linux-musl 或 aarch64-unknown-linux-musl，Windows 选名字带 windows 的 .zip），再下载 ${repo}/releases/download/<标签>/<包名>，核对 SHA256 与清单一致。
3. 安装：解压得到 tkanban（Windows 为 tkanban.exe）。已装过就替换 command -v tkanban 指向的那个文件：必须先删除旧文件、再把新文件放到同一路径（或用 mv 替换），不要用 cp 原地覆盖——macOS 上原地覆盖会让程序一启动就被系统强制结束（没有任何输出，退出码 137）；没装过就放到 ~/.local/bin（不在 PATH 里就告诉我怎么加）。macOS 上再执行 xattr -d com.apple.quarantine <路径>（提示没有这个属性可忽略）。
4. 验证：tkanban --version 输出的版本应与第 1 步的标签一致。
5. 接入（已接入就跳过）：运行 tkanban list，如果没有指向 ${origin} 的服务器，请让我自己在终端执行 tkanban add team-kanban --url ${origin} --default 并粘贴令牌——不要替我输入令牌，也不要把令牌写进命令行或文件。然后按我当前使用的 AI 客户端注册 stdio MCP 服务（命令为 tkanban 绝对路径，参数 mcp，工具超时建议设 >= 60s 以覆盖 get_responses 长轮询）：
   - Claude Code：claude mcp add team-kanban -s user -- "$(command -v tkanban)" mcp
   - OpenAI Codex CLI：codex mcp add team-kanban -- "$(command -v tkanban)" mcp（或写入 ~/.codex/config.toml 的 [mcp_servers.team-kanban]，设 tool_timeout_sec = 60）
   - Gemini CLI：gemini mcp add -s user team-kanban "$(command -v tkanban)" mcp
   - Cursor / Windsurf / Antigravity / Claude Desktop / Cline / Roo Code / Kimi Code：写入对应配置文件的 mcpServers.team-kanban（command 为 tkanban 绝对路径，args 为 ["mcp"]）
   - VS Code / GitHub Copilot（.vscode/mcp.json）：写入 servers.team-kanban（type: "stdio", command, args: ["mcp"]）；OpenCode（opencode.json）：写入 mcp.team-kanban（type: "local", command: ["<tkanban路径>", "mcp"], enabled: true）
6. 最后运行 tkanban test 确认连通。如果看板是内网地址而测试报 502 或连不上，多半是请求走了本机代理：在命令前加 NO_PROXY=<看板的主机或 IP> 再试；确认是这个原因后，注册 MCP 时也带上它（Claude Code 加 -e NO_PROXY=<看板的主机或 IP>，JSON/TOML 配置写入 env.NO_PROXY）。全部完成后提醒我重启 AI 客户端（重启后新版本的工具才会生效）。`;
};

export function McpSnippet({ installLink = true }: { installLink?: boolean }) {
  return (
    <div className="grid gap-2">
      <span className="text-[13px] font-medium">安装 / 升级提示词（复制后发给你的 AI agent）</span>
      <CodeBlock aria-label="复制提示词" msg="已复制提示词" className="rounded-lg border bg-muted/60" preClassName="max-h-56 overflow-y-auto whitespace-pre-wrap px-3 py-2.5 font-mono text-[12.5px] leading-relaxed">{installPrompt()}</CodeBlock>
      <p className="text-xs text-muted-foreground">以后升级也用这段提示词。已装好 tkanban、只想手动接入（CLI 工具）：</p>
      <CodeBlock className="rounded-md border bg-muted/60" preClassName="py-1.5 pl-2.5 font-mono text-[11.5px] leading-relaxed text-muted-foreground">{`tkanban add team-kanban --url ${location.origin} --default\nclaude mcp add team-kanban -s user -- "$(command -v tkanban)" mcp\ncodex mcp add team-kanban -- tkanban mcp\ngemini mcp add -s user team-kanban tkanban mcp`}</CodeBlock>
      <p className="text-xs text-muted-foreground">Cursor、Windsurf、Antigravity、VS Code Copilot、Cline / Roo Code、Claude Desktop、OpenCode 等客户端：注册 stdio 服务（命令 <code>tkanban</code>，参数 <code>mcp</code>）。{installLink && <>各客户端配置路径与示例见 <Link to="/install" className="font-medium text-primary underline-offset-2 hover:underline">接入与安装</Link>。</>}</p>
    </div>
  );
}

/** 空动态流：引导接入 agent（建令牌 + 复制 MCP 配置） */
export function AgentOnboarding({ title = "还没有页面", note }: { title?: string; note?: string }) {
  const { me } = useSession();
  const [token, setToken] = useState<string | null>(null);
  const a = useAction();
  const create = () =>
    a.run(async () => {
      const r = await post<{ pat: Pat; token: string }>("/tokens", { name: `agent ${new Date().toLocaleDateString("zh-CN")}`, scopes: ["publish", "read_responses", "manage"], expires_in: 7776000 });
      setToken(r.token);
    });
  if (me && me.orgs.length === 0)
    return (
      <section className="grid gap-3 border-y py-8">
        <h2 className="text-xl font-bold">先加入一个组织</h2>
        <p className="text-sm text-muted-foreground">agent 发布的页面归属某个组织下的项目。创建一个组织，或打开同事发给你的邀请链接。</p>
        <div><Button asChild><Link to="/orgs">创建组织</Link></Button></div>
      </section>
    );
  return (
    <section className="grid gap-5 border-y py-8" aria-label="接入 agent">
      <div className="grid gap-1.5">
        <h2 className="text-xl font-bold">{title}</h2>
        <p className="text-sm text-muted-foreground">{note ?? "页面由你的 AI agent 通过 MCP 发布到这里。两步接入："}</p>
      </div>
      <ol className="grid gap-5">
        <li className="grid gap-2">
          <span className="text-[13px] font-medium">1. 创建令牌（发布页面 + 读取提交 + 建项目和群组，90 天有效）</span>
          {token ? (
            <div className="grid gap-2"><Notice tone="warning">令牌只显示这一次，请立即复制。</Notice><CopyText text={token} /></div>
          ) : (
            <div className="flex flex-wrap items-center gap-2">
              <Button onClick={create} loading={a.busy} disabled={a.busy}><KeyRound />创建令牌</Button>
              <Button variant="ghost" asChild><Link to="/settings/tokens">自定义范围</Link></Button>
            </div>
          )}
          <ErrorBox error={a.error} />
        </li>
        <li><McpSnippet /></li>
      </ol>
      <p className="text-[13px] text-muted-foreground">配置好后，对 agent 说「把这份周报发布到看板」，页面会出现在这里。</p>
    </section>
  );
}

const SCOPES: [Scope, string][] = [["publish", "发布页面（publish）"], ["read_responses", "读取提交（read_responses）"], ["manage", "管理（建项目、建群组）"]];
/** NativeSelect 把空值当占位符，「不限」组织和项目使用非空值。 */
const ANY = "any";
const anyToNull = (v: string) => (v === ANY ? null : v);
/** "never" = 永久 */
const PAT_EXPIRES: [string, string][] = [["2592000", "30 天"], ["7776000", "90 天"], ["31536000", "1 年"], ["never", "永久"]];

export function TokenSettings() {
  const [showRevoked, setShowRevoked] = useState(false);
  const list = useLoad(() => get<{ items: Pat[] }>(`/tokens${qs({ include_revoked: showRevoked })}`), [showRevoked]);
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<Pat | null>(null);
  const a = useAction();
  return (
    <Page>
      <PageHeader title="个人访问令牌"
        desc={<>令牌供本机 agent 的 MCP 使用（环境变量 <code>TEAM_KANBAN_TOKEN</code>）。令牌的权限不会超过你本人的当前权限。安装 tkanban 见 <Link to="/install" className="font-medium text-primary underline-offset-2 hover:underline">接入与安装</Link>。</>}
        actions={<Button onClick={() => setCreating(true)}>新建令牌</Button>} />
      <div className="stack">
      <CheckField checked={showRevoked} onChange={setShowRevoked}>显示已撤销</CheckField>
      <ErrorBox error={list.error || a.error} />
      {!!list.data?.items.length && <TableCard>
        <Table>
          <TableHeader><TableRow><TableHead>名称</TableHead><TableHead>范围</TableHead><TableHead>权限</TableHead><TableHead>到期</TableHead><TableHead>最近使用</TableHead><TableHead /></TableRow></TableHeader>
          <TableBody>
            {list.data?.items.map((p) => (
              <TableRow key={p.id}>
                <TableCell><span className="font-medium">{p.name}</span><div className="muted small mono">arp_{p.token_prefix}…</div></TableCell>
                <TableCell>{p.org ? p.org.name : "全部组织"}{p.project && ` / ${p.project.name}`}</TableCell>
                <TableCell><div className="flex flex-wrap gap-1">{p.scopes.map((x) => <Badge key={x} variant="secondary" className="font-mono">{x}</Badge>)}</div></TableCell>
                <TableCell className="nowrap">{p.revoked_at ? "已撤销" : p.expires_at ? <>{fmtTime(p.expires_at)}{new Date(p.expires_at) <= new Date() && <span className="muted small">（已过期）</span>}</> : "永久有效"}</TableCell>
                <TableCell className="nowrap">{fmtTime(p.last_used_at)}</TableCell>
                <TableCell className="text-right">
                  {!p.revoked_at && <Button size="sm" variant="ghost" onClick={() => setEditing(p)}>编辑</Button>}
                  {!p.revoked_at && (
                    <Button size="sm" variant="ghost-destructive" disabled={a.busy}
                      onClick={() => confirm(`撤销令牌「${p.name}」？使用它的 agent 会立即失去访问权限。`) && a.run(async () => (await del(`/tokens/${p.id}`), list.reload()))}>撤销</Button>
                  )}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </TableCard>}
      {list.data?.items.length === 0 && <Empty icon={<KeyRound />} title="暂无令牌">点右上角「新建令牌」，配置到 agent 的 MCP 里。</Empty>}
      </div>
      {creating && <NewTokenDialog onClose={() => setCreating(false)} onCreated={list.reload} />}
      {editing && <NewTokenDialog editing={editing} onClose={() => setEditing(null)} onCreated={list.reload} />}
    </Page>
  );
}

/** 新建令牌；传 editing 时为编辑（PATCH，令牌值不变，有效期默认保持不变） */
function NewTokenDialog({ editing, onClose, onCreated }: { editing?: Pat; onClose: () => void; onCreated: () => void }) {
  const { me } = useSession();
  const [f, setF] = useState(editing
    ? { name: editing.name, scopes: editing.scopes, org_id: editing.org?.id ?? ANY, project_id: editing.project?.id ?? ANY, expires_in: "keep" }
    : { name: "", scopes: ["publish", "read_responses"] as Scope[], org_id: ANY, project_id: ANY, expires_in: "7776000" });
  const projects = useLoad(
    () => (f.org_id !== ANY ? get<Paged<Project>>(`/orgs/${f.org_id}/projects?limit=200`) : Promise.resolve({ items: [], next_cursor: null })),
    [f.org_id],
  );
  const [token, setToken] = useState<string | null>(null);
  const a = useAction();
  const toggle = (s: Scope) => setF({ ...f, scopes: f.scopes.includes(s) ? f.scopes.filter((x) => x !== s) : [...f.scopes, s] });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      if (editing) {
        await patch(`/tokens/${editing.id}`, {
          name: f.name, scopes: f.scopes, org_id: anyToNull(f.org_id), project_id: anyToNull(f.project_id),
          ...(f.expires_in === "keep" ? {} : { expires_in: f.expires_in === "never" ? null : Number(f.expires_in) }),
        });
        onCreated();
        onClose();
        return;
      }
      const r = await post<{ pat: Pat; token: string }>("/tokens", {
        name: f.name, scopes: f.scopes,
        org_id: anyToNull(f.org_id) ?? undefined, project_id: anyToNull(f.project_id) ?? undefined,
        expires_in: f.expires_in === "never" ? null : Number(f.expires_in),
      });
      setToken(r.token);
      setF({ ...f, name: "" });
      onCreated();
    });
  };
  return (
    <FormDialog onClose={onClose} title={editing ? `编辑令牌 arp_${editing.token_prefix}…` : "新建令牌"} wide>
        <form onSubmit={submit} className="form">
          <Field label="名称"><Input required maxLength={100} placeholder="例如：笔记本上的 Claude" value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} /></Field>
          <div className="grid gap-2.5"><span className="text-[13px] font-medium">权限</span>
            {SCOPES.map(([s, l]) => <CheckField key={s} checked={f.scopes.includes(s)} onChange={() => toggle(s)}>{l}</CheckField>)}
          </div>
          <Field label="限定组织">
            <NativeSelect aria-label="限定组织" value={f.org_id}
              onChange={(v) => setF({ ...f, org_id: v, project_id: ANY })}
              options={[[ANY, "不限组织"], ...me!.orgs.map((o) => [o.id, o.name] as [string, string])]} />
          </Field>
          {f.org_id !== ANY && (
            <Field label="限定项目">
              <NativeSelect aria-label="限定项目" value={f.project_id}
                onChange={(v) => setF({ ...f, project_id: v })}
                options={[[ANY, "不限项目"], ...(projects.data?.items.map((p) => [p.id, p.name] as [string, string]) ?? [])]} />
            </Field>
          )}
          <Field label="有效期"><NativeSelect value={f.expires_in} onChange={(v) => setF({ ...f, expires_in: v })} options={editing ? [["keep", `保持不变（${editing.expires_at ? `${fmtTime(editing.expires_at)} 到期` : "永久有效"}）`], ...PAT_EXPIRES] : PAT_EXPIRES} /></Field>
          <ErrorBox error={a.error} />
          <div className="form-actions"><Button type="submit" loading={a.busy} disabled={a.busy || f.scopes.length === 0}>{editing ? "保存" : "创建令牌"}</Button></div>
        </form>
        {token && (
          <div className="stack">
            <Notice tone="warning">令牌只显示这一次，关闭或刷新页面后无法再查看，请立即复制保存。</Notice>
            <CopyText text={token} />
          </div>
        )}
        {!editing && <McpSnippet />}
    </FormDialog>
  );
}

/** 外观：亮暗；只存本机 localStorage */
function Appearance() {
  const t = useTheme();
  const opt = "w-fit cursor-pointer gap-2.5 text-[13px] font-normal";
  return (
    <Panel title="外观" desc="只保存在这台设备的浏览器里。">
      <div className="grid gap-2.5">
        <span className="text-[13px] font-medium">亮 / 暗</span>
        <RadioGroup aria-label="亮暗模式" value={t.mode} onValueChange={(v) => t.setMode(v as "light" | "dark")} className="gap-2.5">
          <Label className={opt}><RadioGroupItem value="light" />亮色</Label>
          <Label className={opt}><RadioGroupItem value="dark" />暗色</Label>
        </RadioGroup>
      </div>
    </Panel>
  );
}

export function AccountSettings() {
  const { me, refresh } = useSession();
  const [name, setName] = useState(me!.user.display_name);
  const [username, setUsername] = useState(me!.user.username ?? "");
  const [pw, setPw] = useState({ current_password: "", new_password: "" });
  const a = useAction(), b = useAction(), c = useAction();
  return (
    <Page>
      <PageHeader title="账号设置" />
      <div className="cols-2">
      <Panel title="基本信息">
        <p className="flex flex-wrap items-center gap-2 text-sm"><span className="text-muted-foreground">用户名</span>{me!.user.username ?? <span className="text-faint">未设置</span>}</p>
        <p className="flex flex-wrap items-center gap-2 text-sm"><span className="text-muted-foreground">邮箱</span>{me!.user.email
          ? <>{me!.user.email}<Badge variant={me!.user.email_verified ? "success" : "warning"}>{me!.user.email_verified ? "已验证" : "未验证"}</Badge></>
          : <span className="text-faint">未绑定（忘记密码请联系管理员重置）</span>}</p>
        {me!.user.email && !me!.user.email_verified && (
          <div className="stack">
            <ErrorBox error={c.error} />
            <div><Button size="sm" variant="outline" disabled={c.busy}
              onClick={() => c.run(async () => (await post("/auth/resend-verification"), toast.ok("验证邮件已发送")))}>重发验证邮件</Button></div>
          </div>
        )}
        <form className="form" onSubmit={(e) => {
          e.preventDefault();
          a.run(async () => (await patch<{ user: UserFull }>("/auth/me", { display_name: name, username: username.trim() && username.trim().toLowerCase() !== me!.user.username ? username : undefined }), await refresh(), toast.ok("已保存")));
        }}>
          <Field label="显示名"><Input required maxLength={50} value={name} onChange={(e) => setName(e.target.value)} /></Field>
          <Field label="用户名" hint="可用来登录；3–32 位小写字母、数字或 _ . -">
            <Input autoComplete="username" autoCapitalize="none" spellCheck={false} required={!!me!.user.username} minLength={3} maxLength={32} value={username} onChange={(e) => setUsername(e.target.value)} />
          </Field>
          <ErrorBox error={a.error} />
          <div className="form-actions"><Button type="submit" loading={a.busy} disabled={a.busy}>保存</Button></div>
        </form>
      </Panel>
      <Panel title="修改密码" desc="修改后其它设备会被登出。">
        <form className="form" onSubmit={(e) => {
          e.preventDefault();
          b.run(async () => (await post("/auth/password/change", pw), setPw({ current_password: "", new_password: "" }), toast.ok("密码已修改，其它设备已登出")));
        }}>
          <Field label="当前密码"><Input type="password" autoComplete="current-password" required value={pw.current_password} onChange={(e) => setPw({ ...pw, current_password: e.target.value })} /></Field>
          <Field label="新密码" hint="10–128 个字符">
            <Input type="password" autoComplete="new-password" required minLength={10} maxLength={128} value={pw.new_password} onChange={(e) => setPw({ ...pw, new_password: e.target.value })} />
          </Field>
          <ErrorBox error={b.error} />
          <div className="form-actions"><Button type="submit" loading={b.busy} disabled={b.busy}>修改密码</Button></div>
        </form>
      </Panel>
      <Appearance />
      </div>
    </Page>
  );
}

/** 个人设置 → IM 绑定（对话机器人） */
export function ImSettings() {
  return (
    <Page>
      <PageHeader title="IM 绑定" />
      <ImBindingPanel />
    </Page>
  );
}
