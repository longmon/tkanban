// 知识库 /kb：大模型把管理员点选的（或自动模式下已完成的）需求、Bug、文档页面（报告、知识文档、流程图、架构图、接口文档）、成员通过 MCP 提交的内容提炼成大白话（api.md §7.13）。
// 注意与页面类型 knowledge「知识文档」区分：这里是 AI 提炼后的大白话知识库，可与「项目文档」顺畅往返。筛选写在地址栏（q、type），项目沿用全局 ?project=。
// /kb/:id 详情：完整摘要、来源、状态；项目 editor 以上可编辑（改后变为「人工修改」，来源更新不再覆盖）、删除；工作区管理员可对失败条目重新生成。
import { useEffect, useState, type FormEvent } from "react";
import { ArrowRightLeft, BookOpenText, Bug as BugIcon, Check, FileText, FolderKanban, ListChecks, NotebookPen, Pencil, Plus, RotateCw, Search, Trash2 } from "lucide-react";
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
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { del, errMsg, get, patch, post, qs } from "../api";
import { Link, navigate, setQuery, useCanonicalPath, useQuery } from "../router";
import { Empty, ErrorBox, Field, fmtRel, fmtTime, ListSkeleton, Loading, MoreButton, Notice, Page, PageHeader, Panel, toast, useAction, useLoad, useMyProjects, useNow, usePaged } from "../ui";
import { isAdmin, NewProjectDialog } from "./org";
import { invalidateSummary } from "../lib/summary";
import { BatchBar } from "../components/batch-bar";
import { Md } from "../components/markdown";
import { TransferDialog } from "../components/transfer-dialog";
import { kbDetailHref, kbHref, kbNewHref, moduleHref, orgHref, pageHref, projectHref, useOrg, useScope } from "../nav";
import { useDocTitle } from "../title";
import type { BatchKbRes, KbEntry, KbList, KbSourceType, KbStatus } from "../types";

const TYPES: [KbSourceType | "", string][] = [["", "全部"], ["story", "需求"], ["bug", "Bug"], ["page", "文档"], ["submitted", "成员提交"]];
const TYPE_LABEL: Record<KbSourceType, string> = { story: "需求", bug: "Bug", page: "文档", submitted: "成员提交" };
const TYPE_ICON: Record<KbSourceType, typeof BugIcon> = { story: ListChecks, bug: BugIcon, page: FileText, submitted: NotebookPen };
/** 糖纸色调（index.css [data-tone]）：需求橙、Bug 珊瑚、文档蓝、成员提交绿 */
const TYPE_TONE: Record<KbSourceType, string> = { story: "flow", bug: "form", page: "book", submitted: "report" };
const STATUS_LABEL: Record<KbStatus, string> = { pending: "待提炼", ready: "已提炼", failed: "提炼失败", manual: "人工修改" };
const STATUS_CLS: Record<KbStatus, string> = {
  pending: "bg-secondary text-muted-foreground", ready: "bg-mint-soft text-mint-ink", failed: "bg-coral-soft text-coral-ink", manual: "bg-primary-soft text-primary",
};
const DISABLED_TIP = "未启用知识库提炼：已排队的内容要等超级管理员在「系统管理 → 系统设置」启用并填写 API key 后才会生成大白话。";

const sourceHref = (e: KbEntry) =>
  e.source.type === "submitted"
    ? null
    : pageHref(e.source.org_slug ?? e.org.slug, e.source.project_slug ?? e.project?.slug, e.source.id);

function TypeChip({ t }: { t: KbSourceType }) {
  const Icon = TYPE_ICON[t];
  return (
    <span data-tone={TYPE_TONE[t]} className="inline-flex items-center gap-1 rounded-full bg-tone-f px-2 py-px text-[12px] font-medium whitespace-nowrap text-tone-ink">
      <Icon aria-hidden="true" className="size-3.5" />{TYPE_LABEL[t]}
    </span>
  );
}

const StatusChip = ({ s }: { s: KbStatus }) => (
  <span className={cn("inline-flex rounded-full px-2 py-px text-[12px] font-medium whitespace-nowrap", STATUS_CLS[s])}>{STATUS_LABEL[s]}</span>
);

function SourceLink({ e }: { e: KbEntry }) {
  const href = sourceHref(e);
  const text = e.source.label ?? (e.source.type === "page" ? "查看原文档" : null);
  if (!href || !text) return null;
  return <Link to={href} className="link text-[13px] whitespace-nowrap">{text}</Link>;
}

/** 摘要去掉 Markdown 记号，列表里只显示前几行 */
const plain = (s: string) => s.replace(/^\s*(#{1,6}\s+|[-*+]\s+|\d+\.\s+|>\s?)/gm, "").replace(/[*_`]/g, "");

export function KbPage() {
  const org = useOrg();
  const { project } = useScope();
  const projects = useMyProjects();
  const orgProjects = org && projects.data ? projects.data.filter((p) => p.org.id === org.id) : [];
  const projectsLoaded = projects.data !== undefined;
  const noProjects = projectsLoaded && orgProjects.length === 0;
  const q = useQuery("q") ?? "";
  const qt = useQuery("type") ?? "";
  const type = TYPES.some(([v]) => v === qt) ? qt : "";
  const [draft, setDraft] = useState(q);
  const [batchMode, setBatchMode] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [transferOpen, setTransferOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [creatingProject, setCreatingProject] = useState(false);
  const batchAct = useAction();
  const now = useNow();
  const list = usePaged<KbEntry>(org ? `/kb${qs({ org_id: org.id, project_id: project?.id, q, source_type: type, limit: 20 })}` : null);
  // usePaged 不带额外字段，单独取一次 enabled（limit=1，开销可忽略）
  const meta = useLoad(() => (org ? get<KbList>(`/kb${qs({ org_id: org.id, limit: 1 })}`) : Promise.resolve(null)), [org?.id]);
  const search = (e: FormEvent) => (e.preventDefault(), setQuery("q", draft.trim() || null));

  useEffect(() => {
    setSelected(new Set());
  }, [org?.id, project?.id, q, type]);

  useEffect(() => {
    setBatchMode(false);
    setTransferOpen(false);
    setDeleteOpen(false);
  }, [org?.id, project?.id]);

  const editableItems = list.items.filter((e) => e.can_edit);
  const selectedEntries = editableItems.filter((e) => selected.has(e.id));
  const canShowBatch = editableItems.length > 0 || batchMode;
  const currentSourceOrgId = org?.id ?? selectedEntries[0]?.org.id ?? "";
  const projectSet = new Set(selectedEntries.map((e) => e.project?.id ?? null));
  const commonSourceProjectId = projectSet.size === 1 ? [...projectSet][0] : undefined;

  const toggleSelect = (e: KbEntry) => {
    if (!batchMode || !e.can_edit) return;
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(e.id)) next.delete(e.id);
      else next.add(e.id);
      return next;
    });
  };

  const runBatchDelete = () => {
    const ids = selectedEntries.map((e) => e.id);
    if (ids.length === 0) return;
    void batchAct.run(async () => {
      try {
        await post<BatchKbRes>("/kb/batch", { action: "delete", ids });
        invalidateSummary();
        list.reload();
        setSelected(new Set());
        setDeleteOpen(false);
        toast.ok(`已删除 ${ids.length} 条知识条目`);
      } catch (err) {
        toast.err(errMsg(err));
        throw err;
      }
    });
  };

  const docsHref = moduleHref("/board", project, "", org);

  return (
    <Page className={batchMode ? "pb-24" : undefined}>
      <PageHeader
        crumbs={
          org ? (
            <>
              <Link to={orgHref(org.slug)}>{org.name}</Link>
              {project && <Link to={projectHref(org.slug, project.slug)}>{project.name}</Link>}
              <Link to={docsHref}>项目文档</Link>
            </>
          ) : undefined
        }
        title="知识库"
        desc={
          <>
            {project ? `${project.name}：` : org ? `${org.name}：` : ""}团队做过的需求、修过的 Bug 与<Link to={docsHref} className="link">项目文档</Link>，由大模型提炼成一看就懂的大白话。
          </>
        }
        actions={org && (
          <>
            <Button variant="outline" className="hit-44" asChild>
              <Link to={docsHref}><FileText aria-hidden="true" />返回项目文档</Link>
            </Button>
            {canShowBatch && (
              <Button
                type="button"
                variant={batchMode ? "secondary" : "outline"}
                className="hit-44"
                onClick={() => {
                  setBatchMode((v) => !v);
                  setSelected(new Set());
                }}
              >
                {batchMode ? "完成" : "批量管理"}
              </Button>
            )}
            {!noProjects && (
              <Button asChild><Link to={kbNewHref(org.slug, project?.slug)}><Plus />添加知识</Link></Button>
            )}
          </>
        )} />
      {meta.data && !meta.data.enabled && <Notice tone="info">{DISABLED_TIP}</Notice>}
      {!noProjects && (
        <div className="flex flex-col gap-3">
          <form onSubmit={search} role="search" className="relative max-w-3xl">
            <Search aria-hidden="true" className="pointer-events-none absolute top-1/2 left-3.5 size-4 -translate-y-1/2 text-faint" />
            <Input type="search" aria-label="搜索知识库" placeholder="搜标题和摘要，回车搜索" value={draft} onChange={(e) => setDraft(e.target.value)} className="h-11 pl-10" maxLength={100} />
          </form>
          <div role="group" aria-label="按来源类型筛选" className="flex flex-wrap gap-1.5">
            {TYPES.map(([v, l]) => (
              <button key={v || "all"} type="button" aria-pressed={type === v} onClick={() => setQuery("type", v || null)}
                className="rounded-full border bg-card px-3 py-1 text-[13px] font-medium text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80 aria-pressed:border-primary aria-pressed:bg-primary-soft aria-pressed:text-primary">
                {l}
              </button>
            ))}
          </div>
        </div>
      )}
      <ErrorBox error={projects.error || list.error} />
      {noProjects && list.items.length === 0 ? (
        <Empty icon={<FolderKanban />} title="当前工作区还没有项目，请先创建项目">
          <div className="grid gap-3">
            <span>创建项目后，团队在项目空间发布的文档、需求与 Bug 即可提炼并沉淀到这里。</span>
            {org && isAdmin(org) ? (
              <div>
                <Button size="sm" onClick={() => setCreatingProject(true)}>
                  <Plus aria-hidden="true" />新建项目
                </Button>
              </div>
            ) : (
              <span>请联系工作区管理员先创建项目。</span>
            )}
          </div>
        </Empty>
      ) : list.loading && list.items.length === 0 ? <ListSkeleton rows={4} />
        : list.items.length === 0 ? (
          <Empty icon={<BookOpenText />} title={q || type ? "没有匹配的条目" : "知识库还是空的"}>
            {q || type ? "换个关键字或类型试试。" : "工作区管理员可以打开项目文档（报告、知识文档、流程图、架构图、接口文档）、需求或 Bug，在右栏点「提炼为知识」收进来；成员可以点「添加知识」手动写或从文件导入；agent 也能用 MCP 工具 submit_knowledge 提交经验。"}
          </Empty>
        ) : (
          <ul key={list.gen} className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,440px),1fr))] gap-3" data-kb-list="">
            {list.items.map((e) => {
              const disabledSelect = batchMode && !e.can_edit;
              const isSelected = batchMode && e.can_edit && selected.has(e.id);
              return (
                <li
                  key={e.id}
                  title={disabledSelect ? "你没有该知识条目的编辑权限" : undefined}
                  onClick={batchMode ? () => toggleSelect(e) : undefined}
                  className={cn(
                    "surface relative flex min-w-0 flex-col gap-2 px-5 py-4 transition-colors max-sm:px-4",
                    !batchMode && "hover:ring-1 hover:ring-input",
                    batchMode && e.can_edit && "cursor-pointer hover:ring-1 hover:ring-input",
                    isSelected && "ring-2 ring-primary",
                    disabledSelect && "cursor-not-allowed opacity-60",
                  )}
                  data-kb-row={e.id}
                >
                  <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-[13px] text-muted-foreground">
                    {batchMode && (
                      <button
                        type="button"
                        role="checkbox"
                        aria-checked={isSelected}
                        aria-label={disabledSelect ? `${e.title}（你没有该知识条目的编辑权限）` : `选择 ${e.title}`}
                        disabled={disabledSelect}
                        title={disabledSelect ? "你没有该知识条目的编辑权限" : undefined}
                        onClick={(ev) => {
                          ev.stopPropagation();
                          toggleSelect(e);
                        }}
                        className={cn(
                          "hit-44 relative z-10 grid size-5 shrink-0 place-items-center rounded-[5px] border transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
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
                    <TypeChip t={e.source.type} />
                    {e.status !== "ready" && <StatusChip s={e.status} />}
                    {e.project && <span className="min-w-0 truncate">{e.project.name}</span>}
                    <span className="ml-auto text-faint tabular-nums" title={fmtTime(e.updated_at)}>{fmtRel(e.updated_at, new Date(now))}</span>
                  </div>
                  {batchMode ? (
                    <span className="text-[15.5px] leading-snug font-semibold [overflow-wrap:anywhere]">{e.title}</span>
                  ) : (
                    <Link to={kbDetailHref(e.org.slug ?? org?.slug, e.project?.slug ?? null, e.id)} className="text-[15.5px] leading-snug font-semibold [overflow-wrap:anywhere] after:absolute after:inset-0 after:rounded-[14px] hover:underline focus-visible:outline-none focus-visible:after:ring-[3px] focus-visible:after:ring-ring/80">
                      {e.title}
                    </Link>
                  )}
                  {e.summary
                    ? <p className="line-clamp-3 text-[13.5px] whitespace-pre-line text-muted-foreground [overflow-wrap:anywhere]">{plain(e.summary)}</p>
                    : <p className="text-[13px] text-faint">{e.status === "failed" ? "提炼失败，打开查看原因" : "还没提炼，稍后再来看"}</p>}
                  {(e.tags.length > 0 || sourceHref(e)) && (
                    <div className="relative z-10 flex flex-wrap items-center gap-1.5">
                      {e.tags.map((t) => <span key={t} className="rounded-full bg-secondary px-2 py-px text-[12px] text-muted-foreground">{t}</span>)}
                      <span className="ml-auto" onClick={batchMode ? (ev) => ev.stopPropagation() : undefined}><SourceLink e={e} /></span>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      <MoreButton p={list} />
      {batchMode && (
        <BatchBar
          count={selectedEntries.length}
          totalLoaded={editableItems.length}
          allSelected={editableItems.length > 0 && selectedEntries.length === editableItems.length}
          onSelectAll={() => setSelected(new Set(editableItems.map((e) => e.id)))}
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
      {currentSourceOrgId && (
        <TransferDialog
          open={transferOpen && selectedEntries.length > 0}
          onClose={() => setTransferOpen(false)}
          mode="kb"
          sourceOrgId={currentSourceOrgId}
          sourceProjectId={commonSourceProjectId}
          entries={selectedEntries.map((e) => ({ id: e.id, sourceType: e.source.type }))}
          onSuccess={() => {
            setSelected(new Set());
            setBatchMode(false);
            list.reload();
          }}
        />
      )}
      <AlertDialog open={deleteOpen} onOpenChange={setDeleteOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除选中的 {selectedEntries.length} 条知识条目？</AlertDialogTitle>
            <AlertDialogDescription>
              删除后这些知识条目将被移除；若来源于需求、Bug 或文档，来源后续再次更新时会重新收录。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={batchAct.busy}>取消</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={batchAct.busy || selectedEntries.length === 0}
              onClick={(ev) => {
                ev.preventDefault();
                runBatchDelete();
              }}
            >
              确认删除
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      {creatingProject && org && isAdmin(org) && (
        <NewProjectDialog
          org={org}
          onClose={() => setCreatingProject(false)}
          onCreated={(p) => {
            setCreatingProject(false);
            navigate(kbHref(org.slug, p.slug));
          }}
        />
      )}
    </Page>
  );
}

export function KbView({ id }: { id: string }) {
  const { project } = useScope();
  const org = useOrg();
  const d = useLoad(() => get<KbEntry>(`/kb/${id}`), [id]);
  const a = useAction();
  const [editing, setEditing] = useState(false);
  const [transferOpen, setTransferOpen] = useState(false);
  useCanonicalPath(
    d.data?.org?.slug ? kbDetailHref(d.data.org.slug, d.data.project?.slug ?? null, d.data.id) : null,
    { stripParams: ["org", "project"] },
  );
  const back = kbHref(d.data?.org?.slug ?? org?.slug, d.data ? (d.data.project?.slug ?? null) : project?.slug);
  useDocTitle(d.error ? "页面不存在" : d.data?.title);
  if (!d.data) return <Page className="read-page">{d.error ? <ErrorBox error={d.error} /> : <Loading />}</Page>;
  const e = d.data;
  const regenerate = () => a.run(async () => (await post(`/kb/${id}/regenerate`), toast.ok("已重新排队"), d.reload()));
  const remove = () => confirm(`删除知识条目「${e.title}」？来源以后再次更新时会重新收录。`) && a.run(async () => (await del(`/kb/${id}`), toast.ok("已删除"), navigate(back)));
  return (
    <Page className="read-page">
      <PageHeader crumbs={<Link to={back}>知识库</Link>} title={e.title} badge={<><TypeChip t={e.source.type} /><StatusChip s={e.status} /></>}
        actions={e.can_edit && !editing ? <>
          <Button variant="outline" onClick={() => setEditing(true)}><Pencil />编辑</Button>
          <Button variant="outline" onClick={() => setTransferOpen(true)}><ArrowRightLeft />转移</Button>
          <Button variant="ghost" disabled={a.busy} onClick={remove} aria-label="删除"><Trash2 /></Button>
        </> : undefined} />
      {e.enabled === false && (e.status === "pending" || e.status === "failed") && <Notice tone="info">{DISABLED_TIP}</Notice>}
      {e.status === "failed" && (
        <Notice tone="error">
          <span className="[overflow-wrap:anywhere]">提炼失败{e.error ? `：${e.error}` : ""}</span>
          {e.can_regenerate && <Button size="sm" variant="outline" className="ml-2 align-middle" disabled={a.busy} onClick={regenerate}><RotateCw />重新生成</Button>}
        </Notice>
      )}
      {e.status === "manual" && <Notice tone="info">人工修改过：来源再更新也不会覆盖这里的内容。</Notice>}
      <ErrorBox error={a.error} />
      {/* 宽屏：摘要 / 原文在主栏（段落保持 80ch 行宽），来源与记录在右栏；栅格与事项详情一致。窄屏按原顺序堆叠 */}
      <div className="grid items-start gap-6 min-[1100px]:grid-cols-[minmax(0,var(--read-max))_340px] min-[1100px]:grid-rows-[auto_1fr] min-[1500px]:grid-cols-[minmax(0,var(--read-max))_392px]">
      <div className="flex min-w-0 flex-col">
      {editing ? <EditForm e={e} onDone={(saved) => (setEditing(false), saved && d.reload())} />
        : (
          <Panel>
            {e.summary ? <Md text={e.summary} /> : <p className="text-sm text-muted-foreground">{e.status === "failed" ? "没有生成摘要。" : "排队提炼中，稍后刷新查看。"}</p>}
            {e.tags.length > 0 && (
              <div className="flex flex-wrap gap-1.5">{e.tags.map((t) => <span key={t} className="rounded-full bg-secondary px-2 py-px text-[12px] text-muted-foreground">{t}</span>)}</div>
            )}
          </Panel>
        )}
      </div>
      <Panel title="来源与记录" className="min-w-0 min-[1100px]:col-start-2 min-[1100px]:row-span-2 min-[1100px]:row-start-1">
        <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-6 gap-y-2.5 text-[13.5px] [&_dt]:text-muted-foreground [&_dd]:[overflow-wrap:anywhere]">
          <dt>来源</dt>
          <dd className="flex flex-wrap items-center gap-2">{TYPE_LABEL[e.source.type]}<SourceLink e={e} /></dd>
          <dt>范围</dt><dd>{e.project ? `项目 ${e.project.name}` : `工作区 ${e.org.name}（全体成员可见）`}</dd>
          {e.created_by && <><dt>{e.source.type === "submitted" ? "提交人" : "触发人"}</dt><dd>{e.created_by.display_name}</dd></>}
          {e.edited_by && <><dt>人工修改</dt><dd>{e.edited_by.display_name}</dd></>}
          {e.model && e.status !== "manual" && <><dt>模型</dt><dd className="font-mono text-[12.5px]">{e.model}</dd></>}
          <dt>收录时间</dt><dd className="tabular-nums">{fmtTime(e.created_at)}</dd>
          <dt>更新时间</dt><dd className="tabular-nums">{fmtTime(e.updated_at)}</dd>
        </dl>
      </Panel>
      {e.source.type === "submitted" && e.content && (
        <Panel title="提交的原文" className="min-w-0 min-[1100px]:col-start-1"><Md text={e.content} /></Panel>
      )}
      </div>
      {e.can_edit && (
        <TransferDialog
          open={transferOpen}
          onClose={() => setTransferOpen(false)}
          mode="kb"
          sourceOrgId={e.org.id}
          sourceProjectId={e.project?.id ?? null}
          entries={[{ id: e.id, sourceType: e.source.type }]}
          onSuccess={() => d.reload()}
        />
      )}
    </Page>
  );
}

function EditForm({ e, onDone }: { e: KbEntry; onDone: (saved: boolean) => void }) {
  const [f, setF] = useState({ title: e.title, summary: e.summary, tags: e.tags.join("，") });
  const a = useAction();
  const submit = (ev: FormEvent) => {
    ev.preventDefault();
    const tags = f.tags.split(/[,，\s]+/).map((t) => t.trim()).filter(Boolean);
    void a.run(async () => (await patch(`/kb/${e.id}`, { title: f.title, summary: f.summary, tags }), toast.ok("已保存，之后来源更新不再覆盖"), onDone(true)));
  };
  return (
    <Panel title="编辑" desc="保存后状态变为「人工修改」，来源再更新也不会覆盖。">
      <form onSubmit={submit} className="flex flex-col gap-4">
        <Field label="标题"><Input value={f.title} onChange={(x) => setF({ ...f, title: x.target.value })} required maxLength={200} /></Field>
        <Field label="大白话摘要（Markdown）"><Textarea value={f.summary} onChange={(x) => setF({ ...f, summary: x.target.value })} required rows={10} /></Field>
        <Field label="标签" hint="用逗号或空格分隔，最多 10 个"><Input value={f.tags} onChange={(x) => setF({ ...f, tags: x.target.value })} /></Field>
        <ErrorBox error={a.error} />
        <div className="flex gap-2">
          <Button type="submit" disabled={a.busy}>保存</Button>
          <Button type="button" variant="ghost" onClick={() => onDone(false)}>取消</Button>
        </div>
      </form>
    </Panel>
  );
}
