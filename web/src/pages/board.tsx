// 1 项目文档中心：Team / Agent 发布的 8 类协作文档杂志画廊（报告、流程与架构、知识文档、接口契约规范、投票、表单、任务树、已关闭归档；不含需求，需求只在「需求管理」里）。
// 支持 ?kind= 与侧栏 8 小类树双向 URL 同步、全部 / 我发布的切换、水银流体导航带、非对称杂志画廊网格（首卡 featured 跨双列）、批量管理与 AI 提炼知识库快捷入口。
import { useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowRightLeft, FolderKanban, Lock, Plus, RotateCcw, Sparkles, Trash2 } from "lucide-react";
import { AnimatePresence, LayoutGroup, motion } from "motion/react";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { errMsg, post } from "../api";
import { Link, navigate, setQuery, useQuery } from "../router";
import { dayBucket, ErrorBox, FormDialog, REDUCED, toast, toneOf, useAction, useMyProjects, useNow, useSession } from "../ui";
import { Skeleton } from "@/components/ui/skeleton";
import { isAdmin, NewProjectDialog } from "./org";
import { AgentOnboarding } from "./settings";
import { feedPath, invalidateFeeds, useFeed } from "../lib/feed-store";
import { invalidateNotifications } from "../lib/notifications";
import { invalidateSummary } from "../lib/summary";
import { isTodo } from "../lib/todo";
import { BatchBar } from "../components/batch-bar";
import { Card } from "../components/page-card";
import { TransferDialog } from "../components/transfer-dialog";
import { DOC_SUBCATEGORIES, getRememberedProject, KB_PATH, moduleHref, useOrg, useScope, type DocKind } from "../nav";
import type { BatchPagesRes, Page } from "../types";

const VALID_KINDS = new Set<DocKind>(["all", "report", "diagram", "book", "api", "vote", "form", "task", "closed"]);

/** 已关闭页面只出现在「已关闭归档」分段（只有发布者与项目管理员能看到这类页面） */
const kindOf = (p: Page): DocKind => {
  if (p.closed_at) return "closed";
  const t = toneOf(p.page_type, p.category);
  return t === "flow" || t === "arch" ? "diagram" : t;
};
const GROUPS = ["今天", "本周", "更早"] as const;

function IslandButton({ label, icon, onClick, className }: { label: string; icon: ReactNode; onClick: () => void; className?: string }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        "group hit-44 inline-flex h-10 items-center gap-2.5 rounded-full bg-primary pl-5 pr-1.5 text-[13.5px] font-semibold text-primary-foreground shadow-primary outline-none transition-[transform,filter,box-shadow] hover:brightness-[1.03] active:scale-[0.98] focus-visible:ring-[3px] focus-visible:ring-ring/80",
        className,
      )}
    >
      <span>{label}</span>
      <span aria-hidden="true" className="grid size-7 place-items-center rounded-full bg-white/20 transition-transform duration-300 group-hover:scale-105">
        {icon}
      </span>
    </button>
  );
}

// 错落入场只在本次会话首次加载时播一次（之后切筛选、翻页、返回都不再播）
let played = false;

export function Board() {
  const { me } = useSession();
  const now = useNow();
  const org = useOrg();
  const { project } = useScope();
  const projectId = project?.id;
  const projects = useMyProjects();
  const orgProjects = org && projects.data ? projects.data.filter((p) => p.org.id === org.id) : [];
  const projectsLoaded = projects.data !== undefined;
  const noProjects = projectsLoaded && orgProjects.length === 0;
  const remembered = !project && orgProjects.length > 0 ? getRememberedProject(org?.id, orgProjects) : undefined;

  const feed = useFeed(org && !noProjects ? feedPath({ orgId: org.id, projectId, board: true }) : null);
  const rawKind = useQuery("kind");
  const kind: DocKind = rawKind && VALID_KINDS.has(rawKind as DocKind) ? (rawKind as DocKind) : "all";
  const setKind = (k: DocKind) => setQuery("kind", k === "all" ? null : k);
  const view = useQuery("view") === "mine" ? "mine" : null;

  const [batchMode, setBatchMode] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [transferOpen, setTransferOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [publishOpen, setPublishOpen] = useState(false);
  const [creatingProject, setCreatingProject] = useState(false);
  const batchAct = useAction();

  useEffect(() => {
    setSelected(new Set());
  }, [kind, view, org?.id, projectId]);

  useEffect(() => {
    setBatchMode(false);
    setTransferOpen(false);
    setDeleteOpen(false);
    setPublishOpen(false);
  }, [org?.id, projectId]);

  const stagger = useRef(!played && !REDUCED);
  useEffect(() => {
    if (feed.items.length) {
      played = true;
      const t = setTimeout(() => (stagger.current = false), 0);
      return () => clearTimeout(t);
    }
  }, [feed.items.length]);

  // 只显示当前工作区（后端已按 org_id 收窄，这里再兜一层）
  const items = org ? feed.items.filter((p) => p.org_id === org.id) : [];
  const base = items
    .filter((p) => (view === "mine" ? p.created_by.id === me?.user.id : true))
    .sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  const counts = { all: 0 } as Record<DocKind, number>;
  for (const p of base) {
    const k = kindOf(p);
    counts[k] = (counts[k] ?? 0) + 1;
    if (!p.closed_at) counts.all++;
  }
  const shown = kind === "all" ? base.filter((p) => !p.closed_at) : base.filter((p) => kindOf(p) === kind);
  const groups = GROUPS.map((g) => [g, shown.filter((p) => (dayBucket(p.updated_at, new Date(now)) === "昨天" ? "本周" : dayBucket(p.updated_at, new Date(now))) === g)] as const)
    .filter(([, ps]) => ps.length);
  // 收集类卡片的迷你结果条要额外请求，只给最前面 6 张
  const lazyIds = new Set(shown.filter((p) => p.category === "collect").slice(0, 6).map((p) => p.id));

  const myProjectRole = (pid: string) => projects.data?.find((x) => x.id === pid)?.role;
  const canManagePage = (p: Page) => p.can_manage;
  const canClosePage = (p: Page) =>
    p.can_close ?? (p.can_manage && (p.created_by.id === me?.user.id || (!!org && isAdmin(org)) || myProjectRole(p.project_id) === "admin"));
  const selectablePages = shown.filter(canManagePage);
  const selectedPages = selectablePages.filter((p) => selected.has(p.id));
  const selectedProjectIds = new Set(selectedPages.map((p) => p.project_id));
  const sameProjectId = selectedProjectIds.size === 1 ? [...selectedProjectIds][0] : undefined;
  const openClosableIds = selectedPages.filter((p) => !p.closed_at && canClosePage(p)).map((p) => p.id);
  const closedReopenableIds = selectedPages.filter((p) => !!p.closed_at && canClosePage(p)).map((p) => p.id);
  const hasAdminInScope =
    (!!org && isAdmin(org)) ||
    (project ? project.role === "admin" : projects.data?.some((pr) => pr.org.id === org?.id && pr.role === "admin"));
  const canShowBatch = (shown.length > 0 && (selectablePages.length > 0 || !!hasAdminInScope)) || batchMode;

  const toggleSelect = (p: Page) => {
    if (!canManagePage(p)) return;
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(p.id)) next.delete(p.id);
      else next.add(p.id);
      return next;
    });
  };

  const runBatchAction = (action: "close" | "reopen" | "delete", pageIds: string[], successText: string) => {
    if (pageIds.length === 0) return;
    void batchAct.run(async () => {
      try {
        await post<BatchPagesRes>("/pages/batch", { action, page_ids: pageIds });
        invalidateFeeds();
        invalidateSummary();
        invalidateNotifications();
        toast.ok(successText);
        setSelected(new Set());
        if (action === "delete") setDeleteOpen(false);
      } catch (err) {
        toast.err(errMsg(err));
        throw err;
      }
    });
  };

  // 滚到底加载下一页：哨兵进入视口（提前 400px）且还有下一页时加载；列表变化后重新观察（筛选后列表很短时会继续加载）
  const sentinel = useRef<HTMLDivElement>(null);
  const { cursor, loading, more } = feed;
  useEffect(() => {
    const el = sentinel.current;
    if (!el || !cursor || loading) return;
    const io = new IntersectionObserver((es) => es[0].isIntersecting && more(), { rootMargin: "400px" });
    io.observe(el);
    return () => io.disconnect();
  }, [cursor, loading, shown.length]); // eslint-disable-line react-hooks/exhaustive-deps

  const proj = (id: string) => projects.data?.find((x) => x.id === id)?.name;

  // 无项目护栏（0 项目工作区）
  if (noProjects) {
    const admin = org ? isAdmin(org) : false;
    return (
      <div className="grid gap-8">
        <header className="grid gap-2 pt-2">
          {org && <span className="text-[13px] font-medium text-faint">{org.name}</span>}
          <h1 className="text-[34px] leading-[1.12] font-semibold tracking-[-0.03em] sm:text-[38px] max-sm:text-[28px]">项目文档</h1>
        </header>
        <section aria-label="创建首个项目" className="bezel-shell p-1.5">
          <div className="bezel-core flex flex-col items-center gap-4 px-6 py-14 text-center">
            <span aria-hidden="true" className="grid size-12 place-items-center rounded-full bg-primary-soft text-primary">
              <FolderKanban className="size-6 stroke-[1.7]" />
            </span>
            <div className="grid max-w-md gap-2">
              <h2 className="text-[19px] font-semibold tracking-[-0.015em]">当前工作区还没有项目，请先创建项目</h2>
              <p className="text-[13.5px] leading-relaxed text-muted-foreground">
                项目文档、需求与 BUG 都归属具体项目。创建项目后，即可在此发布并管理 8 类协作文档。
              </p>
            </div>
            {admin && org ? (
              <IslandButton label="新建项目" icon={<Plus className="size-4" />} onClick={() => setCreatingProject(true)} className="mt-1" />
            ) : (
              <p className="text-[13px] text-muted-foreground">请联系工作区管理员先创建项目。</p>
            )}
          </div>
        </section>
        {creatingProject && org && admin && (
          <NewProjectDialog
            org={org}
            onClose={() => setCreatingProject(false)}
            onCreated={(p) => {
              setCreatingProject(false);
              navigate(moduleHref("/board", p, "", org));
            }}
          />
        )}
      </div>
    );
  }

  const activeSubcat = DOC_SUBCATEGORIES.find((c) => c.kind === kind) ?? DOC_SUBCATEGORIES[0];
  const headingTitle = kind === "all" ? "项目文档" : activeSubcat.label;
  const activeCount = kind === "all" ? counts.all : (counts[kind] ?? 0);
  const headingDesc = `${activeSubcat.desc}${feed.loaded ? ` · ${activeCount} 篇` : ""}`;

  const header = (
    <header className="grid gap-6 pt-1 pb-2">
      <div className="flex flex-wrap items-end justify-between gap-x-6 gap-y-4">
        <div className="min-w-0 flex-[1_1_360px]">
          {(project || org || remembered) && (
            <div className="mb-2 flex flex-wrap items-center gap-2 text-[13px] text-faint">
              {project ? (
                <Link
                  to={moduleHref("/", project, "", org)}
                  className="max-w-full truncate font-medium transition-colors hover:text-foreground outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80"
                >
                  {project.name}
                </Link>
              ) : org ? (
                <span className="max-w-full truncate font-medium">{org.name}</span>
              ) : null}
              {remembered && (
                <>
                  <span aria-hidden="true" className="opacity-40">·</span>
                  <Link
                    to={moduleHref("/board", remembered, kind === "all" ? "" : `kind=${kind}`, org)}
                    className="truncate font-medium text-primary/85 transition-colors hover:text-primary outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80"
                  >
                    聚焦项目：{remembered.name}
                  </Link>
                </>
              )}
            </div>
          )}
          <h1 className="text-[34px] leading-[1.12] font-semibold tracking-[-0.03em] text-foreground [overflow-wrap:anywhere] sm:text-[38px] max-sm:text-[28px]">
            {headingTitle}
          </h1>
          <p className="mt-2 max-w-[62ch] text-[14px] leading-relaxed text-muted-foreground">{headingDesc}</p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          <div role="group" aria-label="范围" className="inline-flex items-center gap-0.5 rounded-full bg-black/[0.04] p-1 dark:bg-white/[0.06]">
            {([[null, "全部"], ["mine", "我发布的"]] as const).map(([v, label]) => (
              <button
                key={label}
                type="button"
                aria-pressed={view === v}
                onClick={() => setQuery("view", v)}
                className={cn(
                  "hit-44 rounded-full px-3.5 py-1.5 text-[13px] transition-all outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
                  view === v
                    ? "bg-card font-semibold text-foreground shadow-[0_1px_4px_rgb(22_26_51/0.07)]"
                    : "font-medium text-muted-foreground hover:text-foreground",
                )}
              >
                {label}
              </button>
            ))}
          </div>
          {canShowBatch && (
            <button
              type="button"
              onClick={() => {
                setBatchMode((v) => !v);
                setSelected(new Set());
              }}
              className={cn(
                "hit-44 inline-flex h-9 items-center rounded-full px-4 text-[13px] font-medium transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
                batchMode
                  ? "bg-primary-soft font-semibold text-primary"
                  : "bg-card/75 text-muted-foreground shadow-[0_0_0_1px_rgb(216_220_235/0.75)] hover:bg-card hover:text-foreground dark:bg-card/60 dark:shadow-[0_0_0_1px_rgb(255_255_255/0.08)]",
              )}
            >
              {batchMode ? "完成" : "批量管理"}
            </button>
          )}
          <IslandButton label="发布文档" icon={<Sparkles className="size-3.5" />} onClick={() => setPublishOpen(true)} />
        </div>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-3">
        {/* 水银流体小类导航带：无沉重外框，仅选中项由灵动水银胶囊托起，0 计数隐藏保持清透 */}
        <div className="-my-[7px] min-w-0 max-w-full overflow-x-auto py-[7px] [scrollbar-width:none] sm:w-fit">
          <div role="group" aria-label="筛选" className="flex w-max items-center gap-1">
            {DOC_SUBCATEGORIES.map((c) => {
              const count = counts[c.kind] ?? 0;
              const active = kind === c.kind;
              return (
                <button
                  key={c.kind}
                  type="button"
                  aria-pressed={active}
                  onClick={() => setKind(c.kind)}
                  className={cn(
                    "hit-44 relative inline-flex shrink-0 items-center gap-1.5 rounded-full px-3.5 py-1.5 text-[13px] whitespace-nowrap transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
                    active ? "font-semibold text-foreground" : "font-medium text-muted-foreground hover:text-foreground",
                  )}
                >
                  {active && (
                    <motion.span
                      layoutId="seg-board"
                      transition={{ type: "spring", stiffness: 420, damping: 32 }}
                      className="absolute inset-0 rounded-full bg-card shadow-[0_2px_10px_-2px_rgb(74_92_240/0.15),0_0_0_1px_rgb(74_92_240/0.14)]"
                    />
                  )}
                  {c.kind !== "all" && (
                    <i
                      aria-hidden="true"
                      data-tone={c.tone}
                      className="relative size-1.5 shrink-0 rounded-full bg-tone"
                    />
                  )}
                  <span className="relative">{c.short}</span>
                  {count > 0 && (
                    <span className={cn("relative text-[12px] tabular-nums", active ? "text-primary/80" : "text-faint/70")}>
                      {count}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        </div>
        <Link
          to={moduleHref(KB_PATH, project, "", org)}
          className="hit-44 inline-flex h-8 shrink-0 items-center gap-1.5 rounded-full bg-card/85 px-3.5 text-[12.5px] font-medium text-foreground/90 shadow-[0_1px_4px_rgb(22_26_51/0.04),0_0_0_1px_rgb(216_220_235/0.75)] outline-none transition-[transform,box-shadow,color,background-color] hover:-translate-y-px hover:bg-card hover:text-primary dark:bg-card/65 dark:shadow-[0_0_0_1px_rgb(255_255_255/0.08)] focus-visible:ring-[3px] focus-visible:ring-ring/80"
        >
          <Sparkles aria-hidden="true" className="size-3.5 text-primary" />
          <span>AI 提炼知识库</span>
        </Link>
      </div>
    </header>
  );

  const publishDialog = (
    <FormDialog
      wide
      open={publishOpen}
      onClose={() => setPublishOpen(false)}
      title="发布项目文档"
      desc={
        project
          ? `让 Claude Code / Codex 通过 MCP 将 8 类文档发布到「${project.name}」。`
          : "让 Claude Code / Codex 通过 MCP 将 8 类协作文档发布到对应项目。"
      }
    >
      <AgentOnboarding
        title={project ? `发布文档到「${project.name}」` : "接入 Agent 发布文档"}
        note="支持分析报告、流程与架构、知识文档、接口契约规范、方案投票、信息表单与任务树。两步完成 MCP 接入："
      />
    </FormDialog>
  );

  if (feed.loaded && !feed.items.length && !feed.error) {
    return (
      <div className="grid gap-8">
        {header}
        <AgentOnboarding
          title={project ? `「${project.name}」还没有项目文档` : "还没有项目文档"}
          note={project ? "让 agent 调用 MCP 的 publish_page 发布到本项目。还没接入的话，两步：" : undefined}
        />
        {publishDialog}
      </div>
    );
  }

  return (
    <div className={cn("grid gap-5", batchMode && "pb-24")}>
      {header}
      <div className="min-w-0">
        <ErrorBox error={projects.error || feed.error} />
        {!feed.loaded && <WallSkeleton />}
        {feed.loaded && shown.length === 0 && (
          <div className="studio-card mt-4 flex flex-col items-center gap-3.5 px-6 py-14 text-center">
            <p className="text-[14px] text-muted-foreground">当前分类下还没有符合条件的文档。</p>
            <div className="flex flex-wrap items-center justify-center gap-2.5">
              {kind !== "all" && (
                <Button type="button" variant="outline" size="sm" className="rounded-full" onClick={() => setKind("all")}>
                  查看全部文档
                </Button>
              )}
              <Button type="button" size="sm" className="rounded-full" onClick={() => setPublishOpen(true)}>
                <Plus aria-hidden="true" />发布文档
              </Button>
            </div>
          </div>
        )}
        <LayoutGroup>
          {groups.map(([g, ps], gi) => (
            <section key={g} aria-label={g} className={gi > 0 ? "mt-10" : "mt-2"}>
              <div className="mb-4 flex items-baseline gap-2.5">
                <h2 className="text-[12px] font-semibold tracking-[0.14em] text-faint">{g}</h2>
                <span className="text-[12px] text-faint/60 tabular-nums">{ps.length}</span>
              </div>
              <div className="bento grid grid-cols-1 gap-5 sm:grid-cols-2 sm:gap-6 min-[1360px]:grid-cols-3">
                <AnimatePresence initial={false} mode="popLayout">
                  {ps.map((p, ci) => {
                    const i = shown.indexOf(p);
                    const isFeatured = gi === 0 && ci === 0 && ps.length >= 3 && !batchMode;
                    const enter = stagger.current
                      ? { initial: { opacity: 0, y: 14, scale: 0.98 }, transition: { duration: 0.35, delay: Math.min(i, 10) * 0.04, ease: [0.22, 1, 0.36, 1] as const } }
                      : { initial: REDUCED ? (false as const) : { opacity: 0, scale: 0.98 }, transition: { duration: 0.2 } };
                    const manageable = canManagePage(p);
                    return (
                      <motion.div
                        key={p.id}
                        layout
                        initial={enter.initial}
                        animate={{ opacity: 1, y: 0, scale: 1 }}
                        exit={{ opacity: 0, scale: 0.98, transition: { duration: 0.15 } }}
                        transition={{ ...enter.transition, layout: { duration: 0.35, ease: [0.22, 1, 0.36, 1] } }}
                        className={cn("min-w-0", isFeatured && "sm:col-span-2 min-[1360px]:col-span-2")}
                      >
                        <Card
                          p={p}
                          todo={isTodo(p, now)}
                          project={project ? undefined : proj(p.project_id)}
                          now={now}
                          lazy={lazyIds.has(p.id)}
                          featured={isFeatured}
                          selectable={batchMode}
                          selected={selected.has(p.id)}
                          disabledSelect={!manageable}
                          disabledReason="你没有该页面的管理权限"
                          onToggleSelect={toggleSelect}
                        />
                      </motion.div>
                    );
                  })}
                </AnimatePresence>
              </div>
            </section>
          ))}
        </LayoutGroup>
        <div ref={sentinel} />
        {feed.loading && feed.items.length > 0 && <p className="py-3 text-center text-xs text-muted-foreground" role="status">加载中…</p>}
      </div>
      {batchMode && (
        <BatchBar
          count={selectedPages.length}
          totalLoaded={selectablePages.length}
          allSelected={selectablePages.length > 0 && selectedPages.length === selectablePages.length}
          onSelectAll={() => setSelected(new Set(selectablePages.map((p) => p.id)))}
          onClear={() => setSelected(new Set())}
          onExit={() => {
            setSelected(new Set());
            setBatchMode(false);
          }}
        >
          <Button
            type="button"
            size="sm"
            variant="outline"
            className="hit-44 h-8"
            disabled={batchAct.busy}
            onClick={() => setTransferOpen(true)}
          >
            <ArrowRightLeft className="size-3.5" />
            转移
          </Button>
          {openClosableIds.length > 0 && (
            <Button
              type="button"
              size="sm"
              variant="outline"
              className="hit-44 h-8"
              disabled={batchAct.busy}
              onClick={() => runBatchAction("close", openClosableIds, `已关闭 ${openClosableIds.length} 个页面`)}
            >
              <Lock className="size-3.5" />
              关闭
            </Button>
          )}
          {closedReopenableIds.length > 0 && (
            <Button
              type="button"
              size="sm"
              variant="outline"
              className="hit-44 h-8"
              disabled={batchAct.busy}
              onClick={() => runBatchAction("reopen", closedReopenableIds, `已重新打开 ${closedReopenableIds.length} 个页面`)}
            >
              <RotateCcw className="size-3.5" />
              重新打开
            </Button>
          )}
          <Button
            type="button"
            size="sm"
            variant="destructive"
            className="hit-44 h-8"
            disabled={batchAct.busy}
            onClick={() => setDeleteOpen(true)}
          >
            <Trash2 className="size-3.5" />
            删除
          </Button>
        </BatchBar>
      )}
      <TransferDialog
        open={transferOpen && selectedPages.length > 0}
        onClose={() => setTransferOpen(false)}
        mode="page"
        sourceOrgId={org?.id}
        sourceProjectId={sameProjectId}
        pageIds={selectedPages.map((p) => p.id)}
        onSuccess={() => {
          setSelected(new Set());
          setBatchMode(false);
        }}
      />
      <AlertDialog open={deleteOpen} onOpenChange={setDeleteOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除选中的 {selectedPages.length} 个页面？</AlertDialogTitle>
            <AlertDialogDescription>
              删除后这些页面和关联的临时链接都将无法访问，已收集的提交也将不可见。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={batchAct.busy}>取消</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={batchAct.busy || selectedPages.length === 0}
              onClick={(e) => {
                e.preventDefault();
                const ids = selectedPages.map((p) => p.id);
                runBatchAction("delete", ids, `已删除 ${ids.length} 个页面`);
              }}
            >
              确认删除
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      {publishDialog}
    </div>
  );
}


function WallSkeleton() {
  return (
    <div className="mt-4 grid grid-cols-1 gap-5 sm:grid-cols-2 sm:gap-6 min-[1360px]:grid-cols-3" role="status" aria-label="加载中">
      {Array.from({ length: 5 }, (_, i) => (
        <Skeleton key={i} className={cn("h-[224px] rounded-[22px]", i === 0 && "sm:col-span-2 min-[1360px]:col-span-2")} />
      ))}
    </div>
  );
}
