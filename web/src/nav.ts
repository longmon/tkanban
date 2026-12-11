// 四大模块（0 项目大厅、1 项目文档、2 需求管理、3 BUG 与反馈）与项目筛选：侧栏、手机标签栏、新建菜单、面包屑共用。
// 项目是全局筛选维度：?project=<项目 slug>，在模块之间切换时保留（旧的 /o/:org/p/:project 地址跳到 /?project=）
import { useEffect, useSyncExternalStore } from "react";
import { setQuery, useLocation, useQuery } from "./router";
import { setCurrentOrg, useCurrentOrgId, useMyProjects, useSession } from "./ui";
import type { MyProject } from "./types";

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

/** 详情页声明自己属于哪个模块（需求详情也在 /pages/:id 下）：挂载时设置、卸载时清掉 */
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

/** 当前路径属于哪个模块；组织、设置、令牌等管理页不属于任何模块 */
export function useModule(): ModuleKey | null {
  const path = useLocation().split("?")[0];
  const o = useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => override);
  if (o !== null) return o;
  if (path === "/") return 0;
  if (path === "/board" || path.startsWith("/pages/")) return 1;
  if (path.startsWith("/stories")) return 2;
  if (path.startsWith("/bugs") || /^\/projects\/[^/]+\/bugs/.test(path)) return 3;
  return null;
}

/** 当前组织：路径里的 → 地址栏 ?org=（是成员时） → 最近进入的 → 第一个 */
export function useOrg() {
  const { me } = useSession();
  const last = useCurrentOrgId();
  const path = useLocation().split("?")[0];
  const param = useQuery("org");
  const orgs = me?.orgs ?? [];
  const slug = path.match(/^\/o\/([^/]+)/)?.[1] ?? param;
  return orgs.find((o) => o.slug === slug) ?? orgs.find((o) => o.id === last) ?? orgs[0];
}

/** 项目筛选的定位结果：ok = 无筛选或已找到；forbidden = ?org= 不是我的组织（不再看项目，免得泄露是否存在）；
 *  ambiguous = 旧链接只有 project、在我的多个组织里都有同名 slug；notfound = 我能看到的项目里没有它 */
export type ScopeStatus = "ok" | "loading" | "forbidden" | "ambiguous" | "notfound";

/** 项目筛选：?org=&project=。有 org 时只在该组织里找（找不到就清掉 project，留在该组织）；只有 project（旧链接）时先当前组织、再我所属的全部组织，
 *  唯一命中就切过去并把 org 补进地址（replace）；projects = 当前组织的项目 */
export function useScope(): { project: MyProject | undefined; projects: MyProject[]; slug: string | null; status: ScopeStatus; candidates: MyProject[] } {
  const { me } = useSession();
  const org = useOrg();
  const slug = useQuery("project");
  // Existing creation links pass a project id; module lists continue to use slugs.
  const pathname = useLocation().split("?")[0].replace(/\/+$/, "") || "/";
  const creatingItem = pathname === "/stories/new" || pathname === "/bugs/new";
  const orgParam = useQuery("org");
  const mine = useMyProjects();
  const all = mine.data ?? [];
  const forbidden = !!orgParam && !me?.orgs.some((o) => o.slug === orgParam);
  const candidates = slug && !forbidden ? all.filter((p) => (p.slug === slug || (creatingItem && p.id === slug)) && (!orgParam || p.org.slug === orgParam)) : [];
  const project = candidates.find((p) => p.org.id === org?.id) ?? (candidates.length === 1 ? candidates[0] : undefined);
  const status: ScopeStatus = forbidden ? "forbidden" : !slug || project ? "ok" : !mine.data ? (mine.loading ? "loading" : "ok")
    : candidates.length > 1 ? "ambiguous" : "notfound";
  // 地址里 org 与 project 对不上（project 不在该组织、或我在该组织看不到它）：以 org 为准，清掉项目筛选（replace）
  const mismatch = !!orgParam && !forbidden && !!slug && !!mine.data && !project;
  useEffect(() => {
    if (mismatch) setQuery("project", null);
  }, [mismatch]);
  useEffect(() => {
    if (!orgParam && project) setQuery("org", project.org.slug);
    const id = project?.org.id ?? (orgParam && !forbidden ? org?.id : undefined);
    if (id) setCurrentOrg(id); // 记为当前组织：之后去掉 ?org= 的地址也停在这里
    if (org?.id && project?.slug && project.org.id === org.id) rememberProject(org.id, project.slug);
  }, [project, orgParam, forbidden, org?.id]);
  return { project, projects: all.filter((p) => p.org.id === (project?.org.id ?? org?.id)), slug, status, candidates };
}

/** 数据统计页（不是模块：没有编号，侧栏放在四个模块下方） */
export const STATS_PATH = "/stats";
/** 知识库（不是模块：没有编号，侧栏放在数据统计旁边） */
export const KB_PATH = "/kb";

/** 选项目筛选时留在哪：模块首页、项目文档页（保留 ?kind= 与 ?view=）、数据统计页（带上 ?tab=）、知识库列表原地切换，其余（详情页、管理页）回项目大厅。返回 [路径, 额外查询参数] */
export function useStay(): [string, string] {
  const mod = useModule();
  const [path, search = ""] = useLocation().split("?");
  if (path === "/board") {
    const sp = new URLSearchParams(search);
    const extra = new URLSearchParams();
    const kind = sp.get("kind");
    const view = sp.get("view");
    if (kind) extra.set("kind", kind);
    if (view) extra.set("view", view);
    return [path, extra.toString()];
  }
  if (path === STATS_PATH) {
    const tab = new URLSearchParams(search).get("tab");
    return [path, tab ? `tab=${encodeURIComponent(tab)}` : ""];
  }
  if (path === KB_PATH) return [path, ""];
  return [mod !== null && path === MODULES[mod].path ? path : "/", ""];
}

/** 模块地址带上组织与项目筛选：?org=<组织 slug>&project=<项目 slug>；没选项目时只带 ?org=（org 缺省时取 project.org） */
export function moduleHref(path: string, project?: { slug: string; org?: { slug: string } } | null, extra = "", org?: { slug: string } | null) {
  const o = project?.org ?? org;
  const q = [o && `org=${encodeURIComponent(o.slug)}`, project && `project=${encodeURIComponent(project.slug)}`, extra].filter(Boolean).join("&");
  return q ? `${path}?${q}` : path;
}
