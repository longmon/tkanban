import * as React from "react";
import { cn } from "@/lib/utils";

function Input({ className, type, ...props }: React.ComponentProps<"input">) {
  return (
    <input type={type} data-slot="input"
      className={cn(
        "h-9 w-full min-w-0 rounded-md border border-input-border bg-card/90 px-3 py-1 text-base shadow-[inset_0_1px_1.5px_rgb(22_26_51/0.035)] transition-[color,background-color,border-color,box-shadow] outline-none selection:bg-primary selection:text-primary-foreground file:inline-flex file:h-7 file:border-0 file:bg-transparent file:text-sm file:font-medium file:text-foreground placeholder:text-muted-foreground disabled:pointer-events-none disabled:cursor-not-allowed disabled:opacity-50 md:text-sm dark:bg-input/25 dark:shadow-[inset_0_1px_2px_rgb(0_0_0/0.2)]",
        "focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/80",
        "aria-invalid:border-destructive aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40",
        className,
      )}
      {...props} />
  );
}

export { Input };
