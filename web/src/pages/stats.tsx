// 数据统计页 /stats?tab=me|sys：「个人」只算我自己，「系统」是当前组织里我能看到的全部项目。
// 数据：GET /api/me/stats（同工作台；个人传 user_id = 自己）+ GET /api/me/stats/detail（分布类数据，scope = me | org），契约见 docs/api.md。
// 布局沿用工作台仪表盘的组件（KPI 方块、细柱图、进度榜、排行榜、表格视图、导出 CSV）；筛选写在地址栏（tab、range、bucket，项目沿用 ?project=）。
import { useMemo, type ReactNode } from "react";
import { get, qs } from "../api";
import { cn } from "@/lib/utils";
import { Link, navigate, setQuery, useQuery } from "../router";
import { BUG_SEVERITY_LABEL, ErrorBox, PAGE_TYPE_LABEL, useLoad, useSession } from "../ui";
import { Skeleton } from "@/components/ui/skeleton";
import { DashCard, HBars, Heatmap, RankRow, StackBars, ThinBars, type BarSeries, type TableData } from "../components/dash-charts";
import { moduleHref, pageHref, STATS_PATH, useOrg, useScope } from "../nav";
import { AVA, Backlog, BUCKETS, bucketLabel, bucketTip, DEFAULT_BUCKET, Delta, Empty, ExportButton, FilterSelect, Kpi, pct, Ranks, RANGES, signed, TZ } from "./workbench";
import type { BugStatusCounts, Stats, StatsBucket, StatsDetail, StatsRange, StoryStatusCounts } from "../types";

type Tab = "me" | "sys";

const ENTITY: BarSeries[] = [{ name: "页面", color: "var(--dash-1)" }, { name: "需求", color: "var(--dash-2)" }, { name: "Bug", color: "var(--dash-3)" }];
/** 状态堆叠条四段（相邻对 dataviz 校验亮暗都通过，见 design-system.md） */
const SEG = ["var(--dash-st0)", "var(--dash-1)", "var(--dash-2)", "var(--dash-3)"];
const STORY_SEGS: BarSeries[] = ["进行中", "已完成", "已搁置", "已驳回"].map((name, i) => ({ name, color: SEG[i] }));
const BUG_SEGS: BarSeries[] = ["未处理", "处理中", "已修复", "已关闭"].map((name, i) => ({ name, color: SEG[i] }));
const storyGroups = (c?: StoryStatusCounts) => (c ? [c.active, c.done, c.on_hold, c.rejected] : [0, 0, 0, 0]);
const bugGroups = (c?: BugStatusCounts) => (c ? [c.open, c.in_progress, c.fixed, c.closed] : [0, 0, 0, 0]);
const LEAD = ["< 3 天", "3–7 天", "7–14 天", "14–30 天", "≥ 30 天"];
const AGE: Record<string, string> = { lt7: "< 7 天", "7_14": "7–14 天", "14_30": "14–30 天", "30_90": "30–90 天", gt90: "≥ 90 天" };
const SEV_COLOR: Record<string, string> = { critical: "var(--dash-sev0)", major: "var(--dash-sev1)", normal: "var(--dash-sev2)", minor: "var(--dash-sev3)" };
const days1 = (v: number | null) => (v === null ? "—" : `${v} 天`);
const delta = (a: number | null | undefined, b: number | null | undefined) => (a !== null && a !== undefined && b ? Math.round(((a - b) / b) * 100) : null);
const sum = (a: number[]) => a.reduce((x, y) => x + y, 0);

export function StatsPage() {
  const org = useOrg();
  const { me } = useSession();
  const { project, projects } = useScope();
  const tab: Tab = useQuery("tab") === "sys" ? "sys" : "me";
  const qr = useQuery("range") as StatsRange | null;
  const range: StatsRange = RANGES.some(([v]) => v === qr) ? qr! : "30d";
  const qb = useQuery("bucket") as StatsBucket | null;
  const bucket: StatsBucket = range === "all" ? "month" : BUCKETS.some(([v]) => v === qb) ? qb! : DEFAULT_BUCKET[range];
  const pid = project?.id;
  const uid = tab === "me" ? me?.user.id : undefined;
  const stats = useLoad(
    () => (org ? get<Stats>(`/me/stats${qs({ range, bucket, org_id: org.id, project_id: pid, user_id: uid, tz: TZ })}`) : Promise.resolve(null)),
    [org?.id, range, bucket, pid, uid],
  );
  const detail = useLoad(
    () => (org ? get<StatsDetail>(`/me/stats/detail${qs({ scope: tab === "me" ? "me" : "org", range, org_id: org.id, project_id: pid, tz: TZ })}`) : Promise.resolve(null)),
    [org?.id, range, pid, tab],
  );
  // 换 Tab / 筛选后旧数据先不显示，避免个人与系统的数混在一起
  const s = stats.loading ? null : stats.data, d = detail.loading ? null : detail.data;
  const tables = useMemo(() => (s && d ? (tab === "me" ? meTables(s, d) : sysTables(s, d, projects)) : null), [s, d, tab, projects]);
  const keep = qs({ tab: tab === "sys" ? "sys" : null, range: qr, bucket: qb }).slice(1);
  const bucketSel = (
    <select aria-label="按日 / 周 / 月" value={bucket} disabled={range === "all"} onChange={(e) => setQuery("bucket", e.target.value)}
      className="cursor-pointer rounded-[6px] bg-transparent text-[13px] font-semibold text-primary outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80 disabled:cursor-default">
      {BUCKETS.filter(([v]) => range !== "all" || v === "month").map(([v, l]) => <option key={v} value={v}>{l}</option>)}
    </select>
  );

  return (
    <div className="grid gap-[18px] max-sm:gap-3">
      <header className="flex flex-wrap items-center gap-x-4 gap-y-2 border-b pb-4">
        <h1 className="text-[28px] leading-tight font-semibold tracking-[-0.01em] max-sm:text-[22px]">数据统计</h1>
        <div role="tablist" aria-label="统计范围" className="inline-flex gap-0.5 rounded-[11px] bg-muted p-[3px] max-sm:order-3">
          {([["me", "个人"], ["sys", "系统"]] as [Tab, string][]).map(([v, l]) => (
            <button key={v} type="button" role="tab" aria-selected={tab === v} onClick={() => setQuery("tab", v === "me" ? null : v)}
              className="rounded-[8px] px-4 py-1.5 text-[14px] font-medium text-muted-foreground outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80 aria-selected:bg-card aria-selected:text-foreground aria-selected:shadow-sm">
              {l}
            </button>
          ))}
        </div>
        <ExportButton tables={tables} name={`数据统计-${tab === "me" ? "个人" : "系统"}-${RANGES.find(([v]) => v === range)![1]}`} />
      </header>
      <div className="grid grid-cols-2 gap-4 max-sm:grid-cols-1 max-sm:gap-2">
        <FilterSelect label="时间范围" value={range} options={RANGES} onChange={(v) => (setQuery("bucket", null), setQuery("range", v === "30d" ? null : v))} />
        <FilterSelect label="项目" value={pid ?? ""} options={[["", "全部"], ...projects.map((p) => [p.id, p.name] as [string, string])]}
          onChange={(v) => navigate(moduleHref(STATS_PATH, projects.find((p) => p.id === v) ?? null, keep, org))} />
      </div>
      <p className="-mt-1.5 text-[12.5px] text-faint">
        {tab === "me" ? "只算我自己：我发布、我提、我负责、我报告或指派给我的。"
          : `${org?.name ?? ""} · 只统计你有权限看到的${project ? `「${project.name}」` : ` ${projects.length} 个项目`}；组织成员都能看。`}
      </p>
      {stats.error || detail.error
        ? <><ErrorBox error={stats.error} /><ErrorBox error={detail.error} /></>
        : tab === "me" ? <Mine s={s} d={d} tables={tables} bucketSel={bucketSel} /> : <Sys s={s} d={d} tables={tables} bucketSel={bucketSel} />}
    </div>
  );
}

// ---------------------------------------------------------------- 共用

const Sec = ({ title, note }: { title: string; note: string }) => (
  <div className="mt-2 -mb-1 flex items-baseline gap-2.5 max-sm:mt-1"><h2 className="text-[18px] font-semibold">{title}</h2><small className="text-[12.5px] text-faint">{note}</small></div>
);
const Grid = ({ cols, children }: { cols: string; children: ReactNode }) => <div className={cn("grid gap-[18px] max-sm:gap-3", cols)}>{children}</div>;
const Facts = ({ items }: { items: [ReactNode, string][] }) => (
  <div className="mt-3 grid grid-cols-3 gap-2.5 max-sm:gap-1.5">
    {items.map(([v, l]) => <div key={l} className="rounded-[12px] bg-secondary px-3 py-2.5 max-sm:px-2"><b className="block text-[20px] font-semibold tabular-nums max-sm:text-[17px]">{v}</b><span className="text-[12px] text-muted-foreground">{l}</span></div>)}
  </div>
);
const Skel = ({ h = 220 }: { h?: number }) => <Skeleton className="mt-3 rounded-[12px]" style={{ height: h }} />;
const KpiSkel = ({ n }: { n: number }) => <>{Array.from({ length: n }, (_, i) => <Skeleton key={i} className="h-[168px] rounded-[18px] max-sm:h-[120px]" />)}</>;
const kpiGrid = "grid gap-4 max-xl:grid-cols-3 max-sm:grid-cols-2 max-sm:gap-2.5";

/** 本期天数（活跃天数的分母）；全部时间只看最近 84 天 */
function periodDays(r: StatsDetail["range"]) {
  if (!r.from) return 84;
  return Math.max(1, Math.round((Date.parse(r.to) - Date.parse(r.from)) / 864e5));
}
const pctDelta = (n: number | null, label = "较上一期") => (n === null ? null : <>{label} <Delta n={n} good={n > 0}>{signed(n, "%")}</Delta></>);
const daysDelta = (a: number | null, b: number | null) => {
  if (a === null || b === null) return null;
  const n = Math.round((a - b) * 10) / 10;
  return <Delta n={n} good={n < 0}>{n < 0 ? `快 ${-n} 天` : n > 0 ? `慢 ${n} 天` : "持平"}</Delta>;
};
const typeRows = (d: StatsDetail) => [...d.pages.by_type].sort((a, b) => b.n - a.n).map((t) => ({ name: PAGE_TYPE_LABEL[t.type] ?? t.type, value: t.n, color: "var(--dash-1)" }));

// ---------------------------------------------------------------- 个人

function Mine({ s, d, tables, bucketSel }: { s: Stats | null | undefined; d: StatsDetail | null | undefined; tables: Record<string, TableData> | null; bucketSel: ReactNode }) {
  const t = tables ?? {};
  const k = s?.kpi;
  return (
    <>
      <div className={cn(kpiGrid, "grid-cols-6")}>
        {!s || !d || !k ? <KpiSkel n={6} /> : <>
          <Kpi label="我发布的页面" value={k.pages} sub={pctDelta(delta(k.pages, k.pages_prev)) ?? (s.range.range === "all" ? "全部时间" : "上一期没有页面")} />
          <Kpi label="收到的回复" value={d.pages.responses}
            sub={<>{d.pages.responders !== null && `来自 ${d.pages.responders} 人`}{d.pages.responders !== null && delta(d.pages.responses, d.pages.responses_prev) !== null && "，"}{pctDelta(delta(d.pages.responses, d.pages.responses_prev), "较上一期")}</>} />
          <Kpi label="投票参与" value={d.pages.vote ? <>{d.pages.vote.joined}<small className="text-[18px] font-medium text-faint">/{d.pages.vote.visible}</small></> : "—"}
            sub={d.pages.vote?.visible ? `参与率 ${pct(d.pages.vote.joined / d.pages.vote.visible)}（本期能投的投票里）` : "本期没有能投的投票"} />
          <Kpi label="需求平均交付" value={days1(k.story_lead_days)}
            sub={<>我负责完成 {k.story_done} 个{daysDelta(k.story_lead_days, k.story_lead_days_prev) && <>，{daysDelta(k.story_lead_days, k.story_lead_days_prev)}</>}</>} />
          <Kpi label="Bug 平均修复" value={days1(d.bugs.fix_days_avg)}
            sub={<>我修复 {k.bug_closed} 个{daysDelta(d.bugs.fix_days_avg, d.bugs.fix_days_avg_prev) && <>，{daysDelta(d.bugs.fix_days_avg, d.bugs.fix_days_avg_prev)}</>}</>} />
          <Kpi label="活跃天数" value={d.activity ? <>{d.activity.active_days}<small className="text-[18px] font-medium text-faint">/{periodDays(d.range)}</small></> : "—"}
            sub={s.range.range === "all" ? "最近 84 天里有动作的日子" : "有发布、回复或改状态的日子"} />
        </>}
      </div>

      <Sec title="页面" note="我发布的，不含需求页" />
      <Grid cols="grid-cols-2 max-lg:grid-cols-1">
        <DashCard title="按类型" note={k ? `本期 ${k.pages} 个` : undefined} table={t.页面类型}>
          {d ? <HBars rows={typeRows(d)} /> : <Skel />}
        </DashCard>
        <DashCard title="按时间" note="我发布的页面" table={t.页面趋势} actions={bucketSel}>
          {s && d ? <>
            <ThinBars labels={s.series.map((x) => bucketLabel(x.bucket, s.range.bucket))} tips={s.series.map((x) => bucketTip(x.bucket, s.range.bucket))}
              data={s.series.map((x) => [x.pages])} series={[ENTITY[0]]} height={190} maxBar={12} aria="我发布的页面数，按时间" />
            <Facts items={[
              [d.pages.responders ?? "—", "本期回复我的人"],
              [d.pages.by_type.filter((x) => x.type === "general" || x.type === "vote").reduce((a, x) => a + x.n, 0), "本期新建的收集 / 投票页"],
              [d.pages.zero_response_pages, "其中还没有回复的"],
            ]} />
          </> : <Skel />}
        </DashCard>
      </Grid>

      <Sec title="需求" note="状态为现在的；交付时长只算我负责、本期完成的" />
      <Grid cols="grid-cols-[minmax(0,1.35fr)_minmax(0,1fr)] max-lg:grid-cols-1">
        <DashCard title="按状态" note={d ? `我提的 ${sum(storyGroups(d.stories.by_status.created))} · 我负责的 ${sum(storyGroups(d.stories.by_status.owned))}` : undefined} table={t.需求状态}>
          {d ? <StackBars segs={STORY_SEGS} rows={[
            { name: "我提的需求", values: storyGroups(d.stories.by_status.created) },
            { name: "我负责的需求", values: storyGroups(d.stories.by_status.owned), note: "认领或直接指派给我" },
          ]} /> : <Skel h={140} />}
        </DashCard>
        <DashCard title="交付时长" note={d ? `完成 ${sum(d.stories.lead_hist)} 个；中位 ${days1(d.stories.lead_days_p50)}` : undefined} table={t.交付时长}>
          {d ? <ThinBars labels={LEAD} tips={LEAD} data={d.stories.lead_hist.map((n) => [n])} series={[{ name: "需求", color: "var(--dash-2)" }]} height={180} maxBar={12} aria="交付时长分布" /> : <Skel h={180} />}
        </DashCard>
      </Grid>

      <Sec title="Bug" note="状态为现在的；严重程度为现在指派给我的" />
      <Grid cols="grid-cols-[minmax(0,1.35fr)_minmax(0,1fr)] max-lg:grid-cols-1">
        <DashCard title="按状态" note={d ? `我报告的 ${sum(bugGroups(d.bugs.by_status.reported))} · 指派给我的 ${sum(bugGroups(d.bugs.by_status.assigned))}` : undefined} table={t.Bug状态}>
          {d ? <StackBars segs={BUG_SEGS} rows={[
            { name: "我报告的 Bug", values: bugGroups(d.bugs.by_status.reported) },
            { name: "指派给我的 Bug", values: bugGroups(d.bugs.by_status.assigned) },
          ]} /> : <Skel h={140} />}
        </DashCard>
        <DashCard title="按严重程度" note="括号内为仍未解决" table={t.严重程度}>
          {d ? <>
            <HBars rows={d.bugs.by_severity.map((x) => ({ name: `${BUG_SEVERITY_LABEL[x.severity]}（${x.open}）`, value: x.n, color: SEV_COLOR[x.severity] }))} />
            <Facts items={[
              [days1(d.bugs.fix_days_avg), `平均修复（中位 ${days1(d.bugs.fix_days_p50)}）`],
              [d.bugs.external.new, "本期外部反馈（MCP / API）"],
              [d.bugs.external.handled, "外部反馈已处理"],
            ]} />
          </> : <Skel />}
        </DashCard>
      </Grid>

      <Sec title="活跃趋势" note="固定看最近 84 天，不随时间范围变" />
      <DashCard title="每天的动作" note="发布页面、提交回复、认领或改需求、新建或改 Bug、提交或评审任务" table={t.活跃}>
        {d?.activity ? <Heatmap days={d.activity.days} /> : <Skel h={230} />}
      </DashCard>
    </>
  );
}

// ---------------------------------------------------------------- 系统

function Sys({ s, d, tables, bucketSel }: { s: Stats | null | undefined; d: StatsDetail | null | undefined; tables: Record<string, TableData> | null; bucketSel: ReactNode }) {
  const t = tables ?? {};
  const org = useOrg();
  const { project, projects } = useScope();
  const projIndex = (id: string) => Math.max(0, projects.findIndex((p) => p.id === id));
  const k = s?.kpi;
  const name = (id: string) => s?.by_project.find((p) => p.id === id)?.name ?? projects.find((p) => p.id === id)?.name ?? "";
  return (
    <>
      <div className={cn(kpiGrid, "grid-cols-5")}>
        {!s || !d || !k ? <KpiSkel n={5} /> : <>
          <Kpi label="页面" value={d.pages.total.toLocaleString()} spark={s.series.map((x) => x.pages)}
            sub={<>本期新增 {k.pages}{delta(k.pages, k.pages_prev) !== null && <>，{pctDelta(delta(k.pages, k.pages_prev), "")}</>}</>} />
          <Kpi label="需求" value={d.stories.total.toLocaleString()} spark={s.series.map((x) => x.stories)} sub={`未关闭 ${k.story_open}，本期完成 ${k.story_done}`} />
          <Kpi label="Bug" value={d.bugs.total.toLocaleString()} spark={s.series.map((x) => x.bugs)}
            sub={<>未解决 {k.bug_open}，<Delta n={k.bugs_open_end - k.bugs_open_start} good={k.bugs_open_end < k.bugs_open_start}>期初 {k.bugs_open_start}</Delta></>} />
          <Kpi label="成员" value={d.org?.members ?? "—"}
            sub={d.org?.active_members === null || !d.org ? "全部时间" : `本期活跃 ${d.org.active_members}（${pct(d.org.members ? d.org.active_members / d.org.members : null)}）`} />
          <Kpi label="项目" value={d.org?.projects ?? "—"} sub={d.org ? `群组 ${d.org.groups}（项目群组 ${d.org.project_groups}）` : undefined} />
        </>}
      </div>

      <Sec title="趋势与分布" note="只统计你能看到的项目" />
      <Grid cols="grid-cols-[minmax(0,1.35fr)_minmax(0,1fr)] max-lg:grid-cols-1">
        <DashCard title="新增趋势" note="新增的页面、需求、Bug" table={t.新增趋势} actions={bucketSel}>
          {s ? <ThinBars labels={s.series.map((x) => bucketLabel(x.bucket, s.range.bucket))} tips={s.series.map((x) => bucketTip(x.bucket, s.range.bucket))}
            data={s.series.map((x) => [x.pages, x.stories, x.bugs])} series={ENTITY} /> : <Skel h={280} />}
        </DashCard>
        <DashCard title="页面类型" note={k ? `本期 ${k.pages} 个，不含需求页` : undefined} table={t.页面类型}>
          {d ? <HBars rows={typeRows(d)} /> : <Skel />}
        </DashCard>
      </Grid>
      <Grid cols="grid-cols-3 max-xl:grid-cols-2 max-lg:grid-cols-1">
        <DashCard title="需求状态" note={d ? `全部 ${d.stories.total}，现在` : undefined} table={t.需求状态}>
          {d && k ? <StackBars segs={STORY_SEGS} rows={[{ name: "全部需求", values: storyGroups(d.stories.by_status.all), note: `本期完成率 ${pct(k.story_done_rate)}` }]} /> : <Skel h={100} />}
        </DashCard>
        <DashCard title="Bug 状态" note={d ? `全部 ${d.bugs.total}，现在` : undefined} table={t.Bug状态}>
          {d && k ? <StackBars segs={BUG_SEGS} rows={[
            { name: "全部 Bug", values: bugGroups(d.bugs.by_status.all), note: `本期关闭率 ${pct(k.bug_close_rate)}` },
            { name: "其中外部反馈", values: bugGroups(d.bugs.by_status.external), note: `本期新增 ${d.bugs.external.new}，已处理 ${d.bugs.external.handled}` },
          ]} /> : <Skel h={160} />}
        </DashCard>
        <DashCard title="未解决 Bug 严重程度" note={d ? `${sum(d.bugs.by_severity.map((x) => x.open))} 个` : undefined} table={t.严重程度}>
          {d ? <HBars rows={d.bugs.by_severity.map((x) => ({ name: BUG_SEVERITY_LABEL[x.severity], value: x.open, color: SEV_COLOR[x.severity] }))} /> : <Skel h={140} />}
        </DashCard>
      </Grid>

      <Sec title="按项目" note="页面、成员为现在的总数；完成、关闭为本期" />
      <DashCard title="项目对比" note="完成率 = 本期完成 ÷（本期完成 + 现在未完成）" table={t.项目对比}>
        {s && d ? <ProjectTable s={s} d={d} color={(id) => AVA[projIndex(id) % AVA.length]} /> : <Skel h={200} />}
      </DashCard>

      <Sec title="排行" note="本期，较上一期升降" />
      <Grid cols="grid-cols-2 max-lg:grid-cols-1">
        <DashCard title="成员排行" note="处理 Bug + 2 × 交付需求" table={t.成员排行}>
          <Ranks empty="本期还没有人完成 Bug 或需求" rows={s?.people.slice(0, 10).map((p, i) => (
            <RankRow key={p.user.id} mark={p.user.name.slice(0, 1)} color={AVA[i % AVA.length]} name={p.user.name} rank={p.rank} prev={p.rank_prev}
              sub={`处理 Bug ${p.bugs_closed}，交付需求 ${p.stories_done}，完成率 ${pct(p.done_rate)}`} />
          ))} />
        </DashCard>
        <DashCard title="群组排行" note="按人均" table={t.群组排行}>
          <Ranks empty="本期还没有群组完成 Bug 或需求" rows={s?.groups.slice(0, 10).map((g, i) => (
            <RankRow key={g.group.id} square mark={g.group.name.slice(0, 1)} color={AVA[(i + 3) % AVA.length]} name={g.group.name} rank={g.rank} prev={g.rank_prev}
              sub={`${g.member_count} 人，人均 ${g.score_per_member} 分，处理 Bug ${g.bugs_closed}，交付需求 ${g.stories_done}，完成率 ${pct(g.done_rate)}`} />
          ))} />
        </DashCard>
      </Grid>

      <Sec title="积压" note="未关闭需求 + 未解决 Bug，现在" />
      <Grid cols="grid-cols-3 max-xl:grid-cols-2 max-lg:grid-cols-1">
        <DashCard title="积压时长" note="从创建到现在" table={t.积压时长}>
          {d?.backlog ? <ThinBars labels={d.backlog.age.map((x) => AGE[x.bucket])} tips={d.backlog.age.map((x) => AGE[x.bucket])}
            data={d.backlog.age.map((x) => [x.stories, x.bugs])} series={ENTITY.slice(1)} height={200} aria="积压按等待时长" /> : <Skel h={200} />}
        </DashCard>
        <DashCard title="积压最多" note="占全部积压" table={t.积压最多}>
          <Backlog s={s} color={(id) => AVA[projIndex(id) % AVA.length]} />
        </DashCard>
        <DashCard title="等得最久" note="前 5 项" table={t.等得最久}>
          {!d?.backlog ? <Skel h={200} /> : !d.backlog.oldest.length ? <Empty>没有积压</Empty> : (
            <ul className="mt-1">
              {d.backlog.oldest.map((x) => {
                const projSlug = x.project_slug ?? projects.find((p) => p.id === x.project_id)?.slug ?? s?.by_project.find((p) => p.id === x.project_id)?.slug ?? project?.slug;
                return (
                <li key={x.id} className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-2.5 border-t py-2.5 text-[13px] first:border-t-0">
                  <span className="font-semibold text-muted-foreground tabular-nums">{x.kind === "bug" ? "BUG" : "STORY"}-{x.no}</span>
                  <Link to={pageHref(org?.slug, projSlug, x.id)} className="min-w-0 hover:underline">
                    <span className="block truncate">
                      {x.severity && <span className="mr-1.5 rounded-[5px] bg-coral-soft px-1.5 text-[11px] font-semibold text-coral-ink">{BUG_SEVERITY_LABEL[x.severity]}</span>}{x.title}
                    </span>
                    <small className="block truncate text-[12px] text-faint">{name(x.project_id)}</small>
                  </Link>
                  <b className="font-semibold text-coral-ink tabular-nums">{Math.floor(x.age_days)} 天</b>
                </li>
                );
              })}
            </ul>
          )}
        </DashCard>
      </Grid>
    </>
  );
}

function ProjectTable({ s, d, color }: { s: Stats; d: StatsDetail; color: (id: string) => string }) {
  if (!s.by_project.length) return <Empty>当前范围里没有项目</Empty>;
  const extra = new Map(d.by_project.map((p) => [p.id, p]));
  const head = ["项目", "页面", "需求未关闭", "需求完成", "Bug 未解决", "Bug 关闭", "完成率", "成员"];
  return (
    <div className="mt-2 overflow-x-auto">
      <table className="w-full border-collapse text-[13px] tabular-nums">
        <thead><tr>{head.map((h, i) => <th key={h} className={cn("border-b px-2 py-2 text-[12px] font-medium whitespace-nowrap text-faint", i ? "text-right" : "text-left")}>{h}</th>)}</tr></thead>
        <tbody>
          {s.by_project.map((p) => {
            const x = extra.get(p.id);
            return (
              <tr key={p.id}>
                <td className="border-b px-2 py-2.5"><span className="flex items-center gap-2 font-semibold whitespace-nowrap"><i aria-hidden="true" className="size-2.5 rounded-[3px]" style={{ background: color(p.id) }} />{p.name}</span></td>
                {[x?.pages ?? "—", p.stories_open, p.stories_done, p.bugs_open, p.bugs_closed].map((v, i) => <td key={i} className="border-b px-2 py-2.5 text-right">{v}</td>)}
                <td className="border-b px-2 py-2.5 text-right whitespace-nowrap">
                  <span aria-hidden="true" className="mr-2 inline-block h-2 w-[90px] overflow-hidden rounded-full bg-[var(--dash-good-track)] align-middle max-sm:w-12">
                    <i className="block h-full rounded-full" style={{ width: `${(p.done_rate ?? 0) * 100}%`, background: "linear-gradient(90deg, var(--dash-good-a), var(--dash-good-b))" }} />
                  </span>{pct(p.done_rate)}
                </td>
                <td className="border-b px-2 py-2.5 text-right">{x?.members ?? "—"}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

// ---------------------------------------------------------------- 表格视图与导出

function meTables(s: Stats, d: StatsDetail): Record<string, TableData> {
  const k = s.kpi;
  return {
    指标: {
      head: ["指标", "本期", "上一期"],
      rows: [
        ["我发布的页面", k.pages, k.pages_prev ?? "—"],
        ["收到的回复", d.pages.responses, d.pages.responses_prev ?? "—"],
        ["回复人数", d.pages.responders ?? "—", "—"],
        ["投票参与（参与 / 能投）", d.pages.vote ? `${d.pages.vote.joined} / ${d.pages.vote.visible}` : "—", "—"],
        ["需求平均交付（天）", k.story_lead_days ?? "—", k.story_lead_days_prev ?? "—"],
        ["Bug 平均修复（天）", d.bugs.fix_days_avg ?? "—", d.bugs.fix_days_avg_prev ?? "—"],
        ["活跃天数", d.activity?.active_days ?? "—", "—"],
      ],
    },
    页面类型: { head: ["类型", "本期", "上一期"], rows: d.pages.by_type.map((x) => [PAGE_TYPE_LABEL[x.type] ?? x.type, x.n, x.n_prev ?? "—"]) },
    页面趋势: { head: ["时间", "我发布的页面"], rows: s.series.map((x) => [bucketTip(x.bucket, s.range.bucket), x.pages]) },
    需求状态: { head: ["", ...STORY_SEGS.map((x) => x.name)], rows: [["我提的", ...storyGroups(d.stories.by_status.created)], ["我负责的", ...storyGroups(d.stories.by_status.owned)]] },
    交付时长: { head: ["交付时长", "需求数"], rows: LEAD.map((l, i) => [l, d.stories.lead_hist[i]]) },
    Bug状态: { head: ["", ...BUG_SEGS.map((x) => x.name)], rows: [["我报告的", ...bugGroups(d.bugs.by_status.reported)], ["指派给我的", ...bugGroups(d.bugs.by_status.assigned)]] },
    严重程度: { head: ["严重程度", "指派给我的", "其中未解决"], rows: d.bugs.by_severity.map((x) => [BUG_SEVERITY_LABEL[x.severity], x.n, x.open]) },
    活跃: { head: ["日期", "动作数"], rows: (d.activity?.days ?? []).map((x) => [x.date, x.n]) },
  };
}

function sysTables(s: Stats, d: StatsDetail, projects: { id: string; name: string }[]): Record<string, TableData> {
  const k = s.kpi, extra = new Map(d.by_project.map((p) => [p.id, p]));
  const pname = (id: string) => s.by_project.find((p) => p.id === id)?.name ?? projects.find((p) => p.id === id)?.name ?? id;
  return {
    指标: {
      head: ["指标", "值"],
      rows: [
        ["页面总数", d.pages.total], ["本期新增页面", k.pages], ["需求总数", d.stories.total], ["未关闭需求", k.story_open], ["本期完成需求", k.story_done],
        ["Bug 总数", d.bugs.total], ["未解决 Bug（期初 → 现在）", `${k.bugs_open_start} → ${k.bugs_open_end}`],
        ["成员", d.org?.members ?? "—"], ["本期活跃成员", d.org?.active_members ?? "—"], ["项目", d.org?.projects ?? "—"], ["群组（项目群组）", d.org ? `${d.org.groups}（${d.org.project_groups}）` : "—"],
      ],
    },
    新增趋势: { head: ["时间", "页面", "需求", "Bug"], rows: s.series.map((x) => [bucketTip(x.bucket, s.range.bucket), x.pages, x.stories, x.bugs]) },
    页面类型: { head: ["类型", "本期", "上一期"], rows: d.pages.by_type.map((x) => [PAGE_TYPE_LABEL[x.type] ?? x.type, x.n, x.n_prev ?? "—"]) },
    需求状态: { head: ["", ...STORY_SEGS.map((x) => x.name)], rows: [["全部需求", ...storyGroups(d.stories.by_status.all)]] },
    Bug状态: { head: ["", ...BUG_SEGS.map((x) => x.name)], rows: [["全部 Bug", ...bugGroups(d.bugs.by_status.all)], ["外部反馈", ...bugGroups(d.bugs.by_status.external)]] },
    严重程度: { head: ["严重程度", "全部", "未解决"], rows: d.bugs.by_severity.map((x) => [BUG_SEVERITY_LABEL[x.severity], x.n, x.open]) },
    项目对比: {
      head: ["项目", "页面", "需求未关闭", "需求完成", "Bug 未解决", "Bug 关闭", "完成率", "成员"],
      rows: s.by_project.map((p) => [p.name, extra.get(p.id)?.pages ?? "—", p.stories_open, p.stories_done, p.bugs_open, p.bugs_closed, pct(p.done_rate), extra.get(p.id)?.members ?? "—"]),
    },
    成员排行: { head: ["名次", "成员", "处理 Bug", "交付需求", "未完成", "完成率", "上一期名次"], rows: s.people.map((p) => [p.rank, p.user.name, p.bugs_closed, p.stories_done, p.open, pct(p.done_rate), p.rank_prev ?? "—"]) },
    群组排行: { head: ["名次", "群组", "人数", "处理 Bug", "交付需求", "人均分", "完成率", "上一期名次"], rows: s.groups.map((g) => [g.rank, g.group.name, g.member_count, g.bugs_closed, g.stories_done, g.score_per_member, pct(g.done_rate), g.rank_prev ?? "—"]) },
    积压时长: { head: ["等待时长", "需求", "Bug"], rows: (d.backlog?.age ?? []).map((x) => [AGE[x.bucket], x.stories, x.bugs]) },
    积压最多: { head: ["项目", "未关闭需求", "未解决 Bug"], rows: [...s.by_project].sort((a, b) => b.stories_open + b.bugs_open - (a.stories_open + a.bugs_open)).map((p) => [p.name, p.stories_open, p.bugs_open]) },
    等得最久: { head: ["编号", "标题", "项目", "已等待（天）"], rows: (d.backlog?.oldest ?? []).map((x) => [`${x.kind === "bug" ? "BUG" : "STORY"}-${x.no}`, x.title, pname(x.project_id), Math.floor(x.age_days)]) },
  };
}
