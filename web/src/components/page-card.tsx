// 页面卡片（策展画廊卡片）：水彩软圆章、精简状态胶囊、艺术化内容预览（投票结果条 / 参与进度 / 任务进度 / 杂志大数字 / 线框托盘 / 摘要）与轻声落款
import { useEffect, useState, type ReactNode } from "react";
import { Check, Sparkles } from "lucide-react";
import { get } from "../api";
import { cn } from "@/lib/utils";
import { Link } from "../router";
import { pageHref, useOrg, useScope } from "../nav";
import { picked, specLabels, type SpecLabels } from "../data";
import { CopyKey, fmtDue, fmtRel, isClosed, PAGE_TYPE_LABEL, TONE_ICON, toneOf, type Tone } from "../ui";
import { FavoriteButton } from "./favorite-button";
import { useIsFavorited } from "../lib/favorites-store";
import { reqAssignees, reqChip, unit, verb } from "../lib/todo";
import type { Page, PageView, Response } from "../types";

// ---------- 卡片 ----------
function Chip({ children, className }: { children: ReactNode; className?: string }) {
  return <span className={cn("shrink-0 rounded-full px-2.5 py-0.5 text-[11.5px] font-medium whitespace-nowrap", className)}>{children}</span>;
}

export interface CardProps {
  p: Page;
  todo: boolean;
  project?: string;
  now: number;
  lazy: boolean;
  featured?: boolean;
  selectable?: boolean;
  selected?: boolean;
  disabledSelect?: boolean;
  disabledReason?: string;
  onToggleSelect?: (p: Page) => void;
}

export function Card({
  p,
  todo,
  project,
  now,
  lazy,
  featured = false,
  selectable = false,
  selected = false,
  disabledSelect = false,
  disabledReason,
  onToggleSelect,
}: CardProps) {
  const tone = toneOf(p.page_type, p.category);
  const Icon = TONE_ICON[tone];
  const closed = isClosed(p.closes_at, now);
  const n = p.respondent_count ?? p.response_count;
  const collect = p.category === "collect";
  const v = tone === "vote" ? "投" : "填";
  const ts = p.task_stats;
  const rq = p.story;
  const favorited = useIsFavorited(p.id);
  const orgSlug = useOrg()?.slug;
  const { project: scopedProject, projects } = useScope();
  const projectSlug = projects.find((x) => x.id === p.project_id)?.slug ?? scopedProject?.slug;
  const chip = p.closed_at ? <Chip className="bg-secondary/80 text-muted-foreground">已关闭</Chip>
    : rq ? <Chip className={todo ? "bg-coral-soft text-coral-ink" : rq.status === "done" ? "bg-mint-soft text-mint-ink" : "bg-secondary/80 text-muted-foreground"}>{reqChip(p)}</Chip>
    : ts ? (ts.my_review ? <Chip className="bg-coral-soft text-coral-ink">待你评审 {ts.my_review} 项</Chip>
      : ts.my_todo ? <Chip className="bg-coral-soft text-coral-ink">你有 {ts.my_todo} 项待办</Chip>
      : ts.total && ts.done === ts.total ? <Chip className="bg-mint-soft text-mint-ink">已全部完成</Chip> : null)
    : todo ? <Chip className="bg-coral-soft text-coral-ink">等你{tone === "vote" ? "投票" : "填写"}</Chip>
    : p.my_submitted ? <Chip className="bg-mint-soft text-mint-ink">你已{v}</Chip>
    : collect && (closed || !p.accept_responses) ? <Chip className="bg-secondary/80 text-muted-foreground">已截止</Chip>
    : null;
  const right = rq ? `${rq.code}${rq.priority ? ` · ${rq.priority}` : ""}` : ts ? `${ts.done} / ${ts.total} 项` : collect
    ? p.closes_at ? (closed ? `${fmtDue(p.closes_at, new Date(now))} 已截止` : `${n} ${unit(p)}，${fmtDue(p.closes_at, new Date(now))} 截止`) : `${n} ${unit(p)}`
    : null;
  const reason = disabledReason ?? "你没有该页面的管理权限";
  const isSelected = selectable && !disabledSelect && selected;
  const interactive = !(selectable && disabledSelect);
  const toggle = () => {
    if (selectable && !disabledSelect) onToggleSelect?.(p);
  };

  const body = (
    <>
      <div className="flex min-w-0 items-center gap-2.5">
        {selectable && (
          <button
            type="button"
            role="checkbox"
            aria-checked={isSelected}
            aria-label={disabledSelect ? `${p.title}（${reason}）` : `选择 ${p.title}`}
            disabled={disabledSelect}
            title={disabledSelect ? reason : undefined}
            onClick={(e) => {
              e.stopPropagation();
              toggle();
            }}
            className={cn(
              "hit-44 relative z-10 grid size-5 shrink-0 place-items-center rounded-[6px] border transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
              disabledSelect
                ? "cursor-not-allowed border-border bg-muted text-muted-foreground opacity-60"
                : isSelected
                  ? "border-primary bg-primary text-primary-foreground"
                  : "border-input-border bg-background hover:border-primary/70",
            )}
          >
            {isSelected && <Check className="size-3.5" strokeWidth={3} />}
          </button>
        )}
        <span aria-hidden="true" className="grid size-7 shrink-0 place-items-center rounded-full bg-tone-f text-tone">
          <Icon className="size-3.5 stroke-[1.9]" />
        </span>
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="truncate text-[12.5px] font-medium text-tone-ink">{PAGE_TYPE_LABEL[p.page_type]}</span>
          {project && <span className="truncate text-[12px] text-faint">· {project}</span>}
        </div>
        {(chip || !selectable) && (
          <div className="ml-auto flex shrink-0 items-center gap-1.5">
            {chip}
            {!selectable && (
              <FavoriteButton
                pageId={p.id}
                size="sm"
                className={
                  favorited
                    ? "opacity-100"
                    : "[@media(hover:hover)]:opacity-0 [@media(hover:hover)]:group-hover:opacity-100 [@media(hover:hover)]:group-focus-within:opacity-100 focus-visible:opacity-100"
                }
              />
            )}
          </div>
        )}
      </div>

      <h3 className={cn("font-semibold tracking-[-0.01em] text-foreground", featured ? "text-[19px] sm:text-[21px] leading-[1.35]" : "text-[16px] leading-[1.42]")}>
        {selectable ? (
          <span className="tile-title line-clamp-2 w-fit max-w-full">{p.title}</span>
        ) : (
          <Link
            to={pageHref(p.org_slug ?? orgSlug, p.project_slug ?? projectSlug, p.id)}
            data-vt={p.id}
            viewTransition
            className={cn(
              "tile-title line-clamp-2 w-fit max-w-full transition-colors group-hover:text-primary outline-none after:absolute after:inset-0 focus-visible:after:ring-[3px] focus-visible:after:ring-ring/80",
              featured ? "after:rounded-[20px]" : "after:rounded-[22px]",
            )}
          >
            {p.title}
          </Link>
        )}
      </h3>

      {rq ? (
        <div className="grid gap-1.5 text-[12.5px] text-muted-foreground" aria-label="需求信息">
          <span className="truncate">指派：{reqAssignees(p)}</span>
          {rq.due_at && <span className="truncate text-faint">期望 {fmtDue(rq.due_at, new Date(now))} 完成</span>}
          {p.summary && <p className={cn("mt-0.5 text-[13px] leading-relaxed text-muted-foreground", featured ? "line-clamp-3" : "line-clamp-2")}>{p.summary}</p>}
        </div>
      ) : (
        <Preview p={p} n={n} tone={tone} lazy={lazy} featured={featured} />
      )}

      <div className="mt-auto flex min-w-0 items-center gap-3 pt-1 text-[12px] text-faint">
        <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
          {p.generated_by ? (
            <span title={`由 ${p.generated_by} 生成`} className="inline-flex min-w-0 items-center gap-1.5">
              <Sparkles className="size-3 shrink-0 text-primary/70" />
              <span className="truncate">{p.generated_by}</span>
            </span>
          ) : (
            <span className="truncate">
              {p.created_by.display_name} · {fmtRel(p.updated_at, new Date(now))}
            </span>
          )}
        </span>
        {right && <span className="ml-auto shrink-0 tabular-nums">{rq ? <><CopyKey k={rq.code} />{rq.priority && ` · ${rq.priority}`}</> : right}</span>}
      </div>
    </>
  );

  return (
    <article
      data-tone={tone}
      title={selectable && disabledSelect ? reason : undefined}
      onClick={selectable ? toggle : undefined}
      className={cn(
        "tile group relative h-full",
        featured ? "bezel-shell p-1.5" : "studio-card flex flex-col gap-3.5 p-5 sm:min-h-[212px] sm:p-6",
        interactive && "studio-float",
        selectable && !disabledSelect && "cursor-pointer",
        isSelected && "ring-2 ring-primary",
        selectable && disabledSelect && "cursor-not-allowed opacity-60",
      )}
    >
      {featured ? <div className="bezel-core relative flex h-full flex-col gap-4 p-6 sm:p-7">{body}</div> : body}
    </article>
  );
}

/** 卡片内容预览：投票结果条 / 参与进度、杂志大数字、流程与架构缩略、摘要或目录 */
function Preview({ p, n, tone, lazy, featured }: { p: Page; n: number; tone: Tone; lazy: boolean; featured?: boolean }) {
  const [x, setX] = useState<Extra | null>(null);
  useEffect(() => {
    if (!lazy) return;
    let live = true;
    loadExtra(p).then((e) => live && setX(e));
    return () => void (live = false);
  }, [lazy, p]);
  if (p.category === "collect") {
    if (x?.tally) {
      const max = Math.max(1, ...x.tally.map((t) => t[1]));
      return (
        <div className="grid gap-1.5" aria-label="当前结果">
          {x.tally.map(([label, c], i) => (
            <div key={label} className="grid grid-cols-[76px_1fr_28px] items-center gap-2.5 text-[12px] text-muted-foreground">
              <span className="truncate">{label}</span>
              <span className="h-1.5 overflow-hidden rounded-full bg-black/[0.05] dark:bg-white/[0.07]">
                <span className={cn("bar-grow block h-full rounded-full", i ? "bg-primary/45" : "bg-primary")} style={{ width: `${(c / max) * 100}%` }} />
              </span>
              <span className="text-right tabular-nums">{c}</span>
            </div>
          ))}
        </div>
      );
    }
    const total = p.eligible_count ?? 0;
    return (
      <div className="grid gap-2 text-[12.5px] text-muted-foreground">
        <div className="flex justify-between gap-2 tabular-nums">
          <span>{total ? `${n} / ${total} 人已${verb(p)}` : `${n} ${unit(p) === "票" ? "人已投" : "份提交"}`}</span>
          {x?.questions.length ? <span className="truncate text-faint">{x.questions.length} 个问题</span> : null}
        </div>
        {total > 0 && (
          <span className="h-1.5 overflow-hidden rounded-full bg-black/[0.05] dark:bg-white/[0.07]">
            <span className="bar-grow block h-full rounded-full bg-primary" style={{ width: `${Math.min(1, n / total) * 100}%` }} />
          </span>
        )}
      </div>
    );
  }
  if (p.task_stats) {
    const { total, done, in_review } = p.task_stats;
    return (
      <div className="grid gap-2 text-[12.5px] text-muted-foreground" aria-label="任务进度">
        <div className="flex justify-between gap-2 tabular-nums">
          <span>{done} / {total} 项已完成</span>
          {in_review > 0 && <span className="shrink-0 text-faint">{in_review} 项待评审</span>}
        </div>
        <span className="h-1.5 overflow-hidden rounded-full bg-black/[0.05] dark:bg-white/[0.07]">
          <span className="bar-grow block h-full rounded-full bg-mint" style={{ width: `${total ? (done / total) * 100 : 0}%` }} />
        </span>
        {p.summary && <p className={cn("text-[13px] leading-relaxed text-muted-foreground", featured ? "line-clamp-3" : "line-clamp-2")}>{p.summary}</p>}
      </div>
    );
  }
  if (tone === "flow" || tone === "arch") {
    return (
      <div className="grid gap-2">
        <div className="rounded-[14px] bg-tone-f/45 p-3">
          <Wireframe tone={tone} featured={featured} />
        </div>
        {p.summary && <p className={cn("text-[12.5px] leading-relaxed text-muted-foreground", featured ? "line-clamp-2" : "line-clamp-1")}>{p.summary}</p>}
      </div>
    );
  }
  if (p.highlights?.length) {
    return (
      <div className="grid gap-2.5">
        <div className={cn("grid grid-cols-3 pt-0.5", featured ? "gap-5" : "gap-3")}>
          {p.highlights.slice(0, 3).map((h, i) => (
            <div key={i} className="min-w-0">
              <b className={cn("block truncate leading-tight font-semibold tracking-tight text-foreground tabular-nums", featured ? "text-[26px]" : "text-[22px]")}>{h.value}</b>
              <small className="mt-1 block truncate text-[11.5px] text-faint">{h.label}</small>
            </div>
          ))}
        </div>
        {featured && p.summary && <p className="line-clamp-2 text-[13px] leading-relaxed text-muted-foreground">{p.summary}</p>}
      </div>
    );
  }
  if (p.summary) {
    const lines = p.summary.split(/\n+/).map((s) => s.trim()).filter(Boolean);
    return lines.length > 1
      ? <div className="grid gap-1 text-[12.5px] leading-relaxed text-muted-foreground">{lines.slice(0, featured ? 4 : 3).map((l, i) => <span key={i} className="truncate">{l}</span>)}</div>
      : <p className={cn("text-[13px] leading-relaxed text-muted-foreground", featured ? "line-clamp-4" : "line-clamp-3")}>{p.summary}</p>;
  }
  return null;
}

/** 流程图/架构图的通用示意线框（不解析真实图） */
function Wireframe({ tone, featured }: { tone: "flow" | "arch"; featured?: boolean }) {
  const g = { fill: "var(--card)", stroke: "var(--tone)", strokeOpacity: 0.55, strokeWidth: 1.15 };
  const line = { fill: "none", stroke: "var(--tone)", strokeOpacity: 0.3, strokeWidth: 1.15 };
  const cls = featured ? "h-[72px] w-full" : "h-14 w-full";
  return tone === "flow" ? (
    <svg viewBox="0 0 260 64" aria-hidden="true" className={cls}>
      <g {...g}>
        <rect x="4" y="22" width="44" height="20" rx="6" />
        <rect x="74" y="6" width="44" height="20" rx="6" />
        <rect x="74" y="38" width="44" height="20" rx="6" />
        <rect x="144" y="22" width="44" height="20" rx="6" />
        <rect x="212" y="22" width="44" height="20" rx="10" fill="var(--tone)" fillOpacity={0.18} />
      </g>
      <path {...line} d="M48 32h12v-16h14M60 32v16h14M118 16h12v16h14M118 48h12V32M188 32h24" />
    </svg>
  ) : (
    <svg viewBox="0 0 260 64" aria-hidden="true" className={cls}>
      <g {...g}>
        <rect x="70" y="2" width="120" height="16" rx="5" />
        <rect x="10" y="26" width="72" height="16" rx="5" />
        <rect x="94" y="26" width="72" height="16" rx="5" />
        <rect x="178" y="26" width="72" height="16" rx="5" />
      </g>
      <rect x="10" y="48" width="240" height="14" rx="5" fill="var(--card)" fillOpacity={0.75} stroke="var(--tone)" strokeOpacity={0.28} strokeWidth="1.15" />
      <path {...line} d="M130 18v8M46 18v8h168v-8M46 42v6M130 42v6M214 42v6" />
    </svg>
  );
}

// ---------- 卡片补充数据：结果条（第一个选项字段的计数）与问题数 ----------
type Extra = { labels: SpecLabels | null; tally: [string, number][] | null; names: string[]; questions: string[] };
const extraCache = new Map<string, Promise<Extra>>();

/** 懒加载待办格的补充数据（最多 4 格）：view 取 OpenUI 原文解析标签；结果对我可见时取当前版本的提交做迷你结果条与已交头像。取不到就不显示 */
function loadExtra(p: Page): Promise<Extra> {
  const key = `${p.id}:${p.version}:${p.response_count}`;
  let pr = extraCache.get(key);
  if (!pr) {
    pr = (async () => {
      const v = await get<PageView>(`/pages/${p.id}/view`);
      const labels = v.content.kind === "openui" ? specLabels(v.content.spec) : null;
      const questions = labels ? Object.values(labels.fields).slice(0, 6) : [];
      let rows: Response[] = [];
      if (v.can_manage) rows = (await get<{ responses: Response[] }>(`/pages/${p.id}/responses?since=0&limit=500`)).responses;
      else if (v.can_view_results) rows = await sseOnce(p.id);
      rows = rows.filter((r) => r.page_version === p.version);
      const names = [...new Set(rows.map((r) => (r.respondent.type === "user" ? r.respondent.display_name : r.respondent.nickname)))].slice(0, 5);
      const tally = labels && rows.length ? tallyFirst(labels, rows) : null;
      // 第一个选项字段没人选过（多为表单里的可选题）：不显示结果条，改显示问题标签
      return { labels, tally: tally?.some((t) => t[1] > 0) ? tally : null, names, questions };
    })().catch(() => ({ labels: null, tally: null, names: [], questions: [] }));
    extraCache.set(key, pr);
  }
  return pr;
}

/** 非管理者只能走 SSE 拿结果：连上后历史提交立即补发，1s 后关闭。
 *  ponytail: 用补发窗口代替分页拉取；需要实时更新迷你条时改成常连并共享连接 */
function sseOnce(id: string): Promise<Response[]> {
  return new Promise((done) => {
    const rows: Response[] = [];
    const es = new EventSource(`/api/pages/${id}/responses/stream?since=0`);
    const finish = () => (es.close(), done(rows));
    const t = setTimeout(finish, 4000);
    es.onopen = () => (clearTimeout(t), setTimeout(finish, 1000));
    es.onerror = () => (clearTimeout(t), finish());
    es.addEventListener("response", (ev) => rows.push(JSON.parse((ev as MessageEvent).data)));
  });
}

/** 第一个有选项标签的字段（单选/下拉/多选）的计数，按票数降序取前三 */
function tallyFirst(labels: SpecLabels, rows: Response[]): [string, number][] | null {
  const field = Object.keys(labels.options)[0];
  if (!field) return null;
  const opts = labels.options[field];
  const counts = new Map(Object.values(opts).map((l) => [l, 0]));
  for (const r of rows) {
    const vals = r.data?.values && typeof r.data.values === "object" ? (r.data.values as Record<string, unknown>) : r.data;
    for (const k of picked(vals?.[field])) if (opts[k]) counts.set(opts[k], (counts.get(opts[k]) ?? 0) + 1);
  }
  return [...counts].sort((a, b) => b[1] - a[1]).slice(0, 3);
}
