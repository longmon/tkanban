import { Button } from "@/components/ui/button";
import { Sheet } from "@/components/ui/sheet";
import { Md } from "@/components/markdown";
import { pageHref } from "@/nav";
import { fmtTime } from "@/ui";
import { PagePreview } from "../view";

export type PeekTarget = { kind: "page"; id: string; title: string; href?: string; orgSlug?: string; projectSlug?: string } | { kind: "doc"; title: string; body: string; by: string; at: string };

export function PeekDrawer({ target, onClose }: { target: PeekTarget | null; onClose: () => void }) {
  const href = target?.kind === "page" ? (target.href ?? pageHref(target.orgSlug, target.projectSlug, target.id)) : undefined;
  return <Sheet open={target !== null} onClose={onClose} side="right" title={target?.title}
    actions={target?.kind === "page" && <Button variant="outline" size="sm" asChild><a href={href} target="_blank" rel="noopener">新窗口打开</a></Button>}>
    {target?.kind === "page" ? <PagePreview key={target.id} pageId={target.id} /> : target && <div className="grid gap-4"><p className="text-xs text-faint">{target.by} · {fmtTime(target.at)}</p><Md text={target.body} /></div>}
  </Sheet>;
}
