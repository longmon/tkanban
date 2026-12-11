import { useEffect, useRef, useState, type ReactNode } from "react";
import { cn } from "@/lib/utils";
import { Button } from "./ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "./ui/dropdown-menu";

type Toc = { id: string; text: string; level: number }[];

/** 扫描正文 h2/h3；宽屏显示左侧目录，窄屏收成下拉菜单。 */
export function MdToc({ children, wideAt }: { children: ReactNode; wideAt: "xl" | "1400" }) {
  const ref = useRef<HTMLDivElement>(null);
  const [toc, setToc] = useState<Toc>([]);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const scan = () => {
      const items: Toc = [];
      el.querySelectorAll<HTMLElement>(".md h2, .md h3").forEach((h, i) => {
        h.id ||= `kb-${i + 1}`;
        items.push({ id: h.id, text: h.textContent ?? "", level: h.tagName === "H2" ? 2 : 3 });
      });
      setToc((old) => (JSON.stringify(old) === JSON.stringify(items) ? old : items));
    };
    scan();
    // 内容懒加载、流式渲染：DOM 变化时重新扫描
    const mo = new MutationObserver(scan);
    mo.observe(el, { childList: true, subtree: true });
    return () => mo.disconnect();
  }, []);
  const go = (id: string) => {
    const smooth = !window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    document.getElementById(id)?.scrollIntoView({ behavior: smooth ? "smooth" : "auto", block: "start" });
  };
  return (
    <div className={cn("grid gap-6", toc.length > 0 && (wideAt === "xl" ? "xl:grid-cols-[240px_minmax(0,1fr)]" : "min-[1400px]:grid-cols-[180px_minmax(0,1fr)]"))}>
      {toc.length > 0 && (
        <nav aria-label="目录" className={wideAt === "xl" ? "hidden xl:block" : "hidden min-[1400px]:block"}>
          <div className={cn("sticky flex max-h-[calc(100dvh-92px)] flex-col gap-1 overflow-y-auto border-l pl-4 text-[13px]", wideAt === "xl" ? "top-6" : "top-[76px]")}>
            <div className="mb-1 font-semibold">目录</div>
            {toc.map((t) => (
              <a key={t.id} href={`#${t.id}`} className={cn("py-0.5 text-muted-foreground transition-colors hover:text-foreground", t.level === 3 && "pl-3")}
                onClick={(e) => (e.preventDefault(), go(t.id))}>{t.text}</a>
            ))}
          </div>
        </nav>
      )}
      {toc.length > 0 && <div className={wideAt === "xl" ? "xl:hidden" : "min-[1400px]:hidden"}>
        <DropdownMenu><DropdownMenuTrigger asChild><Button size="sm" variant="outline">目录 ▾</Button></DropdownMenuTrigger><DropdownMenuContent>
          {toc.map((t) => <DropdownMenuItem key={t.id} onSelect={() => go(t.id)} className={t.level === 3 ? "pl-5" : ""}>{t.text}</DropdownMenuItem>)}
        </DropdownMenuContent></DropdownMenu>
      </div>}
      <div ref={ref} className="min-w-0">{children}</div>
    </div>
  );
}
