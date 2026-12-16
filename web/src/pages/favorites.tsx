// 个人收藏夹（/favorites）：跨工作区/项目收藏的项目文档、需求与 BUG（仅自己可见），支持范围切换、业务类型分列、关键词搜索与撤销取消收藏
import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { Building2, FolderKanban, Globe, Search, Star, X } from "lucide-react";
import { toast as sonner } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { get, qs } from "../api";
import { setFavorite, useFavoritesVersion } from "../lib/favorites-store";
import { getRememberedProject, moduleHref, pageHref, useOrg, useScope } from "../nav";
import { Link } from "../router";
import type { FavoriteCounts, FavoriteItem, FavoriteKind, FavoriteList } from "../types";
import {
  BUG_SEVERITY_CLS, BUG_SEVERITY_LABEL, BUG_STATUS_CLS, BUG_STATUS_LABEL, CopyKey, Empty, ErrorBox, fmtRel, fmtTime,
  ListSkeleton, MoreButton, Page, PageHeader, PAGE_TABS_LIST, PAGE_TABS_TRIGGER, PAGE_TYPE_LABEL, REDUCED,
  REQ_STATUS_CLS, REQ_STATUS_LABEL, toast, toneOf, ToneIcon, useNow, useSession,
} from "../ui";

type FavScope = "all" | "org" | "project";
type FavKindFilter = "all" | FavoriteKind;

const KIND_TABS: [FavKindFilter, string][] = [
  ["all", "全部"],
  ["doc", "项目文档"],
  ["story", "需求"],
  ["bug", "BUG"],
];

const EMPTY_COUNTS: FavoriteCounts = { all: 0, doc: 0, story: 0, bug: 0 };

export function FavoritesPage() {
  const { me } = useSession();
  const now = useNow();
  const nowDate = useMemo(() => new Date(now), [now]);
  const org = useOrg();
  const { project, projects } = useScope();
  const scopeProject = project ?? (org ? getRememberedProject(org.id, projects) : undefined);

  const [scope, setScope] = useState<FavScope>("all");
  const effectiveScope: FavScope =
    scope === "project" && !scopeProject
      ? (org ? "org" : "all")
      : scope === "org" && !org
        ? "all"
        : scope;

  const [kind, setKind] = useState<FavKindFilter>("all");
  const [searchInput, setSearchInput] = useState("");
  const [debouncedQ, setDebouncedQ] = useState("");

  useEffect(() => {
    const trimmed = searchInput.trim();
    const timer = window.setTimeout(() => setDebouncedQ(trimmed), 250);
    return () => window.clearTimeout(timer);
  }, [searchInput]);

  const queryPath = useMemo(() => {
    const orgId =
      effectiveScope === "org"
        ? org?.id
        : effectiveScope === "project"
          ? scopeProject?.org.id
          : undefined;
    const projectId = effectiveScope === "project" ? scopeProject?.id : undefined;
    return `/me/favorites${qs({
      scope: effectiveScope,
      org_id: orgId,
      project_id: projectId,
      kind,
      q: debouncedQ || undefined,
      limit: 30,
    })}`;
  }, [effectiveScope, org?.id, scopeProject?.id, scopeProject?.org.id, kind, debouncedQ]);

  const [items, setItems] = useState<FavoriteItem[]>([]);
  const [counts, setCounts] = useState<FavoriteCounts | null>(null);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<unknown>();
  const [reloadTick, setReloadTick] = useState(0);

  const favVer = useFavoritesVersion();
  const prevVerRef = useRef(favVer);
  const lastFetchedPathRef = useRef<string | null>(null);
  const suppressVerRef = useRef(0);
  const reqSeqRef = useRef(0);
  const userId = me?.user.id;

  const fetchList = useCallback(
    async (cursor: string | null) => {
      if (!userId) return;
      const reqId = ++reqSeqRef.current;
      const isMore = cursor !== null;
      if (isMore) setLoadingMore(true);
      else setLoading(true);
      setError(undefined);

      try {
        const sep = queryPath.includes("?") ? "&" : "?";
        const url = cursor ? `${queryPath}${sep}cursor=${encodeURIComponent(cursor)}` : queryPath;
        const r = await get<FavoriteList>(url);
        if (reqId !== reqSeqRef.current) return;
        if (!r || typeof r !== "object" || r.user_id !== userId || !Array.isArray(r.items)) return;

        setCounts(r.counts ?? EMPTY_COUNTS);
        setNextCursor(r.next_cursor ?? null);
        setItems((prev) =>
          isMore
            ? [...prev, ...r.items.filter((x) => !prev.some((o) => o.page_id === x.page_id))]
            : r.items,
        );
      } catch (e) {
        if (reqId === reqSeqRef.current) setError(e);
      } finally {
        if (reqId === reqSeqRef.current) {
          if (isMore) setLoadingMore(false);
          else setLoading(false);
        }
      }
    },
    [queryPath, userId],
  );

  useEffect(() => {
    const verChanged = favVer !== prevVerRef.current;
    const pathChanged = lastFetchedPathRef.current !== queryPath;
    if (verChanged) {
      prevVerRef.current = favVer;
      if (!pathChanged && suppressVerRef.current > 0) {
        suppressVerRef.current--;
        return;
      }
    }
    lastFetchedPathRef.current = queryPath;
    void fetchList(null);
  }, [queryPath, reloadTick, favVer, fetchList]);

  const handleLoadMore = () => {
    if (!nextCursor || loading || loadingMore) return;
    void fetchList(nextCursor);
  };

  const handleSearchSubmit = (e: FormEvent) => {
    e.preventDefault();
    setDebouncedQ(searchInput.trim());
  };

  const handleClearSearch = () => {
    setSearchInput("");
    setDebouncedQ("");
  };

  const handleResetFilters = () => {
    setScope("all");
    setKind("all");
    setSearchInput("");
    setDebouncedQ("");
  };

  const handleRemove = async (it: FavoriteItem) => {
    const snapshotItems = items;
    const snapshotCounts = counts;
    const remainingAfterRemove = items.filter((x) => x.page_id !== it.page_id);

    suppressVerRef.current++;
    setItems(remainingAfterRemove);
    setCounts((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        all: Math.max(0, prev.all - 1),
        [it.kind]: Math.max(0, prev[it.kind] - 1),
      };
    });

    const ok = await setFavorite(it.page_id, false);
    if (!ok) {
      suppressVerRef.current = Math.max(0, suppressVerRef.current - 1);
      setItems(snapshotItems);
      setCounts(snapshotCounts);
      return;
    }

    if (remainingAfterRemove.length === 0 && nextCursor) {
      setReloadTick((t) => t + 1);
    }

    sonner(`已取消收藏「${it.page.title}」`, {
      action: {
        label: "撤销",
        onClick: () => {
          void setFavorite(it.page_id, true).then((restored) => {
            if (restored) toast.ok("已恢复收藏");
          });
        },
      },
    });
  };

  const hasFilters = effectiveScope !== "all" || kind !== "all" || !!debouncedQ;

  return (
    <Page className="max-w-none">
      <PageHeader
        title={
          <span className="inline-flex items-center gap-3">
            <span
              aria-hidden="true"
              className="clay-tile grid size-8 shrink-0 place-items-center rounded-[10px] bg-amber-400/15 text-amber-500 dark:bg-amber-400/18 dark:text-amber-400"
            >
              <Star className="size-4.5 fill-amber-400" />
            </span>
            <span>我的收藏</span>
          </span>
        }
        desc="收藏的项目文档、需求与 BUG，仅自己可见"
      />

      {/* 工具区：范围胶囊 + 关键词搜索 + 类型分列 Tab */}
      <div className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div
            role="group"
            aria-label="收藏范围"
            className="flex w-full max-w-full flex-wrap items-center gap-1 rounded-[18px] bg-black/[0.04] p-1 sm:w-fit sm:rounded-full dark:bg-white/[0.06]"
          >
            <button
              type="button"
              aria-pressed={effectiveScope === "all"}
              onClick={() => setScope("all")}
              className={cn(
                "hit-44 inline-flex items-center gap-1.5 rounded-full px-3.5 py-1.5 text-[13px] outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
                !REDUCED && "transition-all",
                REDUCED && "transition-colors",
                effectiveScope === "all"
                  ? "bg-card font-semibold text-foreground shadow-[0_1px_4px_rgb(22_26_51/0.07)]"
                  : "font-medium text-muted-foreground hover:text-foreground",
              )}
            >
              <Globe aria-hidden="true" className="size-3.5 shrink-0 opacity-75" />
              <span>全部</span>
            </button>

            {org && (
              <button
                type="button"
                title={`当前工作区：${org.name}`}
                aria-pressed={effectiveScope === "org"}
                onClick={() => setScope("org")}
                className={cn(
                  "hit-44 inline-flex max-w-full items-center gap-1.5 rounded-full px-3.5 py-1.5 text-[13px] outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
                  !REDUCED && "transition-all",
                  REDUCED && "transition-colors",
                  effectiveScope === "org"
                    ? "bg-card font-semibold text-foreground shadow-[0_1px_4px_rgb(22_26_51/0.07)]"
                    : "font-medium text-muted-foreground hover:text-foreground",
                )}
              >
                <Building2 aria-hidden="true" className="size-3.5 shrink-0 opacity-75" />
                <span className="max-w-[130px] truncate sm:max-w-[180px]">{org.name}</span>
              </button>
            )}

            {scopeProject && (
              <button
                type="button"
                title={`当前项目：${scopeProject.name}`}
                aria-pressed={effectiveScope === "project"}
                onClick={() => setScope("project")}
                className={cn(
                  "hit-44 inline-flex max-w-full items-center gap-1.5 rounded-full px-3.5 py-1.5 text-[13px] outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
                  !REDUCED && "transition-all",
                  REDUCED && "transition-colors",
                  effectiveScope === "project"
                    ? "bg-card font-semibold text-foreground shadow-[0_1px_4px_rgb(22_26_51/0.07)]"
                    : "font-medium text-muted-foreground hover:text-foreground",
                )}
              >
                <FolderKanban aria-hidden="true" className="size-3.5 shrink-0 opacity-75" />
                <span className="max-w-[130px] truncate sm:max-w-[180px]">{scopeProject.name}</span>
              </button>
            )}
          </div>

          <form onSubmit={handleSearchSubmit} role="search" className="relative w-full sm:w-[280px] md:w-[320px]">
            <Search aria-hidden="true" className="pointer-events-none absolute top-1/2 left-3.5 size-4 -translate-y-1/2 text-faint" />
            <Input
              type="text"
              aria-label="搜索收藏"
              placeholder="搜索标题或编号（如 BUG-12、REQ-5）"
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              maxLength={100}
              className="h-9 rounded-full bg-card/85 pr-9 pl-9 text-[13px]"
            />
            {searchInput && (
              <button
                type="button"
                aria-label="清空搜索"
                onClick={handleClearSearch}
                className="hit-44 absolute top-1/2 right-2 grid size-6 -translate-y-1/2 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-accent hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
              >
                <X className="size-3.5" />
              </button>
            )}
          </form>
        </div>

        <Tabs value={kind} onValueChange={(v) => setKind(v as FavKindFilter)}>
          <TabsList className={PAGE_TABS_LIST}>
            {KIND_TABS.map(([k, label]) => {
              const n = counts?.[k];
              return (
                <TabsTrigger key={k} value={k} className={PAGE_TABS_TRIGGER}>
                  <span>{label}</span>
                  {n !== undefined && (
                    <span className="ml-1.5 rounded-full bg-secondary px-1.5 text-[12px] text-muted-foreground tabular-nums">
                      {n}
                    </span>
                  )}
                </TabsTrigger>
              );
            })}
          </TabsList>
        </Tabs>
      </div>

      <ErrorBox error={error} />

      {loading && items.length === 0 ? (
        <ListSkeleton rows={4} />
      ) : !loading && !error && items.length === 0 ? (
        hasFilters ? (
          <Empty icon={<Search />} title="没有符合条件的收藏">
            <div className="grid gap-3 pt-1">
              <span>当前筛选或搜索条件下暂无收藏条目。</span>
              <div>
                <Button type="button" size="sm" variant="outline" onClick={handleResetFilters}>
                  重置筛选
                </Button>
              </div>
            </div>
          </Empty>
        ) : (
          <Empty icon={<Star />} title="还没有收藏任何内容">
            <div className="grid gap-3 pt-1">
              <span>去项目文档、需求管理或 BUG 与反馈页点亮星标，即可把重要内容收进个人收藏夹。</span>
              <div className="flex flex-wrap justify-center gap-2">
                <Button size="sm" variant="outline" asChild>
                  <Link to={moduleHref("/board", scopeProject, "", org)}>项目文档</Link>
                </Button>
                <Button size="sm" variant="outline" asChild>
                  <Link to={moduleHref("/stories", scopeProject, "", org)}>需求管理</Link>
                </Button>
                <Button size="sm" variant="outline" asChild>
                  <Link to={moduleHref("/bugs", scopeProject, "", org)}>BUG 与反馈</Link>
                </Button>
              </div>
            </div>
          </Empty>
        )
      ) : (
        <div className="grid gap-4">
          <ul className="grid gap-3" data-favorites-list="">
            {items.map((it) => (
              <FavoriteRow key={it.page_id} item={it} now={nowDate} onRemove={handleRemove} />
            ))}
          </ul>
          <MoreButton p={{ hasMore: !!nextCursor, loading: loadingMore, more: handleLoadMore }} />
        </div>
      )}
    </Page>
  );
}

function FavoriteRow({
  item,
  now,
  onRemove,
}: {
  item: FavoriteItem;
  now: Date;
  onRemove: (it: FavoriteItem) => void;
}) {
  const p = item.page;
  const r = p.story;
  const tone = toneOf(p.page_type, p.category);

  return (
    <li
      data-favorite-row={item.page_id}
      data-favorite-kind={item.kind}
      className={cn(
        "studio-card flex items-start justify-between gap-3 px-5 py-4 max-sm:px-4",
        !REDUCED && "studio-float",
      )}
    >
      <div className="flex min-w-0 flex-1 flex-col gap-2">
        {/* 业务类型视觉标识行 */}
        <div className="flex min-w-0 flex-wrap items-center gap-1.5 text-[12px]">
          {item.kind === "doc" && (
            <>
              <ToneIcon tone={tone} className="size-6 rounded-[8px] bg-tone-f text-tone [&_svg]:size-3.5" />
              <span
                data-tone={tone}
                className="inline-flex items-center rounded-full bg-tone-f px-2 py-px font-medium whitespace-nowrap text-tone-ink"
              >
                {PAGE_TYPE_LABEL[p.page_type] ?? p.page_type}
              </span>
              {p.closed_at && (
                <span className="inline-flex rounded-full bg-secondary/80 px-2 py-px font-medium whitespace-nowrap text-muted-foreground">
                  已关闭
                </span>
              )}
            </>
          )}

          {item.kind === "story" && (
            <>
              {r ? (
                <CopyKey
                  k={r.code}
                  data-tone="task"
                  className="rounded-[6px] bg-tone-f px-1.5 py-0.5 font-bold text-tone-ink hover:text-tone-ink"
                />
              ) : (
                <span className="inline-flex rounded-full bg-secondary px-2 py-px font-medium whitespace-nowrap text-muted-foreground">
                  需求
                </span>
              )}
              {r?.type?.name && (
                <span className="inline-flex rounded-full bg-secondary px-2 py-px font-medium whitespace-nowrap text-muted-foreground">
                  {r.type.name}
                </span>
              )}
              {r?.stage && (
                <span
                  data-tone="task"
                  className="inline-flex rounded-full bg-tone-f px-2 py-px font-medium whitespace-nowrap text-tone-ink"
                >
                  {r.stage.name}
                </span>
              )}
              {r && (
                <span className={cn("inline-flex rounded-full px-2 py-px font-medium whitespace-nowrap", REQ_STATUS_CLS[r.status])}>
                  {REQ_STATUS_LABEL[r.status]}
                </span>
              )}
              {r?.priority && (
                <span
                  className={cn(
                    "inline-flex rounded-full px-2 py-px font-medium whitespace-nowrap",
                    r.priority === "P0" ? "bg-coral-soft text-coral-ink" : "bg-secondary text-foreground",
                  )}
                >
                  {r.priority}
                </span>
              )}
              {p.closed_at && (
                <span className="inline-flex rounded-full bg-secondary/80 px-2 py-px font-medium whitespace-nowrap text-muted-foreground">
                  已关闭
                </span>
              )}
            </>
          )}

          {item.kind === "bug" && (
            <>
              {r ? (
                <CopyKey
                  k={r.code}
                  className="rounded-[6px] bg-coral-soft px-1.5 py-0.5 font-bold text-coral-ink hover:text-coral-ink"
                />
              ) : (
                <span className="inline-flex rounded-full bg-coral-soft px-2 py-px font-medium whitespace-nowrap text-coral-ink">
                  BUG
                </span>
              )}
              {r?.severity && (
                <span className={cn("inline-flex rounded-full px-2 py-px font-medium whitespace-nowrap", BUG_SEVERITY_CLS[r.severity])}>
                  {BUG_SEVERITY_LABEL[r.severity]}
                </span>
              )}
              {r?.bug_status && (
                <span className={cn("inline-flex rounded-full px-2 py-px font-medium whitespace-nowrap", BUG_STATUS_CLS[r.bug_status])}>
                  {BUG_STATUS_LABEL[r.bug_status]}
                </span>
              )}
              {p.closed_at && r?.bug_status !== "closed" && (
                <span className="inline-flex rounded-full bg-secondary/80 px-2 py-px font-medium whitespace-nowrap text-muted-foreground">
                  已关闭
                </span>
              )}
            </>
          )}
        </div>

        {/* 标题直达 /:org/:project/:pageId */}
        <Link
          to={pageHref(item.org.slug, item.project.slug, item.page_id)}
          viewTransition
          data-vt={p.id}
          className="w-fit max-w-full text-[16px] leading-snug font-semibold text-foreground underline-offset-4 transition-colors [overflow-wrap:anywhere] hover:text-primary hover:underline outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80"
        >
          {p.title}
        </Link>

        {/* 文档摘要预览 */}
        {item.kind === "doc" && p.summary && (
          <p className="line-clamp-2 text-[13px] leading-relaxed text-muted-foreground [overflow-wrap:anywhere]">
            {p.summary}
          </p>
        )}

        {/* 所属工作区 / 项目 + 收藏时间 + 更新时间 */}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] text-faint">
          <span className="inline-flex max-w-full items-center rounded-full bg-secondary/80 px-2 py-0.5 text-[11.5px] font-medium text-muted-foreground">
            <span className="truncate">
              {item.org.name} / {item.project.name}
            </span>
          </span>
          <span className="whitespace-nowrap tabular-nums" title={`收藏于 ${fmtTime(item.favorited_at)}`}>
            收藏于 {fmtRel(item.favorited_at, now)}
          </span>
          <span className="whitespace-nowrap tabular-nums" title={`更新于 ${fmtTime(p.updated_at)}`}>
            更新于 {fmtRel(p.updated_at, now)}
          </span>
        </div>
      </div>

      {/* 右侧一键取消收藏 */}
      <Tooltip>
        <TooltipTrigger asChild>
          <button
            type="button"
            aria-label={`取消收藏 ${p.title}`}
            onClick={() => void onRemove(item)}
            className={cn(
              "hit-44 inline-flex h-8 shrink-0 cursor-pointer items-center gap-1.5 rounded-full border border-transparent px-2.5 text-xs font-medium text-muted-foreground outline-none hover:border-border hover:bg-accent/70 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80 max-sm:w-8 max-sm:justify-center max-sm:px-0",
              !REDUCED && "transition-[color,background-color,border-color,transform] duration-150 active:scale-[.97]",
              REDUCED && "transition-colors",
            )}
          >
            <Star aria-hidden="true" className="size-4 shrink-0 fill-amber-400 text-amber-500 dark:fill-amber-400 dark:text-amber-400" />
            <span className="max-sm:hidden">取消收藏</span>
          </button>
        </TooltipTrigger>
        <TooltipContent>取消收藏</TooltipContent>
      </Tooltip>
    </li>
  );
}
