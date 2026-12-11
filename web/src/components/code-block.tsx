import { useEffect, useRef, useState, type ComponentProps } from "react";
import { Check, Copy, X } from "lucide-react";
import type { ExtraProps } from "react-markdown";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { writeClipboard } from "@/lib/clipboard";
import { cn } from "@/lib/utils";

type CodeBlockProps = Omit<ComponentProps<"pre">, "ref"> & {
  msg?: string;
  preClassName?: string;
  copyText?: string;
};

export function CodeBlock({ msg, className, preClassName, copyText, children, "aria-label": label = "复制代码", ...pre }: CodeBlockProps) {
  const ref = useRef<HTMLPreElement>(null);
  const [state, setState] = useState<"idle" | "ok" | "fail">("idle");
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  const copy = async () => {
    const ok = await writeClipboard(copyText ?? ref.current?.textContent ?? "");
    if (!ref.current) return;
    setState(ok ? "ok" : "fail");
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setState("idle"), 1500);
    if (ok) {
      if (msg) toast.success(msg);
    } else {
      toast.error("复制失败，请手动选中代码复制");
    }
  };

  return (
    <div className={cn("code-block flex min-w-0 max-w-full items-start", className)}>
      <pre ref={ref} {...pre} className={cn("min-w-0 flex-1 overflow-x-auto", preClassName)}>{children}</pre>
      <div className="m-1 ml-0 grid w-12 shrink-0 justify-items-end">
        <Button type="button" variant="ghost" size="icon-sm" className="text-faint [@media(any-pointer:coarse)]:size-11"
          aria-label={label} title={label} data-copied={state === "ok" || undefined} onClick={() => void copy()}>
          {state === "ok" ? <Check aria-hidden="true" className="size-3.5 text-mint-ink" /> : state === "fail" ? <X aria-hidden="true" className="size-3.5 text-destructive" /> : <Copy aria-hidden="true" className="size-3.5" />}
        </Button>
        <span role="status" className="text-right text-xs leading-4 font-medium whitespace-nowrap">
          {state === "ok" && <span className="text-mint-ink">已复制</span>}
          {state === "fail" && <span className="text-destructive">复制失败</span>}
        </span>
      </div>
    </div>
  );
}

/** react-markdown 的 pre 渲染：块级代码套上复制按钮（行内代码不经过 pre） */
export function MdPre({ node, ...pre }: ComponentProps<"pre"> & ExtraProps) {
  const code = node?.children[0];
  const text = code?.type === "element" && code.tagName === "code" ? code.children[0] : undefined;
  // Markdown 渲染器为非空代码块额外追加了一个换行。
  return <CodeBlock {...pre} copyText={text?.type === "text" ? text.value.replace(/\n$/, "") : undefined} />;
}
