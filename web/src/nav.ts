// 四大模块（0 项目大厅、1 项目文档、2 需求管理、3 BUG 与反馈）、路径作用域解析与全站 URL 构造函数。
import { useEffect, useSyncExternalStore } from "react";
import { isValidSlug, match, useLocation, useQuery, isUuid } from "./router";
import { setCurrentOrg, useCurrentOrgId, useMyProjects, useSession } from "./ui";
import type { MyProject, Org } from "./types";

export type ModuleKey = 0 | 1 | 2 | 3;
export const MODULES: { k: ModuleKey; name: string; short: string; path: string; tone: string }[] = [
  { k: 0, name: "项目大厅", short: "项目", path: "/", tone: "report" },
  { k: 1, name: "项目文档", short: "文档", path: "/board", tone: "arch" },
  { k: 2, name: "需求管理", short: "需求", path: "/stories", tone: "task" },
  { k: 3, name: "BUG 与反馈", short: "BUG", path: "/bugs", tone: "vote" },
];

export type DocKind = "all" | "report" | "diagram" | "book" | "api" | "vote" | "form" | "task" | "closed";

export interface DocSubcategoryMeta {
  kind: DocKind;
  label: string;
  short: string;
  tone: string;
  desc: string;
}

export const DOC_SUBCATEGORIES: DocSubcategoryMeta[] = [
  { kind: "all", label: "全部项目文档", short: "全部", tone: "arch", desc: "当前项目下由 Agent 与团队发布的全部协作文档" },
  { kind: "report", label: "分析与评测报告", short: "报告", tone: "report", desc: "调研分析、压测数据、技术评审与可视化报告" },
  { kind: "diagram", label: "流程与系统架构", short: "流程与架构", tone: "arch", desc: "系统拓扑图、状态机、业务流程与架构方案" },
  { kind: "book", label: "知识与方案文档", short: "知识文档", tone: "book", desc: "产品设计规格、技术方案手册与运维规范" },
  { kind: "api", label: "接口契约规范", short: "接口文档", tone: "api", desc: "REST、MCP 工具与服务间接口契约定义" },
  { kind: "vote", label: "方案决策投票", short: "投票", tone: "vote", desc: "技术选型表决与团队决策投票，结果实时回传 Agent" },
  { kind: "form", label: "信息收集表单", short: "表单", tone: "form", desc: "结构化核对单、评审反馈收集与填报页" },
  { kind: "task", label: "Agent 任务拆解树", short: "任务树", tone: "task", desc: "多步执行计划、里程碑进度与子任务树" },
  { kind: "closed", label: "已关闭归档", short: "已归档", tone: "book", desc: "已结束收集或归档封存的历史文档" },
];

/** 数据统计页（不是模块：没有编号，侧栏放在四个模块下方） */
export const STATS_PATH = "/stats";
/** 知识库（不是模块：没有编号，侧栏放在数据统计旁边） */
export const KB_PATH = "/kb";
/** 个人收藏夹（不是模块：跨工作区/项目个人收藏入口） */
export const FAVORITES_PATH = "/favorites";

/** 工作区（组织）slug 保留词：共 39 词，与 server/src/util.rs RESERVED_ORG_SLUGS 严格对齐 */
export const RESERVED_ORG_SLUGS: ReadonlySet<string> = new Set([
  "api", "h", "openui", "assets", "pdfjs", "vditor", "install", "index",
  "favicon", "robots", "sitemap", "health", "metrics", "well-known",
  "login", "register", "verify-email", "forgot-password", "reset-password",
  "invite", "s", "settings", "admin", "orgs", "favorites",
  "o", "pages", "projects", "board", "stories", "bugs", "stats", "kb",
  "new", "docs", "me", "groups", "members", "manage",
]);

/** 项目 slug 保留词：共 14 词，与 server/src/util.rs RESERVED_PROJECT_SLUGS 严格对齐 */
export const RESERVED_PROJECT_SLUGS: ReadonlySet<string> = new Set([
  "manage", "groups", "stats", "kb", "settings", "members",
  "board", "stories", "bugs", "pages", "new", "edit", "results", "links",
]);

export function isReservedOrgSlug(slug: string): boolean {
  return RESERVED_ORG_SLUGS.has(slug.trim().toLowerCase());
}

export function isReservedProjectSlug(slug: string): boolean {
  return RESERVED_PROJECT_SLUGS.has(slug.trim().toLowerCase());
}

export function slugHint(slug: string, kind: "org" | "project"): string | null {
  const s = slug.trim();
  if (!s) return null;
  if (!isValidSlug(s)) return "只能包含小写字母、数字和单个连字符（最多 40 字符）";
  if (kind === "org" ? isReservedOrgSlug(s) : isReservedProjectSlug(s)) {
    return "该标识为系统保留路径，请换一个";
  }
  return null;
}

const LAST_PROJECT_PREFIX = "tk:last-project:";

/** 记录工作区下最近访问的项目 slug（隐私模式不可用时静默忽略） */
export function rememberProject(orgId: string | undefined, projectSlug: string | undefined): void {
  if (!orgId || !projectSlug) return;
  try {
    localStorage.setItem(`${LAST_PROJECT_PREFIX}${orgId}`, projectSlug);
  } catch { /* 隐私模式下不可用时静默忽略 */ }
}

/** 读取工作区记忆项目，在候选列表里按 slug 匹配，未命中则回退到该工作区第一个项目 */
export function getRememberedProject(orgId: string | undefined, projects: MyProject[]): MyProject | undefined {
  const scoped = orgId ? projects.filter((p) => p.org.id === orgId) : projects;
  if (!scoped.length) return undefined;
  if (orgId) {
    try {
      const savedSlug = localStorage.getItem(`${LAST_PROJECT_PREFIX}${orgId}`);
      if (savedSlug) {
        const hit = scoped.find((p) => p.slug === savedSlug);
        if (hit) return hit;
      }
    } catch { /* 隐私模式下不可用时回退默认项目 */ }
  }
  return scoped[0];
}

export type RouteSection =
  | "root"
  | "lobby"          // /:org
  | "manage"         // /:org/manage
  | "group"          // /:org/groups/:groupId
  | "project"        // /:org/:project
  | "board"          // /:org/:project/board 或 /board
  | "stories"        // /:org/:project/stories 或 /stories
  | "story_new"      // /:org/:project/stories/new 或 /stories/new
  | "story_edit"     // /:org/:project/stories/:id/edit 或 /stories/:id/edit
  | "bugs"           // /:org/:project/bugs 或 /bugs
  | "bug_new"        // /:org/:project/bugs/new 或 /bugs/new 或 /projects/:pid/bugs/new
  | "bug_edit"       // /:org/:project/bugs/:id/edit 或 /bugs/:id/edit
  | "stats"          // /:org/stats 或 /:org/:project/stats 或 /stats
  | "kb"             // /:org/kb 或 /:org/:project/kb 或 /kb
  | "kb_new"         // /:org/kb/new 或 /:org/:project/kb/new 或 /kb/new
  | "kb_detail"      // /:org/kb/:id 或 /:org/:project/kb/:id 或 /kb/:id
  | "page"           // /:org/:project/:id 或 /pages/:id
  | "page_results"   // /:org/:project/:id/results 或 /pages/:id/results
  | "page_links"     // /:org/:project/:id/links 或 /pages/:id/links
  | "favorites"      // /favorites
  | "orgs"           // /orgs
  | "system";        // /login /settings/* /admin/* /install /s/* 等

export interface ParsedRouteScope {
  orgSlug: string | null;
  projectSlug: string | null;
  legacyProjectId: string | null; // 兼容 /projects/:pid/bugs/new 或 ?project=<uuid>
  section: RouteSection;
  isLegacy: boolean;
  /** 是否直接来自 URL 路径段（而非 ?org=&project= query 参数） */
  fromPath: boolean;
}

const SYSTEM_EXACT = new Set(["/login", "/register", "/verify-email", "/forgot-password", "/reset-password", "/install", "/admin"]);

/** 统一解析当前路由的工作区/项目作用域与页面区块（与 main.tsx 路由表严格同源） */
export function parseRouteScope(pathname: string, search = ""): ParsedRouteScope {
  const path = pathname.split("?")[0].replace(/\/+$/, "") || "/";
  const sp = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
  const qOrg = sp.get("org");
  const qProj = sp.get("project");
  const queryProjectSlug = qProj && !isUuid(qProj) ? qProj : null;
  const queryProjectId = qProj && isUuid(qProj) ? qProj : null;

  // A. 一级静态系统 / 全局路由
  if (path === "/") {
    return {
      orgSlug: qOrg,
      projectSlug: queryProjectSlug,
      legacyProjectId: queryProjectId,
      section: "root",
      isLegacy: !!(qOrg || qProj),
      fromPath: false,
    };
  }
  if (path === FAVORITES_PATH) {
    return {
      orgSlug: qOrg,
      projectSlug: queryProjectSlug,
      legacyProjectId: queryProjectId,
      section: "favorites",
      isLegacy: false,
      fromPath: false,
    };
  }
  if (path === "/orgs") {
    return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "orgs", isLegacy: false, fromPath: false };
  }
  if (
    SYSTEM_EXACT.has(path) ||
    path.startsWith("/settings/") ||
    path.startsWith("/admin/") ||
    match("/invite/:token", path) ||
    match("/s/:token", path)
  ) {
    return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "system", isLegacy: false, fromPath: false };
  }

  // B. 旧链接兼容前缀
  if (match("/pages/:id(uuid)/results", path)) {
    return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "page_results", isLegacy: true, fromPath: false };
  }
  if (match("/pages/:id(uuid)/links", path)) {
    return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "page_links", isLegacy: true, fromPath: false };
  }
  if (match("/pages/:id(uuid)", path) || match("/bugs/:id(uuid)", path)) {
    return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "page", isLegacy: true, fromPath: false };
  }
  if (path === "/bugs/new") {
    return { orgSlug: qOrg, projectSlug: queryProjectSlug, legacyProjectId: queryProjectId, section: "bug_new", isLegacy: true, fromPath: false };
  }
  if (match("/bugs/:id(uuid)/edit", path)) {
    return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "bug_edit", isLegacy: true, fromPath: false };
  }
  if (path === "/bugs") {
    return { orgSlug: qOrg, projectSlug: queryProjectSlug, legacyProjectId: queryProjectId, section: "bugs", isLegacy: true, fromPath: false };
  }
  const projBugNew = match("/projects/:pid(uuid)/bugs/new", path);
  if (projBugNew) {
    return { orgSlug: qOrg, projectSlug: null, legacyProjectId: projBugNew.pid, section: "bug_new", isLegacy: true, fromPath: true };
  }
  if (path === "/stories/new") {
    return { orgSlug: qOrg, projectSlug: queryProjectSlug, legacyProjectId: queryProjectId, section: "story_new", isLegacy: true, fromPath: false };
  }
  if (match("/stories/:id(uuid)/edit", path)) {
    return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "story_edit", isLegacy: true, fromPath: false };
  }
  if (path === "/stories") {
    return { orgSlug: qOrg, projectSlug: queryProjectSlug, legacyProjectId: queryProjectId, section: "stories", isLegacy: true, fromPath: false };
  }
  if (path === "/board") {
    return { orgSlug: qOrg, projectSlug: queryProjectSlug, legacyProjectId: queryProjectId, section: "board", isLegacy: true, fromPath: false };
  }
  if (path === STATS_PATH) {
    return { orgSlug: qOrg, projectSlug: queryProjectSlug, legacyProjectId: queryProjectId, section: "stats", isLegacy: true, fromPath: false };
  }
  if (path === `${KB_PATH}/new`) {
    return { orgSlug: qOrg, projectSlug: queryProjectSlug, legacyProjectId: queryProjectId, section: "kb_new", isLegacy: true, fromPath: false };
  }
  if (match("/kb/:id(uuid)", path)) {
    return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "kb_detail", isLegacy: true, fromPath: false };
  }
  if (path === KB_PATH) {
    return { orgSlug: qOrg, projectSlug: queryProjectSlug, legacyProjectId: queryProjectId, section: "kb", isLegacy: true, fromPath: false };
  }
  const legGroup = match("/o/:orgSlug/groups/:groupId(uuid)", path);
  if (legGroup) {
    return { orgSlug: legGroup.orgSlug, projectSlug: null, legacyProjectId: null, section: "group", isLegacy: true, fromPath: true };
  }
  const legProj = match("/o/:orgSlug/p/:projectSlug", path);
  if (legProj) {
    return { orgSlug: legProj.orgSlug, projectSlug: legProj.projectSlug, legacyProjectId: null, section: "project", isLegacy: true, fromPath: true };
  }
  const legOrg = match("/o/:orgSlug", path);
  if (legOrg) {
    return { orgSlug: legOrg.orgSlug, projectSlug: null, legacyProjectId: null, section: "manage", isLegacy: true, fromPath: true };
  }

  // C. 工作区级规范路由
  let m: Record<string, string> | null;
  if ((m = match("/:org(slug)/manage", path))) {
    return { orgSlug: m.org, projectSlug: null, legacyProjectId: null, section: "manage", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/groups/:groupId(uuid)", path))) {
    return { orgSlug: m.org, projectSlug: null, legacyProjectId: null, section: "group", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/stats", path))) {
    return { orgSlug: m.org, projectSlug: null, legacyProjectId: null, section: "stats", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/kb/new", path))) {
    return { orgSlug: m.org, projectSlug: null, legacyProjectId: null, section: "kb_new", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/kb/:id(uuid)", path))) {
    return { orgSlug: m.org, projectSlug: null, legacyProjectId: null, section: "kb_detail", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/kb", path))) {
    return { orgSlug: m.org, projectSlug: null, legacyProjectId: null, section: "kb", isLegacy: false, fromPath: true };
  }

  // D. 项目级规范路由
  if ((m = match("/:org(slug)/:project(slug)/board", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "board", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/stories/new", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "story_new", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/stories/:id(uuid)/edit", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "story_edit", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/stories", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "stories", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/bugs/new", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "bug_new", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/bugs/:id(uuid)/edit", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "bug_edit", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/bugs", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "bugs", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/stats", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "stats", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/kb/new", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "kb_new", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/kb/:id(uuid)", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "kb_detail", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/kb", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "kb", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/:id(uuid)/results", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "page_results", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/:id(uuid)/links", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "page_links", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)/:id(uuid)", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "page", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)/:project(slug)", path))) {
    return { orgSlug: m.org, projectSlug: m.project, legacyProjectId: null, section: "project", isLegacy: false, fromPath: true };
  }
  if ((m = match("/:org(slug)", path))) {
    return { orgSlug: m.org, projectSlug: null, legacyProjectId: null, section: "lobby", isLegacy: false, fromPath: true };
  }

  return { orgSlug: null, projectSlug: null, legacyProjectId: null, section: "system", isLegacy: false, fromPath: false };
}

/** 详情页声明自己属于哪个模块（需求/BUG 详情也在 /:org/:project/:id 下）：挂载时设置、卸载时清掉 */
let override: ModuleKey | null = null;
const listeners = new Set<() => void>();
export function useModuleOverride(k: ModuleKey | undefined) {
  useEffect(() => {
    if (k === undefined) return;
    override = k;
    listeners.forEach((l) => l());
    return () => {
      override = null;
      listeners.forEach((l) => l());
    };
  }, [k]);
}

/** 当前路径属于哪个模块；组织、统计、知识库、收藏、设置、令牌等页面不属于任何模块 */
export function useModule(): ModuleKey | null {
  const loc = useLocation();
  const [pathname, search = ""] = loc.split("?");
  const o = useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => override);
  if (o !== null) return o;
  const { section } = parseRouteScope(pathname, search);
  switch (section) {
    case "root":
    case "lobby":
    case "project":
      return 0;
    case "board":
    case "page":
    case "page_results":
    case "page_links":
      return 1;
    case "stories":
    case "story_new":
    case "story_edit":
      return 2;
    case "bugs":
    case "bug_new":
    case "bug_edit":
      return 3;
    default:
      return null;
  }
}

/** 当前组织：路径里的 → 地址栏 ?org=（显式指定时严格校验成员身份） → 最近进入的 → 第一个 */
export function useOrg(): Org | undefined {
  const { me } = useSession();
  const last = useCurrentOrgId();
  const loc = useLocation();
  const [pathname, search = ""] = loc.split("?");
  const route = parseRouteScope(pathname, search);
  const param = useQuery("org");
  const orgs = me?.orgs ?? [];
  const explicitSlug = route.orgSlug ?? param;
  if (explicitSlug) {
    return orgs.find((o) => o.slug === explicitSlug);
  }
  return orgs.find((o) => o.id === last) ?? orgs[0];
}

/** 项目筛选的定位结果：ok = 无筛选或已找到；forbidden = 指定工作区不是我的组织（不再看项目，免得泄露是否存在）；
 *  ambiguous = 旧链接只有 project、在我的多个组织里都有同名 slug；notfound = 我能看到的项目里没有它 */
export type ScopeStatus = "ok" | "loading" | "forbidden" | "ambiguous" | "notfound";

/** 路径与旧查询参数作用域解析：规范路径下按 /:org/:project 精确匹配；旧路径兼容 ?org=&project= 与 /projects/:pid/bugs/new */
export function useScope(): { project: MyProject | undefined; projects: MyProject[]; slug: string | null; status: ScopeStatus; candidates: MyProject[] } {
  const { me } = useSession();
  const org = useOrg();
  const loc = useLocation();
  const [pathname, search = ""] = loc.split("?");
  const route = parseRouteScope(pathname, search);
  const paramProject = useQuery("project");
  const paramOrg = useQuery("org");
  const mine = useMyProjects();
  const all = mine.data ?? [];

  const routeOrgSlug = route.orgSlug ?? paramOrg;
  const forbidden = !!routeOrgSlug && !!me && !me.orgs.some((o) => o.slug === routeOrgSlug);
  const slug = route.projectSlug ?? route.legacyProjectId ?? paramProject;
  const allowIdMatch = route.section === "story_new" || route.section === "bug_new" || !!route.legacyProjectId;

  const candidates = slug && !forbidden
    ? all.filter((p) => {
        const matchProj = p.slug === slug || (allowIdMatch && isUuid(slug) && p.id === slug);
        if (!matchProj) return false;
        if (routeOrgSlug) return p.org.slug === routeOrgSlug;
        return true;
      })
    : [];

  const project = routeOrgSlug
    ? candidates[0]
    : (candidates.find((p) => p.org.id === org?.id) ?? (candidates.length === 1 ? candidates[0] : undefined));

  const status: ScopeStatus = forbidden
    ? "forbidden"
    : !slug || project
      ? "ok"
      : !mine.data
        ? (mine.loading ? "loading" : "ok")
        : candidates.length > 1
          ? "ambiguous"
          : "notfound";

  useEffect(() => {
    const id = project?.org.id ?? (routeOrgSlug && !forbidden ? org?.id : undefined);
    if (id) setCurrentOrg(id); // 记为当前组织：之后去掉工作区路径的全局页也停在这里
    if (org?.id && project?.slug && project.org.id === org.id) {
      rememberProject(org.id, project.slug);
    }
  }, [project, routeOrgSlug, forbidden, org?.id]);

  const activeOrgId = project?.org.id ?? (forbidden ? undefined : org?.id);
  return {
    project,
    projects: activeOrgId ? all.filter((p) => p.org.id === activeOrgId) : [],
    slug,
    status,
    candidates,
  };
}

/** 选项目切换时留在哪：项目主页、项目文档（保留 ?kind=&view=）、需求、BUG、统计（保留 ?tab=&range=&bucket=）、知识库（保留 ?q=&type=）、收藏夹原地保留，其余回项目主页。返回 [模块路径, 额外查询参数] */
export function useStay(): [string, string] {
  const [pathname, search = ""] = useLocation().split("?");
  const { section } = parseRouteScope(pathname, search);
  const sp = new URLSearchParams(search);

  if (section === "board") {
    const extra = new URLSearchParams();
    const kind = sp.get("kind");
    const view = sp.get("view");
    if (kind) extra.set("kind", kind);
    if (view) extra.set("view", view);
    return ["/board", extra.toString()];
  }
  if (section === "stories") return ["/stories", ""];
  if (section === "bugs") return ["/bugs", ""];
  if (section === "project") return ["/", ""];
  if (section === "stats") {
    const extra = new URLSearchParams();
    const tab = sp.get("tab");
    const range = sp.get("range");
    const bucket = sp.get("bucket");
    if (tab) extra.set("tab", tab);
    if (range) extra.set("range", range);
    if (bucket) extra.set("bucket", bucket);
    return [STATS_PATH, extra.toString()];
  }
  if (section === "kb") {
    const extra = new URLSearchParams();
    const q = sp.get("q");
    const type = sp.get("type");
    if (q) extra.set("q", q);
    if (type) extra.set("type", type);
    return [KB_PATH, extra.toString()];
  }
  if (section === "favorites") return [FAVORITES_PATH, ""];
  return ["/", ""];
}

// ---------- 统一 URL Builders（全部对 slug / id 做 encodeURIComponent） ----------

const enc = encodeURIComponent;

function withQuery(path: string, extra?: string | null): string {
  const q = extra ? (extra.startsWith("?") ? extra.slice(1) : extra) : "";
  return q ? `${path}?${q}` : path;
}

function cleanExtra(extra: string): string {
  const raw = extra.startsWith("?") ? extra.slice(1) : extra;
  if (!raw) return "";
  if (!raw.includes("org=") && !raw.includes("project=")) return raw;
  const sp = new URLSearchParams(raw);
  sp.delete("org");
  sp.delete("project");
  return sp.toString();
}

/** 工作区项目大厅：/:org */
export function orgHref(orgSlug: string, extra?: string): string {
  return withQuery(`/${enc(orgSlug)}`, extra);
}

/** 工作区管理：/:org/manage（支持直接传 tab 名如 "members" 或 query 串如 "tab=members"） */
export function orgManageHref(orgSlug: string, extra?: string): string {
  const base = `/${enc(orgSlug)}/manage`;
  if (!extra) return base;
  if (extra.startsWith("?") || extra.includes("=")) return withQuery(base, extra);
  return `${base}?tab=${enc(extra)}`;
}

/** 群组详情：/:org/groups/:groupId */
export function groupHref(orgSlug: string, groupId: string): string {
  return `/${enc(orgSlug)}/groups/${enc(groupId)}`;
}

/** 项目主页：/:org/:project */
export function projectHref(orgSlug: string, projectSlug: string, extra?: string): string {
  return withQuery(`/${enc(orgSlug)}/${enc(projectSlug)}`, extra);
}

/** 模块地址构造：优先输出规范路径（/:org/:project/...），favorites 保持 /favorites，stats/kb 支持组织级 /:org/...，无项目时保底兼容 */
export function moduleHref(path: string, project?: { slug: string; org?: { slug: string } } | null, extra = "", org?: { slug: string } | null): string {
  const o = project?.org ?? org;
  const q = cleanExtra(extra);

  if (path === FAVORITES_PATH) {
    return withQuery(FAVORITES_PATH, q);
  }
  if (path === "/") {
    if (o && project) return projectHref(o.slug, project.slug, q);
    if (o) return orgHref(o.slug, q);
    return withQuery("/", q);
  }
  if (path === "/board" || path === "/stories" || path === "/bugs") {
    if (o && project) return withQuery(`/${enc(o.slug)}/${enc(project.slug)}${path}`, q);
    if (o) return withQuery(path, [`org=${enc(o.slug)}`, q].filter(Boolean).join("&"));
    return withQuery(path, q);
  }
  if (path === STATS_PATH || path === KB_PATH || path === `${KB_PATH}/new`) {
    if (o && project) return withQuery(`/${enc(o.slug)}/${enc(project.slug)}${path}`, q);
    if (o) return withQuery(`/${enc(o.slug)}${path}`, q);
    return withQuery(path, q);
  }
  if (o && project) {
    const suffix = path.startsWith("/") ? path : `/${path}`;
    return withQuery(`/${enc(o.slug)}/${enc(project.slug)}${suffix}`, q);
  }
  if (o) {
    return withQuery(path, [`org=${enc(o.slug)}`, q].filter(Boolean).join("&"));
  }
  return withQuery(path, q);
}

/** 页面 / 需求 / BUG 极简详情：/:org/:project/:pageId（缺少 slug 时安全回落 /pages/:pageId 由 useCanonicalPath 自愈） */
export function pageHref(orgSlug: string | null | undefined, projectSlug: string | null | undefined, pageId: string, extra?: string): string {
  const base = orgSlug && projectSlug ? `/${enc(orgSlug)}/${enc(projectSlug)}/${enc(pageId)}` : `/pages/${enc(pageId)}`;
  return withQuery(base, extra);
}

/** 提交结果页：/:org/:project/:pageId/results（缺少 slug 时回落 /pages/:pageId/results） */
export function pageResultsHref(orgSlug: string | null | undefined, projectSlug: string | null | undefined, pageId: string): string {
  return orgSlug && projectSlug ? `/${enc(orgSlug)}/${enc(projectSlug)}/${enc(pageId)}/results` : `/pages/${enc(pageId)}/results`;
}

/** 临时链接管理页：/:org/:project/:pageId/links（缺少 slug 时回落 /pages/:pageId/links） */
export function pageLinksHref(orgSlug: string | null | undefined, projectSlug: string | null | undefined, pageId: string): string {
  return orgSlug && projectSlug ? `/${enc(orgSlug)}/${enc(projectSlug)}/${enc(pageId)}/links` : `/pages/${enc(pageId)}/links`;
}

/** 新建需求：/:org/:project/stories/new（缺少 projectSlug 时回落 /stories/new?org=...） */
export function storyNewHref(orgSlug: string | null | undefined, projectSlug: string | null | undefined, extra?: string): string {
  if (orgSlug && projectSlug) return withQuery(`/${enc(orgSlug)}/${enc(projectSlug)}/stories/new`, extra);
  return withQuery("/stories/new", [orgSlug && `org=${enc(orgSlug)}`, extra].filter(Boolean).join("&"));
}

/** 编辑需求：/:org/:project/stories/:id/edit（缺少 slug 时回落 /stories/:id/edit） */
export function storyEditHref(orgSlug: string | null | undefined, projectSlug: string | null | undefined, id: string): string {
  return orgSlug && projectSlug ? `/${enc(orgSlug)}/${enc(projectSlug)}/stories/${enc(id)}/edit` : `/stories/${enc(id)}/edit`;
}

/** 新建 BUG：/:org/:project/bugs/new（缺少 projectSlug 时回落 /bugs/new?org=...） */
export function bugNewHref(orgSlug: string | null | undefined, projectSlug: string | null | undefined, extra?: string): string {
  if (orgSlug && projectSlug) return withQuery(`/${enc(orgSlug)}/${enc(projectSlug)}/bugs/new`, extra);
  return withQuery("/bugs/new", [orgSlug && `org=${enc(orgSlug)}`, extra].filter(Boolean).join("&"));
}

/** 编辑 BUG：/:org/:project/bugs/:id/edit（缺少 slug 时回落 /bugs/:id/edit） */
export function bugEditHref(orgSlug: string | null | undefined, projectSlug: string | null | undefined, id: string): string {
  return orgSlug && projectSlug ? `/${enc(orgSlug)}/${enc(projectSlug)}/bugs/${enc(id)}/edit` : `/bugs/${enc(id)}/edit`;
}

/** 知识库列表：/:org/:project/kb 或 /:org/kb */
export function kbHref(orgSlug: string | null | undefined, projectSlug?: string | null, extra?: string): string {
  if (orgSlug && projectSlug) return withQuery(`/${enc(orgSlug)}/${enc(projectSlug)}/kb`, extra);
  if (orgSlug) return withQuery(`/${enc(orgSlug)}/kb`, extra);
  return withQuery(KB_PATH, extra);
}

/** 新建知识：/:org/:project/kb/new 或 /:org/kb/new */
export function kbNewHref(orgSlug: string | null | undefined, projectSlug?: string | null): string {
  if (orgSlug && projectSlug) return `/${enc(orgSlug)}/${enc(projectSlug)}/kb/new`;
  if (orgSlug) return `/${enc(orgSlug)}/kb/new`;
  return `${KB_PATH}/new`;
}

/** 知识库详情：/:org/:project/kb/:id 或 /:org/kb/:id */
export function kbDetailHref(orgSlug: string | null | undefined, projectSlug: string | null | undefined, id: string): string {
  if (orgSlug && projectSlug) return `/${enc(orgSlug)}/${enc(projectSlug)}/kb/${enc(id)}`;
  if (orgSlug) return `/${enc(orgSlug)}/kb/${enc(id)}`;
  return `${KB_PATH}/${enc(id)}`;
}
