// 工作台仪表盘的图形小件（dataviz 规范：细柱 + 浅色底轨、2px 线 + 10% 面积、末端点 2px 表面环、实线细网格、不用双轴；
// 每块都能切到表格视图，悬停提示用文本节点，不拼 HTML）
import { useEffect, useRef, useState, type ReactNode } from "react";
import { cn } from "@/lib/utils";

/** 表格视图的数据 */
export type TableData = { head: string[]; rows: (string | number)[][] };

/** 仪表盘卡片：标题、小字说明、右上「表格」切换；表格视图是图形的无障碍兜底 */
export function DashCard({ title, note, table, actions, children, className }: {
  title: string; note?: ReactNode; table?: TableData; actions?: ReactNode; children: ReactNode; className?: string;
}) {
  const [tbl, setTbl] = useState(false);
  return (
    <section aria-label={title} className={cn("flex min-w-0 flex-col rounded-[18px] border bg-card px-5 py-4 max-sm:px-3.5", className)}>
      <div className="flex min-w-0 items-center gap-2">
        <h2 className="shrink-0 text-[15px] font-semibold tracking-normal text-muted-foreground">{title}</h2>
        {note && <small className="min-w-0 truncate text-[12px] text-faint">{note}</small>}
        <span className="ml-auto flex shrink-0 items-center gap-2">
          {actions}
          {table && (
            <button type="button" aria-pressed={tbl} onClick={() => setTbl((v) => !v)}
              className="rounded-[8px] border px-2 py-0.5 text-[12px] text-muted-foreground outline-none hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80">
              {tbl ? "图表" : "表格"}
            </button>
          )}
        </span>
      </div>
      {tbl && table ? <DataTable t={table} /> : children}
    </section>
  );
}

export function DataTable({ t }: { t: TableData }) {
  return (
    <div className="mt-2 max-h-[300px] overflow-auto">
      <table className="w-full border-collapse text-[12.5px] tabular-nums">
        <thead><tr>{t.head.map((h, i) => <th key={i} className={cn("border-b px-2 py-1.5 font-medium text-faint", i ? "text-right" : "text-left")}>{h}</th>)}</tr></thead>
        <tbody>{t.rows.map((r, i) => <tr key={i}>{r.map((c, j) => <td key={j} className={cn("border-b px-2 py-1.5", j ? "text-right" : "text-left")}>{c}</td>)}</tr>)}</tbody>
      </table>
    </div>
  );
}

function useWidth<T extends HTMLElement>() {
  const ref = useRef<T>(null);
  const [w, setW] = useState(0);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => setW(Math.round(e.contentRect.width)));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, w] as const;
}

const niceMax = (v: number) => {
  const p = Math.pow(10, Math.floor(Math.log10(v || 1)));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= v) return m * p;
  return 10 * p;
};

/** 小折线：2px 平滑线 + 10% 面积淡色，末端点带 2px 表面环；按容器宽度绘制（点不变形）；null 沿用前一个值 */
export function Spark({ values, className }: { values: (number | null)[]; className?: string }) {
  const [ref, w] = useWidth<HTMLDivElement>();
  const vals = values.map((v, i) => v ?? values.slice(0, i).reverse().find((x) => x !== null) ?? 0) as number[];
  const h = 40, n = vals.length;
  let body: ReactNode = null;
  if (w > 0 && n >= 2) {
    const max = Math.max(...vals), min = Math.min(...vals);
    const X = (i: number) => 4 + (i * (w - 10)) / (n - 1), Y = (v: number) => h - 6 - ((v - min) / (max - min || 1)) * (h - 14);
    const pts = vals.map((v, i) => [X(i), Y(v)]);
    let d = `M${pts[0][0]},${pts[0][1]}`;
    for (let i = 1; i < n; i++) {
      const [x0, y0] = pts[i - 1], [x1, y1] = pts[i], cx = (x0 + x1) / 2;
      d += ` C${cx},${y0} ${cx},${y1} ${x1},${y1}`;
    }
    const [lx, ly] = pts[n - 1];
    body = (
      <svg width={w} height={h} aria-hidden="true" className="block overflow-visible">
        <path d={`${d} L${lx},${h} L${pts[0][0]},${h}Z`} fill="var(--dash-wash)" />
        <path d={d} fill="none" stroke="var(--primary)" strokeWidth="2" strokeLinecap="round" />
        <circle cx={lx} cy={ly} r="4" fill="var(--primary)" stroke="var(--card)" strokeWidth="2" />
      </svg>
    );
  }
  return <div ref={ref} className={cn("h-10", className)}>{body}</div>;
}

export type BarSeries = { name: string; color: string };

/** 活动柱状图：每期几根细圆角柱并排，每根带同宽浅色底轨，柱间 2px 表面间隙；按容器宽度绘制，字号不随缩放变化。
 *  只有一个系列时不画图例（标题已经说明），柱子可以更宽（maxBar） */
export function ThinBars({ labels, tips, data, series, height = 250, maxBar = 6, aria }: {
  labels: string[]; tips: string[]; data: number[][]; series: BarSeries[]; height?: number; maxBar?: number; aria?: string;
}) {
  const [ref, W] = useWidth<HTMLDivElement>();
  const [hover, setHover] = useState<{ i: number; x: number; y: number } | null>(null);
  const n = data.length, k = series.length, L = 34, B = 24, T = 8, H = height;
  const max = niceMax(Math.max(1, ...data.flat()));
  const band = n ? (W - L) / n : 0, gap = 2;
  const bw = Math.max(2, Math.min(maxBar, (band - 10 - gap * (k - 1)) / k));
  const Y = (v: number) => T + (H - T - B) * (1 - v / max);
  const every = Math.max(1, Math.ceil(n / Math.max(1, Math.floor((W - L) / 44))));
  return (
    <div ref={ref} className="relative mt-3" onMouseLeave={() => setHover(null)}>
      {W > 0 && (
        <svg width={W} height={H} role="img" aria-label={aria ?? `${series.map((s) => s.name).join("、")}的新增，共 ${n} 期`} className="block overflow-visible">
          {[0, 0.25, 0.5, 0.75, 1].map((f) => <line key={f} x1={L} x2={W} y1={Y(max * f)} y2={Y(max * f)} stroke="var(--dash-grid)" strokeWidth="1" />)}
          {[0, 0.5, 1].map((f) => <text key={f} x={L - 8} y={Y(max * f) + 4} textAnchor="end" className="fill-faint text-[11px]">{max * f}</text>)}
          {data.map((vals, i) => {
            const gx = L + i * band + (band - (k * bw + (k - 1) * gap)) / 2;
            return (
              <g key={i}>
                {vals.map((v, j) => {
                  const x = gx + j * (bw + gap);
                  return (
                    <g key={j}>
                      <rect x={x} y={Y(max)} width={bw} height={Y(0) - Y(max)} rx={bw / 2} fill="var(--dash-track)" />
                      {v > 0 && <rect x={x} y={Y(v)} width={bw} height={Math.max(bw, Y(0) - Y(v))} rx={bw / 2} fill={series[j].color} />}
                    </g>
                  );
                })}
                <rect x={L + i * band} y={T} width={band} height={H - T - B} fill="transparent"
                  onMouseMove={(e) => setHover({ i, x: e.nativeEvent.offsetX, y: e.nativeEvent.offsetY })} />
                {i % every === every - 1 || every === 1 ? <text x={L + i * band + band / 2} y={H - 4} textAnchor="middle" className="fill-faint text-[11px]">{labels[i]}</text> : null}
              </g>
            );
          })}
        </svg>
      )}
      {hover && (
        <div role="tooltip" className="pointer-events-none absolute z-10 min-w-[130px] rounded-[10px] border bg-popover px-2.5 py-2 text-[12px] shadow-pop"
          style={{ left: Math.min(hover.x + 12, Math.max(0, W - 150)), top: Math.max(0, hover.y - 10) }}>
          <div className="text-faint">{tips[hover.i]}</div>
          {series.map((s, j) => (
            <div key={s.name} className="flex items-center gap-1.5">
              <i className="h-0.5 w-3 rounded-[1px]" style={{ background: s.color }} />
              <span>{s.name}</span>
              <b className="ml-auto pl-3 tabular-nums">{data[hover.i][j]}</b>
            </div>
          ))}
        </div>
      )}
      {k > 1 && <Legend series={series} />}
    </div>
  );
}

export const Legend = ({ series }: { series: BarSeries[] }) => (
  <div className="mt-2 flex flex-wrap gap-x-3.5 gap-y-1 text-[12px] text-muted-foreground">
    {series.map((s) => <span key={s.name} className="inline-flex items-center gap-1.5"><i className="size-2.5 rounded-[3px]" style={{ background: s.color }} />{s.name}</span>)}
  </div>
);

/** 横向细条：单系列（或序数逐行一色），数值写在右侧；悬停用原生 title */
export function HBars({ rows }: { rows: { name: string; value: number; color: string }[] }) {
  const max = Math.max(1, ...rows.map((r) => r.value));
  return (
    <div className="mt-2">
      {rows.map((r) => (
        <div key={r.name} title={`${r.name}：${r.value}`} className="grid grid-cols-[84px_minmax(0,1fr)_44px] items-center gap-2.5 py-1.5 text-[13px] max-sm:grid-cols-[68px_minmax(0,1fr)_36px]">
          <span className="truncate text-muted-foreground">{r.name}</span>
          <span role="img" aria-label={`${r.name} ${r.value}`} className="h-2 overflow-hidden rounded-full bg-[var(--dash-track)]">
            <i className="block h-full rounded-full" style={{ width: `${(r.value / max) * 100}%`, background: r.color }} />
          </span>
          <b className="text-right font-semibold tabular-nums">{r.value}</b>
        </div>
      ))}
    </div>
  );
}

/** 100% 堆叠条：段间 2px 表面间隙、两端圆角，段下直接写数（占比 < 8% 的不写，悬停与表格可看）；下方一条图例 */
export function StackBars({ rows, segs }: { rows: { name: string; values: number[]; note?: ReactNode }[]; segs: BarSeries[] }) {
  return (
    <div className="mt-2">
      {rows.map((r) => {
        const t = r.values.reduce((a, b) => a + b, 0);
        const parts = r.values.map((v, i) => [v, i] as const).filter(([v]) => v > 0);
        return (
          <div key={r.name} className="py-2" title={segs.map((s, i) => `${s.name} ${r.values[i]}`).join("，")}>
            <div className="mb-1.5 flex items-baseline gap-2 text-[13.5px]">
              <b className="font-semibold">{r.name}</b><span className="tabular-nums">{t}</span>
              {r.note && <small className="ml-auto truncate text-[12px] text-faint">{r.note}</small>}
            </div>
            <div role="img" aria-label={`${r.name}：${segs.map((s, i) => `${s.name} ${r.values[i]}`).join("，")}`} className="flex h-3 gap-0.5">
              {t === 0 ? <i className="block h-full flex-1 rounded-full bg-[var(--dash-track)]" />
                : parts.map(([v, i], j) => (
                  <i key={i} className={cn("block h-full min-w-1 rounded-[3px]", j === 0 && "rounded-l-full", j === parts.length - 1 && "rounded-r-full")} style={{ flex: v, background: segs[i].color }} />
                ))}
            </div>
            <div aria-hidden="true" className="mt-1 flex gap-0.5 text-[11.5px] text-muted-foreground tabular-nums">
              {parts.map(([v, i]) => <span key={i} className="min-w-1 overflow-hidden whitespace-nowrap" style={{ flex: v }}>{v / t >= 0.08 ? v : ""}</span>)}
            </div>
          </div>
        );
      })}
      <Legend series={segs} />
    </div>
  );
}

/** 活跃热力：7 行（周一到周日）× N 周的方格，单色相 5 级（0 用底轨色）；按容器宽度定格子大小 */
export function Heatmap({ days, levels = [0, 2, 5, 8] }: { days: { date: string; n: number }[]; levels?: number[] }) {
  const [ref, W] = useWidth<HTMLDivElement>();
  const [hover, setHover] = useState<{ i: number; x: number; y: number } | null>(null);
  if (!days.length) return <div ref={ref} />;
  // 第一天按周一对齐（日期串按本地日解析，只用来算星期）
  const dow = (d: string) => (new Date(`${d}T00:00:00`).getDay() + 6) % 7;
  const off = dow(days[0].date), weeks = Math.ceil((off + days.length) / 7);
  const L = 24, T = 18, gap = 4;
  const c = W ? Math.max(10, Math.min(26, Math.floor((W - L) / weeks) - gap)) : 0;
  const lv = (n: number) => (n === 0 ? 0 : 1 + levels.slice(1).filter((x) => n > x).length);
  return (
    <div ref={ref} className="relative mt-3" onMouseLeave={() => setHover(null)}>
      {c > 0 && (
        <svg width={L + weeks * (c + gap)} height={T + 7 * (c + gap)} role="img" aria-label={`近 ${days.length} 天每天的动作数`} className="block max-w-full overflow-visible">
          {["一", "", "三", "", "五", "", "日"].map((d, r) => d && <text key={r} x={L - 8} y={T + r * (c + gap) + c / 2 + 4} textAnchor="end" className="fill-faint text-[11px]">{d}</text>)}
          {days.map((d, i) => {
            const k = off + i, col = Math.floor(k / 7), row = k % 7;
            const [, m, day] = d.date.split("-").map(Number);
            return (
              <g key={d.date}>
                {row === 0 && col % 3 === 0 && <text x={L + col * (c + gap)} y={T - 6} className="fill-faint text-[11px]">{m}-{day}</text>}
                <rect x={L + col * (c + gap)} y={T + row * (c + gap)} width={c} height={c} rx={Math.min(5, c / 4)} fill={`var(--dash-h${lv(d.n)})`}
                  onMouseMove={(e) => setHover({ i, x: e.nativeEvent.offsetX, y: e.nativeEvent.offsetY })} />
              </g>
            );
          })}
        </svg>
      )}
      {hover && (
        <div role="tooltip" className="pointer-events-none absolute z-10 rounded-[10px] border bg-popover px-2.5 py-2 text-[12px] shadow-pop"
          style={{ left: Math.min(hover.x + 12, Math.max(0, W - 140)), top: Math.max(0, hover.y - 10) }}>
          <div className="text-faint">{days[hover.i].date}</div><b className="tabular-nums">{days[hover.i].n}</b> 个动作
        </div>
      )}
      <div aria-hidden="true" className="mt-2 flex items-center justify-end gap-1 text-[11.5px] text-faint">
        少{[0, 1, 2, 3, 4].map((l) => <i key={l} className="size-3 rounded-[3px]" style={{ background: `var(--dash-h${l})` }} />)}多
      </div>
    </div>
  );
}

/** 进度条榜的一行：左侧项目色块、名称与说明、渐变进度条（浅色底轨）、右侧百分比 */
export function ProgressRow({ mark, color, name, sub, value, width, tone, unit }: {
  mark: string; color: string; name: string; sub: string; value: string; width: number; tone: "bad" | "good"; unit: string;
}) {
  const [a, b, track] = tone === "bad" ? ["var(--dash-bad-b)", "var(--dash-bad-a)", "var(--dash-bad-track)"] : ["var(--dash-good-a)", "var(--dash-good-b)", "var(--dash-good-track)"];
  return (
    <div className="grid grid-cols-[44px_minmax(0,1fr)_104px] items-center gap-3.5 py-3 max-sm:grid-cols-[36px_minmax(0,1fr)_64px] max-sm:gap-2.5">
      <span aria-hidden="true" className="grid h-9 w-11 place-items-center rounded-[9px] text-[15px] font-bold text-white max-sm:h-[30px] max-sm:w-9" style={{ background: color }}>{mark}</span>
      <div className="min-w-0">
        <div className="mb-1.5 flex min-w-0 items-baseline gap-2"><b className="truncate text-[14.5px] font-semibold">{name}</b><small className="truncate text-[12px] text-faint">{sub}</small></div>
        <div role="img" aria-label={`${name} ${value}`} className="h-2.5 overflow-hidden rounded-full" style={{ background: track }}>
          <i className="block h-full rounded-full" style={{ width: `${Math.max(0, Math.min(100, width))}%`, background: `linear-gradient(90deg, ${a}, ${b})` }} />
        </div>
      </div>
      <div className="text-right whitespace-nowrap"><b className="text-[15px] tabular-nums">{value}</b> <span className="text-faint max-sm:block max-sm:text-[11px]">{unit}</span></div>
    </div>
  );
}

/** 排行榜一行：头像、名称与指标、名次、升降三角（带读屏文字） */
export function RankRow({ mark, color, square, name, sub, rank, prev, highlight }: {
  mark: string; color: string; square?: boolean; name: string; sub: string; rank: number; prev: number | null; highlight?: boolean;
}) {
  const d = prev === null ? "new" : rank < prev ? "up" : rank > prev ? "down" : "flat";
  return (
    <div className={cn("grid grid-cols-[40px_minmax(0,1fr)_auto_24px] items-center gap-3.5 border-t py-3 first:border-t-0 max-sm:gap-2.5", highlight && "-mx-2 rounded-[10px] bg-primary-soft px-2")}>
      <span aria-hidden="true" className={cn("grid size-10 place-items-center font-semibold text-white max-sm:size-[34px]", square ? "rounded-[12px]" : "rounded-full")} style={{ background: color }}>{mark}</span>
      <div className="min-w-0"><b className="block truncate text-[14.5px] font-semibold">{name}</b><small className="block text-[12.5px] text-faint">{sub}</small></div>
      <span className="text-[17px] font-semibold tabular-nums">{rank}</span>
      <span className="grid place-items-center" title={{ up: `名次上升（上一期第 ${prev}）`, down: `名次下降（上一期第 ${prev}）`, flat: "名次不变", new: "新上榜" }[d]}>
        {d === "up" && <i aria-hidden="true" className="size-0 border-x-[7px] border-b-[11px] border-x-transparent border-b-[var(--dash-up)]" />}
        {d === "down" && <i aria-hidden="true" className="size-0 border-x-[7px] border-t-[11px] border-x-transparent border-t-[var(--dash-down)]" />}
        {d === "flat" && <i aria-hidden="true" className="h-0.5 w-3 rounded-[1px] bg-faint" />}
        {d === "new" && <span aria-hidden="true" className="text-[11px] font-semibold text-primary">新</span>}
        <span className="sr-only">{{ up: "名次上升", down: "名次下降", flat: "名次不变", new: "新上榜" }[d]}</span>
      </span>
    </div>
  );
}
