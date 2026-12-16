// 个人收藏夹状态层：全局收藏 ID Set 缓存、乐观更新与失败回滚、跨标签页切号串态防护
import { useSyncExternalStore } from "react";
import { api, errMsg, get } from "../api";
import { toast } from "../ui";
import type { FavoriteIds } from "../types";

type FavoritesSnapshot = {
  ids: Set<string>;
  loaded: boolean;
  userId: string | null;
  ver: number;
};

let state: FavoritesSnapshot = {
  ids: new Set(),
  loaded: false,
  userId: null,
  ver: 0,
};

const listeners = new Set<() => void>();
let gen = 0;
let loadPromise: Promise<void> | null = null;
let loadKey: { userId: string; gen: number } | null = null;
const pendingOps = new Map<string, { want: boolean; opId: number }>();
let opSeq = 0;

function setState(next: Partial<FavoritesSnapshot>, bumpVer = false) {
  state = {
    ids: next.ids ?? state.ids,
    loaded: next.loaded ?? state.loaded,
    userId: next.userId !== undefined ? next.userId : state.userId,
    ver: bumpVer ? state.ver + 1 : (next.ver ?? state.ver),
  };
  listeners.forEach((l) => l());
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};
const getSnapshot = () => state;

/** 登录态下确保拉取一次当前用户的收藏 ID 集合；用户切换时先重置旧缓存 */
export function ensureFavoritesLoaded(userId: string | null | undefined): Promise<void> {
  if (!userId) {
    if (state.userId !== null || state.loaded || state.ids.size > 0) resetFavorites();
    return Promise.resolve();
  }
  if (state.userId !== userId) {
    gen++;
    loadPromise = null;
    loadKey = null;
    pendingOps.clear();
    setState({ ids: new Set(), loaded: false, userId }, true);
  } else if (state.loaded) {
    return Promise.resolve();
  }
  if (loadPromise && loadKey?.userId === userId && loadKey.gen === gen) {
    return loadPromise;
  }
  const g = gen;
  loadKey = { userId, gen: g };
  const req = get<FavoriteIds>("/me/favorites/ids")
    .then((r) => {
      if (g !== gen || state.userId !== userId) return;
      // 核对响应 user_id 与当前登录用户一致后再写入缓存，防跨标签页切号串态
      if (!r || typeof r !== "object" || r.user_id !== userId || !Array.isArray(r.items)) return;
      const nextIds = new Set(r.items);
      for (const [pid, op] of pendingOps) {
        if (op.want) nextIds.add(pid);
        else nextIds.delete(pid);
      }
      setState({ ids: nextIds, loaded: true, userId });
    })
    .catch(() => {
      // 拉取失败不打断页面渲染，允许下次调用时重新尝试
    })
    .finally(() => {
      if (loadKey?.gen === g && loadKey.userId === userId) {
        loadPromise = null;
        loadKey = null;
      }
    });
  loadPromise = req;
  return req;
}

/** 退出登录或切号时清空收藏缓存并作废在途请求 */
export function resetFavorites(): void {
  gen++;
  loadPromise = null;
  loadKey = null;
  pendingOps.clear();
  setState({ ids: new Set(), loaded: false, userId: null }, true);
}

/** 订阅当前用户的收藏 ID Set */
export function useFavoriteIds(): Set<string> {
  return useSyncExternalStore(subscribe, getSnapshot).ids;
}

/** 查询单个页面是否已被收藏 */
export function useIsFavorited(pageId: string | undefined): boolean {
  const snap = useSyncExternalStore(subscribe, getSnapshot);
  return !!pageId && snap.ids.has(pageId);
}

/** 当前收藏总数 */
export function useFavoritesCount(): number {
  return useSyncExternalStore(subscribe, getSnapshot).ids.size;
}

/** 收藏变更版本号（PUT / DELETE 成功后递增，用于同步 /favorites 列表） */
export function useFavoritesVersion(): number {
  return useSyncExternalStore(subscribe, getSnapshot).ver;
}

/** 显式设置收藏状态：立即乐观更新 Set，失败自动回滚并提示，成功后递增版本号 */
export async function setFavorite(pageId: string, want: boolean): Promise<boolean> {
  if (!pageId || !state.userId) return false;
  const g = gen;
  const opId = ++opSeq;
  const prevHad = state.ids.has(pageId);

  pendingOps.set(pageId, { want, opId });
  const nextIds = new Set(state.ids);
  if (want) nextIds.add(pageId);
  else nextIds.delete(pageId);
  setState({ ids: nextIds });

  try {
    if (want) {
      await api<{ favorited: true; page_id: string; favorited_at: string }>(
        "PUT",
        `/me/favorites/${encodeURIComponent(pageId)}`,
      );
    } else {
      await api<{ favorited: false; page_id: string }>(
        "DELETE",
        `/me/favorites/${encodeURIComponent(pageId)}`,
      );
    }
    if (g !== gen) return false;
    if (pendingOps.get(pageId)?.opId === opId) {
      pendingOps.delete(pageId);
      setState({}, true);
    }
    return true;
  } catch (e) {
    if (g !== gen) return false;
    if (pendingOps.get(pageId)?.opId === opId) {
      pendingOps.delete(pageId);
      const rollback = new Set(state.ids);
      if (prevHad) rollback.add(pageId);
      else rollback.delete(pageId);
      setState({ ids: rollback });
    }
    toast.err(errMsg(e));
    return false;
  }
}

/** 切换收藏状态 */
export function toggleFavorite(pageId: string): Promise<boolean> {
  const want = !state.ids.has(pageId);
  return setFavorite(pageId, want);
}
