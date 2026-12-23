// 文档组织与首屏可达性核心组件：
// - ActionableStrip：待你拍板与处理行动置顶带（服务端全库 actionable=true + 合并未读 @ 提醒；工作区级右上角独立口径需求/BUG待办入口胶囊）
// - CompactDocList：高密度默认文档列表（1440px 首屏可见 8～10 篇，390px 手机端自动收拢为两行无溢出，兼容 /board 批量勾选）
// - ViewModeToggle：紧凑列表 ⇄ 卡片 视图切换胶囊
import { useMemo, useState } from "react";
import { ArrowRight, AtSign, Check, CheckCircle2, ChevronDown, ChevronUp, Clock, LayoutGrid, List, Sparkles } from "lucide-react";
import { cn } from "@/lib/utils";
import { errMsg } from "../api";
import { feedPath, useFeed, type DocViewMode } from "../lib/feed-store";
import { markRead, useNotifications } from "../lib/notifications";
import { type Summary } from "../lib/summary";
import { isTodo } from "../lib/todo";
import { moduleHref, pageHref } from "../nav";
import { Link } from "../router";
import type { MyProject, Notification, Page } from "../types";
import { ErrorBox, fmtDue, fmtTime, isClosed, PAGE_TYPE_LABEL, toast, toneOf, useNow, useSession } from "../ui";
import { Skeleton } from "@/components/ui/skeleton";
import { FavoriteButton } from "./favorite-button";
import { useIsFavorited } from "../lib/favorites-store";

const ACTIONABLE_COLLAPSED_COUNT = 6;

const DOC_SHORT_LABEL: Record<string, string> = {
  general: "表单",
  report: "报告",
  knowledge: "知识",
  flowchart: "流程",
  architecture: "架构",
  api_doc: "接口",
  vote: "投票",
  task: "任务",
  task_tree: "任务树",
};

/** 简洁相对时间：刚刚 / 5 分钟前 / 2 小时前 / 昨天 / 12月22日 */
export function fmtAgo(iso: string, now = Date.now()): string {
  const t = new Date(iso).getTime();
  if (!Number.isFinite(t)) return "—";
  const diffSec = Math.max(0, Math.floor((now - t) / 1000));
  if (diffSec < 60) return "刚刚";
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin} 分钟前`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr} 小时前`;
  const diffDay = Math.floor(diffHr / 24);
  if (diffDay === 1) return "昨天";
  if (diffDay < 7) return `${diffDay} 天前`;
  const d = new Date(iso);
  const nd = new Date(now);
  return d.getFullYear() === nd.getFullYear()
    ? `${d.getMonth() + 1}月${d.getDate()}日`
    : `${d.getFullYear()}-${d.getMonth() + 1}-${d.getDate()}`;
}

/** 行动带截止倒计时：剩余 < 24 小时突出显示小时/分钟，更久使用短日期 */
function fmtCountdown(closesAt: string | null | undefined, now: number): { label: string; urgent: boolean } | null {
  if (!closesAt) return null;
  const diffMs = new Date(closesAt).getTime() - now;
  if (!Number.isFinite(diffMs) || diffMs <= 0) return null;
  const hours = Math.floor(diffMs / 3_600_000);
  const mins = Math.floor((diffMs % 3_600_000) / 60_000);
  if (diffMs < 3_600_000) return { label: `剩 ${Math.max(1, mins)} 分钟`, urgent: true };
  if (diffMs < 24 * 3_600_000) return { label: `剩 ${hours} 小时`, urgent: true };
  return { label: `${fmtDue(closesAt, new Date(now))} 截止`, urgent: diffMs < 48 * 3_600_000 };
}

/** 视图模式切换胶囊（紧凑列表 ⇄ 卡片） */
export function ViewModeToggle({ value, onChange, className }: { value: DocViewMode; onChange: (m: DocViewMode) => void; className?: string }) {
  return (
    <div
      role="group"
      aria-label="文档视图"
      className={cn("inline-flex shrink-0 items-center gap-0.5 rounded-full bg-black/[0.045] p-0.5 dark:bg-white/[0.06]", className)}
    >
      {([
        ["list", "紧凑列表", List],
        ["cards", "卡片", LayoutGrid],
      ] as const).map(([mode, label, Icon]) => {
        const active = value === mode;
        return (
          <button
            key={mode}
            type="button"
            aria-pressed={active}
            aria-label={label}
            title={label}
            onClick={() => onChange(mode)}
            className={cn(
              "hit-44 inline-flex h-7 items-center gap-1.5 rounded-full px-2.5 text-[12px] whitespace-nowrap transition-all outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
              active
                ? "bg-card font-semibold text-foreground shadow-[0_1px_4px_rgb(20_23_43/0.08)]"
                : "font-medium text-muted-foreground hover:text-foreground",
            )}
          >
            <Icon aria-hidden="true" className="size-3.5 shrink-0" />
            <span className="max-sm:hidden">{label}</span>
          </button>
        );
      })}
    </div>
  );
}

/** 独立口径的需求 / BUG 待办跳转胶囊（工作区级右上角入口，严格与下方文档流分离） */
function IndependentTodoPills({
  orgSlug,
  summary,
  projects,
  scopedProject,
}: {
  orgSlug: string;
  summary?: Summary;
  projects?: MyProject[];
  scopedProject?: MyProject;
}) {
  if (!summary) return null;
  const storiesCount = summary.todo.stories;
  const bugsCount = summary.todo.bugs;
  if (storiesCount <= 0 && bugsCount <= 0) return null;

  const pickProject = (kind: "stories" | "bugs"): MyProject | undefined => {
    if (scopedProject) return scopedProject;
    if (!projects?.length) return undefined;
    if (projects.length === 1) return projects[0];
    let best = projects[0];
    let bestScore = -1;
    for (const p of projects) {
      const s = summary.by_project[p.id];
      const score = !s
        ? 0
        : kind === "stories"
          ? s.stories_todo * 1000 + s.stories_open
          : s.bugs_critical * 10000 + s.bugs_open;
      if (score > bestScore) {
        bestScore = score;
        best = p;
      }
    }
    return best;
  };

  const storyProj = pickProject("stories");
  const bugProj = pickProject("bugs");
  const bugCritical = scopedProject
    ? (summary.by_project[scopedProject.id]?.bugs_critical ?? 0) > 0
    : summary.bugs.assigned_critical > 0 || summary.bugs.critical > 0;

  return (
    <div className="flex flex-wrap items-center gap-1.5" aria-label="需求与 BUG 独立待办入口">
      {storiesCount > 0 && (
        <Link
          to={moduleHref("/stories", storyProj, "", { slug: orgSlug })}
          className="hit-44 inline-flex h-7 items-center gap-1.5 rounded-full border border-border/80 bg-card/90 px-2.5 text-[12px] font-medium whitespace-nowrap text-foreground outline-none transition-colors hover:border-primary/40 hover:bg-primary-soft hover:text-primary focus-visible:ring-[3px] focus-visible:ring-ring/80"
        >
          <span aria-hidden="true" data-tone="task" className="size-1.5 shrink-0 rounded-full bg-tone" />
          <span>需求待办</span>
          <b className="font-semibold tabular-nums">{storiesCount}</b>
        </Link>
      )}
      {bugsCount > 0 && (
        <Link
          to={moduleHref("/bugs", bugProj, "", { slug: orgSlug })}
          className={cn(
            "hit-44 inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-[12px] font-medium whitespace-nowrap outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/80",
            bugCritical
              ? "border-coral/35 bg-coral-soft text-coral-ink hover:bg-coral-soft/80"
              : "border-border/80 bg-card/90 text-foreground hover:border-coral/35 hover:text-coral-ink",
          )}
        >
          <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-coral" />
          <span>BUG 待办</span>
          <b className="font-semibold tabular-nums">{bugsCount}</b>
        </Link>
      )}
    </div>
  );
}

type ActionCardItem =
  | {
      kind: "page";
      id: string;
      page: Page;
      mention?: Notification;
      badge: string;
      cta: string;
      tone: "coral" | "primary";
      closesAt: string | null | undefined;
      updatedAt: string;
      projectId: string;
      projectName: string | undefined;
      href: string;
    }
  | {
      kind: "mention";
      id: string;
      notif: Notification;
      badge: string;
      cta: string;
      tone: "indigo";
      closesAt: string | null | undefined;
      updatedAt: string;
      projectId: string;
      projectName: string | undefined;
      href: string;
    };

export interface ActionableStripProps {
  orgId: string;
  orgSlug: string;
  projectId?: string;
  /** 仅工作区级（或需展示需求/BUG独立待办胶囊时）传入 */
  summary?: Summary;
  /** 0 项时是否渲染极简绿色状态条（工作区首页 true，单项目 /board false） */
  showEmptyBar?: boolean;
  /** 跨项目态用于显示所属项目名 */
  projectNames?: Map<string, string>;
  projectSlugs?: Map<string, string>;
  projects?: MyProject[];
  scopedProject?: MyProject;
  title?: string;
}

/** 待你拍板与处理行动置顶带（严格排除需求与 Bug） */
export function ActionableStrip({
  orgId,
  orgSlug,
  projectId,
  summary,
  showEmptyBar = false,
  projectNames,
  projectSlugs,
  projects,
  scopedProject,
  title = "待你拍板与处理",
}: ActionableStripProps) {
  const { me } = useSession();
  const now = useNow();
  const [expanded, setExpanded] = useState(false);
  const [readIds, setReadIds] = useState<Set<string>>(() => new Set());
  const [markingId, setMarkingId] = useState<string | null>(null);

  const feed = useFeed(feedPath({ orgId, projectId, board: true, actionable: true, limit: 30 }));
  const notifState = useNotifications(me?.user.id, orgId, true);

  const items = useMemo<ActionCardItem[]>(() => {
    // 收集未读的 @ 提醒（严格排除需求/Bug，按页面去重保留最新一条）
    const mentionByPage = new Map<string, Notification>();
    for (const n of notifState.data?.items ?? []) {
      if (n.read || readIds.has(n.id)) continue;
      if (n.kind !== "mention" && n.kind !== "comment_mention") continue;
      if (n.page.page_type === "requirement") continue;
      if (projectId && n.page.project?.id !== projectId) continue;
      const prev = mentionByPage.get(n.page.id);
      if (!prev || n.updated_at.localeCompare(prev.updated_at) > 0) {
        mentionByPage.set(n.page.id, n);
      }
    }

    // 过滤服务端直查的可执行非需求文档（兼容旧后端忽略 actionable 参数的情况）
    const actionablePages = feed.items
      .filter((p) => p.org_id === orgId && (!projectId || p.project_id === projectId) && !p.closed_at && p.page_type !== "requirement" && isTodo(p, now))
      .sort((a, b) => {
        const ea = a.closes_at ? new Date(a.closes_at).getTime() : Infinity;
        const eb = b.closes_at ? new Date(b.closes_at).getTime() : Infinity;
        if (ea !== eb) return ea - eb;
        return b.updated_at.localeCompare(a.updated_at);
      });

    const pageIds = new Set<string>();
    const out: ActionCardItem[] = [];

    for (const p of actionablePages) {
      pageIds.add(p.id);
      const mention = mentionByPage.get(p.id);
      const projSlug = p.project_slug ?? projectSlugs?.get(p.project_id) ?? scopedProject?.slug;
      const projName = p.project_name ?? projectNames?.get(p.project_id);
      const ts = p.task_stats;
      let badge = "等你处理";
      let cta = "去处理";
      let tone: "coral" | "primary" = "coral";

      if (ts) {
        if (ts.my_review > 0) {
          badge = `待你评审 ${ts.my_review}`;
          cta = "去评审";
          tone = "coral";
        } else if (ts.my_todo > 0) {
          badge = `待你完成 ${ts.my_todo}`;
          cta = "去处理";
          tone = "primary";
        }
      } else if (p.page_type === "vote") {
        badge = "等你投票";
        cta = "去投票";
        tone = "coral";
      } else {
        badge = "等你填写";
        cta = "去填写";
        tone = "coral";
      }

      out.push({
        kind: "page",
        id: p.id,
        page: p,
        mention,
        badge,
        cta,
        tone,
        closesAt: p.closes_at,
        updatedAt: p.updated_at,
        projectId: p.project_id,
        projectName: projName,
        href: pageHref(p.org_slug ?? orgSlug, projSlug, p.id),
      });
    }

    // 仅作为只读查看被 @ 提醒且不在待处理文档流里的条目
    const extraMentions = [...mentionByPage.values()]
      .filter((n) => !pageIds.has(n.page.id))
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at));

    for (const n of extraMentions) {
      const projSlug = n.page.project?.slug ?? projectSlugs?.get(n.page.project?.id) ?? scopedProject?.slug;
      const projName = n.page.project?.name ?? projectNames?.get(n.page.project?.id);
      out.push({
        kind: "mention",
        id: `m:${n.id}`,
        notif: n,
        badge: "你查看",
        cta: "去查看",
        tone: "indigo",
        closesAt: n.page.closes_at,
        updatedAt: n.updated_at,
        projectId: n.page.project?.id,
        projectName: projName,
        href: pageHref(n.page.org_slug ?? orgSlug, projSlug, n.page.id),
      });
    }

    return out;
  }, [feed.items, notifState.data?.items, orgId, orgSlug, projectId, now, readIds, projectNames, projectSlugs, scopedProject?.slug]);

  const handleMarkRead = async (notifId: string) => {
    if (markingId) return;
    setMarkingId(notifId);
    try {
      await markRead(notifId);
      setReadIds((prev) => new Set(prev).add(notifId));
      toast.ok("已标为已读");
    } catch (e) {
      toast.err(errMsg(e));
    } finally {
      setMarkingId(null);
    }
  };

  if (!feed.loaded && !feed.error) {
    if (!showEmptyBar) return null;
    return <Skeleton className="h-[52px] w-full rounded-[18px]" aria-label="加载待办行动带" />;
  }

  if (feed.error && items.length === 0) {
    return (
      <section aria-label={title} className="grid gap-2">
        <ErrorBox error={feed.error} />
      </section>
    );
  }

  if (items.length === 0) {
    if (!showEmptyBar) return null;
    return (
      <section
        aria-label={title}
        className="flex flex-wrap items-center justify-between gap-3 rounded-[18px] border border-mint/20 bg-mint-soft/55 px-4 py-2.5 dark:border-mint/25 dark:bg-mint-soft/35"
      >
        <div className="flex min-w-0 items-center gap-2 text-[13.5px] font-medium text-mint-ink">
          <CheckCircle2 aria-hidden="true" className="size-4 shrink-0" />
          <span className="truncate">全部投票与评审已处理完毕</span>
        </div>
        <IndependentTodoPills orgSlug={orgSlug} summary={summary} projects={projects} scopedProject={scopedProject} />
      </section>
    );
  }

  const hasMore = items.length > ACTIONABLE_COLLAPSED_COUNT;
  const visible = expanded ? items : items.slice(0, ACTIONABLE_COLLAPSED_COUNT);
  const showProjectBadge = !projectId;

  return (
    <section
      aria-label={title}
      className="grid gap-3 rounded-[22px] border border-coral/20 bg-gradient-to-br from-[#fffaf8] via-card to-[#f5f6ff] p-4 shadow-[var(--shadow-card)] sm:p-5 dark:border-coral/25 dark:from-[#211920] dark:via-[#14182b] dark:to-[#171d36]"
    >
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex min-w-0 items-center gap-2">
          <h2 className="text-[15px] font-semibold tracking-[-0.01em] text-foreground">{title}</h2>
          <span className="inline-flex h-5 min-w-5 items-center justify-center rounded-full bg-coral px-1.5 text-[11.5px] font-semibold text-white tabular-nums dark:text-primary-foreground">
            {items.length}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <IndependentTodoPills orgSlug={orgSlug} summary={summary} projects={projects} scopedProject={scopedProject} />
          {hasMore && (
            <button
              type="button"
              aria-expanded={expanded}
              onClick={() => setExpanded((v) => !v)}
              className="hit-44 inline-flex h-7 items-center gap-1 rounded-full px-2.5 text-[12px] font-semibold text-primary outline-none transition-colors hover:bg-primary-soft focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <span>{expanded ? "收起" : `展开全部 ${items.length} 项`}</span>
              {expanded ? <ChevronUp className="size-3.5" /> : <ChevronDown className="size-3.5" />}
            </button>
          )}
        </div>
      </div>

      <div className="grid grid-cols-1 gap-2.5 md:grid-cols-2 xl:grid-cols-3">
        {visible.map((item) => {
          const countdown = fmtCountdown(item.closesAt, now);
          const itemTitle = item.kind === "page" ? item.page.title : item.notif.page.title;
          const actor = item.kind === "mention" ? item.notif.actors.map((a) => a.display_name).join("、") || "有人" : null;
          const mentionNote = item.kind === "mention" ? item.notif.note : item.mention?.note;

          return (
            <div
              key={item.id}
              className="group relative flex min-w-0 flex-col justify-between gap-2.5 rounded-[14px] border border-border/80 bg-card/95 p-3.5 transition-[border-color,box-shadow,transform] hover:-translate-y-px hover:border-primary/35 hover:shadow-[var(--shadow-card-hover)] dark:bg-[#131729]/95"
            >
              <div className="flex min-w-0 flex-wrap items-center justify-between gap-1.5">
                <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                  <span
                    className={cn(
                      "inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-[11.5px] font-semibold whitespace-nowrap",
                      item.tone === "coral"
                        ? "bg-coral-soft text-coral-ink"
                        : "bg-primary-soft text-primary",
                    )}
                  >
                    {item.kind === "mention" && <AtSign aria-hidden="true" className="size-3" />}
                    {item.badge}
                  </span>
                  {item.kind === "page" && item.mention && (
                    <span className="inline-flex shrink-0 items-center gap-0.5 rounded-full bg-primary-soft px-2 py-0.5 text-[11px] font-semibold whitespace-nowrap text-primary">
                      <AtSign aria-hidden="true" className="size-2.5" />
                      提醒
                    </span>
                  )}
                </div>

                {countdown ? (
                  <span
                    className={cn(
                      "inline-flex shrink-0 items-center gap-1 text-[11.5px] whitespace-nowrap tabular-nums",
                      countdown.urgent ? "font-semibold text-coral-ink" : "text-faint",
                    )}
                  >
                    <Clock aria-hidden="true" className="size-3" />
                    {countdown.label}
                  </span>
                ) : item.kind === "mention" ? (
                  <button
                    type="button"
                    aria-label="标为已读"
                    title="标为已读"
                    disabled={markingId === item.notif.id}
                    onClick={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      void handleMarkRead(item.notif.id);
                    }}
                    className="hit-44 relative z-10 inline-flex h-6 shrink-0 items-center gap-0.5 rounded-full px-2 text-[11px] font-medium text-faint outline-none transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80 disabled:opacity-50"
                  >
                    <Check className="size-3" />
                    <span>已读</span>
                  </button>
                ) : null}
              </div>

              <div className="min-w-0">
                <Link
                  to={item.href}
                  className="block truncate text-[14px] font-semibold text-foreground outline-none transition-colors group-hover:text-primary after:absolute after:inset-0 after:rounded-[14px] focus-visible:after:ring-[3px] focus-visible:after:ring-ring/80"
                >
                  {itemTitle}
                </Link>
                {(actor || mentionNote) && (
                  <p className="mt-0.5 truncate text-[12px] text-muted-foreground">
                    {actor ? `${actor} @ 你` : "附言"}
                    {mentionNote ? `：「${mentionNote}」` : ""}
                  </p>
                )}
              </div>

              <div className="flex min-w-0 items-center justify-between gap-2 pt-0.5 text-[12px]">
                {showProjectBadge && item.projectName ? (
                  <span className="max-w-[60%] truncate rounded-full bg-muted px-2 py-0.5 text-[11.5px] font-medium text-muted-foreground">
                    {item.projectName}
                  </span>
                ) : (
                  <span className="text-[11.5px] text-faint tabular-nums">{fmtAgo(item.updatedAt, now)}</span>
                )}
                <span className="ml-auto inline-flex shrink-0 items-center gap-1 font-semibold text-primary transition-transform group-hover:translate-x-0.5">
                  {item.cta}
                  <ArrowRight aria-hidden="true" className="size-3.5" />
                </span>
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

export interface CompactDocListProps {
  items: Page[];
  orgSlug: string;
  now: number;
  showProject?: boolean;
  projectNames?: Map<string, string>;
  projectSlugs?: Map<string, string>;
  selectable?: boolean;
  selected?: Set<string>;
  canSelect?: (p: Page) => boolean;
  disabledReason?: string;
  onToggleSelect?: (p: Page) => void;
}

function docStatusChip(p: Page, now: number): { label: string; cls: string } | null {
  if (p.closed_at) {
    return { label: "已归档", cls: "bg-secondary text-muted-foreground" };
  }
  const ts = p.task_stats;
  if (ts) {
    if (ts.my_review > 0) return { label: `待评审 ${ts.my_review}`, cls: "bg-coral-soft text-coral-ink font-semibold" };
    if (ts.my_todo > 0) return { label: `待处理 ${ts.my_todo}`, cls: "bg-coral-soft text-coral-ink font-semibold" };
    if (ts.total > 0 && ts.done === ts.total) return { label: `${ts.done}/${ts.total} 完成`, cls: "bg-mint-soft text-mint-ink font-medium" };
    return { label: `${ts.done}/${ts.total}`, cls: "bg-secondary text-muted-foreground font-medium tabular-nums" };
  }
  if (p.category === "collect") {
    const n = p.respondent_count ?? p.response_count;
    const isVote = p.page_type === "vote";
    const closed = isClosed(p.closes_at, now) || !p.accept_responses;
    if (!closed && !p.my_submitted) {
      return {
        label: isVote ? "等你投票" : "等你填写",
        cls: "bg-coral-soft text-coral-ink font-semibold",
      };
    }
    if (p.my_submitted) {
      return {
        label: isVote ? `你已投 · ${n}票` : (n > 0 ? `已提交 · ${n}份` : "已提交"),
        cls: "bg-mint-soft text-mint-ink font-medium",
      };
    }
    return {
      label: isVote ? `已截止 · ${n}票` : `已截止 · ${n}份`,
      cls: "bg-secondary text-muted-foreground font-medium",
    };
  }
  return null;
}

function CompactDocRow({
  p,
  orgSlug,
  now,
  showProject,
  projectNames,
  projectSlugs,
  selectable,
  isSelected,
  disabledSelect,
  disabledReason,
  onToggleSelect,
}: {
  p: Page;
  orgSlug: string;
  now: number;
  showProject: boolean;
  projectNames?: Map<string, string>;
  projectSlugs?: Map<string, string>;
  selectable: boolean;
  isSelected: boolean;
  disabledSelect: boolean;
  disabledReason: string;
  onToggleSelect?: (p: Page) => void;
}) {
  const tone = toneOf(p.page_type, p.category);
  const typeLabel = DOC_SHORT_LABEL[p.page_type] ?? PAGE_TYPE_LABEL[p.page_type] ?? p.page_type;
  const projectName = showProject ? (p.project_name ?? projectNames?.get(p.project_id)) : undefined;
  const projSlug = p.project_slug ?? projectSlugs?.get(p.project_id);
  const href = pageHref(p.org_slug ?? orgSlug, projSlug, p.id);
  const chip = docStatusChip(p, now);
  const favorited = useIsFavorited(p.id);
  const toggle = () => {
    if (selectable && !disabledSelect) onToggleSelect?.(p);
  };

  return (
    <li
      data-tone={tone}
      title={selectable && disabledSelect ? disabledReason : undefined}
      onClick={selectable ? toggle : undefined}
      className={cn(
        "group relative flex min-h-[48px] flex-col gap-1.5 px-3.5 py-2.5 transition-colors sm:flex-row sm:items-center sm:gap-3 sm:px-4",
        !disabledSelect && "hover:bg-primary-soft/30 dark:hover:bg-white/[0.035]",
        selectable && !disabledSelect && "cursor-pointer",
        isSelected && "bg-primary-soft/55 dark:bg-primary-soft/35",
        selectable && disabledSelect && "cursor-not-allowed opacity-60",
      )}
    >
      {/* 第一行（桌面端左+中主列；手机端顶行：勾选 + 类型色点 + 标题 + 收藏） */}
      <div className="flex min-w-0 flex-1 items-center gap-2.5">
        {selectable && (
          <button
            type="button"
            role="checkbox"
            aria-checked={isSelected}
            aria-label={disabledSelect ? `${p.title}（${disabledReason}）` : `选择 ${p.title}`}
            disabled={disabledSelect}
            title={disabledSelect ? disabledReason : undefined}
            onClick={(e) => {
              e.stopPropagation();
              toggle();
            }}
            className={cn(
              "hit-44 relative z-10 grid size-4.5 shrink-0 place-items-center rounded-[5px] border transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
              disabledSelect
                ? "cursor-not-allowed border-border bg-muted text-muted-foreground opacity-60"
                : isSelected
                  ? "border-primary bg-primary text-primary-foreground"
                  : "border-input-border bg-background hover:border-primary/70",
            )}
          >
            {isSelected && <Check className="size-3" strokeWidth={3} />}
          </button>
        )}

        <i aria-hidden="true" className="size-2 shrink-0 rounded-full bg-tone" />

        <span className="hidden shrink-0 rounded-full bg-tone-f px-2 py-0.5 text-[11.5px] font-medium whitespace-nowrap text-tone-ink sm:inline-flex">
          {typeLabel}
        </span>

        <div className="flex min-w-0 flex-1 items-center gap-2">
          {selectable ? (
            <span className="truncate text-[14px] font-semibold text-foreground">{p.title}</span>
          ) : (
            <Link
              to={href}
              data-vt={p.id}
              viewTransition
              className="truncate text-[14px] font-semibold text-foreground outline-none transition-colors group-hover:text-primary after:absolute after:inset-0 focus-visible:after:ring-[3px] focus-visible:after:ring-inset focus-visible:after:ring-ring/80"
            >
              {p.title}
            </Link>
          )}
          {p.version > 1 && (
            <span className="hidden shrink-0 rounded-full bg-muted px-1.5 py-px text-[11px] font-medium text-faint tabular-nums sm:inline-flex">
              v{p.version}
            </span>
          )}
          {projectName && (
            <span className="hidden max-w-[140px] shrink-0 truncate rounded-full bg-muted px-2 py-0.5 text-[11.5px] font-medium text-muted-foreground sm:inline-flex">
              {projectName}
            </span>
          )}
        </div>

        {/* 手机端收藏按钮放第一行右侧 */}
        {!selectable && (
          <div className="shrink-0 sm:hidden">
            <FavoriteButton pageId={p.id} size="xs" />
          </div>
        )}
      </div>

      {/* 第二行（桌面端右侧状态与元信息列；手机端副信息行） */}
      <div className="flex min-w-0 flex-wrap items-center gap-2 pl-[18px] sm:shrink-0 sm:flex-nowrap sm:gap-3 sm:pl-0">
        <span className="inline-flex shrink-0 rounded-full bg-tone-f px-1.5 py-px text-[11px] font-medium whitespace-nowrap text-tone-ink sm:hidden">
          {typeLabel}
        </span>
        {projectName && (
          <span className="max-w-[120px] truncate rounded-full bg-muted px-1.5 py-px text-[11px] font-medium text-muted-foreground sm:hidden">
            {projectName}
          </span>
        )}
        {chip && (
          <span className={cn("inline-flex shrink-0 items-center rounded-full px-2 py-0.5 text-[11.5px] whitespace-nowrap tabular-nums", chip.cls)}>
            {chip.label}
          </span>
        )}
        {p.generated_by && (
          <span
            title={`由 ${p.generated_by} 生成`}
            className="hidden max-w-[152px] shrink-0 items-center gap-1 truncate text-[12px] text-faint xl:inline-flex"
          >
            <Sparkles aria-hidden="true" className="size-3 shrink-0 text-primary/70" />
            <span className="truncate">{p.generated_by}</span>
          </span>
        )}
        <span
          title={fmtTime(p.updated_at)}
          className="ml-auto shrink-0 text-[12px] whitespace-nowrap text-faint tabular-nums sm:ml-0 sm:w-[70px] sm:text-right"
        >
          {fmtAgo(p.updated_at, now)}
        </span>
        {!selectable && (
          <div className="hidden shrink-0 sm:flex">
            <FavoriteButton
              pageId={p.id}
              size="xs"
              className={
                favorited
                  ? "opacity-100"
                  : "[@media(hover:hover)]:opacity-0 [@media(hover:hover)]:group-hover:opacity-100 [@media(hover:hover)]:group-focus-within:opacity-100 focus-visible:opacity-100"
              }
            />
          </div>
        )}
      </div>
    </li>
  );
}

/** 高密度默认文档列表（1440px 首屏可见 8～10 篇，390px 手机端零横向溢出） */
export function CompactDocList({
  items,
  orgSlug,
  now,
  showProject = false,
  projectNames,
  projectSlugs,
  selectable = false,
  selected,
  canSelect,
  disabledReason = "你没有该页面的管理权限",
  onToggleSelect,
}: CompactDocListProps) {
  return (
    <div className="studio-card overflow-hidden">
      <ul className="divide-y divide-border/70">
        {items.map((p) => {
          const manageable = canSelect ? canSelect(p) : true;
          const isSelected = selectable && manageable && !!selected?.has(p.id);
          return (
            <CompactDocRow
              key={p.id}
              p={p}
              orgSlug={orgSlug}
              now={now}
              showProject={showProject}
              projectNames={projectNames}
              projectSlugs={projectSlugs}
              selectable={selectable}
              isSelected={isSelected}
              disabledSelect={selectable && !manageable}
              disabledReason={disabledReason}
              onToggleSelect={onToggleSelect}
            />
          );
        })}
      </ul>
    </div>
  );
}

/** 紧凑列表加载骨架 */
export function DocListSkeleton({ rows = 8 }: { rows?: number }) {
  return (
    <div className="studio-card overflow-hidden divide-y divide-border/60" role="status" aria-label="加载中">
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="flex h-[48px] items-center gap-3 px-4">
          <Skeleton className="size-2 rounded-full" />
          <Skeleton className="hidden h-5 w-11 rounded-full sm:block" />
          <Skeleton className={cn("h-4 flex-1", i % 3 === 0 ? "max-w-[42%]" : i % 3 === 1 ? "max-w-[58%]" : "max-w-[34%]")} />
          <Skeleton className="h-5 w-16 rounded-full" />
          <Skeleton className="hidden h-4 w-14 sm:block" />
        </div>
      ))}
    </div>
  );
}
