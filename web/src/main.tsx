import { lazy, StrictMode, Suspense, useEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/onest";
import { AnimateUIProvider } from "@animate-ui/react/provider";
import { MotionConfig } from "motion/react";
import "./index.css";
import { getRememberedProject, groupHref, moduleHref, orgHref, orgManageHref, projectHref, useScope } from "./nav";
import { Link, match, navigate, useLocation } from "./router";
import { Shell } from "./shell";
import { routeTitle, useBaseTitle } from "./title";
import { Loading, Page, REDUCED, SessionProvider, setCurrentOrg, useCurrentOrgId, useMyProjects, useSession, useTheme } from "./ui";
import { Toaster } from "@/components/ui/sonner";
import { ForceChangePassword, ForgotPassword, Login, Register, ResetPassword, VerifyEmail } from "./pages/auth";
import { AcceptInvite } from "./pages/invite";
import { OrgsPage } from "./pages/home";
import { GroupPage, OrgPage } from "./pages/org";
import { ProjectPage } from "./pages/project";
import { Workbench } from "./pages/workbench";
import { Board } from "./pages/board";
import { PageViewRoute, ShareViewRoute } from "./pages/view";
import { ResultsPage } from "./pages/results";
import { LinksPage } from "./pages/links";
import { AccountSettings, ImSettings, TokenSettings } from "./pages/settings";

const RequirementEdit = lazy(() => import("./pages/requirement").then((m) => ({ default: m.RequirementEdit })));
const reqEdit = (id?: string) => <Suspense fallback={<Page><Loading /></Page>}><RequirementEdit id={id} /></Suspense>;
const BugEdit = lazy(() => import("./pages/bug").then((m) => ({ default: m.BugEdit })));
const BugsPage = lazy(() => import("./pages/bug").then((m) => ({ default: m.BugsPage })));
const StoriesPage = lazy(() => import("./pages/requirement").then((m) => ({ default: m.StoriesPage })));
const StatsPage = lazy(() => import("./pages/stats").then((m) => ({ default: m.StatsPage })));
const FavoritesPage = lazy(() => import("./pages/favorites").then((m) => ({ default: m.FavoritesPage })));
const KbPage = lazy(() => import("./pages/kb").then((m) => ({ default: m.KbPage })));
const KbView = lazy(() => import("./pages/kb").then((m) => ({ default: m.KbView })));
const KbAdd = lazy(() => import("./pages/kb-add").then((m) => ({ default: m.KbAdd })));
// 管理端与安装说明不在首屏：按路由拆包。org / settings / results / links / home 被外壳、看板、详情页静态引用，拆不出去，保持直接导入
const AdminPage = lazy(() => import("./pages/admin").then((m) => ({ default: m.AdminPage })));
const AdminUserPage = lazy(() => import("./pages/admin").then((m) => ({ default: m.AdminUserPage })));
const InstallPage = lazy(() => import("./pages/install").then((m) => ({ default: m.InstallPage })));
const lazyPage = (n: ReactNode) => <Suspense fallback={<Page><Loading /></Page>}>{n}</Suspense>;

type Route = [
  pattern: string,
  render: (p: Record<string, string>) => ReactNode,
  auth: boolean,
  keyOf?: (p: Record<string, string>) => string,
];

// 严格按设计规格 §2.2 顺序声明（First-Match-Wins）：
// A 一级静态系统 → B 旧链接兼容 → C 工作区固定子路径 → D 项目级规范路由 → 2 段项目主页 → 1 段工作区主页
const routes: Route[] = [
  // A. 一级静态系统 / 全局路由（1–16）
  ["/", () => <RootEntry />, true],
  ["/favorites", () => lazyPage(<FavoritesPage />), true],
  ["/orgs", () => <OrgsPage />, true],
  ["/login", () => <Login />, false],
  ["/register", () => <Register />, false],
  ["/verify-email", () => <VerifyEmail />, false],
  ["/forgot-password", () => <ForgotPassword />, false],
  ["/reset-password", () => <ResetPassword />, false],
  ["/invite/:token", (p) => <AcceptInvite token={p.token} />, false],
  ["/settings/tokens", () => <TokenSettings />, true],
  ["/settings/account", () => <AccountSettings />, true],
  ["/settings/im", () => <ImSettings />, true],
  ["/install", () => lazyPage(<InstallPage />), true],
  ["/admin", () => lazyPage(<AdminPage />), true],
  ["/admin/users/:id(uuid)", (p) => lazyPage(<AdminUserPage id={p.id} />), true],
  ["/s/:token", (p) => <ShareViewRoute token={p.token} />, false],

  // B. 旧链接兼容路由（17–35）
  ["/pages/:id(uuid)/results", (p) => <ResultsPage id={p.id} />, true, (p) => `results:${p.id}`],
  ["/pages/:id(uuid)/links", (p) => <LinksPage id={p.id} />, true, (p) => `links:${p.id}`],
  ["/pages/:id(uuid)", (p) => <PageViewRoute id={p.id} />, false, (p) => `page:${p.id}`],
  ["/bugs/new", () => lazyPage(<BugEdit />), true],
  ["/bugs/:id(uuid)/edit", (p) => lazyPage(<BugEdit id={p.id} />), true, (p) => `bug-edit:${p.id}`],
  ["/bugs/:id(uuid)", (p) => <LegacyBug id={p.id} />, true],
  ["/bugs", () => lazyPage(<BugsPage />), true],
  ["/projects/:pid(uuid)/bugs/new", (p) => lazyPage(<BugEdit projectId={p.pid} />), true],
  ["/stories/new", () => reqEdit(), true],
  ["/stories/:id(uuid)/edit", (p) => reqEdit(p.id), true, (p) => `story-edit:${p.id}`],
  ["/stories", () => lazyPage(<StoriesPage />), true],
  ["/board", () => <Board />, true],
  ["/stats", () => lazyPage(<StatsPage />), true],
  ["/kb/new", () => lazyPage(<KbAdd />), true],
  ["/kb/:id(uuid)", (p) => lazyPage(<KbView id={p.id} />), true, (p) => `kb:${p.id}`],
  ["/kb", () => lazyPage(<KbPage />), true],
  ["/o/:orgSlug/groups/:groupId(uuid)", (p) => <LegacyRedirect to={groupHref(p.orgSlug, p.groupId)} />, true],
  ["/o/:orgSlug/p/:projectSlug", (p) => <LegacyProject orgSlug={p.orgSlug} projectSlug={p.projectSlug} />, true],
  ["/o/:orgSlug", (p) => <LegacyRedirect to={orgManageHref(p.orgSlug)} />, true],

  // C. 工作区级规范路由（36–41）
  ["/:org(slug)/manage", (p) => <OrgPage slug={p.org} />, true],
  ["/:org(slug)/groups/:groupId(uuid)", (p) => <GroupPage orgSlug={p.org} groupId={p.groupId} />, true],
  ["/:org(slug)/stats", () => lazyPage(<StatsPage />), true],
  ["/:org(slug)/kb/new", () => lazyPage(<KbAdd />), true],
  ["/:org(slug)/kb/:id(uuid)", (p) => lazyPage(<KbView id={p.id} />), true, (p) => `kb:${p.id}`],
  ["/:org(slug)/kb", () => lazyPage(<KbPage />), true],

  // D. 项目级规范路由（42–57）
  ["/:org(slug)/:project(slug)/board", () => <Board />, true],
  ["/:org(slug)/:project(slug)/stories/new", () => reqEdit(), true],
  ["/:org(slug)/:project(slug)/stories/:id(uuid)/edit", (p) => reqEdit(p.id), true, (p) => `story-edit:${p.id}`],
  ["/:org(slug)/:project(slug)/stories", () => lazyPage(<StoriesPage />), true],
  ["/:org(slug)/:project(slug)/bugs/new", () => lazyPage(<BugEdit />), true],
  ["/:org(slug)/:project(slug)/bugs/:id(uuid)/edit", (p) => lazyPage(<BugEdit id={p.id} />), true, (p) => `bug-edit:${p.id}`],
  ["/:org(slug)/:project(slug)/bugs", () => lazyPage(<BugsPage />), true],
  ["/:org(slug)/:project(slug)/stats", () => lazyPage(<StatsPage />), true],
  ["/:org(slug)/:project(slug)/kb/new", () => lazyPage(<KbAdd />), true],
  ["/:org(slug)/:project(slug)/kb/:id(uuid)", (p) => lazyPage(<KbView id={p.id} />), true, (p) => `kb:${p.id}`],
  ["/:org(slug)/:project(slug)/kb", () => lazyPage(<KbPage />), true],
  ["/:org(slug)/:project(slug)/:id(uuid)/results", (p) => <ResultsPage id={p.id} />, true, (p) => `results:${p.id}`],
  ["/:org(slug)/:project(slug)/:id(uuid)/links", (p) => <LinksPage id={p.id} />, true, (p) => `links:${p.id}`],
  ["/:org(slug)/:project(slug)/:id(uuid)", (p) => <PageViewRoute id={p.id} />, false, (p) => `page:${p.id}`],
  ["/:org(slug)/:project(slug)", (p) => <ProjectRoute orgSlug={p.org} projectSlug={p.project} />, true],
  ["/:org(slug)", (p) => <WorkspaceRoute orgSlug={p.org} />, true],
];

/** 根路径入口：解析旧 ?org=&project=&view= 跳规范路径；无参时跳默认工作区 /:org；无工作区时展示空工作区引导 */
function RootEntry() {
  const { me } = useSession();
  const lastOrgId = useCurrentOrgId();
  const mine = useMyProjects();
  const loc = useLocation();
  const search = loc.split("?")[1] ?? "";
  const { project, status } = useScope();

  useEffect(() => {
    if (!me) return;
    if (status === "loading" || status === "forbidden" || status === "ambiguous" || status === "notfound") return;
    if (!me.orgs.length) return;

    const sp = new URLSearchParams(search);
    const qOrg = sp.get("org");
    const qProj = sp.get("project");
    const qView = sp.get("view");
    sp.delete("org");
    sp.delete("project");
    if (qView === "todo") sp.delete("view");

    if (qProj && project) {
      if (qView === "mine") {
        sp.set("view", "mine");
        navigate(moduleHref("/board", project, sp.toString(), project.org) + location.hash, true);
        return;
      }
      navigate(projectHref(project.org.slug, project.slug, sp.toString()) + location.hash, true);
      return;
    }

    const targetOrg = (qOrg ? me.orgs.find((o) => o.slug === qOrg) : undefined)
      ?? me.orgs.find((o) => o.id === lastOrgId)
      ?? me.orgs[0];
    if (!targetOrg) return;

    if (qView === "mine") {
      if (!mine.data && mine.loading) return;
      const remembered = getRememberedProject(targetOrg.id, mine.data ?? []);
      if (remembered) {
        sp.set("view", "mine");
        navigate(moduleHref("/board", remembered, sp.toString(), targetOrg) + location.hash, true);
        return;
      }
      sp.delete("view");
    }

    navigate(orgHref(targetOrg.slug, sp.toString()) + location.hash, true);
  }, [me, lastOrgId, mine.data, mine.loading, search, project, status]);

  if (me && !me.orgs.length) return <Workbench />;
  return <Page><Loading /></Page>;
}

/** 规范工作区大厅路由 /:org */
function WorkspaceRoute({ orgSlug: _orgSlug }: { orgSlug: string }) {
  return <Workbench />;
}

/** 规范项目主页路由 /:org/:project */
function ProjectRoute({ orgSlug, projectSlug }: { orgSlug: string; projectSlug: string }) {
  return <ProjectPage key={`${orgSlug}/${projectSlug}`} orgSlug={orgSlug} projectSlug={projectSlug} />;
}

/** 旧路径静态重定向（保留现有 query 与 hash，不污染浏览器历史栈） */
function LegacyRedirect({ to }: { to: string }) {
  useEffect(() => {
    const [basePath, baseQuery = ""] = to.split("?");
    const merged = new URLSearchParams(location.search);
    if (baseQuery) {
      new URLSearchParams(baseQuery).forEach((v, k) => merged.set(k, v));
    }
    const qsStr = merged.toString();
    navigate(`${basePath}${qsStr ? `?${qsStr}` : ""}${location.hash}`, true);
  }, [to]);
  return <Page><Loading /></Page>;
}

/** 旧 Bug 链接替换当前历史记录，统一在页面详情查看（后续由详情页自愈至 /:org/:project/:id）。 */
function LegacyBug({ id }: { id: string }) {
  useEffect(() => navigate(`/pages/${id}${location.search}${location.hash}`, true), [id]);
  return <Page><Loading /></Page>;
}

/** 旧项目地址 /o/:org/p/:project[?tab=] → 规范项目模块或项目主页 /:org/:project */
const LEGACY_TAB_PATH: Record<string, string> = {
  pages: "/board",
  stories: "/stories",
  bugs: "/bugs",
};
function LegacyProject({ orgSlug, projectSlug }: { orgSlug: string; projectSlug: string }) {
  const { me } = useSession();
  // 进来时就算好目标（StrictMode 下 effect 会跑两次，第二次时地址已经变了）
  const [to] = useState(() => {
    const sp = new URLSearchParams(location.search);
    const tab = sp.get("tab") ?? "";
    const modPath = LEGACY_TAB_PATH[tab];
    if (modPath) {
      sp.delete("tab");
      return `${moduleHref(modPath, { slug: projectSlug, org: { slug: orgSlug } }, sp.toString())}${location.hash}`;
    }
    return `${projectHref(orgSlug, projectSlug, sp.toString())}${location.hash}`;
  });
  useEffect(() => {
    const org = me?.orgs.find((o) => o.slug === orgSlug);
    if (org) setCurrentOrg(org.id);
    navigate(to, true);
  }, [me, orgSlug, to]);
  return <Page><Loading /></Page>;
}

function RequireAuth({ children }: { children: ReactNode }) {
  const { me, loading } = useSession();
  useEffect(() => {
    if (!loading && !me) navigate("/login?next=" + encodeURIComponent(location.pathname + location.search), true);
  }, [me, loading]);
  return loading || !me ? <Page><Loading /></Page> : <>{children}</>;
}

function App() {
  const loc = useLocation();
  const path = loc.split("?")[0].replace(/\/+$/, "") || "/";
  const { me } = useSession();
  const { mode } = useTheme();
  let body: ReactNode = <AuthNotFound />;
  let found = false;
  for (const [pattern, render, auth, keyOf] of routes) {
    const p = match(pattern, path);
    if (p) {
      found = true;
      const routeKey = keyOf ? keyOf(p) : path;
      // 路由切换时内容区淡入一次（实体 UUID 页用稳定 key，确保 useCanonicalPath 自愈不触发卸载重建）
      body = <div key={routeKey} className="page-enter">{auth ? <RequireAuth>{render(p)}</RequireAuth> : render(p)}</div>;
      break;
    }
  }
  useBaseTitle(found ? routeTitle(path) : "页面不存在");
  // 首次登录必须先改密码：不渲染外壳（外壳会请求项目列表等被拦截的接口）
  if (me?.user.must_change_password)
    return (
      <>
        <main className="px-4 pb-10"><ForceChangePassword /></main>
        <Toaster theme={mode} position="bottom-center" toastOptions={{ classNames: { toast: "toast" } }} />
      </>
    );
  return (
    <>
      <Shell>{body}</Shell>
      <Toaster theme={mode} position="bottom-center" toastOptions={{ classNames: { toast: "toast" } }} />
    </>
  );
}

function AuthNotFound() {
  return (
    <div className="mx-auto mt-12 grid max-w-sm gap-2 text-center">
      <h1 className="text-xl font-semibold tracking-tight">页面不存在</h1>
      <p className="text-sm text-muted-foreground">链接可能已失效。<Link to="/" className="link">返回首页</Link></p>
    </div>
  );
}

// 减少动态：animate-ui 默认只去位移、仍保留淡入淡出；按设计规范 §5 时长归零，这里把它的动效节奏压到 1%（近乎瞬时，弹簧同比加速）。
// ponytail: 只在加载时读一次系统设置，运行中切换需刷新页面
// motion 自己的组件（动态流、操作条、结果条）同样处理：减少动态时默认过渡时长归零，各组件另外跳过入场（ui.tsx REDUCED）
function Root() {
  return (
    <AnimateUIProvider tempo={REDUCED ? 0.01 : 1} reducedMotion="user">
      <MotionConfig reducedMotion="user" transition={REDUCED ? { duration: 0 } : undefined}>
        <SessionProvider><App /></SessionProvider>
      </MotionConfig>
    </AnimateUIProvider>
  );
}
createRoot(document.getElementById("root")!).render(<StrictMode><Root /></StrictMode>);
