// 页面上的「@ 提醒」（POST /api/pages/{id}/mentions，api.md §7.18）：只有页面管理者能用。
// 候选人只列页面的可见名单里还没交的人（participation.pending），另可按群组 @（服务端展开后只提醒能看到页面的人）。
// 同一人同一页面 24 小时内只提醒一次，已交当前版本的人自动跳过，单次最多 200 人。
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { get, post } from "../api";
import { ErrorBox, fmtRel, Initial, toast, useAction, useLoad } from "../ui";
import type { Group, Paged, UserBrief } from "../types";

export type MentionCandidate = UserBrief & { mentioned_at?: string | null };
type Result = { mentioned: number; skipped_submitted: number; deduped: number };

export function MentionDialog({ open, onOpenChange, pageId, orgId, projectId, title, candidates, preselect, onDone }: {
  open: boolean; onOpenChange: (o: boolean) => void; pageId: string; orgId: string; projectId: string; title: string;
  candidates: MentionCandidate[]; preselect: boolean; onDone: () => void;
}) {
  const [q, setQ] = useState("");
  const [users, setUsers] = useState<Set<string>>(new Set());
  const [groups, setGroups] = useState<Set<string>>(new Set());
  const [note, setNote] = useState("");
  const send = useAction();
  const grp = useLoad(() => (open ? get<Paged<Group>>(`/orgs/${orgId}/groups?limit=200&include=project`) : Promise.resolve(null)), [open, orgId]);
  // 每次打开重置；从「还没投的人」打开时默认全选（24 小时内已 @ 过的不选）
  useEffect(() => {
    if (!open) return;
    setQ(""), setNote(""), setGroups(new Set());
    setUsers(new Set(preselect ? candidates.filter((c) => !recent(c.mentioned_at)).map((c) => c.id) : []));
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps
  const kw = q.trim().toLowerCase();
  const people = candidates.filter((c) => !kw || c.display_name.toLowerCase().includes(kw));
  // 与后端口径一致：只列组织级群组和本项目的项目群组
  const teams = (grp.data?.items ?? []).filter((g) => (!g.project_id || g.project_id === projectId) && (!kw || g.name.toLowerCase().includes(kw)));
  const toggle = (set: Set<string>, id: string, on: boolean) => { const s = new Set(set); if (on) s.add(id); else s.delete(id); return s; };
  const n = users.size + groups.size;
  const submit = () => send.run(async () => {
    const r = await post<Result>(`/pages/${pageId}/mentions`, { users: [...users], groups: [...groups], note: note.trim() || undefined });
    const parts = [r.mentioned ? `已提醒 ${r.mentioned} 人` : "没有新提醒", r.skipped_submitted && `${r.skipped_submitted} 人已交，跳过`, r.deduped && `${r.deduped} 人 24 小时内已提醒过`].filter(Boolean);
    toast.ok(parts.join("，"));
    onOpenChange(false);
    onDone();
  });
  const now = new Date();
  const row = "flex min-h-10 cursor-pointer items-center gap-2.5 rounded-[10px] px-2.5 py-1.5 text-[14px] hover:bg-accent has-[:focus-visible]:ring-[3px] has-[:focus-visible]:ring-ring/80";
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[88vh] flex-col rounded-[18px] p-6 sm:max-w-lg">
        <DialogHeader>
          <DialogTitle className="leading-snug [overflow-wrap:anywhere]">@ 提醒《{title}》</DialogTitle>
          <DialogDescription>对方会在工作台「@我的」里看到。只能 @ 能看到这个页面的人；同一人 24 小时内只提醒一次。</DialogDescription>
        </DialogHeader>
        <Input aria-label="搜索成员或群组" placeholder="搜索成员或群组" value={q} onChange={(e) => setQ(e.target.value)} />
        <div className="-mx-2.5 min-h-0 flex-1 overflow-y-auto">
          {candidates.length > 0 && <p className="px-2.5 pb-1 text-[12px] font-medium text-faint">还没参与的人</p>}
          {people.map((c) => (
            <label key={c.id} className={row}>
              <Checkbox checked={users.has(c.id)} onCheckedChange={(v) => setUsers((s) => toggle(s, c.id, v === true))} />
              <Initial name={c.display_name} className="size-6 text-[11px] ring-0" />
              <span className="min-w-0 flex-1 truncate">{c.display_name}</span>
              {c.mentioned_at && <small className="shrink-0 text-[12px] text-faint">已 @，{fmtRel(c.mentioned_at, now)}</small>}
            </label>
          ))}
          {teams.length > 0 && <p className="mt-2 px-2.5 pb-1 text-[12px] font-medium text-faint">群组（只提醒群里能看到页面的人）</p>}
          {teams.map((g) => (
            <label key={g.id} className={row}>
              <Checkbox checked={groups.has(g.id)} onCheckedChange={(v) => setGroups((s) => toggle(s, g.id, v === true))} />
              <span className="min-w-0 flex-1 truncate">{g.name}</span>
              <small className="shrink-0 text-[12px] text-faint tabular-nums">{g.member_count} 人</small>
            </label>
          ))}
          {!people.length && !teams.length && <p className="px-2.5 py-6 text-center text-[13px] text-muted-foreground">{kw ? "没有匹配的成员或群组" : "没有可以 @ 的人：大家都已参与"}</p>}
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="mention-note">留言（可选，200 字以内）</Label>
          <Textarea id="mention-note" rows={2} maxLength={200} value={note} onChange={(e) => setNote(e.target.value)} placeholder="例如：周五前投一下" />
        </div>
        <ErrorBox error={send.error} />
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>取消</Button>
          <Button onClick={submit} disabled={!n || send.busy} loading={send.busy} className={cn(!n && "opacity-60")}>
            {groups.size ? `@ ${users.size} 人、${groups.size} 个群组` : `@ ${users.size} 人`}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

const recent = (at?: string | null) => !!at && Date.now() - new Date(at).getTime() < 24 * 3600_000;
