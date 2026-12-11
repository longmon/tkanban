// 组织维护类型；项目只覆盖默认阶段，不改变已有事项。
import { useState, type FormEvent } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { StageListEditor, validateStages, type StageDraft } from "@/components/stage-editor";
import { ApiError, del, get, patch, post, put } from "../api";
import { ErrorBox, Field, FormDialog, Loading, Notice, Panel, toast, useAction, useLoad } from "../ui";
import type { ItemType, MyProject, Org, ProjectItemType } from "../types";

const impact = "已有事项不受影响，只影响以后新建的事项，以及没有单独设置的项目";
const drafts = (names: string[]): StageDraft[] => names.map((name) => ({ name }));
const names = (stages: StageDraft[]) => stages.map((s) => s.name.trim());

function typeError(error: unknown): unknown {
  if (!(error instanceof ApiError)) return error;
  const messages: Record<string, string> = {
    prefix_taken: "这个前缀已被占用", name_taken: "已有同名类型", prefix_locked: "已有事项，前缀不能再改",
    too_many_types: "最多 30 个类型", cannot_disable_builtin: "内置需求和 Bug 类型不能停用",
    validation_failed: "请检查类型名称、编号前缀和阶段名称是否符合要求",
  };
  return messages[error.code] ? new Error(messages[error.code]) : error;
}

export function OrgItemTypes({ org }: { org: Org }) {
  const q = useLoad(() => get<{ items: ItemType[] }>(`/orgs/${org.id}/item-types`), [org.id]);
  const [selected, setSelected] = useState<string>();
  const [creating, setCreating] = useState(false);
  const item = q.data?.items.find((t) => t.id === selected) ?? q.data?.items[0];
  const saved = (t: ItemType) => { setSelected(t.id); q.reload(); };
  return <div data-item-types>
    <ErrorBox error={q.error} />
    {q.loading && !q.data && <Loading />}
    {q.data && <div className="grid gap-6 lg:grid-cols-[220px_minmax(0,1fr)]">
      <Panel title="事项类型">
        <div className="grid gap-2">
          {q.data.items.map((t) => <Button key={t.id} variant={item?.id === t.id ? "secondary" : "ghost"} className="h-auto justify-start whitespace-normal py-3" aria-pressed={item?.id === t.id} onClick={() => setSelected(t.id)}>
            <span className="flex w-full flex-wrap items-center gap-2"><span>{t.name}</span><span className="ml-auto font-mono text-xs text-muted-foreground">{t.prefix}</span>{t.disabled && <Badge variant="secondary">已停用</Badge>}</span>
          </Button>)}
        </div>
        <Button variant="outline" onClick={() => setCreating(true)}>＋ 新增类型</Button>
      </Panel>
      {item && <Panel title={item.name} desc="设置名称、编号前缀和默认阶段">
        <TypeForm key={JSON.stringify(item)} item={item} orgId={org.id} onSaved={saved} />
      </Panel>}
    </div>}
    {creating && <FormDialog title="新增事项类型" desc={impact} onClose={() => setCreating(false)} wide>
      <TypeForm orgId={org.id} onSaved={(t) => { saved(t); setCreating(false); }} onCancel={() => setCreating(false)} />
    </FormDialog>}
  </div>;
}

function TypeForm({ item, orgId, onSaved, onCancel }: { item?: ItemType; orgId: string; onSaved: (t: ItemType) => void; onCancel?: () => void }) {
  const [name, setName] = useState(item?.name ?? "");
  const [prefix, setPrefix] = useState(item?.prefix ?? "");
  const [stages, setStages] = useState(drafts(item?.default_stages ?? []));
  const a = useAction();
  const save = (e: FormEvent) => {
    e.preventDefault();
    a.run(async () => {
      if ([...name.trim()].length < 1 || [...name.trim()].length > 20) throw new Error("类型名称须为 1–20 个字");
      if (!/^[A-Z][A-Z0-9]{1,9}$/.test(prefix.trim())) throw new Error("编号前缀须为 2–10 位大写字母或数字，并以字母开头");
      const error = validateStages(stages);
      if (error) throw new Error(error);
      const body = { name: name.trim(), prefix: prefix.trim(), default_stages: names(stages) };
      const t = item ? await patch<ItemType>(`/item-types/${item.id}`, body) : await post<ItemType>(`/orgs/${orgId}/item-types`, body);
      toast.ok(item ? "已保存" : "已创建类型");
      onSaved(t);
    });
  };
  return <form className="form" onSubmit={save}>
    <Field label="名称"><Input required value={name} onChange={(e) => setName(e.target.value)} /></Field>
    <Field label="编号前缀" hint={item?.prefix_locked ? `已有 ${item.item_count} 条事项，前缀不能再改` : "2–10 位大写字母或数字，以字母开头，例如 ACT"}>
      <Input aria-label="编号前缀" required className="font-mono" disabled={item?.prefix_locked} value={prefix} onChange={(e) => setPrefix(e.target.value)} />
    </Field>
    <div role="group" aria-label="默认阶段" className="grid gap-2"><p className="text-[13px] font-medium">默认阶段</p><StageListEditor value={stages} onChange={setStages} disabled={a.busy} /></div>
    {item && <Notice tone="info">{impact}</Notice>}
    <ErrorBox error={typeError(a.error)} />
    <div className="form-actions">
      {item && item.builtin !== "story" && item.builtin !== "bug" && <Button type="button" variant="outline" className="mr-auto" disabled={a.busy} onClick={() => a.run(async () => {
        const t = await patch<ItemType>(`/item-types/${item.id}`, { disabled: !item.disabled });
        toast.ok(item.disabled ? "已重新启用" : "已停用类型");
        onSaved(t);
      })}>{item.disabled ? "重新启用" : "停用这个类型"}</Button>}
      {onCancel && <Button type="button" variant="ghost" onClick={onCancel}>取消</Button>}
      <Button type="submit" disabled={a.busy} loading={a.busy}>{item ? "保存" : "创建类型"}</Button>
    </div>
  </form>;
}

export function ProjectItemTypes({ project }: { project: Pick<MyProject, "id"> }) {
  const q = useLoad(() => get<{ items: ProjectItemType[] }>(`/projects/${project.id}/item-types`), [project.id]);
  const [editing, setEditing] = useState<ProjectItemType | null>(null);
  const a = useAction();
  return <div data-project-item-types className="grid gap-4">
    <p className="text-sm text-muted-foreground">跟随组织，或为本项目单独设置默认阶段。只影响以后新建的事项。</p>
    <ErrorBox error={q.error || typeError(a.error)} />
    {q.loading && !q.data && <Loading />}
    {q.data?.items.map((t) => <div key={t.id} data-item-type={t.id} className={`grid gap-3 rounded-lg border p-4 ${t.disabled ? "opacity-60" : ""}`}>
      <div className="flex flex-wrap items-center gap-2">
        <strong className="text-sm">{t.name}</strong><span className="font-mono text-xs text-muted-foreground">{t.prefix}</span>
        <Badge variant={t.overridden ? "default" : "secondary"}>{t.overridden ? "本项目单独一套" : "跟随组织"}</Badge>
        {t.disabled && <Badge variant="secondary">已停用</Badge>}
        <div className="ml-auto flex flex-wrap gap-2">
          <Button size="sm" variant="outline" disabled={a.busy} onClick={() => setEditing(t)}>{t.overridden ? "编辑" : "本项目单独设置"}</Button>
          {t.overridden && <Button size="sm" variant="ghost" disabled={a.busy} onClick={() => {
            if (confirm(`确定将「${t.name}」改回跟随组织？本项目单独设置的阶段将被移除，已有事项不受影响。`)) a.run(async () => {
              await del(`/projects/${project.id}/item-types/${t.id}`);
              toast.ok("已改回跟随组织");
              q.reload();
            });
          }}>改回跟随组织</Button>}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        {t.default_stages.length ? t.default_stages.map((name, i) => <span key={name} className="flex items-center gap-2">{i > 0 && <span aria-hidden>→</span>}<span className="rounded-md bg-muted px-2 py-1">{name}</span></span>) : "无默认阶段"}
      </div>
    </div>)}
    {editing && <ProjectStagesDialog projectId={project.id} item={editing} onClose={() => setEditing(null)} onSaved={q.reload} />}
  </div>;
}

function ProjectStagesDialog({ projectId, item, onClose, onSaved }: { projectId: string; item: ProjectItemType; onClose: () => void; onSaved: () => void }) {
  const [stages, setStages] = useState(drafts(item.overridden ? item.default_stages : item.org_default_stages));
  const a = useAction();
  return <FormDialog title={`${item.name}：本项目单独设置`} desc="保存后，本项目新建的事项使用这套阶段；组织以后调整默认阶段不会影响这套设置。" onClose={onClose} wide>
    <form className="form" onSubmit={(e) => {
      e.preventDefault();
      a.run(async () => {
        const error = validateStages(stages);
        if (error) throw new Error(error);
        await put(`/projects/${projectId}/item-types/${item.id}`, { default_stages: names(stages) });
        toast.ok("已保存项目阶段");
        onSaved();
        onClose();
      });
    }}>
      <div role="group" aria-label="默认阶段" className="grid gap-2"><p className="text-[13px] font-medium">默认阶段</p><StageListEditor value={stages} onChange={setStages} disabled={a.busy} /></div>
      <ErrorBox error={typeError(a.error)} />
      <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" disabled={a.busy} loading={a.busy}>保存</Button></div>
    </form>
  </FormDialog>;
}
