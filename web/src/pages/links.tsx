// 临时链接管理（api.md §11）
import { useState, type FormEvent } from "react";
import { Link2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { ApiError, del, get, post, qs } from "../api";
import { pageHref, pageLinksHref } from "../nav";
import { Link, useCanonicalPath } from "../router";
import { AuthCard, CheckField, CopyText, Empty, ErrorBox, Field, fmtTime, FormDialog, Loading, NativeSelect, Notice, Page, PageHeader, TableCard, toast, useAction, useLoad, useOwnOrg } from "../ui";
import type { PageView, ShareLink, ShareRequest } from "../types";

const EXPIRES: [string, string][] = [
  ["3600", "1 小时"], ["86400", "1 天"], ["604800", "7 天"], ["2592000", "30 天"], ["7776000", "90 天"],
];
const STATUS: Record<ShareLink["status"], [string, "success" | "secondary" | "warning" | "destructive"]> = {
  active: ["有效", "success"], expired: ["已过期", "secondary"], revoked: ["已撤销", "destructive"], exhausted: ["次数用完", "warning"],
};
const MODES: [ShareLink["access_mode"], string][] = [["direct", "直接访问"], ["password", "密码"], ["email_request", "邮箱申请"]];
const MODE_LABEL = Object.fromEntries(MODES) as Record<ShareLink["access_mode"], string>;

export function LinksPage({ id }: { id: string }) {
  // 用 view 端点取标题与权限，避免 GET /pages/{id} 带回最多 5MiB 的 content
  const page = useLoad(() => get<PageView>(`/pages/${id}/view`), [id]);
  useOwnOrg(page.data?.page.org.id);
  const orgSlug = page.data?.page.org.slug;
  const projectSlug = page.data?.page.project.slug;
  useCanonicalPath(orgSlug && projectSlug ? pageLinksHref(orgSlug, projectSlug, page.data!.page.id) : null);
  const [inactive, setInactive] = useState(false);
  const links = useLoad(() => get<{ items: ShareLink[] }>(`/pages/${id}/share-links${qs({ include_inactive: inactive })}`), [id, inactive]);
  const a = useAction();
  const [creating, setCreating] = useState(false);
  // 先确认是页面管理者再取申请列表，非管理者不发这个请求
  const canManage = !!page.data?.can_manage;
  const reqs = useLoad(() => (canManage ? get<{ items: ShareRequest[] }>(`/pages/${id}/share-requests`) : Promise.resolve(null)), [id, canManage]);

  if (page.loading) return <Page><Loading /></Page>;
  if (page.error || !page.data!.can_manage) {
    const nf = !page.error || (page.error instanceof ApiError && page.error.code === "not_found");
    return <AuthCard><ErrorBox error={nf ? new Error("页面不存在或你不是页面管理者") : page.error} /></AuthCard>;
  }
  return (
    <Page>
      <PageHeader crumbs={<Link to={pageHref(orgSlug, projectSlug, page.data!.page.id)}>{page.data!.page.title}</Link>} title="临时链接"
        desc="临时链接让不在项目里的人（含未登录用户）查看并提交此页面，不受页面可见性限制。"
        actions={<Button onClick={() => setCreating(true)}>新建链接</Button>} />
      <div className="stack">
      <CheckField checked={inactive} onChange={setInactive}>显示已失效</CheckField>
      <ErrorBox error={links.error} />
      {!!links.data?.items.length && <TableCard>
        <Table>
          <TableHeader><TableRow><TableHead>备注</TableHead><TableHead>状态</TableHead><TableHead>使用</TableHead><TableHead>到期</TableHead><TableHead>创建</TableHead><TableHead /></TableRow></TableHeader>
          <TableBody>
            {links.data?.items.map((l) => (
              <TableRow key={l.id}>
                <TableCell><span className="font-medium">{l.label || "未命名"}</span><div className="muted small"><span className="mono">{l.token_prefix}…</span> · {MODE_LABEL[l.access_mode]}</div></TableCell>
                <TableCell>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Badge variant={STATUS[l.status][1]}>{STATUS[l.status][0]}</Badge>
                    {l.pending_requests > 0 && <Badge variant="warning">{l.pending_requests} 个待审批</Badge>}
                  </div>
                </TableCell>
                <TableCell>{l.use_count}{l.max_uses !== null && ` / ${l.max_uses}`}</TableCell>
                <TableCell className="nowrap">{fmtTime(l.expires_at)}</TableCell>
                <TableCell>{l.created_by.display_name}<div className="muted small">{fmtTime(l.created_at)}</div></TableCell>
                <TableCell className="text-right">
                  {l.status !== "revoked" && (
                    <Button size="sm" variant="ghost-destructive" disabled={a.busy}
                      onClick={() => confirm(l.access_mode === "email_request" ? "撤销后该链接和已同意的所有邮箱授权立即失效，确定？" : "撤销后该链接立即失效，确定？")
                        && a.run(async () => (await del(`/share-links/${l.id}`), links.reload(), reqs.reload()))}>撤销</Button>
                  )}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </TableCard>}
      {links.data?.items.length === 0 && <Empty icon={<Link2 />} title="暂无链接">点右上角「新建链接」，发给需要查看或提交的人。</Empty>}
      <ShareRequests items={reqs.data?.items} error={reqs.error} onChanged={() => (reqs.reload(), links.reload())} />
      </div>
      {creating && <FormDialog onClose={() => setCreating(false)} title="新建链接"><ShareLinkForm pageId={id} onCreated={links.reload} /></FormDialog>}
    </Page>
  );
}

const MODE_HINT: Record<ShareLink["access_mode"], string> = {
  direct: "拿到链接的人都能直接查看",
  password: "打开后要输入你设置的密码",
  email_request: "打开后只能填邮箱申请；你在本页同意后，系统把只限该邮箱使用的访问链接发到对方邮箱",
};

const REQ_STATUS: Record<ShareRequest["status"], [string, "success" | "secondary" | "warning" | "destructive"]> = {
  pending: ["待审批", "warning"], approved: ["已同意", "success"], rejected: ["已拒绝", "secondary"], revoked: ["已撤销", "destructive"],
};

/** 邮箱申请列表：同意 / 拒绝 / 撤销授权（api.md §11.1） */
function ShareRequests({ items, error, onChanged }: { items?: ShareRequest[]; error: unknown; onChanged: () => void }) {
  const a = useAction();
  const [approving, setApproving] = useState<ShareRequest | null>(null);
  const [rejecting, setRejecting] = useState<ShareRequest | null>(null);
  if (!items?.length && !error) return null;
  const pending = items?.filter((r) => r.status === "pending").length ?? 0;
  return (
    <section className="stack" aria-label="访问申请">
      <div className="flex items-center gap-2">
        <h2 className="text-base font-bold">访问申请</h2>
        {pending > 0 && <Badge variant="warning">{pending} 个待审批</Badge>}
      </div>
      <ErrorBox error={error ?? a.error} />
      {!!items?.length && <TableCard>
        <Table>
          <TableHeader><TableRow><TableHead>申请人</TableHead><TableHead>理由</TableHead><TableHead>链接</TableHead><TableHead>状态</TableHead><TableHead>时间</TableHead><TableHead /></TableRow></TableHeader>
          <TableBody>
            {items.map((r) => {
              const [label, tone] = r.status === "approved" && !r.grant_active ? ["已失效", "secondary" as const] : REQ_STATUS[r.status];
              return (
                <TableRow key={r.id}>
                  <TableCell><span className="font-medium">{r.name || r.email}</span>{r.name && <div className="muted small">{r.email}</div>}</TableCell>
                  <TableCell className="max-w-[320px] whitespace-normal break-words">{r.reason || <span className="muted">—</span>}</TableCell>
                  <TableCell className="nowrap">{r.share_link.label || "未命名"}</TableCell>
                  <TableCell>
                    <Badge variant={tone}>{label}</Badge>
                    {r.status === "approved" && r.grant_expires_at && <div className="muted small">至 {fmtTime(r.grant_expires_at)}{r.token_use_count ? `，已打开 ${r.token_use_count} 次` : "，未打开"}</div>}
                  </TableCell>
                  <TableCell className="nowrap">{fmtTime(r.updated_at)}{r.decided_by && <div className="muted small">{r.decided_by.display_name} 处理</div>}</TableCell>
                  <TableCell className="text-right nowrap">
                    {r.status === "pending" && r.share_link.active && <Button size="sm" disabled={a.busy} onClick={() => setApproving(r)}>同意</Button>}
                    {r.status === "pending" && <Button size="sm" variant="ghost-destructive" disabled={a.busy} onClick={() => setRejecting(r)}>拒绝</Button>}
                    {r.status === "approved" && r.grant_active && (
                      <Button size="sm" variant="ghost-destructive" disabled={a.busy}
                        onClick={() => confirm(`撤销后 ${r.email} 立即无法再查看，确定？`) && a.run(async () => (await post(`/share-requests/${r.id}/revoke`), toast.ok("已撤销授权"), onChanged()))}>撤销授权</Button>
                    )}
                  </TableCell>
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      </TableCard>}
      {approving && <FormDialog onClose={() => setApproving(null)} title="同意访问申请" desc={`同意后把只限 ${approving.email} 使用的访问链接发到这个邮箱。`}>
        <ApproveForm req={approving} onDone={onChanged} />
      </FormDialog>}
      {rejecting && <FormDialog onClose={() => setRejecting(null)} title="拒绝访问申请" desc={rejecting.email}>
        <RejectForm req={rejecting} onDone={() => (setRejecting(null), onChanged())} />
      </FormDialog>}
    </section>
  );
}

function ApproveForm({ req, onDone }: { req: ShareRequest; onDone: () => void }) {
  const [until, setUntil] = useState("");
  const [res, setRes] = useState<{ mail_sent: boolean; mail_error?: string; url?: string } | null>(null);
  const a = useAction();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      const r = await post<{ mail_sent: boolean; mail_error?: string; url?: string }>(`/share-requests/${req.id}/approve`, { expires_at: until ? new Date(until).toISOString() : undefined });
      setRes(r);
      if (r.mail_sent) toast.ok(`已同意，访问链接已发到 ${req.email}`);
      onDone();
    });
  };
  if (res?.mail_sent) return <Notice tone="success">已同意，访问链接已发到 {req.email}。</Notice>;
  if (res)
    return (
      <div className="grid grid-cols-[minmax(0,1fr)] gap-3">
        <Notice tone="warning">已同意，但邮件没发出去（{res.mail_error}）。请复制下面的链接，自己发给 {req.email}：</Notice>
        <span className="small">链接只显示这一次，授权到期前对方可在任意设备打开：</span>
        <CopyText text={res.url!} />
      </div>
    );
  return (
    <form onSubmit={submit} className="form">
      <Field label="授权有效期至（可选）" hint="留空 = 与主链接同时到期；只能比主链接早">
        <Input type="datetime-local" value={until} onChange={(e) => setUntil(e.target.value)} />
      </Field>
      {req.reason && <div className="small"><span className="muted">申请理由：</span>{req.reason}</div>}
      <ErrorBox error={a.error} />
      <div className="form-actions"><Button type="submit" loading={a.busy} disabled={a.busy}>同意并发邮件</Button></div>
    </form>
  );
}

function RejectForm({ req, onDone }: { req: ShareRequest; onDone: () => void }) {
  const [notify, setNotify] = useState(false);
  const a = useAction();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => (await post(`/share-requests/${req.id}/reject`, { notify }), toast.ok("已拒绝"), onDone()));
  };
  return (
    <form onSubmit={submit} className="form">
      <CheckField checked={notify} onChange={setNotify}>发一封邮件告诉对方未通过</CheckField>
      <ErrorBox error={a.error} />
      <div className="form-actions"><Button type="submit" variant="destructive" loading={a.busy} disabled={a.busy}>拒绝</Button></div>
    </form>
  );
}

/** 新建临时链接表单（临时链接页与页面详情「管理」共用） */
export function ShareLinkForm({ pageId, onCreated }: { pageId: string; onCreated?: () => void }) {
  const [f, setF] = useState({ label: "", expires_in: "604800", max_uses: "", password: "", access_mode: "direct" as ShareLink["access_mode"] });
  const [created, setCreated] = useState<string | null>(null);
  const a = useAction();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      const r = await post<{ share_link: ShareLink; url: string }>(`/pages/${pageId}/share-links`, {
        label: f.label.trim() || undefined,
        expires_in: Number(f.expires_in),
        max_uses: f.max_uses ? Number(f.max_uses) : null,
        access_mode: f.access_mode,
        password: f.access_mode === "password" ? f.password : undefined,
      });
      setCreated(r.url);
      setF({ ...f, label: "", password: "" });
      onCreated?.();
    });
  };
  return (
    <form onSubmit={submit} className="form">
      <Field label="备注"><Input maxLength={100} placeholder="例如：发给客户 A" value={f.label} onChange={(e) => setF({ ...f, label: e.target.value })} /></Field>
      <Field label="有效期"><NativeSelect value={f.expires_in} onChange={(v) => setF({ ...f, expires_in: v })} options={EXPIRES} /></Field>
      <Field label="最多提交次数" hint="留空表示不限；用完后仍可查看到过期为止">
        <Input type="number" min={1} max={1000000} value={f.max_uses} onChange={(e) => setF({ ...f, max_uses: e.target.value })} />
      </Field>
      <Field label="访问方式" hint={MODE_HINT[f.access_mode]}>
        <NativeSelect aria-label="访问方式" value={f.access_mode} onChange={(v) => setF({ ...f, access_mode: v })} options={MODES} />
      </Field>
      {f.access_mode === "password" && <Field label="访问密码" hint="4–128 个字符">
        <Input type="password" autoComplete="new-password" required minLength={4} maxLength={128} value={f.password} onChange={(e) => setF({ ...f, password: e.target.value })} />
      </Field>}
      <ErrorBox error={a.error} />
      <div className="form-actions"><Button type="submit" loading={a.busy} disabled={a.busy}>创建链接</Button></div>
      {created && <div className="stack"><span className="small">链接只显示这一次，请立即复制：</span><CopyText text={created} /></div>}
    </form>
  );
}
