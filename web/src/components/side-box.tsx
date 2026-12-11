// 白底 1px 描边的分区小卡（页面详情右栏、需求详情、Bug 详情、任务树侧栏共用）
import type { ReactNode } from "react";

/** note：标题旁的灰色小字（有 actions 时紧跟标题，否则靠右）；actions：标题行右侧按钮 */
export function Box({ title, note, actions, children, label }: { title: ReactNode; note?: ReactNode; actions?: ReactNode; children: ReactNode; label?: string }) {
  return (
    <section aria-label={label} className="rounded-[16px] border bg-card px-[18px] py-4">
      <h3 className="mb-3 flex items-center gap-2 text-[14px] font-semibold">{title}
        {note && <small className={actions ? "text-[12px] font-normal text-faint" : "ml-auto text-[12px] font-normal text-faint"}>{note}</small>}
        {actions && <span className="ml-auto flex gap-1.5">{actions}</span>}
      </h3>
      {children}
    </section>
  );
}
