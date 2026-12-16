// 项目主页：概览（工作台筛到本项目）、成员与群组（直接成员、项目群组、邀请）、设置（api.md §4.3、§4.4、§7.1）；页面元数据编辑器供详情页「管理」使用
import { useState, type FormEvent, type ReactNode } from "react";
import { ArrowRightLeft, Bug, FileText, ListChecks, ShieldCheck } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import { del, get, patch, post, put, qs } from "../api";
import { groupHref, moduleHref, orgHref, projectHref, slugHint } from "../nav";
import { Link, navigate } from "../router";
import {
  AuthCard, CheckField, Empty, ErrorBox, Field, fmtTime, FormDialog, loadMyProjects, Loading, MoreButton, NativeSelect, Notice, Page as Shell,
  Panel, refreshBugSummary, ROLE_LABEL, TableCard, VIS_LABEL, toast, useAction, useLoad, usePaged,
  useSession, useTab,
} from "../ui";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { ImWebhooks } from "../components/im-webhooks";
import { TransferDialog } from "../components/transfer-dialog";
import { invalidateFeeds } from "../lib/feed-store";
import { invalidateNotifications } from "../lib/notifications";
import { SLUG_RE } from "./home";
import { ProjectItemTypes } from "./item-types";
import { Dashboard } from "./workbench";
import { InfoList, Invites, isAdmin, MemberPicker, RoleDialog } from "./org";
import { loginName, type Group, type Org, type Page, type Paged, type Project, type ProjectGroupGrant, type ProjectMember, type ProjectRole, type Visibility } from "../types";


const PROJECT_ROLES: [ProjectRole, string][] = (["viewer", "editor", "admin"] as ProjectRole[]).map((r) => [r, ROLE_LABEL[r]]);

/** 先从 /api/me/projects（跨组织、整会话缓存）按 slug 找；组织管理员可能没有项目角色而不在其中，再翻组织项目列表 */
async function findProject(org: Org, slug: string): Promise<Project | null> {
  const mine = (await loadMyProjects()).find((p) => p.org.id === org.id && p.slug === slug);
  if (mine) return get<Project>(`/projects/${mine.id}`);
  if (org.my_role === "member") return null;
  let cursor: string | null = null;
  do {
    const r: Paged<Project> = await get(`/orgs/${org.id}/projects${qs({ limit: 200, cursor })}`);
    const p = r.items.find((x) => x.slug === slug);
    if (p) return p;
    cursor = r.next_cursor;
  } while (cursor);
  return null;
}

/** 项目主页（/?project=slug）：项目头部 + 「概览 / 成员与群组 / 设置」；概览 = 仪表盘只看本项目（workbench.tsx Dashboard） */
export function ProjectPage({ orgSlug, projectSlug }: { orgSlug: string; projectSlug: string }) {
  const { me } = useSession();
  const org = me!.orgs.find((o) => o.slug === orgSlug);
  const proj = useLoad(() => (org ? findProject(org, projectSlug) : Promise.resolve(null)), [org?.id, projectSlug]);
  const admin = proj.data?.my_role === "admin" || org?.my_role === "owner" || org?.my_role === "admin";
  const [tab, setTab] = useTab(admin ? ["overview", "members", "settings"] : ["overview", "members"]);
  if (proj.loading && !proj.data) return <Loading />;
  if (!org || !proj.data) return <AuthCard title="项目不存在或无权访问"><p className="text-sm"><Link className="link" to={org ? orgHref(org.slug) : "/"}>返回项目大厅</Link></p></AuthCard>;
  const p = proj.data;
  const projectRef = { slug: p.slug, org: { slug: org.slug } };
  return (
    <Tabs value={tab} onValueChange={setTab} className="gap-5">
      {/* 项目头部（各分段共用）：面包屑「工作区 / 项目 角色」；下一行项目大标题紧跟分段，右侧提供直达三大支柱快捷入口 */}
      <header className="grid gap-2">
        <span className="flex min-w-0 flex-wrap items-center gap-2 text-[13px] text-muted-foreground">
          <Link to={orgHref(org.slug)} className="hover:text-foreground">{org.name}</Link><span aria-hidden="true">/</span>
          <span className="truncate">{p.name}</span>
          <Badge variant="secondary">{p.my_role ? ROLE_LABEL[p.my_role] : "工作区管理员"}</Badge>
        </span>
        <div className="flex flex-wrap items-center gap-x-5 gap-y-3">
          <h1 data-project-name="" className="min-w-0 text-[26px] leading-tight font-semibold tracking-[-0.01em] [overflow-wrap:anywhere] max-sm:text-[22px]">{p.name}</h1>
          <TabsList className="h-auto max-w-full overflow-x-auto rounded-full bg-muted p-1 [scrollbar-width:none]">
            <TabsTrigger value="overview" className="rounded-full px-3.5">概览</TabsTrigger>
            <TabsTrigger value="members" className="rounded-full px-3.5">成员与群组</TabsTrigger>
            {admin && <TabsTrigger value="settings" className="rounded-full px-3.5">设置</TabsTrigger>}
          </TabsList>
          <div role="group" aria-label="直达项目三大支柱" className="flex flex-wrap items-center gap-1.5 min-[1100px]:ml-auto">
            <Button variant="outline" size="sm" className="hit-44" asChild>
              <Link to={moduleHref("/board", projectRef, "", org)}>
                <FileText aria-hidden="true" className="size-3.5 text-mint-ink" />
                项目文档
              </Link>
            </Button>
            <Button variant="outline" size="sm" className="hit-44" asChild>
              <Link to={moduleHref("/stories", projectRef, "", org)}>
                <ListChecks aria-hidden="true" className="size-3.5" />
                需求管理
              </Link>
            </Button>
            <Button variant="outline" size="sm" className="hit-44" asChild>
              <Link to={moduleHref("/bugs", projectRef, "", org)}>
                <Bug aria-hidden="true" className="size-3.5" />
                BUG 与反馈
              </Link>
            </Button>
          </div>
        </div>
        {p.description && tab === "overview" && <p className="max-w-[72ch] text-sm text-muted-foreground">{p.description}</p>}
      </header>
      <TabsContent value="overview"><Dashboard projectId={p.id} /></TabsContent>
      <TabsContent value="members">
        <Shell>
          {p.description && <p className="max-w-[72ch] text-sm text-muted-foreground">{p.description}</p>}
          <div className="flex flex-col gap-10">
            <Section title="直接成员" desc="工作区所有者/管理员自动拥有项目管理员权限。"><Members org={org} project={p} admin={admin} /></Section>
            <Section title="项目群组" desc="本项目自己的群组（成员自动获得所选角色）和已授权的工作区级群组。4 小时内有页面发给它的群组标为活跃，agent 发页面时优先发给活跃群组。"><ProjectGroups org={org} project={p} admin={admin} /></Section>
            {admin && <Section title="邀请" desc="工作区外的人用邀请链接加入本项目。"><Invites org={org} listPath={`/projects/${p.id}/invites`} targets={["project"]} projectId={p.id} /></Section>}
          </div>
        </Shell>
      </TabsContent>
      {admin && <TabsContent value="settings"><Shell><ProjectSettings org={org} project={p} onSaved={proj.reload} /></Shell></TabsContent>}
    </Tabs>
  );
}

function Section({ title, desc, children }: { title: string; desc?: string; children: ReactNode }) {
  return (
    <section className="grid gap-3">
      <div><h2 className="text-base font-bold">{title}</h2>{desc && <p className="mt-0.5 text-[13px] text-muted-foreground">{desc}</p>}</div>
      {children}
    </section>
  );
}

/** 页面设置（详情页「管理」）：标题、可见性、提交开关、结果可见范围、关闭/重新打开、删除。改成「公开」、关闭与删除都要在对话框里显式确认；已关闭时设置只读 */
export function PageMetaEditor({ page, groups, onSaved, onDeleted }: { page: Page; groups: Group[]; onSaved: () => void; onDeleted: () => void }) {
  const [f, setF] = useState({
    title: page.title, visibility: page.visibility, group_ids: page.group_ids,
    accept_responses: page.accept_responses, results_visible_to: page.results_visible_to,
  });
  const [ask, setAsk] = useState<null | "public" | "delete" | "close">(null);
  const a = useAction();
  const closed = !!page.closed_at;
  const setClosed = (close: boolean) =>
    a.run(async () => {
      await post(`/pages/${page.id}/${close ? "close" : "reopen"}`);
      toast.ok(close ? "已关闭" : "已重新打开");
      onSaved();
    });
  const doSave = () =>
    a.run(async () => {
      await patch(`/pages/${page.id}`, { ...f, group_ids: f.visibility === "groups" ? f.group_ids : [] });
      toast.ok("已保存");
      onSaved();
    });
  const save = (e: FormEvent) => {
    e.preventDefault();
    if (f.visibility === "public" && page.visibility !== "public") setAsk("public");
    else doSave();
  };
  // 候选：本项目的项目群组在前，再组织级群组；不显示其他项目的群组
  const candidates = [...groups.filter((g) => g.project_id === page.project_id), ...groups.filter((g) => !g.project_id)];
  const toggleGroup = (id: string) =>
    setF({ ...f, group_ids: f.group_ids.includes(id) ? f.group_ids.filter((g) => g !== id) : [...f.group_ids, id] });
  return (
    <form onSubmit={save} className="form">
      {closed && <Notice tone="warning">页面已关闭：只有发布者和项目管理员能看到，任何人都不能提交。重新打开后才能修改设置。</Notice>}
      <Field label="标题"><Input required maxLength={200} value={f.title} onChange={(e) => setF({ ...f, title: e.target.value })} /></Field>
      <Field label="可见性">
        {/* 不再提供 org（已等同 project）；已有 org 页面显示成「项目成员」，不改动时原样保存 */}
        <NativeSelect<Visibility> aria-label="可见性" value={f.visibility === "org" ? "project" : f.visibility} onChange={(v) => setF({ ...f, visibility: v })}
          options={(["public", "project", "groups"] as Visibility[]).map((v) => [v, VIS_LABEL[v]])} />
      </Field>
      {f.visibility === "groups" && (
        <div className="checks">
          {candidates.length === 0 && <span className="muted small">本项目和工作区都还没有群组。</span>}
          {candidates.map((g) => (
            <CheckField key={g.id} checked={f.group_ids.includes(g.id)} onChange={() => toggleGroup(g.id)}>
              {g.name}{g.project_id && <span className="muted small">（本项目）</span>}
            </CheckField>
          ))}
        </div>
      )}
      {page.category !== "read" && <CheckField checked={f.accept_responses} onChange={(v) => setF({ ...f, accept_responses: v })}>接受提交</CheckField>}
      <Field label="结果可见范围">
        <NativeSelect value={f.results_visible_to} onChange={(v) => setF({ ...f, results_visible_to: v })}
          options={[["managers", "仅页面管理者"], ["viewers", "所有能查看页面的人"]]} />
      </Field>
      <ErrorBox error={a.error} />
      <div className="form-actions">
        <Button type="submit" loading={a.busy} disabled={a.busy || closed || (f.visibility === "groups" && f.group_ids.length === 0)}>保存</Button>
        {page.can_close && (closed
          ? <Button type="button" variant="outline" disabled={a.busy} onClick={() => setClosed(false)}>重新打开</Button>
          : <Button type="button" variant="outline" disabled={a.busy} onClick={() => setAsk("close")}>关闭页面</Button>)}
        <Button type="button" variant="ghost-destructive" disabled={a.busy} onClick={() => setAsk("delete")}>删除页面</Button>
      </div>
      <AlertDialog open={ask !== null} onOpenChange={(o) => !o && setAsk(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{ask === "delete" ? `删除页面「${page.title}」？` : ask === "close" ? `关闭页面「${page.title}」？` : "改为公开？"}</AlertDialogTitle>
            <AlertDialogDescription>
              {ask === "delete" ? "删除后页面和临时链接都无法访问，已收集的提交一并不可见。"
                : ask === "close" ? "关闭后只有发布者和项目管理员能看到页面和结果；其他成员、群组、临时链接和公开访问都看不到，任何人都不能再提交。随时可以重新打开。"
                : "公开后，任何拿到链接的人（包括未登录的人）都能查看这个页面。"}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction variant={ask === "delete" ? "destructive" : "default"}
              onClick={() => (ask === "delete" ? a.run(async () => (await del(`/pages/${page.id}`), onDeleted())) : ask === "close" ? setClosed(true) : doSave())}>
              {ask === "delete" ? "删除" : ask === "close" ? "确认关闭" : "确认公开"}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </form>
  );
}

function Members({ org, project, admin }: { org: Org; project: Project; admin: boolean }) {
  const { me } = useSession();
  const list = usePaged<ProjectMember>(`/projects/${project.id}/members`);
  const [role, setRole] = useState<ProjectRole>("editor");
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<ProjectMember | null>(null);
  const a = useAction();
  const remove = (uid: string, self: boolean) =>
    confirm(self ? "确定退出该项目？" : "确定移除该成员？") &&
    a.run(async () => {
      await del(`/projects/${project.id}/members/${uid}`);
      if (self) {
        await loadMyProjects(true);
        navigate(orgHref(org.slug));
      } else list.reload();
    });
  return (
    <div className="stack">
      {admin && <div className="flex justify-end"><Button size="sm" onClick={() => setAdding(true)}>添加成员</Button></div>}
      <ErrorBox error={list.error || a.error} />
      <TableCard><Table>
        <TableHeader><TableRow><TableHead>成员</TableHead><TableHead>角色</TableHead><TableHead>加入时间</TableHead><TableHead /></TableRow></TableHeader>
        <TableBody>
          {list.items.map((m) => {
            const self = m.user.id === me!.user.id;
            return (
              <TableRow key={m.user.id}>
                <TableCell><div className="font-medium">{m.user.display_name}{self && <span className="muted font-normal">（我）</span>}</div><div className="muted small">{loginName(m.user)}</div></TableCell>
                <TableCell>{ROLE_LABEL[m.role]}</TableCell>
                <TableCell>{fmtTime(m.joined_at)}</TableCell>
                <TableCell className="text-right">
                  {admin && <Button size="sm" variant="ghost" onClick={() => setEditing(m)}>编辑</Button>}
                  {(admin || self) && (
                    <Button size="sm" variant="ghost-destructive" disabled={a.busy} onClick={() => remove(m.user.id, self)}>{self ? "退出" : "移除"}</Button>
                  )}
                </TableCell>
              </TableRow>
            );
          })}
        </TableBody>
      </Table></TableCard>
      <MoreButton p={list} />
      {adding && (
        <FormDialog onClose={() => setAdding(false)} title="添加成员" desc="只能添加本工作区成员；工作区外的人用下方「邀请」。">
          <div className="form">
            <Field label="角色"><NativeSelect value={role} onChange={setRole} options={PROJECT_ROLES} /></Field>
            <MemberPicker orgId={org.id}
              onPick={async (uid) => (await post(`/projects/${project.id}/members`, { user_id: uid, role }), toast.ok("已添加"), list.reload())} />
          </div>
        </FormDialog>
      )}
      {editing && (
        <RoleDialog title={`修改 ${editing.user.display_name} 的项目角色`} value={editing.role} options={PROJECT_ROLES} onClose={() => setEditing(null)}
          onSave={async (r) => (await patch(`/projects/${project.id}/members/${editing.user.id}`, { role: r }), list.reload())} />
      )}
    </div>
  );
}

/** 项目群组：本项目自己的群组（可新建；成员在群组页管理；授权不能单独撤销）+ 已授权的工作区级群组（可授权/撤销） */
function ProjectGroups({ org, project, admin }: { org: Org; project: Project; admin: boolean }) {
  const grants = useLoad(() => get<{ items: ProjectGroupGrant[] }>(`/projects/${project.id}/groups`), [project.id]);
  const [dlg, setDlg] = useState<null | "create" | "grant">(null);
  const [editing, setEditing] = useState<ProjectGroupGrant | null>(null);
  const a = useAction();
  const setRole = (gid: string, role: ProjectRole) => put(`/projects/${project.id}/groups/${gid}`, { role }).then(() => grants.reload());
  const items = grants.data?.items ?? [];
  const granted = new Set(items.map((g) => g.group.id));
  return (
    <div className="stack">
      {admin && (
        <div className="flex flex-wrap justify-end gap-2">
          <Button size="sm" variant="outline" onClick={() => setDlg("grant")}>授权工作区级群组</Button>
          <Button size="sm" onClick={() => setDlg("create")}>新建项目群组</Button>
        </div>
      )}
      <ErrorBox error={grants.error || a.error} />
      {items.length > 0 && (
        <div className="list">
          {items.map((g) => {
            const own = g.project_id === project.id;
            return (
              <div key={g.group.id} className="list-row">
                <div className="list-main">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="list-title">{g.group.name}</span>
                    <Badge variant={own ? "info" : "secondary"}>{own ? "项目群组" : "工作区群组"}</Badge>
                    {g.active && <Badge variant="success">活跃</Badge>}
                  </div>
                  <div className="list-meta">{g.last_page_at ? `最近发页 ${fmtTime(g.last_page_at)}` : "还没有页面发给它"}</div>
                </div>
                <div className="list-stat">{g.member_count !== undefined && <><b>{g.member_count}</b> 人</>}</div>
                <div className="list-actions">
                  <span className="self-center text-[13px] text-muted-foreground">{ROLE_LABEL[g.role]}</span>
                  {own && <Button size="sm" variant="ghost" asChild><Link to={groupHref(org.slug, g.group.id)}>成员</Link></Button>}
                  {admin && <Button size="sm" variant="ghost" onClick={() => setEditing(g)}>编辑</Button>}
                  {admin && !own && (
                    <Button size="sm" variant="ghost-destructive" disabled={a.busy}
                      onClick={() => a.run(async () => (await del(`/projects/${project.id}/groups/${g.group.id}`), grants.reload()))}>撤销授权</Button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
      {grants.data?.items.length === 0 && <Empty icon={<ShieldCheck />} title="还没有项目群组">新建项目群组后，群组成员会按所选角色访问本项目，agent 也能把页面直接发给这个群组。</Empty>}
      {dlg === "create" && <NewProjectGroupDialog project={project} onClose={() => setDlg(null)} onDone={grants.reload} />}
      {dlg === "grant" && <GrantGroupDialog org={org} granted={granted} onClose={() => setDlg(null)} onGrant={setRole} />}
      {editing && (
        <RoleDialog title={`修改群组「${editing.group.name}」的项目角色`} value={editing.role} onClose={() => setEditing(null)}
          options={editing.project_id === project.id ? PROJECT_ROLES.filter(([r]) => r !== "admin") : PROJECT_ROLES}
          onSave={(r) => setRole(editing.group.id, r)} />
      )}
    </div>
  );
}

function NewProjectGroupDialog({ project, onClose, onDone }: { project: Project; onClose: () => void; onDone: () => void }) {
  const [f, setF] = useState({ name: "", role: "viewer" as ProjectRole });
  const a = useAction();
  const create = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      await post(`/projects/${project.id}/groups`, f);
      toast.ok("已创建项目群组");
      onDone();
      onClose();
    });
  };
  return (
    <FormDialog onClose={onClose} title="新建项目群组" desc="只属于本项目；你会自动加入，成员按所选角色访问本项目。">
      <form onSubmit={create} className="form">
        <Field label="名称"><Input required maxLength={100} placeholder="例如：前端组" value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} /></Field>
        <Field label="成员角色"><NativeSelect value={f.role} onChange={(v) => setF({ ...f, role: v })} options={PROJECT_ROLES.filter(([r]) => r !== "admin")} /></Field>
        <ErrorBox error={a.error} />
        <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy}>创建群组</Button></div>
      </form>
    </FormDialog>
  );
}

function GrantGroupDialog({ org, granted, onClose, onGrant }: { org: Org; granted: Set<string>; onClose: () => void; onGrant: (gid: string, role: ProjectRole) => Promise<unknown> }) {
  const groups = useLoad(() => get<Paged<Group>>(`/orgs/${org.id}/groups?limit=200`), [org.id]);
  const [pick, setPick] = useState({ group_id: "", role: "viewer" as ProjectRole });
  const a = useAction();
  return (
    <FormDialog onClose={onClose} title="授权工作区级群组" desc="群组成员按所选角色访问本项目。">
      <form className="form" onSubmit={(e) => (e.preventDefault(), a.run(async () => (await onGrant(pick.group_id, pick.role), onClose())))}>
        <Field label="群组">
          <NativeSelect aria-label="群组" value={pick.group_id} onChange={(v) => setPick({ ...pick, group_id: v })}
            options={[["", "选择群组"], ...(groups.data?.items.filter((g) => !g.project_id && !granted.has(g.id)).map((g) => [g.id, g.name] as [string, string]) ?? [])]} />
        </Field>
        <Field label="角色"><NativeSelect aria-label="角色" value={pick.role} onChange={(v) => setPick({ ...pick, role: v })} options={PROJECT_ROLES} /></Field>
        <ErrorBox error={groups.error || a.error} />
        <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" disabled={!pick.group_id || a.busy} loading={a.busy}>授权</Button></div>
      </form>
    </FormDialog>
  );
}

function ProjectSettings({ org, project, onSaved }: { org: Org; project: Project; onSaved: () => void }) {
  const [editing, setEditing] = useState(false);
  const [transferring, setTransferring] = useState(false);
  const a = useAction();
  const orgAdmin = isAdmin(org);
  return (
    <div className="stack">
    <div className="cols-2">
      <Panel title="基本信息" actions={<Button variant="outline" size="sm" onClick={() => setEditing(true)}>编辑</Button>}>
        <InfoList items={[["名称", project.name], ["标识（slug）", <span className="font-mono">{project.slug}</span>], ["描述", project.description || "—"]]} />
      </Panel>
      {orgAdmin && (
        <Panel
          title="转移项目"
          desc="将本项目及旗下全部页面、需求、Bug、知识库完整迁移至其他工作区，原有链接与编号保持不变。"
          actions={
            <Button variant="outline" onClick={() => setTransferring(true)}>
              <ArrowRightLeft />转移项目
            </Button>
          }
        />
      )}
      <Panel title="删除项目" desc="删除后项目内所有页面将不可访问。" danger
        actions={<Button variant="destructive" disabled={a.busy}
          onClick={() => confirm(`确定删除项目「${project.name}」？`) && a.run(async () => {
            await del(`/projects/${project.id}`);
            await loadMyProjects(true);
            refreshBugSummary();
            invalidateFeeds();
            invalidateNotifications();
            navigate(orgHref(org.slug));
          })}>删除项目</Button>} />
      <Panel title="事项类型" className="xl:col-span-2"><ProjectItemTypes project={project} /></Panel>
      <ErrorBox error={a.error} />
      {editing && <ProjectEditDialog org={org} project={project} onClose={() => setEditing(false)} onSaved={onSaved} />}
      {transferring && orgAdmin && (
        <TransferDialog
          mode="project"
          sourceOrgId={org.id}
          projects={[{ id: project.id, name: project.name, slug: project.slug }]}
          onClose={() => setTransferring(false)}
          onSuccess={(res, targetOrg) => {
            const nextSlug = "project" in res ? res.project.slug : project.slug;
            navigate(projectHref(targetOrg.slug, nextSlug));
          }}
        />
      )}
    </div>
    <ImWebhooks base={`/projects/${project.id}`} />
    </div>
  );
}

function ProjectEditDialog({ org, project, onClose, onSaved }: { org: Org; project: Project; onClose: () => void; onSaved: () => void }) {
  const [f, setF] = useState({ name: project.name, slug: project.slug, description: project.description });
  const a = useAction();
  const slugErr = slugHint(f.slug, "project");
  const save = (e: FormEvent) => {
    e.preventDefault();
    if (slugErr) return;
    a.run(async () => {
      const p = await patch<Project>(`/projects/${project.id}`, f);
      await loadMyProjects(true);
      toast.ok("已保存");
      onClose();
      if (p.slug !== project.slug) navigate(projectHref(org.slug, p.slug, "tab=settings"), true);
      else onSaved();
    });
  };
  return (
    <FormDialog onClose={onClose} title="编辑项目">
      <form onSubmit={save} className="form">
        <Field label="名称"><Input required value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} /></Field>
        <Field label="标识（slug）" hint={slugErr ? <span className="text-destructive">{slugErr}</span> : undefined}>
          <Input required pattern={SLUG_RE.source} value={f.slug} onChange={(e) => setF({ ...f, slug: e.target.value })} className="font-mono" aria-invalid={!!slugErr} />
        </Field>
        <Field label="描述"><Textarea rows={3} maxLength={2000} value={f.description} onChange={(e) => setF({ ...f, description: e.target.value })} /></Field>
        <ErrorBox error={a.error} />
        <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy || !!slugErr}>保存</Button></div>
      </form>
    </FormDialog>
  );
}
