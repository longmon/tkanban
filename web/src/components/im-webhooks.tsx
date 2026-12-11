// 消息机器人配置（通道：企业微信、飞书，api.md §7.15）：项目设置与组织设置共用；base = /projects/{id} 或 /orgs/{id}
import { useState, type FormEvent } from "react";
import { Bot } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Switch } from "@/components/ui/switch";
import { del, get, patch, post } from "../api";
import { CheckField, Empty, ErrorBox, Field, fmtTime, FormDialog, Panel, toast, useAction, useLoad } from "../ui";

type ImEvent = "bug" | "story" | "page" | "task_review" | "mcp" | "share_request";
type ImKind = "wecom" | "feishu";
type ImWebhook = {
  id: string; name: string; kind: ImKind; url_hint: string; secret_hint: string | null; events: ImEvent[]; enabled: boolean; created_at: string;
  last: { status: "sent" | "failed" | "retrying"; error: string | null; at: string } | null;
};

const EVENTS: [ImEvent, string, string][] = [
  ["bug", "Bug", "新建（致命、严重醒目显示）、指派变更、已修复 / 已关闭 / 重新打开"],
  ["story", "事项", "新建、指派、认领、状态变化、阶段切换"],
  ["page", "页面发布", "新页面、新版本；投票截止前 2 小时提醒一次"],
  ["task_review", "任务评审", "提交评审、评审通过或驳回"],
  ["mcp", "MCP 主动推送", "agent 通过 MCP 要求发到群里的提醒"],
  ["share_request", "访问申请", "有人通过「邮箱申请」临时链接申请查看页面"],
];
const EVENT_LABEL = Object.fromEntries(EVENTS.map(([k, l]) => [k, l])) as Record<ImEvent, string>;
const KINDS: Record<ImKind, { label: string; placeholder: string; where: string; rate: string }> = {
  wecom: {
    label: "企业微信",
    placeholder: "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=…",
    where: "企业微信群设置 → 群机器人 → 添加机器人后复制。",
    rate: "每个机器人每分钟最多 20 条。",
  },
  feishu: {
    label: "飞书",
    placeholder: "https://open.feishu.cn/open-apis/bot/v2/hook/…",
    where: "飞书群设置 → 群机器人 → 添加机器人 → 自定义机器人，添加后复制（国际版 Lark 的 open.larksuite.com 地址也可以）。",
    rate: "每个机器人每分钟最多 100 条、每秒 5 条。",
  },
};
const LAST: Record<string, [string, "success" | "destructive" | "warning"]> = { sent: ["发送成功", "success"], failed: ["发送失败", "destructive"], retrying: ["重试中", "warning"] };

export function ImWebhooks({ base }: { base: string }) {
  const list = useLoad(() => get<{ items: ImWebhook[] }>(`${base}/im-webhooks`), [base]);
  const [editing, setEditing] = useState<ImWebhook | "new" | null>(null);
  const a = useAction();
  const toggle = (h: ImWebhook, enabled: boolean) =>
    a.run(async () => {
      const n = await patch<ImWebhook>(`/im-webhooks/${h.id}`, { enabled });
      list.setData((d) => ({ items: d.items.map((x) => (x.id === n.id ? n : x)) }));
    });
  const test = (h: ImWebhook) =>
    a.run(async () => {
      const r = await post<{ ok: boolean; error: string | null }>(`/im-webhooks/${h.id}/test`);
      if (r.ok) toast.ok("测试消息已发送，请到群里查看");
      else toast.err(`发送失败：${r.error ?? "未知错误"}`);
      list.reload();
    });
  const remove = (h: ImWebhook) =>
    confirm(`确定删除消息机器人「${h.name}」？未发送的消息会一并丢弃。`) &&
    a.run(async () => {
      await del(`/im-webhooks/${h.id}`);
      list.setData((d) => ({ items: d.items.filter((x) => x.id !== h.id) }));
    });
  return (
    <Panel title="消息机器人"
      desc="把看板事件推送到企业微信或飞书群。每个组织需要使用自己的消息机器人；项目可以单独配置，没配置时使用组织的消息机器人。"
      actions={<Button size="sm" onClick={() => setEditing("new")}>添加消息机器人</Button>}>
      <ErrorBox error={list.error || a.error} />
      {list.data && !list.data.items.length && (
        <Empty title="还没有消息机器人" icon={<Bot />}>在企业微信或飞书群里添加群机器人，复制它的 Webhook 地址填到这里。</Empty>
      )}
      {!!list.data?.items.length && (
        <ul className="divide-y rounded-lg border">
          {list.data.items.map((h) => (
            <li key={h.id} className="grid gap-2 px-4 py-3">
              <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
                <div className="flex min-w-0 items-center gap-2.5">
                  <Switch aria-label={`启用 ${h.name}`} checked={h.enabled} disabled={a.busy} onCheckedChange={(v) => toggle(h, v)} />
                  <span className="min-w-0 font-medium [overflow-wrap:anywhere]">{h.name}</span>
                  <Badge variant="outline" className="shrink-0 font-normal" title="通道">{KINDS[h.kind]?.label ?? h.kind}</Badge>
                  <span className="font-mono text-xs text-muted-foreground">{h.url_hint}</span>
                  {!h.enabled && <Badge variant="secondary">已停用</Badge>}
                </div>
                <div className="flex flex-wrap gap-1.5">
                  <Button size="sm" variant="outline" disabled={a.busy} onClick={() => test(h)}>发送测试消息</Button>
                  <Button size="sm" variant="ghost" onClick={() => setEditing(h)}>编辑</Button>
                  <Button size="sm" variant="ghost" className="text-destructive hover:text-destructive" disabled={a.busy} onClick={() => remove(h)}>删除</Button>
                </div>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {h.events.map((e) => <Badge key={e} variant="outline" className="font-normal">{EVENT_LABEL[e] ?? e}</Badge>)}
              </div>
              <div className="text-xs text-muted-foreground">
                {h.last ? (
                  <span className="[overflow-wrap:anywhere]">
                    最近一次：<Badge variant={LAST[h.last.status]?.[1] ?? "secondary"} className="mr-1.5 align-middle">{LAST[h.last.status]?.[0] ?? h.last.status}</Badge>
                    {fmtTime(h.last.at)}
                    {h.last.error && <span className="text-destructive"> · {h.last.error}</span>}
                  </span>
                ) : "还没有发送记录"}
              </div>
            </li>
          ))}
        </ul>
      )}
      {editing && (
        <WebhookDialog base={base} hook={editing === "new" ? null : editing} onClose={() => setEditing(null)} onSaved={() => (setEditing(null), list.reload())} />
      )}
    </Panel>
  );
}

function WebhookDialog({ base, hook, onClose, onSaved }: { base: string; hook: ImWebhook | null; onClose: () => void; onSaved: () => void }) {
  const [f, setF] = useState({
    name: hook?.name ?? "", kind: hook?.kind ?? ("wecom" as ImKind), url: "", secret: "", clearSecret: false,
    events: hook?.events ?? (["bug", "story", "page", "task_review", "mcp", "share_request"] as ImEvent[]), enabled: hook?.enabled ?? true,
  });
  const k = KINDS[f.kind];
  const a = useAction();
  const save = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      const secret = f.kind !== "feishu" ? undefined : f.secret.trim() || (f.clearSecret ? "" : undefined);
      const body = { name: f.name, events: f.events, enabled: f.enabled, ...(f.url.trim() ? { url: f.url.trim() } : {}), ...(secret !== undefined ? { secret } : {}) };
      if (hook) await patch(`/im-webhooks/${hook.id}`, body);
      else await post(`${base}/im-webhooks`, { ...body, kind: f.kind });
      toast.ok("已保存");
      onSaved();
    });
  };
  const flip = (k: ImEvent, on: boolean) => setF({ ...f, events: on ? [...f.events, k] : f.events.filter((x) => x !== k) });
  return (
    <FormDialog onClose={onClose} title={hook ? `编辑消息机器人（${k.label}）` : "添加消息机器人"} wide>
      <form onSubmit={save} className="form">
        {!hook && (
          <fieldset className="grid gap-1">
            <legend className="mb-1 text-[13px] font-medium">通道</legend>
            <RadioGroup value={f.kind} onValueChange={(v) => setF({ ...f, kind: v as ImKind, url: "", secret: "" })} className="flex flex-wrap gap-x-6 gap-y-0">
              {(Object.keys(KINDS) as ImKind[]).map((v) => (
                <Label key={v} className="min-h-11 cursor-pointer gap-2.5 text-[13px] font-normal">
                  <RadioGroupItem value={v} />{KINDS[v].label}
                </Label>
              ))}
            </RadioGroup>
          </fieldset>
        )}
        <Field label="名称"><Input required maxLength={50} value={f.name} placeholder="如：研发群" onChange={(e) => setF({ ...f, name: e.target.value })} /></Field>
        <Field label="Webhook 地址" hint={hook ? `已保存（末 4 位 ${hook.url_hint}），留空不修改。地址含密钥，保存后不再显示完整地址。` : `${k.where}地址含密钥，加密保存，之后只显示末 4 位。`}>
          <Input required={!hook} type="url" autoComplete="off" spellCheck={false} className="font-mono text-[13px]" value={f.url}
            placeholder={k.placeholder} onChange={(e) => setF({ ...f, url: e.target.value })} />
        </Field>
        {f.kind === "feishu" && (
          <div className="grid gap-2.5">
            <Field label="签名密钥（可选）"
              hint={hook?.secret_hint && !f.clearSecret
                ? `已保存（末 4 位 ${hook.secret_hint}），留空不修改。`
                : "机器人安全设置里开了「签名校验」才需要填，复制那里的密钥；加密保存，之后只显示末 4 位。"}>
              <Input type="password" autoComplete="new-password" spellCheck={false} maxLength={128} className="font-mono text-[13px]" value={f.secret}
                disabled={f.clearSecret} onChange={(e) => setF({ ...f, secret: e.target.value })} />
            </Field>
            {hook?.secret_hint && (
              <CheckField checked={f.clearSecret} onChange={(clearSecret) => setF({ ...f, clearSecret, secret: "" })}>不再使用签名校验（清除已保存的密钥）</CheckField>
            )}
            <p className="text-xs text-muted-foreground">
              机器人开了「自定义关键词」时，推送标题（以项目名开头）里要包含该关键词，否则会被飞书拒收；开了「IP 白名单」时，要把看板服务器的出口 IP 加进去。
            </p>
          </div>
        )}
        <fieldset className="grid gap-2.5">
          <legend className="mb-2 text-[13px] font-medium">推送事件</legend>
          {EVENTS.map(([k, label, hint]) => (
            <CheckField key={k} checked={f.events.includes(k)} onChange={(on) => flip(k, on)}>
              <span>{label}<span className="ml-1.5 text-xs text-muted-foreground">{hint}</span></span>
            </CheckField>
          ))}
        </fieldset>
        <CheckField checked={f.enabled} onChange={(enabled) => setF({ ...f, enabled })}>启用</CheckField>
        <p className="text-xs text-muted-foreground">推送标题、摘要和链接（包括仅群组可见、已关闭的内容）。同一个 Webhook 地址不能在两个组织使用。{k.rate}</p>
        <ErrorBox error={a.error} />
        <div className="form-actions">
          <Button type="button" variant="ghost" onClick={onClose}>取消</Button>
          <Button type="submit" loading={a.busy} disabled={a.busy || !f.events.length}>保存</Button>
        </div>
      </form>
    </FormDialog>
  );
}
