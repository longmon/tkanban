// 通用收藏星标按钮：支持纯图标（卡片/表格行）与胶囊带文字（详情操作栏），未登录自动隐藏，遵守 REDUCED 动效规范
import { useRef, type MouseEvent } from "react";
import { Star } from "lucide-react";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { toggleFavorite, useIsFavorited } from "../lib/favorites-store";
import { REDUCED, useSession } from "../ui";

export type FavoriteButtonSize = "xs" | "sm" | "md";

export interface FavoriteButtonProps {
  pageId: string;
  size?: FavoriteButtonSize;
  showLabel?: boolean;
  className?: string;
  onToggled?: (favorited: boolean) => void;
}

const ICON_BTN_SIZE: Record<FavoriteButtonSize, string> = {
  xs: "size-6",
  sm: "size-7",
  md: "size-8",
};

const LABEL_BTN_SIZE: Record<FavoriteButtonSize, string> = {
  xs: "h-7 gap-1 px-2.5 text-xs",
  sm: "h-8 gap-1.5 px-3 text-sm",
  md: "h-9 gap-2 px-4 text-sm",
};

const STAR_SIZE: Record<FavoriteButtonSize, string> = {
  xs: "size-3.5",
  sm: "size-4",
  md: "size-4",
};

export function FavoriteButton({
  pageId,
  size = "sm",
  showLabel = false,
  className,
  onToggled,
}: FavoriteButtonProps) {
  const { me } = useSession();
  const favorited = useIsFavorited(pageId);
  const busyRef = useRef(false);

  if (!me) return null;

  const label = favorited ? "取消收藏" : "收藏";

  const handleClick = async (e: MouseEvent<HTMLButtonElement>) => {
    e.preventDefault();
    e.stopPropagation();
    if (busyRef.current) return;
    busyRef.current = true;
    const next = !favorited;
    try {
      const ok = await toggleFavorite(pageId);
      if (ok) onToggled?.(next);
    } finally {
      busyRef.current = false;
    }
  };

  const star = (
    <Star
      aria-hidden="true"
      className={cn(
        STAR_SIZE[size],
        "shrink-0",
        !REDUCED && "transition-[color,fill,transform] duration-150",
        REDUCED && "transition-colors",
        favorited
          ? "fill-amber-400 text-amber-500 dark:fill-amber-400 dark:text-amber-400"
          : "text-muted-foreground/75 group-hover/fav:text-amber-500 dark:text-muted-foreground/80 dark:group-hover/fav:text-amber-400",
      )}
    />
  );

  const button = showLabel ? (
    <button
      type="button"
      aria-label={label}
      aria-pressed={favorited}
      data-favorited={favorited ? "true" : "false"}
      onClick={handleClick}
      className={cn(
        "group/fav hit-44 relative z-10 inline-flex shrink-0 cursor-pointer items-center justify-center rounded-full font-semibold whitespace-nowrap outline-none select-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
        !REDUCED && "transition-[color,background-color,border-color,box-shadow,transform] duration-150 active:scale-[.97]",
        REDUCED && "transition-colors",
        LABEL_BTN_SIZE[size],
        favorited
          ? "border border-amber-400/50 bg-amber-50/80 text-amber-800 shadow-[shadow:var(--shadow-clay-sm)] hover:bg-amber-100/75 dark:border-amber-400/35 dark:bg-amber-950/40 dark:text-amber-300 dark:hover:bg-amber-950/60"
          : "border border-white/75 bg-card text-foreground shadow-[shadow:var(--shadow-clay-sm)] hover:bg-accent/55 hover:text-accent-foreground hover:shadow-[shadow:var(--shadow-clay-pill)] dark:border-white/[0.08] dark:bg-card dark:hover:bg-accent/70",
        className,
      )}
    >
      {star}
      <span>{favorited ? "已收藏" : "收藏"}</span>
    </button>
  ) : (
    <button
      type="button"
      aria-label={label}
      aria-pressed={favorited}
      data-favorited={favorited ? "true" : "false"}
      onClick={handleClick}
      className={cn(
        "group/fav hit-44 relative z-10 grid shrink-0 cursor-pointer place-items-center rounded-full outline-none select-none focus-visible:ring-[3px] focus-visible:ring-ring/80",
        !REDUCED && "transition-[color,background-color,opacity,transform] duration-150 active:scale-90",
        REDUCED && "transition-[color,background-color,opacity]",
        ICON_BTN_SIZE[size],
        favorited
          ? "bg-amber-400/12 hover:bg-amber-400/20 dark:bg-amber-400/15 dark:hover:bg-amber-400/25"
          : "hover:bg-amber-400/10 dark:hover:bg-amber-400/15",
        className,
      )}
    >
      {star}
    </button>
  );

  return (
    <Tooltip>
      <TooltipTrigger asChild>{button}</TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}
