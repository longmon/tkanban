// Bug 兼容列表与表单（详情统一在 /pages/:id；契约见 bug-contract / bug-prominence-contract）：
// 3 BUG / 反馈（/bugs）：项目 Bug 列表或跨项目的我的 Bug（含 MCP / API 外部反馈）；
// /projects/:pid/bugs/new、/bugs/new（先选项目）与 /bugs/:id/edit 表单（BugEdit）。
// 描述和评论支持粘贴 / 拖拽 / 选择图片：先传附件，再把 inline_url 写进 Markdown；新建时先占位，建好 bug 后逐个上传再回写描述。
import { useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Bug as BugIcon, MessageSquare, Paperclip, Plus } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { cn } from "@/lib/utils";
import { errMsg, get, patch, post, qs } from "../api";
import { Link, navigate, useCanonicalPath, useLocation, useQuery } from "../router";
import {
  AuthCard, BUG_SEVERITY_CLS, BUG_SEVERITY_LABEL, BUG_STATUS_CLS, BUG_STATUS_LABEL, CheckField, CopyKey, Empty, ErrorBox, Field, fmtRel, fmtTime, Loading,
  MoreButton, NativeSelect, Notice, Page as PageBox, PageHeader, PAGE_TABS_LIST, PAGE_TABS_TRIGGER, refreshBugSummary, TableCard, toast, useAction, useActiveProject,
  useBugSummary, useLoad, useMyProjects, useNow, usePaged, useSession, useTab,
} from "../ui";
import { isAdmin, NewProjectDialog } from "./org";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { MdEditor, upErr } from "../components/markdown";
import { FavoriteButton } from "../components/favorite-button";
import { ModuleMark } from "../shell";
import { bugEditHref, bugNewHref, getRememberedProject, moduleHref, pageHref, parseRouteScope, useOrg, useScope } from "../nav";
import { useDocTitle } from "../title";
import { useSummary } from "../lib/summary";
import { loginName, type Bug, type BugBrief, type BugCounts, type BugFile, type BugSeverity, type BugStatus, type MyBug, type Paged, type ProjectMember } from "../types";

const SEVERITIES: BugSeverity[] = ["critical", "major", "normal", "minor"];
const STATUSES: BugStatus[] = ["open", "in_progress", "fixed", "closed"];
const SOURCE_LABEL: Record<string, string> = { web: "网页", mcp: "MCP", api: "API" };
/** 宽屏主栏 + 右栏（与需求详情 requirement.tsx 同一栅格） */
const WIDE_COLS = "min-[1100px]:grid-cols-[minmax(0,1fr)_340px] min-[1500px]:grid-cols-[minmax(0,1fr)_392px]";
/** 严重程度左侧色条 */
const SEV_BAR: Record<string, string> = { critical: "border-l-coral", major: "border-l-warning", normal: "border-l-primary/40", minor: "border-l-border" };

const short = (h: string | null | undefined) => (h ? h.slice(0, 8) : "");

const Pill = ({ cls, children, ...p }: { cls: string; children: ReactNode; [k: `data-${string}`]: string }) =>
  <span {...p} className={cn("inline-flex rounded-full px-2 py-px text-[12px] font-medium whitespace-nowrap", cls)}>{children}</span>;

/** 回项目 Bug 列表的地址（优先使用直接拿到的 orgSlug/projectSlug，缺失时从「我的项目」里按 id 找） */
function useProjectBugsUrl(projectId: string | undefined, orgSlug?: string, projectSlug?: string) {
  const projects = useMyProjects();
  const p = (projects.data ?? []).find((x) => x.id === projectId);
  if (p) return moduleHref("/bugs", p);
  if (orgSlug && projectSlug) return moduleHref("/bugs", { slug: projectSlug, org: { slug: orgSlug } });
  return moduleHref("/bugs", undefined);
}

// ---------------------------------------------------------------- 列表表格（项目 Bug Tab 与我的 Bug 共用）

function BugTable({ items, withProject }: { items: (BugBrief | MyBug)[]; withProject?: boolean }) {
  const now = useNow();
  const orgSlug = useOrg()?.slug;
  const { project: scopedProject, projects } = useScope();
  return (
    <TableCard><Table data-bug-list="" className="max-sm:[&_td]:px-2 max-sm:[&_th]:px-2">
      <TableHeader><TableRow>
        <TableHead className="w-[84px]">编号</TableHead><TableHead>标题</TableHead>
        {withProject && <TableHead className="max-md:hidden">项目</TableHead>}
        <TableHead>严重程度</TableHead><TableHead>状态</TableHead>
        <TableHead className="max-md:hidden">指派</TableHead><TableHead className="max-lg:hidden">来源</TableHead>
        {!withProject && <TableHead className="max-lg:hidden">分支 / commit</TableHead>}
        <TableHead className="max-sm:hidden">更新</TableHead>
        <TableHead className="w-10 px-1.5! text-center"><span className="sr-only">收藏</span></TableHead>
      </TableRow></TableHeader>
      <TableBody>
        {items.map((b) => {
          const mp = projects.find((x) => x.id === b.project_id);
          const bOrgSlug = b.org_slug ?? ("project" in b ? b.project.org_slug : undefined) ?? mp?.org.slug ?? orgSlug;
          const bProjSlug = b.project_slug ?? ("project" in b ? b.project.slug : undefined) ?? mp?.slug ?? (scopedProject?.id === b.project_id ? scopedProject.slug : undefined);
          return (
          <TableRow key={b.id} data-bug-row={b.key} data-severity={b.severity} className="group">
            <TableCell className={cn("border-l-[3px] font-mono text-[12px] whitespace-nowrap text-muted-foreground", SEV_BAR[b.severity])}><CopyKey k={b.key} /></TableCell>
            <TableCell className="max-w-[360px]">
              <Link to={pageHref(bOrgSlug, bProjSlug, b.id)} className="block truncate font-medium hover:underline">{b.title}</Link>
              {(b.comments_count > 0 || b.files_count > 0) && (
                <span className="flex gap-2.5 text-[12px] text-faint">
                  {b.comments_count > 0 && <span className="inline-flex items-center gap-1"><MessageSquare className="size-3" />{b.comments_count}</span>}
                  {b.files_count > 0 && <span className="inline-flex items-center gap-1"><Paperclip className="size-3" />{b.files_count}</span>}
                </span>
              )}
            </TableCell>
            {withProject && "project" in b && (
              <TableCell className="max-w-[160px] truncate max-md:hidden"><Link to={moduleHref("/bugs", { slug: b.project.slug, org: { slug: b.project.org_slug } })} className="hover:underline">{b.project.name}</Link></TableCell>
            )}
            <TableCell><Pill cls={BUG_SEVERITY_CLS[b.severity]}>{BUG_SEVERITY_LABEL[b.severity]}</Pill></TableCell>
            <TableCell><Pill cls={BUG_STATUS_CLS[b.status]} data-bug-status={b.status}>{BUG_STATUS_LABEL[b.status]}</Pill></TableCell>
            <TableCell className="max-w-[160px] truncate max-md:hidden">{b.assignees.length ? b.assignees.map((u) => u.name).join("、") : <span className="text-faint">—</span>}</TableCell>
            <TableCell className="max-lg:hidden"><Badge variant={b.source === "web" ? "secondary" : "info"}>{SOURCE_LABEL[b.source] ?? b.source}</Badge></TableCell>
            {!withProject && (
              <TableCell className="max-w-[180px] truncate font-mono text-[12px] text-muted-foreground max-lg:hidden">
                {b.branch || b.commit_hash ? <>{b.branch}{b.branch && b.commit_hash && " @ "}{short(b.commit_hash)}</> : "—"}
              </TableCell>
            )}
            <TableCell className="whitespace-nowrap text-muted-foreground max-sm:hidden" title={fmtTime(b.updated_at)}>{fmtRel(b.updated_at, new Date(now))}</TableCell>
            <TableCell className="w-10 px-1.5! text-center"><FavoriteButton pageId={b.id} size="xs" className="mx-auto" /></TableCell>
          </TableRow>
          );
        })}
      </TableBody>
    </Table></TableCard>
  );
}

const statusOptions: [string, string][] = [["all", "全部状态"], ...STATUSES.map((s) => [s, BUG_STATUS_LABEL[s]] as [string, string])];
const severityOptions: [string, string][] = [["all", "全部严重程度"], ...SEVERITIES.map((s) => [s, BUG_SEVERITY_LABEL[s]] as [string, string])];

/** 没有 Bug 时：三种提交方式 */
function BugOnboarding({ newHref }: { newHref: string }) {
  return (
    <Empty icon={<BugIcon />} title="还没有 Bug">
      <span className="mt-1 grid gap-1.5 text-left">
        <span>1. 后台：点<Link to={newHref} className="link">「新建 Bug」</Link>，截图可直接粘贴进描述。</span>
        <span>2. MCP：在仓库目录让 agent 调用 create_bug，或运行 <code className="font-mono text-[12px]">tkanban bug new</code>，自动带上分支与 commit。</span>
        <span>3. API：<code className="font-mono text-[12px]">POST /api/projects/{"{pid}"}/bugs</code>（访问令牌需 publish 权限）。</span>
      </span>
    </Empty>
  );
}

// ---------------------------------------------------------------- 项目页 Bug Tab

/** 统计条：可点击筛选（致命 = 严重程度致命） */
const STAT_KEYS: [keyof BugCounts, string][] = [["open", "待处理"], ["in_progress", "处理中"], ["fixed", "已修复"], ["closed", "已关闭"], ["critical_open", "致命未解决"]];

/** 项目 Bug 列表多一个「未解决」（open + in_progress） */
const listStatusOptions: [string, string][] = [statusOptions[0], ["unresolved", "未解决"], ...statusOptions.slice(1)];

export function BugList({ projectId, projectName }: { projectId: string; projectName: string }) {
  // 状态筛选写在地址栏 ?status=；没有 status 时 ?tab=open（同 /bugs 的「全部未解决」）= 未解决
  const [status, setStatus] = useTab(listStatusOptions.map(([k]) => k), useQuery("tab") === "open" ? "unresolved" : "all", "status");
  const [severity, setSeverity] = useState("all");
  const [mine, setMine] = useState(false);
  const [external, setExternal] = useState(() => new URLSearchParams(location.search).get("tab") === "feedback");
  const [text, setText] = useState("");
  const [q, setQ] = useState("");
  const path = `/projects/${projectId}/bugs${qs({
    status: status === "all" ? null : status, severity: severity === "all" ? null : severity, assignee: mine ? "me" : null, source: external ? "external" : null, q, limit: 50,
  })}`;
  const list = usePaged<BugBrief>(path);
  // 统计条不随筛选变：单独取一次（limit=1 只为拿 counts）
  const counts = useLoad(() => get<{ counts?: BugCounts }>(`/projects/${projectId}/bugs?limit=1`).then((r) => r.counts ?? null), [projectId]);
  const org = useOrg();
  const { project: scopedProject, projects } = useScope();
  const proj = (scopedProject?.id === projectId ? scopedProject : undefined) ?? projects.find((p) => p.id === projectId);
  const newHref = bugNewHref(proj?.org.slug ?? org?.slug, proj?.slug);
  const filtered = q || status !== "all" || severity !== "all" || mine || external;
  const pickStat = (k: keyof BugCounts) =>
    k === "critical_open" ? (setSeverity(severity === "critical" ? "all" : "critical"), setStatus("unresolved")) : (setStatus(status === k ? "all" : k), setSeverity("all"));
  return (
    <PageBox className="max-w-none">
      <PageHeader title={TITLE} desc={`${projectName}：项目成员都可以提交和处理 Bug；agent 用 MCP 的 create_bug 提交时会自动带上分支、commit 等环境信息。`}
        actions={<Button size="lg" asChild><Link to={newHref}><Plus />新建 Bug</Link></Button>} />
      {counts.data && (
        <div role="group" aria-label="Bug 统计" className="mt-5 grid grid-cols-5 gap-2.5 max-sm:grid-cols-3">
          {STAT_KEYS.map(([k, label]) => {
            const on = k === "critical_open" ? severity === "critical" : status === k;
            return (
              <button key={k} type="button" aria-pressed={on} onClick={() => pickStat(k)} data-stat={k}
                className={cn("rounded-[14px] border bg-card px-3.5 py-2.5 text-left outline-none transition-colors hover:border-input focus-visible:ring-[3px] focus-visible:ring-ring/80",
                  on && "border-primary bg-primary-soft", k === "critical_open" && counts.data![k] > 0 && "border-coral/50")}>
                <b className={cn("block text-[22px] leading-tight font-semibold tabular-nums", k === "critical_open" && counts.data![k] > 0 && "text-coral-ink")}>{counts.data![k]}</b>
                <small className="text-[12px] text-muted-foreground">{label}</small>
              </button>
            );
          })}
        </div>
      )}
      <div className="mt-4 flex flex-wrap items-center gap-2.5" role="search" aria-label="筛选 Bug">
        <NativeSelect size="sm" className="w-[120px]" aria-label="状态" value={status} onChange={setStatus} options={listStatusOptions} />
        <NativeSelect size="sm" className="w-[140px]" aria-label="严重程度" value={severity} onChange={setSeverity} options={severityOptions} />
        <CheckField checked={mine} onChange={setMine}>指派给我</CheckField>
        <CheckField checked={external} onChange={setExternal}>外部反馈（MCP / API 提交）</CheckField>
        <form className="ml-auto flex gap-1.5 max-sm:w-full" onSubmit={(e) => (e.preventDefault(), setQ(text.trim()))}>
          <Input type="search" aria-label="搜索标题" placeholder="搜索标题，回车" className="h-8 w-full sm:w-[220px]" value={text} onChange={(e) => setText(e.target.value)} />
        </form>
      </div>
      <div className="mt-4 grid gap-3">
        <ErrorBox error={list.error} />
        {!list.loading && !list.error && list.items.length === 0
          ? filtered ? <Empty icon={<BugIcon />} title="没有符合条件的 Bug">换个筛选条件试试。</Empty> : <BugOnboarding newHref={newHref} />
          : <BugTable items={list.items} />}
        {list.loading && <Loading rows={2} />}
        <MoreButton p={list} />
      </div>
    </PageBox>
  );
}

// ---------------------------------------------------------------- 我的 Bug（/bugs）

const SCOPES: [string, string][] = [["assigned", "指派给我"], ["reported", "我报告的"], ["open", "全部未解决"], ["feedback", "外部反馈"]];
const TITLE = <span className="inline-flex items-center gap-3"><ModuleMark k={3} className="size-8 rounded-[10px] text-[15px]" />BUG / 反馈</span>;

/** /bugs：有项目筛选时看该项目全部 Bug，否则跨项目 */
export function BugsPage() {
  const { project } = useScope();
  return project ? <BugList key={project.id} projectId={project.id} projectName={project.name} /> : <MyBugs />;
}

function MyBugs() {
  const [scope, setScope] = useTab(SCOPES.map(([k]) => k));
  const [status, setStatus] = useState("all");
  const [severity, setSeverity] = useState("all");
  // 只看当前组织（没有组织时不请求）
  const org = useOrg();
  const mine = useMyProjects();
  const { projects: scopeProjects } = useScope();
  const orgProjects = org ? scopeProjects.filter((p) => p.org.id === org.id) : scopeProjects;
  const projectsLoaded = mine.data !== undefined;
  const hasOrgProjects = orgProjects.length > 0;
  const [creatingProject, setCreatingProject] = useState(false);
  const sum = useBugSummary(org?.id).data;
  // 外部反馈 = 未解决里 MCP / API 提交的
  const list = usePaged<MyBug>(org ? `/me/bugs${qs({ org_id: org.id, scope: scope === "feedback" ? "open" : scope, source: scope === "feedback" ? "external" : null, status: status === "all" ? null : status, severity: severity === "all" ? null : severity, limit: 50 })}` : null);
  const all = useSummary(org?.id);
  const n = (k: string) => (k === "assigned" ? sum?.assigned_open : k === "reported" ? sum?.reported_open : k === "feedback" ? all?.bugs.feedback : undefined);
  const defaultBugProj = getRememberedProject(org?.id, orgProjects);
  return (
    <PageBox className="max-w-none">
      <PageHeader title={TITLE} desc="当前组织里你所在的项目，按严重程度排在前面；外部反馈是 agent（MCP）或程序（API）提交的。"
        actions={
          <Button
            size="lg"
            onClick={() => {
              if (projectsLoaded && !hasOrgProjects) {
                toast.err("当前工作区还没有项目，请先创建项目");
                return;
              }
              navigate(bugNewHref(defaultBugProj?.org.slug ?? org?.slug, defaultBugProj?.slug));
            }}
          >
            <Plus />新建 Bug
          </Button>
        } />
      <Tabs value={scope} onValueChange={setScope} className="mt-5">
        <TabsList className={PAGE_TABS_LIST}>
          {SCOPES.map(([k, label]) => (
            <TabsTrigger key={k} value={k} className={PAGE_TABS_TRIGGER}>{label}{n(k) ? <span className="ml-1.5 rounded-full bg-secondary px-1.5 text-[12px] tabular-nums">{n(k)}</span> : null}</TabsTrigger>
          ))}
        </TabsList>
      </Tabs>
      <div className="mt-4 flex flex-wrap items-center gap-2.5" role="search" aria-label="筛选 Bug">
        <NativeSelect size="sm" className="w-[120px]" aria-label="状态" value={status} onChange={setStatus}
          options={scope === "open" || scope === "feedback" ? statusOptions.filter(([k]) => k === "all" || k === "open" || k === "in_progress") : statusOptions} />
        <NativeSelect size="sm" className="w-[140px]" aria-label="严重程度" value={severity} onChange={setSeverity} options={severityOptions} />
        {status === "all" && scope !== "open" && scope !== "feedback" && <span className="text-[12px] text-faint">默认不含已关闭</span>}
      </div>
      <div className="mt-4 grid gap-3">
        <ErrorBox error={list.error} />
        {!list.loading && !list.error && list.items.length === 0
          ? projectsLoaded && !hasOrgProjects ? (
            <Empty icon={<BugIcon />} title="当前工作区还没有项目">
              <div className="grid gap-3">
                <span>需求与 Bug 必须归属项目，请先创建项目。</span>
                {org && isAdmin(org) && (
                  <div>
                    <Button size="sm" onClick={() => setCreatingProject(true)}>新建项目</Button>
                  </div>
                )}
              </div>
            </Empty>
          ) : <Empty icon={<BugIcon />} title={scope === "assigned" ? "没有指派给你的未解决 Bug" : scope === "reported" ? "你报告的 Bug 都处理完了" : scope === "feedback" ? "没有未解决的外部反馈" : "没有未解决的 Bug"} />
          : <BugTable items={list.items} withProject />}
        {list.loading && <Loading rows={2} />}
        <MoreButton p={list} />
      </div>
      {creatingProject && org && isAdmin(org) && (
        <NewProjectDialog
          org={org}
          onClose={() => setCreatingProject(false)}
          onCreated={(p) => {
            setCreatingProject(false);
            navigate(moduleHref("/bugs", { slug: p.slug, org }));
          }}
        />
      )}
    </PageBox>
  );
}

/** 上传一个附件，图片返回内联地址 */
async function uploadFile(bugId: string, f: File) {
  const up = await post<BugFile>(`/bugs/${bugId}/files${qs({ name: f.name })}`, f);
  if (!up.inline_url) toast.err(`${f.name} 不能内联显示，已作为附件上传`);
  return up.inline_url;
}

// ---------------------------------------------------------------- 新建 / 编辑

export function BugEdit({ projectId, id }: { projectId?: string; id?: string }) {
  const existing = useLoad(() => (id ? get<Bug>(`/bugs/${id}`) : Promise.resolve(null)), [id]);
  const b = existing.data;
  const pid = projectId ?? b?.project_id;
  useActiveProject(pid);
  const myProjects = useMyProjects().data ?? [];
  const proj = pid ? myProjects.find((x) => x.id === pid) : undefined;
  const orgSlug = b?.org_slug ?? b?.project?.org_slug ?? proj?.org.slug;
  const projectSlug = b?.project_slug ?? b?.project?.slug ?? proj?.slug;
  const canonicalPath = id
    ? (b && orgSlug && projectSlug ? bugEditHref(orgSlug, projectSlug, b.id) : null)
    : (projectId && proj ? bugNewHref(proj.org.slug, proj.slug) : null);
  useCanonicalPath(canonicalPath, !id && projectId ? { stripParams: ["org", "project"] } : undefined);
  const back = useProjectBugsUrl(pid, orgSlug, projectSlug);
  useDocTitle(existing.error ? "页面不存在" : b && `编辑 ${b.key}`);
  if (!id && !projectId) return <BugNew />;
  if (existing.error) return <AuthCard><ErrorBox error={existing.error} /></AuthCard>;
  if (id && !b) return <PageBox><Loading rows={6} /></PageBox>;
  if (b && !b.can_edit) return <AuthCard><Notice tone="warning">只有报告人、指派人和项目编辑及以上可以编辑这个 Bug。</Notice></AuthCard>;
  return <BugForm key={b?.id ?? "new"} bug={b ?? null} projectId={pid!} back={back} orgSlug={orgSlug} projectSlug={projectSlug} />;
}

/** /bugs/new：先选项目（仅当前工作区的项目），再填表单 */
function BugNew() {
  const { me } = useSession();
  const currentOrg = useOrg();
  const { project: scopedProject, projects: scopeProjects } = useScope();
  const projects = useMyProjects();
  const qp = useQuery("project");
  const orgParam = useQuery("org");
  const [pathname, search = ""] = useLocation().split("?");
  const route = parseRouteScope(pathname, search);
  const [pick, setPick] = useState("");
  const [creatingProject, setCreatingProject] = useState(false);

  const allProjects = projects.data ?? [];
  const urlMatchedProject = useMemo(() => {
    if (scopedProject) return scopedProject;
    if (!qp) return undefined;
    const matches = allProjects.filter((p) => (p.id === qp || p.slug === qp) && (!orgParam || p.org.slug === orgParam));
    return matches.find((p) => p.org.id === currentOrg?.id) ?? (matches.length === 1 ? matches[0] : undefined);
  }, [scopedProject, qp, orgParam, allProjects, currentOrg?.id]);

  const targetOrg = urlMatchedProject
    ? (me?.orgs.find((o) => o.id === urlMatchedProject.org.id) ?? currentOrg)
    : currentOrg;

  const orgProjects = useMemo(
    () => (targetOrg ? allProjects.filter((p) => p.org.id === targetOrg.id) : scopeProjects),
    [allProjects, targetOrg, scopeProjects],
  );

  const pid = (pick && orgProjects.some((p) => p.id === pick) ? pick : undefined) ?? urlMatchedProject?.id ?? orgProjects[0]?.id;
  const selectedProj = orgProjects.find((p) => p.id === pid) ?? urlMatchedProject;
  const sp = new URLSearchParams(search);
  const canonicalNew = selectedProj && (route.isLegacy || sp.has("org") || sp.has("project"))
    ? bugNewHref(selectedProj.org.slug, selectedProj.slug)
    : null;
  useCanonicalPath(canonicalNew, { stripParams: ["org", "project"] });

  if (projects.error) return <AuthCard><ErrorBox error={projects.error} /></AuthCard>;
  if (projects.loading && !projects.data) return <PageBox><Loading rows={6} /></PageBox>;
  if (!orgProjects.length || !pid) {
    return (
      <AuthCard title="当前工作区还没有项目">
        <Notice tone="error">当前工作区还没有项目，需求与 Bug 必须归属项目，请先创建项目。</Notice>
        {targetOrg && isAdmin(targetOrg) ? (
          <div className="flex flex-wrap gap-2">
            <Button onClick={() => setCreatingProject(true)}>新建项目</Button>
            <Button variant="ghost" asChild><Link to={moduleHref("/bugs", null, "", targetOrg)}>返回 BUG / 反馈</Link></Button>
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
              setPick(p.id);
            }}
          />
        )}
      </AuthCard>
    );
  }
  const picker = (
    <Field label="项目">
      <NativeSelect aria-label="项目" value={pid} onChange={setPick} options={orgProjects.map((p) => [p.id, `${p.org.name} / ${p.name}`] as [string, string])} />
    </Field>
  );
  const backHref = moduleHref("/bugs", selectedProj ?? null, "", targetOrg);
  return <BugForm key={pid} bug={null} projectId={pid} back={backHref} orgSlug={selectedProj?.org.slug} projectSlug={selectedProj?.slug} picker={picker} />;
}

function BugForm({ bug, projectId, back, orgSlug, projectSlug, picker }: { bug: Bug | null; projectId: string; back: string; orgSlug?: string; projectSlug?: string; picker?: ReactNode }) {
  const myProjects = useMyProjects().data ?? [];
  const formProj = myProjects.find((p) => p.id === projectId);
  const bugOrgSlug = bug?.org_slug ?? bug?.project?.org_slug ?? orgSlug ?? formProj?.org.slug;
  const bugProjSlug = bug?.project_slug ?? bug?.project?.slug ?? projectSlug ?? formProj?.slug;
  const [title, setTitle] = useState(bug?.title ?? "");
  const [text, setText] = useState(bug?.description ?? "");
  const [severity, setSeverity] = useState<BugSeverity>(bug?.severity ?? "normal");
  const [users, setUsers] = useState<string[]>(bug?.assignees.map((u) => u.id) ?? []);
  const [files, setFiles] = useState<File[]>([]);
  // 新建时粘贴的图片先用 blob: 地址占位，建好 bug 后上传并替换
  const pending = useRef(new Map<string, File>());
  const members = useLoad(() => get<Paged<ProjectMember>>(`/projects/${projectId}/members${qs({ limit: 200 })}`), [projectId]);
  const a = useAction();
  const upload = async (f: File) => {
    if (bug) return uploadFile(bug.id, f);
    const u = URL.createObjectURL(f);
    pending.current.set(u, f);
    return u;
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      const body = { title, description: text, severity, assignee_ids: users };
      if (bug) {
        await patch(`/bugs/${bug.id}`, body);
        refreshBugSummary();
        toast.ok("已保存");
        return navigate(pageHref(bugOrgSlug, bugProjSlug, bug.id));
      }
      // 占位的 blob: 地址不发给服务端，图片上传后再回写描述
      const holders = [...pending.current.keys()].filter((u) => text.includes(u));
      const created = await post<Bug>(`/projects/${projectId}/bugs`, { ...body, description: holders.reduce((t, u) => t.split(u).join(""), text) });
      let desc = text;
      for (const u of holders) {
        const f = pending.current.get(u)!;
        try {
          const url = await uploadFile(created.id, f);
          desc = desc.split(u).join(url ?? "");
        } catch (err) {
          toast.err(`${f.name} 上传失败：${upErr(err)}`);
          desc = desc.split(u).join("");
        }
        URL.revokeObjectURL(u);
      }
      if (holders.length) await patch(`/bugs/${created.id}`, { description: desc }).catch((err) => toast.err(`回写图片失败：${errMsg(err)}`));
      for (const f of files) {
        try {
          await post(`/bugs/${created.id}/files${qs({ name: f.name })}`, f);
        } catch (err) {
          toast.err(`${f.name} 上传失败：${upErr(err)}`);
        }
      }
      refreshBugSummary();
      toast.ok(`已提交 ${created.key}`);
      navigate(pageHref(created.org_slug ?? created.project?.org_slug ?? bugOrgSlug, created.project_slug ?? created.project?.slug ?? bugProjSlug, created.id));
    });
  };
  const toggle = (uid: string, on: boolean) => setUsers((l) => (on ? [...l, uid] : l.filter((x) => x !== uid)));
  return (
    <PageBox className="max-w-none">
      <div data-bug-form="">
        <PageHeader crumbs={<><Link to={back}>Bug</Link>{bug && <Link to={pageHref(bugOrgSlug, bugProjSlug, bug.id)}>{bug.key}</Link>}</>}
          title={bug ? `编辑 ${bug.key}` : "新建 Bug"} desc={bug ? undefined : "写清复现步骤、期望结果和实际结果；截图可直接粘贴到描述里。"} />
        {/* 宽屏：主栏（标题、描述）+ 右栏（项目、严重程度、指派、附件），栅格与详情页一致；窄屏依次排列，操作按钮在最后 */}
        <form onSubmit={submit} className={cn("form-with-bar mt-6 grid items-start gap-x-7 gap-y-5 min-[1100px]:grid-rows-[auto_auto_1fr] min-[1100px]:gap-y-0", WIDE_COLS, !bug && "[--md-editor-offset:380px]")}>
          <div className="grid min-w-0 gap-5">
            <Field label="标题"><Input required maxLength={200} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="例如：退款金额为 0 时页面报错" /></Field>
            <MdEditor label="描述（Markdown）" value={text} onChange={setText} upload={upload} size="lg" rows={24} disabled={a.busy}
              placeholder={"## 复现步骤\n1. \n\n## 期望结果\n\n## 实际结果\n"} />
          </div>
          <aside aria-label="Bug 属性" className="grid min-w-0 content-start gap-5 min-[1100px]:row-span-3">
            {picker}
            <Field label="严重程度">
              <NativeSelect aria-label="严重程度" value={severity} onChange={setSeverity} options={SEVERITIES.map((s) => [s, BUG_SEVERITY_LABEL[s]])} />
            </Field>
            <fieldset className="grid content-start gap-2 rounded-[10px] border px-3 py-2.5" data-bug-assign="">
              <legend className="px-1 text-[13px] font-medium">指派给</legend>
              {members.loading ? <Loading rows={2} /> : members.data?.items.length ? (
                <div className="grid gap-2">
                  {members.data.items.map((m) => (
                    <CheckField key={m.user.id} checked={users.includes(m.user.id)} onChange={(on) => toggle(m.user.id, on)}>{m.user.display_name}<small className="text-faint">{loginName(m.user)}</small></CheckField>
                  ))}
                </div>
              ) : <p className="text-[12px] text-muted-foreground">项目里还没有直接成员</p>}
              <ErrorBox error={members.error} />
            </fieldset>
            {!bug && (
              <Field label="附件（可选）" hint="日志、录屏等；创建后自动上传">
                <Input type="file" multiple aria-label="附件" onChange={(e) => setFiles(Array.from(e.target.files ?? []))} />
              </Field>
            )}
          </aside>
          <div className="form-actions-bar min-[1100px]:col-start-1">
            <ErrorBox error={a.error} />
            <div className="form-actions">
              <Button type="button" variant="ghost" onClick={() => (history.length > 1 ? history.back() : navigate(bug ? pageHref(bugOrgSlug, bugProjSlug, bug.id) : back))}>取消</Button>
              <Button type="submit" loading={a.busy} disabled={a.busy}>{bug ? "保存" : "提交 Bug"}</Button>
            </div>
          </div>
        </form>
      </div>
    </PageBox>
  );
}

// ---------------------------------------------------------------- 详情
