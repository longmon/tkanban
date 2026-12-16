// /kb/new：成员手动添加知识（POST /api/kb，api.md §7.14）。
// 文件只在浏览器里解析成纯文本填进正文框，原文件不上传；解析库在点导入时才懒加载（lib/file-text）。
import { useEffect, useRef, useState, type FormEvent } from "react";
import { FileUp, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { get, post, qs } from "../api";
import { Link, navigate } from "../router";
import { ErrorBox, Field, Notice, Page, PageHeader, toast, useAction, useLoad, useMyProjects, NativeSelect } from "../ui";
import { kbDetailHref, kbHref, useOrg, useScope } from "../nav";
import type { KbEntry, KbList } from "../types";
import { ACCEPT, byteLen as bytes, clip, fileToText, ImportError, MAX_CONTENT_BYTES as MAX } from "../lib/file-text";

export function KbAdd() {
  const org = useOrg();
  const { project } = useScope();
  const mine = useMyProjects().data;
  const projects = (mine ?? []).filter((p) => p.org.id === org?.id);
  const [scope, setScope] = useState("");
  useEffect(() => { if (!scope && org && mine) setScope(project ? project.id : "org"); }, [scope, org, mine, project]);
  const [title, setTitle] = useState("");
  const [tags, setTags] = useState("");
  const [content, setContent] = useState("");
  const [parsing, setParsing] = useState<{ name: string; step: string } | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const abort = useRef<AbortController | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const a = useAction();
  const meta = useLoad(() => (org ? get<KbList>(`/kb${qs({ org_id: org.id, limit: 1 })}`) : Promise.resolve(null)), [org?.id]);
  useEffect(() => () => abort.current?.abort(), []);
  const back = kbHref(org?.slug, project?.slug);

  const tagList = tags.split(/[,，\s]+/).map((t) => t.trim()).filter(Boolean);
  const tagError = tagList.length > 10 ? "标签最多 10 个" : tagList.some((t) => [...t].length > 20) ? "每个标签最多 20 个字" : null;
  const size = bytes(content);

  const importFiles = async (files: File[]) => {
    if (!files.length || parsing) return;
    const ctl = new AbortController();
    abort.current = ctl;
    setNotice(null);
    try {
      let text = content;
      let firstName = "";
      for (const f of files) {
        setParsing({ name: f.name, step: "" });
        try {
          const t = (await fileToText(f, ctl.signal, (step) => setParsing({ name: f.name, step }))).trim();
          if (ctl.signal.aborted) return;
          text = text.trim() ? `${text.trimEnd()}\n\n--- ${f.name} ---\n\n${t}` : t;
          firstName ||= f.name.replace(/\.[^.]+$/, "");
        } catch (e) {
          if (ctl.signal.aborted) return;
          toast.err(e instanceof ImportError ? e.message : `${f.name} 解析失败：${e instanceof Error ? e.message : String(e)}`);
        }
      }
      const [clipped, cut] = clip(text);
      if (cut) setNotice("已截断到 256KB，提交后会按截断后的内容提炼");
      text = clipped;
      setContent(text);
      if (!title.trim() && firstName) setTitle(firstName.slice(0, 200));
    } finally {
      if (abort.current === ctl) { abort.current = null; setParsing(null); }
      if (fileRef.current) fileRef.current.value = "";
    }
  };
  const cancel = () => { abort.current?.abort(); abort.current = null; setParsing(null); };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!org || tagError || size > MAX) return;
    void a.run(async () => {
      const body = { title: title.trim(), content, tags: tagList.length ? tagList : undefined, ...(scope === "org" ? { org_id: org.id } : { project_id: scope }) };
      const entry = await post<KbEntry>("/kb", body);
      toast.ok(meta.data?.enabled === false ? "已提交，只保存了原文（未启用知识库提炼）" : "已提交，正在提炼");
      const targetProjSlug = entry.project?.slug ?? (scope === "org" ? null : projects.find((p) => p.id === scope)?.slug ?? null);
      navigate(kbDetailHref(entry.org?.slug ?? org.slug, targetProjSlug, entry.id));
    });
  };

  if (!org) return <Page><Notice tone="warning">先加入一个组织，才能往知识库里添加内容。</Notice></Page>;
  return (
    <Page>
      <PageHeader crumbs={<Link to={back}>知识库</Link>} title="添加知识"
        desc="写下经验、规范或排障记录；也可以从文件导入文字。文件只在浏览器里解析，提交的是正文框里的纯文本，原文件不会上传。" />
      {meta.data && !meta.data.enabled && <Notice tone="info">未启用知识库提炼：提交后只保存原文，等超级管理员启用后才会提炼成大白话。</Notice>}
      {/* 宽屏：标题、正文、操作在主栏，范围和标签在右栏（栅格同事项表单）；窄屏按原顺序堆叠 */}
      <form onSubmit={submit} className="grid items-start gap-5 min-[1100px]:grid-cols-[minmax(0,1fr)_340px] min-[1100px]:grid-rows-[auto_auto_auto_1fr] min-[1100px]:gap-x-7 min-[1500px]:grid-cols-[minmax(0,1fr)_392px] [&>*]:min-w-0 min-[1100px]:[&>*]:col-start-1" data-kb-add="">
        <Field label="标题"><Input required maxLength={200} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="例如：退款接口超时的排查步骤" /></Field>
        <div className="grid gap-4 sm:max-[1099px]:grid-cols-2 min-[1100px]:!col-start-2 min-[1100px]:row-span-4 min-[1100px]:row-start-1">
          <div className="grid gap-2">
            <span className="text-[13px] font-medium">范围</span>
            <NativeSelect aria-label="范围" value={scope} onChange={setScope}
              options={[["org", `整个组织：${org.name}`], ...projects.map((p) => [p.id, `项目：${p.name}`] as [string, string])]} />
          </div>
          <Field label="标签（可选）" hint={tagError ? <span className="text-destructive">{tagError}</span> : "用逗号或空格分隔，最多 10 个，每个不超过 20 字"}>
            <Input value={tags} onChange={(e) => setTags(e.target.value)} placeholder="例如：退款 超时" aria-invalid={!!tagError} />
          </Field>
        </div>
        <div className="grid gap-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <label htmlFor="kb-content" className="text-[13px] font-medium">正文</label>
            <div className="flex items-center gap-2">
              {parsing && <span role="status" className="inline-flex items-center gap-1.5 text-[13px] text-muted-foreground"><Loader2 className="size-3.5 animate-spin" aria-hidden="true" />正在解析 {parsing.name}{parsing.step && `（${parsing.step}）`}</span>}
              {parsing ? <Button type="button" size="sm" variant="ghost" onClick={cancel}>取消导入</Button>
                : <Button type="button" size="sm" variant="outline" onClick={() => fileRef.current?.click()}><FileUp />从文件导入</Button>}
              <input ref={fileRef} type="file" multiple accept={ACCEPT} hidden aria-label="选择要导入的文件" onChange={(e) => void importFiles(Array.from(e.target.files ?? []))} />
            </div>
          </div>
          <Textarea id="kb-content" required value={content} onChange={(e) => setContent(e.target.value)} disabled={!!parsing}
            placeholder="直接写，或把文件拖到这里（md、txt、csv、json、log、html、pdf、docx、xlsx，单个不超过 20MB）"
            className="min-h-[18rem] max-h-[60dvh] overflow-y-auto"
            onDragOver={(e) => { if (e.dataTransfer.types.includes("Files")) e.preventDefault(); }}
            onDrop={(e) => { if (e.dataTransfer.files.length) { e.preventDefault(); void importFiles(Array.from(e.dataTransfer.files)); } }} />
          <div className="flex flex-wrap justify-between gap-2 text-xs text-muted-foreground">
            <span>{notice ? <span className="text-warning">{notice}</span> : "支持 Markdown。"}</span>
            <span className={cn("tabular-nums", size > MAX && "text-destructive")}>{(size / 1024).toFixed(1)} KB / 256 KB</span>
          </div>
        </div>
        <ErrorBox error={a.error} />
        <div className="form-actions">
          <Button type="button" variant="ghost" onClick={() => (history.length > 1 ? history.back() : navigate(back))}>取消</Button>
          <Button type="submit" loading={a.busy} disabled={a.busy || !!parsing || !!tagError || size > MAX || !scope}>提交</Button>
        </div>
      </form>
    </Page>
  );
}
