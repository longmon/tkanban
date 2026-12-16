import { MdToc } from "@/components/md-toc";
import { StageSwitch } from "./story/stage-switch";
import { ItemComments, ItemDocs, ItemFiles, ItemLinks, ItemUploadButton, StoryPanel } from "./story/panel";
import { PeekDrawer, type PeekTarget } from "./story/peek";
import { Sheet } from "@/components/ui/sheet";
import { StageListEditor, validateStages, type StageDraft } from "@/components/stage-editor";
import { useEffect, useMemo, useState, type FormEvent } from "react";
import { FileText, Lock, Pencil, Plus, Users } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { ApiError, errMsg, get, patch, post, qs } from "../api";
import { Link, navigate, useCanonicalPath, useLocation, useQuery } from "../router";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { ModuleMark } from "../shell";
import { bugEditHref, bugNewHref, moduleHref, pageHref, parseRouteScope, storyEditHref, storyNewHref, useModuleOverride, useOrg, useScope } from "../nav";
import { useDocTitle } from "../title";
import {
  AuthCard, BUG_STATUS_CLS, BUG_STATUS_LABEL, refreshBugSummary, BUG_SEVERITY_CLS, BUG_SEVERITY_LABEL, CheckField, CopyKey, Empty, ErrorBox, Field, fmtDue, fmtRel, fmtTime, FormDialog, Initial, Loading, MoreButton, NativeSelect, Notice, Page as PageBox, PageHeader, TableCard, usePaged,
  PAGE_TABS_LIST, PAGE_TABS_TRIGGER, PAGE_TYPE_LABEL, REQ_STATUS_CLS, REQ_STATUS_LABEL, toast, useAction, useActiveProject, useLoad, useMyProjects, useNow, useOwnOrg, useSession, useTab,
} from "../ui";
import { isAdmin, NewProjectDialog } from "./org";
import { patchCachedPage } from "../lib/feed-store";
import { Box } from "../components/side-box";
import { FavoriteButton } from "../components/favorite-button";
import { Md, MdEditor } from "../components/markdown";
import { reqAssignees, reqChip, reqTodo } from "../lib/todo";
import { loginName, type BugStatus, type ItemType, type Page, type Paged, type ProjectGroupGrant, type ProjectMember, type ReqBrief, type ReqStatus, type Requirement } from "../types";

const PRIORITIES = ["P0", "P1", "P2", "P3"];
/** 按钮文案：从哪个状态到哪个状态 */
function actionLabel(from: ReqStatus, to: ReqStatus) {
  if (to === "active") return from === "on_hold" ? "恢复" : "重新打开";
  if (to === "done") return "完成";
  if (to === "rejected") return "驳回";
  return "搁置";
}
const BUG_MOVES: Record<BugStatus, BugStatus[]> = { open: ["in_progress", "fixed", "closed"], in_progress: ["open", "fixed", "closed"], fixed: ["closed", "open"], closed: ["open"] };
const BUG_ACTION: Record<BugStatus, string> = { open: "重新打开", in_progress: "开始处理", fixed: "标记已修复", closed: "关闭 Bug" };
const needNote = (from: ReqStatus, to: ReqStatus) => to === "rejected" || (from === "done" && to === "active");

export const fmtSize = (n: number) => (n < 1024 ? `${n} B` : n < 1 << 20 ? `${(n / 1024).toFixed(1)} KB` : `${(n / (1 << 20)).toFixed(1)} MB`);

/** /pages/:id 上的事项详情：正文 + 固定右侧阶段面板。 */
export default function RequirementView({ id }: { id: string }) {
  const now = useNow();
  const q = useLoad(() => get<Requirement>(`/stories/${id}`), [id]);
  const r = q.data;
  const bugAccess = useLoad(() => r?.type.builtin === "bug" ? get<{ id: string; can_edit: boolean }>(`/bugs/${id}`) : Promise.resolve(null), [id, r?.type.builtin]);
  useOwnOrg(r?.org.id);
  const curOrg = useOrg(); // 我是 r.org 成员时 useOwnOrg 会切到它；不是成员（超管）时留在当前组织，面包屑不带无权的 ?org=
  useActiveProject(r?.project.id);
  useModuleOverride(r?.type.builtin === "bug" ? 3 : 2);
  useDocTitle(q.error ? "页面不存在" : r && `${r.code} ${r.title}`);
  const myProjects = useMyProjects().data;
  const rp = myProjects?.find((x) => x.id === r?.project.id);
  const [dlg, setDlg] = useState<{ kind: "status"; to: ReqStatus } | null>(null);
  const [bugTo, setBugTo] = useState<BugStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [panelOpen, setPanelOpen] = useState(false);
  const [wide, setWide] = useState(() => matchMedia("(min-width: 1100px)").matches);
  const [peek, setPeek] = useState<PeekTarget | null>(null);
  useEffect(() => {
    const mq = matchMedia("(min-width: 1100px)");
    const change = () => { setWide(mq.matches); if (mq.matches) setPanelOpen(false); };
    mq.addEventListener("change", change);
    return () => mq.removeEventListener("change", change);
  }, []);
  const refresh = () => (q.reload(), bugAccess.reload(), patchCachedPage(id));
  const act = async (fn: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try { await fn(); toast.ok(ok); refresh(); } catch (e) { toast.err(errMsg(e)); } finally { setBusy(false); }
  };
  if (q.error) return <AuthCard><ErrorBox error={q.error} /></AuthCard>;
  if (!r) return <PageBox><Loading rows={6} /></PageBox>;
  const me = r.me;
  const isBug = r.type.builtin === "bug";
  const scopedRp = rp && curOrg && rp.org.id === curOrg.id ? rp : null;
  const editOrgSlug = r.org.slug;
  const editProjSlug = r.project.slug ?? rp?.slug;
  const panel = <StoryPanel key={r.type.id} r={r} onRefresh={refresh} onJump={wide ? undefined : () => setPanelOpen(false)} />;
  return <article data-tone="task" data-req="" data-bug={isBug ? "" : undefined} data-bug-key={isBug ? r.code : undefined} data-bug-status={isBug ? r.bug_status ?? undefined : undefined} className="flex flex-col">
    <div className="grid items-start gap-7 min-[1100px]:grid-cols-[minmax(0,var(--read-max))_380px] min-[1500px]:grid-cols-[minmax(0,var(--read-max))_420px]">
      <div className="flex min-w-0 flex-col gap-4">
        <nav aria-label="路径" className="flex flex-wrap gap-2 text-[13px] text-faint"><Link to={moduleHref(isBug ? "/bugs" : "/stories", scopedRp, "", curOrg)}>{isBug ? "BUG / 反馈" : "需求管理"}</Link><span>/</span>{rp ? <Link to={moduleHref(isBug ? "/bugs" : "/stories", rp)}>{r.project.name}</Link> : <span>{r.project.name}</span>}{!isBug && <span>/ {r.code}</span>}</nav>
          <section className="band flex flex-col gap-3">
            <div className="flex min-w-0 flex-col gap-2">
              <div className="flex flex-wrap items-center gap-2 text-[13px]">
                <CopyKey data-req-code="" k={r.code} className="rounded-[6px] bg-tone-f px-1.5 font-bold text-tone-ink hover:text-tone-ink" />
                {isBug && r.bug_status ? <span data-bug-status={r.bug_status} className={cn("rounded-full px-2 py-px font-medium", BUG_STATUS_CLS[r.bug_status])}>{BUG_STATUS_LABEL[r.bug_status]}</span> : <span data-req-status={r.status} className={cn("rounded-full px-2 py-px font-medium", REQ_STATUS_CLS[r.status])}>{REQ_STATUS_LABEL[r.status]}</span>}
                {isBug && r.severity ? <span className={cn("rounded-full px-2 py-px font-medium", BUG_SEVERITY_CLS[r.severity])}>{BUG_SEVERITY_LABEL[r.severity]}</span> : r.priority && <span className={cn("rounded-full px-2 py-px font-medium", r.priority === "P0" ? "bg-coral-soft text-coral-ink" : "bg-secondary")}>{r.priority}</span>}
                <span className="rounded-full bg-secondary px-2 py-px">{r.type.name}</span>
                {isBug && r.source !== "web" && <span className="rounded-full bg-primary-soft px-2 py-px text-primary">来自 {r.source === "mcp" ? "MCP" : "API"}</span>}
              </div>
              <h1 data-vt={r.id} className="w-full text-[28px] leading-[1.25] font-semibold tracking-[-0.01em] [overflow-wrap:anywhere] max-sm:text-[24px]">{r.title}</h1>
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[13px] text-muted-foreground [&>span]:inline-flex [&>span]:items-center [&>span]:gap-[5px]">
                <StageSwitch r={r} onDone={refresh} />
                <span><Initial name={r.created_by.display_name} className="size-5 text-[10px] ring-0" />{r.created_by.display_name} 提出，{fmtRel(r.created_at, new Date(now))}</span>
                {r.due_at && <span>期望 {fmtDue(r.due_at, new Date(now))} 完成</span>}
                {r.claimed_by && <span>{r.claimed_by.display_name} 认领</span>}
              </div>
            </div>
            {isBug && !r.closed_at && bugAccess.loading && <p role="status" className="text-sm text-muted-foreground">正在读取 Bug 操作权限…</p>}
            {isBug && !r.closed_at && !!bugAccess.error && !(bugAccess.error instanceof ApiError && [403, 404].includes(bugAccess.error.status)) && <div role="alert" className="flex flex-wrap items-center gap-2 text-sm text-destructive">Bug 操作权限读取失败。<Button size="sm" variant="outline" onClick={bugAccess.reload}>重试读取权限</Button></div>}
            <div className="flex flex-wrap items-center gap-2">
              {me.can_claim && <Button loading={busy} disabled={busy} onClick={() => act(() => post(`/stories/${id}/claim`), isBug ? "已认领，处理群组已就绪" : "已认领，需求群组已就绪")}>认领</Button>}
              {isBug && !r.closed_at && r.bug_status && !bugAccess.loading && bugAccess.data?.id === id && bugAccess.data.can_edit && BUG_MOVES[r.bug_status].map((to) => <Button key={to} variant={to === "in_progress" || to === "fixed" ? "default" : "outline"} disabled={busy} onClick={() => setBugTo(to)}>{BUG_ACTION[to]}</Button>)}
              {!isBug && me.transitions.map((to) => (
                <Button key={to} variant={!me.can_claim && (to === "done" || to === "active") ? "default" : "outline"} disabled={busy} onClick={() => setDlg({ kind: "status", to })}>{actionLabel(r.status, to)}</Button>
              ))}
              {me.can_create_group && !me.can_claim && (
                <Button variant="outline" disabled={busy} onClick={() => act(() => post(`/stories/${id}/group`), isBug ? "已创建处理群组" : "已创建需求群组")}><Users />{isBug ? "创建处理群组" : "创建需求群组"}</Button>
              )}
              {me.can_create_group && me.can_claim && (
                <Button variant="ghost" disabled={busy} onClick={() => act(() => post(`/stories/${id}/group`), isBug ? "已创建处理群组" : "已创建需求群组")}>只建群组不认领</Button>
              )}
              {me.can_edit && <Button variant="ghost" asChild><Link to={isBug ? bugEditHref(editOrgSlug, editProjSlug, id) : storyEditHref(editOrgSlug, editProjSlug, id)}><Pencil />{isBug ? "编辑" : "编辑需求"}</Link></Button>}
              <FavoriteButton pageId={r.id} showLabel size="sm" />
              {!me.can_claim && !me.transitions.length && !me.can_edit && <span className="text-[13px] text-muted-foreground">你可以查看这个{isBug ? " Bug" : "需求"}；被指派者、发起人和项目管理员可以推进状态。</span>}
            </div>
          </section>
          {r.closed_at && (
            <div role="status" className="flex items-center gap-2 rounded-[12px] bg-secondary px-4 py-2.5 text-sm text-muted-foreground">
              <Lock className="size-[18px] shrink-0" />{isBug ? "Bug" : "需求"}页面已关闭：只有发起人和项目管理员能看到，不能再改状态、上传或追加说明。
            </div>
          )}

        <Box title={isBug ? "描述" : "需求正文"} label={isBug ? "描述" : "需求正文"} actions={<ItemUploadButton r={r} onRefresh={refresh} />}><MdToc wideAt="1400">{r.body.trim() ? <Md text={r.body} /> : <p className="text-sm text-faint">（没有正文）</p>}</MdToc></Box>
        <ItemFiles r={r} onRefresh={refresh} />
        <ItemDocs r={r} onRefresh={refresh} />
        <ItemLinks r={r} onRefresh={refresh} onPeek={setPeek} />
        <ItemComments r={r} onRefresh={refresh} />
      </div>
      {wide && <aside data-stage-panel="" aria-label={isBug ? "Bug 信息" : "需求信息"} className="sticky top-[76px] flex max-h-[calc(100dvh-92px)] min-w-0 flex-col">{panel}</aside>}
    </div>
    {!wide && <Button className="fixed right-4 bottom-[calc(76px+env(safe-area-inset-bottom))] z-30 rounded-full shadow-pop lg:right-8 lg:bottom-8" onClick={() => setPanelOpen(true)}>阶段与产出</Button>}
    {!wide && <Sheet open={panelOpen} side="bottom" title="阶段与产出" onClose={() => setPanelOpen(false)}>{panel}</Sheet>}
    <PeekDrawer target={peek} onClose={() => setPeek(null)} />
    {bugTo && <BugStatusDialog r={r} to={bugTo} onClose={() => setBugTo(null)} onDone={refresh} />}
    {dlg?.kind === "status" && <StatusDialog r={r} to={dlg.to} onClose={() => setDlg(null)} onDone={refresh} />}
  </article>;
}

function BugStatusDialog({ r, to, onClose, onDone }: { r: Requirement; to: BugStatus; onClose: () => void; onDone: () => void }) {
  const [note, setNote] = useState("");
  const a = useAction();
  return <FormDialog onClose={onClose} title={`${BUG_ACTION[to]}：${r.code}`} desc={`Bug 状态将从「${BUG_STATUS_LABEL[r.bug_status!]}」改为「${BUG_STATUS_LABEL[to]}」，会记入状态历史。`}>
    <form className="form" onSubmit={(e) => {
      e.preventDefault();
      a.run(async () => {
        await post(`/bugs/${r.id}/status`, { status: to, note: note.trim() || null });
        refreshBugSummary();
        toast.ok(`已改为「${BUG_STATUS_LABEL[to]}」`);
        onDone(); onClose();
      });
    }}>
      <Field label="说明（可选）"><Textarea maxLength={2000} rows={4} value={note} onChange={(e) => setNote(e.target.value)} /></Field>
      <ErrorBox error={a.error} />
      <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy}>{BUG_ACTION[to]}</Button></div>
    </form>
  </FormDialog>;
}

function StatusDialog({ r, to, onClose, onDone }: { r: Requirement; to: ReqStatus; onClose: () => void; onDone: () => void }) {
  const [note, setNote] = useState("");
  const a = useAction();
  const must = needNote(r.status, to);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      await post(`/stories/${r.id}/status`, { status: to, note: note.trim() || null });
      toast.ok(`已改为「${REQ_STATUS_LABEL[to]}」`);
      onDone();
      onClose();
    });
  };
  return (
    <FormDialog onClose={onClose} title={`${actionLabel(r.status, to)}：${r.code}`} desc={`状态将从「${REQ_STATUS_LABEL[r.status]}」改为「${REQ_STATUS_LABEL[to]}」，会记入状态历史。`}>
      <form onSubmit={submit} className="form">
        <Field label={must ? "原因（必填）" : "说明（可选）"}>
          <Textarea required={must} maxLength={2000} rows={4} value={note} onChange={(e) => setNote(e.target.value)}
            placeholder={must ? "写清楚原因，发起人和被指派者都能看到" : ""} />
        </Field>
        <ErrorBox error={a.error} />
        <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy}>确定</Button></div>
      </form>
    </FormDialog>
  );
}

export function DocDialog({ id, itemName = "需求", onClose, onDone }: { id: string; itemName?: string; onClose: () => void; onDone: () => void }) {
  const [title, setTitle] = useState("");
  const [text, setText] = useState("");
  const a = useAction();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      if (!text.trim()) throw new Error("请填写补充说明正文");
      await post(`/stories/${id}/docs`, { title, body: text });
      toast.ok("已追加补充说明");
      onDone();
      onClose();
    });
  };
  return (
    <FormDialog wide onClose={onClose} title="追加补充说明" desc={`Markdown 格式；追加后所有能看${itemName}的人都能看到。`}>
      <form onSubmit={submit} className="form">
        <Field label="标题"><Input required maxLength={200} value={title} onChange={(e) => setTitle(e.target.value)} /></Field>
        <MdEditor label="正文" value={text} onChange={setText} rows={9} disabled={a.busy}
          placeholder={"## 小标题\n- 要点"} />
        <ErrorBox error={a.error} />
        <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy}>追加</Button></div>
      </form>
    </FormDialog>
  );
}

export function LinkDialog({ r, stageId = null, onClose, onDone }: { r: Requirement; stageId?: string | null; onClose: () => void; onDone: () => void }) {
  const pages = useLoad(() => get<Paged<Page>>(`/pages${qs({ project_id: r.project.id, limit: 100 })}`), [r.project.id]);
  const linked = new Set(r.links.map((l) => l.page_id));
  const options = (pages.data?.items ?? []).filter((p) => p.id !== r.id && !linked.has(p.id) && !p.closed_at);
  const [pick, setPick] = useState("");
  const [stage, setStage] = useState(stageId ?? "none");
  const a = useAction();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    // 也接受粘贴的页面链接
    const pid = pick.match(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/i)?.[0];
    a.run(async () => {
      if (!pid) throw new Error("请选择页面，或粘贴页面链接");
      await post(`/stories/${r.id}/links`, { page_id: pid, stage_id: stage === "none" ? null : stage });
      toast.ok("已关联");
      onDone();
      onClose();
    });
  };
  return (
    <FormDialog onClose={onClose} title="关联已有页面" desc="只能关联同组织、你能看到的页面；看不到它的人只会看到「无权限查看」。">
      <form onSubmit={submit} className="form">
        {pages.loading ? <Loading rows={2} /> : (
          <Field label="本项目的页面">
            <NativeSelect aria-label="选择页面" value={pick} onChange={setPick}
              options={[["", options.length ? "选择页面" : "没有可关联的页面"], ...options.map((p) => [p.id, `${p.title}（${PAGE_TYPE_LABEL[p.page_type]}）`] as [string, string])]} />
          </Field>
        )}
        <Field label="或粘贴页面链接" hint="其他项目的页面也可以，只要你能看到"><Input value={pick} onChange={(e) => setPick(e.target.value)} placeholder="https://…/org/project/…" /></Field>
        <Field label="放到阶段"><NativeSelect aria-label="放到阶段" value={stage} onChange={setStage} options={[...r.stages.map((s) => [s.id, s.name] as [string, string]), ["none", "未分阶段"]]} /></Field>
        <ErrorBox error={a.error ?? pages.error} />
        <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy}>关联</Button></div>
      </form>
    </FormDialog>
  );
}

/** 主项目 + 关联项目的成员与已授权群组（指派候选；指派对象必须能看到需求）。关联项目拉取失败（无权列成员）时跳过，按成员 / 群组 id 去重 */
function useCandidates(projectIds: string[]) {
  return useLoad(async () => {
    const one = async (id: string, i: number) => {
      const load = Promise.all([
        get<Paged<ProjectMember>>(`/projects/${id}/members${qs({ limit: 200 })}`),
        get<{ items: ProjectGroupGrant[] }>(`/projects/${id}/groups`),
      ]);
      return i === 0 ? load : load.catch(() => [{ items: [] }, { items: [] }] as unknown as Awaited<typeof load>);
    };
    const all = await Promise.all(projectIds.map(one));
    const members = new Map<string, ProjectMember>();
    const groups = new Map<string, ProjectGroupGrant>();
    for (const [m, g] of all) {
      m.items.forEach((x) => members.has(x.user.id) || members.set(x.user.id, x));
      g.items.forEach((x) => groups.has(x.group.id) || groups.set(x.group.id, x));
    }
    return { members: [...members.values()], groups: [...groups.values()] };
  }, [projectIds.join()]);
}

/** cols：成员 / 群组两栏的断点（默认 ≥ sm 两栏；放在窄右栏里时只在中屏两栏） */
function AssigneePicker({ projectIds, users, groups, onUsers, onGroups, cols = "sm:grid-cols-2" }: {
  projectIds: string[]; users: string[]; groups: string[]; onUsers: (v: string[]) => void; onGroups: (v: string[]) => void; cols?: string;
}) {
  const c = useCandidates(projectIds);
  const toggle = (list: string[], v: string, on: boolean) => (on ? [...list, v] : list.filter((x) => x !== v));
  if (c.loading) return <Loading rows={2} />;
  return (
    <div className={cn("grid gap-3", cols)} data-req-assign="">
      <fieldset className="grid content-start gap-2 rounded-[10px] border px-3 py-2.5">
        <legend className="px-1 text-[13px] font-medium">成员</legend>
        {c.data?.members.length ? c.data.members.map((m) => (
          <CheckField key={m.user.id} checked={users.includes(m.user.id)} onChange={(on) => onUsers(toggle(users, m.user.id, on))}>{m.user.display_name}<small className="text-faint">{loginName(m.user)}</small></CheckField>
        )) : <p className="text-[12px] text-muted-foreground">项目里还没有成员</p>}
      </fieldset>
      <fieldset className="grid content-start gap-2 rounded-[10px] border px-3 py-2.5">
        <legend className="px-1 text-[13px] font-medium">群组（团队）</legend>
        {c.data?.groups.length ? c.data.groups.map((g) => (
          <CheckField key={g.group.id} checked={groups.includes(g.group.id)} onChange={(on) => onGroups(toggle(groups, g.group.id, on))}>{g.group.name}</CheckField>
        )) : <p className="text-[12px] text-muted-foreground">没有授权给这些项目的群组</p>}
      </fieldset>
      <ErrorBox error={c.error} />
    </div>
  );
}

export function AssignDialog({ r, onClose, onDone }: { r: Requirement; onClose: () => void; onDone: () => void }) {
  const [users, setUsers] = useState(r.assignees.users.map((u) => u.id));
  const [groups, setGroups] = useState(r.assignees.groups.map((g) => g.id));
  const a = useAction();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      await patch(`/stories/${r.id}`, { assignees: { users, groups } });
      toast.ok("已更新指派");
      onDone();
      onClose();
    });
  };
  return (
    <FormDialog wide onClose={onClose} title="修改指派" desc={`可以指派给主项目和关联项目的成员和群组；群组成员都会在首页「等我处理」看到这个${r.type.builtin === "bug" ? " Bug" : "需求"}。`}>
      <form onSubmit={submit} className="form">
        <AssigneePicker projectIds={[r.project.id, ...r.linked_projects.map((p) => p.id)]} users={users} groups={groups} onUsers={setUsers} onGroups={setGroups} />
        <ErrorBox error={a.error} />
        <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy}>保存</Button></div>
      </form>
    </FormDialog>
  );
}

// ---------------------------------------------------------------- 2 需求管理（/stories，?project= 只看一个项目）

const STORY_FILTERS: [string, string][] = [["open", "进行中"], ["todo", "等我处理"], ["mine", "指派给我"], ["finished", "已完成·已关闭"]];
const linkedCount = (r: ReqBrief) => (r.linked_projects?.length ?? 0) + (r.linked_projects_hidden ?? 0);
const linkedTitle = (r: ReqBrief) =>
  `关联项目：${[...(r.linked_projects ?? []).map((x) => x.name), ...(r.linked_projects_hidden ? [`另有 ${r.linked_projects_hidden} 个无权查看`] : [])].join("、")}`;
const finished = (p: Page) => !!p.closed_at || p.story!.status === "done" || p.story!.status === "rejected";

/** 事项按类型请求，状态和当前阶段筛选作用于已加载的部分。 */
export function StoriesPage() {
  const now = useNow();
  const org = useOrg();
  const { project, projects: scopeProjects } = useScope();
  const mine = useMyProjects();
  const projects = mine.data ?? [];
  const orgProjects = org ? scopeProjects.filter((p) => p.org.id === org.id) : scopeProjects;
  const projectsLoaded = mine.data !== undefined;
  const hasOrgProjects = orgProjects.length > 0;
  const [creatingProject, setCreatingProject] = useState(false);
  const [filter, setFilter] = useTab(STORY_FILTERS.map(([k]) => k));
  const typesPath = project ? `/projects/${project.id}/item-types` : org ? `/orgs/${org.id}/item-types` : null;
  const types = useLoad(async () => ({ path: typesPath, items: typesPath ? (await get<{ items: ItemType[] }>(typesPath)).items : [] }), [typesPath]);
  const allTypes = types.data?.path === typesPath ? types.data.items : [];
  const itemTypes = allTypes.filter((t) => t.builtin !== "bug");
  const legacyType = useQuery("type");
  useEffect(() => {
    if (allTypes.some((t) => t.builtin === "bug" && t.prefix === legacyType)) {
      navigate(moduleHref("/bugs", project, "", org), true);
    }
  }, [allTypes, legacyType, project, org]);
  const [type, setType] = useTab(["all", ...itemTypes.map((t) => t.prefix)], "all", "type");
  const selected = itemTypes.find((t) => t.prefix === type);
  const [stageFilter, setStageFilter] = useState({ key: "", name: "all" });
  const stageKey = `${typesPath}:${type}`;
  const stage = stageFilter.key === stageKey ? stageFilter.name : "all";
  const list = usePaged<Page>(org && !types.loading && types.data?.path === typesPath ? `/pages${qs({ org_id: org.id, project_id: project?.id, page_type: "requirement", item_scope: "requirements", item_type: selected?.id, limit: 50 })}` : null);
  const all = list.items.filter((p) => p.story && p.story.type.builtin !== "bug" && (!selected || p.story.type.id === selected.id) && p.org_id === org?.id);
  const matches = (p: Page, f: string) => f === "todo" ? reqTodo(p) : f === "mine" ? p.story!.mine && !finished(p) : f === "finished" ? finished(p) : !finished(p);
  const shown = all.filter((p) => matches(p, filter) && (!selected || stage === "all" || (stage === "other" ? !!p.story!.stage && !selected.default_stages.includes(p.story!.stage.name) : p.story!.stage?.name === stage.slice(5))));
  const projName = (id: string) => projects.find((x) => x.id === id)?.name;
  const canPublish = project ? project.can_publish : orgProjects.some((p) => p.can_publish);
  const defaultStoryProj = project?.can_publish ? project : orgProjects.find((p) => p.can_publish);
  const extra = selected ? `type=${encodeURIComponent(selected.prefix)}` : undefined;
  const newHref = storyNewHref(defaultStoryProj?.org.slug ?? org?.slug, defaultStoryProj?.slug, extra);
  const onNewStory = () => {
    if (projectsLoaded && !hasOrgProjects) {
      toast.err("当前工作区还没有项目，请先创建项目");
      return;
    }
    if (projectsLoaded && !canPublish) {
      toast.err("你在当前工作区的项目中没有创建需求的权限（需要项目编辑及以上角色）");
      return;
    }
    navigate(newHref);
  };
  return (
    <PageBox className="max-w-none">
      <PageHeader title={<span className="inline-flex items-center gap-3"><ModuleMark k={2} className="size-8 rounded-[10px] text-[15px]" />需求管理</span>}
        desc={<>{project ? `${project.name}：` : ""}跟进需求与交付阶段，指派给成员或群组；缺陷请到 BUG / 反馈处理。</>}
        actions={<Button size="lg" onClick={onNewStory}><Plus />新建需求</Button>} />
      <Tabs value={type} onValueChange={setType} aria-label="需求类型">
        <TabsList className={PAGE_TABS_LIST}>
          <TabsTrigger value="all" className={PAGE_TABS_TRIGGER}>全部</TabsTrigger>
          {itemTypes.map((t) => <TabsTrigger key={t.id} value={t.prefix} className={PAGE_TABS_TRIGGER}>{t.name}</TabsTrigger>)}
        </TabsList>
      </Tabs>
      <div className="flex min-w-0 flex-wrap items-center gap-3">
        <Tabs value={filter} onValueChange={setFilter} className="min-w-0 flex-1">
        <TabsList className={PAGE_TABS_LIST}>
          {STORY_FILTERS.map(([k, label]) => {
            const n = all.filter((p) => matches(p, k)).length;
            return <TabsTrigger key={k} value={k} className={PAGE_TABS_TRIGGER}>{label}{n ? <span className={cn("ml-1.5 rounded-full px-1.5 text-[12px] tabular-nums", k === "todo" ? "bg-coral text-white" : "bg-secondary")}>{n}{list.hasMore ? "+" : ""}</span> : null}</TabsTrigger>;
          })}
        </TabsList>
      </Tabs>
      {selected && <Select value={stage} onValueChange={(name) => setStageFilter({ key: stageKey, name })}>
        <SelectTrigger aria-label="当前阶段" className="w-full sm:w-56"><SelectValue>当前阶段：{stage === "all" ? "全部" : stage === "other" ? "其他" : stage.slice(5)}</SelectValue></SelectTrigger>
        <SelectContent>
          <SelectItem value="all">全部</SelectItem>
          {selected.default_stages.map((name) => <SelectItem key={name} value={`name:${name}`}>{name}</SelectItem>)}
          <SelectItem value="other">其他</SelectItem>
        </SelectContent>
      </Select>}
      </div>
      <div className="grid gap-3">
        <ErrorBox error={types.error} />
        <ErrorBox error={list.error} />
        {!types.loading && !types.error && !list.loading && !list.error && shown.length === 0 ? (
          all.length ? <Empty icon={<FileText />} title="没有符合条件的需求">换个筛选试试。</Empty>
            : projectsLoaded && !hasOrgProjects ? (
              <Empty icon={<FileText />} title="当前工作区还没有项目">
                <div className="grid gap-3">
                  <span>需求与 Bug 必须归属项目，请先创建项目。</span>
                  {org && isAdmin(org) && (
                    <div>
                      <Button size="sm" onClick={() => setCreatingProject(true)}>新建项目</Button>
                    </div>
                  )}
                </div>
              </Empty>
            )
            : <Empty icon={<FileText />} title={project ? "这个项目还没有需求" : "还没有需求"}>{canPublish ? <>点「新建需求」提给团队，或让 agent 用 MCP 的 create_story。</> : "项目编辑及以上可以新建需求。"}</Empty>
        ) : (
          <TableCard><Table data-story-list="" className="max-sm:[&_td]:px-2 max-sm:[&_th]:px-2">
            <TableHeader><TableRow>
              <TableHead className="w-[96px]">编号</TableHead><TableHead>标题</TableHead>{!project && <TableHead className="max-md:hidden">项目</TableHead>}{!selected && <TableHead>类型</TableHead>}<TableHead>当前阶段</TableHead><TableHead>状态</TableHead><TableHead className="max-sm:hidden">优先级</TableHead>
              <TableHead className="max-md:hidden">指派</TableHead><TableHead className="max-lg:hidden">期望完成</TableHead><TableHead className="max-sm:hidden">更新</TableHead><TableHead className="w-10 px-1.5! text-center"><span className="sr-only">收藏</span></TableHead>
            </TableRow></TableHeader>
            <TableBody>
              {shown.map((p) => {
                const r = p.story!;
                const pProj = projects.find((x) => x.id === p.project_id);
                const pOrgSlug = p.org_slug ?? pProj?.org.slug ?? org?.slug;
                const pProjSlug = p.project_slug ?? pProj?.slug ?? (p.project_id === project?.id ? project.slug : undefined);
                return (
                  <TableRow key={p.id} data-story-row={r.code} className="group">
                    <TableCell className="font-mono text-[12px] whitespace-nowrap text-muted-foreground"><CopyKey k={r.code} /></TableCell>
                    <TableCell className="max-w-[420px] max-sm:max-w-[96px]">
                      <Link to={pageHref(pOrgSlug, pProjSlug, p.id)} className="block truncate font-medium hover:underline">{p.title}</Link>
                      {p.closed_at && <span className="text-[12px] text-faint">已关闭</span>}
                      {project && p.project_id !== project.id && <span data-story-linked="" className="text-[12px] text-faint">关联自 {projName(p.project_id) ?? "其他项目"}</span>}
                    </TableCell>
                    {!project && (
                      <TableCell className="max-w-[200px] max-md:hidden">
                        <span className="flex min-w-0 items-center gap-1.5">
                          <span className="truncate">{projName(p.project_id)}</span>
                          {linkedCount(r) > 0 && <span data-story-linked="" title={linkedTitle(r)} className="shrink-0 rounded-full bg-secondary px-1.5 text-[12px] tabular-nums">+{linkedCount(r)}</span>}
                        </span>
                      </TableCell>
                    )}
                    {!selected && <TableCell className="text-xs">{r.type.name}</TableCell>}
                    <TableCell>{r.stage ? <div className="grid gap-1 text-xs">
                      <span className="flex flex-wrap gap-1" aria-label={`第 ${r.stage.index + 1} 个阶段，共 ${r.stage.count} 个阶段`}>
                        {Array.from({ length: r.stage.count }, (_, i) => <span key={i} className={cn("size-1.5 rounded-full", i < r.stage!.index ? "bg-emerald-500" : i === r.stage!.index ? "bg-blue-500" : "bg-muted-foreground/25")} />)}
                      </span><span>{r.stage.name}</span>
                    </div> : <span className="text-faint">—</span>}</TableCell>
                    <TableCell><span data-req-status={r.status} className={cn("rounded-full px-2 py-px text-[12px] font-medium whitespace-nowrap", reqTodo(p) ? "bg-coral-soft text-coral-ink" : REQ_STATUS_CLS[r.status])}>{reqChip(p)}</span></TableCell>
                    <TableCell className="max-sm:hidden">{r.priority ? <span className={cn("rounded-full px-2 py-px text-[12px] font-medium", r.priority === "P0" ? "bg-coral-soft text-coral-ink" : "bg-secondary")}>{r.priority}</span> : <span className="text-faint">—</span>}</TableCell>
                    <TableCell className="max-w-[200px] truncate max-md:hidden">{reqAssignees(p)}</TableCell>
                    <TableCell className="whitespace-nowrap text-muted-foreground max-lg:hidden">{r.due_at ? fmtDue(r.due_at, new Date(now)) : "—"}</TableCell>
                    <TableCell className="whitespace-nowrap text-muted-foreground max-sm:hidden" title={fmtTime(p.updated_at)}>{fmtRel(p.updated_at, new Date(now))}</TableCell>
                    <TableCell className="w-10 px-1.5! text-center"><FavoriteButton pageId={p.id} size="xs" className="mx-auto" /></TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table></TableCard>
        )}
        {(types.loading || list.loading) && <Loading rows={2} />}
        <MoreButton p={list} />
      </div>
      {creatingProject && org && isAdmin(org) && (
        <NewProjectDialog
          org={org}
          onClose={() => setCreatingProject(false)}
          onCreated={(p) => {
            setCreatingProject(false);
            navigate(moduleHref("/stories", { slug: p.slug, org }));
          }}
        />
      )}
    </PageBox>
  );
}

// ---------------------------------------------------------------- 新建 / 编辑（独立页面）

/** datetime-local 值 ↔ ISO（带本地时区偏移） */
const toLocal = (iso: string | null) => {
  if (!iso) return "";
  const d = new Date(iso);
  return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
};
const fromLocal = (v: string) => (v ? new Date(v).toISOString() : null);

export function RequirementEdit({ id }: { id?: string }) {
  const { me } = useSession();
  const currentOrg = useOrg();
  const { project: scopedProject, projects: scopeProjects } = useScope();
  const projects = useMyProjects();
  const qp = useQuery("project");
  const typePrefix = useQuery("type");
  const existing = useLoad(() => (id ? get<Requirement>(`/stories/${id}`) : Promise.resolve(null)), [id]);
  const [creatingProject, setCreatingProject] = useState(false);
  const allProjects = projects.data ?? [];
  const targetOrg = scopedProject
    ? (me?.orgs.find((o) => o.id === scopedProject.org.id) ?? currentOrg)
    : currentOrg;
  const orgProjects = useMemo(
    () => (targetOrg ? allProjects.filter((p) => p.org.id === targetOrg.id) : scopeProjects),
    [allProjects, targetOrg, scopeProjects],
  );
  const publishable = useMemo(() => orgProjects.filter((p) => p.can_publish), [orgProjects]);
  const [projectId, setProjectId] = useState("");
  /** 关联项目（不含主项目） */
  const [linked, setLinked] = useState<string[]>([]);
  const [title, setTitle] = useState("");
  const [text, setText] = useState("");
  const [priority, setPriority] = useState("");
  const [due, setDue] = useState("");
  const [summary, setSummary] = useState("");
  const [users, setUsers] = useState<string[]>([]);
  const [groups, setGroups] = useState<string[]>([]);
  const [files, setFiles] = useState<File[]>([]);
  const a = useAction();
  const types = useLoad(async () => ({ projectId, items: !id && projectId ? (await get<{ items: ItemType[] }>(`/projects/${projectId}/item-types`)).items : [] }), [id, projectId]);
  const itemTypes = types.data?.projectId === projectId ? types.data.items.filter((t) => !t.disabled && t.builtin !== "bug").sort((a, b) => a.position - b.position) : [];
  const [typeId, setTypeId] = useState("");
  const selectedType = itemTypes.find((t) => t.id === typeId) ?? itemTypes.find((t) => t.prefix === typePrefix) ?? itemTypes.find((t) => t.builtin === "story") ?? itemTypes[0];
  useEffect(() => {
    if (!id && types.data?.projectId === projectId && types.data.items.some((t) => t.builtin === "bug" && t.prefix === typePrefix)) {
      const bugProj = allProjects.find((p) => p.id === projectId);
      navigate(bugNewHref(bugProj?.org.slug ?? targetOrg?.slug, bugProj?.slug), true);
    }
  }, [id, types.data, typePrefix, projectId, allProjects, targetOrg?.slug]);
  const [stages, setStages] = useState<StageDraft[] | null>(null);
  const [adjusting, setAdjusting] = useState(false);
  const stageDraft = stages ?? selectedType?.default_stages.map((name) => ({ name })) ?? [];
  const stageError = stages ? validateStages(stages) : null;
  const r = existing.data;
  useEffect(() => {
    if (r?.type.builtin === "bug") {
      const rp = allProjects.find((p) => p.id === r.project.id);
      navigate(bugEditHref(r.org.slug, r.project.slug ?? rp?.slug, r.id), true);
    }
  }, [r, allProjects]);
  useDocTitle(existing.error ? "页面不存在" : r && `编辑 ${r.code}`);
  useEffect(() => {
    if (!r) return;
    setProjectId(r.project.id);
    setLinked(r.linked_projects.map((p) => p.id));
    setTitle(r.title);
    setText(r.body);
    setPriority(r.priority ?? "");
    setDue(toLocal(r.due_at));
    setUsers(r.assignees.users.map((u) => u.id));
    setGroups(r.assignees.groups.map((g) => g.id));
  }, [r]);
  useEffect(() => {
    if (id) return;
    if (projectId && publishable.some((p) => p.id === projectId)) return;
    const matched = (scopedProject && publishable.find((p) => p.id === scopedProject.id))
      ?? (qp ? publishable.find((p) => p.id === qp || p.slug === qp) : undefined)
      ?? publishable[0];
    setProjectId(matched?.id ?? "");
  }, [id, projectId, publishable, scopedProject, qp]);

  const [pathname, search = ""] = useLocation().split("?");
  const route = parseRouteScope(pathname, search);
  const selectedProj = publishable.find((p) => p.id === projectId);
  const sp = new URLSearchParams(search);
  const hasOrgOrProjParam = sp.has("org") || sp.has("project");
  const editProjSlug = r ? (r.project.slug ?? allProjects.find((x) => x.id === r.project.id)?.slug) : undefined;
  const canonicalPath = id
    ? (r && r.type.builtin !== "bug" && r.org.slug && editProjSlug ? storyEditHref(r.org.slug, editProjSlug, r.id) : null)
    : (selectedProj && (route.isLegacy || hasOrgOrProjParam) ? storyNewHref(selectedProj.org.slug, selectedProj.slug) : null);
  useCanonicalPath(canonicalPath, id ? undefined : { stripParams: ["org", "project"] });

  // 编辑时沿用需求附件接口；插入光标由 MdEditor 处理。
  const uploadImage = async (f: File) => {
    if (!id) return null;
    const up = await post<{ inline_url: string | null; name: string }>(`/stories/${id}/files${qs({ name: f.name })}`, f);
    if (!up.inline_url) {
      toast.err("只有 PNG / JPG / GIF / WebP 能内联显示，已作为附件上传");
      return null;
    }
    toast.ok("已插入图片");
    return `![${up.name}](${up.inline_url})`;
  };

  // 关联项目候选：与主项目同组织、我是 editor 的项目；编辑时已关联但我不是 editor 的项目只读显示（保持关联，服务端也要求 editor 才能增删）
  const orgId = r?.org.id ?? publishable.find((p) => p.id === projectId)?.org.id;
  const linkable = publishable.filter((p) => p.org.id === orgId && p.id !== projectId);
  const locked = (r?.linked_projects ?? []).filter((p) => !linkable.some((x) => x.id === p.id));
  /** 新建时换主项目：选中的是已关联项目则与原主项目互换；换组织时清空关联 */
  const pickPrimary = (v: string) => {
    const org = publishable.find((p) => p.id === v)?.org.id;
    const sameOrg = (x: string) => publishable.find((p) => p.id === x)?.org.id === org;
    setLinked((l) => [...(l.includes(v) && projectId ? [projectId] : []), ...l.filter((x) => x !== v && sameOrg(x))]);
    setProjectId(v);
    setTypeId("");
    setStages(null);
    setAdjusting(false);
    setUsers([]);
    setGroups([]);
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      let pid = id;
      let savedOrgSlug = r?.org.slug;
      let savedProjSlug = editProjSlug;
      if (id) {
        const before = r!.linked_projects.map((p) => p.id).sort().join();
        await patch(`/stories/${id}`, {
          title, body: text, priority: priority || null, due_at: fromLocal(due), assignees: { users, groups },
          ...([...linked].sort().join() !== before ? { linked_project_ids: linked } : {}),
        });
      } else {
        if (!selectedType || types.loading) throw new Error("请先选择事项类型");
        if (stageError) throw new Error(stageError);
        const p = await post<Page>("/pages", {
          project_id: projectId, title, kind: "openui", page_type: "requirement", visibility: "project", summary: summary.trim() || undefined,
          story: { type_id: selectedType.id, ...(stages ? { stages: stages.map((s) => s.name.trim()) } : {}), body: text, priority: priority || null, due_at: fromLocal(due), assignees: { users, groups }, linked_project_ids: linked },
        });
        pid = p.id;
        savedOrgSlug = p.org_slug ?? selectedProj?.org.slug ?? targetOrg?.slug;
        savedProjSlug = p.project_slug ?? selectedProj?.slug;
        for (const f of files) {
          try {
            await post(`/stories/${pid}/files${qs({ name: f.name })}`, f);
          } catch (err) {
            toast.err(`${f.name} 上传失败：${(err as Error).message}`);
          }
        }
      }
      patchCachedPage(pid!);
      toast.ok(id ? "已保存" : "已创建需求");
      navigate(pageHref(savedOrgSlug, savedProjSlug, pid!));
    });
  };
  if (existing.error) return <AuthCard><ErrorBox error={existing.error} /></AuthCard>;
  if (!id && projects.error) return <AuthCard><ErrorBox error={projects.error} /></AuthCard>;
  if ((id && !r) || projects.loading) return <PageBox><Loading rows={6} /></PageBox>;
  if (r && !r.me.can_edit) return <AuthCard><Notice tone="warning">只有项目编辑及以上可以编辑需求。</Notice></AuthCard>;
  if (!id && !orgProjects.length) {
    return (
      <AuthCard title="当前工作区还没有项目">
        <Notice tone="error">当前工作区还没有项目，需求与 Bug 必须归属项目，请先创建项目。</Notice>
        {targetOrg && isAdmin(targetOrg) ? (
          <div className="flex flex-wrap gap-2">
            <Button onClick={() => setCreatingProject(true)}>新建项目</Button>
            <Button variant="ghost" asChild><Link to={moduleHref("/stories", null, "", targetOrg)}>返回需求管理</Link></Button>
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">请联系工作区管理员先创建项目。</p>
        )}
        {creatingProject && targetOrg && isAdmin(targetOrg) && (
          <NewProjectDialog
            org={targetOrg}
            onClose={() => setCreatingProject(false)}
            onCreated={(p) => {
              setCreatingProject(false);
              setProjectId(p.id);
            }}
          />
        )}
      </AuthCard>
    );
  }
  if (!id && !publishable.length) {
    return (
      <AuthCard title="没有创建需求的权限">
        <Notice tone="warning">你在当前工作区的项目中没有创建需求的权限（需要项目编辑及以上角色）。</Notice>
      </AuthCard>
    );
  }

  const detailHref = r ? pageHref(r.org.slug, editProjSlug, r.id) : "";
  const listHref = r
    ? moduleHref("/stories", editProjSlug ? { slug: editProjSlug, org: { slug: r.org.slug } } : null, "", { slug: r.org.slug })
    : moduleHref("/stories", selectedProj ?? scopedProject ?? null, "", targetOrg);

  return (
    <PageBox className="max-w-none">
      <div data-req-form="">
        <PageHeader crumbs={<><Link to={listHref}>需求管理</Link>{r && <Link to={detailHref}>{r.code}</Link>}</>}
          title={r ? `编辑 ${r.code}` : "新建需求"} desc={r ? undefined : "提给团队的新需求：写清背景与目标，附上补充文档，指派给成员或群组；被指派者会在首页「等我处理」看到。"} />
        {!id && <div className="mt-5 grid gap-3" role="group" aria-label="需求类型">
          <ErrorBox error={types.error} />
          {types.loading ? <Loading rows={1} /> : <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 xl:grid-cols-4">
            {itemTypes.map((t) => <button key={t.id} type="button" aria-pressed={selectedType?.id === t.id}
              className={cn("grid min-w-0 gap-1 rounded-xl border p-4 text-left transition-colors hover:bg-muted/50", selectedType?.id === t.id && "border-primary bg-primary/5 ring-1 ring-primary")}
              onClick={() => { setTypeId(t.id); setStages(null); setAdjusting(false); }}>
              <b className="break-words text-sm">{t.name}</b><small className="text-muted-foreground">{t.prefix} · {t.default_stages.length} 个阶段</small>
            </button>)}
          </div>}
        </div>}
        {/* 宽屏：主栏（标题、正文 + 紧贴的操作栏）+ 右栏（阶段、项目、可见范围、优先级、期望完成、指派、摘要、附件），栅格与需求详情 / Bug 表单一致；窄屏依次排列，操作按钮在最后 */}
        {/* 新建页编辑器上方多了类型卡片，--md-editor-offset 按实际占用调大，编辑器吃掉剩余高度 */}
        <form onSubmit={submit} className={cn("form-with-bar mt-6 grid items-start gap-x-7 gap-y-5 min-[1100px]:grid-cols-[minmax(0,1fr)_340px] min-[1100px]:grid-rows-[auto_auto_1fr] min-[1100px]:gap-y-0 min-[1500px]:grid-cols-[minmax(0,1fr)_392px]", !id && "[--md-editor-offset:490px]")}>
          <div className="grid min-w-0 gap-5">
            <Field label="标题"><Input required maxLength={200} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="例如：支持订单部分退款" /></Field>
            <MdEditor label="正文（Markdown）" value={text} onChange={setText} upload={id ? uploadImage : undefined}
              size="lg" rows={24} disabled={a.busy} placeholder={"## 背景\n\n## 目标\n\n## 验收标准\n- "} />
          </div>
          <aside aria-label="需求属性" className="grid min-w-0 content-start gap-5 min-[1100px]:row-span-3">
            {!id && selectedType && <div role="group" aria-label="阶段" className="grid gap-3 rounded-xl border p-4">
              <div className="flex flex-wrap items-center justify-between gap-2"><span className="text-sm font-medium">阶段 <small className="text-muted-foreground">从「{selectedType.name}」类型带过来</small></span>
                <Button type="button" variant="ghost" size="sm" aria-expanded={adjusting} onClick={() => setAdjusting((v) => !v)}>{adjusting ? "收起调整" : "调整"}</Button></div>
              <div className="flex flex-wrap items-center gap-2 text-xs">{stageDraft.length ? stageDraft.map((s, i) => <span key={i} className="inline-flex items-center gap-2">{i > 0 && <span aria-hidden="true" className="text-faint">→</span>}<span data-stage-name="" className="rounded-md bg-secondary px-2 py-1">{s.name || "未命名"}</span></span>) : <span className="text-faint">不带阶段</span>}</div>
              {adjusting && <StageListEditor value={stageDraft} onChange={setStages} disabled={a.busy} />}
              {stageError && <p role="alert" className="text-sm text-destructive">{stageError}</p>}
            </div>}
            {!id && (
              <Field label="主项目" hint="编号按主项目递增，创建后不能改">
                <NativeSelect aria-label="主项目" value={projectId} onChange={pickPrimary}
                  options={publishable.map((p) => [p.id, `${p.org.name} / ${p.name}`] as [string, string])} />
              </Field>
            )}
            {id && <Field label="主项目" hint="编号按主项目递增，不能改"><Input value={r!.project.name} disabled /></Field>}
            {(linkable.length > 0 || locked.length > 0 || (r?.linked_projects_hidden ?? 0) > 0) && (
              <fieldset data-req-projects="" className="grid content-start gap-2 rounded-[10px] border px-3 py-2.5">
                <legend className="px-1 text-[13px] font-medium">关联项目（可选）</legend>
                <p className="text-[12px] text-muted-foreground">关联项目的成员也能看到这条需求，它也会出现在这些项目的需求列表里；状态、评论、附件只有一份。</p>
                {linkable.map((p) => (
                  <CheckField key={p.id} checked={linked.includes(p.id)} onChange={(on) => setLinked((l) => (on ? [...l, p.id] : l.filter((x) => x !== p.id)))}>{p.name}</CheckField>
                ))}
                {locked.map((p) => <p key={p.id} className="text-[13px]">{p.name} <small className="text-faint">（你不是该项目编辑，不能取消关联）</small></p>)}
                {(r?.linked_projects_hidden ?? 0) > 0 && <p className="text-[12px] text-faint">另有 {r!.linked_projects_hidden} 个你看不到的关联项目，保存时保持不变。</p>}
              </fieldset>
            )}
            <div className="grid gap-4 sm:max-[1099px]:grid-cols-2">
              <Field label="优先级">
                <NativeSelect aria-label="优先级" value={priority || "none"} onChange={(v) => setPriority(v === "none" ? "" : v)}
                  options={[["none", "不设"], ...PRIORITIES.map((p) => [p, p] as [string, string])]} />
              </Field>
              <Field label="期望完成时间"><Input type="datetime-local" value={due} onChange={(e) => setDue(e.target.value)} /></Field>
            </div>
            <div className="grid gap-2">
              <span className="text-[13px] font-medium">指派给</span>
              <AssigneePicker projectIds={projectId ? [projectId, ...linked] : []} users={users} groups={groups} onUsers={setUsers} onGroups={setGroups} cols="sm:max-[1099px]:grid-cols-2" />
            </div>
            {!id && (
              <>
                <Field label="卡片摘要（可选）" hint="首页卡片上显示的一句话"><Input maxLength={300} value={summary} onChange={(e) => setSummary(e.target.value)} /></Field>
                <Field label="附件（可选）" hint="PDF、Word、Excel、PPT、图片、压缩包等；创建后自动上传">
                  <Input type="file" multiple onChange={(e) => setFiles(Array.from(e.target.files ?? []))} />
                </Field>
              </>
            )}
          </aside>
          <div className="form-actions-bar min-[1100px]:col-start-1">
            <ErrorBox error={a.error} />
            <div className="form-actions">
              <Button type="button" variant="ghost" onClick={() => (history.length > 1 ? history.back() : navigate(r ? detailHref : listHref))}>取消</Button>
              <Button type="submit" loading={a.busy} disabled={a.busy || !projectId || (!id && (types.loading || !selectedType || !!stageError))}>{id ? "保存" : "创建需求"}</Button>
              {!id && <span className="ml-auto self-center text-xs text-muted-foreground">图片可在创建后的编辑页通过编辑器工具栏上传并插入正文。</span>}
            </div>
          </div>
        </form>
      </div>
    </PageBox>
  );
}
