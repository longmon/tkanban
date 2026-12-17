// 系统管理 → 存储管理 Tab（超级管理员）：全站存储总览、工作区占用排行、9 张核心大表分布、页面/附件明细管理、批量永久删除、软删页清理与本地孤儿清理
import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import {
  AlertTriangle,
  Building2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Database,
  FileText,
  FolderOpen,
  HardDrive,
  Layers,
  Paperclip,
  RefreshCw,
  Search,
  ShieldCheck,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { cn } from "@/lib/utils";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { BatchBar } from "@/components/batch-bar";
import { del, get, post, qs } from "../api";
import { pageHref } from "../nav";
import { Link } from "../router";
import type {
  AdminOrg,
  AdminStorageFile,
  AdminStorageFileList,
  AdminStorageFilesSort,
  AdminStorageOrphanList,
  AdminStoragePage,
  AdminStoragePageList,
  AdminStoragePagesSort,
  AdminStorageSummary,
  CleanOrphansResult,
  DeleteFilesResult,
  FileDeleteFailure,
  Paged,
  PurgeDeletedPagesResult,
  PurgePagesResult,
  StorageEngine,
  StorageItemKind,
  StorageOrgStat,
  StoragePageDeletedReason,
  StoragePageState,
} from "../types";
import {
  CheckField,
  Empty,
  ErrorBox,
  fmtBytes,
  fmtRel,
  fmtTime,
  ListSkeleton,
  NativeSelect,
  Notice,
  PAGE_TYPE_LABEL,
  REDUCED,
  TableCard,
  toast,
  toneOf,
  useAction,
  useLoad,
} from "../ui";

const PAGE_SIZE = 50;
const TOP_ORGS_COLLAPSED_COUNT = 10;

const CORE_TABLE_LABELS: Record<string, string> = {
  pages: "页面与事项主表（含当前正文）",
  page_versions: "历史版本快照表",
  responses: "投票与表单提交结果",
  requirements: "需求与 BUG 扩展正文",
  requirement_docs: "需求补充文档 Markdown",
  item_comments: "事项与 BUG 评论正文",
  knowledge_entries: "知识库提炼条目",
  audit_log: "全站审计日志",
  requirement_files: "现役附件元数据表",
};

const DELETED_REASON_TEXT: Record<Exclude<StoragePageDeletedReason, null>, string> = {
  page: "页面自身已软删",
  project: "所属项目已软删",
  org: "所属工作区已软删",
};

type PageKindFilter = "all" | StorageItemKind;
type PageStateFilter = "all" | StoragePageState;
type FileStorageFilter = "all" | StorageEngine;
type FileKindFilter = "all" | "story" | "bug";
type FileStateFilter = "all" | "active" | "deleted";
type DetailTab = "pages" | "files";

const PAGE_KIND_OPTIONS: [PageKindFilter, string][] = [
  ["all", "全部类型"],
  ["doc", "项目文档"],
  ["story", "需求"],
  ["bug", "BUG"],
];

const PAGE_STATE_OPTIONS: [PageStateFilter, string][] = [
  ["all", "全部状态"],
  ["active", "活跃"],
  ["closed", "已关闭"],
  ["deleted", "已软删"],
];

const PAGE_SORT_OPTIONS: [AdminStoragePagesSort, string][] = [
  ["total_desc", "合计占用倒序"],
  ["files_desc", "附件占用倒序"],
  ["content_desc", "文本 + 版本倒序"],
  ["updated_desc", "最新更新"],
  ["created_asc", "最早创建"],
];

const FILE_STORAGE_OPTIONS: [FileStorageFilter, string][] = [
  ["all", "全部位置"],
  ["local", "本地磁盘"],
  ["s3", "S3 对象存储"],
];

const FILE_KIND_OPTIONS: [FileKindFilter, string][] = [
  ["all", "全部类型"],
  ["story", "需求附件"],
  ["bug", "BUG 附件"],
];

const FILE_STATE_OPTIONS: [FileStateFilter, string][] = [
  ["all", "全部状态"],
  ["active", "活跃页面"],
  ["deleted", "已软删页面"],
];

const FILE_SORT_OPTIONS: [AdminStorageFilesSort, string][] = [
  ["size_desc", "大小倒序"],
  ["created_desc", "最新上传"],
  ["created_asc", "最早上传"],
];

const PURGE_DAYS_OPTIONS: [string, string][] = [
  ["0", "全部已软删页面（含刚删除）"],
  ["7", "软删超过 7 天"],
  ["30", "软删超过 30 天"],
  ["90", "软删超过 90 天"],
];

type OrgOption = { id: string; name: string; slug: string; deleted_at: string | null };

function pctText(part: number, total: number): string {
  if (!total || total <= 0) return "0%";
  const ratio = (part / total) * 100;
  if (ratio > 0 && ratio < 0.1) return "<0.1%";
  return ratio >= 10 ? `${Math.round(ratio)}%` : `${ratio.toFixed(1)}%`;
}

function pctWidth(part: number, total: number): number {
  if (!total || total <= 0 || part <= 0) return 0;
  return Math.min(100, Math.max(1.5, (part / total) * 100));
}

function buildOrgSelectOptions(orgOptions: OrgOption[], allLabel: string): [string, string][] {
  return [
    ["all", allLabel],
    ...orgOptions.map((o) => [o.id, o.deleted_at ? `${o.name}（已软删）` : o.name] as [string, string]),
  ];
}

/** 通用防抖搜索 Hook（含回车立即生效与清空），关键词变化时触发 onResetPage */
function useDebouncedSearch(onResetPage: () => void) {
  const [input, setInput] = useState("");
  const [debounced, setDebounced] = useState("");
  const onResetRef = useRef(onResetPage);
  onResetRef.current = onResetPage;

  useEffect(() => {
    const trimmed = input.trim();
    const timer = window.setTimeout(() => {
      setDebounced((prev) => {
        if (prev !== trimmed) onResetRef.current();
        return trimmed;
      });
    }, 250);
    return () => window.clearTimeout(timer);
  }, [input]);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const trimmed = input.trim();
    if (debounced !== trimmed) onResetRef.current();
    setDebounced(trimmed);
  };

  const clear = () => {
    setInput("");
    if (debounced !== "") onResetRef.current();
    setDebounced("");
  };

  return { input, setInput, debounced, submit, clear };
}

/** 同步外部工作区筛选与内部 offset，避免因异步 effect 导致多发一轮旧 offset 请求 */
function useScopedOffset(orgFilter: string) {
  const [offset, setOffset] = useState(0);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const prevOrgRef = useRef(orgFilter);

  const effectiveOffset = prevOrgRef.current !== orgFilter ? 0 : offset;

  useEffect(() => {
    if (prevOrgRef.current !== orgFilter) {
      prevOrgRef.current = orgFilter;
      setOffset(0);
      setSelectedIds(new Set());
    }
  }, [orgFilter]);

  const resetPageAndSelection = () => {
    setOffset(0);
    setSelectedIds(new Set());
  };

  return {
    offset: effectiveOffset,
    setOffset,
    selectedIds,
    setSelectedIds,
    resetPageAndSelection,
  };
}

// ---------- 主容器 ----------

export function AdminStorage() {
  const summaryLoad = useLoad(() => get<AdminStorageSummary>("/admin/storage/summary"), []);
  const orgsLoad = useLoad(() => get<Paged<AdminOrg>>("/admin/orgs?limit=200"), []);

  const [detailTab, setDetailTab] = useState<DetailTab>("pages");
  const [orgFilter, setOrgFilter] = useState<string>("all");
  const [detailReloadTick, setDetailReloadTick] = useState(0);

  const [purgeOpen, setPurgeOpen] = useState(false);
  const [orphansOpen, setOrphansOpen] = useState(false);
  const [failures, setFailures] = useState<{ title: string; items: FileDeleteFailure[] } | null>(null);

  const detailRef = useRef<HTMLElement | null>(null);

  // 合并 top_orgs（含已软删工作区）与 /admin/orgs?limit=200（覆盖全量活跃工作区）
  const orgOptions = useMemo<OrgOption[]>(() => {
    const map = new Map<string, OrgOption>();
    for (const o of summaryLoad.data?.top_orgs ?? []) {
      map.set(o.org_id, { id: o.org_id, name: o.name, slug: o.slug, deleted_at: o.deleted_at });
    }
    for (const o of orgsLoad.data?.items ?? []) {
      if (!map.has(o.id)) {
        map.set(o.id, { id: o.id, name: o.name, slug: o.slug, deleted_at: null });
      }
    }
    return Array.from(map.values());
  }, [summaryLoad.data?.top_orgs, orgsLoad.data?.items]);

  const selectedOrg = useMemo(
    () => (orgFilter === "all" ? null : orgOptions.find((o) => o.id === orgFilter) ?? null),
    [orgFilter, orgOptions],
  );

  const refreshAll = () => {
    summaryLoad.reload();
    setDetailReloadTick((t) => t + 1);
  };

  const handleSelectOrgFromTop = (orgId: string) => {
    setOrgFilter((prev) => {
      const next = prev === orgId ? "all" : orgId;
      if (next !== "all") {
        window.requestAnimationFrame(() => {
          detailRef.current?.scrollIntoView({ behavior: REDUCED ? "auto" : "smooth", block: "start" });
        });
      }
      return next;
    });
  };

  const handleReportFailures = (title: string, items: FileDeleteFailure[]) => {
    if (items.length > 0) setFailures({ title, items });
  };

  const s = summaryLoad.data;

  return (
    <div className="flex min-w-0 flex-col gap-6">
      <ErrorBox error={summaryLoad.error} />

      {/* 顶部总览：4 KPI 卡 + 快捷维护操作条 + 按工作区排行 + 核心大表体积分布 */}
      {summaryLoad.loading && !s ? (
        <OverviewSkeleton />
      ) : s ? (
        <>
          <KpiOverview summary={s} orgCount={Math.max(orgOptions.length, s.top_orgs.length)} />

          <QuickCleanupBar
            summary={s}
            refreshing={summaryLoad.loading}
            onRefresh={refreshAll}
            onOpenPurge={() => setPurgeOpen(true)}
            onOpenOrphans={() => setOrphansOpen(true)}
          />

          <TopOrgsCard
            orgs={s.top_orgs}
            selectedOrgId={orgFilter}
            onSelectOrg={handleSelectOrgFromTop}
            onClearOrg={() => setOrgFilter("all")}
          />

          <CoreTablesCard
            tables={s.database.tables}
            dbTotalBytes={s.database.total_bytes}
            coreTablesBytes={s.database.core_tables_bytes}
          />
        </>
      ) : null}

      {/* 下方明细管理区 */}
      <section ref={detailRef} aria-label="存储明细管理" className="flex min-w-0 scroll-mt-20 flex-col gap-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div
            role="tablist"
            aria-label="存储明细视图"
            className="inline-flex w-fit items-center gap-1 rounded-full bg-muted/85 p-1 shadow-[var(--shadow-clay-well)]"
          >
            {(
              [
                ["pages", "页面存储", FileText],
                ["files", "附件存储", Paperclip],
              ] as const
            ).map(([key, label, Icon]) => {
              const active = detailTab === key;
              return (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setDetailTab(key)}
                  className={cn(
                    "hit-44 inline-flex items-center gap-1.5 rounded-full px-4 py-1.5 text-[13.5px] font-semibold outline-none transition-all focus-visible:ring-[3px] focus-visible:ring-ring/80",
                    active
                      ? "bg-card text-foreground shadow-[var(--shadow-clay-pill)]"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <Icon className="size-4 shrink-0" aria-hidden="true" />
                  <span>{label}</span>
                </button>
              );
            })}
          </div>

          {selectedOrg && (
            <div
              role="status"
              className="inline-flex max-w-full items-center gap-2 rounded-full border border-primary/25 bg-primary-soft px-3 py-1.5 text-xs font-medium text-primary"
            >
              <Building2 className="size-3.5 shrink-0" aria-hidden="true" />
              <span className="truncate">
                已按工作区筛选：{selectedOrg.name}
                {selectedOrg.deleted_at ? "（已软删）" : ""}
              </span>
              <button
                type="button"
                aria-label="清除工作区筛选"
                onClick={() => setOrgFilter("all")}
                className="hit-44 grid size-5 shrink-0 place-items-center rounded-full hover:bg-primary/15 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <X className="size-3.5" />
              </button>
            </div>
          )}
        </div>

        {detailTab === "pages" ? (
          <PagesStoragePanel
            orgFilter={orgFilter}
            onOrgFilterChange={setOrgFilter}
            orgOptions={orgOptions}
            reloadTick={detailReloadTick}
            onMutated={refreshAll}
            onFailures={handleReportFailures}
          />
        ) : (
          <FilesStoragePanel
            orgFilter={orgFilter}
            onOrgFilterChange={setOrgFilter}
            orgOptions={orgOptions}
            reloadTick={detailReloadTick}
            onMutated={refreshAll}
            onFailures={handleReportFailures}
          />
        )}
      </section>

      {/* 一键清理已软删页面确认弹窗 */}
      {purgeOpen && s && (
        <PurgeDeletedPagesDialog
          summary={s}
          orgOptions={orgOptions}
          defaultOrgId={orgFilter}
          onClose={() => setPurgeOpen(false)}
          onDone={(res) => {
            refreshAll();
            if (res.file_delete_failures.length > 0) {
              handleReportFailures("清理已软删页面时部分物理文件删除失败", res.file_delete_failures);
            }
          }}
        />
      )}

      {/* 扫描 / 清理本地孤儿文件弹窗 */}
      {orphansOpen && (
        <OrphansDialog
          onClose={() => setOrphansOpen(false)}
          onCleaned={refreshAll}
        />
      )}

      {/* 物理文件删除失败警告明细弹窗 */}
      {failures && (
        <FileDeleteFailuresDialog
          title={failures.title}
          items={failures.items}
          onClose={() => setFailures(null)}
        />
      )}
    </div>
  );
}

// ---------- 顶部概览：4 张 KPI 卡 ----------

function OverviewSkeleton() {
  return (
    <div className="grid gap-4">
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-4">
        {Array.from({ length: 4 }, (_, i) => (
          <Skeleton key={i} className="h-[156px] rounded-[22px]" />
        ))}
      </div>
      <Skeleton className="h-14 rounded-[20px]" />
      <Skeleton className="h-52 rounded-[20px]" />
    </div>
  );
}

function KpiOverview({ summary, orgCount }: { summary: AdminStorageSummary; orgCount: number }) {
  const { database, pages, files, reclaimable } = summary;
  const textTotalBytes = pages.current_content_bytes + pages.versions_content_bytes;
  const deletedPagesTotalBytes = reclaimable.deleted_pages_content_bytes + reclaimable.deleted_pages_file_bytes;
  const localPct = pctWidth(files.local_bytes, files.total_bytes);
  const s3Pct = pctWidth(files.s3_bytes, files.total_bytes);
  const hasReclaimable = reclaimable.total_bytes > 0;

  return (
    <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-4">
      {/* 1. 数据库占用 */}
      <section aria-label="数据库占用" className="studio-card flex min-w-0 flex-col gap-2 p-5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[13.5px] font-medium text-muted-foreground">数据库占用</span>
          <span className="grid size-8 place-items-center rounded-[10px] bg-primary-soft text-primary">
            <Database className="size-4" aria-hidden="true" />
          </span>
        </div>
        <div className="text-[28px] leading-tight font-bold tracking-[-0.02em] tabular-nums max-sm:text-[24px]">
          {fmtBytes(database.total_bytes)}
        </div>
        <div className="mt-auto grid gap-1 text-xs text-muted-foreground tabular-nums">
          <div className="flex items-center justify-between gap-2">
            <span>页面与版本文本净占用</span>
            <span className="font-semibold text-foreground">{fmtBytes(textTotalBytes)}</span>
          </div>
          <div className="text-[11.5px] text-faint">
            正文 {fmtBytes(pages.current_content_bytes)} · 快照 {fmtBytes(pages.versions_content_bytes)} · 9 核心表 {fmtBytes(database.core_tables_bytes)}
          </div>
        </div>
      </section>

      {/* 2. 附件总占用（含本地磁盘 vs S3/R2 双色条与图例） */}
      <section aria-label="附件总占用" className="studio-card flex min-w-0 flex-col gap-2 p-5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[13.5px] font-medium text-muted-foreground">附件总占用</span>
          <Badge variant={summary.storage_backend === "s3" ? "info" : "secondary"}>
            当前写入：{summary.storage_backend === "s3" ? "S3 / R2" : "本地磁盘"}
          </Badge>
        </div>
        <div className="flex items-baseline gap-2">
          <span className="text-[28px] leading-tight font-bold tracking-[-0.02em] tabular-nums max-sm:text-[24px]">
            {fmtBytes(files.total_bytes)}
          </span>
          <span className="text-xs font-medium text-muted-foreground tabular-nums">
            {files.total_count.toLocaleString("zh-CN")} 个文件
          </span>
        </div>
        <div className="mt-auto grid gap-2">
          <div
            className="flex h-2.5 w-full overflow-hidden rounded-full bg-muted"
            role="img"
            aria-label={`本地磁盘占 ${pctText(files.local_bytes, files.total_bytes)}，S3/R2 占 ${pctText(files.s3_bytes, files.total_bytes)}`}
          >
            {files.local_bytes > 0 && (
              <div
                className="h-full bg-primary transition-[width] duration-300"
                style={{ width: `${localPct}%` }}
                title={`本地磁盘：${fmtBytes(files.local_bytes)}`}
              />
            )}
            {files.s3_bytes > 0 && (
              <div
                className="h-full bg-[var(--t-arch)] transition-[width] duration-300"
                style={{ width: `${s3Pct}%` }}
                title={`S3 / R2：${fmtBytes(files.s3_bytes)}`}
              />
            )}
          </div>
          <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-[11.5px] text-muted-foreground tabular-nums">
            <span className="inline-flex items-center gap-1.5">
              <span className="size-2 shrink-0 rounded-full bg-primary" aria-hidden="true" />
              <span>
                本地 {fmtBytes(files.local_bytes)} ({files.local_count} · {pctText(files.local_bytes, files.total_bytes)})
              </span>
            </span>
            <span className="inline-flex items-center gap-1.5">
              <span className="size-2 shrink-0 rounded-full bg-[var(--t-arch)]" aria-hidden="true" />
              <span>
                S3 {fmtBytes(files.s3_bytes)} ({files.s3_count} · {pctText(files.s3_bytes, files.total_bytes)})
              </span>
            </span>
          </div>
        </div>
      </section>

      {/* 3. 可清理空间 */}
      <section
        aria-label="可清理空间"
        className={cn(
          "studio-card flex min-w-0 flex-col gap-2 p-5",
          hasReclaimable && "ring-1 ring-warning/35",
        )}
      >
        <div className="flex items-center justify-between gap-2">
          <span className="text-[13.5px] font-medium text-muted-foreground">可清理空间</span>
          <span
            className={cn(
              "grid size-8 place-items-center rounded-[10px]",
              hasReclaimable ? "bg-warning/15 text-warning" : "bg-muted text-muted-foreground",
            )}
          >
            <Sparkles className="size-4" aria-hidden="true" />
          </span>
        </div>
        <div
          className={cn(
            "text-[28px] leading-tight font-bold tracking-[-0.02em] tabular-nums max-sm:text-[24px]",
            hasReclaimable ? "text-warning" : "text-foreground",
          )}
        >
          {fmtBytes(reclaimable.total_bytes)}
        </div>
        <div className="mt-auto grid gap-1 text-[11.5px] text-muted-foreground tabular-nums">
          <div className="flex items-center justify-between gap-2">
            <span>已软删页 ({reclaimable.deleted_pages_count} 页 / {reclaimable.deleted_pages_files_count} 附件)</span>
            <span className="font-medium text-foreground">{fmtBytes(deletedPagesTotalBytes)}</span>
          </div>
          <div className="flex items-center justify-between gap-2">
            <span>过期直传 ({reclaimable.expired_uploads_count}) · 孤儿 ({reclaimable.orphans_count})</span>
            <span className="font-medium text-foreground">
              {fmtBytes(reclaimable.expired_uploads_bytes + reclaimable.orphans_bytes)}
            </span>
          </div>
        </div>
      </section>

      {/* 4. 内容规模 */}
      <section aria-label="内容规模" className="studio-card flex min-w-0 flex-col gap-2 p-5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[13.5px] font-medium text-muted-foreground">内容规模</span>
          <span className="grid size-8 place-items-center rounded-[10px] bg-secondary text-foreground">
            <Layers className="size-4" aria-hidden="true" />
          </span>
        </div>
        <div className="flex items-baseline gap-2">
          <span className="text-[28px] leading-tight font-bold tracking-[-0.02em] tabular-nums max-sm:text-[24px]">
            {pages.total_count.toLocaleString("zh-CN")}
          </span>
          <span className="text-xs font-medium text-muted-foreground">个页面</span>
        </div>
        <div className="mt-auto grid gap-1 text-[11.5px] text-muted-foreground tabular-nums">
          <div className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5">
            <span>活跃 {pages.active_count.toLocaleString("zh-CN")}</span>
            <span>关闭 {pages.closed_count.toLocaleString("zh-CN")}</span>
            <span className={pages.deleted_count > 0 ? "font-medium text-warning" : undefined}>
              软删 {pages.deleted_count.toLocaleString("zh-CN")}
            </span>
          </div>
          <div className="text-faint">
            版本快照 {pages.versions_count.toLocaleString("zh-CN")} · 附件 {files.total_count.toLocaleString("zh-CN")} · 工作区 {orgCount.toLocaleString("zh-CN")}
          </div>
        </div>
      </section>
    </div>
  );
}

// ---------- 快捷维护操作条 ----------

function QuickCleanupBar({
  summary,
  refreshing,
  onRefresh,
  onOpenPurge,
  onOpenOrphans,
}: {
  summary: AdminStorageSummary;
  refreshing: boolean;
  onRefresh: () => void;
  onOpenPurge: () => void;
  onOpenOrphans: () => void;
}) {
  const { reclaimable, files } = summary;
  const deletedBytes = reclaimable.deleted_pages_content_bytes + reclaimable.deleted_pages_file_bytes;

  return (
    <section
      aria-label="快捷维护操作"
      className="surface flex flex-col gap-3 px-4 py-3.5 sm:px-5 lg:flex-row lg:items-center lg:justify-between"
    >
      <div className="flex min-w-0 flex-col gap-1 text-xs text-muted-foreground">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <span className="inline-flex min-w-0 items-center gap-1.5">
            <FolderOpen className="size-3.5 shrink-0 text-faint" aria-hidden="true" />
            <span className="shrink-0">本地上传目录：</span>
            <code className="max-w-[240px] truncate rounded bg-muted px-1.5 py-0.5 text-[11.5px] text-foreground sm:max-w-[360px]" title={summary.upload_dir}>
              {summary.upload_dir || "未配置"}
            </code>
          </span>
          <span className="whitespace-nowrap tabular-nums text-faint">
            统计于 {fmtTime(summary.generated_at)}
          </span>
        </div>
        {(files.pending_uploads_count > 0 || reclaimable.protected_recent_count > 0) && (
          <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11.5px] text-faint tabular-nums">
            {files.pending_uploads_count > 0 && (
              <span>
                待完成直传 {files.pending_uploads_count} 项（{fmtBytes(files.pending_uploads_bytes)}，其中过期 {files.expired_uploads_count} 项）
              </span>
            )}
            {reclaimable.protected_recent_count > 0 && (
              <span>
                10 分钟保护窗内近期文件 {reclaimable.protected_recent_count} 个已安全跳过
              </span>
            )}
          </div>
        )}
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <Button type="button" size="sm" variant="outline" disabled={refreshing} onClick={onRefresh}>
          <RefreshCw className={cn("size-3.5", refreshing && "animate-spin")} aria-hidden="true" />
          刷新统计
        </Button>

        <Button
          type="button"
          size="sm"
          variant={reclaimable.deleted_pages_count > 0 ? "destructive" : "outline"}
          disabled={reclaimable.deleted_pages_count === 0}
          onClick={onOpenPurge}
        >
          <Trash2 className="size-3.5" aria-hidden="true" />
          <span>清理已软删页面</span>
          <span className="rounded-full bg-black/15 px-1.5 py-px text-[11px] font-semibold tabular-nums dark:bg-white/15">
            {reclaimable.deleted_pages_count} 页 · {fmtBytes(deletedBytes)}
          </span>
        </Button>

        <Button type="button" size="sm" variant="outline" onClick={onOpenOrphans}>
          <HardDrive className="size-3.5" aria-hidden="true" />
          <span>扫描 / 清理本地孤儿文件</span>
          {reclaimable.orphans_count > 0 && (
            <Badge variant="warning" className="ml-0.5 px-1.5 py-0 text-[11px] tabular-nums">
              {reclaimable.orphans_count} · {fmtBytes(reclaimable.orphans_bytes)}
            </Badge>
          )}
        </Button>
      </div>
    </section>
  );
}

// ---------- 按工作区占用排行 ----------

function TopOrgsCard({
  orgs,
  selectedOrgId,
  onSelectOrg,
  onClearOrg,
}: {
  orgs: StorageOrgStat[];
  selectedOrgId: string;
  onSelectOrg: (orgId: string) => void;
  onClearOrg: () => void;
}) {
  const [showAll, setShowAll] = useState(false);
  const maxBytes = orgs[0]?.total_bytes ?? 0;
  const visible = showAll ? orgs : orgs.slice(0, TOP_ORGS_COLLAPSED_COUNT);

  return (
    <section aria-label="按工作区占用排行" className="surface overflow-hidden">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b px-5 py-4 sm:px-6">
        <div className="min-w-0">
          <h2 className="text-base leading-snug font-bold">按工作区占用排行</h2>
          <p className="mt-0.5 text-xs text-muted-foreground">
            点击任意工作区行可直接筛选下方页面与附件明细（含已软删工作区）；最多显示前 50 个工作区
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {selectedOrgId !== "all" && (
            <Button type="button" size="xs" variant="outline" onClick={onClearOrg}>
              <X className="size-3" aria-hidden="true" />
              清除筛选
            </Button>
          )}
          {orgs.length > TOP_ORGS_COLLAPSED_COUNT && (
            <Button type="button" size="xs" variant="ghost" onClick={() => setShowAll((v) => !v)}>
              {showAll ? `收起至前 ${TOP_ORGS_COLLAPSED_COUNT} 项` : `展开全部 ${orgs.length} 个`}
            </Button>
          )}
        </div>
      </div>

      {orgs.length === 0 ? (
        <div className="px-6 py-8 text-center text-sm text-muted-foreground">暂无工作区数据</div>
      ) : (
        <>
          {/* 桌面表格 */}
          <div className="hidden md:block">
            <Table>
              <TableHeader>
                <TableRow className="bg-muted/40 hover:bg-muted/40">
                  <TableHead className="pl-5">工作区</TableHead>
                  <TableHead className="text-right">页面数</TableHead>
                  <TableHead className="text-right">文本 + 版本</TableHead>
                  <TableHead className="text-right">本地附件</TableHead>
                  <TableHead className="text-right">S3 附件</TableHead>
                  <TableHead className="pr-5 text-right">合计占用</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {visible.map((o) => {
                  const selected = o.org_id === selectedOrgId;
                  const textBytes = o.content_bytes + o.versions_bytes;
                  return (
                    <TableRow
                      key={o.org_id}
                      data-state={selected ? "selected" : undefined}
                      onClick={() => onSelectOrg(o.org_id)}
                      className={cn(
                        "cursor-pointer",
                        selected && "bg-primary-soft/65 hover:bg-primary-soft/80",
                      )}
                    >
                      <TableCell className="pl-5">
                        <button
                          type="button"
                          aria-pressed={selected}
                          onClick={(e) => {
                            e.stopPropagation();
                            onSelectOrg(o.org_id);
                          }}
                          className="text-left outline-none focus-visible:ring-2 focus-visible:ring-ring rounded-sm"
                        >
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="font-semibold text-foreground">{o.name}</span>
                            {o.deleted_at && (
                              <Badge variant="secondary" title={`软删于 ${fmtTime(o.deleted_at)}`}>
                                已软删
                              </Badge>
                            )}
                            {selected && <Badge variant="info">已选中</Badge>}
                          </div>
                          <div className="font-mono text-[11.5px] text-faint">{o.slug}</div>
                        </button>
                      </TableCell>
                      <TableCell className="text-right tabular-nums">
                        <div className="font-medium">{o.page_count.toLocaleString("zh-CN")}</div>
                        {o.deleted_page_count > 0 && (
                          <div className="text-[11px] text-warning">含软删 {o.deleted_page_count}</div>
                        )}
                      </TableCell>
                      <TableCell className="text-right tabular-nums">{fmtBytes(textBytes)}</TableCell>
                      <TableCell className="text-right tabular-nums">
                        <div>{fmtBytes(o.local_file_bytes)}</div>
                        <div className="text-[11px] text-faint">{o.local_file_count} 个</div>
                      </TableCell>
                      <TableCell className="text-right tabular-nums">
                        <div>{fmtBytes(o.s3_file_bytes)}</div>
                        <div className="text-[11px] text-faint">{o.s3_file_count} 个</div>
                      </TableCell>
                      <TableCell className="pr-5 text-right tabular-nums">
                        <div className="font-bold text-foreground">{fmtBytes(o.total_bytes)}</div>
                        <div className="mt-1 ml-auto h-1.5 w-24 overflow-hidden rounded-full bg-muted">
                          <div
                            className="h-full rounded-full bg-primary"
                            style={{ width: `${pctWidth(o.total_bytes, maxBytes)}%` }}
                          />
                        </div>
                      </TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          </div>

          {/* 移动端紧凑卡片列表 */}
          <ul className="grid divide-y md:hidden">
            {visible.map((o) => {
              const selected = o.org_id === selectedOrgId;
              const textBytes = o.content_bytes + o.versions_bytes;
              return (
                <li key={o.org_id}>
                  <button
                    type="button"
                    aria-pressed={selected}
                    onClick={() => onSelectOrg(o.org_id)}
                    className={cn(
                      "flex w-full flex-col gap-2 px-4 py-3.5 text-left transition-colors outline-none hover:bg-muted/40 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                      selected && "bg-primary-soft/65",
                    )}
                  >
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-semibold text-foreground [overflow-wrap:anywhere]">{o.name}</span>
                          {o.deleted_at && <Badge variant="secondary">已软删</Badge>}
                          {selected && <Badge variant="info">已选中</Badge>}
                        </div>
                        <div className="font-mono text-[11px] text-faint">{o.slug}</div>
                      </div>
                      <div className="shrink-0 text-right tabular-nums">
                        <div className="text-sm font-bold text-foreground">{fmtBytes(o.total_bytes)}</div>
                        <div className="text-[11px] text-faint">
                          {o.page_count} 页{o.deleted_page_count > 0 ? `（软删 ${o.deleted_page_count}）` : ""}
                        </div>
                      </div>
                    </div>
                    <div className="grid grid-cols-3 gap-2 rounded-lg bg-muted/45 px-2.5 py-2 text-[11px] tabular-nums">
                      <div>
                        <div className="text-faint">文本 + 版本</div>
                        <div className="font-medium text-foreground">{fmtBytes(textBytes)}</div>
                      </div>
                      <div>
                        <div className="text-faint">本地 ({o.local_file_count})</div>
                        <div className="font-medium text-foreground">{fmtBytes(o.local_file_bytes)}</div>
                      </div>
                      <div>
                        <div className="text-faint">S3 ({o.s3_file_count})</div>
                        <div className="font-medium text-foreground">{fmtBytes(o.s3_file_bytes)}</div>
                      </div>
                    </div>
                  </button>
                </li>
              );
            })}
          </ul>
        </>
      )}
    </section>
  );
}

// ---------- 数据库核心表体积分布（默认折叠） ----------

function CoreTablesCard({
  tables,
  dbTotalBytes,
  coreTablesBytes,
}: {
  tables: AdminStorageSummary["database"]["tables"];
  dbTotalBytes: number;
  coreTablesBytes: number;
}) {
  const [open, setOpen] = useState(false);

  return (
    <section aria-label="数据库核心表体积分布" className="surface overflow-hidden">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        className="flex w-full items-center justify-between gap-3 px-5 py-3.5 text-left transition-colors outline-none hover:bg-muted/35 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring sm:px-6"
      >
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          <h2 className="text-[15px] font-bold">数据库核心表体积分布</h2>
          <span className="text-xs text-muted-foreground tabular-nums">
            {tables.length} 张核心表 · 共 {fmtBytes(coreTablesBytes)}（占库总大小 {pctText(coreTablesBytes, dbTotalBytes)}）
          </span>
        </div>
        <span className="inline-flex shrink-0 items-center gap-1 text-xs font-medium text-muted-foreground">
          <span>{open ? "收起" : "展开"}</span>
          <ChevronDown className={cn("size-4 transition-transform duration-200", open && "rotate-180")} aria-hidden="true" />
        </span>
      </button>

      {open && (
        <div className="border-t">
          {/* 桌面端表格 */}
          <div className="hidden md:block">
            <Table>
              <TableHeader>
                <TableRow className="bg-muted/40 hover:bg-muted/40">
                  <TableHead className="pl-5">数据表</TableHead>
                  <TableHead className="text-right">表本体（含 TOAST）</TableHead>
                  <TableHead className="text-right">索引占用</TableHead>
                  <TableHead className="text-right">估算行数</TableHead>
                  <TableHead className="pr-5 text-right">总占用与占比</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {tables.map((t) => (
                  <TableRow key={t.name}>
                    <TableCell className="pl-5">
                      <div className="font-mono text-[13px] font-semibold text-foreground">{t.name}</div>
                      <div className="text-xs text-faint">{CORE_TABLE_LABELS[t.name] ?? "核心业务表"}</div>
                    </TableCell>
                    <TableCell className="text-right tabular-nums">{fmtBytes(t.table_bytes)}</TableCell>
                    <TableCell className="text-right tabular-nums">{fmtBytes(t.index_bytes)}</TableCell>
                    <TableCell className="text-right tabular-nums">{t.row_estimate.toLocaleString("zh-CN")}</TableCell>
                    <TableCell className="pr-5 text-right tabular-nums">
                      <div className="flex items-center justify-end gap-2">
                        <span className="text-xs text-faint">{pctText(t.total_bytes, dbTotalBytes)}</span>
                        <span className="font-semibold text-foreground">{fmtBytes(t.total_bytes)}</span>
                      </div>
                      <div className="mt-1 ml-auto h-1.5 w-28 overflow-hidden rounded-full bg-muted">
                        <div
                          className="h-full rounded-full bg-primary/80"
                          style={{ width: `${pctWidth(t.total_bytes, dbTotalBytes)}%` }}
                        />
                      </div>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>

          {/* 移动端紧凑行 */}
          <ul className="grid divide-y md:hidden">
            {tables.map((t) => (
              <li key={t.name} className="grid gap-2 px-4 py-3">
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="font-mono text-[13px] font-semibold text-foreground">{t.name}</div>
                    <div className="text-[11.5px] text-faint">{CORE_TABLE_LABELS[t.name] ?? "核心业务表"}</div>
                  </div>
                  <div className="shrink-0 text-right tabular-nums">
                    <div className="text-sm font-semibold">{fmtBytes(t.total_bytes)}</div>
                    <div className="text-[11px] text-faint">{pctText(t.total_bytes, dbTotalBytes)}</div>
                  </div>
                </div>
                <div className="grid grid-cols-3 gap-2 text-[11px] text-muted-foreground tabular-nums">
                  <span>本体 {fmtBytes(t.table_bytes)}</span>
                  <span>索引 {fmtBytes(t.index_bytes)}</span>
                  <span className="text-right">~{t.row_estimate.toLocaleString("zh-CN")} 行</span>
                </div>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  );
}

// ---------- 共享小组件：搜索框、业务/状态/存储徽章、移动端全选条、分页 ----------

function SearchBox({
  value,
  onChange,
  onSubmit,
  onClear,
  label,
  placeholder,
}: {
  value: string;
  onChange: (v: string) => void;
  onSubmit: (e: FormEvent) => void;
  onClear: () => void;
  label: string;
  placeholder: string;
}) {
  return (
    <form onSubmit={onSubmit} role="search" className="relative min-w-0 flex-[1_1_220px] sm:max-w-xs">
      <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-faint" aria-hidden="true" />
      <Input
        type="text"
        aria-label={label}
        placeholder={placeholder}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        maxLength={100}
        className="pr-8 pl-9"
      />
      {value && (
        <button
          type="button"
          aria-label="清空搜索"
          onClick={onClear}
          className="hit-44 absolute top-1/2 right-1.5 grid size-6 -translate-y-1/2 place-items-center rounded-full text-faint hover:bg-accent hover:text-foreground"
        >
          <X className="size-3.5" />
        </button>
      )}
    </form>
  );
}

function MobileSelectAllBar({
  allSelected,
  onToggleAll,
  pageCount,
  total,
}: {
  allSelected: boolean;
  onToggleAll: (checked: boolean) => void;
  pageCount: number;
  total: number;
}) {
  return (
    <div className="flex items-center justify-between rounded-xl border bg-card/80 px-3.5 py-2 text-xs text-muted-foreground">
      <CheckField checked={allSelected} onChange={onToggleAll}>
        全选当前页（{pageCount} 条）
      </CheckField>
      <span className="tabular-nums">共 {total.toLocaleString("zh-CN")} 条</span>
    </div>
  );
}

function ItemKindBadge({
  itemKind,
  itemCode,
  itemTypeName,
  pageType,
}: {
  itemKind: StorageItemKind;
  itemCode: string | null;
  itemTypeName: string | null;
  pageType?: string;
}) {
  if (itemKind === "bug") {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-coral-soft px-2 py-0.5 text-[11.5px] font-semibold whitespace-nowrap text-coral-ink">
        {itemCode ? itemCode : "BUG"}
        {itemCode && itemTypeName && itemTypeName.toLowerCase() !== "bug" && (
          <span className="opacity-80">· {itemTypeName}</span>
        )}
      </span>
    );
  }
  if (itemKind === "story") {
    return (
      <span
        data-tone="task"
        className="inline-flex items-center gap-1 rounded-full bg-tone-f px-2 py-0.5 text-[11.5px] font-semibold whitespace-nowrap text-tone-ink"
      >
        {itemCode ? itemCode : "需求"}
        {itemTypeName && <span className="font-medium opacity-85">· {itemTypeName}</span>}
      </span>
    );
  }
  const tone = toneOf(pageType ?? "general");
  return (
    <span
      data-tone={tone}
      className="inline-flex items-center rounded-full bg-tone-f px-2 py-0.5 text-[11.5px] font-medium whitespace-nowrap text-tone-ink"
    >
      {pageType ? (PAGE_TYPE_LABEL[pageType] ?? pageType) : "项目文档"}
    </span>
  );
}

function PageStateBadge({
  state,
  deletedReason,
  deletedAt,
}: {
  state: StoragePageState;
  deletedReason: StoragePageDeletedReason;
  deletedAt: string | null;
}) {
  if (state === "deleted") {
    const tip = [
      deletedReason ? DELETED_REASON_TEXT[deletedReason] : "已软删",
      deletedAt ? `时间：${fmtTime(deletedAt)}` : null,
    ]
      .filter(Boolean)
      .join(" · ");
    return (
      <Badge variant="destructive" title={tip}>
        已软删
      </Badge>
    );
  }
  if (state === "closed") {
    return <Badge variant="secondary">已关闭</Badge>;
  }
  return <Badge variant="success">活跃</Badge>;
}

function StorageEngineBadge({
  storage,
  s3Bucket,
  s3Key,
}: {
  storage: StorageEngine;
  s3Bucket?: string | null;
  s3Key?: string | null;
}) {
  if (storage === "s3") {
    const tip = [s3Bucket && `Bucket: ${s3Bucket}`, s3Key && `Key: ${s3Key}`].filter(Boolean).join("\n");
    return (
      <span
        data-tone="arch"
        title={tip || "S3 / R2 对象存储"}
        className="inline-flex items-center rounded-full bg-tone-f px-2 py-0.5 text-[11.5px] font-semibold whitespace-nowrap text-tone-ink"
      >
        S3
      </span>
    );
  }
  return (
    <Badge variant="info" title="本地磁盘 (UPLOAD_DIR)">
      本地
    </Badge>
  );
}

function OffsetPagination({
  offset,
  limit,
  total,
  count,
  loading,
  onPrev,
  onNext,
}: {
  offset: number;
  limit: number;
  total: number;
  count: number;
  loading: boolean;
  onPrev: () => void;
  onNext: () => void;
}) {
  if (total === 0) return null;
  const start = offset + 1;
  const end = Math.min(offset + count, total);
  const canPrev = offset > 0 && !loading;
  const canNext = offset + limit < total && !loading;

  return (
    <div className="flex flex-wrap items-center justify-between gap-2 px-1 text-xs text-muted-foreground tabular-nums">
      <span>
        第 {start.toLocaleString("zh-CN")}–{end.toLocaleString("zh-CN")} 条，共 {total.toLocaleString("zh-CN")} 条
      </span>
      <div className="flex items-center gap-1.5">
        <Button type="button" size="sm" variant="outline" disabled={!canPrev} onClick={onPrev}>
          <ChevronLeft className="size-3.5" aria-hidden="true" />
          上一页
        </Button>
        <Button type="button" size="sm" variant="outline" disabled={!canNext} onClick={onNext}>
          下一页
          <ChevronRight className="size-3.5" aria-hidden="true" />
        </Button>
      </div>
    </div>
  );
}

// ---------- 子视图 1：页面存储 ----------

function PagesStoragePanel({
  orgFilter,
  onOrgFilterChange,
  orgOptions,
  reloadTick,
  onMutated,
  onFailures,
}: {
  orgFilter: string;
  onOrgFilterChange: (id: string) => void;
  orgOptions: OrgOption[];
  reloadTick: number;
  onMutated: () => void;
  onFailures: (title: string, items: FileDeleteFailure[]) => void;
}) {
  const { offset, setOffset, selectedIds, setSelectedIds, resetPageAndSelection } = useScopedOffset(orgFilter);
  const search = useDebouncedSearch(resetPageAndSelection);
  const [itemKind, setItemKind] = useState<PageKindFilter>("all");
  const [state, setState] = useState<PageStateFilter>("all");
  const [sort, setSort] = useState<AdminStoragePagesSort>("total_desc");

  const [data, setData] = useState<AdminStoragePageList | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<unknown>();
  const [confirmPages, setConfirmPages] = useState<AdminStoragePage[] | null>(null);

  const reqSeqRef = useRef(0);

  const queryUrl = useMemo(
    () =>
      `/admin/storage/pages${qs({
        q: search.debounced || undefined,
        org_id: orgFilter === "all" ? undefined : orgFilter,
        item_kind: itemKind,
        state,
        sort,
        limit: PAGE_SIZE,
        offset,
      })}`,
    [search.debounced, orgFilter, itemKind, state, sort, offset],
  );

  useEffect(() => {
    const reqId = ++reqSeqRef.current;
    setLoading(true);
    setError(undefined);
    get<AdminStoragePageList>(queryUrl)
      .then((res) => {
        if (reqId !== reqSeqRef.current) return;
        // 删空尾页时自动回退到上一有效页
        if (res.items.length === 0 && res.total > 0 && offset > 0) {
          setOffset(Math.max(0, Math.floor((res.total - 1) / PAGE_SIZE) * PAGE_SIZE));
          return;
        }
        setData(res);
      })
      .catch((e) => {
        if (reqId === reqSeqRef.current) setError(e);
      })
      .finally(() => {
        if (reqId === reqSeqRef.current) setLoading(false);
      });
  }, [queryUrl, reloadTick, offset, setOffset]);

  const items = data?.items ?? [];
  const total = data?.total ?? 0;

  const selectedList = useMemo(
    () => items.filter((it) => selectedIds.has(it.id)),
    [items, selectedIds],
  );
  const selectedTotalBytes = useMemo(
    () => selectedList.reduce((acc, it) => acc + it.total_bytes, 0),
    [selectedList],
  );
  const allOnPageSelected = items.length > 0 && selectedList.length === items.length;

  const toggleOne = (id: string, checked: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  };

  const toggleAllOnPage = (checked: boolean) => {
    setSelectedIds(checked ? new Set(items.map((x) => x.id)) : new Set());
  };

  const orgSelectOptions = useMemo(() => buildOrgSelectOptions(orgOptions, "全部工作区"), [orgOptions]);
  const hasFilters = !!(search.debounced || orgFilter !== "all" || itemKind !== "all" || state !== "all");

  return (
    <div className={cn("flex min-w-0 flex-col gap-3", selectedList.length > 0 && "pb-24 lg:pb-16")}>
      {/* 筛选栏 */}
      <div className="flex flex-wrap items-center gap-2">
        <SearchBox
          value={search.input}
          onChange={search.setInput}
          onSubmit={search.submit}
          onClear={search.clear}
          label="搜索页面"
          placeholder="搜索标题、工作区、项目或编号"
        />

        <NativeSelect
          aria-label="工作区"
          className="w-full sm:w-44"
          value={orgFilter}
          onChange={(v) => {
            resetPageAndSelection();
            onOrgFilterChange(v);
          }}
          options={orgSelectOptions}
        />

        <NativeSelect
          aria-label="业务类型"
          className="w-[calc(50%-4px)] sm:w-32"
          value={itemKind}
          onChange={(v) => {
            resetPageAndSelection();
            setItemKind(v);
          }}
          options={PAGE_KIND_OPTIONS}
        />

        <NativeSelect
          aria-label="页面状态"
          className="w-[calc(50%-4px)] sm:w-32"
          value={state}
          onChange={(v) => {
            resetPageAndSelection();
            setState(v);
          }}
          options={PAGE_STATE_OPTIONS}
        />

        <NativeSelect
          aria-label="排序方式"
          className="w-full sm:w-40"
          value={sort}
          onChange={(v) => {
            resetPageAndSelection();
            setSort(v);
          }}
          options={PAGE_SORT_OPTIONS}
        />
      </div>

      <ErrorBox error={error} />

      {loading && items.length === 0 ? (
        <ListSkeleton rows={5} />
      ) : !loading && !error && items.length === 0 ? (
        <Empty icon={<FileText />} title="没有匹配的页面记录">
          {hasFilters ? (
            <div className="grid gap-2 pt-1">
              <span>当前筛选条件下未找到页面，可尝试放宽筛选或搜索条件。</span>
              <div>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    search.clear();
                    onOrgFilterChange("all");
                    setItemKind("all");
                    setState("all");
                    resetPageAndSelection();
                  }}
                >
                  重置筛选
                </Button>
              </div>
            </div>
          ) : (
            "系统内暂无页面数据。"
          )}
        </Empty>
      ) : (
        <>
          {/* 桌面表格 */}
          <div className="hidden lg:block">
            <TableCard>
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead className="w-10">
                      <Checkbox
                        aria-label="全选当前页页面"
                        checked={allOnPageSelected}
                        onCheckedChange={(c) => toggleAllOnPage(c === true)}
                      />
                    </TableHead>
                    <TableHead>页面 / 类型与状态</TableHead>
                    <TableHead>工作区 / 项目</TableHead>
                    <TableHead className="text-right">版本数</TableHead>
                    <TableHead className="text-right">文本 + 版本</TableHead>
                    <TableHead className="text-right">附件</TableHead>
                    <TableHead className="text-right">合计占用</TableHead>
                    <TableHead className="text-right">操作</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {items.map((p) => {
                    const checked = selectedIds.has(p.id);
                    const textBytes = p.content_bytes + p.versions_bytes;
                    const canLink = p.state !== "deleted" && !!p.org_slug && !!p.project_slug;
                    return (
                      <TableRow key={p.id} data-state={checked ? "selected" : undefined}>
                        <TableCell>
                          <Checkbox
                            aria-label={`选择页面 ${p.title}`}
                            checked={checked}
                            onCheckedChange={(c) => toggleOne(p.id, c === true)}
                          />
                        </TableCell>
                        <TableCell className="max-w-[360px]">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <ItemKindBadge
                              itemKind={p.item_kind}
                              itemCode={p.item_code}
                              itemTypeName={p.item_type_name}
                              pageType={p.page_type}
                            />
                            <PageStateBadge
                              state={p.state}
                              deletedReason={p.deleted_reason}
                              deletedAt={p.deleted_at}
                            />
                          </div>
                          <div className="mt-1">
                            {canLink ? (
                              <Link
                                to={pageHref(p.org_slug, p.project_slug, p.id)}
                                className="font-semibold text-foreground underline-offset-4 [overflow-wrap:anywhere] hover:text-primary hover:underline"
                              >
                                {p.title}
                              </Link>
                            ) : (
                              <span
                                className={cn(
                                  "font-semibold [overflow-wrap:anywhere]",
                                  p.state === "deleted" ? "text-muted-foreground line-through" : "text-foreground",
                                )}
                                title={
                                  p.state === "deleted" && p.deleted_reason
                                    ? DELETED_REASON_TEXT[p.deleted_reason]
                                    : undefined
                                }
                              >
                                {p.title}
                              </span>
                            )}
                          </div>
                          <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-[11.5px] text-faint">
                            <span>{p.created_by?.display_name ?? "未知作者"}</span>
                            <span title={`更新于 ${fmtTime(p.updated_at)}`}>更新于 {fmtRel(p.updated_at)}</span>
                          </div>
                        </TableCell>
                        <TableCell className="max-w-[200px]">
                          <div className="truncate font-medium text-foreground" title={p.org_name}>
                            {p.org_name}
                          </div>
                          <div className="truncate text-xs text-muted-foreground" title={p.project_name}>
                            {p.project_name}
                          </div>
                        </TableCell>
                        <TableCell className="text-right tabular-nums">
                          <div className="font-medium">v{p.version}</div>
                          <div className="text-[11px] text-faint">{p.versions_count} 快照</div>
                        </TableCell>
                        <TableCell className="text-right tabular-nums">
                          <div className="font-medium">{fmtBytes(textBytes)}</div>
                          <div className="text-[11px] text-faint">正文 {fmtBytes(p.content_bytes)}</div>
                        </TableCell>
                        <TableCell className="text-right tabular-nums">
                          <div className="font-medium">{fmtBytes(p.file_bytes)}</div>
                          <div className="text-[11px] text-faint">
                            {p.file_count} 个
                            {p.file_count > 0 && ` (${p.local_file_count}本地/${p.s3_file_count}S3)`}
                          </div>
                        </TableCell>
                        <TableCell className="text-right font-bold tabular-nums">
                          {fmtBytes(p.total_bytes)}
                        </TableCell>
                        <TableCell className="text-right">
                          <Button
                            type="button"
                            size="sm"
                            variant="ghost-destructive"
                            onClick={() => setConfirmPages([p])}
                          >
                            永久删除
                          </Button>
                        </TableCell>
                      </TableRow>
                    );
                  })}
                </TableBody>
              </Table>
            </TableCard>
          </div>

          {/* 移动端自适应卡片列表（390px 零横向溢出） */}
          <div className="grid gap-2.5 lg:hidden">
            <MobileSelectAllBar
              allSelected={allOnPageSelected}
              onToggleAll={toggleAllOnPage}
              pageCount={items.length}
              total={total}
            />

            {items.map((p) => {
              const checked = selectedIds.has(p.id);
              const textBytes = p.content_bytes + p.versions_bytes;
              const canLink = p.state !== "deleted" && !!p.org_slug && !!p.project_slug;
              return (
                <article
                  key={p.id}
                  className={cn(
                    "surface flex min-w-0 flex-col gap-2.5 p-4",
                    checked && "ring-2 ring-primary/50",
                  )}
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex min-w-0 items-start gap-2.5">
                      <div className="pt-0.5">
                        <Checkbox
                          aria-label={`选择页面 ${p.title}`}
                          checked={checked}
                          onCheckedChange={(c) => toggleOne(p.id, c === true)}
                          className="hit-44"
                        />
                      </div>
                      <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                        <ItemKindBadge
                          itemKind={p.item_kind}
                          itemCode={p.item_code}
                          itemTypeName={p.item_type_name}
                          pageType={p.page_type}
                        />
                        <PageStateBadge
                          state={p.state}
                          deletedReason={p.deleted_reason}
                          deletedAt={p.deleted_at}
                        />
                      </div>
                    </div>
                    <Button
                      type="button"
                      size="xs"
                      variant="ghost-destructive"
                      className="hit-44 shrink-0"
                      onClick={() => setConfirmPages([p])}
                    >
                      永久删除
                    </Button>
                  </div>

                  <div className="min-w-0">
                    {canLink ? (
                      <Link
                        to={pageHref(p.org_slug, p.project_slug, p.id)}
                        className="text-[15px] leading-snug font-semibold text-foreground underline-offset-4 [overflow-wrap:anywhere] hover:text-primary hover:underline"
                      >
                        {p.title}
                      </Link>
                    ) : (
                      <span
                        className={cn(
                          "text-[15px] leading-snug font-semibold [overflow-wrap:anywhere]",
                          p.state === "deleted" ? "text-muted-foreground line-through" : "text-foreground",
                        )}
                      >
                        {p.title}
                      </span>
                    )}
                    <div className="mt-0.5 truncate text-xs text-muted-foreground">
                      {p.org_name} / {p.project_name}
                    </div>
                  </div>

                  <div className="grid grid-cols-3 gap-2 rounded-xl bg-muted/50 px-3 py-2 text-xs tabular-nums">
                    <div>
                      <div className="text-[11px] text-faint">文本 + 版本</div>
                      <div className="font-medium text-foreground">{fmtBytes(textBytes)}</div>
                    </div>
                    <div>
                      <div className="text-[11px] text-faint">附件 ({p.file_count})</div>
                      <div className="font-medium text-foreground">{fmtBytes(p.file_bytes)}</div>
                    </div>
                    <div className="text-right">
                      <div className="text-[11px] text-faint">合计占用</div>
                      <div className="font-bold text-foreground">{fmtBytes(p.total_bytes)}</div>
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-faint tabular-nums">
                    <span>
                      v{p.version} · {p.versions_count} 版本 · {p.created_by?.display_name ?? "未知"}
                    </span>
                    <span>更新于 {fmtRel(p.updated_at)}</span>
                  </div>
                </article>
              );
            })}
          </div>

          <OffsetPagination
            offset={offset}
            limit={PAGE_SIZE}
            total={total}
            count={items.length}
            loading={loading}
            onPrev={() => {
              setSelectedIds(new Set());
              setOffset((o) => Math.max(0, o - PAGE_SIZE));
            }}
            onNext={() => {
              setSelectedIds(new Set());
              setOffset((o) => o + PAGE_SIZE);
            }}
          />
        </>
      )}

      {/* 底部批量操作栏 */}
      <BatchBar
        count={selectedList.length}
        totalLoaded={items.length}
        allSelected={allOnPageSelected}
        onSelectAll={() => toggleAllOnPage(true)}
        onClear={() => setSelectedIds(new Set())}
      >
        <span className="hidden text-xs text-muted-foreground tabular-nums sm:inline">
          合计 {fmtBytes(selectedTotalBytes)}
        </span>
        <Button
          type="button"
          size="sm"
          variant="destructive"
          onClick={() => setConfirmPages(selectedList)}
        >
          <Trash2 className="size-3.5" aria-hidden="true" />
          永久删除所选页面（{fmtBytes(selectedTotalBytes)}）
        </Button>
      </BatchBar>

      {/* 高危永久删除页面确认弹窗 */}
      {confirmPages && (
        <DeletePagesConfirmDialog
          pages={confirmPages}
          onClose={() => setConfirmPages(null)}
          onDeleted={(res) => {
            setConfirmPages(null);
            setSelectedIds(new Set());
            onMutated();
            if (res.file_delete_failures.length > 0) {
              onFailures("永久删除页面时部分物理附件删除失败", res.file_delete_failures);
            } else {
              const kbHint = res.knowledge_entries_preserved > 0 ? `，保留知识库条目 ${res.knowledge_entries_preserved} 条` : "";
              toast.ok(
                `已永久删除 ${res.deleted_pages} 个页面（释放内容 ${fmtBytes(res.freed_content_bytes)}、附件 ${fmtBytes(res.freed_file_bytes)}${kbHint}）`,
              );
            }
          }}
        />
      )}
    </div>
  );
}

// ---------- 子视图 2：附件存储 ----------

function FilesStoragePanel({
  orgFilter,
  onOrgFilterChange,
  orgOptions,
  reloadTick,
  onMutated,
  onFailures,
}: {
  orgFilter: string;
  onOrgFilterChange: (id: string) => void;
  orgOptions: OrgOption[];
  reloadTick: number;
  onMutated: () => void;
  onFailures: (title: string, items: FileDeleteFailure[]) => void;
}) {
  const { offset, setOffset, selectedIds, setSelectedIds, resetPageAndSelection } = useScopedOffset(orgFilter);
  const search = useDebouncedSearch(resetPageAndSelection);
  const [storage, setStorage] = useState<FileStorageFilter>("all");
  const [itemKind, setItemKind] = useState<FileKindFilter>("all");
  const [state, setState] = useState<FileStateFilter>("all");
  const [sort, setSort] = useState<AdminStorageFilesSort>("size_desc");

  const [data, setData] = useState<AdminStorageFileList | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<unknown>();
  const [confirmFiles, setConfirmFiles] = useState<AdminStorageFile[] | null>(null);

  const reqSeqRef = useRef(0);

  const queryUrl = useMemo(
    () =>
      `/admin/storage/files${qs({
        q: search.debounced || undefined,
        org_id: orgFilter === "all" ? undefined : orgFilter,
        storage,
        item_kind: itemKind,
        state,
        sort,
        limit: PAGE_SIZE,
        offset,
      })}`,
    [search.debounced, orgFilter, storage, itemKind, state, sort, offset],
  );

  useEffect(() => {
    const reqId = ++reqSeqRef.current;
    setLoading(true);
    setError(undefined);
    get<AdminStorageFileList>(queryUrl)
      .then((res) => {
        if (reqId !== reqSeqRef.current) return;
        if (res.items.length === 0 && res.total > 0 && offset > 0) {
          setOffset(Math.max(0, Math.floor((res.total - 1) / PAGE_SIZE) * PAGE_SIZE));
          return;
        }
        setData(res);
      })
      .catch((e) => {
        if (reqId === reqSeqRef.current) setError(e);
      })
      .finally(() => {
        if (reqId === reqSeqRef.current) setLoading(false);
      });
  }, [queryUrl, reloadTick, offset, setOffset]);

  const items = data?.items ?? [];
  const total = data?.total ?? 0;

  const selectedList = useMemo(
    () => items.filter((it) => selectedIds.has(it.id)),
    [items, selectedIds],
  );
  const selectedTotalBytes = useMemo(
    () => selectedList.reduce((acc, it) => acc + it.size, 0),
    [selectedList],
  );
  const allOnPageSelected = items.length > 0 && selectedList.length === items.length;

  const toggleOne = (id: string, checked: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  };

  const toggleAllOnPage = (checked: boolean) => {
    setSelectedIds(checked ? new Set(items.map((x) => x.id)) : new Set());
  };

  const orgSelectOptions = useMemo(() => buildOrgSelectOptions(orgOptions, "全部工作区"), [orgOptions]);
  const hasFilters = !!(search.debounced || orgFilter !== "all" || storage !== "all" || itemKind !== "all" || state !== "all");

  return (
    <div className={cn("flex min-w-0 flex-col gap-3", selectedList.length > 0 && "pb-24 lg:pb-16")}>
      {/* 筛选栏 */}
      <div className="flex flex-wrap items-center gap-2">
        <SearchBox
          value={search.input}
          onChange={search.setInput}
          onSubmit={search.submit}
          onClear={search.clear}
          label="搜索附件"
          placeholder="搜索文件名、storage_key 或关联页面"
        />

        <NativeSelect
          aria-label="工作区"
          className="w-full sm:w-44"
          value={orgFilter}
          onChange={(v) => {
            resetPageAndSelection();
            onOrgFilterChange(v);
          }}
          options={orgSelectOptions}
        />

        <NativeSelect
          aria-label="存储位置"
          className="w-[calc(50%-4px)] sm:w-32"
          value={storage}
          onChange={(v) => {
            resetPageAndSelection();
            setStorage(v);
          }}
          options={FILE_STORAGE_OPTIONS}
        />

        <NativeSelect
          aria-label="所属类型"
          className="w-[calc(50%-4px)] sm:w-32"
          value={itemKind}
          onChange={(v) => {
            resetPageAndSelection();
            setItemKind(v);
          }}
          options={FILE_KIND_OPTIONS}
        />

        <NativeSelect
          aria-label="关联页面状态"
          className="w-[calc(50%-4px)] sm:w-32"
          value={state}
          onChange={(v) => {
            resetPageAndSelection();
            setState(v);
          }}
          options={FILE_STATE_OPTIONS}
        />

        <NativeSelect
          aria-label="排序方式"
          className="w-[calc(50%-4px)] sm:w-32"
          value={sort}
          onChange={(v) => {
            resetPageAndSelection();
            setSort(v);
          }}
          options={FILE_SORT_OPTIONS}
        />
      </div>

      <ErrorBox error={error} />

      {loading && items.length === 0 ? (
        <ListSkeleton rows={5} />
      ) : !loading && !error && items.length === 0 ? (
        <Empty icon={<Paperclip />} title="没有匹配的附件记录">
          {hasFilters ? (
            <div className="grid gap-2 pt-1">
              <span>当前筛选条件下未找到附件，可尝试放宽条件。</span>
              <div>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    search.clear();
                    onOrgFilterChange("all");
                    setStorage("all");
                    setItemKind("all");
                    setState("all");
                    resetPageAndSelection();
                  }}
                >
                  重置筛选
                </Button>
              </div>
            </div>
          ) : (
            "系统内暂无现役附件数据。"
          )}
        </Empty>
      ) : (
        <>
          {/* 桌面表格 */}
          <div className="hidden lg:block">
            <TableCard>
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead className="w-10">
                      <Checkbox
                        aria-label="全选当前页附件"
                        checked={allOnPageSelected}
                        onCheckedChange={(c) => toggleAllOnPage(c === true)}
                      />
                    </TableHead>
                    <TableHead>文件名 / MIME 与 Key</TableHead>
                    <TableHead>位置</TableHead>
                    <TableHead className="text-right">大小</TableHead>
                    <TableHead>所属工作区 / 项目 / 关联页面</TableHead>
                    <TableHead>上传者与时间</TableHead>
                    <TableHead className="text-right">操作</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {items.map((f) => {
                    const checked = selectedIds.has(f.id);
                    const canLink = !f.deleted && !!f.org_slug && !!f.project_slug;
                    return (
                      <TableRow key={f.id} data-state={checked ? "selected" : undefined}>
                        <TableCell>
                          <Checkbox
                            aria-label={`选择附件 ${f.name}`}
                            checked={checked}
                            onCheckedChange={(c) => toggleOne(f.id, c === true)}
                          />
                        </TableCell>
                        <TableCell className="max-w-[300px]">
                          <div className="font-semibold text-foreground [overflow-wrap:anywhere]">{f.name}</div>
                          <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-[11.5px] text-faint">
                            <span className="truncate">{f.content_type || "application/octet-stream"}</span>
                            <code className="max-w-[160px] truncate rounded bg-muted px-1 py-px text-[11px]" title={f.storage_key}>
                              {f.storage_key}
                            </code>
                          </div>
                        </TableCell>
                        <TableCell>
                          <StorageEngineBadge storage={f.storage} s3Bucket={f.s3_bucket} s3Key={f.s3_key} />
                        </TableCell>
                        <TableCell className="text-right font-bold whitespace-nowrap tabular-nums">
                          {fmtBytes(f.size)}
                        </TableCell>
                        <TableCell className="max-w-[320px]">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <ItemKindBadge
                              itemKind={f.item_kind}
                              itemCode={f.item_code}
                              itemTypeName={f.item_type_name}
                            />
                            {f.deleted && (
                              <Badge variant="destructive" title={f.deleted_at ? `软删于 ${fmtTime(f.deleted_at)}` : undefined}>
                                页面已软删
                              </Badge>
                            )}
                          </div>
                          <div className="mt-1">
                            {canLink ? (
                              <Link
                                to={pageHref(f.org_slug, f.project_slug, f.page_id)}
                                className="text-[13px] font-medium text-foreground underline-offset-4 [overflow-wrap:anywhere] hover:text-primary hover:underline"
                              >
                                {f.page_title}
                              </Link>
                            ) : (
                              <span
                                className={cn(
                                  "text-[13px] font-medium [overflow-wrap:anywhere]",
                                  f.deleted ? "text-muted-foreground line-through" : "text-foreground",
                                )}
                              >
                                {f.page_title}
                              </span>
                            )}
                          </div>
                          <div className="truncate text-[11.5px] text-faint">
                            {f.org_name} / {f.project_name}
                          </div>
                        </TableCell>
                        <TableCell className="whitespace-nowrap">
                          <div className="text-[13px] font-medium text-foreground">
                            {f.uploaded_by?.display_name ?? "未知用户"}
                          </div>
                          <div className="text-xs text-faint tabular-nums" title={fmtTime(f.created_at)}>
                            {fmtRel(f.created_at)}
                          </div>
                        </TableCell>
                        <TableCell className="text-right">
                          <Button
                            type="button"
                            size="sm"
                            variant="ghost-destructive"
                            onClick={() => setConfirmFiles([f])}
                          >
                            永久删除
                          </Button>
                        </TableCell>
                      </TableRow>
                    );
                  })}
                </TableBody>
              </Table>
            </TableCard>
          </div>

          {/* 移动端自适应卡片列表（390px 零横向溢出） */}
          <div className="grid gap-2.5 lg:hidden">
            <MobileSelectAllBar
              allSelected={allOnPageSelected}
              onToggleAll={toggleAllOnPage}
              pageCount={items.length}
              total={total}
            />

            {items.map((f) => {
              const checked = selectedIds.has(f.id);
              const canLink = !f.deleted && !!f.org_slug && !!f.project_slug;
              return (
                <article
                  key={f.id}
                  className={cn(
                    "surface flex min-w-0 flex-col gap-2.5 p-4",
                    checked && "ring-2 ring-primary/50",
                  )}
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex min-w-0 items-start gap-2.5">
                      <div className="pt-0.5">
                        <Checkbox
                          aria-label={`选择附件 ${f.name}`}
                          checked={checked}
                          onCheckedChange={(c) => toggleOne(f.id, c === true)}
                          className="hit-44"
                        />
                      </div>
                      <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                        <StorageEngineBadge storage={f.storage} s3Bucket={f.s3_bucket} s3Key={f.s3_key} />
                        <span className="rounded-full bg-secondary px-2 py-0.5 text-xs font-bold tabular-nums">
                          {fmtBytes(f.size)}
                        </span>
                      </div>
                    </div>
                    <Button
                      type="button"
                      size="xs"
                      variant="ghost-destructive"
                      className="hit-44 shrink-0"
                      onClick={() => setConfirmFiles([f])}
                    >
                      永久删除
                    </Button>
                  </div>

                  <div className="min-w-0">
                    <div className="text-[14.5px] leading-snug font-semibold text-foreground [overflow-wrap:anywhere]">
                      {f.name}
                    </div>
                    <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-[11px] text-faint">
                      <span className="[overflow-wrap:anywhere]">{f.content_type || "application/octet-stream"}</span>
                      <code className="max-w-full truncate rounded bg-muted px-1 py-px">{f.storage_key}</code>
                    </div>
                  </div>

                  <div className="grid gap-1 rounded-xl bg-muted/50 px-3 py-2 text-xs">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <ItemKindBadge
                        itemKind={f.item_kind}
                        itemCode={f.item_code}
                        itemTypeName={f.item_type_name}
                      />
                      {f.deleted && <Badge variant="destructive">页面已软删</Badge>}
                    </div>
                    {canLink ? (
                      <Link
                        to={pageHref(f.org_slug, f.project_slug, f.page_id)}
                        className="font-medium text-foreground underline-offset-4 [overflow-wrap:anywhere] hover:text-primary hover:underline"
                      >
                        {f.page_title}
                      </Link>
                    ) : (
                      <span className="font-medium text-muted-foreground [overflow-wrap:anywhere]">
                        {f.page_title}
                      </span>
                    )}
                    <div className="truncate text-[11px] text-faint">
                      {f.org_name} / {f.project_name}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-faint tabular-nums">
                    <span>上传：{f.uploaded_by?.display_name ?? "未知用户"}</span>
                    <span>{fmtTime(f.created_at)}</span>
                  </div>
                </article>
              );
            })}
          </div>

          <OffsetPagination
            offset={offset}
            limit={PAGE_SIZE}
            total={total}
            count={items.length}
            loading={loading}
            onPrev={() => {
              setSelectedIds(new Set());
              setOffset((o) => Math.max(0, o - PAGE_SIZE));
            }}
            onNext={() => {
              setSelectedIds(new Set());
              setOffset((o) => o + PAGE_SIZE);
            }}
          />
        </>
      )}

      {/* 底部批量操作栏 */}
      <BatchBar
        count={selectedList.length}
        totalLoaded={items.length}
        allSelected={allOnPageSelected}
        onSelectAll={() => toggleAllOnPage(true)}
        onClear={() => setSelectedIds(new Set())}
      >
        <span className="hidden text-xs text-muted-foreground tabular-nums sm:inline">
          预计释放 {fmtBytes(selectedTotalBytes)}
        </span>
        <Button
          type="button"
          size="sm"
          variant="destructive"
          onClick={() => setConfirmFiles(selectedList)}
        >
          <Trash2 className="size-3.5" aria-hidden="true" />
          永久删除所选附件（{fmtBytes(selectedTotalBytes)}）
        </Button>
      </BatchBar>

      {/* 高危永久删除附件确认弹窗 */}
      {confirmFiles && (
        <DeleteFilesConfirmDialog
          files={confirmFiles}
          onClose={() => setConfirmFiles(null)}
          onDeleted={(res) => {
            setConfirmFiles(null);
            setSelectedIds(new Set());
            onMutated();
            if (res.file_delete_failures.length > 0) {
              onFailures("永久删除附件时部分物理文件删除失败", res.file_delete_failures);
            } else {
              toast.ok(`已永久删除 ${res.deleted_files} 个附件（释放 ${fmtBytes(res.freed_bytes)}）`);
            }
          }}
        />
      )}
    </div>
  );
}

// ---------- 高危确认弹窗：永久删除页面 ----------

function DeletePagesConfirmDialog({
  pages,
  onClose,
  onDeleted,
}: {
  pages: AdminStoragePage[];
  onClose: () => void;
  onDeleted: (res: PurgePagesResult) => void;
}) {
  const [ack, setAck] = useState(false);
  const act = useAction();

  const stats = useMemo(() => {
    let docs = 0;
    let stories = 0;
    let bugs = 0;
    let activeCount = 0;
    let versions = 0;
    let fileCount = 0;
    let localFiles = 0;
    let localBytes = 0;
    let s3Files = 0;
    let s3Bytes = 0;
    let contentBytes = 0;
    let totalBytes = 0;
    for (const p of pages) {
      if (p.item_kind === "bug") bugs++;
      else if (p.item_kind === "story") stories++;
      else docs++;
      if (p.state !== "deleted") activeCount++;
      versions += p.versions_count;
      fileCount += p.file_count;
      localFiles += p.local_file_count;
      localBytes += p.local_file_bytes;
      s3Files += p.s3_file_count;
      s3Bytes += p.s3_file_bytes;
      contentBytes += p.content_bytes + p.versions_bytes;
      totalBytes += p.total_bytes;
    }
    return { docs, stories, bugs, activeCount, versions, fileCount, localFiles, localBytes, s3Files, s3Bytes, contentBytes, totalBytes };
  }, [pages]);

  const handleConfirm = () => {
    if (!ack || act.busy) return;
    void act.run(async () => {
      const res = await del<PurgePagesResult>("/admin/storage/pages", {
        ids: pages.map((p) => p.id),
      });
      onDeleted(res);
    });
  };

  return (
    <AlertDialog open onOpenChange={(open) => !open && !act.busy && onClose()}>
      <AlertDialogContent
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-lg"
        onEscapeKeyDown={(e) => act.busy && e.preventDefault()}
      >
        <AlertDialogHeader>
          <AlertDialogTitle className="flex items-center gap-2 text-destructive">
            <AlertTriangle className="size-5 shrink-0" aria-hidden="true" />
            确认永久删除 {pages.length} 个页面？
          </AlertDialogTitle>
          <AlertDialogDescription>
            此操作不可恢复，将从数据库及本地/S3 存储永久删除；已提炼到知识库的条目会保留。
          </AlertDialogDescription>
        </AlertDialogHeader>

        <div className="grid gap-3 text-sm">
          {/* 影响汇总 */}
          <div className="grid gap-2 rounded-xl border bg-muted/45 p-3.5 text-xs tabular-nums">
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">即将永久销毁页面</span>
              <span className="font-semibold text-foreground">
                {pages.length} 页（文档 {stats.docs} · 需求 {stats.stories} · BUG {stats.bugs}）
              </span>
            </div>
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">历史版本快照</span>
              <span className="font-semibold text-foreground">
                {stats.versions.toLocaleString("zh-CN")} 个（{fmtBytes(stats.contentBytes)}）
              </span>
            </div>
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">关联物理附件</span>
              <span className="font-semibold text-foreground">
                {stats.fileCount} 个（本地 {stats.localFiles} / {fmtBytes(stats.localBytes)} · S3 {stats.s3Files} / {fmtBytes(stats.s3Bytes)}）
              </span>
            </div>
            <div className="flex items-center justify-between gap-2 border-t pt-2 text-[13px]">
              <span className="font-medium text-foreground">预计释放总空间</span>
              <span className="font-bold text-destructive">{fmtBytes(stats.totalBytes)}</span>
            </div>
          </div>

          {stats.activeCount > 0 && (
            <Notice tone="warning">
              <span>
                其中包含 <b>{stats.activeCount}</b> 个尚未软删的活跃/已关闭页面，删除后成员将立即无法访问，评论、任务树与提交记录同步销毁。
              </span>
            </Notice>
          )}

          {/* 受影响页面预览 */}
          <div className="grid gap-1 text-xs">
            <span className="font-medium text-muted-foreground">待删除清单预览：</span>
            <ul className="max-h-28 overflow-y-auto rounded-lg border bg-card/60 px-3 py-2">
              {pages.slice(0, 6).map((p) => (
                <li key={p.id} className="flex items-center justify-between gap-2 py-0.5">
                  <span className="min-w-0 truncate font-medium text-foreground">
                    {p.item_code ? `[${p.item_code}] ` : ""}
                    {p.title}
                  </span>
                  <span className="shrink-0 text-faint tabular-nums">{fmtBytes(p.total_bytes)}</span>
                </li>
              ))}
              {pages.length > 6 && (
                <li className="pt-0.5 text-faint">……及其他 {pages.length - 6} 个页面</li>
              )}
            </ul>
          </div>

          <div className="flex items-start gap-2 rounded-lg border border-success/30 bg-success/8 px-3 py-2 text-xs text-foreground">
            <ShieldCheck className="mt-0.5 size-4 shrink-0 text-success" aria-hidden="true" />
            <span>已提炼到知识库的条目（knowledge_entries）不受影响，将继续保留。</span>
          </div>

          <div className="rounded-lg border border-destructive/25 bg-destructive/[0.03] px-3 py-2.5">
            <CheckField checked={ack} onChange={setAck}>
              <span className="font-medium text-foreground">我已知晓此操作不可恢复</span>
            </CheckField>
          </div>

          <ErrorBox error={act.error} />
        </div>

        <AlertDialogFooter>
          <AlertDialogCancel disabled={act.busy}>取消</AlertDialogCancel>
          <Button
            type="button"
            variant="destructive"
            loading={act.busy}
            disabled={!ack || act.busy}
            onClick={handleConfirm}
          >
            确认永久删除
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

// ---------- 高危确认弹窗：永久删除附件 ----------

function DeleteFilesConfirmDialog({
  files,
  onClose,
  onDeleted,
}: {
  files: AdminStorageFile[];
  onClose: () => void;
  onDeleted: (res: DeleteFilesResult) => void;
}) {
  const [ack, setAck] = useState(false);
  const act = useAction();

  const stats = useMemo(() => {
    let localCount = 0;
    let localBytes = 0;
    let s3Count = 0;
    let s3Bytes = 0;
    let totalBytes = 0;
    for (const f of files) {
      if (f.storage === "s3") {
        s3Count++;
        s3Bytes += f.size;
      } else {
        localCount++;
        localBytes += f.size;
      }
      totalBytes += f.size;
    }
    return { localCount, localBytes, s3Count, s3Bytes, totalBytes };
  }, [files]);

  const handleConfirm = () => {
    if (!ack || act.busy) return;
    void act.run(async () => {
      const res = await del<DeleteFilesResult>("/admin/storage/files", {
        ids: files.map((f) => f.id),
      });
      onDeleted(res);
    });
  };

  return (
    <AlertDialog open onOpenChange={(open) => !open && !act.busy && onClose()}>
      <AlertDialogContent
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-lg"
        onEscapeKeyDown={(e) => act.busy && e.preventDefault()}
      >
        <AlertDialogHeader>
          <AlertDialogTitle className="flex items-center gap-2 text-destructive">
            <AlertTriangle className="size-5 shrink-0" aria-hidden="true" />
            确认永久删除 {files.length} 个附件？
          </AlertDialogTitle>
          <AlertDialogDescription>
            此操作不可恢复，将从数据库及本地/S3 存储永久删除所选文件；关联的需求、BUG 与页面正文仍保留。
          </AlertDialogDescription>
        </AlertDialogHeader>

        <div className="grid gap-3 text-sm">
          <div className="grid gap-2 rounded-xl border bg-muted/45 p-3.5 text-xs tabular-nums">
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">附件总数量</span>
              <span className="font-semibold text-foreground">{files.length} 个</span>
            </div>
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">本地磁盘分布</span>
              <span className="font-semibold text-foreground">
                {stats.localCount} 个（{fmtBytes(stats.localBytes)}）
              </span>
            </div>
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">S3 对象存储分布</span>
              <span className="font-semibold text-foreground">
                {stats.s3Count} 个（{fmtBytes(stats.s3Bytes)}）
              </span>
            </div>
            <div className="flex items-center justify-between gap-2 border-t pt-2 text-[13px]">
              <span className="font-medium text-foreground">预计释放总空间</span>
              <span className="font-bold text-destructive">{fmtBytes(stats.totalBytes)}</span>
            </div>
          </div>

          <div className="grid gap-1 text-xs">
            <span className="font-medium text-muted-foreground">待删除附件预览：</span>
            <ul className="max-h-28 overflow-y-auto rounded-lg border bg-card/60 px-3 py-2">
              {files.slice(0, 6).map((f) => (
                <li key={f.id} className="flex items-center justify-between gap-2 py-0.5">
                  <span className="min-w-0 truncate font-medium text-foreground">{f.name}</span>
                  <span className="shrink-0 text-faint tabular-nums">
                    {f.storage === "s3" ? "S3" : "本地"} · {fmtBytes(f.size)}
                  </span>
                </li>
              ))}
              {files.length > 6 && (
                <li className="pt-0.5 text-faint">……及其他 {files.length - 6} 个文件</li>
              )}
            </ul>
          </div>

          <div className="rounded-lg border border-destructive/25 bg-destructive/[0.03] px-3 py-2.5">
            <CheckField checked={ack} onChange={setAck}>
              <span className="font-medium text-foreground">我已知晓此操作不可恢复</span>
            </CheckField>
          </div>

          <ErrorBox error={act.error} />
        </div>

        <AlertDialogFooter>
          <AlertDialogCancel disabled={act.busy}>取消</AlertDialogCancel>
          <Button
            type="button"
            variant="destructive"
            loading={act.busy}
            disabled={!ack || act.busy}
            onClick={handleConfirm}
          >
            确认永久删除
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

// ---------- 快捷清理：一键清理已软删页面 ----------

function PurgeDeletedPagesDialog({
  summary,
  orgOptions,
  defaultOrgId,
  onClose,
  onDone,
}: {
  summary: AdminStorageSummary;
  orgOptions: OrgOption[];
  defaultOrgId: string;
  onClose: () => void;
  onDone: (res: PurgeDeletedPagesResult) => void;
}) {
  const [targetOrgId, setTargetOrgId] = useState(defaultOrgId);
  const [olderThanDays, setOlderThanDays] = useState("0");
  const [ack, setAck] = useState(false);
  const [lastResult, setLastResult] = useState<PurgeDeletedPagesResult | null>(null);
  const act = useAction();

  const { reclaimable } = summary;
  const estTotal = reclaimable.deleted_pages_content_bytes + reclaimable.deleted_pages_file_bytes;
  const orgSelectOptions = useMemo(() => buildOrgSelectOptions(orgOptions, "全站所有工作区"), [orgOptions]);

  const handleSubmit = () => {
    if (!ack || act.busy) return;
    void act.run(async () => {
      const daysNum = Number(olderThanDays);
      const res = await post<PurgeDeletedPagesResult>("/admin/storage/purge-deleted-pages", {
        org_id: targetOrgId === "all" ? null : targetOrgId,
        older_than_days: daysNum > 0 ? daysNum : null,
        limit: 200,
      });
      onDone(res);
      if (res.remaining_deleted_pages > 0) {
        setLastResult(res);
        setAck(false);
        toast.ok(
          `本批已永久清理 ${res.deleted_pages} 页（释放 ${fmtBytes(res.freed_content_bytes + res.freed_file_bytes)}），还有 ${res.remaining_deleted_pages} 页待清理`,
        );
      } else {
        toast.ok(
          res.deleted_pages > 0
            ? `已全部清理 ${res.deleted_pages} 个软删页面（释放内容 ${fmtBytes(res.freed_content_bytes)}、附件 ${fmtBytes(res.freed_file_bytes)}）`
            : "当前筛选范围内没有需要清理的软删页面",
        );
        onClose();
      }
    });
  };

  return (
    <AlertDialog open onOpenChange={(open) => !open && !act.busy && onClose()}>
      <AlertDialogContent
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-lg"
        onEscapeKeyDown={(e) => act.busy && e.preventDefault()}
      >
        <AlertDialogHeader>
          <AlertDialogTitle className="flex items-center gap-2 text-destructive">
            <Trash2 className="size-5 shrink-0" aria-hidden="true" />
            清理已软删页面
          </AlertDialogTitle>
          <AlertDialogDescription>
            永久清除自身软删、所属项目软删或所属工作区软删的页面（含版本与物理附件）；单次最多清理 200 页，已提炼到知识库的条目会保留。
          </AlertDialogDescription>
        </AlertDialogHeader>

        <div className="grid gap-3 text-sm">
          <div className="grid gap-2 rounded-xl border bg-muted/45 p-3.5 text-xs tabular-nums">
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">全站待清理软删页面</span>
              <span className="font-semibold text-foreground">{reclaimable.deleted_pages_count} 页</span>
            </div>
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">关联附件</span>
              <span className="font-semibold text-foreground">
                {reclaimable.deleted_pages_files_count} 个（{fmtBytes(reclaimable.deleted_pages_file_bytes)}）
              </span>
            </div>
            <div className="flex items-center justify-between gap-2 border-t pt-2 text-[13px]">
              <span className="font-medium text-foreground">预计全站可释放</span>
              <span className="font-bold text-destructive">{fmtBytes(estTotal)}</span>
            </div>
          </div>

          <div className="grid gap-3 sm:grid-cols-2">
            <label className="grid gap-1.5 text-xs">
              <span className="font-medium text-muted-foreground">清理范围（工作区）</span>
              <NativeSelect
                aria-label="清理工作区范围"
                value={targetOrgId}
                disabled={act.busy}
                onChange={setTargetOrgId}
                options={orgSelectOptions}
              />
            </label>
            <label className="grid gap-1.5 text-xs">
              <span className="font-medium text-muted-foreground">软删时间门槛</span>
              <NativeSelect
                aria-label="软删时间门槛"
                value={olderThanDays}
                disabled={act.busy}
                onChange={setOlderThanDays}
                options={PURGE_DAYS_OPTIONS}
              />
            </label>
          </div>

          {lastResult && lastResult.remaining_deleted_pages > 0 && (
            <Notice tone="warning">
              <span>
                上批已清理 <b>{lastResult.deleted_pages}</b> 页（释放 {fmtBytes(lastResult.freed_content_bytes + lastResult.freed_file_bytes)}），
                当前条件仍剩余 <b>{lastResult.remaining_deleted_pages}</b> 页待清理。如需继续，请重新勾选确认并点击清理。
              </span>
            </Notice>
          )}

          <div className="rounded-lg border border-destructive/25 bg-destructive/[0.03] px-3 py-2.5">
            <CheckField checked={ack} onChange={setAck}>
              <span className="font-medium text-foreground">我已知晓此操作不可恢复</span>
            </CheckField>
          </div>

          <ErrorBox error={act.error} />
        </div>

        <AlertDialogFooter>
          <AlertDialogCancel disabled={act.busy}>取消</AlertDialogCancel>
          <Button
            type="button"
            variant="destructive"
            loading={act.busy}
            disabled={!ack || act.busy}
            onClick={handleSubmit}
          >
            {lastResult && lastResult.remaining_deleted_pages > 0 ? "继续清理下一批" : "确认清理（最多 200 页）"}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

// ---------- 本地孤儿文件扫描与清理弹窗 ----------

function OrphansDialog({
  onClose,
  onCleaned,
}: {
  onClose: () => void;
  onCleaned: () => void;
}) {
  const orphansLoad = useLoad(() => get<AdminStorageOrphanList>("/admin/storage/orphans?limit=200"), []);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(() => new Set());
  const [ack, setAck] = useState(false);
  const [cleanResult, setCleanResult] = useState<CleanOrphansResult | null>(null);
  const act = useAction();

  const data = orphansLoad.data;
  const items = data?.items ?? [];

  useEffect(() => {
    setSelectedKeys(new Set());
    setAck(false);
  }, [data?.items]);

  const selectedBytes = useMemo(
    () => items.filter((it) => selectedKeys.has(it.key)).reduce((sum, it) => sum + it.size, 0),
    [items, selectedKeys],
  );
  const allSelected = items.length > 0 && selectedKeys.size === items.length;

  const toggleOne = (key: string, checked: boolean) => {
    setSelectedKeys((prev) => {
      const next = new Set(prev);
      if (checked) next.add(key);
      else next.delete(key);
      return next;
    });
  };

  const toggleAll = (checked: boolean) => {
    setSelectedKeys(checked ? new Set(items.map((x) => x.key)) : new Set());
  };

  const runClean = (mode: "selected" | "all") => {
    if (!ack || act.busy) return;
    const keys = mode === "selected" ? Array.from(selectedKeys) : null;
    if (mode === "selected" && (!keys || keys.length === 0)) return;
    void act.run(async () => {
      const res = await post<CleanOrphansResult>("/admin/storage/orphans/clean", { keys });
      setCleanResult(res);
      setAck(false);
      orphansLoad.reload();
      onCleaned();
      if (res.failures.length === 0) {
        toast.ok(
          `已清理 ${res.cleaned_count} 个孤儿文件，释放 ${fmtBytes(res.freed_bytes)}${res.skipped_count > 0 ? `（安全跳过 ${res.skipped_count} 个）` : ""}`,
        );
      } else {
        toast.err(`清理完成 ${res.cleaned_count} 个，另有 ${res.failures.length} 个文件清理失败`);
      }
    });
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !act.busy && onClose()}>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <HardDrive className="size-5 shrink-0 text-primary" aria-hidden="true" />
            本地孤儿文件核查与清理
          </DialogTitle>
          <DialogDescription>
            扫描本地上传目录中不被任何数据库记录引用的孤儿文件与陈旧上传碎片（.part）。
          </DialogDescription>
        </DialogHeader>

        <div className="grid min-w-0 gap-3 text-sm">
          <ErrorBox error={orphansLoad.error || act.error} />

          {orphansLoad.loading && !data ? (
            <ListSkeleton rows={4} />
          ) : data ? (
            <>
              <div className="grid gap-2 rounded-xl border bg-muted/45 p-3.5 text-xs tabular-nums">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-muted-foreground">扫描目录</span>
                  <code className="max-w-full truncate rounded bg-card px-2 py-0.5 text-[11.5px] font-medium" title={data.upload_dir}>
                    {data.upload_dir || "—"}
                  </code>
                </div>
                <div className="flex items-center justify-between gap-2">
                  <span className="text-muted-foreground">可清理孤儿文件</span>
                  <span className="font-semibold text-foreground">
                    {data.total_count} 个（合计 {fmtBytes(data.total_bytes)}）
                  </span>
                </div>
              </div>

              <Notice tone="info">
                <span>
                  <b>10 分钟保护窗生效中</b>：近 10 分钟内新建或修改的磁盘文件已自动跳过（本次共保护{" "}
                  <b className="tabular-nums">{data.protected_recent_count}</b> 个近期文件），防止误删正在流式上传的临时文件。
                </span>
              </Notice>

              {data.truncated && (
                <Notice tone="warning">
                  孤儿文件数量超过 200 条，列表中仅按大小倒序展示前 200 条；点击「清理全部」单次最多清理 500 个。
                </Notice>
              )}

              {cleanResult && (
                <Notice tone={cleanResult.failures.length > 0 ? "warning" : "success"}>
                  <div className="grid gap-1 text-xs">
                    <div>
                      上次清理：成功 <b>{cleanResult.cleaned_count}</b> 个（释放 {fmtBytes(cleanResult.freed_bytes)}），
                      安全跳过 {cleanResult.skipped_count} 个，剩余 {cleanResult.remaining_count} 个。
                    </div>
                    {cleanResult.failures.length > 0 && (
                      <ul className="mt-1 list-disc pl-4 text-destructive">
                        {cleanResult.failures.map((f, idx) => (
                          <li key={idx} className="[overflow-wrap:anywhere]">
                            {typeof f === "string" ? f : `${f.key}：${f.reason}`}
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                </Notice>
              )}

              {items.length === 0 ? (
                <Empty icon={<ShieldCheck />} title="本地目录很干净">
                  当前没有发现超过 10 分钟保护窗的孤儿文件。
                </Empty>
              ) : (
                <>
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <CheckField checked={allSelected} onChange={toggleAll}>
                      全选已加载（{items.length} 个）
                    </CheckField>
                    <Button
                      type="button"
                      size="xs"
                      variant="ghost"
                      disabled={orphansLoad.loading || act.busy}
                      onClick={orphansLoad.reload}
                    >
                      <RefreshCw className={cn("size-3.5", orphansLoad.loading && "animate-spin")} aria-hidden="true" />
                      重新扫描
                    </Button>
                  </div>

                  <div className="max-h-64 overflow-y-auto rounded-xl border">
                    <ul className="divide-y">
                      {items.map((o) => {
                        const checked = selectedKeys.has(o.key);
                        return (
                          <li
                            key={o.key}
                            className={cn(
                              "flex items-start justify-between gap-3 px-3.5 py-2.5 text-xs",
                              checked && "bg-primary-soft/50",
                            )}
                          >
                            <div className="flex min-w-0 items-start gap-2.5">
                              <div className="pt-0.5">
                                <Checkbox
                                  aria-label={`选择孤儿文件 ${o.key}`}
                                  checked={checked}
                                  onCheckedChange={(c) => toggleOne(o.key, c === true)}
                                />
                              </div>
                              <div className="min-w-0">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <code className="font-mono text-[12px] font-medium text-foreground [overflow-wrap:anywhere]">
                                    {o.key}
                                  </code>
                                  {o.is_part && <Badge variant="warning">.part 残留</Badge>}
                                </div>
                                <div className="mt-0.5 text-[11px] text-faint tabular-nums">
                                  修改于 {fmtTime(o.modified_at)}
                                </div>
                              </div>
                            </div>
                            <span className="shrink-0 font-semibold whitespace-nowrap text-foreground tabular-nums">
                              {fmtBytes(o.size)}
                            </span>
                          </li>
                        );
                      })}
                    </ul>
                  </div>

                  <div className="rounded-lg border border-destructive/25 bg-destructive/[0.03] px-3 py-2.5">
                    <CheckField checked={ack} onChange={setAck}>
                      <span className="text-xs font-medium text-foreground">
                        我已知晓孤儿文件删除后不可恢复（删除前一刻后端会再次校验保护窗与数据库引用）
                      </span>
                    </CheckField>
                  </div>
                </>
              )}
            </>
          ) : null}
        </div>

        <DialogFooter className="gap-2">
          <Button type="button" variant="outline" disabled={act.busy} onClick={onClose}>
            关闭
          </Button>
          {items.length > 0 && (
            <>
              <Button
                type="button"
                variant="outline"
                loading={act.busy}
                disabled={!ack || act.busy || selectedKeys.size === 0}
                onClick={() => runClean("selected")}
              >
                清理所选（{selectedKeys.size} 个 · {fmtBytes(selectedBytes)}）
              </Button>
              <Button
                type="button"
                variant="destructive"
                loading={act.busy}
                disabled={!ack || act.busy}
                onClick={() => runClean("all")}
              >
                清理全部（最多 500 个）
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

// ---------- 部分物理文件删除失败告警弹窗 ----------

function FileDeleteFailuresDialog({
  title,
  items,
  onClose,
}: {
  title: string;
  items: FileDeleteFailure[];
  onClose: () => void;
}) {
  return (
    <AlertDialog open onOpenChange={(open) => !open && onClose()}>
      <AlertDialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-xl">
        <AlertDialogHeader>
          <AlertDialogTitle className="flex items-center gap-2 text-warning">
            <AlertTriangle className="size-5 shrink-0" aria-hidden="true" />
            {title}
          </AlertDialogTitle>
          <AlertDialogDescription>
            数据库元数据记录已清理，但以下 {items.length} 个底层物理文件或对象删除失败。请核对「系统管理 → 系统设置 → 附件存储」中的 S3/R2 凭据与权限，或稍后通过孤儿清理工具处理。
          </AlertDialogDescription>
        </AlertDialogHeader>

        <ul className="max-h-72 divide-y overflow-y-auto rounded-xl border bg-muted/35 text-xs">
          {items.map((f) => (
            <li key={f.file_id || f.storage_key} className="grid gap-1 px-3.5 py-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-1.5">
                  <StorageEngineBadge storage={f.storage} />
                  <span className="font-semibold text-foreground [overflow-wrap:anywhere]">{f.name}</span>
                </div>
                <span className="shrink-0 text-faint tabular-nums">{fmtBytes(f.size)}</span>
              </div>
              <code className="text-[11px] text-muted-foreground [overflow-wrap:anywhere]">{f.storage_key}</code>
              <p className="text-destructive [overflow-wrap:anywhere]">{f.reason}</p>
            </li>
          ))}
        </ul>

        <AlertDialogFooter>
          <AlertDialogCancel>我知道了</AlertDialogCancel>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
