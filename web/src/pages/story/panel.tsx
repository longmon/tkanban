import { Fragment, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { ChevronRight, Download, Eye, FileText, FileUp, History, Link2, MoreHorizontal, Paperclip, Plus, Trash2, Users } from "lucide-react";
import { Md, upErr } from "@/components/markdown";
import { CodeBlock } from "@/components/code-block";
import { Textarea } from "@/components/ui/textarea";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { KbExtract } from "@/components/kb-extract";
import { Box } from "@/components/side-box";
import { Lightbox, type LightboxItem } from "@/components/lightbox";
import { del, errMsg, get, patch, post, qs } from "@/api";
import { Link } from "@/router";
import { groupHref, pageHref } from "@/nav";
import { cn } from "@/lib/utils";
import { BUG_SEVERITY_LABEL, BUG_STATUS_LABEL, CopyKey, ErrorBox, fmtDue, fmtRel, fmtTime, Initial, isClosed, PAGE_TYPE_LABEL, REQ_STATUS_LABEL, LEGACY_REQ_STATUS_LABEL, toast, toneOf, ToneIcon, useLoad, useMyProjects, useNow, useTab, VIS_LABEL } from "@/ui";
import type { BugStatus, ItemComment, Page, Requirement, ReqFile, ReqLink } from "@/types";
import { AssignDialog, DocDialog, fmtSize, LinkDialog } from "../requirement";
import { StagesDialog } from "./stage-switch";
import { TokenUsageRow } from "../../components/token-usage";
import type { PeekTarget } from "./peek";

const EVENT_LABEL: Record<string, string> = { created: "创建了需求", claimed: "认领了需求", group_created: "创建了需求群组", assigned: "修改了指派", edited: "编辑了事项", comment: "发表了评论", file_added: "上传了附件", file_removed: "删除了附件" };

function projectChange(meta: Record<string, unknown>, name: (id: string) => string | undefined) {
  const part = (k: "added" | "removed", label: string) => {
    const ids = Array.isArray(meta[k]) ? (meta[k] as string[]) : [];
    const hidden = Number(meta[`${k}_hidden`] ?? 0);
    const names = ids.map((id) => name(id) ?? "项目");
    if (hidden > 0) names.push(`另 ${hidden} 个项目`);
    return names.length ? `${label} ${names.join("、")}` : "";
  };
  const text = [part("added", "新增"), part("removed", "移除")].filter(Boolean).join("；");
  return text ? `（${text}）` : "";
}


export function StoryPanel({ r, onRefresh, onJump }: { r: Requirement; onRefresh: () => void; onJump?: () => void }) {
  const isBug = r.type.builtin === "bug";
  const me = r.me;
  const myProjects = useMyProjects().data;
  // 评论已移到正文下方，这里只剩状态历史；旧链接 ?panel=activity 仍打开该 tab
  const [rawTab, setTab] = useTab(["stages", "info", "history", "activity"], "stages", "panel");
  const tab = rawTab === "activity" ? "history" : rawTab;
  const [dlg, setDlg] = useState<"stages" | "assign" | null>(null);
  const at = r.stages.findIndex((s) => s.id === r.current_stage_id);
  // 补充说明和关联页面的完整列表在主栏正文下方；这里每行只是跳到主栏对应分组的锚点（窄屏先收起底部抽屉再滚动）
  const jump = (anchor: string) => { onJump?.(); setTimeout(() => document.getElementById(anchor)?.scrollIntoView({ block: "start" }), onJump ? 350 : 0); };
  const row = (anchor: string | null, label: string, count: ReactNode) => {
    const inner = <><b className="min-w-0 flex-1 truncate">{label}</b>{count}</>;
    return anchor ? <button className="flex h-9 w-full items-center gap-2 text-left text-sm hover:text-primary" onClick={() => jump(anchor)}>{inner}</button>
      : <div className="flex h-9 items-center gap-2 text-sm">{inner}</div>;
  };
  const unstaged = r.links.filter((l) => !l.stage_id).length;
  return <div className="flex min-h-0 flex-col overflow-hidden rounded-2xl border bg-card">
    <Tabs value={tab} onValueChange={setTab} className="shrink-0 border-b p-2">
      <TabsList className="w-full"><TabsTrigger value="stages">阶段与产出</TabsTrigger><TabsTrigger value="info">信息</TabsTrigger><TabsTrigger value="history">状态历史</TabsTrigger></TabsList>
    </Tabs>
    <div className="min-h-0 overflow-y-auto overscroll-contain p-3">
      {tab === "stages" && <div className="divide-y">
        {r.stages.map((s, i) => {
          const current = s.id === r.current_stage_id;
          const count = s.link_count ? String(s.link_count) : current ? "缺" : i > at ? "未开始" : "0";
          return <section key={s.id} data-stage={s.name} data-stage-current={current ? "" : undefined} className={cn("border-l-2 border-l-transparent px-2", current && "border-l-primary bg-primary-soft/30")}>
            {row(s.link_count ? `links-stage-${s.id}` : null, s.name, <>{current && <small className="text-primary">当前</small>}<small className={cn("tabular-nums", count === "缺" ? "text-destructive" : "text-faint")}>{count}</small></>)}
          </section>;
        })}
        <section data-panel-unstaged="" className="px-2">{row(unstaged ? "links-unstaged" : null, "未分阶段", <small className="text-faint tabular-nums">{unstaged}</small>)}</section>
        <section data-panel-docs="" className="px-2">{row(r.docs.length ? "item-docs" : null, "补充说明", <small className="text-faint tabular-nums">{r.docs.length}</small>)}</section>
        {me.can_edit_stages && <div className="flex justify-end pt-2"><Button size="sm" variant="ghost" onClick={() => setDlg("stages")}>调整阶段</Button></div>}
      </div>}
      {tab === "info" && <div className="grid gap-3">
          <KbExtract
            type={isBug ? "bug" : "story"}
            id={r.id}
            orgId={r.org.id}
            orgSlug={r.org.slug}
            projectSlug={r.project.slug ?? myProjects?.find((p) => p.id === r.project.id)?.slug}
            entry={r.kb_entry}
          />
          <div data-req-assign=""><Box title={<><Users className="size-4" />指派</>} label="指派" actions={me.can_edit && <Button size="sm" variant="ghost" onClick={() => setDlg("assign")}>改指派</Button>}>
            {r.assignees.users.length + r.assignees.groups.length === 0 ? <p className="text-[13px] text-muted-foreground">还没有指派。</p> : (
              <ul className="flex flex-wrap gap-1.5 text-[13px]">
                {r.assignees.users.map((u) => <li key={u.id} className="inline-flex items-center gap-1.5 rounded-full bg-secondary py-0.5 pr-2.5 pl-0.5"><Initial name={u.display_name} className="size-5 text-[10px] ring-0" />{u.display_name}</li>)}
                {r.assignees.groups.map((g) => <li key={g.id} className="inline-flex items-center gap-1.5 rounded-full bg-primary-soft px-2.5 py-0.5 text-primary"><Users className="size-3.5" />{g.name}</li>)}
              </ul>
            )}
          </Box></div>
          <Box title={isBug ? "处理群组" : "需求群组"} label={isBug ? "处理群组" : "需求群组"}>
            {r.group ? (
              <p className="text-[13px]"><Link to={groupHref(r.org.slug, r.group.id)} className="link font-medium">{r.group.name}</Link>
                <span className="mt-1 block text-faint">相关文档发到这个群组；agent 发布时带 story={r.code}。</span></p>
            ) : <p className="text-[13px] text-muted-foreground">认领时自动创建；也可以不认领先创建。</p>}
          </Box>
          <Box title="事项信息" label="事项信息">
            <dl className="grid grid-cols-[72px_1fr] gap-x-2.5 gap-y-[7px] text-[13px] [&_dd]:min-w-0 [&_dt]:text-faint">
              <dt>类型</dt><dd>{r.type.name}</dd>
              <dt>编号</dt><dd><CopyKey k={r.code} /></dd>
              <dt>项目</dt><dd className="truncate">{r.project.name}</dd>
              {(r.linked_projects.length > 0 || r.linked_projects_hidden > 0) && (
                <><dt>关联项目</dt><dd data-req-linked="" className="flex flex-wrap gap-1">
                  {r.linked_projects.map((p) => <span key={p.id} className="rounded-full bg-secondary px-2 py-px text-[12px]">{p.name}</span>)}
                  {r.linked_projects_hidden > 0 && <span className="text-[12px] text-faint">另有 {r.linked_projects_hidden} 个无权查看</span>}
                </dd></>
              )}
              <dt>发起人</dt><dd>{r.created_by.display_name}</dd>
              <dt>认领人</dt><dd>{r.claimed_by?.display_name ?? "—"}</dd>
              <dt>{isBug ? "严重程度" : "优先级"}</dt><dd>{isBug ? r.severity && BUG_SEVERITY_LABEL[r.severity] : r.priority ?? "—"}</dd>
              <dt>期望完成</dt><dd>{r.due_at ? fmtTime(r.due_at) : "—"}</dd>
              <dt>可见范围</dt><dd>{VIS_LABEL[r.visibility]}</dd>
              <TokenUsageRow usage={r.usage} />
            </dl>
            <p className="mt-3 rounded-[10px] bg-muted px-3 py-2 font-mono text-[12px] text-muted-foreground">tkanban story pull {r.code}</p>
          </Box>

          {isBug && <Box title="环境信息" label="环境信息">
            {!r.env ? <p className="text-[13px] text-muted-foreground">没有环境信息。通过 MCP 提交时会自动采集 git 分支与 commit。</p> : <>
              <dl className="grid grid-cols-[72px_1fr] gap-x-2.5 gap-y-[7px] text-[13px] [&_dd]:min-w-0 [&_dd]:[overflow-wrap:anywhere] [&_dt]:text-faint">
                {r.env.branch && <><dt>分支</dt><dd className="font-mono">{r.env.branch}</dd></>}
                {r.env.commit_hash && <><dt>commit</dt><dd><span className="font-mono" title={r.env.commit_hash}>{r.env.commit_hash}</span>{r.env.dirty && <small className="ml-1 text-warning">（有未提交改动）</small>}</dd></>}
                {r.env.app_version && <><dt>版本</dt><dd>{r.env.app_version}</dd></>}
                {r.env.os && <><dt>系统</dt><dd>{r.env.os}</dd></>}
                {Object.entries(r.env.extra ?? {}).map(([k, v]) => <Fragment key={k}><dt>{k}</dt><dd>{typeof v === "string" ? v : JSON.stringify(v)}</dd></Fragment>)}
              </dl>
              {r.env.commit_log && <details className="mt-3 text-[13px]"><summary className="cursor-pointer text-muted-foreground">commit 日志</summary><CodeBlock className="mt-2 rounded-lg bg-muted" preClassName="max-h-[280px] overflow-auto py-2 pl-3 font-mono text-xs whitespace-pre">{r.env.commit_log}</CodeBlock></details>}
            </>}
          </Box>}
      </div>}
      {tab === "history" && <div className="grid gap-3">
          <Box title={<><History className="size-4" />状态历史</>} label="状态历史">
            <ol className="relative grid gap-3 border-l pl-4 text-[13px]" data-req-history="" data-bug-history={isBug ? "" : undefined}>
              {[...r.events].reverse().map((e) => (
                <li key={e.id} className="relative">
                  <span className="absolute top-1.5 -left-[21px] size-2.5 rounded-full bg-primary ring-2 ring-card" aria-hidden="true" />
                  <b className="font-medium">{e.actor?.display_name ?? "有人"}</b>{" "}
                  {e.action === "status" && e.from_status && e.to_status ? <>把状态从「{REQ_STATUS_LABEL[e.from_status] ?? LEGACY_REQ_STATUS_LABEL[e.from_status]}」改为「{REQ_STATUS_LABEL[e.to_status] ?? LEGACY_REQ_STATUS_LABEL[e.to_status]}」</>
                    : e.action === "bug_status" ? <>把 Bug 状态从「{BUG_STATUS_LABEL[e.meta?.from as BugStatus] ?? String(e.meta?.from ?? "未知")}」改为「{BUG_STATUS_LABEL[e.meta?.to as BugStatus] ?? String(e.meta?.to ?? "未知")}」</>
                    : e.action === "edited" && Array.isArray(e.meta?.fields) && e.meta.fields.includes("projects") ? <>修改了关联项目{projectChange(e.meta, (pid) => myProjects?.find((x) => x.id === pid)?.name ?? r.linked_projects.find((x) => x.id === pid)?.name)}</>
                    : e.action === "stage" ? <>把当前阶段从「{String(e.meta?.from ?? "无")}」切到「{String(e.meta?.to ?? "无")}」</>
                    : e.action === "stages_edited" ? <details><summary>调整了阶段</summary>{Array.isArray(e.meta?.before) ? e.meta.before.join(" → ") : ""} → {Array.isArray(e.meta?.after) ? e.meta.after.join(" → ") : ""}</details>
                    : isBug && e.action === "created" ? "提交了 Bug" : isBug && e.action === "claimed" ? "认领了 Bug" : isBug && e.action === "group_created" ? "创建了处理群组" : EVENT_LABEL[e.action]}
                  {(e.action === "file_added" || e.action === "file_removed") && typeof e.meta?.name === "string" && <>「{e.meta.name}」</>}
                  {e.action === "group_created" && typeof e.meta?.name === "string" && <>「{e.meta.name}」</>}
                  {e.via_token && <small className="ml-1 text-faint">（经令牌）</small>}
                  {e.note && <p className="mt-0.5 rounded-[8px] bg-muted px-2.5 py-1.5 text-muted-foreground [overflow-wrap:anywhere]">{e.note}</p>}
                  <time dateTime={e.at} className="block text-[12px] text-faint">{fmtTime(e.at)}</time>
                </li>
              ))}
            </ol>
          </Box>

      </div>}
    </div>
    {dlg === "stages" && <StagesDialog r={r} onClose={() => setDlg(null)} onDone={onRefresh} />}
    {dlg === "assign" && <AssignDialog r={r} onClose={() => setDlg(null)} onDone={onRefresh} />}

  </div>;
}

/** 正文下方的附件区：可内联的图片（inline_url 非空，服务端不内联 svg）按缩略图网格展示，点开新标签看原图；
 * 其余文件和已在正文里内嵌过的图片（正文出现该附件 id）列成清单。上传、删除的权限与接口同原右栏。 */
/** 附件上传（附件区标题行的「上传」与无附件时正文标题行的「上传附件」共用）：能否上传、上传入口与 act */
function useItemUpload(r: Requirement, onRefresh: () => void) {
  const isBug = r.type.builtin === "bug";
  const filesPath = `/${isBug ? "bugs" : "stories"}/${r.id}/files`;
  const [busy, setBusy] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);
  const act = async (fn: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try { await fn(); toast.ok(ok); onRefresh(); } catch (e) { toast.err(errMsg(e)); } finally { setBusy(false); }
  };
  const upload = async (files: FileList | null) => {
    if (!files?.length) return;
    for (const f of Array.from(files)) {
      if (f.size > r.limits.max_file_bytes) {
        toast.err(`${f.name} 超过 ${fmtSize(r.limits.max_file_bytes)} 上限`);
        continue;
      }
      await act(() => post(`${filesPath}${qs({ name: f.name })}`, f), `已上传 ${f.name}`);
    }
    if (fileRef.current) fileRef.current.value = "";
  };
  const canUpload = isBug ? !r.closed_at : r.me.can_contribute;
  const picker = (label: ReactNode, variant: "outline" | "ghost") => <>
    <input ref={fileRef} type="file" multiple hidden aria-label="选择附件" onChange={(e) => upload(e.target.files)} />
    <Button size="sm" variant={variant} disabled={busy} onClick={() => fileRef.current?.click()}>{label}</Button>
  </>;
  return { filesPath, busy, act, canUpload, picker };
}

/** 没有附件时附件区整块隐藏；能上传的人在正文标题行看到这个轻量入口，上传成功后附件区自然出现 */
export function ItemUploadButton({ r, onRefresh }: { r: Requirement; onRefresh: () => void }) {
  const { canUpload, picker } = useItemUpload(r, onRefresh);
  return canUpload && r.files.length === 0 ? <span data-req-upload="">{picker(<><Paperclip />上传附件</>, "ghost")}</span> : null;
}

export function ItemFiles({ r, onRefresh }: { r: Requirement; onRefresh: () => void }) {
  const isBug = r.type.builtin === "bug";
  const me = r.me;
  const { filesPath, busy, act, canUpload, picker } = useItemUpload(r, onRefresh);
  const href = (f: ReqFile) => `/api/stories/${r.id}/files/${f.id}`;
  const canDelete = (f: ReqFile) => (isBug ? !r.closed_at && (me.can_edit || f.uploaded_by.id === me.user_id) : f.can_delete);
  const remove = (f: ReqFile) => canDelete(f) && <Button size="icon" variant="ghost" aria-label={`删除 ${f.name}`} disabled={busy}
    onClick={() => confirm(`删除附件「${f.name}」？`) && act(() => del(`${filesPath}/${f.id}`), "已删除附件")}><Trash2 /></Button>;
  const images = r.files.filter((f) => f.inline_url && !r.body.includes(f.id));
  const listed = r.files.filter((f) => !images.includes(f));
  // 灯箱顺序：缩略图网格里的图，再接清单里带小缩略的（正文已内嵌的）图
  const gallery = [...images, ...listed.filter((f) => f.inline_url)];
  const slides: LightboxItem[] = gallery.map((f) => ({ key: f.id, src: f.inline_url!, name: f.name, size: fmtSize(f.size), download: href(f) }));
  const [view, setView] = useState<number | null>(null);
  const opener = useRef<HTMLElement | null>(null);
  const open = (f: ReqFile, el: HTMLElement) => { opener.current = el; setView(gallery.indexOf(f)); };
  // 等关闭的指针事件（点遮罩的 mousedown 会把焦点移到 body）结束后再还焦点
  const close = () => { setView(null); setTimeout(() => opener.current?.focus(), 0); };
  if (r.files.length === 0) return null;
  return <div data-req-files="">
    <Box title={<><Paperclip className="size-4" />附件</>} note={`${r.files.length} / ${r.limits.max_files}`} label="附件"
      actions={canUpload && picker(<><FileUp />上传</>, "outline")}>
      {images.length > 0 && <ul data-req-images="" className="grid grid-cols-[repeat(auto-fill,minmax(180px,1fr))] gap-3">
        {images.map((f) => <li key={f.id} className="grid min-w-0 gap-1.5">
          <button type="button" onClick={(e) => open(f, e.currentTarget)} aria-label={`放大预览 ${f.name}`} data-preview={f.id}
            className="block aspect-[4/3] cursor-zoom-in overflow-hidden rounded-[10px] border bg-muted outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80">
            <img src={f.inline_url!} alt={f.name} loading="lazy" className="size-full object-cover" />
          </button>
          <span className="flex min-w-0 items-center gap-1 text-[12.5px]">
            <a href={href(f)} download={f.name} className="min-w-0 flex-1 truncate hover:underline" title={f.name}>{f.name}</a>
            <small className="shrink-0 text-faint tabular-nums">{fmtSize(f.size)}</small>
            {remove(f)}
          </span>
        </li>)}
      </ul>}
      {listed.length > 0 && <ul className={cn("grid", images.length > 0 && "mt-3 border-t pt-1")}>
        {listed.map((f) => <li key={f.id} className="flex min-w-0 items-center gap-3 border-b py-2 text-[13px] last:border-0">
          {f.inline_url ? <button type="button" onClick={(e) => open(f, e.currentTarget)} aria-label={`放大预览 ${f.name}`} data-preview={f.id}
            className="shrink-0 cursor-zoom-in rounded-[6px] outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80"><img src={f.inline_url} alt="" loading="lazy" className="size-8 rounded-[6px] border object-cover" /></button> : <FileText className="size-5 shrink-0 text-faint" aria-hidden="true" />}
          <span className="grid min-w-0 flex-1">
            <a href={href(f)} download={f.name} className="truncate font-medium hover:underline">{f.name}</a>
            <small className="truncate text-[12px] text-faint"><span className="tabular-nums">{fmtSize(f.size)}</span> · {f.uploaded_by.display_name} · <time dateTime={f.created_at} className="tabular-nums">{fmtTime(f.created_at)}</time></small>
          </span>
          <Button size="icon" variant="ghost" asChild><a href={href(f)} download={f.name} aria-label={`下载 ${f.name}`}><Download /></a></Button>
          {remove(f)}
        </li>)}
      </ul>}
    </Box>
    <Lightbox items={slides} index={view !== null && view < slides.length ? view : null} onIndex={setView} onClose={close} />
  </div>;
}

/** 正文下方的补充说明：按追加顺序列出，最新一篇默认展开、其余收起。没有说明且不能追加时整块隐藏。权限与接口同原右栏。 */
export function ItemDocs({ r, onRefresh }: { r: Requirement; onRefresh: () => void }) {
  const now = useNow();
  const [adding, setAdding] = useState(false);
  const [busy, setBusy] = useState(false);
  if (r.docs.length === 0 && !r.me.can_contribute) return null;
  const remove = async (d: Requirement["docs"][number]) => {
    if (!confirm(`删除补充说明「${d.title}」？`)) return;
    setBusy(true);
    try { await del(`/stories/${r.id}/docs/${d.id}`); toast.ok("已删除"); onRefresh(); } catch (e) { toast.err(errMsg(e)); } finally { setBusy(false); }
  };
  return <div id="item-docs" data-req-docs="" className="scroll-mt-20">
    <Box title={<><FileText className="size-4" />补充说明</>} note={r.docs.length ? String(r.docs.length) : undefined} label="补充说明"
      actions={r.me.can_contribute && <Button size="sm" variant="outline" onClick={() => setAdding(true)}><Plus />追加说明</Button>}>
      {r.docs.length === 0 && <p className="text-[13px] text-faint">还没有补充说明。</p>}
      {r.docs.map((d, i) => <div key={d.id} data-req-doc="" className="flex min-w-0 items-start gap-1 border-t first:border-0">
        <details open={i === r.docs.length - 1} className="group min-w-0 flex-1">
          <summary className="flex cursor-pointer list-none items-center gap-2 rounded-[8px] py-2.5 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80 [&::-webkit-details-marker]:hidden">
            <ChevronRight className="size-4 shrink-0 text-faint transition-transform group-open:rotate-90 motion-reduce:transition-none" aria-hidden="true" />
            <span className="grid min-w-0">
              <b className="truncate text-sm font-semibold">{d.title}</b>
              <small className="truncate text-[12px] text-faint">{d.created_by.display_name}，<time dateTime={d.created_at} title={fmtTime(d.created_at)}>{fmtRel(d.created_at, new Date(now))}</time></small>
            </span>
          </summary>
          <div className="min-w-0 pb-4 pl-6"><Md text={d.body} /></div>
        </details>
        {d.can_delete && <Button size="icon" variant="ghost" className="mt-1.5" aria-label={`删除说明 ${d.title}`} disabled={busy} onClick={() => remove(d)}><Trash2 /></Button>}
      </div>)}
    </Box>
    {adding && <DocDialog id={r.id} itemName={r.type.builtin === "bug" ? "Bug" : "需求"} onClose={() => setAdding(false)} onDone={onRefresh} />}
  </div>;
}

/** 正文下方的关联页面：按阶段分组（顺序同阶段列表），未分阶段放最后，只显示有页面的分组。
 * 点标题是普通链接（可新标签打开），眼睛按钮在侧边抽屉里预览。投票与任务树另取一次页面元数据显示状态。 */
export function ItemLinks({ r, onRefresh, onPeek }: { r: Requirement; onRefresh: () => void; onPeek: (t: PeekTarget) => void }) {
  const now = useNow();
  const [adding, setAdding] = useState(false);
  const [busy, setBusy] = useState(false);
  // ponytail: 每个投票 / 任务树页面一次 GET /pages/{id}；关联页面多了再改成批量接口
  const ids = r.links.filter((l) => l.visible && (l.page_type === "task_tree" || l.page_type === "vote")).map((l) => l.page_id);
  const meta = useLoad(() => Promise.all(ids.map((pid) => get<Page>(`/pages/${pid}`).catch(() => null))), [ids.join(), r.updated_at]);
  if (r.links.length === 0 && !r.me.can_contribute) return null;
  const act = async (fn: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try { await fn(); toast.ok(ok); onRefresh(); } catch (e) { toast.err(errMsg(e)); } finally { setBusy(false); }
  };
  const status = (l: Extract<ReqLink, { visible: true }>) => {
    if (l.closed_at) return <Pill>已关闭</Pill>;
    const p = meta.data?.find((x) => x?.id === l.page_id);
    if (!p) return null;
    if (p.task_stats?.total) return <span data-story-tree="" className="tabular-nums">{p.task_stats.done} / {p.task_stats.total} 项已完成</span>;
    if (l.page_type !== "vote") return null;
    if (!p.accept_responses || isClosed(p.closes_at, now)) return <Pill>已截止</Pill>;
    return <><Pill className="bg-primary-soft text-primary">进行中</Pill>{p.closes_at && <span>{fmtDue(p.closes_at, new Date(now))} 截止</span>}</>;
  };
  const groups = [...r.stages.map((s) => ({ key: `links-stage-${s.id}`, id: s.id as string | null, name: s.name, current: s.id === r.current_stage_id })),
    { key: "links-unstaged", id: null, name: "未分阶段", current: false }]
    .map((g) => ({ ...g, links: r.links.filter((l) => l.stage_id === g.id) })).filter((g) => g.links.length);
  return <div data-req-links="">
    <Box title={<><Link2 className="size-4" />关联页面</>} note={r.links.length ? String(r.links.length) : undefined} label="关联页面"
      actions={r.me.can_contribute && <Button size="sm" variant="outline" onClick={() => setAdding(true)}><Plus />关联页面</Button>}>
      {groups.length === 0 && <p className="text-[13px] text-faint">还没有关联页面。</p>}
      <div className="grid gap-4">
        {groups.map((g) => <section key={g.key} id={g.key} aria-label={g.name} data-link-group={g.name} data-link-current={g.current ? "" : undefined} data-unstaged={g.id === null ? "" : undefined} className="scroll-mt-20">
          <h4 className="mb-1 flex items-center gap-2 text-[13px] font-semibold text-muted-foreground">{g.name}{g.current && <small className="font-medium text-primary">当前</small>}<small className="font-normal text-faint tabular-nums">{g.links.length}</small></h4>
          <ul className="grid">
            {g.links.map((l) => {
              const mp = meta.data?.find((x) => x?.id === l.page_id);
              const href = l.visible ? pageHref(l.org_slug ?? mp?.org_slug ?? r.org.slug, l.project_slug ?? mp?.project_slug, l.page_id) : undefined;
              return (
                <li key={l.page_id} className="flex min-w-0 items-center gap-1 border-b py-1.5 last:border-0">
                  {l.visible ? <>
                    <Link to={href!} className="group/link flex min-w-0 flex-1 items-center gap-2.5 rounded-[10px] py-0.5 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80">
                      <ToneIcon tone={toneOf(l.page_type)} className="bg-tone-f text-tone" />
                      <span className="grid min-w-0">
                        <b className="truncate text-sm font-medium group-hover/link:underline">{l.title}</b>
                        <small className="flex min-w-0 flex-wrap items-center gap-x-1.5 text-[12px] text-faint">{PAGE_TYPE_LABEL[l.page_type]}{status(l)}<time dateTime={l.updated_at} title={fmtTime(l.updated_at)}>更新于 {fmtRel(l.updated_at, new Date(now))}</time></small>
                      </span>
                    </Link>
                    <Button size="icon" variant="ghost" aria-label={`预览 ${l.title}`} onClick={() => onPeek({ kind: "page", id: l.page_id, title: l.title, href })}><Eye /></Button>
                  </> : <span className="flex-1 py-1.5 text-sm text-muted-foreground">无权限查看</span>}
                  {r.me.can_contribute && <LinkMenu r={r} link={l} busy={busy} onMove={(stageId) => act(() => patch(`/stories/${r.id}/links/${l.page_id}`, { stage_id: stageId }), "已移动关联")} onRemove={() => act(() => del(`/stories/${r.id}/links/${l.page_id}`), "已取消关联")} />}
                </li>
              );
            })}
          </ul>
        </section>)}
      </div>
    </Box>
    {adding && <LinkDialog r={r} stageId={r.current_stage_id} onClose={() => setAdding(false)} onDone={onRefresh} />}
  </div>;
}

function Pill({ children, className }: { children: ReactNode; className?: string }) {
  return <span className={cn("rounded-full bg-secondary px-1.5 text-[11.5px] font-medium text-muted-foreground", className)}>{children}</span>;
}

/** 评论按时间正序显示，向前翻页时把更早的评论接在前面。详情页放在正文下方。 */
export function ItemComments({ r, onRefresh }: { r: Requirement; onRefresh: () => void }) {
  const [items, setItems] = useState<ItemComment[]>([]);
  const [older, setOlder] = useState<string | null>(null);
  const [error, setError] = useState<unknown>();
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [reply, setReply] = useState("");
  // 写评论默认收起成单行；聚焦展开，有内容时失焦不收起
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLTextAreaElement>(null);
  const expanded = open || !!reply;
  const collapse = () => { setReply(""); setOpen(false); box.current?.blur(); };
  const load = async (before: string | null) => {
    setLoading(true);
    setError(undefined);
    try {
      const page = await get<{ items: ItemComment[]; older_cursor: string | null }>(`/stories/${r.id}/comments${qs({ before })}`);
      setItems((old) => before ? [...page.items, ...old] : page.items);
      setOlder(page.older_cursor);
    } catch (e) { setError(e); } finally { setLoading(false); }
  };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { void load(null); }, [r.id]);
  const send = async (e: FormEvent) => {
    e.preventDefault();
    if (!reply.trim()) return;
    setBusy(true);
    try {
      const comment = await post<ItemComment>(`/stories/${r.id}/comments`, { body: reply });
      setItems((old) => [...old, comment]);
      collapse();
      toast.ok("已发表评论");
      onRefresh();
    } catch (e) { toast.err(errMsg(e)); } finally { setBusy(false); }
  };
  const upload = async (f: File) => {
    const file = await post<{ inline_url: string | null }>(`/${r.type.builtin === "bug" ? "bugs" : "stories"}/${r.id}/files${qs({ name: f.name })}`, f);
    onRefresh();
    if (!file.inline_url) toast.err("只有图片能内联显示，已作为附件上传");
    return file.inline_url;
  };
  const canUpload = r.type.builtin === "bug" || r.me.can_contribute;
  /** 粘贴 / 拖入的图片逐个上传，完成后在当时的光标处插入 Markdown 图片 */
  const insertImages = async (files: File[], el: HTMLTextAreaElement) => {
    for (const f of files.filter((x) => x.type.startsWith("image/"))) {
      try {
        const url = await upload(f);
        if (!url) continue;
        const [a, b] = [el.selectionStart, el.selectionEnd];
        const md = `${a > 0 && el.value[a - 1] !== "\n" ? "\n" : ""}![${f.name.replace(/[\\[\]\n\r]/g, "_")}](${url})\n`;
        setReply((v) => v.slice(0, a) + md + v.slice(b));
        requestAnimationFrame(() => el.setSelectionRange(a + md.length, a + md.length));
      } catch (e) { toast.err(`${f.name} 上传失败：${upErr(e)}`); }
    }
  };
  const takeFiles = (files: FileList, e: { preventDefault(): void }, el: HTMLTextAreaElement) => {
    if (!files.length) return;
    e.preventDefault(); // 无上传权限时也拦下，避免浏览器把文件路径插进文本或直接打开文件
    if (canUpload) void insertImages(Array.from(files), el);
  };
  return <Box title={`评论（${r.comments_count}）`} label="评论">
    <div data-item-comments="" data-bug-comments={r.type.builtin === "bug" ? "" : undefined} className="grid min-w-0 gap-4">
      <ErrorBox error={error} />
      {older && <Button size="sm" variant="ghost" disabled={loading} onClick={() => load(older)}>加载更早的评论</Button>}
      {!loading && !items.length && <p className="text-sm text-faint">还没有评论。</p>}
      {items.map((c) => <article key={c.id} className="min-w-0 border-b pb-3">
        <div className="mb-2 flex flex-wrap items-center gap-1.5 text-xs"><Initial name={c.author.name} className="size-5 text-[10px] ring-0" /><b>{c.author.name}</b><span className="rounded-full bg-secondary px-2 py-px">{c.source === "web" ? "网页" : c.source === "mcp" ? "MCP" : "API"}</span><time dateTime={c.created_at} className="text-faint">{fmtTime(c.created_at)}</time></div>
        <Md text={c.body} />
        {r.type.builtin === "bug" && (c.env?.branch || c.env?.commit_hash) && <p className="mt-1.5 font-mono text-xs text-faint [overflow-wrap:anywhere]">{c.env?.branch}{c.env?.branch && c.env?.commit_hash && " @ "}{c.env?.commit_hash?.slice(0, 8)}</p>}
      </article>)}
      {!r.closed_at ? <form onSubmit={send} className="grid gap-2">
        <Textarea ref={box} aria-label="写评论" placeholder="写下你的补充或反馈" value={reply} disabled={busy} rows={1}
          className={cn("resize-none", expanded ? "min-h-[7.5rem] max-h-60 overflow-y-auto" : "min-h-9")}
          onChange={(e) => setReply(e.target.value)} onFocus={() => setOpen(true)} onBlur={() => { if (!reply.trim()) setOpen(false); }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); e.currentTarget.form?.requestSubmit(); }
            // Esc：空内容收起；有内容不动，免得一下 Esc 丢掉写了一半的评论
            else if (e.key === "Escape" && !reply.trim()) collapse();
          }}
          onPaste={(e) => takeFiles(e.clipboardData.files, e, e.currentTarget)}
          onDragOver={(e) => { if (e.dataTransfer.types.includes("Files")) e.preventDefault(); }}
          onDrop={(e) => takeFiles(e.dataTransfer.files, e, e.currentTarget)} />
        {expanded && <div className="flex flex-wrap items-center justify-end gap-2">
          <span className="mr-auto text-xs text-muted-foreground">支持 Markdown；Ctrl / ⌘ + Enter 发表。{canUpload && "图片可粘贴或拖入。"}</span>
          <Button type="button" variant="ghost" disabled={busy} onClick={collapse}>取消</Button>
          <Button type="submit" disabled={busy || !reply.trim()}>发表评论</Button>
        </div>}
      </form> : <p className="text-sm text-faint">页面已关闭，不能发表评论。</p>}
    </div>
  </Box>;
}

function LinkMenu({ r, link, busy, onMove, onRemove }: { r: Requirement; link: ReqLink; busy: boolean; onMove: (id: string | null) => void; onRemove: () => void }) {
  const [moving, setMoving] = useState(false);
  return <DropdownMenu onOpenChange={() => setMoving(false)}><DropdownMenuTrigger asChild><Button size="icon" variant="ghost" aria-label="页面操作" disabled={busy}><MoreHorizontal /></Button></DropdownMenuTrigger><DropdownMenuContent>
    {moving ? <>
      <DropdownMenuItem onSelect={(e) => { e.preventDefault(); setMoving(false); }}>‹ 返回</DropdownMenuItem>
      {r.stages.map((s) => <DropdownMenuItem key={s.id} disabled={s.id === link.stage_id} onSelect={() => onMove(s.id)}>{s.name}</DropdownMenuItem>)}
      <DropdownMenuItem disabled={link.stage_id === null} onSelect={() => onMove(null)}>未分阶段</DropdownMenuItem>
    </> : <>
      <DropdownMenuItem onSelect={(e) => { e.preventDefault(); setMoving(true); }}>移到阶段 ▸</DropdownMenuItem>
      <DropdownMenuItem variant="destructive" onSelect={onRemove}>取消关联</DropdownMenuItem>
    </>}
  </DropdownMenuContent></DropdownMenu>;
}
