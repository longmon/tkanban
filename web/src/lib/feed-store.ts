// 页面列表的数据层：游标分页 + 模块级缓存（工作台、看板、侧栏计数、详情页「相关页面」共用）
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { get, qs } from "../api";
import { invalidateSummary } from "./summary";
import type { Page, Paged } from "../types";

// ---------- 数据：游标分页 + 模块级缓存（返回格子墙时立即渲染上次的列表，后退的标题过渡能找到对应格子；随后后台刷新第一页） ----------
const cache = new Map<string, { items: Page[]; cursor: string | null }>();
const setCache = (k: string, v: { items: Page[]; cursor: string | null }) => void cache.set(k, v);
const listeners = new Set<() => void>();
let ver = 0;
const emit = () => (ver++, listeners.forEach((l) => l()));

/** 看板只放 agent 发布的页面：除需求（page_type=requirement，只在需求管理里出现）以外的全部类型 */
export const BOARD_TYPES = "general,report,knowledge,flowchart,architecture,api_doc,vote,task,task_tree";
export type FeedSort = "created_at" | "updated_at";
export type FeedState = "all" | "active" | "closed";
export type FeedOptions = {
  orgId: string;
  projectId?: string;
  board?: boolean;
  pageType?: string;
  pageTypes?: string[];
  sort?: FeedSort;
  state?: FeedState;
  actionable?: boolean;
  limit?: number;
};

/** 列表地址：board=true 时不含需求；orgId 只看该组织（当前工作区，必传；缓存键因此按组织区分）；支持 sort/state/actionable/pageType(s) 服务端直查 */
export const feedPath = (o: FeedOptions) => {
  const types = o.pageTypes?.length ? o.pageTypes.join(",") : (o.pageType ?? (o.board ? BOARD_TYPES : undefined));
  return `/pages${qs({
    org_id: o.orgId,
    project_id: o.projectId,
    page_type: types,
    sort: o.sort && o.sort !== "created_at" ? o.sort : undefined,
    state: o.state && o.state !== "all" ? o.state : undefined,
    actionable: o.actionable ? true : undefined,
    limit: o.limit ?? 30,
  })}`;
};

// ---------- 文档视图模式（紧凑列表 / 卡片，持久化并跨页面同步） ----------
export type DocViewMode = "list" | "cards";
const DOC_VIEW_MODE_KEY = "tk:doc-view-mode";
const viewListeners = new Set<() => void>();

function readDocViewMode(): DocViewMode {
  try {
    const v = localStorage.getItem(DOC_VIEW_MODE_KEY);
    return v === "cards" ? "cards" : "list";
  } catch {
    return "list";
  }
}

let docViewModeCache: DocViewMode = readDocViewMode();

export function setDocViewMode(mode: DocViewMode) {
  if (docViewModeCache === mode) return;
  docViewModeCache = mode;
  try {
    localStorage.setItem(DOC_VIEW_MODE_KEY, mode);
  } catch { /* 隐私模式下静默忽略 */ }
  viewListeners.forEach((l) => l());
}

const subscribeDocViewMode = (l: () => void) => {
  viewListeners.add(l);
  return () => void viewListeners.delete(l);
};

export function useDocViewMode(): [DocViewMode, (mode: DocViewMode) => void] {
  const mode = useSyncExternalStore(subscribeDocViewMode, () => docViewModeCache);
  return [mode, setDocViewMode];
}

const initial = (path: string | null) => {
  const c = path ? cache.get(path) : undefined;
  return { path, items: c?.items ?? [], cursor: c?.cursor ?? null, loaded: !!c };
};

/** path 为 null 时不请求（还不知道当前组织）。换 path（切组织 / 项目）时立即换成新 path 的缓存或空表，
 *  进行中的旧请求结果只写缓存、不落到界面，也不挡新 path 的请求 */
export function useFeed(path: string | null) {
  const v = useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => ver);
  const [state, setState] = useState(() => ({ ...initial(path), ver: v }));
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<unknown>();
  const busy = useRef<{ path: string; ver: number } | null>(null);
  const cur = useRef({ path, ver: v });
  cur.current = { path, ver: v };
  if (state.path !== path) {
    // 渲染期重置：不让上一个组织 / 项目的列表闪现
    setState({ ...initial(path), ver: v });
    setError(undefined);
  }
  const load = useCallback(async (cursor: string | null, forceVer?: number) => {
    const reqVer = forceVer ?? cur.current.ver;
    if (!path || (busy.current?.path === path && busy.current.ver === reqVer)) return;
    busy.current = { path, ver: reqVer };
    setLoading(true);
    try {
      const r = await get<Paged<Page>>(path + (cursor ? `&cursor=${encodeURIComponent(cursor)}` : ""));
      if (cur.current.ver !== reqVer) return;
      setState((old) => {
        if (old.path !== path) return old;
        let next;
        if (cursor) next = { items: [...old.items, ...r.items.filter((p) => !old.items.some((o) => o.id === p.id))], cursor: r.next_cursor };
        else if (old.ver !== reqVer) {
          // invalidateFeeds() 后完整替换为最新第一页，不保留旧 tail
          next = { items: r.items, cursor: r.next_cursor };
        } else {
          // 刷新第一页：新数据在前，缓存里更早的部分保留（游标仍指向缓存末尾）
          const fresh = new Set(r.items.map((p) => p.id));
          const tail = old.items.slice(r.items.length).filter((p) => !fresh.has(p.id));
          next = { items: [...r.items, ...tail], cursor: tail.length ? old.cursor : r.next_cursor };
        }
        setCache(path, next);
        return { ...next, path, loaded: true, ver: reqVer };
      });
      if (cur.current.path === path && cur.current.ver === reqVer) setError(undefined);
    } catch (e) {
      if (cur.current.path === path && cur.current.ver === reqVer) {
        setError(e);
        setState((old) => (old.path === path ? { ...old, loaded: true, ver: reqVer } : old));
      }
    } finally {
      if (busy.current?.path === path && busy.current.ver === reqVer) busy.current = null;
      if (cur.current.path === path && cur.current.ver === reqVer) setLoading(false);
    }
  }, [path]);
  useEffect(() => void load(null, v), [load, v]);
  return { items: state.items, cursor: state.cursor, loaded: state.loaded, loading, error, more: () => state.cursor && load(state.cursor) };
}


/** 格子墙缓存里找页面（详情页拿可见性等字段，省一次请求） */
export function cachedPage(id: string): Page | undefined {
  for (const v of cache.values()) {
    const p = v.items.find((x) => x.id === id);
    if (p) return p;
  }
}

/** 同项目的其他页面（详情页「相关页面」）：只从格子墙缓存里取，最近更新的前 3 个，不含已关闭的；没缓存时为空 */
export function relatedPages(projectId: string, exclude: string): Page[] {
  const seen = new Map<string, Page>();
  for (const v of cache.values()) for (const p of v.items) if (p.project_id === projectId && p.id !== exclude && !p.closed_at) seen.set(p.id, p);
  return [...seen.values()].sort((a, b) => b.updated_at.localeCompare(a.updated_at)).slice(0, 3);
}

/** 清空全部页面列表缓存并触发所有挂载中的 useFeed 重拉 */
export function invalidateFeeds() {
  cache.clear();
  emit();
}

/** 页面设置保存后（或提交后）丢掉缓存里的旧副本（下次进入格子墙会刷新） */
export function patchCachedPage(id: string) {
  for (const [k, v] of cache) if (v.items.some((x) => x.id === id)) cache.delete(k);
  invalidateSummary();
}
