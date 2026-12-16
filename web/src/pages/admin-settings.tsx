// 系统设置（超级管理员，api.md §15 GET / PUT /admin/settings）：按领域分组，宽屏左侧锚点导航、窄屏顶部横排；
// 每组顶部给状态摘要。每组改成草稿 + 独立保存，保存时按改动过的控件发出与改版前相同的请求体
// （原来即时保存的开关 / 下拉，各自仍单独发一次；原来的表单整块提交）。有未保存修改时离开页面先确认。
import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react";
import { CircleCheck, CircleX, TriangleAlert } from "lucide-react";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { ApiError, get, post, put } from "../api";
import { CheckField, ErrorBox, Loading, NativeSelect, Notice, toast, useAction, useLoad } from "../ui";

type KbSettings = {
  enabled: boolean; provider: "anthropic" | "openai"; stream: "auto" | "on" | "off"; mode: "manual" | "auto"; base_url: string; model: string; effort: string; rpm: number;
  api_key_set: boolean; api_key_last4: string | null; api_key_source: "env" | "db" | null; active: boolean;
};
type StorageSettings = {
  backend: "local" | "s3"; endpoint: string | null; region: string | null; bucket: string | null; access_key_id: string | null;
  secret_set: boolean; secret_last4: string | null; prefix: string; path_style: boolean;
};
type ChatSettings = { allow_kb_llm: boolean; allow_wecom_qr: boolean; daily_tokens: number; max_user_daily: number; max_org_daily: number };
type Settings = { signup_mode: "email" | "username" | "both"; allow_signup: boolean; kb: KbSettings; storage: StorageSettings; chat: ChatSettings; warning?: string };
const SIGNUP_MODES: [Settings["signup_mode"], string][] = [["email", "只能用邮箱注册（默认）"], ["username", "用用户名注册，邮箱选填"], ["both", "用户名或邮箱，至少填一个"]];
const SIGNUP_SHORT: Record<Settings["signup_mode"], string> = { email: "只能用邮箱", username: "用户名，邮箱选填", both: "用户名或邮箱" };

const GROUPS = [["account", "账号与注册"], ["kb", "知识库模型"], ["storage", "附件存储"], ["chat", "对话机器人"]] as const;
type GroupId = (typeof GROUPS)[number][0];
const LEAVE = "系统设置里有未保存的修改，离开后会丢失。确定离开？";

/** 系统管理页切 Tab 前查询：系统设置里是否有未保存的修改 */
let unsaved = false;
export const hasUnsavedSettings = () => unsaved;

/** 一组设置的草稿：saved 是最近一次从服务端拿到的值，f 是正在编辑的值 */
function useDraft<T extends Record<string, string | boolean>>(init: () => T) {
  const [saved, setSaved] = useState(init);
  const [f, setF] = useState(saved);
  const changed = (k: keyof T) => f[k] !== saved[k];
  return {
    f, changed,
    count: (Object.keys(f) as (keyof T)[]).filter(changed).length,
    set: (p: Partial<T>) => setF((x) => ({ ...x, ...p })),
    reset: () => setF(saved),
    commit: (v: T) => (setSaved(v), setF(v)),
  };
}

export function SystemSettings() {
  const d = useLoad(() => get<Settings>("/admin/settings"), []);
  const [dirty, setDirty] = useState<Partial<Record<GroupId, number>>>({});
  const onDirty = useCallback((id: GroupId, n: number) => setDirty((x) => (x[id] === n ? x : { ...x, [id]: n })), []);
  const total = Object.values(dirty).reduce((s, n) => s + (n ?? 0), 0);

  // 离开提示：关页 / 刷新走 beforeunload；站内链接（侧栏、面包屑等）在捕获阶段拦下确认
  useEffect(() => {
    unsaved = total > 0;
    if (!total) return;
    const before = (e: BeforeUnloadEvent) => { e.preventDefault(); e.returnValue = ""; };
    const click = (e: MouseEvent) => {
      const a = (e.target as Element | null)?.closest?.("a[href]");
      if (!a || a.getAttribute("href")!.startsWith("#") || a.getAttribute("target") === "_blank") return;
      if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      if (!confirm(LEAVE)) { e.preventDefault(); e.stopPropagation(); }
    };
    addEventListener("beforeunload", before);
    document.addEventListener("click", click, true);
    return () => { unsaved = false; removeEventListener("beforeunload", before); document.removeEventListener("click", click, true); };
  }, [total]);

  if (!d.data) return d.error ? <ErrorBox error={d.error} /> : <Loading />;
  return (
    <div className="grid gap-5 xl:grid-cols-[188px_minmax(0,1fr)] xl:items-start xl:gap-8">
      <GroupNav dirty={dirty} />
      <div className="grid max-w-4xl min-w-0 gap-6">
        <AccountGroup data={d.data} onSaved={d.reload} onDirty={onDirty} />
        <KbGroup kb={d.data.kb} onSaved={d.reload} onDirty={onDirty} />
        <StorageGroup s={d.data.storage} onSaved={d.reload} onDirty={onDirty} />
        <ChatGroup c={d.data.chat} onSaved={d.reload} onDirty={onDirty} />
      </div>
    </div>
  );
}

/** 分组导航：≥1280 左侧竖排吸顶，以下顶部横排吸顶（Sticky-Glass 例外）；随滚动高亮当前分组，有未保存修改的分组带圆点 */
function GroupNav({ dirty }: { dirty: Partial<Record<GroupId, number>> }) {
  const [active, setActive] = useState<GroupId>("account");
  useEffect(() => {
    const on = () => {
      let cur: GroupId = GROUPS[0][0];
      for (const [id] of GROUPS) if ((document.getElementById(id)?.getBoundingClientRect().top ?? 1e9) < 160) cur = id;
      if (innerHeight + scrollY >= document.documentElement.scrollHeight - 4) cur = GROUPS[GROUPS.length - 1][0];
      setActive(cur);
    };
    on();
    addEventListener("scroll", on, { passive: true });
    return () => removeEventListener("scroll", on);
  }, []);
  const go = (id: GroupId) => {
    document.getElementById(id)?.scrollIntoView({ behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
    setActive(id);
  };
  return (
    <nav aria-label="设置分组" className="sticky top-14 z-20 -mx-4 border-b bg-background/95 px-4 backdrop-blur-sm sm:-mx-6 sm:px-6 lg:top-[60px] lg:-mx-8 lg:px-8 xl:top-[84px] xl:mx-0 xl:border-0 xl:bg-transparent xl:px-0 xl:backdrop-blur-none">
      <ul className="flex gap-1 overflow-x-auto py-2 [scrollbar-width:none] xl:flex-col xl:py-0">
        {GROUPS.map(([id, name]) => (
          <li key={id} className="flex-none">
            <a href={`#${id}`} aria-current={active === id ? "true" : undefined} onClick={(e) => (e.preventDefault(), go(id))}
              className={cn("flex items-center gap-2 rounded-[10px] px-2.5 py-2 text-sm font-medium whitespace-nowrap text-muted-foreground transition-colors hover:bg-secondary hover:text-foreground",
                active === id && "bg-primary-soft text-primary hover:bg-primary-soft hover:text-primary")}>
              {name}
              {!!dirty[id] && <span className="size-1.5 rounded-full bg-primary" aria-label={`${dirty[id]} 项未保存`} />}
            </a>
          </li>
        ))}
      </ul>
    </nav>
  );
}

// ---------- 分组骨架 ----------

function Group({ id, title, lead, summary, actions, children, onSubmit, bar }: {
  id: GroupId; title: string; lead: ReactNode; summary: ReactNode; actions?: ReactNode; children: ReactNode;
  onSubmit: (e: FormEvent) => void; bar: ReactNode;
}) {
  return (
    <section id={id} aria-labelledby={`${id}-title`} className="surface scroll-mt-[124px] lg:scroll-mt-[128px] xl:scroll-mt-[84px]">
      <form onSubmit={onSubmit}>
        <header className="grid gap-3 px-5 pt-5 pb-4 sm:px-6">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="max-w-[72ch] min-w-0">
              <h2 id={`${id}-title`} className="text-base leading-snug font-bold">{title}</h2>
              <p className="mt-1 text-[13px] text-muted-foreground">{lead}</p>
            </div>
            {actions}
          </div>
          <dl className="flex flex-wrap gap-x-5 gap-y-1.5 text-[13px]" aria-label="当前状态">{summary}</dl>
        </header>
        <div className="flex flex-col gap-6 border-t px-5 py-5 sm:px-6">{children}</div>
        {bar}
      </form>
    </section>
  );
}

/** 状态摘要的一项：雾灰标签 + 值；tone 给连接结果、风险开关上色 */
function Stat({ k, children, tone }: { k: string; children: ReactNode; tone?: "ok" | "bad" | "warn" | "muted" }) {
  return (
    <div className="flex min-w-0 items-center gap-1.5">
      <dt className="text-faint">{k}</dt>
      <dd className={cn("flex min-w-0 items-center gap-1 font-medium tabular-nums [&_svg]:size-3.5 [&_svg]:shrink-0",
        tone === "ok" && "text-success", tone === "bad" && "text-destructive", tone === "warn" && "text-warning", tone === "muted" && "text-muted-foreground")}>{children}</dd>
    </div>
  );
}

/** 组内小节：小标题 + 内容 */
function Sub({ title, desc, children }: { title: string; desc?: ReactNode; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <div>
        <h3 className="text-sm font-semibold">{title}</h3>
        {desc && <p className="mt-0.5 max-w-[72ch] text-xs text-muted-foreground">{desc}</p>}
      </div>
      {children}
    </div>
  );
}

/** 影响较大的设置：与普通设置分开，1px 红色细框 + 浅红底 */
function Risky({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4 rounded-[10px] border border-destructive/30 bg-destructive/[0.03] p-4">
      <h3 className="flex items-center gap-1.5 text-sm font-semibold text-destructive"><TriangleAlert className="size-4" />{title}</h3>
      {children}
    </div>
  );
}

const Dirty = () => (
  <span className="inline-flex items-center gap-1 text-xs font-medium text-primary"><span aria-hidden className="size-1.5 rounded-full bg-primary" />已修改</span>
);

/** 同 ui.tsx Field，多一个「已修改」标记；min-w-0 + 断行，长提示（URL、code）不撑破两列网格 */
function F({ label, hint, dirty, children, className }: { label: string; hint?: ReactNode; dirty?: boolean; children: ReactNode; className?: string }) {
  return (
    <label className={cn("grid min-w-0 grid-cols-[minmax(0,1fr)] content-start gap-2", className)}>
      <span className="flex items-center gap-2 text-[13px] font-medium">{label}{dirty && <Dirty />}</span>
      {children}
      {hint && <span className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{hint}</span>}
    </label>
  );
}

/** 每组底部的保存条：有改动时吸在视口底部（1024 以下停在底部标签栏上方） */
function SaveBar({ count, busy, onReset }: { count: number; busy: boolean; onReset: () => void }) {
  return (
    <div className={cn("flex flex-wrap items-center gap-x-3 gap-y-2 rounded-b-[14px] border-t px-5 py-3 sm:px-6",
      count > 0 && "sticky bottom-0 z-10 bg-card/95 backdrop-blur-sm max-lg:bottom-[calc(48px+max(8px,env(safe-area-inset-bottom)))]")}>
      <Button type="submit" loading={busy} disabled={busy || !count}>保存</Button>
      {count > 0 && <Button type="button" variant="ghost" disabled={busy} onClick={onReset}>撤销修改</Button>}
      <span className={cn("text-[13px] tabular-nums", count ? "font-medium text-primary" : "text-faint")} role="status">{count ? `${count} 项未保存` : "没有未保存的修改"}</span>
    </div>
  );
}

/** 测试连接：按钮 + 紧挨着的结果 */
function TestRow({ note, disabled, busy, onTest, result, error }: {
  note: ReactNode; disabled: boolean; busy: boolean; onTest: () => void; result: { ok: boolean; text: ReactNode } | null; error: unknown;
}) {
  return (
    <div className="grid gap-2 rounded-[10px] bg-secondary/60 px-4 py-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <Button type="button" variant="outline" size="sm" loading={busy} disabled={disabled} onClick={onTest}>测试连接</Button>
        {result
          ? <span className={cn("flex items-center gap-1.5 text-[13px] font-medium", result.ok ? "text-success" : "text-destructive")} role="status">
              {result.ok ? <CircleCheck className="size-4 shrink-0" /> : <CircleX className="size-4 shrink-0" />}{result.ok ? "连接成功" : "连接失败"}
            </span>
          : <span className="text-xs text-muted-foreground">{note}</span>}
      </div>
      {result && <p className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{result.text}</p>}
      <ErrorBox error={error} />
    </div>
  );
}

type GroupProps = { onSaved: () => void; onDirty: (id: GroupId, n: number) => void };
const useReportDirty = (id: GroupId, n: number, onDirty: GroupProps["onDirty"]) => useEffect(() => onDirty(id, n), [id, n, onDirty]);
const onOff = (v: boolean) => (v ? "开启" : "关闭");

// ---------- 账号与注册 ----------

function AccountGroup({ data, onSaved, onDirty }: GroupProps & { data: Settings }) {
  const dr = useDraft(() => ({ signup_mode: data.signup_mode as string }));
  const a = useAction();
  useReportDirty("account", dr.count, onDirty);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    void a.run(async () => {
      const r = await put<Settings>("/admin/settings", { signup_mode: dr.f.signup_mode });
      dr.commit({ signup_mode: r.signup_mode });
      toast.ok("已保存");
      onSaved();
    });
  };
  return (
    <Group id="account" title="账号与注册" lead="影响注册页显示的字段；已有账号不受影响，用户名或邮箱都能登录。" onSubmit={submit}
      summary={<>
        <Stat k="注册方式">{SIGNUP_SHORT[data.signup_mode]}</Stat>
        <Stat k="自助注册" tone={data.allow_signup ? undefined : "muted"}>{data.allow_signup ? "开放" : "仅邀请链接"}</Stat>
      </>}
      bar={<SaveBar count={dr.count} busy={a.busy} onReset={dr.reset} />}>
      <F label="新用户注册时" dirty={dr.changed("signup_mode")} className="max-w-md">
        <NativeSelect aria-label="注册方式" value={dr.f.signup_mode as Settings["signup_mode"]} disabled={a.busy} onChange={(v) => dr.set({ signup_mode: v })} options={SIGNUP_MODES} />
      </F>
      {!data.allow_signup && <Notice tone="info">服务器设置了 ALLOW_SIGNUP=0：只能凭邀请链接注册，此处仍决定注册页的字段。</Notice>}
      <ErrorBox error={a.error} />
    </Group>
  );
}

// ---------- 知识库模型 ----------

const KB_MODES: [KbSettings["mode"], string][] = [["manual", "手动（在文档 / 需求 / Bug 上点按钮，默认）"], ["auto", "自动（需求完成、Bug 修复、文档发布时）"]];
const KB_PROVIDERS: [KbSettings["provider"], string][] = [["anthropic", "Anthropic 原生（/v1/messages）"], ["openai", "OpenAI 兼容（/v1/chat/completions）"]];
const KB_STREAMS: [KbSettings["stream"], string][] = [["auto", "自动（默认）"], ["on", "开启"], ["off", "关闭"]];
const STREAM_SHORT: Record<KbSettings["stream"], string> = { auto: "自动", on: "开启", off: "关闭" };
type KbTest = { ok: boolean; ms: number; url: string; stream: boolean; model?: string; error?: string };
const EFFORTS: [string, string][] = [["low", "low（默认，最省）"], ["medium", "medium"], ["high", "high"], ["xhigh", "xhigh"], ["max", "max（最贵）"]];
/** 原「表单」里的字段：任一改动时整块按原表单的请求体提交 */
const KB_FORM = ["provider", "stream", "base_url", "model", "effort", "rpm", "api_key"] as const;
const kbInit = (kb: KbSettings) => ({ enabled: kb.enabled, mode: kb.mode as string, provider: kb.provider as string, stream: kb.stream as string, base_url: kb.base_url, model: kb.model, effort: kb.effort, rpm: String(kb.rpm), api_key: "" });

/** 知识库提炼：调用 Anthropic Messages API 或 OpenAI 兼容 Chat Completions。提炼方式默认手动（组织管理员 / 超管在详情页点「提炼为知识」）。api key 只写不读：只显示是否已设置与末 4 位 */
function KbGroup({ kb, onSaved, onDirty }: GroupProps & { kb: KbSettings }) {
  const dr = useDraft(() => kbInit(kb));
  const { f } = dr;
  const a = useAction();
  const t = useAction();
  const [test, setTest] = useState<KbTest | null>(null);
  useReportDirty("kb", dr.count, onDirty);
  const formDirty = KB_FORM.some((k) => dr.changed(k));
  const runTest = () => t.run(async () => { setTest(null); setTest(await post<KbTest>("/admin/settings/kb/test", {})); });
  const send = async (body: Record<string, unknown>) => {
    const r = await put<Settings>("/admin/settings", { kb: body });
    if (r.warning) toast.err(r.warning);
    return r;
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const rpm = Number(f.rpm);
    if (formDirty && (!Number.isInteger(rpm) || rpm < 1 || rpm > 600)) return a.setError(new ApiError(400, "validation_failed", "每分钟上限需是 1–600 的整数"));
    void a.run(async () => {
      let r: Settings | undefined;
      // 先存连接参数，再改提炼方式、启用开关；服务端会按 provider 规整 base_url（去掉 /v1 与接口路径），保存后回填规整后的值
      if (formDirty) r = await send({ provider: f.provider, stream: f.stream, base_url: f.base_url, model: f.model, effort: f.effort, rpm, ...(f.api_key.trim() ? { api_key: f.api_key.trim() } : {}) });
      if (dr.changed("mode")) r = await send({ mode: f.mode });
      if (dr.changed("enabled")) r = await send({ enabled: f.enabled });
      if (r) dr.commit(kbInit(r.kb));
      toast.ok("已保存");
      onSaved();
    });
  };
  const clearKey = () => a.run(async () => { await send({ clear_api_key: true }); toast.ok("已清除 API key"); onSaved(); });
  const keyText = kb.api_key_source === "env" ? `来自环境变量 ANTHROPIC_API_KEY（末 4 位 ${kb.api_key_last4}）` : kb.api_key_set ? `已设置（末 4 位 ${kb.api_key_last4}）` : "未设置";
  return (
    <Group id="kb" title="知识库模型" onSubmit={submit}
      lead="把需求、Bug、文档页面、成员提交的内容交给大模型提炼成大白话，收进「知识库」。"
      actions={<label className="flex items-center gap-2.5 text-[13px] font-medium">
        <Switch checked={f.enabled} disabled={a.busy} onCheckedChange={(v) => dr.set({ enabled: v })} aria-label="启用知识库提炼" />
        {f.enabled ? "已启用" : "未启用"}{dr.changed("enabled") && <Dirty />}
      </label>}
      summary={<>
        <Stat k="状态" tone={!kb.enabled ? "muted" : kb.active ? "ok" : "warn"}>{!kb.enabled ? "未启用" : kb.active ? "已启用" : "已启用，缺 API key"}</Stat>
        <Stat k="接口">{kb.provider === "openai" ? "OpenAI 兼容" : "Anthropic 原生"}</Stat>
        {kb.provider === "openai" && <Stat k="流式">{STREAM_SHORT[kb.stream]}</Stat>}
        <Stat k="提炼">{kb.mode === "auto" ? "自动" : "手动"}</Stat>
        <Stat k="API key" tone={kb.api_key_set ? undefined : "warn"}>{kb.api_key_source === "env" ? `环境变量，末 4 位 ${kb.api_key_last4}` : kb.api_key_set ? `末 4 位 ${kb.api_key_last4}` : "未设置"}</Stat>
        {test && <Stat k="连接" tone={test.ok ? "ok" : "bad"}>{test.ok ? <CircleCheck /> : <CircleX />}{test.ok ? `已连接 ${test.ms} ms` : "连接失败"}</Stat>}
      </>}
      bar={<SaveBar count={dr.count} busy={a.busy} onReset={dr.reset} />}>
      <p className="max-w-[72ch] text-[13px] text-muted-foreground">默认手动：组织管理员或超级管理员在文档 / 需求 / Bug 详情右栏点「提炼为知识」；也可以改成自动。成员通过 MCP 或 API 提交的内容两种方式下都会提炼。</p>
      <F label="提炼方式" dirty={dr.changed("mode")} className="-mt-2 max-w-xl" hint={f.mode === "auto" ? "自动：需求验收完成、Bug 修复或关闭、发布或改版报告 / 知识文档 / 流程图 / 架构图 / 接口文档时自动入队；也可以手动点按钮。" : "手动：只有在详情页点「提炼为知识」的内容才会提炼，不会自动处理每个需求、Bug、文档。"}>
        <NativeSelect aria-label="提炼方式" value={f.mode as KbSettings["mode"]} disabled={a.busy} onChange={(v) => dr.set({ mode: v })} options={KB_MODES} />
      </F>
      <Notice tone="warning">启用后，上述内容（标题、正文、评论、处理记录，单条最多约 3 万字）会发送到下面配置的模型服务（{kb.base_url}）。请确认这符合你们的数据外发要求。</Notice>
      {kb.provider === "openai" && !kb.api_key_set
        ? <Notice tone="warning">OpenAI 兼容接口还没有 key：请填写网关 key（不会使用 ANTHROPIC_API_KEY 环境变量）。{kb.enabled && "在此之前只入队，不调用。"}</Notice>
        : kb.enabled && !kb.active && <Notice tone="info">已启用但还没有 API key：只入队，不调用。</Notice>}
      <Sub title="模型连接">
        <div className="grid items-start gap-x-4 gap-y-5 sm:grid-cols-2">
          <F label="接口类型" dirty={dr.changed("provider")} hint={f.provider === "openai" ? "OpenAI 兼容：Authorization: Bearer 鉴权，用 response_format 约束输出 JSON；网关不支持 json_schema 时自动降级。" : "Anthropic 原生：x-api-key 鉴权，结构化输出 + effort。"}>
            <NativeSelect aria-label="接口类型" value={f.provider as KbSettings["provider"]} onChange={(v) => dr.set({ provider: v })} options={KB_PROVIDERS} />
          </F>
          <F label="模型" dirty={dr.changed("model")} hint="填网关上的模型名，如 claude-opus-5-5、gpt-…；默认 claude-opus-5-5">
            <Input value={f.model} onChange={(e) => dr.set({ model: e.target.value })} required />
          </F>
          <F label="服务地址（base_url）" dirty={dr.changed("base_url")} className="sm:col-span-2" hint={f.provider === "openai"
            ? <>会请求 <code>{"{base_url}"}/v1/chat/completions</code>，填网关的 OpenAI 兼容入口（如 https://gw.example.com/openai）。末尾的 /v1 或 /v1/chat/completions 保存时会自动去掉。服务器访问外网遵循 HTTPS_PROXY 环境变量。</>
            : <>会请求 <code>{"{base_url}"}/v1/messages</code>，要填 Claude / Anthropic 原生接口的地址（默认 https://api.anthropic.com，或网关上的 Anthropic 原生入口），不要填 OpenAI 兼容地址（如 …/openai）。末尾的 /v1 或 /v1/messages 保存时会自动去掉。服务器访问外网遵循 HTTPS_PROXY 环境变量。</>}>
            <Input value={f.base_url} onChange={(e) => dr.set({ base_url: e.target.value })} required inputMode="url" />
          </F>
          <F label="思考深度（effort）" dirty={dr.changed("effort")} hint={f.provider === "openai" ? "仅 Anthropic 原生接口生效，OpenAI 兼容下忽略。" : undefined}>
            <NativeSelect aria-label="思考深度" value={f.effort} onChange={(v) => dr.set({ effort: v })} options={EFFORTS} />
          </F>
          <F label="每分钟最多调用次数" dirty={dr.changed("rpm")}>
            <Input type="number" min={1} max={600} value={f.rpm} onChange={(e) => dr.set({ rpm: e.target.value })} required />
          </F>
          {f.provider === "openai" && <F label="流式" dirty={dr.changed("stream")} className="sm:col-span-2" hint="部分网关只支持流式。自动：先按非流式请求，网关报错要求 stream 时自动改用流式并记住；开启 / 关闭：固定用或不用。">
            <NativeSelect aria-label="流式" value={f.stream as KbSettings["stream"]} onChange={(v) => dr.set({ stream: v })} options={KB_STREAMS} className="sm:max-w-[calc(50%-8px)]" />
          </F>}
          <F label="API key" dirty={dr.changed("api_key")} className="sm:col-span-2" hint={<>当前：{keyText}。只能写入、不能读出，存库前用服务器 SECRET_KEY 派生的密钥加密；{kb.provider === "openai" ? "OpenAI 兼容接口只用这里填的网关 key，不使用 ANTHROPIC_API_KEY 环境变量。" : "设置了环境变量 ANTHROPIC_API_KEY 时以环境变量为准（仅 Anthropic 原生接口）。"}</>}>
            <div className="flex flex-wrap items-center gap-2">
              <Input type="password" autoComplete="off" value={f.api_key} onChange={(e) => dr.set({ api_key: e.target.value })} className="min-w-0 flex-[1_1_240px]"
                placeholder={kb.api_key_set ? "留空 = 不修改" : "sk-ant-…"} disabled={kb.api_key_source === "env"} />
              {kb.api_key_source === "db" && <Button type="button" variant="ghost-destructive" size="sm" disabled={a.busy} onClick={() => void clearKey()}>清除库里的 API key</Button>}
            </div>
          </F>
        </div>
        <TestRow busy={t.busy} disabled={t.busy || a.busy || !kb.api_key_set} onTest={() => void runTest()} error={t.error}
          note={!kb.api_key_set ? "保存 API key 后才能测试。" : formDirty ? "测试用的是已保存的配置，新改的参数要先保存。" : "用已保存的配置发一次最小请求。"}
          result={test && { ok: test.ok, text: test.ok ? `${test.ms} ms，模型 ${test.model}，${test.stream ? "流式" : "非流式"}：${test.url}` : `${test.ms} ms，${test.stream ? "流式" : "非流式"}：${test.error}；请求地址 ${test.url}` }} />
      </Sub>
      <ErrorBox error={a.error} />
    </Group>
  );
}

// ---------- 附件存储 ----------

const STORAGE_BACKENDS: [StorageSettings["backend"], string][] = [["local", "本机磁盘（默认，UPLOAD_DIR）"], ["s3", "S3 兼容对象存储（AWS S3 / Cloudflare R2 / MinIO）"]];
const storageInit = (s: StorageSettings) => ({ backend: s.backend as string, endpoint: s.endpoint ?? "", region: s.region ?? "auto", bucket: s.bucket ?? "", access_key_id: s.access_key_id ?? "", secret_access_key: "", prefix: s.prefix, path_style: s.path_style });
const storageName = (s: StorageSettings) =>
  s.backend === "local" ? "本机磁盘" : /r2\.cloudflarestorage\.com/.test(s.endpoint ?? "") ? "Cloudflare R2" : /amazonaws\.com/.test(s.endpoint ?? "") ? "AWS S3" : "S3 兼容对象存储";

/** 附件存储：事项 / Bug 附件、正文与评论里的图片等文件（页面 HTML 不在内）。切换只影响新上传的文件，老文件留在原处照常读写删。secret 只写不读 */
function StorageGroup({ s, onSaved, onDirty }: GroupProps & { s: StorageSettings }) {
  const dr = useDraft(() => storageInit(s));
  const { f } = dr;
  const a = useAction();
  const t = useAction();
  const [test, setTest] = useState<{ ok: boolean; ms: number; error?: string } | null>(null);
  useReportDirty("storage", dr.count, onDirty);
  const s3 = f.backend === "s3";
  const submit = (e: FormEvent) => {
    e.preventDefault();
    // 本机存储时只在填了 S3 参数时一并保存（方便先保存、测试，再切换）
    const fields = f.endpoint.trim() ? { endpoint: f.endpoint, region: f.region, bucket: f.bucket, access_key_id: f.access_key_id, prefix: f.prefix, path_style: f.path_style } : {};
    save({ backend: f.backend, ...fields, ...(f.secret_access_key.trim() ? { secret_access_key: f.secret_access_key.trim() } : {}) });
  };
  // 已有对象存储附件时改 endpoint / 凭据等会被 409 storage_in_use 拦下：弹二次确认，确认后带 force 重新提交
  const [risk, setRisk] = useState<{ message: string; body: Record<string, unknown> } | null>(null);
  const save = (body: Record<string, unknown>) => void a.run(async () => {
    let r: Settings;
    try {
      r = await put<Settings>("/admin/settings", { storage: body });
    } catch (e) {
      if (e instanceof ApiError && e.code === "storage_in_use" && !body.force) return setRisk({ message: e.message, body });
      throw e;
    }
    setRisk(null);
    setTest(null);
    toast.ok("已保存");
    dr.commit(storageInit(r.storage));
    onSaved();
  });
  const runTest = () => t.run(async () => { setTest(null); setTest(await post<{ ok: boolean; ms: number; error?: string }>("/admin/settings/storage/test", {})); });
  const connDirty = (["endpoint", "region", "bucket", "access_key_id", "secret_access_key", "prefix", "path_style"] as const).some((k) => dr.changed(k));
  return (
    <Group id="storage" title="附件存储" onSubmit={submit}
      lead="事项、Bug 的附件以及正文和评论里的图片存在哪里（页面 HTML 不在内）。"
      summary={<>
        <Stat k="存储位置">{storageName(s)}</Stat>
        {s.backend === "s3" && s.bucket && <Stat k="Bucket">{s.bucket}</Stat>}
        <Stat k="Secret" tone={s.secret_set ? undefined : "muted"}>{s.secret_set ? `末 4 位 ${s.secret_last4}` : "未设置"}</Stat>
        <Stat k="连接" tone={!test ? "muted" : test.ok ? "ok" : "bad"}>{test && (test.ok ? <CircleCheck /> : <CircleX />)}{!test ? "未测试" : test.ok ? `已连接 ${test.ms} ms` : "连接失败"}</Stat>
      </>}
      bar={<SaveBar count={dr.count} busy={a.busy} onReset={dr.reset} />}>
      <Risky title="切换存储位置">
        <p className="max-w-[72ch] text-[13px] text-muted-foreground">默认存本机磁盘；改成对象存储后，新文件写入 bucket，老文件留在原处照常可读可删。网页上传仍经过本服务器校验后再写入；MCP 上传时由服务器签发 10 分钟有效的上传地址直传 bucket，MCP 拿不到密钥。</p>
        <F label="存储位置" dirty={dr.changed("backend")} className="max-w-xl" hint={s.backend === "s3" ? "当前：对象存储。下载经本服务器鉴权后 302 跳到 5 分钟有效的签名地址。" : "当前：本机磁盘。"}>
          <NativeSelect aria-label="存储位置" value={f.backend as StorageSettings["backend"]} onChange={(v) => dr.set({ backend: v })} options={STORAGE_BACKENDS} />
        </F>
        {dr.changed("backend") && <Notice tone="warning">保存后新上传的文件写到{s3 ? "对象存储" : "本机磁盘"}；老文件留在原处照常可读可删。</Notice>}
      </Risky>
      <Sub title="对象存储连接" desc="选本机磁盘时也可以先填好这里保存、测试，再切换存储位置。已有附件存在对象存储里时，改连接参数需要二次确认。">
        <div className="grid items-start gap-x-4 gap-y-5 sm:grid-cols-2">
          <F label="Endpoint" dirty={dr.changed("endpoint")} className="sm:col-span-2" hint={<>R2：<code>https://&lt;account_id&gt;.r2.cloudflarestorage.com</code>；AWS：<code>https://s3.&lt;region&gt;.amazonaws.com</code>；只填协议和主机，不带 bucket 和路径。</>}>
            <Input value={f.endpoint} onChange={(e) => dr.set({ endpoint: e.target.value })} required={s3} inputMode="url" placeholder="https://<account_id>.r2.cloudflarestorage.com" />
          </F>
          <F label="Region" dirty={dr.changed("region")} hint="R2 填 auto；AWS 填 bucket 所在区域，如 ap-southeast-1。">
            <Input value={f.region} onChange={(e) => dr.set({ region: e.target.value })} required={s3} />
          </F>
          <F label="Bucket" dirty={dr.changed("bucket")} hint="不需要公开读，也不需要配置 CORS。">
            <Input value={f.bucket} onChange={(e) => dr.set({ bucket: e.target.value })} required={s3} />
          </F>
          <F label="Key 前缀（可选）" dirty={dr.changed("prefix")} hint="如 kanban/，对象 key 为 前缀 + 随机名。">
            <Input value={f.prefix} onChange={(e) => dr.set({ prefix: e.target.value })} placeholder="kanban/" />
          </F>
          <F label="Access Key ID" dirty={dr.changed("access_key_id")}>
            <Input value={f.access_key_id} onChange={(e) => dr.set({ access_key_id: e.target.value })} required={s3} autoComplete="off" />
          </F>
          <F label="Secret Access Key" dirty={dr.changed("secret_access_key")} className="sm:col-span-2" hint={<>当前：{s.secret_set ? `已设置（末 4 位 ${s.secret_last4}）` : "未设置"}。只能写入、不能读出，存库前用服务器 SECRET_KEY 派生的密钥加密。</>}>
            <Input type="password" autoComplete="off" value={f.secret_access_key} onChange={(e) => dr.set({ secret_access_key: e.target.value })}
              placeholder={s.secret_set ? "留空 = 不修改" : ""} required={s3 && !s.secret_set} />
          </F>
          <div className="grid gap-2 sm:col-span-2">
            <div className="flex items-center gap-2">
              <CheckField checked={f.path_style} onChange={(v) => dr.set({ path_style: v })}>Path-style 地址（Cloudflare R2、MinIO 等推荐勾选；AWS S3 可不勾）</CheckField>
              {dr.changed("path_style") && <Dirty />}
            </div>
            {f.endpoint.toLowerCase().includes("r2.cloudflarestorage.com") && !f.path_style && (
              <Notice tone="warning">检测到 Cloudflare R2 域名，建议勾选上方的「Path-style 地址」，以避免虚拟主机域名（bucket.xxx.r2.cloudflarestorage.com）导致 TLS 握手失败。</Notice>
            )}
          </div>
        </div>
        <TestRow busy={t.busy} disabled={t.busy || a.busy || !s.secret_set || connDirty} onTest={() => void runTest()} error={t.error}
          note={connDirty ? "连接参数有未保存修改，请先点击下方「保存」再测试连接" : !s.secret_set ? "保存 Secret 后才能测试。" : "用已保存的配置写入、读取、删除一个临时对象。"}
          result={connDirty ? null : test && { ok: test.ok, text: test.ok ? `${test.ms} ms：写入、读取、删除临时对象均正常。` : `${test.ms} ms：${test.error}` }} />
      </Sub>
      <ErrorBox error={a.error} />
      <AlertDialog open={risk !== null} onOpenChange={(o) => !o && setRisk(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>仍要修改对象存储连接参数？</AlertDialogTitle>
            <AlertDialogDescription>
              {risk?.message} 读取和删除老附件都用当前保存的连接参数；改完后这些附件下载会失败、正文里的图片会裂图，删除附件和后台清理也删不到原来的对象。只有确认老附件已经迁到新位置、或明确接受它们读不到时才继续。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => risk && save({ ...risk.body, force: true })}>仍然修改</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Group>
  );
}

// ---------- 对话机器人 ----------

const chatInit = (c: ChatSettings) => ({ allow_kb_llm: c.allow_kb_llm, allow_wecom_qr: c.allow_wecom_qr, daily_tokens: String(c.daily_tokens), max_user_daily: String(c.max_user_daily), max_org_daily: String(c.max_org_daily) });
const QUOTA = ["daily_tokens", "max_user_daily", "max_org_daily"] as const;

/** 对话机器人的全站限制：是否允许复用知识库模型（默认否，费用由平台承担）、企业微信扫码创建（实验）、全站每日 token 上限、组织可设额度的上限 */
function ChatGroup({ c, onSaved, onDirty }: GroupProps & { c: ChatSettings }) {
  const dr = useDraft(() => chatInit(c));
  const { f } = dr;
  const a = useAction();
  useReportDirty("chat", dr.count, onDirty);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    void a.run(async () => {
      const send = (body: Partial<ChatSettings>) => put<Settings>("/admin/settings", { chat: body });
      let r: Settings | undefined;
      if (QUOTA.some((k) => dr.changed(k))) r = await send({ daily_tokens: Number(f.daily_tokens), max_user_daily: Number(f.max_user_daily), max_org_daily: Number(f.max_org_daily) });
      if (dr.changed("allow_kb_llm")) r = await send({ allow_kb_llm: f.allow_kb_llm });
      if (dr.changed("allow_wecom_qr")) r = await send({ allow_wecom_qr: f.allow_wecom_qr });
      if (r) dr.commit(chatInit(r.chat));
      toast.ok("已保存");
      onSaved();
    });
  };
  return (
    <Group id="chat" title="对话机器人" onSubmit={submit}
      lead="组织在企业微信 / 飞书里配置的对话机器人。这里的限制对全站生效，组织管理员设置的额度不能超过这里的上限。"
      summary={<>
        <Stat k="全站每日">{c.daily_tokens.toLocaleString("en-US")} token</Stat>
        <Stat k="复用知识库模型" tone={c.allow_kb_llm ? "warn" : "muted"}>{onOff(c.allow_kb_llm)}</Stat>
        <Stat k="企业微信扫码创建" tone={c.allow_wecom_qr ? "warn" : "muted"}>{onOff(c.allow_wecom_qr)}</Stat>
      </>}
      bar={<SaveBar count={dr.count} busy={a.busy} onReset={dr.reset} />}>
      <Sub title="额度上限">
        <div className="grid items-start gap-4 sm:grid-cols-3">
          <F label="全站每日 token 上限" dirty={dr.changed("daily_tokens")} hint="默认 5000000"><Input type="number" required min={1000} step={1000} value={f.daily_tokens} onChange={(e) => dr.set({ daily_tokens: e.target.value })} /></F>
          <F label="每人每日上限的最大值" dirty={dr.changed("max_user_daily")} hint="默认 1000000"><Input type="number" required min={1000} max={100000000} step={1000} value={f.max_user_daily} onChange={(e) => dr.set({ max_user_daily: e.target.value })} /></F>
          <F label="组织每日上限的最大值" dirty={dr.changed("max_org_daily")} hint="默认 10000000"><Input type="number" required min={1000} max={10000000000} step={1000} value={f.max_org_daily} onChange={(e) => dr.set({ max_org_daily: e.target.value })} /></F>
        </div>
      </Sub>
      <Risky title="影响较大的开关">
        <div className="grid gap-4">
          <CheckField checked={f.allow_kb_llm} onChange={(v) => dr.set({ allow_kb_llm: v })}>
            <span className="grid gap-0.5"><span className="flex items-center gap-2 font-medium">对话机器人可复用知识库模型{dr.changed("allow_kb_llm") && <Dirty />}</span><span className="text-xs text-muted-foreground">默认关闭。打开后，没有单独指定模型的机器人使用上面「知识库模型」的模型和 key，费用由平台承担</span></span>
          </CheckField>
          <CheckField checked={f.allow_wecom_qr} onChange={(v) => dr.set({ allow_wecom_qr: v })}>
            <span className="grid gap-0.5"><span className="flex items-center gap-2 font-medium">允许企业微信扫码创建（实验）{dr.changed("allow_wecom_qr") && <Dirty />}</span><span className="text-xs text-muted-foreground">默认开启。依赖企业微信未公开的接口，二维码等同密钥（拿到二维码的人可能拿到机器人 Secret）</span></span>
          </CheckField>
        </div>
      </Risky>
      <ErrorBox error={a.error} />
    </Group>
  );
}
