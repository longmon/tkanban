// 工作台信息流与「@我的」（GET /api/me/notifications，api.md §7.18）：照 summary.ts 的 TTL 模式，30 秒内复用，挂载期间每 30 秒刷新，
// 窗口重新获得焦点时立即刷新；标为已读、打开页面后 invalidateNotifications() 立即重取。
// 内容含页面标题、提交者和私人留言，缓存一律按「user_id + 查询」分键；换账号（含退出后另一个人登录）时整体清空并作废在途请求，
// 旧代际的响应到达后直接丢弃；401 / 403 清掉已有数据，不再显示上一份内容。
// 会话入口（SessionProvider.setMe：登录、退出、重新拉 /auth/me）每次都调 resetNotifications，同账号重登也换代际。
// 多标签页共用 Cookie：别的标签页换了账号，本页的请求会以新账号身份返回——服务端在响应里带 user_id，
// 与本页认定的身份不符就丢弃并清空，再让会话重新拉 /auth/me（本页随之切到真实身份）。
import { useEffect, useSyncExternalStore } from "react";
import { ApiError, get, post, qs } from "../api";
import type { NotificationList } from "../types";

const TTL = 30_000;
/** seq：这份首页数据的序号（每收下一次新数据就换一个），附页绑定它，渲染时比对 */
type Entry = { at: number; data?: NotificationList; seq?: number; error?: unknown; req?: Promise<void> };
let seqN = 0;
/** 响应结构不对（旧版服务端缺 user_id、JSON 损坏）时退避到这个时间点之前不再请求，避免反复重拉 */
let backoffUntil = 0;
const BACKOFF = 120_000;
const cache = new Map<string, Entry>();
const listeners = new Set<() => void>();
let ver = 0;
/** 当前缓存属于哪个用户；变了就清空 */
let owner: string | undefined;
/** 代际：清空时 +1，旧代际的响应丢弃（附页加载也用它判断） */
let gen = 0;
const emit = () => (ver++, listeners.forEach((l) => l()));

export function invalidateNotifications() {
  for (const e of cache.values()) e.at = 0;
  emit();
}

/** 换账号 / 退出：丢掉全部缓存并作废在途请求 */
function reset(user: string | undefined) {
  owner = user;
  gen++;
  cache.clear();
}

/** 发现响应身份不符后暂停请求，直到会话入口重新确认身份 */
let blocked = false;

/** 别的标签页换了登录身份：立刻清空两栏与附页、作废在途请求，暂停请求直到本页重新确认身份（resetNotifications） */
export function suspendNotifications() {
  blocked = true;
  reset(undefined);
  emit();
}

/** 会话入口调用：登录、退出、重新拉 /auth/me 时一律换代际 */
export function resetNotifications(user: string | undefined) {
  blocked = false;
  reset(user);
  emit();
}

let refreshSession: (() => void) | undefined;
/** SessionProvider 注册：发现响应身份与本页不符时重新拉 /auth/me */
export const setSessionRefresher = (f: () => void) => void (refreshSession = f);

/** 结构校验：缺 user_id / items 或 JSON 损坏（api() 对坏 JSON 返回 null）按兼容错误收口并退避，不触发重拉会话 */
function incompatible(d: unknown): boolean {
  const ok = !!d && typeof d === "object" && typeof (d as NotificationList).user_id === "string" && Array.isArray((d as NotificationList).items);
  if (!ok) backoffUntil = Date.now() + BACKOFF;
  return !ok;
}
const incompatErr = () => new ApiError(0, "incompatible", "提醒暂时不可用，稍后会自动重试");

/** 响应属于本页认定的登录身份才收下；不符则清空并刷新会话，返回 false */
function ownResponse(d: NotificationList): boolean {
  if (d.user_id === owner) return true;
  blocked = true;
  reset(undefined);
  emit();
  refreshSession?.();
  return false;
}

export const notifGen = () => gen;

function load(key: string, force = false) {
  if (blocked || Date.now() < backoffUntil) return;
  const c = cache.get(key);
  if (c?.req || (!force && c && Date.now() - c.at < TTL)) return;
  const g = gen;
  // 沿用上次的错误：重试在途期间仍算 stale（附页不重新露出），直到这次成功换上新数据才清除
  const entry: Entry = { at: Date.now(), data: c?.data, seq: c?.seq, error: c?.error };
  entry.req = get<NotificationList>(`/me/notifications${key}`)
    .then(
      (d) => {
        if (g !== gen) return;
        if (incompatible(d)) return void ((entry.data = undefined), (entry.error = incompatErr()));
        if (ownResponse(d)) (entry.data = d), (entry.seq = ++seqN), (entry.error = undefined);
      },
      (e) => {
        if (g !== gen) return;
        entry.error = e;
        // 无权或会话失效：不再保留上一份内容
        if (e instanceof ApiError && (e.status === 401 || e.status === 403)) entry.data = undefined;
      },
    )
    .catch((e) => void (g === gen && (entry.error = e)))
    .finally(() => {
      entry.req = undefined;
      entry.at = Date.now();
      if (g === gen) emit();
    });
  cache.set(key, entry);
}

const keyOf = (orgId: string, mentions: boolean, cursor?: string) => qs({ org_id: orgId, mentions: mentions || undefined, limit: 20, cursor, unread: cursor ? false : undefined });

/** 第一页（20 条）；mentions = 只看 @ 我的。userId / orgId 为空时不请求也不返回数据 */
/** data：首页（最近一次成功的）；seq：其序号；stale：最近一次刷新失败（附页应隐藏）；error：没有数据时的错误 */
export function useNotifications(userId: string | undefined, orgId: string | undefined, mentions = false): { data?: NotificationList; seq?: number; stale: boolean; error?: unknown } {
  if (userId !== owner) reset(userId);
  const key = orgId ? keyOf(orgId, mentions) : "";
  const v = useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => ver);
  useEffect(() => {
    if (!userId || !orgId) return;
    load(key);
    const t = setInterval(() => load(key), TTL);
    const now = () => document.visibilityState === "visible" && load(key, true);
    window.addEventListener("focus", now);
    document.addEventListener("visibilitychange", now);
    return () => (clearInterval(t), window.removeEventListener("focus", now), document.removeEventListener("visibilitychange", now));
  }, [key, userId, orgId, v]);
  const e = userId && orgId ? cache.get(key) : undefined;
  return { data: e?.data, seq: e?.seq, stale: !!e?.error, error: e?.data ? undefined : e?.error };
}

/** 下一页（「加载更多」），不进缓存、不算未读数；身份不符或代际已过期时抛错，调用方丢弃 */
export async function moreNotifications(orgId: string, cursor: string, mentions = false) {
  // 与首页共用退避：退避期间不发请求，直接按兼容错误处理
  if (Date.now() < backoffUntil) throw incompatErr();
  const g = gen;
  const d = await get<NotificationList>(`/me/notifications${keyOf(orgId, mentions, cursor)}`);
  if (g !== gen) throw new ApiError(409, "stale", "登录身份已变化");
  if (incompatible(d)) throw incompatErr();
  if (!ownResponse(d)) throw new ApiError(409, "stale", "登录身份已变化");
  return d;
}

export async function markRead(id: string) {
  await post(`/me/notifications/${id}/read`);
  invalidateNotifications();
}

export async function markAllRead(orgId: string, mentions = false) {
  await post("/me/notifications/read-all", { org_id: orgId, mentions });
  invalidateNotifications();
}
