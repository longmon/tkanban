// 自检：路由匹配、保留词校验、作用域解析、15 个 URL Builder 与标签页标题规则（无 DOM 依赖，纯 Node tsx 运行）
import assert from "node:assert/strict";

// router.tsx 与 ui.tsx 在模块顶层访问 window/document；在动态导入前注入极简 Node 桩
if (typeof globalThis.window === "undefined") {
  (globalThis as unknown as { window: Record<string, unknown> }).window = {
    addEventListener: () => {},
    removeEventListener: () => {},
    matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }),
    location: { pathname: "/", search: "", hash: "", href: "http://localhost/" },
  };
  // Node 18+ 内置 BroadcastChannel 会创建带 ref 的 MessagePort，导致 ui.tsx 顶层初始化后进程挂起不退出
  if (typeof globalThis.BroadcastChannel !== "undefined") {
    (globalThis as unknown as { BroadcastChannel: unknown }).BroadcastChannel = undefined;
  }
}
if (typeof globalThis.document === "undefined") {
  const noopEl = () => ({ styleSheet: {}, appendChild: () => {}, setAttribute: () => {} });
  (globalThis as unknown as { document: Record<string, unknown> }).document = {
    documentElement: { classList: { toggle: () => {} } },
    head: { appendChild: () => {} },
    getElementsByTagName: () => [noopEl()],
    createElement: noopEl,
    createTextNode: () => ({}),
    addEventListener: () => {},
    removeEventListener: () => {},
  };
}

const { isUuid, isValidSlug, match } = await import("../src/router");
const {
  RESERVED_ORG_SLUGS,
  RESERVED_PROJECT_SLUGS,
  bugEditHref,
  bugNewHref,
  groupHref,
  isReservedOrgSlug,
  isReservedProjectSlug,
  kbDetailHref,
  kbHref,
  kbNewHref,
  moduleHref,
  orgHref,
  orgManageHref,
  pageHref,
  pageLinksHref,
  pageResultsHref,
  parseRouteScope,
  projectHref,
  slugHint,
  storyEditHref,
  storyNewHref,
} = await import("../src/nav");
const { routeTitle } = await import("../src/title");

const UUID = "01234567-89ab-cdef-0123-456789abcdef";
const UUID_UPPER = "01234567-89AB-CDEF-0123-456789ABCDEF";
const UUID2 = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

// ---------- 1. match() 与段校验 ----------
assert.equal(isUuid(UUID), true);
assert.equal(isUuid(UUID_UPPER), true);
assert.equal(isUuid("typo"), false);
assert.equal(isUuid("g1234567-89ab-cdef-0123-456789abcdef"), false);

assert.equal(isValidSlug("a"), true);
assert.equal(isValidSlug("acme-web-1"), true);
assert.equal(isValidSlug("a".repeat(40)), true);
assert.equal(isValidSlug("a".repeat(41)), false);
assert.equal(isValidSlug(".well-known"), false);
assert.equal(isValidSlug("Acme"), false);
assert.equal(isValidSlug("acme_web"), false);
assert.equal(isValidSlug("-acme"), false);
assert.equal(isValidSlug("acme-"), false);
assert.equal(isValidSlug("a--b"), false);

assert.deepEqual(match("/:org(slug)/:project(slug)/:id(uuid)", `/acme/web/${UUID}`), {
  org: "acme",
  project: "web",
  id: UUID,
});
assert.deepEqual(match("/:org(slug)/:project(slug)/:id(uuid)", `/acme/web/${UUID_UPPER}`), {
  org: "acme",
  project: "web",
  id: UUID_UPPER,
});
assert.equal(match("/:org(slug)/:project(slug)/:id(uuid)", "/acme/web/typo"), null);
assert.equal(match("/:org(slug)/:project(slug)/:id(uuid)", "/acme/web/new"), null);
assert.equal(match("/:org(slug)/:project(slug)/:id(uuid)", "/acme/web/board"), null);
assert.equal(match("/:org(slug)", "/.well-known"), null);
assert.equal(match("/:org(slug)", "/Acme"), null);
assert.equal(match("/:org/:project", "/.well-known/web"), null);
assert.equal(match("/:org/:project", "/acme/Web"), null);
assert.equal(match("/:org(slug)", "/%ZZ"), null);
assert.equal(match("/:org(unknown)", "/acme"), null);
assert.deepEqual(match("/:org(slug)", "/acme"), { org: "acme" });
assert.deepEqual(match("/:org(slug)/:project(slug)", "/acme/web-2"), { org: "acme", project: "web-2" });
console.log("match ok");

// ---------- 2. 保留词清单与 slugHint ----------
assert.equal(RESERVED_ORG_SLUGS.size, 39);
assert.equal(RESERVED_PROJECT_SLUGS.size, 14);

for (const w of [
  "api", "h", "openui", "assets", "pdfjs", "vditor", "install", "index",
  "favicon", "robots", "sitemap", "health", "metrics", "well-known",
  "login", "register", "verify-email", "forgot-password", "reset-password",
  "invite", "s", "settings", "admin", "orgs", "favorites",
  "o", "pages", "projects", "board", "stories", "bugs", "stats", "kb",
  "new", "docs", "me", "groups", "members", "manage",
]) {
  assert.equal(RESERVED_ORG_SLUGS.has(w), true, `missing org reserved slug: ${w}`);
  assert.equal(isReservedOrgSlug(` ${w.toUpperCase()} `), true);
}
for (const w of [
  "manage", "groups", "stats", "kb", "settings", "members",
  "board", "stories", "bugs", "pages", "new", "edit", "results", "links",
]) {
  assert.equal(RESERVED_PROJECT_SLUGS.has(w), true, `missing project reserved slug: ${w}`);
  assert.equal(isReservedProjectSlug(` ${w.toUpperCase()} `), true);
}

assert.equal(isReservedOrgSlug("acme"), false);
assert.equal(isReservedProjectSlug("web"), false);
assert.equal(isReservedProjectSlug("admin"), false);

assert.equal(slugHint("", "org"), null);
assert.equal(slugHint("   ", "project"), null);
assert.equal(slugHint("acme-1", "org"), null);
assert.equal(slugHint("web-app", "project"), null);
assert.equal(slugHint("admin", "project"), null);
assert.equal(slugHint("admin", "org"), "该标识为系统保留路径，请换一个");
assert.equal(slugHint("board", "project"), "该标识为系统保留路径，请换一个");
assert.equal(slugHint("BadSlug", "org"), "只能包含小写字母、数字和单个连字符（最多 40 字符）");
assert.equal(slugHint("a--b", "project"), "只能包含小写字母、数字和单个连字符（最多 40 字符）");
assert.equal(slugHint("a".repeat(41), "org"), "只能包含小写字母、数字和单个连字符（最多 40 字符）");
console.log("reserved slugs & hints ok");

// ---------- 3. parseRouteScope() ----------
// A. 系统静态路由
for (const p of [
  "/login",
  "/register",
  "/verify-email",
  "/forgot-password",
  "/reset-password",
  "/install",
  "/admin",
  `/admin/users/${UUID}`,
  "/settings/tokens",
  "/settings/account",
  "/settings/im",
  "/invite/tok-123",
  "/s/share-tok",
]) {
  assert.deepEqual(parseRouteScope(p, ""), {
    orgSlug: null,
    projectSlug: null,
    legacyProjectId: null,
    section: "system",
    isLegacy: false,
    fromPath: false,
  });
}

assert.deepEqual(parseRouteScope("/favorites", "?org=acme&project=web"), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "favorites",
  isLegacy: false,
  fromPath: false,
});
assert.deepEqual(parseRouteScope("/orgs", ""), {
  orgSlug: null,
  projectSlug: null,
  legacyProjectId: null,
  section: "orgs",
  isLegacy: false,
  fromPath: false,
});
assert.deepEqual(parseRouteScope("/", ""), {
  orgSlug: null,
  projectSlug: null,
  legacyProjectId: null,
  section: "root",
  isLegacy: false,
  fromPath: false,
});
assert.deepEqual(parseRouteScope("/", "?org=acme&project=web"), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "root",
  isLegacy: true,
  fromPath: false,
});

// B. 旧链接兼容
assert.deepEqual(parseRouteScope(`/pages/${UUID}`, ""), {
  orgSlug: null,
  projectSlug: null,
  legacyProjectId: null,
  section: "page",
  isLegacy: true,
  fromPath: false,
});
assert.deepEqual(parseRouteScope(`/pages/${UUID}/results`, ""), {
  orgSlug: null,
  projectSlug: null,
  legacyProjectId: null,
  section: "page_results",
  isLegacy: true,
  fromPath: false,
});
assert.deepEqual(parseRouteScope(`/pages/${UUID}/links`, ""), {
  orgSlug: null,
  projectSlug: null,
  legacyProjectId: null,
  section: "page_links",
  isLegacy: true,
  fromPath: false,
});
assert.deepEqual(parseRouteScope(`/bugs/${UUID}`, ""), {
  orgSlug: null,
  projectSlug: null,
  legacyProjectId: null,
  section: "page",
  isLegacy: true,
  fromPath: false,
});
assert.deepEqual(parseRouteScope("/o/acme", ""), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "manage",
  isLegacy: true,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/o/acme/p/web", "?tab=stories"), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "project",
  isLegacy: true,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/o/acme/groups/${UUID}`, ""), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "group",
  isLegacy: true,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/stories/new", `?project=${UUID}&type=incident`), {
  orgSlug: null,
  projectSlug: null,
  legacyProjectId: UUID,
  section: "story_new",
  isLegacy: true,
  fromPath: false,
});
assert.deepEqual(parseRouteScope(`/projects/${UUID}/bugs/new`, "?org=acme"), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: UUID,
  section: "bug_new",
  isLegacy: true,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/board", "?org=acme&project=web"), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "board",
  isLegacy: true,
  fromPath: false,
});

// C. 工作区级规范路由
assert.deepEqual(parseRouteScope("/acme", ""), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "lobby",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/manage", "?tab=members"), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "manage",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/acme/groups/${UUID}`, ""), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "group",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/stats", ""), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "stats",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/kb", ""), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "kb",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/kb/new", ""), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "kb_new",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/acme/kb/${UUID}`, ""), {
  orgSlug: "acme",
  projectSlug: null,
  legacyProjectId: null,
  section: "kb_detail",
  isLegacy: false,
  fromPath: true,
});

// D. 项目级规范路由
assert.deepEqual(parseRouteScope("/acme/web", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "project",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/web/board", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "board",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/web/stories", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "stories",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/web/stories/new", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "story_new",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/acme/web/stories/${UUID}/edit`, ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "story_edit",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/web/bugs", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "bugs",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/web/bugs/new", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "bug_new",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/acme/web/bugs/${UUID}/edit`, ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "bug_edit",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/web/stats", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "stats",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/web/kb", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "kb",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope("/acme/web/kb/new", ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "kb_new",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/acme/web/kb/${UUID}`, ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "kb_detail",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/acme/web/${UUID}`, ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "page",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/acme/web/${UUID}/results`, ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "page_results",
  isLegacy: false,
  fromPath: true,
});
assert.deepEqual(parseRouteScope(`/acme/web/${UUID}/links`, ""), {
  orgSlug: "acme",
  projectSlug: "web",
  legacyProjectId: null,
  section: "page_links",
  isLegacy: false,
  fromPath: true,
});

// 未匹配 / 404 路径
for (const p of ["/acme/web/typo", `/acme/web/${UUID}/unknown`, "/.well-known/security.txt", "/Acme/web"]) {
  assert.deepEqual(parseRouteScope(p, ""), {
    orgSlug: null,
    projectSlug: null,
    legacyProjectId: null,
    section: "system",
    isLegacy: false,
    fromPath: false,
  });
}
console.log("parseRouteScope ok");

// ---------- 4. 全部 15 个 URL Builders ----------
const orgObj = { slug: "acme" };
const projObj = { slug: "web", org: { slug: "acme" } };

// 1) orgHref
assert.equal(orgHref("acme"), "/acme");
assert.equal(orgHref("acme", "tab=overview"), "/acme?tab=overview");
// 2) orgManageHref
assert.equal(orgManageHref("acme"), "/acme/manage");
assert.equal(orgManageHref("acme", "members"), "/acme/manage?tab=members");
assert.equal(orgManageHref("acme", "tab=settings&x=1"), "/acme/manage?tab=settings&x=1");
assert.equal(orgManageHref("acme", "?tab=groups"), "/acme/manage?tab=groups");
// 3) groupHref
assert.equal(groupHref("acme", UUID), `/acme/groups/${UUID}`);
// 4) projectHref
assert.equal(projectHref("acme", "web"), "/acme/web");
assert.equal(projectHref("acme", "web", "tab=settings"), "/acme/web?tab=settings");
// 5) moduleHref
assert.equal(moduleHref("/favorites", projObj, "org=acme&project=web&kind=bug", orgObj), "/favorites?kind=bug");
assert.equal(moduleHref("/favorites", null, "", orgObj), "/favorites");
assert.equal(moduleHref("/", projObj, "", orgObj), "/acme/web");
assert.equal(moduleHref("/", null, "", orgObj), "/acme");
assert.equal(moduleHref("/", null), "/");
assert.equal(moduleHref("/board", projObj, "kind=vote&org=old&project=old"), "/acme/web/board?kind=vote");
assert.equal(moduleHref("/board", null, "kind=vote", orgObj), "/board?org=acme&kind=vote");
assert.equal(moduleHref("/stories", projObj), "/acme/web/stories");
assert.equal(moduleHref("/bugs", projObj, "status=closed"), "/acme/web/bugs?status=closed");
assert.equal(moduleHref("/stats", projObj, "tab=sys"), "/acme/web/stats?tab=sys");
assert.equal(moduleHref("/stats", null, "tab=sys", orgObj), "/acme/stats?tab=sys");
assert.equal(moduleHref("/stats", null), "/stats");
assert.equal(moduleHref("/kb", projObj, "q=auth"), "/acme/web/kb?q=auth");
assert.equal(moduleHref("/kb", null, "q=auth", orgObj), "/acme/kb?q=auth");
assert.equal(moduleHref("/kb/new", projObj), "/acme/web/kb/new");
assert.equal(moduleHref("/kb/new", null, "", orgObj), "/acme/kb/new");
// 6) pageHref
assert.equal(pageHref("acme", "web", UUID), `/acme/web/${UUID}`);
assert.equal(pageHref("acme", "web", UUID, "panel=results"), `/acme/web/${UUID}?panel=results`);
assert.equal(pageHref(null, "web", UUID), `/pages/${UUID}`);
assert.equal(pageHref("acme", undefined, UUID, "panel=results"), `/pages/${UUID}?panel=results`);
// 7) pageResultsHref
assert.equal(pageResultsHref("acme", "web", UUID), `/acme/web/${UUID}/results`);
assert.equal(pageResultsHref(null, null, UUID), `/pages/${UUID}/results`);
// 8) pageLinksHref
assert.equal(pageLinksHref("acme", "web", UUID), `/acme/web/${UUID}/links`);
assert.equal(pageLinksHref(undefined, "web", UUID), `/pages/${UUID}/links`);
// 9) storyNewHref
assert.equal(storyNewHref("acme", "web"), "/acme/web/stories/new");
assert.equal(storyNewHref("acme", "web", "type=incident"), "/acme/web/stories/new?type=incident");
assert.equal(storyNewHref("acme", null, "type=incident"), "/stories/new?org=acme&type=incident");
assert.equal(storyNewHref(null, null), "/stories/new");
// 10) storyEditHref
assert.equal(storyEditHref("acme", "web", UUID), `/acme/web/stories/${UUID}/edit`);
assert.equal(storyEditHref(null, null, UUID), `/stories/${UUID}/edit`);
// 11) bugNewHref
assert.equal(bugNewHref("acme", "web"), "/acme/web/bugs/new");
assert.equal(bugNewHref("acme", "web", "from=board"), "/acme/web/bugs/new?from=board");
assert.equal(bugNewHref("acme", null), "/bugs/new?org=acme");
assert.equal(bugNewHref(null, null), "/bugs/new");
// 12) bugEditHref
assert.equal(bugEditHref("acme", "web", UUID), `/acme/web/bugs/${UUID}/edit`);
assert.equal(bugEditHref(null, null, UUID), `/bugs/${UUID}/edit`);
// 13) kbHref
assert.equal(kbHref("acme", "web", "q=a"), "/acme/web/kb?q=a");
assert.equal(kbHref("acme", null, "q=a"), "/acme/kb?q=a");
assert.equal(kbHref("acme"), "/acme/kb");
assert.equal(kbHref(null), "/kb");
// 14) kbNewHref
assert.equal(kbNewHref("acme", "web"), "/acme/web/kb/new");
assert.equal(kbNewHref("acme", null), "/acme/kb/new");
assert.equal(kbNewHref("acme"), "/acme/kb/new");
assert.equal(kbNewHref(null), "/kb/new");
// 15) kbDetailHref
assert.equal(kbDetailHref("acme", "web", UUID), `/acme/web/kb/${UUID}`);
assert.equal(kbDetailHref("acme", null, UUID), `/acme/kb/${UUID}`);
assert.equal(kbDetailHref(null, null, UUID2), `/kb/${UUID2}`);

// 特殊字符编码
assert.equal(orgHref("a/b"), "/a%2Fb");
assert.equal(orgManageHref("a b", "my tab"), "/a%20b/manage?tab=my%20tab");
assert.equal(projectHref("a/b", "c?d"), "/a%2Fb/c%3Fd");
assert.equal(groupHref("a b", "g/1"), "/a%20b/groups/g%2F1");
assert.equal(pageHref("a/b", "c#d", "id 1"), "/a%2Fb/c%23d/id%201");
assert.equal(kbDetailHref("a/b", "c d", "k?1"), "/a%2Fb/c%20d/kb/k%3F1");
console.log("15 url builders ok");

// ---------- 5. routeTitle() ----------
const titleCases: [string, string | undefined][] = [
  ["/", "工作区与项目"],
  ["/favorites", "我的收藏"],
  ["/orgs", "工作区"],
  ["/login", "登录"],
  ["/register", "注册"],
  ["/invite/abc", "邀请"],
  ["/settings/account", "个人设置"],
  ["/install", "接入与安装"],
  ["/admin", "系统管理"],
  ["/s/tok", undefined],
  // 旧路径
  [`/pages/${UUID}/results`, "结果"],
  [`/pages/${UUID}/links`, "分享链接"],
  [`/pages/${UUID}`, undefined],
  ["/board", "项目文档"],
  ["/stories", "需求管理"],
  ["/stories/new", "新建需求"],
  [`/stories/${UUID}/edit`, "编辑需求"],
  ["/bugs", "BUG / 反馈"],
  ["/bugs/new", "新建 BUG"],
  [`/projects/${UUID}/bugs/new`, "新建 BUG"],
  [`/bugs/${UUID}/edit`, "编辑 BUG"],
  [`/bugs/${UUID}`, undefined],
  ["/stats", "数据统计"],
  ["/kb/new", "新建知识"],
  ["/kb", "AI 知识库"],
  [`/kb/${UUID}`, "AI 知识库"],
  [`/o/acme/groups/${UUID}`, "群组"],
  ["/o/acme/p/web", "项目概览"],
  ["/o/acme", "工作区管理"],
  // 工作区级规范路径
  ["/acme", "工作区"],
  ["/acme/manage", "工作区管理"],
  [`/acme/groups/${UUID}`, "群组"],
  ["/acme/stats", "数据统计"],
  ["/acme/kb/new", "新建知识"],
  ["/acme/kb", "AI 知识库"],
  [`/acme/kb/${UUID}`, "AI 知识库"],
  // 项目级规范路径
  ["/acme/web", "项目概览"],
  ["/acme/web/board", "项目文档"],
  ["/acme/web/stories", "需求管理"],
  ["/acme/web/stories/new", "新建需求"],
  [`/acme/web/stories/${UUID}/edit`, "编辑需求"],
  ["/acme/web/bugs", "BUG / 反馈"],
  ["/acme/web/bugs/new", "新建 BUG"],
  [`/acme/web/bugs/${UUID}/edit`, "编辑 BUG"],
  ["/acme/web/stats", "数据统计"],
  ["/acme/web/kb/new", "新建知识"],
  ["/acme/web/kb", "AI 知识库"],
  [`/acme/web/kb/${UUID}`, "AI 知识库"],
  [`/acme/web/${UUID}/results`, "结果"],
  [`/acme/web/${UUID}/links`, "分享链接"],
  [`/acme/web/${UUID}`, undefined],
];
for (const [path, expected] of titleCases) {
  assert.equal(routeTitle(path), expected, `routeTitle(${path}) mismatch`);
}
console.log("routeTitle ok");
