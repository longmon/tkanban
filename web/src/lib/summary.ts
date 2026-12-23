// 工作台四模块计数（GET /api/me/summary，api.md §7.10）：首页四列、侧栏徽标、项目主页共用。
// 同一组参数 30 秒内复用上次结果；提交、改状态、建需求 / Bug 等改动后 invalidateSummary() 立即重取
import { useEffect, useSyncExternalStore } from "react";
import { get, qs } from "../api";

export type BoardTypeCounts = {
  report: number;
  diagram: number;
  book: number;
  api: number;
  vote: number;
  form: number;
  task: number;
  closed: number;
};

export type Summary = {
  todo: { total: number; pages: number; tasks: number; stories: number; bugs: number };
  board: { pages: number; pages_week: number; collecting: number; mine: number; by_type?: BoardTypeCounts };
  stories: { open: number; to_claim: number; to_accept: number; todo: number };
  bugs: { open: number; critical: number; assigned: number; assigned_critical: number; feedback: number };
  by_project: Record<string, { todo: number; pages: number; stories_open: number; stories_todo: number; bugs_open: number; bugs_critical: number }>;
};

const TTL = 30_000;
const cache = new Map<string, { at: number; data?: Summary; req?: Promise<void> }>();
const listeners = new Set<() => void>();
let ver = 0;
const emit = () => (ver++, listeners.forEach((l) => l()));

export function invalidateSummary() {
  cache.clear();
  emit();
}

function load(key: string) {
  const c = cache.get(key);
  if (c?.req || (c && Date.now() - c.at < TTL)) return;
  const entry: { at: number; data?: Summary; req?: Promise<void> } = { at: Date.now(), data: c?.data };
  entry.req = get<Summary>(`/me/summary${key}`)
    .then((d) => void (entry.data = d), () => {}) // 失败时不显示数字，不报错
    .finally(() => ((entry.req = undefined), (entry.at = Date.now()), emit()));
  cache.set(key, entry);
}

/** orgId 为空时不请求（未登录或还没有组织）；数据到达前为 undefined */
export function useSummary(orgId: string | undefined, projectId?: string): Summary | undefined {
  const key = qs({ org_id: orgId, project_id: projectId });
  const v = useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => ver);
  useEffect(() => {
    if (!orgId) return;
    load(key);
    // 停留在同一页时也按 TTL 刷新
    const t = setInterval(() => load(key), TTL);
    return () => clearInterval(t);
  }, [key, orgId, v]);
  return orgId ? cache.get(key)?.data : undefined;
}
