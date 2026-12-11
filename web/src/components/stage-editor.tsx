import { useRef, useState } from "react";
import { ArrowDown, ArrowUp, GripVertical, Trash2 } from "lucide-react";
import { Button } from "./ui/button";
import { Input } from "./ui/input";

export type StageDraft = { id?: string; name: string };
export function validateStages(v: StageDraft[]): string | null {
  if (v.length > 20) return "最多 20 个阶段";
  const names = v.map((s) => s.name.trim());
  if (names.some((n) => [...n].length < 1 || [...n].length > 20)) return "阶段名去掉首尾空白后须为 1–20 个字";
  if (new Set(names).size !== names.length) return "阶段名不能重复";
  return null;
}

export function StageListEditor({ value, onChange, counts, currentId, disabled }: {
  value: StageDraft[]; onChange: (v: StageDraft[]) => void; counts?: Record<string, number>; currentId?: string | null; disabled?: boolean;
}) {
  const drag = useRef<number | null>(null);
  const [removed, setRemoved] = useState<{ id: string; name: string; count: number }[]>([]);
  const move = (from: number, to: number) => {
    if (disabled || from === to || to < 0 || to >= value.length) return;
    const next = [...value];
    next.splice(to, 0, next.splice(from, 1)[0]);
    onChange(next);
  };
  return <div className="grid gap-2">
    {value.map((s, i) => <div key={s.id ?? `new-${i}`} className="flex flex-wrap items-center gap-1 rounded-lg border p-2"
      onDragOver={(e) => e.preventDefault()} onDrop={(e) => { e.preventDefault(); if (drag.current !== null) move(drag.current, i); drag.current = null; }}>
      <span draggable={!disabled} onDragStart={() => { drag.current = i; }} onDragEnd={() => { drag.current = null; }} aria-label="拖动调整顺序" className="cursor-grab text-faint"><GripVertical className="size-4" /></span>
      <Button type="button" size="icon" variant="ghost" aria-label={`上移第 ${i + 1} 个阶段`} disabled={disabled || i === 0} onClick={() => move(i, i - 1)}><ArrowUp /></Button>
      <Button type="button" size="icon" variant="ghost" aria-label={`下移第 ${i + 1} 个阶段`} disabled={disabled || i === value.length - 1} onClick={() => move(i, i + 1)}><ArrowDown /></Button>
      <Input aria-label={`第 ${i + 1} 个阶段名称`} className="min-w-20 flex-1" value={s.name} disabled={disabled} onChange={(e) => onChange(value.map((x, j) => j === i ? { ...x, name: e.target.value } : x))} />
      {counts && <small className="text-faint">{s.id ? counts[s.id] ?? 0 : 0} 项</small>}
      {s.id && currentId === s.id && <small className="text-primary">当前</small>}
      <Button type="button" size="icon" variant="ghost" aria-label={`删除第 ${i + 1} 个阶段`} disabled={disabled} onClick={() => {
        const count = s.id ? counts?.[s.id] ?? 0 : 0;
        if (count && s.id) setRemoved((old) => [...old.filter((x) => x.id !== s.id), { id: s.id!, name: s.name, count }]);
        onChange(value.filter((_, j) => j !== i));
      }}><Trash2 /></Button>
    </div>)}
    {removed.filter((s) => !value.some((v) => v.id === s.id)).map((s) => <p key={s.id} role="status" className="text-xs text-muted-foreground">「{s.name}」：其中 {s.count} 项会移到未分阶段</p>)}
    <Button type="button" variant="outline" disabled={disabled || value.length >= 20} onClick={() => onChange([...value, { name: "" }])}>＋ 加一个阶段</Button>
  </div>;
}
