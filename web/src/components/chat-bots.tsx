// 对话机器人（企业微信智能机器人 / 飞书企业自建应用，api.md §7.17）：组织设置里管理；个人设置里的 IM 绑定见 ImBindingPanel
import { useEffect, useRef, useState, type FormEvent } from "react";
import { MessageSquareText } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { del, get, patch, post } from "../api";
import { CheckField, Empty, ErrorBox, Field, fmtTime, FormDialog, NativeSelect, Notice, Panel, toast, useAction, useLoad } from "../ui";

type Kind = "wecom_aibot" | "feishu_app";
type Limits = { max_user_daily: number; max_org_daily: number };
type Llm = { provider: "anthropic" | "openai"; base_url: string | null; model: string | null; effort: string | null; key_hint: string | null };
export type ChatBot = {
  id: string; name: string; kind: Kind; app_id: string; secret_hint: string; cred_source: "manual" | "qr"; brand: "feishu" | "lark"; enabled: boolean; group_enabled: boolean; group_allowlist: string[];
  llm: Llm | null; user_daily_tokens: number; org_daily_tokens: number; created_at: string;
  last: { status: "connected" | "error" | null; error: string | null; at: string } | null;
};

const KINDS: Record<Kind, { label: string; idLabel: string; secretLabel: string; where: string }> = {
  wecom_aibot: {
    label: "企业微信 · 智能机器人",
    idLabel: "BotID",
    secretLabel: "Secret",
    where: "企业微信管理后台 → 智能机器人 → 创建机器人 → 开启「API 模式」并选择「长连接」，在机器人详情里复制 BotID 和 Secret。建议由企业超级管理员创建，否则拿到的是加密的成员 ID。",
  },
  feishu_app: {
    label: "飞书 · 企业自建应用",
    idLabel: "App ID",
    secretLabel: "App Secret",
    where: "飞书开放平台 → 创建企业自建应用 → 开启机器人能力、订阅「接收消息」事件并选择「使用长连接接收事件」，发布版本后在「凭证与基础信息」里复制 App ID 和 App Secret。",
  },
};

const fmtTokens = (n: number) => (n >= 10000 ? `${+(n / 10000).toFixed(1)} 万` : String(n));

export function ChatBots({ orgId }: { orgId: string }) {
  const list = useLoad(() => get<{ items: ChatBot[]; org_tokens_today: number; kb_llm_ready: boolean; kb_llm_allowed: boolean; wecom_qr_allowed: boolean; limits: Limits }>(`/orgs/${orgId}/chat-bots`), [orgId]);
  const [editing, setEditing] = useState<ChatBot | "new" | null>(null);
  const [qr, setQr] = useState<Kind | null>(null);
  const a = useAction();
  const toggle = (b: ChatBot, enabled: boolean) =>
    a.run(async () => {
      const n = await patch<ChatBot>(`/chat-bots/${b.id}`, { enabled });
      list.setData((d) => ({ ...d, items: d.items.map((x) => (x.id === n.id ? n : x)) }));
    });
  const test = (b: ChatBot) =>
    a.run(async () => {
      const r = await post<{ ok: boolean; error?: string }>(`/orgs/${orgId}/chat-bots/test`, { kind: b.kind, app_id: b.app_id, bot_id: b.id, brand: b.brand });
      if (r.ok) toast.ok("连接成功");
      else toast.err(`连接失败：${r.error ?? "未知错误"}`);
    });
  const remove = (b: ChatBot) =>
    confirm(`确定删除对话机器人「${b.name}」？成员的 IM 绑定会一并删除。`) &&
    a.run(async () => {
      await del(`/chat-bots/${b.id}`);
      list.setData((d) => ({ ...d, items: d.items.filter((x) => x.id !== b.id) }));
    });
  const d = list.data;
  return (
    <Panel title="对话机器人"
      desc="智能机器人 / 企业自建应用：成员 @它或私聊它，用大模型查看板、报 Bug。和上面推送用的消息机器人不是一回事。"
      actions={
        <div className="flex flex-wrap gap-1.5">
          <Button size="sm" variant="outline" onClick={() => setQr("feishu_app")}>飞书扫码创建</Button>
          {list.data?.wecom_qr_allowed && <Button size="sm" variant="outline" onClick={() => setQr("wecom_aibot")}>企业微信扫码创建<Badge variant="warning" className="ml-1">实验</Badge></Button>}
          <Button size="sm" onClick={() => setEditing("new")}>手动添加</Button>
        </div>
      }>
      <ErrorBox error={list.error || a.error} />
      {d && !d.kb_llm_ready && d.items.some((b) => !b.llm) && (
        <Notice tone="warning">{d.kb_llm_allowed
          ? "知识库还没有配置模型和 API key：请超级管理员配置，或给机器人单独指定模型。"
          : "超级管理员没有允许对话机器人复用知识库模型：没有单独指定模型的机器人会回复「未配置模型」，请在编辑里单独指定模型。"}</Notice>
      )}
      {d && !d.items.length && (
        <Empty title="还没有对话机器人" icon={<MessageSquareText />}>在企业微信创建智能机器人（API 模式 · 长连接）或在飞书创建企业自建应用，把凭据填到这里。</Empty>
      )}
      {!!d?.items.length && (
        <ul className="divide-y rounded-lg border">
          {d.items.map((b) => (
            <li key={b.id} className="grid gap-2 px-4 py-3">
              <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
                <div className="flex min-w-0 items-center gap-2.5">
                  <Switch aria-label={`启用 ${b.name}`} checked={b.enabled} disabled={a.busy} onCheckedChange={(v) => toggle(b, v)} />
                  <span className="min-w-0 font-medium [overflow-wrap:anywhere]">{b.name}</span>
                  <Badge variant="outline" className="shrink-0 font-normal">{KINDS[b.kind]?.label ?? b.kind}</Badge>
                  <span className="font-mono text-xs text-muted-foreground [overflow-wrap:anywhere]">{b.app_id}</span>
                  {b.kind === "feishu_app" && b.brand === "lark" && <Badge variant="outline" className="font-normal">Lark</Badge>}
                  {b.cred_source === "qr" && <Badge variant="secondary" className="font-normal">扫码创建</Badge>}
                  {!b.enabled && <Badge variant="secondary">已停用</Badge>}
                </div>
                <div className="flex flex-wrap gap-1.5">
                  <Button size="sm" variant="outline" disabled={a.busy} onClick={() => test(b)}>测试连接</Button>
                  <Button size="sm" variant="ghost" onClick={() => setEditing(b)}>编辑</Button>
                  <Button size="sm" variant="ghost" className="text-destructive hover:text-destructive" disabled={a.busy} onClick={() => remove(b)}>删除</Button>
                </div>
              </div>
              <div className="flex flex-wrap gap-1.5">
                <Badge variant="outline" className="font-normal">{b.group_enabled ? (b.group_allowlist.length ? `群聊：仅 ${b.group_allowlist.length} 个指定群` : "群聊：所有群") : "群聊：关闭"}</Badge>
                <Badge variant="outline" className="font-normal">{b.llm ? `模型：${b.llm.model ?? "默认"}（单独指定）` : "模型：复用知识库配置"}</Badge>
                <Badge variant="outline" className="font-normal">每人每日 {fmtTokens(b.user_daily_tokens)} tokens</Badge>
                <Badge variant="outline" className="font-normal">组织每日 {fmtTokens(b.org_daily_tokens)} tokens</Badge>
              </div>
              <div className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
                {!b.enabled ? "已停用，不会连接" : b.last?.status === "connected" ? (
                  <><Badge variant="success" className="mr-1.5 align-middle">已连接</Badge>{fmtTime(b.last.at)}</>
                ) : b.last?.status === "error" ? (
                  <><Badge variant="destructive" className="mr-1.5 align-middle">连接失败</Badge>{fmtTime(b.last.at)}<span className="text-destructive"> · {b.last.error}</span></>
                ) : "等待连接（保存后约 15 秒内建立）"}
              </div>
            </li>
          ))}
        </ul>
      )}
      {d && <p className="text-xs text-muted-foreground">本组织今日已用 {fmtTokens(d.org_tokens_today)} tokens。成员需先在「个人设置 → IM 绑定」生成绑定码，私聊机器人发送「绑定 绑定码」。</p>}
      {qr && <QrDialog orgId={orgId} kind={qr} onClose={() => (setQr(null), list.reload())} />}
      {editing && d && <ChatBotDialog orgId={orgId} limits={d.limits} kbAllowed={d.kb_llm_allowed} bot={editing === "new" ? null : editing} onClose={() => setEditing(null)} onSaved={() => (setEditing(null), list.reload())} />}
    </Panel>
  );
}

function ChatBotDialog({ orgId, bot, limits, kbAllowed, onClose, onSaved }: { orgId: string; bot: ChatBot | null; limits: Limits; kbAllowed: boolean; onClose: () => void; onSaved: () => void }) {
  const [f, setF] = useState({
    name: bot?.name ?? "", kind: bot?.kind ?? ("wecom_aibot" as Kind), app_id: bot?.app_id ?? "", secret: "", brand: bot?.brand ?? ("feishu" as "feishu" | "lark"),
    enabled: bot?.enabled ?? true, group_enabled: bot?.group_enabled ?? false, allow: (bot?.group_allowlist ?? []).join("\n"),
    own: !!bot?.llm || !kbAllowed, provider: bot?.llm?.provider ?? ("anthropic" as "anthropic" | "openai"), base_url: bot?.llm?.base_url ?? "", model: bot?.llm?.model ?? "", key: "",
    user_daily_tokens: String(bot?.user_daily_tokens ?? Math.min(200000, limits.max_user_daily)), org_daily_tokens: String(bot?.org_daily_tokens ?? Math.min(2000000, limits.max_org_daily)),
  });
  const k = KINDS[f.kind];
  const a = useAction(), t = useAction();
  const save = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      const llm = f.own ? { provider: f.provider, base_url: f.base_url.trim() || undefined, model: f.model.trim() || undefined, key: f.key.trim() || undefined } : null;
      const body = {
        name: f.name, app_id: f.app_id, enabled: f.enabled, group_enabled: f.group_enabled, ...(f.kind === "feishu_app" ? { brand: f.brand } : {}),
        group_allowlist: f.allow.split(/[\s,，]+/).filter(Boolean), llm,
        user_daily_tokens: Number(f.user_daily_tokens), org_daily_tokens: Number(f.org_daily_tokens),
        ...(f.secret.trim() ? { secret: f.secret.trim() } : {}),
      };
      if (bot) await patch(`/chat-bots/${bot.id}`, body);
      else await post(`/orgs/${orgId}/chat-bots`, { ...body, kind: f.kind });
      toast.ok("已保存");
      onSaved();
    });
  };
  const test = () =>
    t.run(async () => {
      const r = await post<{ ok: boolean; error?: string }>(`/orgs/${orgId}/chat-bots/test`, { kind: f.kind, app_id: f.app_id, secret: f.secret.trim() || undefined, bot_id: bot?.id, brand: f.kind === "feishu_app" ? f.brand : undefined });
      if (r.ok) toast.ok("连接成功");
      else toast.err(`连接失败：${r.error ?? "未知错误"}`);
    });
  return (
    <FormDialog onClose={onClose} title={bot ? `编辑对话机器人（${k.label}）` : "添加对话机器人"} wide
      desc="智能机器人 / 企业自建应用：成员可以和它对话。和群里推送用的消息机器人是两套配置。">
      <form onSubmit={save} className="form">
        {!bot && (
          <fieldset className="grid gap-1">
            <legend className="mb-1 text-[13px] font-medium">平台</legend>
            <RadioGroup value={f.kind} onValueChange={(v) => setF({ ...f, kind: v as Kind, app_id: "", secret: "" })} className="flex flex-wrap gap-x-6 gap-y-0">
              {(Object.keys(KINDS) as Kind[]).map((v) => (
                <Label key={v} className="min-h-11 cursor-pointer gap-2.5 text-[13px] font-normal"><RadioGroupItem value={v} />{KINDS[v].label}</Label>
              ))}
            </RadioGroup>
            <p className="text-xs text-muted-foreground">{k.where}</p>
          </fieldset>
        )}
        <Field label="名称"><Input required maxLength={50} value={f.name} placeholder="如：看板助手" onChange={(e) => setF({ ...f, name: e.target.value })} /></Field>
        {f.kind === "feishu_app" && (
          <Field label="版本" hint="国际版 Lark 的租户选 Lark（开放平台地址为 open.larksuite.com）。">
            <NativeSelect aria-label="飞书版本" value={f.brand} onChange={(brand) => setF({ ...f, brand })} options={[["feishu", "飞书"], ["lark", "Lark（国际版）"]]} />
          </Field>
        )}
        <div className="grid gap-4 sm:grid-cols-2">
          <Field label={k.idLabel}>
            <Input required maxLength={200} autoComplete="off" spellCheck={false} className="font-mono text-[13px]" value={f.app_id} onChange={(e) => setF({ ...f, app_id: e.target.value })} />
          </Field>
          <Field label={k.secretLabel} hint={bot ? `已保存（末 4 位 ${bot.secret_hint}），留空不修改。` : "加密保存，之后只显示末 4 位。"}>
            <Input required={!bot} type="password" autoComplete="new-password" spellCheck={false} maxLength={500} className="font-mono text-[13px]" value={f.secret} onChange={(e) => setF({ ...f, secret: e.target.value })} />
          </Field>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" size="sm" variant="outline" loading={t.busy} disabled={t.busy || !f.app_id.trim() || (!bot && !f.secret.trim())} onClick={test}>测试连接</Button>
          <span className="text-xs text-muted-foreground">用上面的凭据连接一次，成功后立即断开。企业微信会短暂挤掉正在运行的连接，随后自动重连。</span>
        </div>
        <ErrorBox error={t.error} />
        <fieldset className="grid gap-2.5">
          <legend className="mb-2 text-[13px] font-medium">群聊</legend>
          <CheckField checked={f.group_enabled} onChange={(group_enabled) => setF({ ...f, group_enabled })}>
            <span>在群里响应 @机器人<span className="ml-1.5 text-xs text-muted-foreground">只回答已绑定的成员；群里只给标题、编号、状态和链接，详情请私聊</span></span>
          </CheckField>
          {f.group_enabled && (
            <Field label="只在这些群里响应（可选）" hint="每行一个群 ID（企业微信 chatid / 飞书 chat_id）；留空表示所有群。">
              <Textarea rows={3} spellCheck={false} className="font-mono text-[13px]" value={f.allow} onChange={(e) => setF({ ...f, allow: e.target.value })} />
            </Field>
          )}
        </fieldset>
        <fieldset className="grid gap-2.5">
          <legend className="mb-2 text-[13px] font-medium">模型</legend>
          <CheckField checked={f.own} onChange={(own) => setF({ ...f, own })}>
            <span>单独指定模型<span className="ml-1.5 text-xs text-muted-foreground">{kbAllowed ? "不勾选时复用知识库的模型配置" : "超级管理员没有允许复用知识库模型，必须单独指定"}</span></span>
          </CheckField>
          {f.own && (
            <div className="grid gap-4 sm:grid-cols-2">
              <Field label="接口协议">
                <NativeSelect aria-label="接口协议" value={f.provider} onChange={(provider) => setF({ ...f, provider })} options={[["anthropic", "Anthropic"], ["openai", "OpenAI 兼容"]]} />
              </Field>
              <Field label="模型"><Input maxLength={100} value={f.model} placeholder="留空用默认模型" onChange={(e) => setF({ ...f, model: e.target.value })} /></Field>
              <Field label="接口地址（可选）" hint="必须是 https:// 开头"><Input type="url" spellCheck={false} className="font-mono text-[13px]" value={f.base_url} onChange={(e) => setF({ ...f, base_url: e.target.value })} /></Field>
              <Field label="API key" hint={bot?.llm?.key_hint && bot.llm.provider === f.provider ? `已保存（末 4 位 ${bot.llm.key_hint}），留空不修改。` : "加密保存，之后只显示末 4 位。"}>
                <Input type="password" autoComplete="new-password" spellCheck={false} className="font-mono text-[13px]" value={f.key} onChange={(e) => setF({ ...f, key: e.target.value })} />
              </Field>
            </div>
          )}
        </fieldset>
        <div className="grid gap-4 sm:grid-cols-2">
          <Field label="每人每日 token 上限" hint={`默认 200000，最大 ${limits.max_user_daily}（超级管理员设置）`}>
            <Input type="number" required min={1000} max={limits.max_user_daily} step={1000} value={f.user_daily_tokens} onChange={(e) => setF({ ...f, user_daily_tokens: e.target.value })} />
          </Field>
          <Field label="组织每日 token 上限" hint={`默认 2000000，组织内所有对话机器人合计，最大 ${limits.max_org_daily}`}>
            <Input type="number" required min={1000} max={limits.max_org_daily} step={1000} value={f.org_daily_tokens} onChange={(e) => setF({ ...f, org_daily_tokens: e.target.value })} />
          </Field>
        </div>
        <CheckField checked={f.enabled} onChange={(enabled) => setF({ ...f, enabled })}>启用</CheckField>
        <p className="text-xs text-muted-foreground">新建时会先用凭据连接一次，连接成功才保存。问答内容会发送到 IM 平台和模型服务商。同一个机器人只能在一个组织配置一次。</p>
        <ErrorBox error={a.error} />
        <div className="form-actions">
          <Button type="button" variant="ghost" onClick={onClose}>取消</Button>
          <Button type="submit" loading={a.busy} disabled={a.busy}>保存</Button>
        </div>
      </form>
    </FormDialog>
  );
}


type QrStart = { id: string; kind: Kind; qr_url: string; qr_svg: string; expires_in: number; experimental: boolean; qr_is_secret: boolean };
type QrState = { status: "pending" | "success" | "denied" | "expired" | "failed"; error: string | null; bot: ChatBot | null; test: { ok: boolean; error: string | null } | null };
const QR_STATUS: Record<QrState["status"], string> = { pending: "等待扫码确认", success: "已创建", denied: "已拒绝", expired: "二维码已过期", failed: "创建失败" };

/** 扫码创建：后端生成二维码 SVG 并代为轮询，凭据只在服务端加密保存 */
function QrDialog({ orgId, kind, onClose }: { orgId: string; kind: Kind; onClose: () => void }) {
  const [start, setStart] = useState<QrStart | null>(null);
  const [state, setState] = useState<QrState | null>(null);
  const [left, setLeft] = useState(0);
  const a = useAction();
  const begin = () =>
    a.run(async () => {
      setState(null);
      const r = await post<QrStart>(`/orgs/${orgId}/chat-bots/qr`, { kind });
      setStart(r);
      setLeft(r.expires_in);
    });
  // 打开即发起一次（开发模式 StrictMode 会双调 effect，用 ref 防重复发起）
  const started = useRef(false);
  useEffect(() => {
    if (!started.current) (started.current = true), begin();
  });
  const done = state && state.status !== "pending" && (state.status !== "success" || state.test);
  useEffect(() => {
    if (!start || done) return;
    const t = setInterval(() => setLeft((n) => Math.max(0, n - 1)), 1000);
    const p = setInterval(() => get<QrState>(`/chat-bot-qr/${start.id}`).then(setState).catch(() => {}), 2000);
    return () => (clearInterval(t), clearInterval(p));
  }, [start, done]);
  const wecom = kind === "wecom_aibot";
  const failed = state && ["denied", "expired", "failed"].includes(state.status);
  return (
    <FormDialog onClose={onClose} title={<>{wecom ? "企业微信扫码创建" : "飞书扫码创建"}{wecom && <Badge variant="warning" className="ml-2 align-middle">实验</Badge>}</>}
      desc={wecom
        ? "用企业微信扫码，确认「一键创建机器人」后自动回填 BotID 和 Secret。这个接口没有公开文档，随时可能失效；失败请改用手动填写。"
        : "用飞书扫码，确认应用名称和权限后自动创建企业自建应用并回填 App ID / App Secret。"}>
      <div className="grid justify-items-center gap-3">
        <ErrorBox error={a.error} />
        {wecom && start && !done && (
          <Notice tone="error">
            <b>二维码等同密钥，请勿外传。</b>{start.qr_is_secret ? "这张二维码里带着取回凭据用的编码，" : "企业微信的扫码接口没有公开文档，二维码可能带着取回凭据用的编码，"}拿到二维码（包括截图）的人可能拿到机器人的 Secret。请当面扫码，不要转发截图。
          </Notice>
        )}
        {start && !done && (
          <>
            <img src={`data:image/svg+xml;utf8,${encodeURIComponent(start.qr_svg)}`} alt="扫码创建二维码" width={240} height={240} className="rounded-lg border bg-white p-2" />
            <p className="text-sm">{state ? QR_STATUS[state.status] : QR_STATUS.pending}<span className="ml-2 text-muted-foreground tabular-nums">{Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")}</span></p>
            <a href={start.qr_url} target="_blank" rel="noreferrer noopener" className="text-xs text-primary underline-offset-2 hover:underline">在手机上打不开扫码？直接打开链接</a>
          </>
        )}
        {state?.status === "success" && state.test && (
          <Notice tone={state.test.ok ? "success" : "warning"}>
            已创建「{state.bot?.name}」（{state.bot?.app_id}）。请到「个人设置 → IM 绑定」生成绑定码，私聊机器人完成绑定。{state.test.ok ? "连接测试成功。" : `连接测试失败：${state.test.error ?? "未知错误"}。${wecom ? "" : "新建的飞书应用可能需要管理员发布版本、扩大可用范围后才能连上。"}`}
          </Notice>
        )}
        {wecom && state?.status === "success" && (
          <Notice tone="warning">安全起见，建议到企业微信管理后台 → 智能机器人 → 该机器人详情里<b>重置 Secret</b>，再在这里编辑机器人填入新 Secret。</Notice>
        )}
        {state?.status === "success" && !state.test && <p className="text-sm text-muted-foreground">已创建，正在测试连接…</p>}
        {failed && <Notice tone="error">{QR_STATUS[state!.status]}{state!.error ? `：${state!.error}` : ""}。可以重新扫码，或改用手动填写。</Notice>}
        {start && left === 0 && !done && <Notice tone="warning">二维码已过期，请重新生成。</Notice>}
      </div>
      <div className="form-actions">
        {(failed || (start && left === 0 && !done)) && <Button variant="outline" loading={a.busy} onClick={begin}>重新生成二维码</Button>}
        <Button variant={done ? "default" : "ghost"} onClick={onClose}>{done ? "完成" : "取消"}</Button>
      </div>
    </FormDialog>
  );
}

type Binding = { id: string; im_user_id: string; bot: { id: string; name: string; kind: Kind }; org: { id: string; name: string }; created_at: string };

/** 个人设置 → IM 绑定：生成一次性绑定码，查看、解绑已有绑定 */
export function ImBindingPanel() {
  const list = useLoad(() => get<{ items: Binding[]; code_expires_at: string | null }>("/me/chat-bindings"), []);
  const [code, setCode] = useState<{ code: string; expires_at: string } | null>(null);
  const a = useAction();
  const gen = () => a.run(async () => setCode(await post<{ code: string; expires_at: string }>("/me/chat-bind-code")));
  const unbind = (b: Binding) =>
    confirm(`确定解绑「${b.bot.name}」？解绑后在 IM 里找机器人会提示重新绑定。`) &&
    a.run(async () => {
      await del(`/me/chat-bindings/${b.id}`);
      list.setData((d) => ({ ...d, items: d.items.filter((x) => x.id !== b.id) }));
    });
  return (
    <Panel title="IM 绑定" desc="把企业微信 / 飞书账号绑定到看板账号后，就能在 IM 里和对话机器人聊天、查看板。机器人以你的看板权限查询，只能看到你本来就能看的内容。">
      <ErrorBox error={list.error || a.error} />
      <div className="grid gap-2">
        <div className="flex flex-wrap items-center gap-3">
          <Button size="sm" onClick={gen} disabled={a.busy}>{code ? "重新生成绑定码" : "生成绑定码"}</Button>
          {code && <span className="rounded-md border bg-muted/60 px-3 py-1 font-mono text-lg font-semibold tracking-[0.2em]" aria-label="绑定码">{code.code}</span>}
        </div>
        <p className="text-xs text-muted-foreground">
          {code
            ? <>在企业微信或飞书里<strong className="font-medium text-foreground">私聊</strong>机器人，发送「绑定 {code.code}」。10 分钟内有效（{fmtTime(code.expires_at)} 前），只能用一次，不要发到群里。</>
            : list.data?.code_expires_at ? `已有一个未使用的绑定码（${fmtTime(list.data.code_expires_at)} 过期），重新生成会让旧码失效。` : "绑定码 8 位，10 分钟内有效、只能用一次。"}
        </p>
      </div>
      {list.data && (list.data.items.length ? (
        <ul className="divide-y rounded-lg border">
          {list.data.items.map((b) => (
            <li key={b.id} className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 px-4 py-3">
              <div className="grid min-w-0 gap-0.5">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-medium">{b.bot.name}</span>
                  <Badge variant="outline" className="font-normal">{KINDS[b.bot.kind]?.label ?? b.bot.kind}</Badge>
                  <span className="text-xs text-muted-foreground">{b.org.name}</span>
                </div>
                <span className="font-mono text-xs text-muted-foreground [overflow-wrap:anywhere]">IM 账号 {b.im_user_id} · {fmtTime(b.created_at)} 绑定</span>
              </div>
              <Button size="sm" variant="ghost" className="text-destructive hover:text-destructive" disabled={a.busy} onClick={() => unbind(b)}>解绑</Button>
            </li>
          ))}
        </ul>
      ) : <p className="text-sm text-muted-foreground">还没有绑定任何 IM 账号。</p>)}
    </Panel>
  );
}
