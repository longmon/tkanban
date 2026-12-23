// 0 工作区艺术展厅与项目概览：
// - /（无 ?project=）：第一级「工作区艺术展厅（WorkspaceHub）」，采用雕塑感大留白题头、非对称 Double-Bezel 项目策展矩阵、无表格线悬浮条目流（双空态合并为轻盈提示）。
// - /?project=slug：进入项目主页（头部与分段在 project.tsx，「概览」Tab 渲染这里的 Dashboard，项目固定为当前项目）。
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ArrowUpRight, Check, ChartColumn, ChevronDown, ChevronUp, Download, FolderKanban, Plus, RefreshCw, Users } from "lucide-react";
import { get, qs } from "../api";
import { cn } from "@/lib/utils";
import { Link, navigate, setQuery, useQuery } from "../router";
import { AuthCard, BUG_SEVERITY_LABEL, BUG_STATUS_LABEL, CopyKey, ErrorBox, fmtDue, fmtRel, Initial, NativeSelect, PAGE_TYPE_LABEL, ROLE_LABEL, toast, useLoad, useMyProjects, useNow, useSession } from "../ui";
import { ApiError, errMsg } from "../api";
import { invalidateNotifications, markAllRead, markRead, moreNotifications, notifGen, useNotifications } from "../lib/notifications";
import { Skeleton } from "@/components/ui/skeleton";
import { BOARD_TYPES, feedPath, invalidateFeeds, useDocViewMode, useFeed } from "../lib/feed-store";
import { invalidateSummary, useSummary } from "../lib/summary";
import { isTodo, reqChip } from "../lib/todo";
import { ProgressRow, Spark, type TableData } from "../components/dash-charts";
import { ActionableStrip, CompactDocList, DocListSkeleton, ViewModeToggle } from "../components/doc-list";
import { Card } from "../components/page-card";
import { ModuleMark } from "../shell";
import { moduleHref, orgManageHref, pageHref, STATS_PATH, useOrg, useScope, type ModuleKey } from "../nav";
import { isAdmin, NewProjectDialog } from "./org";
import { ProjectPage } from "./project";
import type { MyBug, MyProject, Notification, Page, Paged, Stats, StatsBucket, StatsRange } from "../types";

export const RANGES: [StatsRange, string][] = [["7d", "近 7 天"], ["30d", "近 30 天"], ["quarter", "本季度"], ["all", "全部"]];
export const BUCKETS: [StatsBucket, string][] = [["day", "按日"], ["week", "按周"], ["month", "按月"]];
/** 契约：缺省分桶 7d → day，30d / quarter → week，all → month；all 只允许 month */
export const DEFAULT_BUCKET: Record<StatsRange, StatsBucket> = { "7d": "day", "30d": "week", quarter: "week", all: "month" };
export const TZ = (() => {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "Asia/Shanghai";
  } catch {
    return "Asia/Shanghai";
  }
})();

export const pct = (v: number | null | undefined) => (v === null || v === undefined ? "—" : `${Math.round(v * 100)}%`);
export const signed = (n: number, suffix = "") => `${n > 0 ? "+" : n < 0 ? "−" : "±"}${Math.abs(n)}${suffix}`;

/** 路由 /：有 ?project= 时是项目主页，否则是工作区项目大厅 */
export function Workbench() {
  const { project, slug } = useScope();
  const org = useOrg();
  // 旧的 /?view=todo|mine（侧栏「等我处理 / 我发布的」）：待办在工作台，我发布的移到项目文档
  const view = useQuery("view");
  useEffect(() => {
    if (view === "mine") navigate(moduleHref("/board", project, "view=mine", org), true);
    else if (view === "todo") setQuery("view", null);
  }, [view]); // eslint-disable-line react-hooks/exhaustive-deps
  // 工作区管理员可能不在「我的项目」里：按当前工作区 + slug 交给项目页自己找
  if (slug) return <ProjectPage key={slug} orgSlug={project?.org.slug ?? org?.slug ?? ""} projectSlug={slug} />;
  return <WorkspaceHub />;
}

const GHOST_CAPSULE =
  "hit-44 inline-flex h-8 items-center rounded-full px-3 text-[12.5px] font-medium text-muted-foreground outline-none transition-colors hover:bg-card/85 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80";

function IslandButton({ label, onClick, className }: { label: string; onClick: () => void; className?: string }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        "group hit-44 inline-flex h-9 items-center gap-2 rounded-full bg-primary pl-4 pr-1.5 text-[13px] font-semibold text-primary-foreground shadow-primary outline-none transition-[transform,filter,box-shadow] hover:brightness-[1.03] active:scale-[0.98] focus-visible:ring-[3px] focus-visible:ring-ring/80",
        className,
      )}
    >
      <span>{label}</span>
      <span aria-hidden="true" className="grid size-6 place-items-center rounded-full bg-white/20 transition-transform duration-300 group-hover:scale-105">
        <Plus className="size-3.5" />
      </span>
    </button>
  );
}

type HubDocFilter = "all" | "collect" | "report" | "diagram" | "task" | "api" | "knowledge";
const HUB_DOC_FILTERS: { key: HubDocFilter; label: string; pageTypes: string }[] = [
  { key: "all", label: "全部", pageTypes: BOARD_TYPES },
  { key: "collect", label: "投票与表单", pageTypes: "vote,general" },
  { key: "report", label: "报告", pageTypes: "report" },
  { key: "diagram", label: "流程与架构", pageTypes: "flowchart,architecture" },
  { key: "task", label: "任务树", pageTypes: "task_tree,task" },
  { key: "api", label: "接口", pageTypes: "api_doc" },
  { key: "knowledge", label: "知识", pageTypes: "knowledge" },
];

/** 工作区首页（方案 A）：
 *  1) 紧凑顶栏（工作区名 + 轻量管理/新建按钮）
 *  2) 首屏置顶：待你拍板与处理行动带（全工作区 actionable=true + @提醒；右上角独立口径需求/BUG待办入口胶囊）
 *  3) 首屏核心：跨项目最新项目文档实时流（默认紧凑列表 8～10 篇，支持分类/项目筛选、视图切换与游标加载更多）
 *  4) 项目快速入口：紧凑横向项目卡网格 */
function WorkspaceHub() {
  const org = useOrg();
  const mine = useMyProjects();
  const now = useNow();
  const { projects } = useScope();
  const orgProjects = org ? projects.filter((p) => p.org.id === org.id) : [];
  const hasProjects = orgProjects.length > 0;
  const sum = useSummary(org?.id);
  const [docFilter, setDocFilter] = useState<HubDocFilter>("all");
  const [projectFilter, setProjectFilter] = useState<string>("all");
  const [viewMode, setViewMode] = useDocViewMode();
  const [creating, setCreating] = useState(false);

  useEffect(() => {
    setProjectFilter("all");
  }, [org?.id]);

  const effectiveProjectFilter =
    projectFilter !== "all" && orgProjects.some((p) => p.id === projectFilter) ? projectFilter : "all";

  const activeFilterMeta = HUB_DOC_FILTERS.find((f) => f.key === docFilter) ?? HUB_DOC_FILTERS[0];

  const feed = useFeed(
    org && hasProjects
      ? feedPath({
          orgId: org.id,
          projectId: effectiveProjectFilter !== "all" ? effectiveProjectFilter : undefined,
          pageType: activeFilterMeta.pageTypes,
          state: "active",
          sort: "updated_at",
          limit: 30,
        })
      : null,
  );

  const projNameMap = useMemo(() => new Map(orgProjects.map((p) => [p.id, p.name])), [orgProjects]);
  const projSlugMap = useMemo(() => new Map(orgProjects.map((p) => [p.id, p.slug])), [orgProjects]);

  const allowedTypes = useMemo(() => new Set(activeFilterMeta.pageTypes.split(",")), [activeFilterMeta.pageTypes]);
  const docItems = useMemo(() => {
    if (!org) return [];
    return feed.items
      .filter(
        (p) =>
          p.org_id === org.id &&
          !p.closed_at &&
          p.page_type !== "requirement" &&
          (effectiveProjectFilter === "all" || p.project_id === effectiveProjectFilter) &&
          (docFilter === "all" || allowedTypes.has(p.page_type)),
      )
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  }, [feed.items, org, effectiveProjectFilter, docFilter, allowedTypes]);

  const lazyIds = useMemo(
    () => new Set(docItems.filter((p) => p.category === "collect").slice(0, 6).map((p) => p.id)),
    [docItems],
  );

  if (!org) {
    return (
      <AuthCard
        title="还没有加入任何工作区"
        desc="工作区统一管理项目与总成员池；文档、需求、BUG 及细粒度权限均归属具体项目。"
      >
        <p className="text-sm">
          <Link className="link" to="/orgs">创建或管理工作区</Link>
        </p>
      </AuthCard>
    );
  }

  const admin = isAdmin(org);
  const projectOptions: [string, string][] = [
    ["all", "全部项目"],
    ...orgProjects.map((p): [string, string] => [p.id, p.name]),
  ];

  const handleRefresh = () => {
    invalidateFeeds();
    invalidateSummary();
    invalidateNotifications();
  };

  // 0 项目工作区：保留创建首个项目门控引导
  if (!mine.error && mine.data && !hasProjects) {
    return (
      <div className="grid gap-6 max-sm:gap-5">
        <header className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <div className="min-w-0">
            <p className="text-[12px] font-medium text-faint">工作区 · {ROLE_LABEL[org.my_role]}</p>
            <h1 className="mt-0.5 text-[28px] leading-tight font-semibold tracking-[-0.025em] text-foreground [overflow-wrap:anywhere] sm:text-[32px] max-sm:text-[24px]">
              {org.name}
            </h1>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <Link to={orgManageHref(org.slug, "members")} className={GHOST_CAPSULE}>成员与权限</Link>
            <Link to={orgManageHref(org.slug, "settings")} className={GHOST_CAPSULE}>管理工作区</Link>
            {admin && <IslandButton label="新建项目" onClick={() => setCreating(true)} />}
          </div>
        </header>
        <div className="bezel-shell p-1.5">
          <div className="bezel-core flex flex-col items-center gap-4 px-6 py-14 text-center">
            <span aria-hidden="true" className="grid size-12 place-items-center rounded-full bg-primary-soft text-primary">
              <FolderKanban className="size-6 stroke-[1.7]" />
            </span>
            <div className="grid max-w-md gap-2">
              <h2 className="text-[19px] font-semibold tracking-[-0.015em]">当前工作区还没有项目，请先创建项目</h2>
              <p className="text-[13.5px] leading-relaxed text-muted-foreground">
                创建项目后即可在项目空间下发布 8 类协作文档、管理需求与追踪 BUG。
              </p>
            </div>
            {admin ? (
              <IslandButton label="创建首个项目" onClick={() => setCreating(true)} className="mt-1" />
            ) : (
              <p className="text-[13px] text-muted-foreground">
                请联系工作区管理员创建项目，或将你授权加入已有项目。
              </p>
            )}
          </div>
        </div>
        {creating && admin && (
          <NewProjectDialog
            org={org}
            onClose={() => setCreating(false)}
            onCreated={(p) => {
              setCreating(false);
              navigate(moduleHref("/board", p, "", org));
            }}
          />
        )}
      </div>
    );
  }

  return (
    <div className="grid gap-5 max-sm:gap-4">
      {/* ① 紧凑页头 */}
      <header className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2.5">
        <div className="flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-1">
          <h1 className="text-[26px] leading-tight font-semibold tracking-[-0.025em] text-foreground [overflow-wrap:anywhere] sm:text-[28px] max-sm:text-[22px]">
            {org.name}
          </h1>
          <span className="text-[12.5px] font-medium text-faint">
            {ROLE_LABEL[org.my_role]}{hasProjects ? ` · ${orgProjects.length} 个项目` : ""}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Link to={orgManageHref(org.slug, "members")} className={GHOST_CAPSULE}>成员与权限</Link>
          <Link to={orgManageHref(org.slug, "settings")} className={GHOST_CAPSULE}>管理工作区</Link>
          {admin && <IslandButton label="新建项目" onClick={() => setCreating(true)} className="ml-0.5" />}
        </div>
      </header>

      <ErrorBox error={mine.error} />

      {/* ② 首屏最顶：待你拍板与处理行动带（含独立口径的需求/BUG待办入口胶囊） */}
      {hasProjects && (
        <ActionableStrip
          orgId={org.id}
          orgSlug={org.slug}
          summary={sum}
          showEmptyBar
          projects={orgProjects}
          projectNames={projNameMap}
          projectSlugs={projSlugMap}
        />
      )}

      {/* ③ 首屏核心：跨项目「最新项目文档」实时流 */}
      {mine.loading && !mine.data ? (
        <DocListSkeleton rows={6} />
      ) : hasProjects ? (
        <section aria-label="最新项目文档" className="grid gap-3">
          <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
            <div className="flex min-w-0 items-center gap-2">
              <h2 className="text-[15px] font-semibold tracking-[-0.01em] text-foreground">最新项目文档</h2>
              {feed.loaded && (
                <span className="text-[12px] text-faint tabular-nums">
                  {docItems.length}{feed.cursor ? "+" : ""}
                </span>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              {orgProjects.length > 1 && (
                <NativeSelect<string>
                  aria-label="筛选项目"
                  size="sm"
                  value={effectiveProjectFilter}
                  onChange={setProjectFilter}
                  options={projectOptions}
                  className="h-8 w-auto min-w-[120px] max-w-[180px] rounded-full bg-card/90 text-[12.5px]"
                />
              )}
              <button
                type="button"
                aria-label="刷新最新文档"
                title="刷新"
                onClick={handleRefresh}
                className="hit-44 grid size-8 shrink-0 place-items-center rounded-full border border-border/80 bg-card/85 text-muted-foreground outline-none transition-colors hover:bg-card hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
              >
                <RefreshCw className={cn("size-3.5", feed.loading && "animate-spin")} />
              </button>
              <ViewModeToggle value={viewMode} onChange={setViewMode} />
            </div>
          </div>

          {/* 快速分类过滤胶囊 */}
          <div className="-my-1 min-w-0 max-w-full overflow-x-auto py-1 [scrollbar-width:none]">
            <div role="group" aria-label="按文档类型筛选" className="flex w-max items-center gap-1">
              {HUB_DOC_FILTERS.map((f) => {
                const active = docFilter === f.key;
                return (
                  <button
                    key={f.key}
                    type="button"
                    aria-pressed={active}
                    onClick={() => setDocFilter(f.key)}
                    className={cn(
                      "hit-44 inline-flex h-7.5 shrink-0 items-center rounded-full px-3 text-[12.5px] whitespace-nowrap transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
                      active
                        ? "bg-card font-semibold text-foreground shadow-[0_1px_6px_rgb(20_23_43/0.08),0_0_0_1px_rgb(74_92_240/0.2)]"
                        : "font-medium text-muted-foreground hover:bg-card/65 hover:text-foreground",
                    )}
                  >
                    {f.label}
                  </button>
                );
              })}
            </div>
          </div>

          <ErrorBox error={feed.error} />

          {!feed.loaded ? (
            viewMode === "list" ? (
              <DocListSkeleton rows={8} />
            ) : (
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-3" role="status" aria-label="加载中">
                {Array.from({ length: 6 }, (_, i) => <Skeleton key={i} className="h-[200px] rounded-[22px]" />)}
              </div>
            )
          ) : docItems.length === 0 ? (
            <div className="studio-card flex flex-col items-center gap-2.5 px-6 py-10 text-center">
              <p className="text-[13.5px] text-muted-foreground">
                {docFilter !== "all" || effectiveProjectFilter !== "all"
                  ? "当前筛选条件下没有未归档的项目文档。"
                  : "还没有项目文档。Agent 通过 MCP 发布后会实时出现在这里。"}
              </p>
              {(docFilter !== "all" || effectiveProjectFilter !== "all") && (
                <button
                  type="button"
                  onClick={() => {
                    setDocFilter("all");
                    setProjectFilter("all");
                  }}
                  className="hit-44 rounded-full bg-primary-soft px-3.5 py-1.5 text-[12.5px] font-semibold text-primary outline-none transition-colors hover:bg-primary/15 focus-visible:ring-[3px] focus-visible:ring-ring/80"
                >
                  查看全部文档
                </button>
              )}
            </div>
          ) : viewMode === "list" ? (
            <CompactDocList
              items={docItems}
              orgSlug={org.slug}
              now={now}
              showProject
              projectNames={projNameMap}
              projectSlugs={projSlugMap}
            />
          ) : (
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-3">
              {docItems.map((p) => (
                <Card
                  key={p.id}
                  p={p}
                  todo={isTodo(p, now)}
                  project={p.project_name ?? projNameMap.get(p.project_id)}
                  now={now}
                  lazy={lazyIds.has(p.id)}
                  featured={false}
                />
              ))}
            </div>
          )}

          {feed.cursor && (
            <div className="flex justify-center pt-1">
              <button
                type="button"
                disabled={feed.loading}
                onClick={() => void feed.more()}
                className="hit-44 inline-flex h-8 items-center rounded-full border border-border/80 bg-card px-4 text-[12.5px] font-medium text-muted-foreground outline-none transition-colors hover:border-primary/35 hover:text-primary focus-visible:ring-[3px] focus-visible:ring-ring/80 disabled:opacity-50"
              >
                {feed.loading ? "加载中…" : "加载更多文档"}
              </button>
            </div>
          )}
        </section>
      ) : null}

      {/* ④ 项目快速入口：紧凑横向项目卡片网格 */}
      {hasProjects && (
        <section aria-label="项目快速入口" className="grid gap-3 pt-1">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-baseline gap-2">
              <h2 className="text-[13px] font-semibold tracking-[0.04em] text-faint">项目快速入口</h2>
              <span className="text-[12px] text-faint/70 tabular-nums">{orgProjects.length}</span>
            </div>
            <Link
              to={orgManageHref(org.slug, "projects")}
              className="rounded-full px-2.5 py-1 text-[12px] font-medium text-muted-foreground outline-none transition-colors hover:bg-card/85 hover:text-primary focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              管理全部项目
            </Link>
          </div>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
            {orgProjects.map((p, i) => {
              const c = sum?.by_project[p.id];
              const docsHref = moduleHref("/board", p, "", org);
              const storiesHref = moduleHref("/stories", p, "", org);
              const bugsHref = moduleHref("/bugs", p, "", org);
              const hasCritical = !!c && c.bugs_critical > 0;
              const dotColor = AVA[i % AVA.length];
              return (
                <article
                  key={p.id}
                  className="studio-card studio-float group relative flex min-w-0 flex-col justify-between gap-2.5 p-3.5 sm:p-4"
                >
                  <div className="flex min-w-0 items-center gap-2">
                    <i
                      aria-hidden="true"
                      className="size-2 shrink-0 rounded-full"
                      style={{ background: dotColor }}
                    />
                    <Link
                      to={docsHref}
                      title={p.name}
                      className="min-w-0 flex-1 truncate text-[14px] font-semibold text-foreground outline-none transition-colors hover:text-primary focus-visible:ring-[3px] focus-visible:ring-ring/80"
                    >
                      {p.name}
                    </Link>
                    {c && c.todo > 0 ? (
                      <span
                        title={`${c.todo} 项等你处理`}
                        className="shrink-0 rounded-full bg-coral-soft px-2 py-0.5 text-[11px] font-semibold text-coral-ink tabular-nums"
                      >
                        待办 {c.todo}
                      </span>
                    ) : (
                      <Link
                        to={docsHref}
                        aria-label={`进入 ${p.name}`}
                        className="shrink-0 text-faint transition-transform group-hover:translate-x-0.5 group-hover:-translate-y-0.5 group-hover:text-primary outline-none"
                      >
                        <ArrowUpRight className="size-3.5" />
                      </Link>
                    )}
                  </div>
                  <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] text-muted-foreground tabular-nums">
                    <Link
                      to={docsHref}
                      className="outline-none transition-colors hover:text-primary focus-visible:ring-[2px] focus-visible:ring-ring/80"
                    >
                      文档 <b className="font-semibold text-foreground">{c ? c.pages : "—"}</b>
                    </Link>
                    <span aria-hidden="true" className="text-border">·</span>
                    <Link
                      to={storiesHref}
                      className="outline-none transition-colors hover:text-primary focus-visible:ring-[2px] focus-visible:ring-ring/80"
                    >
                      需求 <b className="font-semibold text-foreground">{c ? c.stories_open : "—"}</b>
                    </Link>
                    <span aria-hidden="true" className="text-border">·</span>
                    <Link
                      to={bugsHref}
                      className={cn(
                        "inline-flex items-center gap-1 outline-none transition-colors hover:text-primary focus-visible:ring-[2px] focus-visible:ring-ring/80",
                        hasCritical && "text-coral-ink",
                      )}
                    >
                      <span>BUG</span>
                      <b className={cn("font-semibold", hasCritical ? "text-coral-ink" : "text-foreground")}>
                        {c ? c.bugs_open : "—"}
                      </b>
                      {hasCritical && (
                        <span
                          aria-label={`致命 Bug ${c.bugs_critical} 个`}
                          title={`致命 Bug ${c.bugs_critical} 个`}
                          className="size-1.5 shrink-0 rounded-full bg-coral"
                        />
                      )}
                    </Link>
                  </div>
                </article>
              );
            })}
          </div>
        </section>
      )}

      {creating && admin && (
        <NewProjectDialog
          org={org}
          onClose={() => setCreating(false)}
          onCreated={(p) => {
            setCreating(false);
            navigate(moduleHref("/board", p, "", org));
          }}
        />
      )}
    </div>
  );
}

/** 工作台；projectId 给定时（项目主页「概览」）只看这个项目，不显示大标题和「我的项目」 */
export function Dashboard({ projectId }: { projectId?: string }) {
  const org = useOrg();
  const { project, projects } = useScope();
  const pid = projectId ?? project?.id;
  const stats = useLoad(
    () => (org ? get<Stats>(`/me/stats${qs({ range: "30d", org_id: org.id, project_id: pid, tz: TZ })}`) : Promise.resolve(null)),
    [org?.id, pid],
  );
  // 同一份列表：全部类型（待办、项目动态）与看板类型（最新看板），都按当前组织 / 项目收窄
  const feed = useFeed(org ? feedPath({ orgId: org.id, projectId: pid }) : null);
  const board = useFeed(org ? feedPath({ orgId: org.id, projectId: pid, board: true, state: "active", sort: "updated_at" }) : null);
  const orgProjects = projects.filter((p) => p.org.id === org?.id);
  const projName = (id: string) => (pid ? undefined : orgProjects.find((p) => p.id === id)?.name);
  const href = (path: string, extra = "") => moduleHref(path, project, extra, org);

  return (
    <div className="grid gap-6 max-sm:gap-4">
      {!projectId && (
        <header className="pt-1">
          <h1 className="text-[34px] leading-[1.12] font-semibold tracking-[-0.03em] max-sm:text-[26px]">工作台</h1>
        </header>
      )}
      <KpiStrip s={stats.data} error={stats.error} href={href} scope={project?.name} />
      {/* 宽屏：主栏「等我处理」+ 侧栏，≥1800 侧栏两块并排。断点都写成 min-[…]：任意值断点排在 xl / 2xl 之前，混用会被具名断点盖掉 */}
      {/* 两栏外层在 1280 以下是 display: contents，子块直接进外层单列网格，用 order 排出 等我处理 → @我的 → 信息流 → 其余 */}
      <div className={cn("grid items-start gap-5 max-sm:gap-3 min-[1280px]:grid-cols-[minmax(0,1fr)_400px] min-[1536px]:grid-cols-[minmax(0,1fr)_440px]",
        !projectId && "min-[1800px]:grid-cols-[minmax(0,1fr)_minmax(0,760px)]")}>
        <div className="grid min-w-0 items-start gap-5 max-[1279px]:contents">
          <Todo projectId={pid} feed={feed} projName={projName} />
          {!projectId && <div className="min-w-0 max-[1279px]:order-3"><FeedPanel /></div>}
        </div>
        <div className="grid min-w-0 items-start gap-5 max-sm:gap-3 max-[1279px]:contents">
          {!projectId && <div className="min-w-0 max-[1279px]:order-2"><MentionsPanel /></div>}
          <div className={cn("grid items-start gap-5 max-sm:gap-3 max-[1279px]:order-4", !projectId && "min-[1024px]:max-[1279px]:grid-cols-2 min-[1800px]:grid-cols-2")}>
            <LatestBoard items={board.loaded ? board.items.filter((p) => p.org_id === org?.id) : null} error={board.error} projName={projName} more={href("/board")} />
            {!projectId && <MyProjects projects={orgProjects} pages={feed.loaded && board.loaded ? [...feed.items, ...board.items] : null} />}
          </div>
        </div>
      </div>
    </div>
  );
}

/** 展厅下方白瓷面板：无硬表格分割线，标题行 + 右侧入口 + 悬浮条目流 */
function Panel({ id, title, count, action, children }: { id?: string; title: string; count?: ReactNode; action?: ReactNode; children: ReactNode }) {
  return (
    <section id={id} aria-label={title} className="studio-card min-w-0 scroll-mt-20 p-5 sm:p-6">
      <div className="flex items-center gap-2.5 pb-3">
        <h2 className="text-[15px] font-semibold tracking-[-0.01em]">{title}</h2>
        {count}
        {action && <span className="ml-auto">{action}</span>}
      </div>
      {children}
    </section>
  );
}
const PanelLink = ({ to, children }: { to: string; children: ReactNode }) => (
  <Link to={to} className="rounded-full px-2.5 py-1 text-[12.5px] font-semibold text-primary outline-none transition-colors hover:bg-primary-soft focus-visible:ring-[3px] focus-visible:ring-ring/80">{children}</Link>
);
const PanelEmpty = ({ children }: { children: ReactNode }) => <p className="py-2 text-[13px] text-muted-foreground">{children}</p>;
const rowCls = "rounded-[14px] px-3 py-2.5 outline-none transition-colors hover:bg-background/85 dark:hover:bg-white/[0.04] focus-visible:ring-[3px] focus-visible:ring-inset focus-visible:ring-ring/80";

/** 「导出」：把各表格视图拼成一个 CSV（带 BOM，Excel 直接打开不乱码） */
export function ExportButton({ tables, name, className }: { tables: Record<string, TableData> | null; name: string; className?: string }) {
  const run = () => {
    if (!tables) return;
    const cell = (c: string | number) => (/[",\n]/.test(String(c)) ? `"${String(c).replace(/"/g, '""')}"` : String(c));
    const csv = Object.entries(tables).map(([n, t]) => [n, t.head.map(cell).join(","), ...t.rows.map((r) => r.map(cell).join(","))].join("\n")).join("\n\n");
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob(["﻿" + csv], { type: "text/csv;charset=utf-8" }));
    a.download = `${name}.csv`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  };
  return (
    <button type="button" onClick={run} disabled={!tables}
      className={cn("ml-auto inline-flex items-center gap-1.5 rounded-full px-3 py-1.5 font-semibold outline-none hover:bg-accent focus-visible:ring-[3px] focus-visible:ring-ring/80 disabled:opacity-50", className)}>
      <Download className="size-[18px]" />导出
    </button>
  );
}

/** 头像、项目色块底色：亮色主题下类型色的文字档，固定不随暗色变浅，白字在其上 ≥ 4.5:1 */
export const AVA = ["#4352d6", "#0c7f6b", "#6c45cf", "#a85c0a", "#1672a6", "#c8402e"];

export function FilterSelect<V extends string>({ label, value, options, onChange }: { label: string; value: V; options: [V, string][]; onChange: (v: V) => void }) {
  return (
    <label className="studio-card relative flex h-[54px] min-w-0 items-center rounded-[16px] px-[18px] text-[16px] focus-within:ring-[3px] focus-within:ring-ring/40 max-md:h-[46px] max-md:text-[15px]">
      <span aria-hidden="true" className="shrink-0 text-muted-foreground">{label}：</span>
      <span aria-hidden="true" className="min-w-0 flex-1 truncate pr-7 pl-1.5 font-semibold">{options.find(([v]) => v === value)?.[1]}</span>
      {/* 真正的下拉框透明铺满整张卡：点卡片任意处都能打开，读屏与键盘仍走原生 select */}
      <select aria-label={label} value={value} onChange={(e) => onChange(e.target.value as V)}
        className="absolute inset-0 size-full cursor-pointer appearance-none opacity-0">
        {options.map(([v, l]) => <option key={v} value={v}>{l}</option>)}
      </select>
      <ChevronDown className="pointer-events-none absolute right-4 size-4" />
    </label>
  );
}

// ---------------------------------------------------------------- KPI

export function Kpi({ label, value, sub, spark, onClick, title }: { label: string; value: ReactNode; sub?: ReactNode; spark?: (number | null)[]; onClick?: () => void; title?: string }) {
  const body = (
    <>
      <span className="text-[14px] text-muted-foreground">{label}</span>
      <span className="mt-2 text-[30px] leading-tight font-semibold tracking-[-0.02em] tabular-nums max-sm:mt-0.5 max-sm:text-[24px]">{value}</span>
      {sub && <span className={cn("text-[12px] text-faint", !spark && "mt-auto")}>{sub}</span>}
      {spark && <Spark values={spark} className="mt-auto" />}
    </>
  );
  const cls = "studio-card flex min-h-[168px] min-w-0 flex-col gap-1.5 p-[18px] text-left max-sm:min-h-[120px] max-sm:p-3.5";
  return onClick
    ? <button type="button" title={title} onClick={onClick} className={cn(cls, "studio-float outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80")}>{body}</button>
    : <section aria-label={label} className={cls}>{body}</section>;
}

export const Delta = ({ n, good, children }: { n: number; good: boolean; children: ReactNode }) =>
  n === 0 ? <>{children}</> : <span className={cn("font-semibold", good ? "text-[var(--dash-up)]" : "text-[var(--dash-down)]")}>{children}</span>;

/** 指标小卡：整张卡是链接，跳到筛好的列表；to 以 # 开头时是页内锚点 */
function KpiLink({ label, value, sub, to }: { label: string; value: ReactNode; sub?: ReactNode; to: string }) {
  const cls = "studio-card studio-float flex min-w-0 flex-col gap-0.5 rounded-[18px] px-4 py-3.5 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80 max-sm:px-3 max-sm:py-2.5";
  const body = (
    <>
      <span className="truncate text-[12.5px] text-muted-foreground">{label}</span>
      <span className="text-[22px] leading-tight font-semibold tracking-[-0.02em] tabular-nums max-sm:text-[19px]">{value}</span>
      {sub && <span className="truncate text-[12px] text-faint">{sub}</span>}
    </>
  );
  return to.startsWith("#") ? <a href={to} data-kpi={label} className={cls}>{body}</a> : <Link to={to} data-kpi={label} className={cls}>{body}</Link>;
}

function KpiStrip({ s, error, href, scope }: { s: Stats | null | undefined; error: unknown; href: (path: string, extra?: string) => string; scope?: string }) {
  const k = s?.kpi;
  const leadDelta = k && k.story_lead_days !== null && k.story_lead_days_prev !== null ? Math.round((k.story_lead_days - k.story_lead_days_prev) * 10) / 10 : null;
  const rateDelta = (a: number | null, b: number | null) => (a !== null && b !== null ? Math.round((a - b) * 100) : null);
  const pagesDelta = k?.pages_prev ? Math.round(((k.pages - k.pages_prev) / k.pages_prev) * 100) : null;
  const sd = k ? rateDelta(k.story_done_rate, k.story_done_rate_prev) : null, bd = k ? rateDelta(k.bug_close_rate, k.bug_close_rate_prev) : null;
  const bugsOpen = href("/bugs", "tab=open");
  // 关闭率看已关闭的：项目内列表支持 ?status=closed；跨项目 /bugs 的状态筛选不进地址栏，只能落到默认列表
  const bugsClosed = href("/bugs", scope ? "status=closed" : "");
  return (
    <section aria-label="近 30 天指标" className="grid gap-2.5">
      <div className="flex items-center gap-2 text-[12.5px] text-faint">
        <span>近 30 天{scope && ` · ${scope}`}，与上一个 30 天比较</span>
        <Link to={href(STATS_PATH)} className="ml-auto inline-flex items-center gap-1 rounded-full px-2.5 py-1 text-[12.5px] font-semibold text-primary outline-none hover:bg-primary-soft focus-visible:ring-[3px] focus-visible:ring-ring/80">
          <ChartColumn className="size-4" />查看统计
        </Link>
      </div>
      {error ? <ErrorBox error={error} /> : (
        <div className="grid grid-cols-6 gap-3.5 max-xl:grid-cols-3 max-sm:grid-cols-2 max-sm:gap-2.5">
          {!k ? Array.from({ length: 6 }, (_, i) => <Skeleton key={i} className="h-[88px] rounded-[18px]" />) : <>
            <KpiLink label="等我处理" to="#todo" value={<>{k.todo.open}<small className="text-[14px] font-medium text-faint">/{k.todo.assigned}</small></>} sub={`已处理 ${k.todo.handled} 件`} />
            <KpiLink label="发布页面" to={href("/board")} value={k.pages}
              sub={pagesDelta === null ? "上一期没有页面" : <>较上一期 <Delta n={pagesDelta} good={pagesDelta > 0}>{signed(pagesDelta, "%")}</Delta></>} />
            <KpiLink label="需求平均交付" to={href("/stories", "tab=finished")} value={k.story_lead_days === null ? "—" : `${k.story_lead_days} 天`}
              sub={leadDelta === null ? `完成 ${k.story_done} 个` : <>较上一期 <Delta n={leadDelta} good={leadDelta < 0}>{leadDelta < 0 ? `快 ${-leadDelta} 天` : leadDelta > 0 ? `慢 ${leadDelta} 天` : "持平"}</Delta></>} />
            <KpiLink label="需求完成率" to={href("/stories")} value={pct(k.story_done_rate)}
              sub={sd === null ? `完成 ${k.story_done}，未关闭 ${k.story_open}` : <>较上一期 <Delta n={sd} good={sd > 0}>{signed(sd, " 个百分点")}</Delta></>} />
            <KpiLink label="Bug 关闭率" to={bugsClosed} value={pct(k.bug_close_rate)}
              sub={bd === null ? `关闭 ${k.bug_closed}，未解决 ${k.bug_open}` : <>较上一期 <Delta n={bd} good={bd > 0}>{signed(bd, " 个百分点")}</Delta></>} />
            <KpiLink label="未解决 Bug" to={bugsOpen} value={k.bugs_open_end}
              sub={<>期初 {k.bugs_open_start}{k.bugs_open_change !== null && <>，<Delta n={k.bugs_open_change} good={k.bugs_open_change < 0}>{signed(Math.round(k.bugs_open_change * 100), "%")}</Delta></>}</>} />
          </>}
        </div>
      )}
    </section>
  );
}

// ---------------------------------------------------------------- 进度榜与排行

export function Backlog({ s, color }: { s: Stats | null | undefined; color: (id: string) => string }) {
  if (!s) return <ListSkel />;
  const total = s.by_project.reduce((n, p) => n + p.stories_open + p.bugs_open, 0);
  const top = [...s.by_project].filter((p) => p.stories_open + p.bugs_open > 0).sort((a, b) => b.stories_open + b.bugs_open - (a.stories_open + a.bugs_open)).slice(0, 3);
  if (!top.length) return <Empty>没有积压，未关闭的需求和 Bug 都清空了</Empty>;
  const max = (top[0].stories_open + top[0].bugs_open) / total;
  return <div>{top.map((p) => {
    const share = (p.stories_open + p.bugs_open) / total;
    return <ProgressRow key={p.id} tone="bad" mark={p.name.slice(0, 1)} color={color(p.id)} name={p.name} sub={`需求 ${p.stories_open}，Bug ${p.bugs_open}`} value={pct(share)} unit="积压" width={(share / max) * 88} />;
  })}</div>;
}

export function Ranks({ rows, empty }: { rows: ReactNode[] | undefined; empty: string }) {
  if (!rows) return <ListSkel />;
  return rows.length ? <div className="mt-1">{rows}</div> : <Empty>{empty}</Empty>;
}
export const ListSkel = () => <div className="mt-3 grid gap-3">{[0, 1, 2].map((i) => <Skeleton key={i} className="h-11 rounded-[10px]" />)}</div>;
export const Empty = ({ children }: { children: ReactNode }) => <p className="mt-3 rounded-[12px] border border-dashed py-8 text-center text-[13px] text-muted-foreground">{children}</p>;

/** 桶起点 YYYY-MM-DD → 轴标签 / 提示文字 */
export function bucketLabel(d: string, b: StatsBucket) {
  const [, m, day] = d.split("-").map(Number);
  return b === "month" ? `${m} 月` : `${m}-${String(day).padStart(2, "0")}`;
}
export function bucketTip(d: string, b: StatsBucket) {
  const [y, m, day] = d.split("-").map(Number);
  return b === "month" ? `${y} 年 ${m} 月` : b === "week" ? `${m} 月 ${day} 日起的一周` : `${y}-${String(m).padStart(2, "0")}-${String(day).padStart(2, "0")}`;
}

// ---------------------------------------------------------------- 等我处理（主栏）、最新看板、我的项目（侧栏）

type Feed = ReturnType<typeof useFeed>;
type TodoItem = { key: string; k: ModuleKey; to: string; code?: string; title: string; meta: string; due: string; hot: boolean; act: string; rank: number; end: number; by?: string };

/** 待办明细：指派给我的未解决 Bug + 最近页面里等我处理的（投票 / 表单、任务树里待我做或评审的、待认领 / 待确认完成的事项）。
 *  排序：致命 Bug 与已过期 → 2 天内截止 → 其余页面 → 非致命 Bug；同档按截止时间 */
function useTodoItems(projectId: string | undefined, feed: Feed, projName: (id: string) => string | undefined, now: number): { items: TodoItem[] | null; error: unknown } {
  const org = useOrg();
  const { projects } = useScope();
  const bugs = useLoad(() => (org ? get<Paged<MyBug>>(`/me/bugs${qs({ scope: "assigned", org_id: org.id, project_id: projectId, limit: 10 })}`) : Promise.resolve(null)), [org?.id, projectId]);
  // 最近页面或 /me/bugs 失败：交给调用方显示错误，不再一直骨架屏
  const error = feed.error ?? bugs.error;
  if (!org || error || !feed.loaded || !bugs.data) return { items: null, error };
  const where = (name: string | undefined, s: string) => (name ? `${name} · ${s}` : s);
  const out: TodoItem[] = bugs.data.items.filter((b) => (!projectId || b.project_id === projectId) && (b.status === "open" || b.status === "in_progress")).map((b) => ({
    key: b.id, k: 3 as ModuleKey, to: pageHref(b.org_slug ?? b.project?.org_slug ?? org.slug, b.project_slug ?? b.project?.slug, b.id), code: b.key, title: b.title, meta: where(projectId ? undefined : b.project.name, BUG_STATUS_LABEL[b.status]),
    due: BUG_SEVERITY_LABEL[b.severity], hot: b.severity === "critical", act: "处理", rank: b.severity === "critical" ? 0 : 3, end: Infinity,
  }));
  for (const p of feed.items.filter((p) => p.org_id === org.id && isTodo(p, now))) {
    const at = p.closes_at ?? p.story?.due_at ?? null;
    const end = at ? new Date(at).getTime() : Infinity;
    const late = end < now, soon = end - now < 2 * 864e5;
    const projSlug = p.project_slug ?? projects.find((x) => x.id === p.project_id)?.slug;
    out.push({
      key: p.id, k: p.story ? 2 : 1, to: pageHref(p.org_slug ?? org.slug, projSlug, p.id), code: p.story?.code, title: p.title,
      meta: where(projName(p.project_id), p.story ? reqChip(p) : p.task_stats ? "任务树" : p.page_type === "vote" ? "投票" : "表单"),
      due: at ? `${fmtDue(at, new Date(now))} ${late ? "已过期" : "截止"}` : "不限截止", hot: soon,
      act: p.story ? (!p.story.claimed ? "认领" : p.story.at_last_stage ? "确认完成" : "处理") : p.task_stats ? "处理" : p.page_type === "vote" ? "投票" : "填写",
      rank: late ? 0 : soon ? 1 : 2, end,
    });
  }
  return { items: out.sort((a, b) => a.rank - b.rank || a.end - b.end), error: undefined };
}

const TODO_SHOWN = 8;

function TodoView({
  items,
  error,
  total,
  byPage,
}: {
  items: TodoItem[] | null;
  error: unknown;
  total: number | undefined;
  byPage: Map<string, string>;
}) {
  const [all, setAll] = useState(false);
  const n = total ?? items?.length;
  const shown = all ? items : items?.slice(0, TODO_SHOWN);
  const rest = (items?.length ?? 0) - TODO_SHOWN;
  return (
    <Panel
      id="todo"
      title="等我处理"
      count={n !== undefined && <b className={cn("text-[15px] font-semibold tabular-nums", n ? "text-primary" : "text-faint")}>{n}</b>}
      action={rest > 0 && (
        <button
          type="button"
          aria-expanded={all}
          aria-controls="todo-list"
          onClick={() => setAll((v) => !v)}
          className="inline-flex items-center gap-1 rounded-full px-2.5 py-1 text-[12.5px] font-semibold text-primary outline-none transition-colors hover:bg-primary-soft focus-visible:ring-[3px] focus-visible:ring-ring/80"
        >
          {all ? "收起" : `全部待办（还有 ${rest} 件）`}{all ? <ChevronUp className="size-4" /> : <ChevronDown className="size-4" />}
        </button>
      )}
    >
      {error ? <ErrorBox error={error} />
        : !items ? <div className="grid gap-2">{[0, 1, 2, 3].map((i) => <Skeleton key={i} className="h-12 rounded-[14px]" />)}</div>
        : !items.length ? <PanelEmpty>{n ? `${n} 件待办不在最近的页面里，去项目文档、需求管理、BUG 与反馈里处理。` : "暂时没有要你处理的事。"}</PanelEmpty>
        : (
          <ul id="todo-list" className="-mx-2 grid gap-0.5">
            {shown!.map((x) => (
              <li key={x.key} className="grid grid-cols-[22px_minmax(0,1fr)_auto_auto] items-center gap-3 rounded-[14px] px-3 py-2.5 transition-colors hover:bg-background/85 dark:hover:bg-white/[0.04] max-sm:grid-cols-[22px_minmax(0,1fr)_auto] max-sm:gap-2.5">
                <ModuleMark k={x.k} />
                <span className="min-w-0">
                  <b className="block truncate text-[14px] font-medium">
                    {x.code && <><CopyKey k={x.code} className="font-normal text-muted-foreground" />{" "}</>}
                    <Link to={x.to} className="rounded-[4px] outline-none hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/80">{x.title}</Link>
                  </b>
                  <small className="block truncate text-[12px] text-faint">
                    {byPage.has(x.key) && <span className="mr-1.5 rounded-full bg-primary-soft px-1.5 py-px font-semibold text-primary">{byPage.get(x.key)} @ 你</span>}
                    {x.meta}
                  </small>
                </span>
                <span className={cn("text-[12px] whitespace-nowrap max-sm:hidden", x.hot || x.rank === 0 ? "font-semibold text-coral-ink" : "text-muted-foreground")}>{x.due}</span>
                <Link
                  to={x.to}
                  className={cn(
                    "inline-flex h-7 items-center rounded-full px-3 text-[12px] font-semibold whitespace-nowrap outline-none transition-[transform,background-color,color] active:scale-[0.98] focus-visible:ring-[3px] focus-visible:ring-ring/80",
                    x.hot ? "bg-primary text-primary-foreground shadow-primary" : "bg-secondary/85 text-foreground hover:bg-primary-soft hover:text-primary",
                  )}
                >
                  {x.act}
                </Link>
              </li>
            ))}
            {n !== undefined && n > items.length && <li className="px-3 py-2 text-[12.5px] text-faint">另有 {n - items.length} 件不在最近的页面里，去项目文档、需求管理、BUG 与反馈里继续处理</li>}
          </ul>
        )}
    </Panel>
  );
}

function useMentionMap(orgId: string | undefined) {
  const mentions = useNotifications(useSession().me?.user.id, orgId, true).data?.items;
  const byPage = new Map<string, string>();
  for (const m of mentions ?? []) if (!m.read && m.kind === "mention" && !byPage.has(m.page.id)) byPage.set(m.page.id, m.actors[0]?.display_name ?? "有人");
  return byPage;
}

function Todo({ projectId, feed, projName }: { projectId: string | undefined; feed: Feed; projName: (id: string) => string | undefined }) {
  const org = useOrg();
  const now = useNow();
  const { items, error } = useTodoItems(projectId, feed, projName, now);
  const byPage = useMentionMap(org?.id);
  const total = useSummary(org?.id, projectId)?.todo.total;
  return <TodoView items={items} error={error} total={total} byPage={byPage} />;
}

/** 最近发布或更新的项目文档页面（不含需求、不含已关闭） */
function LatestBoard({ items, error, projName, more }: { items: Page[] | null; error: unknown; projName: (id: string) => string | undefined; more: string }) {
  const org = useOrg();
  const { projects } = useScope();
  const now = new Date();
  const list = items?.filter((p) => !p.closed_at).sort((a, b) => b.updated_at.localeCompare(a.updated_at)).slice(0, 10);
  return (
    <Panel title="最新项目文档" action={<PanelLink to={more}>查看全部文档</PanelLink>}>
      {/* 请求失败时显示错误，不要显示成「还没有页面」 */}
      {error ? <ErrorBox error={error} />
        : !list ? <div className="grid gap-2">{[0, 1, 2].map((i) => <Skeleton key={i} className="h-10 rounded-[14px]" />)}</div>
        : !list.length ? <PanelEmpty>还没有页面。agent 通过 MCP 发布后会出现在这里。</PanelEmpty>
        : (
          <ul className="-mx-2 grid gap-0.5">
            {list.map((p) => {
              const projSlug = p.project_slug ?? projects.find((x) => x.id === p.project_id)?.slug;
              return (
              <li key={p.id}>
                <Link to={pageHref(p.org_slug ?? org?.slug, projSlug, p.id)} className={cn("grid grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-3", rowCls)}>
                  <span className="truncate text-[14px] font-medium">{p.title}</span>
                  <span className="text-[12px] whitespace-nowrap text-faint tabular-nums">{fmtRel(p.updated_at, now)}</span>
                  <small className="col-span-2 truncate text-[12px] text-faint">{[PAGE_TYPE_LABEL[p.page_type] ?? p.page_type, p.project_name ?? projName(p.project_id), p.version > 1 && `第 ${p.version} 版`].filter(Boolean).join(" · ")}</small>
                </Link>
              </li>
              );
            })}
          </ul>
        )}
    </Panel>
  );
}

/** 当前组织里我参与的项目：未完成事项、未解决 Bug、最近动态（取自最近页面的更新时间） */
function MyProjects({ projects, pages }: { projects: MyProject[]; pages: Page[] | null }) {
  const org = useOrg();
  const sum = useSummary(org?.id);
  const now = new Date();
  const last = new Map<string, string>();
  for (const p of pages ?? []) if ((last.get(p.project_id) ?? "") < p.updated_at) last.set(p.project_id, p.updated_at);
  const list = [...projects].sort((a, b) => (last.get(b.id) ?? "").localeCompare(last.get(a.id) ?? "") || a.name.localeCompare(b.name));
  return (
    <Panel title="我的项目" count={<span className="text-[13px] text-faint tabular-nums">{projects.length}</span>}>
      {!list.length ? <PanelEmpty>还没有加入当前工作区的项目。</PanelEmpty> : (
        <ul className="-mx-2 grid gap-0.5">
          {list.map((p) => {
            const c = sum?.by_project[p.id];
            const at = last.get(p.id);
            return (
              <li key={p.id}>
                <Link to={moduleHref("/", p, "", org)} className={cn("grid grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-3", rowCls)}>
                  <span className="truncate text-[14px] font-medium">{p.name}</span>
                  <span className="text-[12px] whitespace-nowrap text-faint tabular-nums">{at ? fmtRel(at, now) : pages ? "近期无动态" : ""}</span>
                  <small className="col-span-2 truncate text-[12px] text-faint tabular-nums">
                    {c ? <>未完成事项 {c.stories_open} · 未解决 Bug <span className={cn(c.bugs_critical > 0 && "font-semibold text-coral-ink")}>{c.bugs_open}</span>{c.todo > 0 && <> · <span className="font-semibold text-primary">等我 {c.todo}</span></>}</> : "…"}
                  </small>
                </Link>
              </li>
            );
          })}
        </ul>
      )}
    </Panel>
  );
}

// ---------------------------------------------------------------- 信息流（主栏）与 @我的（侧栏）

/** 页面要对方做什么：收集类且仍接受提交 → 投票 / 填写，否则查看 */
const askOf = (p: Notification["page"]) => (p.category === "collect" && p.accept_responses ? (p.page_type === "vote" ? "投票" : "填写") : "查看");

/** 一条提醒的主句、补充、按钮。访客（匿名 / 临时链接）只给数量，不给昵称 */
function describeNotif(n: Notification, fallbackOrgSlug?: string, fallbackProjSlug?: string) {
  const t = <b className="font-semibold">《{n.page.title}》</b>;
  const orgSlug = n.page.org_slug ?? fallbackOrgSlug;
  const projSlug = n.page.project?.slug ?? fallbackProjSlug;
  if (n.kind === "responses") {
    const named = n.count - n.guest_count;
    const names = n.actors.map((a) => a.display_name);
    const who = named > 0 ? (names.length ? `${names.join("、")}${named > names.length ? `等 ${named} 人` : ""}` : `${named} 位成员`) : `${n.guest_count} 位访客`;
    return {
      line: <>{who}{n.page.page_type === "vote" ? "投了" : "填了"}{t}</>,
      extra: named > 0 && n.guest_count > 0 ? `另有 ${n.guest_count} 位访客（匿名或临时链接）` : undefined,
      act: "看结果", to: pageHref(orgSlug, projSlug, n.page.id, "panel=results"),
    };
  }
  const who = n.actors.map((a) => a.display_name).join("、") || "有人";
  return { line: <>{who} @ 你：请{askOf(n.page)}{t}</>, extra: undefined, act: n.page.my_submitted ? "查看" : askOf(n.page), to: pageHref(orgSlug, projSlug, n.page.id) };
}

/** 第一页刷新后最多重验几页附页（再多的折叠掉，用户需要时再「加载更多」），限制轮询开销 */
const REVALIDATE_PAGES = 2;

/** 第一页来自轮询缓存（store 已按会话隔离），「加载更多」的附页接在后面；标为已读时就地更新。
 *  附页绑定「会话代际 + user + 组织 + 筛选」（scope），换了立即作废；第一页每次变化：先隐藏旧附页，
 *  再从新第一页的游标起重拉至多 REVALIDATE_PAGES 页，期间不能手动加载。
 *  每次第一页变化、scope 变化、发起加载都递增 token，过期请求（含已读、busy、错误回调）一律丢弃；附页请求 401 / 403 清掉附页 */
function useNotifList(mentions: boolean) {
  const org = useOrg();
  const uid = useSession().me?.user.id;
  const { data, seq, stale, error } = useNotifications(uid, org?.id, mentions);
  const scope = `${notifGen()}|${uid}|${org?.id}|${mentions}`;
  /** base：附页依附的首页序号；渲染时与当前首页序号不一致就不渲染附页（不等 effect 去清） */
  type Extra = { scope: string; base: number | undefined; pages: number; items: Notification[]; next: string | null; pending: boolean };
  const [extra, setExtra] = useState<Extra | null>(null);
  const [busy, setBusy] = useState(false);
  const [readIds, setReadIds] = useState<Set<string> | "all">(new Set());
  const tok = useRef(0);
  // 首屏最近一次刷新失败（stale）时也隐藏附页
  const cur = extra?.scope === scope && extra.base === seq && !stale ? extra : null;
  const drop = (e: unknown) => e instanceof ApiError && (e.status === 401 || e.status === 403 || e.code === "stale" || e.code === "incompatible");
  // scope 变化：作废一切在途请求
  useEffect(() => void ++tok.current, [scope]);
  // 第一页变化：本地已读以服务端为准；隐藏旧附页并重验
  useEffect(() => {
    const t = ++tok.current;
    setReadIds(new Set());
    setBusy(false);
    const pages = Math.min(extra?.scope === scope ? extra.pages : 0, REVALIDATE_PAGES);
    if (!data || !org || !pages || !data.next_cursor) return setExtra(null);
    setExtra({ scope, base: seq, pages, items: [], next: null, pending: true });
    (async () => {
      const items: Notification[] = [];
      let next: string | null = data.next_cursor;
      for (let i = 0; i < pages && next; i++) {
        const r = await moreNotifications(org.id, next, mentions);
        if (t !== tok.current) return;
        items.push(...r.items);
        next = r.next_cursor;
      }
      if (t === tok.current) setExtra({ scope, base: seq, pages, items, next, pending: false });
    })().catch(() => t === tok.current && setExtra(null));
  }, [seq]); // eslint-disable-line react-hooks/exhaustive-deps
  const seen = new Set<string>();
  const items = data ? [...data.items, ...(cur?.items ?? [])].filter((n) => !seen.has(n.id) && !!seen.add(n.id))
    .map((n) => (readIds === "all" || readIds.has(n.id) ? { ...n, read: true } : n)) : null;
  const next = cur ? (cur.pending ? null : cur.next) : data?.next_cursor ?? null;
  const loadMore = () => {
    if (!org || !next || busy) return;
    const t = ++tok.current;
    setBusy(true);
    moreNotifications(org.id, next, mentions)
      .then((r) => t === tok.current && setExtra({ scope, base: seq, pages: (cur?.pages ?? 0) + 1, items: [...(cur?.items ?? []), ...r.items], next: r.next_cursor, pending: false }),
        (e) => t === tok.current && (drop(e) ? setExtra(null) : toast.err(errMsg(e))))
      .finally(() => t === tok.current && setBusy(false));
  };
  const read = (id: string) => {
    const t = tok.current;
    markRead(id).then(() => t === tok.current && setReadIds((s) => (s === "all" ? s : new Set(s).add(id))), (e) => t === tok.current && toast.err(errMsg(e)));
  };
  const readAll = () => {
    const t = tok.current;
    if (org) markAllRead(org.id, mentions).then(() => t === tok.current && setReadIds("all"), (e) => t === tok.current && toast.err(errMsg(e)));
  };
  return { items, error, next, busy: busy || !!cur?.pending, loadMore, read, readAll, unread: data?.unread_mentions ?? 0 };
}

function NotifRow({ n, now, onRead }: { n: Notification; now: Date; onRead?: (id: string) => void }) {
  const org = useOrg();
  const { projects } = useScope();
  const fallbackProjSlug = projects.find((p) => p.id === n.page.project?.id)?.slug;
  const d = describeNotif(n, org?.slug, fallbackProjSlug);
  const actor = n.actors[0]?.display_name;
  return (
    <li className="grid grid-cols-[28px_minmax(0,1fr)_auto] items-start gap-3 rounded-[14px] px-3 py-2.5 transition-colors hover:bg-background/85 dark:hover:bg-white/[0.04] max-sm:gap-2.5" data-notif={n.kind} data-read={n.read || undefined}>
      <span className="relative mt-0.5">
        {actor ? <Initial name={actor} className="ring-0" /> : <span className="grid size-7 place-items-center rounded-full bg-muted text-muted-foreground"><Users className="size-4" /></span>}
        {!n.read && <i aria-label="未读" className="absolute -top-0.5 -right-0.5 size-2.5 rounded-full bg-primary ring-2 ring-card" />}
      </span>
      <span className="min-w-0 text-[14px] [overflow-wrap:anywhere]">
        <Link to={d.to} className={cn("rounded-[4px] outline-none hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/80", n.read && "text-muted-foreground")}>{d.line}</Link>
        {n.note && <span className="mt-0.5 block text-[13px] text-muted-foreground">「{n.note}」</span>}
        <small className="mt-0.5 block text-[12px] text-faint tabular-nums">{[d.extra, n.page.project.name, fmtRel(n.updated_at, now)].filter(Boolean).join("，")}</small>
      </span>
      <span className="flex items-center gap-1.5">
        {onRead && !n.read && (
          <button type="button" aria-label="标为已读" title="标为已读" onClick={() => onRead(n.id)}
            className="hit-44 relative grid size-7 place-items-center rounded-full text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"><Check className="size-4" /></button>
        )}
        <Link to={d.to} className="inline-flex h-7 items-center rounded-full bg-secondary/85 px-3 text-[12px] font-semibold whitespace-nowrap text-foreground outline-none transition-[transform,background-color,color] hover:bg-primary-soft hover:text-primary active:scale-[0.98] focus-visible:ring-[3px] focus-visible:ring-ring/80">{d.act}</Link>
      </span>
    </li>
  );
}

const MoreBtn = ({ onClick, busy, children }: { onClick: () => void; busy: boolean; children: ReactNode }) => (
  <button type="button" onClick={onClick} disabled={busy}
    className="mt-1.5 w-full rounded-[12px] py-2 text-[13px] font-semibold text-primary outline-none transition-colors hover:bg-primary-soft/60 focus-visible:ring-[3px] focus-visible:ring-inset focus-visible:ring-ring/80 disabled:opacity-60">{busy ? "加载中…" : children}</button>
);
const ActBtn = ({ onClick, children }: { onClick: () => void; children: ReactNode }) => (
  <button type="button" onClick={onClick} className="rounded-full px-2.5 py-1 text-[12.5px] font-semibold text-primary outline-none transition-colors hover:bg-primary-soft focus-visible:ring-[3px] focus-visible:ring-ring/80">{children}</button>
);

/** 信息流（与我相关）：@ 我的、我发布的投票 / 表单收到的提交（未读期间按页面聚合），含已读 */
function FeedPanel() {
  const l = useNotifList(false);
  const now = new Date();
  return (
    <Panel id="feed" title="信息流" count={<span className="text-[13px] text-faint">与我相关</span>}
      action={l.items?.some((n) => !n.read) && <ActBtn onClick={l.readAll}>全部标为已读</ActBtn>}>
      {l.error ? <ErrorBox error={l.error} />
        : !l.items ? <div className="grid gap-2">{[0, 1, 2].map((i) => <Skeleton key={i} className="h-12 rounded-[14px]" />)}</div>
        : !l.items.length && !l.next ? <PanelEmpty>还没有和你相关的动态。有人 @ 你、或者你发布的投票和表单收到提交时，会出现在这里。</PanelEmpty>
        : <ul className="-mx-2 grid gap-0.5">
            {l.items.map((n) => <NotifRow key={n.id} n={n} now={now} onRead={l.read} />)}
            {l.next && <li><MoreBtn onClick={l.loadMore} busy={l.busy}>加载更多</MoreBtn></li>}
          </ul>}
    </Panel>
  );
}

const MENTIONS_SHOWN = 6;

function MentionsView({ l }: { l: ReturnType<typeof useNotifList> }) {
  const [all, setAll] = useState(false);
  const now = new Date();
  const n = l.unread;
  const shown = all ? l.items : l.items?.slice(0, MENTIONS_SHOWN);
  return (
    <Panel id="mentions" title="@我的" count={<b aria-label={`未读 ${n} 条`} className={cn("text-[15px] font-semibold tabular-nums", n ? "text-primary" : "text-faint")}>{n >= 100 ? "99+" : n}</b>}
      action={n > 0 && <ActBtn onClick={l.readAll}>全部已读</ActBtn>}>
      {l.error ? <ErrorBox error={l.error} />
        : !l.items ? <div className="grid gap-2">{[0, 1].map((i) => <Skeleton key={i} className="h-12 rounded-[14px]" />)}</div>
        : !l.items.length && !l.next ? <PanelEmpty>还没有人 @ 你。页面发布者 @ 你投票或查看时，会出现在这里。</PanelEmpty>
        : <ul className="-mx-2 grid gap-0.5">
            {shown!.map((x) => <NotifRow key={x.id} n={x} now={now} onRead={l.read} />)}
            {!all && (l.items.length > MENTIONS_SHOWN || l.next) ? <li><MoreBtn onClick={() => (setAll(true), l.items!.length <= MENTIONS_SHOWN && l.loadMore())} busy={false}>查看全部 @ 我的</MoreBtn></li>
              : all && l.next && <li><MoreBtn onClick={l.loadMore} busy={l.busy}>加载更多</MoreBtn></li>}
          </ul>}
    </Panel>
  );
}

/** 右栏「@我的」：数字只算未读的 @（不含提交提醒） */
function MentionsPanel() {
  const l = useNotifList(true);
  return <MentionsView l={l} />;
}
