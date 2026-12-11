// 图片灯箱：当前页放大预览附件图片（基于 ui/dialog 的 Radix Dialog，不引新依赖）。
// ←/→ 或左右滑动切换，Esc / 点遮罩关闭；关闭后焦点回到打开它的缩略图（由调用方在 onClose 里处理，内容区随关闭立即卸载，Radix 来不及还焦点）。
// 动效沿用 Dialog（animate-ui），系统「减少动态效果」时由 main.tsx 的 AnimateUIProvider 归零。
import { useRef, useState } from "react";
import { ChevronLeft, ChevronRight, Download, ExternalLink, ImageOff } from "lucide-react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";

export type LightboxItem = { key: string; src: string; name: string; size: string; download: string };

export function Lightbox({ items, index, onIndex, onClose }: { items: LightboxItem[]; index: number | null; onIndex: (i: number) => void; onClose: () => void }) {
  const it = index === null ? null : items[index];
  const n = items.length;
  const go = (d: number) => index !== null && n > 1 && onIndex((index + d + n) % n);
  // 当前图的加载状态：按 src 记，切换后新图自动回到「加载中」
  const [state, setState] = useState<{ src: string; s: "ok" | "error" } | null>(null);
  const status = it && state?.src === it.src ? state.s : "loading";
  const touchX = useRef<number | null>(null);
  return (
    <Dialog open={!!it} onOpenChange={(o) => !o && onClose()}>
      {it && <DialogContent data-lightbox=""
        // 内容区铺满视口当作深色遮罩（叠在 Dialog 自带的 50% 遮罩上）；点空白处关闭
        className="top-0 left-0 flex h-dvh w-screen max-w-none translate-x-0 translate-y-0 flex-col items-center justify-center gap-3 rounded-none border-0 bg-black/75 p-4 text-white shadow-none outline-none sm:max-w-none"
        // 打开时聚焦对话框本身（方向键即可切换），不让焦点环落在「上一张」按钮上
        onOpenAutoFocus={(e) => { e.preventDefault(); (e.currentTarget as HTMLElement | null)?.focus(); }}
        // 关闭时不让 Radix 把焦点挪到 body，交给调用方还给缩略图
        onCloseAutoFocus={(e) => e.preventDefault()}
        onClick={(e) => { if (e.target === e.currentTarget) onClose(); }}
        onKeyDown={(e) => { if (e.key === "ArrowLeft") (e.preventDefault(), go(-1)); else if (e.key === "ArrowRight") (e.preventDefault(), go(1)); }}
        onTouchStart={(e) => { touchX.current = e.touches[0].clientX; }}
        onTouchEnd={(e) => {
          const dx = touchX.current === null ? 0 : e.changedTouches[0].clientX - touchX.current;
          touchX.current = null;
          if (Math.abs(dx) > 50) go(dx > 0 ? -1 : 1);
        }}>
        <DialogTitle className="sr-only">图片预览：{it.name}</DialogTitle>
        <DialogDescription className="sr-only">第 {index! + 1} / {n} 张，左右方向键切换，Esc 关闭</DialogDescription>
        <div className="relative grid min-h-[200px] min-w-[200px] place-items-center">
          {status === "loading" && <div aria-hidden="true" className="absolute inset-0 m-auto size-[min(60vw,420px)] max-h-[60vh] animate-pulse rounded-[12px] bg-white/10 motion-reduce:animate-none" />}
          {status === "error"
            ? <p role="alert" className="flex flex-col items-center gap-2 rounded-[12px] bg-white/10 px-8 py-10 text-sm"><ImageOff className="size-8 opacity-70" aria-hidden="true" />图片加载失败</p>
            : <img key={it.src} src={it.src} alt={it.name} draggable={false}
                className={status === "ok" ? "max-h-[min(85vh,calc(100dvh-9rem))] max-w-[90vw] rounded-[6px] object-contain" : "max-h-[min(85vh,calc(100dvh-9rem))] max-w-[90vw] opacity-0"}
                onLoad={() => setState({ src: it.src, s: "ok" })} onError={() => setState({ src: it.src, s: "error" })} />}
        </div>
        <div className="flex max-w-[90vw] flex-wrap items-center justify-center gap-x-3 gap-y-2 text-[13px]">
          <span className="max-w-[60vw] truncate font-medium">{it.name}</span>
          <span className="text-white/70 tabular-nums">{it.size}</span>
          {n > 1 && <span className="text-white/70 tabular-nums">第 {index! + 1} / {n} 张</span>}
          <Button size="sm" variant="secondary" asChild><a href={it.download} download={it.name} aria-label={`下载 ${it.name}`}><Download />下载</a></Button>
          <Button size="sm" variant="secondary" asChild><a href={it.src} target="_blank" rel="noopener noreferrer" aria-label={`在新标签打开原图 ${it.name}`}><ExternalLink />新标签打开</a></Button>
        </div>
        {n > 1 && <>
          <Button size="icon" variant="secondary" aria-label="上一张" className="absolute top-1/2 left-3 -translate-y-1/2 rounded-full" onClick={() => go(-1)}><ChevronLeft /></Button>
          <Button size="icon" variant="secondary" aria-label="下一张" className="absolute top-1/2 right-3 -translate-y-1/2 rounded-full" onClick={() => go(1)}><ChevronRight /></Button>
        </>}
      </DialogContent>}
    </Dialog>
  );
}
