// fetch 封装：JSON、CSRF（design §6.2）、统一错误（api.md §2）
export class ApiError extends Error {
  constructor(
    public status: number,
    public code: string,
    message: string,
    public details: { fields?: Record<string, string> } | null = null,
  ) {
    super(message);
  }
}

let csrf: string | null = null;
export const setCsrf = (t: string | null) => (csrf = t);

type Opts = { headers?: Record<string, string>; signal?: AbortSignal };

export async function api<T = unknown>(method: string, path: string, body?: unknown, opts: Opts = {}): Promise<T> {
  const headers: Record<string, string> = { ...opts.headers };
  // Blob（需求附件）原样作为请求体，不是 multipart
  const raw = body instanceof Blob;
  if (body !== undefined) headers["Content-Type"] = raw ? "application/octet-stream" : "application/json";
  if (csrf && method !== "GET" && method !== "HEAD") headers["X-CSRF-Token"] = csrf;
  let res: globalThis.Response;
  try {
    res = await fetch("/api" + path, {
      method,
      headers,
      body: body === undefined ? undefined : raw ? (body as Blob) : JSON.stringify(body),
      credentials: "same-origin",
      signal: opts.signal,
    });
  } catch (e) {
    if ((e as Error).name === "AbortError") throw e;
    throw new ApiError(0, "network", "网络错误，请检查连接后重试");
  }
  if (res.status === 204) return undefined as T;
  const json = await res.json().catch(() => null);
  if (!res.ok) {
    const err = json?.error;
    if (res.status === 429) {
      const after = res.headers.get("Retry-After");
      throw new ApiError(429, "rate_limited", `操作太频繁${after ? `，请 ${after} 秒后重试` : ""}`);
    }
    throw new ApiError(res.status, err?.code ?? "internal", err?.message ?? `请求失败（${res.status}）`, err?.details ?? null);
  }
  return json as T;
}

export const get = <T>(path: string, opts?: Opts) => api<T>("GET", path, undefined, opts);
export const post = <T>(path: string, body: unknown = {}, opts?: Opts) => api<T>("POST", path, body, opts);
export const patch = <T>(path: string, body: unknown) => api<T>("PATCH", path, body);
export const put = <T>(path: string, body: unknown) => api<T>("PUT", path, body);
export const del = <T = void>(path: string, body?: unknown) => api<T>("DELETE", path, body);

export const qs = (o: Record<string, string | number | boolean | null | undefined>) => {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(o)) if (v !== undefined && v !== null && v !== "") p.set(k, String(v));
  const s = p.toString();
  return s ? "?" + s : "";
};

export function errMsg(e: unknown): string {
  if (e instanceof ApiError) {
    const f = e.details?.fields;
    return f ? `${e.message}：${Object.entries(f).map(([k, v]) => `${k} ${v}`).join("；")}` : e.message;
  }
  return String((e as Error)?.message ?? e);
}

// 临时链接 grant（design §6.6）：密码 grant 与邮箱申请的专属 grant 都只存 sessionStorage（专属链接授权期内可反复兑换，关掉浏览器后重新点邮件链接即可）；
// get 仍兼容读旧版本写进 localStorage 的 grant，清除时两处都删
const grantKey = (token: string) => "relay_grant_" + token;
export const shareGrant = {
  get: (token: string) => {
    try { return sessionStorage.getItem(grantKey(token)) ?? localStorage.getItem(grantKey(token)); } catch { return null; }
  },
  set: (token: string, g: string | null) => {
    try {
      if (g) sessionStorage.setItem(grantKey(token), g);
      else (sessionStorage.removeItem(grantKey(token)), localStorage.removeItem(grantKey(token)));
    } catch { /* 隐私模式 */ }
  },
};

// 匿名昵称（api.md §9：localStorage relay_nickname）
export const nicknameStore = {
  get: () => { try { return localStorage.getItem("relay_nickname") ?? ""; } catch { return ""; } },
  set: (v: string) => { try { localStorage.setItem("relay_nickname", v); } catch { /* ignore */ } },
};

// 匿名访客（含临时链接访问）的提交记录：按 页面+版本 记住，再次打开同一版本时锁定（服务端不限匿名提交，见 api.md §8.1）
export type StoredResponse = { seq: number; page_version: number; data: Record<string, unknown>; created_at: string };
const respKey = (pageId: string, version: number) => `relay_resp_${pageId}_v${version}`;
export const responseStore = {
  get: (pageId: string, version: number): StoredResponse | null => {
    try { return JSON.parse(localStorage.getItem(respKey(pageId, version)) ?? "null"); } catch { return null; }
  },
  set: (pageId: string, version: number, r: StoredResponse) => {
    try { localStorage.setItem(respKey(pageId, version), JSON.stringify(r)); } catch { /* 隐私模式：不记住 */ }
  },
};

// 投票页草稿：只存本浏览器，按 页面+版本 记住 Renderer 表单状态（initialState 形状），提交成功后清除
const draftKey = (pageId: string, version: number) => `relay_draft_${pageId}_v${version}`;
export const draftStore = {
  get: (pageId: string, version: number): Record<string, unknown> | null => {
    try { return JSON.parse(localStorage.getItem(draftKey(pageId, version)) ?? "null"); } catch { return null; }
  },
  set: (pageId: string, version: number, state: Record<string, unknown>): boolean => {
    try { localStorage.setItem(draftKey(pageId, version), JSON.stringify(state)); return true; } catch { return false; }
  },
  clear: (pageId: string, version: number) => {
    try { localStorage.removeItem(draftKey(pageId, version)); } catch { /* ignore */ }
  },
};
