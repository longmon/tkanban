// Markdown 渲染（react-markdown：不渲染原始 HTML、过滤 javascript: 链接）与编辑框（粘贴 / 拖拽 / 选择图片）
import { useEffect, useId, useRef, useState } from "react";
import type Vditor from "vditor";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { ApiError, errMsg } from "../api";
import { toast } from "../ui";
import { MdPre } from "./code-block";

const IMG_ACCEPT = "image/png,image/jpeg,image/gif,image/webp";
// 这些代码块语言 Vditor 会去加载对应渲染脚本（未随站点发布），预览里改成普通代码块。
const PLAIN_LANG = /language-(?:math|mermaid|echarts|mindmap|flowchart|graphviz|plantuml|markmap|smiles|abc)\b/g;

// Vditor 自己用同步 XHR + 内联 <script> 注入图标，CSP（script-src 'self'）会拦；先用外链脚本加载并占住同一 id，Vditor 就会跳过。
function loadIcons(cdn: string) {
  if (document.getElementById("vditorIconScript")) return Promise.resolve();
  return new Promise<void>((resolve, reject) => {
    const el = document.createElement("script");
    el.id = "vditorIconScript";
    el.src = `${cdn}/dist/js/icons/ant.js`;
    el.onload = () => resolve();
    el.onerror = () => { el.remove(); reject(new Error("图标加载失败")); };
    document.head.appendChild(el);
  });
}

export function Md({ text }: { text: string }) {
  return (
    <div className="md">
      <Markdown remarkPlugins={[remarkGfm]} components={{ pre: MdPre, img: ({ node: _n, ...p }) => <img {...p} loading="lazy" className="my-2 max-w-full rounded-[8px] border" /> }}>{text}</Markdown>
    </div>
  );
}

/** upload 返回图片 URL 或完整 Markdown 图片语法（失败返回 null）。 */
export function MdEditor({ value, onChange, upload, label, rows = 10, placeholder, disabled, size }: {
  value: string; onChange: (v: string | ((v: string) => string)) => void; upload?: (f: File) => Promise<string | null>;
  label: string; rows?: number; placeholder?: string; disabled?: boolean; size?: "lg" | "sm";
}) {
  const container = useRef<HTMLDivElement>(null);
  const editor = useRef<Vditor | null>(null);
  const latest = useRef({ value, onChange, upload, disabled, placeholder });
  latest.current = { value, onChange, upload, disabled, placeholder };
  const ready = useRef(false);
  const revision = useRef(0);
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);
  const labelId = useId();
  const hasUpload = Boolean(upload);
  const cdn = `${import.meta.env.BASE_URL}vditor`;

  useEffect(() => {
    let cancelled = false;
    let instance: Vditor | null = null;
    let initialized = false;
    const host = document.createElement("div");
    container.current?.appendChild(host);
    setLoading(true);
    setFailed(false);
    const applyTheme = () => {
      if (!initialized || cancelled || !instance) return;
      const dark = document.documentElement.classList.contains("dark");
      instance.setTheme(dark ? "dark" : "classic", dark ? "dark" : "light", dark ? "github-dark" : "github", `${cdn}/dist/css/content-theme`);
    };
    const observer = new MutationObserver(applyTheme);
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });

    void (async () => {
      const [{ default: Editor }] = await Promise.all([
        import("vditor"), import("vditor/dist/index.css"), import("./vditor.css"), loadIcons(cdn),
      ]);
      if (cancelled) return;
      instance = new Editor(host, {
        cdn, lang: "zh_CN", mode: "ir", height: "100%", minHeight: 0,
        // 初值放到 after 里关掉行内公式之后再 setValue，否则首屏 $…$ 会去加载 KaTeX。
        value: "", placeholder: latest.current.placeholder,
        cache: { enable: false },
        theme: document.documentElement.classList.contains("dark") ? "dark" : "classic",
        toolbar: ["headings", "bold", "italic", "strike", "link", "|", "list", "ordered-list", "check", "quote", "code", "table", ...(hasUpload ? ["upload"] : []), "|", "undo", "redo", "edit-mode", "both"],
        toolbarConfig: { pin: false },
        preview: {
          mode: "both", actions: [], url: "",
          // 站内 Md 渲染不做代码高亮、公式和图表；编辑器保持一致，也不去加载未随站点发布的 highlight.js / KaTeX / 图表脚本。
          hljs: { enable: false, style: "github" },
          markdown: { codeBlockPreview: false, mathBlockPreview: false, sanitize: true },
          render: { media: { enable: false } },
          transform: (html) => html.replace(PLAIN_LANG, "language-text"),
        },
        upload: hasUpload ? {
          accept: IMG_ACCEPT, multiple: true,
          handler: async (files) => {
            if (cancelled || latest.current.disabled || !latest.current.upload || !instance) return null;
            const active = instance;
            const version = revision.current;
            const selection = window.getSelection();
            let range = selection?.rangeCount && host.contains(selection.anchorNode) ? selection.getRangeAt(0).cloneRange() : null;
            for (const file of files) {
              if (!file.type.startsWith("image/")) {
                toast.err("只能插入图片；其他文件请作为附件上传");
                continue;
              }
              try {
                const result = await latest.current.upload(file);
                if (cancelled || version !== revision.current || latest.current.disabled || editor.current !== active) return null;
                if (!result) continue;
                if (range && host.contains(range.commonAncestorContainer)) {
                  active.focus();
                  selection?.removeAllRanges();
                  selection?.addRange(range);
                } else {
                  active.focus();
                }
                const name = file.name.replace(/[\\\[\]\n\r]/g, "_");
                active.insertMD(result.trimStart().startsWith("![") ? `${result}\n` : `![${name}](<${result.replace(/>/g, "%3E")}>)\n`);
                range = selection?.rangeCount ? selection.getRangeAt(0).cloneRange() : null;
              } catch (e) {
                if (!cancelled) toast.err(`${file.name} 上传失败：${upErr(e)}`);
              }
            }
            return null;
          },
        } : { url: "", handler: undefined },
        input: (text) => {
          if (!cancelled && initialized && !latest.current.disabled && text !== latest.current.value) latest.current.onChange(text);
        },
        after: () => {
          // Vditor 内部异步加载语言与 lute；等待初始化后才能安全 destroy。
          initialized = true;
          if (cancelled) { instance?.destroy(); return; }
          // 行内 $公式$ 按普通文本处理（Lute 有此开关，类型声明里没有）。
          (instance?.vditor.lute as unknown as { SetInlineMath(on: boolean): void } | undefined)?.SetInlineMath(false);
          host.querySelectorAll<HTMLElement>("[contenteditable]").forEach((field) => {
            field.setAttribute("aria-labelledby", labelId);
            field.setAttribute("role", "textbox");
            field.setAttribute("aria-multiline", "true");
          });
          editor.current = instance;
          ready.current = true;
          if (instance?.getValue() !== latest.current.value) instance?.setValue(latest.current.value, true);
          if (latest.current.disabled) instance?.disabled();
          applyTheme();
          setLoading(false);
        },
      });
    })().catch((e: unknown) => {
      if (!cancelled) { setFailed(true); setLoading(false); toast.err(`编辑器加载失败：${errMsg(e)}`); }
    });
    return () => {
      cancelled = true;
      observer.disconnect();
      ready.current = false;
      editor.current = null;
      revision.current++;
      if (initialized) instance?.destroy();
      host.remove();
    };
  }, [cdn, hasUpload, labelId]);

  useEffect(() => {
    if (ready.current && editor.current && editor.current.getValue() !== value) {
      revision.current++;
      // setValue 不触发 input；清空时同时清除撤销栈，避免恢复已提交的内容。
      editor.current.setValue(value, !value);
    }
  }, [value]);
  useEffect(() => {
    if (!ready.current || !editor.current) return;
    if (disabled) editor.current.disabled();
    else editor.current.enable();
  }, [disabled]);

  const lg = (size ?? (rows >= 12 ? "lg" : "sm")) === "lg";
  const hint = <span className="text-xs text-muted-foreground">支持 Markdown；工具栏可切换即时渲染和分屏预览。{upload && "图片可粘贴、拖入或通过工具栏上传。"}</span>;
  return (
    <div className={`md-editor md-editor--${lg ? "lg" : "sm"} grid min-w-0 gap-2`} role="group" aria-labelledby={labelId} aria-disabled={disabled}>
      {/* 整页编辑器（lg）把提示放在标签旁，编辑器下边框留给页面的操作栏紧贴 */}
      {lg ? <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1"><span id={labelId} className="text-[13px] font-medium">{label}</span>{hint}</div>
        : <span id={labelId} className="text-[13px] font-medium">{label}</span>}
      <div className="md-editor__frame" aria-busy={loading}>
        <div ref={container} className="md-editor__mount" inert={disabled}
          onPasteCapture={(event) => {
            // Vditor 无 upload 时会把文件转为 base64；这里明确关闭文件插入。
            if (!upload && event.clipboardData.files.length) { event.preventDefault(); event.stopPropagation(); }
          }}
          onDropCapture={(event) => {
            if (!upload && event.dataTransfer.files.length) { event.preventDefault(); event.stopPropagation(); }
          }}
          onDragOverCapture={(event) => {
            if (!upload && event.dataTransfer.types.includes("Files")) event.preventDefault();
          }} />
        {loading && <span className="md-editor__status text-sm text-muted-foreground" role="status">正在加载编辑器…</span>}
        {failed && <span className="md-editor__status text-sm text-destructive" role="alert">编辑器加载失败，请刷新页面重试。</span>}
      </div>
      {!lg && hint}
    </div>
  );
}

/** 上传失败原因：413 = 附件总量 / 单个大小超限 */
export const upErr = (e: unknown) => (e instanceof ApiError && e.status === 413 ? `附件超出上限：${e.message}` : errMsg(e));
