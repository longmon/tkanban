import { lazy, StrictMode, Suspense, useEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/onest";
import { AnimateUIProvider } from "@animate-ui/react/provider";
import { MotionConfig } from "motion/react";
import "./index.css";
import { Link, match, navigate, useLocation } from "./router";
import { Shell } from "./shell";
import { routeTitle, useBaseTitle } from "./title";
import { Loading, Page, REDUCED, SessionProvider, setCurrentOrg, useSession, useTheme } from "./ui";
import { Toaster } from "@/components/ui/sonner";
import { ForceChangePassword, ForgotPassword, Login, Register, ResetPassword, VerifyEmail } from "./pages/auth";
import { AcceptInvite } from "./pages/invite";
import { OrgsPage } from "./pages/home";
import { GroupPage, OrgPage } from "./pages/org";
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
const KbPage = lazy(() => import("./pages/kb").then((m) => ({ default: m.KbPage })));
const KbView = lazy(() => import("./pages/kb").then((m) => ({ default: m.KbView })));
const KbAdd = lazy(() => import("./pages/kb-add").then((m) => ({ default: m.KbAdd })));
// 管理端与安装说明不在首屏：按路由拆包。org / settings / results / links / home 被外壳、看板、详情页静态引用，拆不出去，保持直接导入
const AdminPage = lazy(() => import("./pages/admin").then((m) => ({ default: m.AdminPage })));
const AdminUserPage = lazy(() => import("./pages/admin").then((m) => ({ default: m.AdminUserPage })));
const InstallPage = lazy(() => import("./pages/install").then((m) => ({ default: m.InstallPage })));
const lazyPage = (n: ReactNode) => <Suspense fallback={<Page><Loading /></Page>}>{n}</Suspense>;

type Route = [pattern: string, render: (p: Record<string, string>) => ReactNode, auth: boolean];
const routes: Route[] = [
  ["/", () => <Workbench />, true],
  ["/board", () => <Board />, true],
  ["/stories", () => lazyPage(<StoriesPage />), true],
  ["/stats", () => lazyPage(<StatsPage />), true],
  ["/kb", () => lazyPage(<KbPage />), true],
  ["/kb/new", () => lazyPage(<KbAdd />), true],
  ["/kb/:id", (p) => lazyPage(<KbView id={p.id} />), true],
  ["/orgs", () => <OrgsPage />, true],
  ["/login", () => <Login />, false],
  ["/register", () => <Register />, false],
  ["/verify-email", () => <VerifyEmail />, false],
  ["/forgot-password", () => <ForgotPassword />, false],
  ["/reset-password", () => <ResetPassword />, false],
  ["/invite/:token", (p) => <AcceptInvite token={p.token} />, false],
  ["/o/:orgSlug", (p) => <OrgPage slug={p.orgSlug} />, true],
  ["/o/:orgSlug/p/:projectSlug", (p) => <LegacyProject orgSlug={p.orgSlug} projectSlug={p.projectSlug} />, true],
  ["/o/:orgSlug/groups/:groupId", (p) => <GroupPage orgSlug={p.orgSlug} groupId={p.groupId} />, true],
  ["/admin", () => lazyPage(<AdminPage />), true],
  ["/admin/users/:id", (p) => lazyPage(<AdminUserPage id={p.id} />), true],
  ["/pages/:id", (p) => <PageViewRoute id={p.id} />, false],
  ["/stories/new", () => reqEdit(), true],
  ["/stories/:id/edit", (p) => reqEdit(p.id), true],
  ["/projects/:pid/bugs/new", (p) => lazyPage(<BugEdit projectId={p.pid} />), true],
  ["/bugs", () => lazyPage(<BugsPage />), true],
  ["/bugs/new", () => lazyPage(<BugEdit />), true],
  ["/bugs/:id", (p) => <LegacyBug id={p.id} />, true],
  ["/bugs/:id/edit", (p) => lazyPage(<BugEdit id={p.id} />), true],
  ["/pages/:id/results", (p) => <ResultsPage id={p.id} />, true],
  ["/pages/:id/links", (p) => <LinksPage id={p.id} />, true],
  ["/s/:token", (p) => <ShareViewRoute token={p.token} />, false],
  ["/settings/tokens", () => <TokenSettings />, true],
  ["/settings/account", () => <AccountSettings />, true],
  ["/settings/im", () => <ImSettings />, true],
  ["/install", () => lazyPage(<InstallPage />), true],
];

/** 旧 Bug 链接替换当前历史记录，统一在事项详情查看。 */
function LegacyBug({ id }: { id: string }) {
  useEffect(() => navigate(`/pages/${id}`, true), [id]);
  return <Page><Loading /></Page>;
}

/** 旧项目地址 /o/:org/p/:project[?tab=] → 新的四模块地址（组织、项目变成 ?org=&project= 筛选）：
 *  无 tab → 项目主页 /?project=；pages → /board；stories → /stories；bugs → /bugs；members / settings → 项目主页对应分段 */
const LEGACY_TAB: Record<string, [string, string]> = {
  pages: ["/board", ""], stories: ["/stories", ""], bugs: ["/bugs", ""], members: ["/", "&tab=members"], settings: ["/", "&tab=settings"],
};
function LegacyProject({ orgSlug, projectSlug }: { orgSlug: string; projectSlug: string }) {
  const { me } = useSession();
  // 进来时就算好目标（StrictMode 下 effect 会跑两次，第二次时地址已经变了）
  const [to] = useState(() => {
    const [path, extra] = LEGACY_TAB[new URLSearchParams(location.search).get("tab") ?? ""] ?? ["/", ""];
    return `${path}?org=${encodeURIComponent(orgSlug)}&project=${encodeURIComponent(projectSlug)}${extra}`;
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
  for (const [pattern, render, auth] of routes) {
    const p = match(pattern, path);
    if (p) {
      found = true;
      // 路由切换时内容区淡入一次（key 变化才重新挂载）
      body = <div key={path} className="page-enter">{auth ? <RequireAuth>{render(p)}</RequireAuth> : render(p)}</div>;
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
