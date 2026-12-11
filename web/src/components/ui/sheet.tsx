import type { ReactNode } from "react";
import { Dialog as DialogPrimitive } from "@animate-ui/react/primitives/radix-ui";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { REDUCED } from "@/ui";

export function Sheet({ open, onClose, side, title, actions, children }: {
  open: boolean; onClose: () => void; side: "right" | "bottom"; title: ReactNode; actions?: ReactNode; children: ReactNode;
}) {
  const transition = REDUCED ? { duration: 0 } : undefined;
  return <DialogPrimitive.Root open={open} onOpenChange={(v) => { if (!v) onClose(); }}>
    <DialogPrimitive.Portal>
      <DialogPrimitive.Overlay className="fixed inset-0 z-50 bg-black/50" transition={transition} exitTransition={transition} />
      <DialogPrimitive.Content data-peek="" data-side={side} aria-describedby={undefined} transition={transition} exitTransition={transition}
        className={cn("fixed z-50 flex flex-col overflow-hidden border bg-background shadow-pop outline-none", side === "right" ? "inset-y-0 right-0 h-dvh w-[min(880px,92vw)]" : "inset-x-0 bottom-0 max-h-[75dvh] rounded-t-2xl")}>
        <header className="flex shrink-0 items-center gap-3 border-b bg-background px-5 py-4">
          <DialogPrimitive.Title className="min-w-0 flex-1 truncate text-lg font-semibold">{title}</DialogPrimitive.Title>
          {actions}
          <DialogPrimitive.Close asChild><Button variant="ghost" size="icon" aria-label="关闭"><X /></Button></DialogPrimitive.Close>
        </header>
        <div data-sheet-scroll="" className="min-h-0 overflow-y-auto overscroll-contain p-5">{children}</div>
      </DialogPrimitive.Content>
    </DialogPrimitive.Portal>
  </DialogPrimitive.Root>;
}
