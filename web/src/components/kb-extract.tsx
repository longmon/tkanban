// 「提炼为知识」（api.md §7.13 POST /kb/extract）：页面详情、需求详情、Bug 详情右栏共用。只对超管和来源所属组织的 owner / admin 显示。
// 提炼中时每 5 秒查一次条目状态，最多 1 分钟；之后靠手动刷新。
import { useEffect, useState } from "react";
import { BookOpenText } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ApiError, errMsg, get, post } from "../api";
import { kbDetailHref } from "../nav";
import { Link } from "../router";
import { toast, useSession } from "../ui";
import { Box } from "./side-box";
import type { KbBrief, KbEntry } from "../types";

const POLL_MS = 5000;
const POLL_MAX = 12;

export function KbExtract({
  type,
  id,
  orgId,
  orgSlug,
  projectSlug,
  entry,
}: {
  type: "story" | "bug" | "page";
  id: string;
  orgId: string | undefined;
  orgSlug?: string | null;
  projectSlug?: string | null;
  entry: KbBrief | null | undefined;
}) {
  const { me } = useSession();
  const org = me?.orgs.find((o) => o.id === orgId);
  const role = org?.my_role;
  const resolvedOrgSlug = orgSlug ?? org?.slug;
  const allowed = !!me?.user.is_superadmin || role === "owner" || role === "admin";
  const [cur, setCur] = useState<KbBrief | null>(entry ?? null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => setCur(entry ?? null), [entry?.id, entry?.status]);
  useEffect(() => {
    if (!allowed || cur?.status !== "pending") return;
    let n = 0;
    const t = setInterval(() => {
      if (++n > POLL_MAX) return clearInterval(t);
      get<KbEntry>(`/kb/${cur.id}`).then(
        (e) => e.status !== "pending" && (setCur({ id: e.id, status: e.status }), setErr(e.error)),
        () => clearInterval(t),
      );
    }, POLL_MS);
    return () => clearInterval(t);
  }, [allowed, cur?.id, cur?.status]);
  if (!allowed) return null;

  const has = cur?.status === "ready" || cur?.status === "manual";
  const run = async () => {
    if (has && !confirm(cur!.status === "manual" ? "这条知识被人工修改过，重新提炼会覆盖人工内容。确定？" : "已经有知识条目了，重新提炼会用新结果替换。确定？")) return;
    setBusy(true);
    setErr(null);
    try {
      const r = await post<{ entry: KbBrief }>("/kb/extract", { source_type: type, source_id: id, force: has || undefined });
      setCur(r.entry);
      toast.ok("已提交，后台提炼中");
    } catch (e) {
      const ex = e instanceof ApiError && e.code === "kb_exists" ? (e.details as { entry?: KbBrief } | null)?.entry : null;
      if (ex) setCur(ex);
      else setErr(errMsg(e));
    } finally {
      setBusy(false);
    }
  };
  const view = cur && <Link to={kbDetailHref(resolvedOrgSlug, projectSlug, cur.id)} className="link text-[13px]">{has ? "查看知识" : "查看详情"}</Link>;
  const text = !cur ? "还没收进知识库。点按钮让大模型把它提炼成大白话。"
    : cur.status === "pending" ? "已提交，提炼中…完成后这里会显示「查看知识」，也可以稍后刷新。"
    : cur.status === "failed" ? "提炼失败，可以再试一次。"
    : cur.status === "manual" ? "已有知识（人工修改过）。"
    : "已有知识。";
  return (
    <Box title={<><BookOpenText className="size-4" />知识库</>} label="知识库">
      <p className="text-[13px] text-muted-foreground" data-kb-extract={cur?.status ?? "none"}>{text}</p>
      {err && <p className="mt-1.5 text-[13px] [overflow-wrap:anywhere] text-coral-ink">{err}</p>}
      <div className="mt-3 flex flex-wrap items-center gap-3">
        <Button size="sm" variant="outline" loading={busy} disabled={busy || cur?.status === "pending"} onClick={run}>
          {cur?.status === "pending" ? "提炼中" : has ? "重新提炼" : "提炼为知识"}
        </Button>
        {view}
      </div>
    </Box>
  );
}
