import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { StageListEditor, validateStages, type StageDraft } from "@/components/stage-editor";
import { post, put } from "@/api";
import { ErrorBox, Field, FormDialog, toast, useAction } from "@/ui";
import type { Requirement, Stage } from "@/types";

export function StageSwitch({ r, onDone }: { r: Requirement; onDone: () => void }) {
  const [target, setTarget] = useState<Stage | null>(null);
  const [edit, setEdit] = useState(false);
  const [note, setNote] = useState("");
  const a = useAction();
  const at = r.stages.findIndex((s) => s.id === r.current_stage_id);
  const label = <>当前阶段 <b>{r.stages[at]?.name ?? "无"}</b></>;
  return <>
    {r.me.can_edit_stages ? <DropdownMenu><DropdownMenuTrigger asChild><Button variant="ghost" size="sm" className="h-auto rounded-sm p-0 text-[13px] font-normal text-inherit hover:bg-transparent" data-stage-switch="">{label} · 切换 ▾</Button></DropdownMenuTrigger>
      <DropdownMenuContent>{r.stages.map((s, i) => <DropdownMenuItem key={s.id} onSelect={() => { setNote(""); setTarget(s); }} className={i === at ? "font-bold" : ""}>{i < at ? "✓ " : ""}{s.name}</DropdownMenuItem>)}
        <DropdownMenuSeparator /><DropdownMenuItem onSelect={() => setEdit(true)}>调整阶段…</DropdownMenuItem>
      </DropdownMenuContent></DropdownMenu> : <span>{label}</span>}
    {target && <FormDialog onClose={() => setTarget(null)} title={`切换到「${target.name}」`}>
      <form className="form" onSubmit={(e) => { e.preventDefault(); a.run(async () => { await post(`/stories/${r.id}/stage`, { stage_id: target.id, note: note.trim() || null }); toast.ok("已切换阶段"); onDone(); setTarget(null); }); }}>
        <Field label="说明（可选）"><Textarea maxLength={2000} value={note} onChange={(e) => setNote(e.target.value)} /></Field>
        <ErrorBox error={a.error} /><div className="form-actions"><Button type="button" variant="ghost" onClick={() => setTarget(null)}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy}>确定</Button></div>
      </form>
    </FormDialog>}
    {edit && <StagesDialog r={r} onClose={() => setEdit(false)} onDone={onDone} />}
  </>;
}

export function StagesDialog({ r, onClose, onDone }: { r: Requirement; onClose: () => void; onDone: () => void }) {
  const [value, setValue] = useState<StageDraft[]>(r.stages.map(({ id, name }) => ({ id, name })));
  const a = useAction();
  const error = validateStages(value);
  return <FormDialog wide onClose={onClose} title={`调整 ${r.code} 的阶段`} desc="只修改这一条事项。删除阶段后，其中的内容会移到未分阶段；删除当前阶段后会退到前一个阶段。">
    <form data-stages-dialog="" className="form" onSubmit={(e) => { e.preventDefault(); if (error) return; a.run(async () => { await put(`/stories/${r.id}/stages`, { stages: value.map((s) => ({ ...s, name: s.name.trim() })) }); toast.ok("已调整阶段"); onDone(); onClose(); }); }}>
      <StageListEditor value={value} onChange={setValue} counts={Object.fromEntries(r.stages.map((s) => [s.id, s.link_count]))} currentId={r.current_stage_id} disabled={a.busy} />
      <Button type="button" variant="ghost" disabled={a.busy} onClick={() => setValue(r.type.default_stages.map((name) => ({ id: r.stages.find((s) => s.name === name)?.id, name })))}>恢复为类型默认</Button>
      {error && <p role="alert" className="text-sm text-destructive">{error}</p>}<ErrorBox error={a.error} />
      <div className="form-actions"><Button type="button" variant="ghost" onClick={onClose}>取消</Button><Button type="submit" loading={a.busy} disabled={a.busy || !!error}>保存</Button></div>
    </form>
  </FormDialog>;
}
