import type { ReactNode } from "react";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export interface BatchBarProps {
  count: number;
  totalLoaded?: number;
  allSelected?: boolean;
  onSelectAll?: () => void;
  onClear: () => void;
  onExit?: () => void;
  children: ReactNode;
  className?: string;
}

/** 响应式底部浮动批量操作栏（390px 窄屏避让底部 TabBar，宽屏居中悬浮） */
export function BatchBar({
  count,
  totalLoaded,
  allSelected = false,
  onSelectAll,
  onClear,
  onExit,
  children,
  className,
}: BatchBarProps) {
  if (count <= 0) return null;

  return (
    <div
      role="region"
      aria-label="批量操作栏"
      className={cn(
        "fixed inset-x-3 bottom-[calc(68px+env(safe-area-inset-bottom))] z-[45] rounded-[16px] border bg-card/95 p-3 shadow-lg backdrop-blur-sm lg:inset-x-auto lg:bottom-6 lg:left-1/2 lg:min-w-[460px] lg:max-w-[90vw] lg:-translate-x-1/2",
        className,
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="px-1 text-[13px] font-medium whitespace-nowrap">
            已选 <b className="text-primary tabular-nums">{count}</b> 项
            {totalLoaded !== undefined && (
              <span className="ml-1 text-xs font-normal text-muted-foreground tabular-nums">
                / {totalLoaded}
              </span>
            )}
          </span>
          {onSelectAll && !allSelected && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="hit-44 h-8 px-2.5 text-xs"
              onClick={onSelectAll}
            >
              全选当前
            </Button>
          )}
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="hit-44 h-8 px-2.5 text-xs"
            onClick={onClear}
          >
            清空
          </Button>
          {onExit && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="hit-44 h-8 px-2 text-xs text-muted-foreground"
              aria-label="退出批量管理"
              onClick={onExit}
            >
              <X className="size-3.5" />
              退出
            </Button>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-1.5">{children}</div>
      </div>
    </div>
  );
}
