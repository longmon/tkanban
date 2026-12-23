// 灵动空间外壳：脱框悬浮磨砂侧岛（studio-island）+ 无顶栏通顶呼吸舞台；
// 宽屏支持 Zen 灵动收折（w-[244px] ⇄ w-[68px]，状态持久化 tk:island-collapsed），
// 内部采用 Double-Bezel 项目胶囊、Button-in-Button 旋转新建胶囊、motion 物理弹簧磁吸滑块、6px 呼吸圆点目录与三联微图标底栏；
// < 1024px = 半透明悬浮毛玻璃顶栏 + 抽屉导航 + 脱离底边的悬浮灵动胶囊岛（TabBar）。
import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  BookOpenText, Building2, ChartColumn, Check, ChevronDown, CirclePlus, Download, FilePlus,
  FileText, FolderKanban, Home, KeyRound, LayoutGrid, LogOut, Menu, MessageSquareText, Moon,
  PanelLeftClose, PanelLeftOpen, Plus, Search, Settings, ShieldCheck, Star, Sun, UserPlus, UserRound,
  Users, X,
} from "lucide-react";
import { LayoutGroup, motion } from "motion/react";
import { Dialog as DialogPrimitive } from "radix-ui";
import { Button } from "@/components/ui/button";
import { CommandDialog, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList, CommandShortcut } from "@/components/ui/command";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { get, post, qs } from "./api";
import { BrandMark } from "./components/brand-logo";
import { feedPath, useFeed } from "./lib/feed-store";
import { ensureFavoritesLoaded, resetFavorites, useFavoritesCount } from "./lib/favorites-store";
import { useSummary } from "./lib/summary";
import {
  bugNewHref, DOC_SUBCATEGORIES, FAVORITES_PATH, getRememberedProject, KB_PATH, kbHref, kbNewHref, MODULES,
  moduleHref, orgHref, orgManageHref, pageHref, parseRouteScope, projectHref, rememberProject, STATS_PATH,
  storyNewHref, useModule, useOrg, useScope, useStay, type DocKind, type ModuleKey, type ParsedRouteScope,
  type RouteSection,
} from "./nav";
import { isAdmin, NewProjectDialog } from "./pages/org";
import { AgentOnboarding, TKANBAN_REPO } from "./pages/settings";
import { Link, navigate, useLocation, useQuery } from "./router";
import { loginName, type MyProject, type Page, type Paged } from "./types";
import {
  AuthCard, FormDialog, Loading, REDUCED, ROLE_LABEL, resetMyProjects, setCurrentOrg, toast, toneOf,
  useActiveProject, useMyProjects, useSession, useTheme,
} from "./ui";

const IS_MAC = /Mac|iPhone|iPad/.test(navigator.platform);
const KNOWN_TONES = new Set(["report", "arch", "flow", "book", "api", "vote", "form", "task", "aikb"]);
const ISLAND_COLLAPSED_KEY = "tk:island-collapsed";
const ENTITY_SECTIONS = new Set<RouteSection>(["page", "page_results", "page_links", "story_edit", "bug_edit", "kb_detail"]);

function readIslandCollapsed(): boolean {
  try {
    const v = localStorage.getItem(ISLAND_COLLAPSED_KEY);
    return v === "1" || v === "true";
  } catch {
    return false;
  }
}

function writeIslandCollapsed(collapsed: boolean): void {
  try {
    localStorage.setItem(ISLAND_COLLAPSED_KEY, collapsed ? "1" : "0");
  } catch { /* 隐私模式下静默忽略 */ }
}

/** 与 board.tsx 同源的文档小类归属算法 */
function kindOf(p: Page): DocKind {
  if (p.closed_at) return "closed";
  const t = toneOf(p.page_type, p.category);
  return t === "flow" || t === "arch" ? "diagram" : t;
}

/** 统一解析当前生效项目：URL ?project= → 详情页 useActiveProject() → 工作区记忆项目（或首个项目） */
function useEffectiveProject() {
  const org = useOrg();
  const { project, projects, slug, status } = useScope();
  const activeId = useActiveProject();
  const activeProj = activeId ? projects.find((p) => p.id === activeId) : undefined;
  const effectiveProject = project ?? activeProj ?? getRememberedProject(org?.id, projects);
  return { org, project, projects, slug, status, activeProj, effectiveProject };
}

/** 切换项目时的目标路由：在工作区大厅、工作区管理、群组或收藏/全局页时直达该项目文档墙，否则留在当前模块/文档小类 */
function projectSwitchHref(
  route: ParsedRouteScope,
  currentProject: MyProject | undefined,
  target: MyProject,
  stay: [string, string],
) {
  const inLobbyOrOrg =
    route.section === "lobby" ||
    route.section === "manage" ||
    route.section === "group" ||
    route.section === "favorites" ||
    route.section === "orgs" ||
    route.section === "system" ||
    (route.section === "root" && !currentProject);
  return inLobbyOrOrg ? moduleHref("/board", target, "", target.org) : moduleHref(stay[0], target, stay[1], target.org);
}

/** 发布项目文档（MCP 接入）弹窗 */
function PublishDocDialog({ onClose }: { onClose: () => void }) {
  return (
    <FormDialog wide onClose={onClose} title="发布项目文档" desc="报告、投票、流程图、知识文档、任务树、接口文档都由你的 AI agent 通过 MCP 发布到当前项目。">
      <AgentOnboarding title="接入 agent" />
    </FormDialog>
  );
}

/** 解析当前激活的文档小类（仅在文档列表页生效） */
function useActiveDocKind(section: RouteSection): DocKind | null {
  const qKind = useQuery("kind");
  if (section !== "board") return null;
  if (qKind && DOC_SUBCATEGORIES.some((s) => s.kind === qKind)) return qKind as DocKind;
  return "all";
}

/** 命令栏、头像菜单共用的动作 */
export function useShellActions() {
  const { setMe } = useSession();
  const theme = useTheme();
  const { org, project, effectiveProject } = useEffectiveProject();
  const targetProject = project ?? effectiveProject;
  return {
    org,
    toggleTheme: () => theme.setMode(theme.mode === "dark" ? "light" : "dark"),
    dark: theme.mode === "dark",
    // 在项目上下文时邀请进项目（成员与权限 Tab），否则邀请进当前工作区
    invite: () => navigate(targetProject && org ? projectHref(org.slug, targetProject.slug, "tab=members") : org ? orgManageHref(org.slug, "invites") : "/orgs"),
    orgSettings: () => navigate(org ? orgManageHref(org.slug, "settings") : "/orgs"),
    logout: async () => {
      await post("/auth/logout").catch(() => {});
      resetMyProjects();
      resetFavorites();
      setMe(null);
      navigate("/login");
    },
  };
}

function useNewItemActions() {
  const org = useOrg();
  const mine = useMyProjects();
  const { project, projects: scopeProjects } = useScope();
  const activeId = useActiveProject();
  const orgProjects = org ? scopeProjects.filter((p) => p.org.id === org.id) : scopeProjects;
  const cur = (project && (!org || project.org.id === org.id) ? project : undefined)
    ?? orgProjects.find((p) => p.id === activeId);
  const defaultStoryProj = cur?.can_publish ? cur : orgProjects.find((p) => p.can_publish);
  const defaultBugProj = cur ?? getRememberedProject(org?.id, orgProjects);
  const storyHref = storyNewHref(defaultStoryProj?.org.slug ?? org?.slug, defaultStoryProj?.slug);
  const bugHref = bugNewHref(defaultBugProj?.org.slug ?? org?.slug, defaultBugProj?.slug);

  const ensureHasProject = () => {
    if (mine.data && orgProjects.length === 0) {
      toast.err("当前工作区还没有项目，请先创建项目");
      return false;
    }
    return true;
  };

  const createStory = () => {
    if (!ensureHasProject()) return;
    if (mine.data && !orgProjects.some((p) => p.can_publish)) {
      toast.err("你在当前工作区的项目中没有创建需求的权限（需要项目编辑及以上角色）");
      return;
    }
    navigate(storyHref);
  };

  const createBug = () => {
    if (!ensureHasProject()) return;
    navigate(bugHref);
  };

  const canOpenPublish = () => ensureHasProject();

  return { createStory, createBug, canOpenPublish };
}

export function CommandBar({ open, setOpen }: { open: boolean; setOpen: (v: boolean) => void }) {
  const act = useShellActions();
  const { createStory, createBug, canOpenPublish } = useNewItemActions();
  // 只搜当前工作区（选了项目时只搜该项目）；项目列表也只列当前工作区的
  const { org, project: scoped, projects: orgProjects, effectiveProject } = useEffectiveProject();
  const [q, setQ] = useState("");
  const [pages, setPages] = useState<Page[]>([]);
  const [publishOpen, setPublishOpen] = useState(false);
  const seq = useRef(0);
  // 页面：后端按标题模糊搜索（q ≤ 100 字），空输入时给最近 8 个；200ms 防抖，只认最后一次请求
  useEffect(() => {
    if (!open || !org) return setPages([]);
    const n = ++seq.current;
    const t = setTimeout(() => {
      get<Paged<Page>>(`/pages${qs({ q: q.trim().slice(0, 100), org_id: org.id, project_id: scoped?.id, limit: 8 })}`).then((r) => n === seq.current && setPages(r.items), () => {});
    }, q ? 200 : 0);
    return () => clearTimeout(t);
  }, [q, open, org, scoped?.id]);
  useEffect(() => void (!open && setQ("")), [open]);
  const run = (fn: () => void) => () => (setOpen(false), fn());
  const projName = (id: string) => orgProjects.find((p) => p.id === id);
  return (
    <>
      <CommandDialog open={open} onOpenChange={setOpen}>
        <CommandInput placeholder="搜索项目、页面，或输入操作" value={q} onValueChange={setQ} />
        <CommandList>
          <CommandEmpty>没有匹配的结果</CommandEmpty>
          {pages.length > 0 && (
            <CommandGroup heading="页面">
              {pages.map((p) => {
                const pr = projName(p.project_id);
                const targetHref = pageHref(p.org_slug ?? org?.slug, p.project_slug ?? pr?.slug, p.id);
                return (
                  <CommandItem key={p.id} value={`page:${p.id}`} keywords={[p.title]} onSelect={run(() => navigate(targetHref))}>
                    <FileText />
                    <span className="truncate">{p.title}</span>
                    {pr && <CommandShortcut className="truncate">{pr.name}</CommandShortcut>}
                  </CommandItem>
                );
              })}
            </CommandGroup>
          )}
          {!!orgProjects.length && (
            <CommandGroup heading="项目">
              {orgProjects.map((p) => (
                <CommandItem key={p.id} value={`project:${p.id}`} keywords={[p.name, p.slug, p.org.name]} onSelect={run(() => (setCurrentOrg(p.org.id), navigate(moduleHref("/board", p, "", p.org))))}>
                  <FolderKanban />
                  <span className="truncate">{p.name}</span>
                  <CommandShortcut className="truncate">{p.org.name}</CommandShortcut>
                </CommandItem>
              ))}
            </CommandGroup>
          )}
          <CommandGroup heading="知识与文档直达">
            <CommandItem
              keywords={["工作区", "项目大厅", "首页", "workspace", "lobby"]}
              onSelect={run(() => navigate(org ? orgHref(org.slug) : "/"))}
            >
              <Home />工作区项目大厅
            </CommandItem>
            <CommandItem
              keywords={["收藏", "我的收藏", "星标", "favorites", "star"]}
              onSelect={run(() => navigate(moduleHref(FAVORITES_PATH, effectiveProject, "", org)))}
            >
              <Star />我的收藏
            </CommandItem>
            <CommandItem
              keywords={["知识库", "知识", "经验", "大白话", "kb", "ai"]}
              onSelect={run(() => navigate(moduleHref(KB_PATH, effectiveProject, "", org)))}
            >
              <BookOpenText />AI 提炼知识库
            </CommandItem>
            {DOC_SUBCATEGORIES.filter((s) => s.kind !== "closed").map((s) => (
              <CommandItem
                key={s.kind}
                value={`doc-kind:${s.kind}`}
                keywords={[s.label, s.short, s.desc, s.kind, "文档", "报告", "架构", "接口", "投票"]}
                onSelect={run(() => navigate(moduleHref("/board", effectiveProject, s.kind === "all" ? "" : `kind=${s.kind}`, org)))}
              >
                <ToneSwatch tone={s.tone} kind={s.kind} />
                <span>{s.label}</span>
                {effectiveProject && <CommandShortcut className="truncate">{effectiveProject.name}</CommandShortcut>}
              </CommandItem>
            ))}
          </CommandGroup>
          <CommandGroup heading="操作">
            <CommandItem keywords={["发布", "文档", "页面", "mcp", "agent"]} onSelect={run(() => canOpenPublish() && setPublishOpen(true))}>
              <ModuleMark k={1} className="size-4 rounded-[4px] text-[10px]" />发布项目文档
            </CommandItem>
            <CommandItem keywords={["事项", "需求", "story", "新建"]} onSelect={run(createStory)}><FilePlus />新建需求</CommandItem>
            <CommandItem keywords={["bug", "反馈", "提交", "新建"]} onSelect={run(createBug)}><CirclePlus />提交 Bug</CommandItem>
            <CommandItem keywords={["需求管理", "stories"]} onSelect={run(() => navigate(moduleHref("/stories", effectiveProject, "", org)))}><ModuleMark k={2} className="size-4 rounded-[4px] text-[10px]" />需求管理</CommandItem>
            <CommandItem keywords={["bug", "缺陷", "反馈"]} onSelect={run(() => navigate(moduleHref("/bugs", effectiveProject, "", org)))}><ModuleMark k={3} className="size-4 rounded-[4px] text-[10px]" />BUG 与反馈</CommandItem>
            <CommandItem keywords={["统计", "数据", "报表", "stats"]} onSelect={run(() => navigate(moduleHref(STATS_PATH, effectiveProject, "", org)))}><ChartColumn />数据统计</CommandItem>
            <CommandItem keywords={["令牌", "token", "agent", "mcp"]} onSelect={run(() => navigate("/settings/tokens"))}><KeyRound />新建令牌</CommandItem>
            <CommandItem keywords={["安装", "下载", "接入", "tkanban", "mcp", "install"]} onSelect={run(() => navigate("/install"))}><Download />接入与安装</CommandItem>
            <CommandItem keywords={["邀请", "成员", "invite"]} onSelect={run(act.invite)}><UserPlus />邀请成员</CommandItem>
            <CommandItem keywords={["工作区", "组织", "设置"]} onSelect={run(act.orgSettings)}><Settings />工作区设置</CommandItem>
            <CommandItem keywords={["工作区", "组织", "创建", "org"]} onSelect={run(() => navigate("/orgs"))}><Building2 />全部工作区</CommandItem>
            <CommandItem keywords={["账号", "密码", "设置"]} onSelect={run(() => navigate("/settings/account"))}><UserRound />账号设置</CommandItem>
            <CommandItem keywords={["企业微信", "飞书", "机器人", "绑定", "im"]} onSelect={run(() => navigate("/settings/im"))}><MessageSquareText />IM 绑定</CommandItem>
            <CommandItem keywords={["主题", "暗色", "亮色", "theme"]} onSelect={run(act.toggleTheme)}>{act.dark ? <Sun /> : <Moon />}切换主题</CommandItem>
            <CommandItem keywords={["退出", "登出", "logout"]} onSelect={run(act.logout)}><LogOut />退出登录</CommandItem>
          </CommandGroup>
        </CommandList>
      </CommandDialog>
      {publishOpen && <PublishDocDialog onClose={() => setPublishOpen(false)} />}
    </>
  );
}

/** 项目小方点颜色：按顺序取类型色 */
const DOT_VARS = ["--t-vote", "--t-book", "--t-flow", "--t-form", "--t-report", "--t-arch"];
export const DOT = (i: number) => `var(${DOT_VARS[i % DOT_VARS.length]})`;

/** 模块编号方块：0–3，各模块一种类型色；选中时实色主色 */
export function ModuleMark({ k, on, className }: { k: ModuleKey; on?: boolean; className?: string }) {
  return (
    <span
      aria-hidden="true"
      data-tone={MODULES[k].tone}
      className={cn(
        "clay-tile grid size-[22px] shrink-0 place-items-center rounded-[7px] text-[12px] font-bold tabular-nums transition-colors",
        on ? "bg-primary text-primary-foreground" : "bg-tone-f text-tone-ink",
        className,
      )}
    >
      {k}
    </span>
  );
}

/** 低饱和印刷色几何色块（CommandBar 使用） */
function ToneSwatch({ tone, kind }: { tone: string; kind?: DocKind }) {
  const isNeutralKind = kind === "all" || kind === "closed";
  const hasTone = !isNeutralKind && KNOWN_TONES.has(tone);
  return (
    <span
      aria-hidden="true"
      data-tone={hasTone ? tone : undefined}
      className={cn(
        "clay-tile size-2.5 shrink-0 rounded-[3px]",
        hasTone ? "bg-tone" : kind === "all" ? "bg-primary" : "bg-muted-foreground/50",
      )}
    />
  );
}

/** 8+1 文档目录 6px 呼吸圆点 */
function BreathingDot({ tone, kind, active }: { tone: string; kind?: DocKind; active: boolean }) {
  const isAll = kind === "all";
  const isClosed = kind === "closed";
  const hasTone = !isAll && !isClosed && KNOWN_TONES.has(tone);
  return (
    <span
      aria-hidden="true"
      data-tone={hasTone ? tone : undefined}
      className={cn(
        "shrink-0 rounded-full transition-all",
        active ? "size-2 opacity-100 ring-4" : "size-1.5 opacity-65 group-hover:scale-125 group-hover:opacity-100",
        isAll
          ? cn("bg-primary", active && "ring-primary/15")
          : isClosed
            ? cn("bg-muted-foreground/65", active && "ring-muted-foreground/15")
            : cn("bg-tone", active && "ring-tone/15"),
      )}
    />
  );
}

/** 物理弹簧磁吸选中滑块 */
function ActiveNavPill({ layoutId }: { layoutId: string }) {
  const cls =
    "pointer-events-none absolute inset-0 -z-10 rounded-[12px] bg-card shadow-[0_2px_10px_-2px_rgb(74_92_240/0.14),0_0_0_1px_rgb(74_92_240/0.12)] dark:bg-card/95 dark:shadow-[0_2px_12px_-2px_rgb(0_0_0/0.35),0_0_0_1px_rgb(139_155_255/0.22)]";
  if (REDUCED) return <span aria-hidden="true" className={cls} />;
  return (
    <motion.span
      aria-hidden="true"
      layoutId={layoutId}
      transition={{ type: "spring", stiffness: 400, damping: 32 }}
      className={cls}
    />
  );
}

const Badge = ({ n, hot }: { n: number; hot?: boolean }) =>
  hot
    ? <span className="clay-tile rounded-full bg-coral px-[7px] text-[11.5px] leading-[18px] font-semibold text-white dark:text-primary-foreground tabular-nums">{n}</span>
    : <span className="text-[11.5px] text-faint/80 tabular-nums">{n}</span>;

/** 计算当前项目的支柱计数（文档、需求、Bug、待办） */
function useProjectCounts(orgId: string | undefined, projectId: string | undefined) {
  const sum = useSummary(orgId);
  if (!sum) return { ready: false, todo: 0, pages: undefined as number | undefined, stories: 0, storiesHot: false, bugs: 0, bugsHot: false };
  const b = projectId ? sum.by_project[projectId] : undefined;
  if (projectId && !b) return { ready: false, todo: 0, pages: undefined as number | undefined, stories: 0, storiesHot: false, bugs: 0, bugsHot: false };
  const todo = b ? b.todo : sum.todo.total;
  const pages = b ? b.pages : sum.board.pages;
  const storyTodo = b ? b.stories_todo : sum.stories.todo;
  const storyOpen = b ? b.stories_open : sum.stories.open;
  const bugs = b ? b.bugs_open : sum.bugs.open;
  const critical = b ? b.bugs_critical : sum.bugs.critical;
  return {
    ready: true,
    todo,
    pages,
    stories: storyTodo > 0 ? storyTodo : storyOpen,
    storiesHot: storyTodo > 0,
    bugs,
    bugsHot: critical > 0,
  };
}

/** 岛舱头部：无外框工作区切换器（展开时文字 + 箭头；收起时 BrandMark 触发） */
function OrgSwitcher({ collapsed }: { collapsed?: boolean }) {
  const { me } = useSession();
  const act = useShellActions();
  const loc = useLocation();
  const [pathname, search = ""] = loc.split("?");
  const inManage = parseRouteScope(pathname, search).section === "manage";
  const orgs = me?.orgs ?? [];
  const o = act.org;

  if (!orgs.length) {
    if (collapsed) {
      return (
        <Tooltip>
          <TooltipTrigger asChild>
            <Link
              to="/"
              aria-label="Team Kanban 首页"
              className="grid size-10 place-items-center rounded-[14px] outline-none transition-transform hover:scale-[1.04] focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <BrandMark className="size-8" />
            </Link>
          </TooltipTrigger>
          <TooltipContent side="right">Team Kanban</TooltipContent>
        </Tooltip>
      );
    }
    return (
      <Link
        to="/"
        aria-label="Team Kanban 首页"
        className="flex min-w-0 flex-1 items-center gap-2 rounded-full px-1 py-0.5 text-[15px] font-semibold tracking-[-0.01em] text-foreground outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80"
      >
        <BrandMark className="size-7" />
        <span className="truncate">Team Kanban</span>
      </Link>
    );
  }

  return (
    <DropdownMenu>
      {collapsed ? (
        <Tooltip>
          <TooltipTrigger asChild>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                aria-label="切换工作区"
                className="grid size-10 place-items-center rounded-[14px] outline-none transition-colors hover:bg-[var(--primary-soft)] focus-visible:ring-[3px] focus-visible:ring-ring/80"
              >
                <BrandMark className="size-8" />
              </button>
            </DropdownMenuTrigger>
          </TooltipTrigger>
          <TooltipContent side="right">{o ? `${o.name} · ${ROLE_LABEL[o.my_role]}` : "切换工作区"}</TooltipContent>
        </Tooltip>
      ) : (
        <div className="flex min-w-0 flex-1 items-center gap-1.5">
          <Link
            to={o ? orgHref(o.slug) : "/"}
            aria-label="Team Kanban 首页"
            className="shrink-0 rounded-[9px] outline-none transition-transform hover:scale-[1.04] focus-visible:ring-[3px] focus-visible:ring-ring/80"
          >
            <BrandMark className="size-7" />
          </Link>
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              aria-label="切换工作区"
              className="group flex min-w-0 flex-1 items-center gap-1 rounded-full px-2 py-1 text-left text-[15px] font-semibold tracking-[-0.015em] text-foreground outline-none transition-colors hover:bg-[var(--primary-soft)] focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <span className="truncate">{o?.name ?? "选择工作区"}</span>
              <ChevronDown className="size-3.5 shrink-0 text-faint transition-transform duration-200 group-data-[state=open]:rotate-180" />
            </button>
          </DropdownMenuTrigger>
        </div>
      )}
      <DropdownMenuContent align="start" side={collapsed ? "right" : "bottom"} className="w-56">
        <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">切换工作区</DropdownMenuLabel>
        {orgs.map((x) => (
          <DropdownMenuItem key={x.id} onSelect={() => (setCurrentOrg(x.id), navigate(orgHref(x.slug)))}>
            <Building2 /><span className="flex-1 truncate">{x.name}</span>
            {x.id === o?.id && <Check className="text-primary" />}
          </DropdownMenuItem>
        ))}
        <DropdownMenuSeparator />
        {o && (
          <DropdownMenuItem onSelect={() => navigate(orgManageHref(o.slug))}>
            <Settings /><span className="flex-1">管理工作区</span>
            {inManage && <Check className="text-primary" />}
          </DropdownMenuItem>
        )}
        <DropdownMenuItem onSelect={() => navigate("/orgs")}><FolderKanban />全部工作区 / 新建</DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Double-Bezel 项目切换胶囊 */
function ProjectContextCard({
  org,
  project,
  projects,
  effectiveProject,
  route,
  tabParam,
  collapsed,
  onCreateProject,
}: {
  org: NonNullable<ReturnType<typeof useOrg>>;
  project: MyProject | undefined;
  projects: MyProject[];
  effectiveProject: MyProject | undefined;
  route: ParsedRouteScope;
  tabParam: string | null;
  collapsed?: boolean;
  onCreateProject: () => void;
}) {
  const stay = useStay();
  const inWorkspaceLobby = route.section === "lobby" || (route.section === "root" && !project);
  const inOrgMembers = route.section === "manage" && tabParam === "members";
  const effIdx = effectiveProject ? projects.findIndex((p) => p.id === effectiveProject.id) : -1;

  if (projects.length === 0) {
    if (collapsed) {
      return isAdmin(org) ? (
        <Tooltip>
          <TooltipTrigger asChild>
            <button
              type="button"
              aria-label="创建首个项目"
              onClick={onCreateProject}
              className="grid size-9 place-items-center rounded-full border border-dashed border-border text-muted-foreground outline-none transition-colors hover:border-primary/45 hover:bg-card/80 hover:text-primary focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <FolderKanban className="size-4" />
            </button>
          </TooltipTrigger>
          <TooltipContent side="right">创建首个项目</TooltipContent>
        </Tooltip>
      ) : null;
    }
    return (
      <div className="mt-2.5 rounded-[16px] bg-black/[0.03] p-1 ring-1 ring-black/[0.04] dark:bg-white/[0.04] dark:ring-white/[0.05]">
        <div className="rounded-[12px] bg-card/90 p-3 shadow-2xs">
          <p className="text-[12.5px] font-semibold text-foreground">当前工作区暂无项目</p>
          <p className="mt-0.5 text-[11.5px] leading-relaxed text-muted-foreground">
            {isAdmin(org) ? "创建首个项目后即可发布文档、管理需求与跟踪缺陷。" : "请联系工作区管理员创建项目或将你加入项目。"}
          </p>
          {isAdmin(org) && (
            <button
              type="button"
              onClick={onCreateProject}
              className="mt-2.5 flex h-8 w-full cursor-pointer items-center justify-center gap-1.5 rounded-full bg-primary px-3 text-[12px] font-semibold text-primary-foreground shadow-primary outline-none transition-all hover:brightness-105 active:scale-[0.98] focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <Plus className="size-3.5" />
              <span>创建首个项目</span>
            </button>
          )}
        </div>
      </div>
    );
  }

  const menuContent = (
    <DropdownMenuContent align="start" side={collapsed ? "right" : "bottom"} className="w-60">
      <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">切换工作区项目</DropdownMenuLabel>
      {projects.map((p, i) => (
        <DropdownMenuItem
          key={p.id}
          onSelect={() => navigate(projectSwitchHref(route, project, p, stay))}
        >
          <i aria-hidden="true" className="size-2 shrink-0 rounded-full" style={{ background: DOT(i) }} />
          <span className="flex-1 truncate">{p.name}</span>
          {p.via_org && <ViaOrg />}
          {!inWorkspaceLobby && effectiveProject?.id === p.id && <Check className="size-4 shrink-0 text-primary" />}
        </DropdownMenuItem>
      ))}
      <DropdownMenuSeparator />
      <DropdownMenuItem onSelect={() => navigate(orgHref(org.slug))}>
        <Home className="size-4" />
        <span className="flex-1">工作区项目大厅</span>
        {inWorkspaceLobby && <Check className="size-4 shrink-0 text-primary" />}
      </DropdownMenuItem>
      <DropdownMenuItem onSelect={() => navigate(orgManageHref(org.slug, "members"))}>
        <Users className="size-4" />
        <span className="flex-1">工作区成员与权限</span>
        {inOrgMembers && <Check className="size-4 shrink-0 text-primary" />}
      </DropdownMenuItem>
      {isAdmin(org) && (
        <>
          <DropdownMenuSeparator />
          <DropdownMenuItem onSelect={onCreateProject}>
            <Plus className="size-4" />
            <span>新建项目</span>
          </DropdownMenuItem>
        </>
      )}
    </DropdownMenuContent>
  );

  if (collapsed) {
    return (
      <div className="rounded-full bg-black/[0.03] p-1 ring-1 ring-black/[0.04] dark:bg-white/[0.04] dark:ring-white/[0.05]">
        <DropdownMenu>
          <Tooltip>
            <TooltipTrigger asChild>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  aria-label="切换当前项目"
                  className="grid size-8 place-items-center rounded-full bg-card/90 shadow-2xs outline-none transition-colors hover:bg-card focus-visible:ring-[3px] focus-visible:ring-ring/80"
                >
                  <i
                    aria-hidden="true"
                    className={cn(
                      "size-2.5 rounded-full transition-transform",
                      inWorkspaceLobby || effIdx < 0 ? "bg-input" : "ring-[3px] ring-black/[0.05] dark:ring-white/[0.08]",
                    )}
                    style={!inWorkspaceLobby && effIdx >= 0 ? { background: DOT(effIdx) } : undefined}
                  />
                </button>
              </DropdownMenuTrigger>
            </TooltipTrigger>
            <TooltipContent side="right">
              {inWorkspaceLobby ? "工作区项目大厅" : `项目 · ${effectiveProject?.name ?? "选择项目"}`}
            </TooltipContent>
          </Tooltip>
          {menuContent}
        </DropdownMenu>
      </div>
    );
  }

  return (
    <div className="mt-2.5 flex items-center gap-1 rounded-[16px] bg-black/[0.03] p-1 ring-1 ring-black/[0.04] dark:bg-white/[0.04] dark:ring-white/[0.05]">
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label="切换当前项目"
            className="group flex min-w-0 flex-1 items-center gap-2 rounded-[12px] bg-card/90 px-3 py-2 text-left shadow-2xs outline-none transition-colors hover:bg-card focus-visible:ring-[3px] focus-visible:ring-ring/80"
          >
            <i
              aria-hidden="true"
              className={cn(
                "size-[7px] shrink-0 rounded-full transition-transform",
                inWorkspaceLobby || effIdx < 0 ? "bg-input" : "ring-[3px] ring-black/[0.04] dark:ring-white/[0.06]",
              )}
              style={!inWorkspaceLobby && effIdx >= 0 ? { background: DOT(effIdx) } : undefined}
            />
            <span className="min-w-0 flex-1 truncate text-[13px] font-semibold text-foreground">
              {inWorkspaceLobby ? "工作区项目大厅" : (effectiveProject?.name ?? "选择项目")}
            </span>
            <ChevronDown className="size-3.5 shrink-0 text-faint transition-transform duration-200 group-data-[state=open]:rotate-180" />
          </button>
        </DropdownMenuTrigger>
        {menuContent}
      </DropdownMenu>
      {!inWorkspaceLobby && (
        <Tooltip>
          <TooltipTrigger asChild>
            <Link
              to={orgHref(org.slug)}
              aria-label="工作区项目大厅"
              className="grid size-7 shrink-0 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/90 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <Home className="size-3.5" />
            </Link>
          </TooltipTrigger>
          <TooltipContent side="right">工作区项目大厅</TooltipContent>
        </Tooltip>
      )}
    </div>
  );
}

/** 左侧悬浮工作室侧岛内容（桌面侧岛与移动端抽屉共用） */
function SideNav({
  collapsed = false,
  onToggleCollapse,
  onOpenSearch,
  inDrawer = false,
}: {
  collapsed?: boolean;
  onToggleCollapse?: () => void;
  onOpenSearch: () => void;
  inDrawer?: boolean;
}) {
  const { me } = useSession();
  const mod = useModule();
  const loc = useLocation();
  const [pathname, search = ""] = loc.split("?");
  const route = parseRouteScope(pathname, search);
  const tabParam = useQuery("tab");
  const { org, project, projects, effectiveProject } = useEffectiveProject();
  const counts = useProjectCounts(org?.id, effectiveProject?.id);
  const projectSum = useSummary(org?.id, effectiveProject?.id);
  const feed = useFeed(
    org && effectiveProject
      ? feedPath({ orgId: org.id, projectId: effectiveProject.id, board: true, state: "active", sort: "updated_at" })
      : null,
  );
  const activeKind = useActiveDocKind(route.section);
  const isKbActive = route.section === "kb" || route.section === "kb_new" || route.section === "kb_detail";
  const isDocsPillar = mod === 1 && !isKbActive;
  const [docsExpanded, setDocsExpanded] = useState(true);
  const [creating, setCreating] = useState(false);

  // 优先采用服务端全量 board.by_type 真实计数（与顶部总数严格一致），旧后端无 by_type 时回退列表聚合
  const byType = projectSum?.board.by_type;
  const docCounts = useMemo(() => {
    if (byType && projectSum) {
      return {
        all: projectSum.board.pages,
        report: byType.report,
        diagram: byType.diagram,
        book: byType.book,
        api: byType.api,
        vote: byType.vote,
        form: byType.form,
        task: byType.task,
        closed: byType.closed,
      } satisfies Partial<Record<DocKind, number>>;
    }
    const c: Partial<Record<DocKind, number>> = { all: 0 };
    if (!org || !effectiveProject) return c;
    for (const p of feed.items) {
      if (p.org_id !== org.id || p.project_id !== effectiveProject.id || p.page_type === "requirement") continue;
      const k = kindOf(p);
      c[k] = (c[k] ?? 0) + 1;
      if (!p.closed_at) c.all = (c.all ?? 0) + 1;
    }
    return c;
  }, [byType, projectSum, feed.items, org, effectiveProject]);

  const totalDocs = effectiveProject
    ? (projectSum?.board.pages ?? counts.pages ?? (feed.loaded ? (docCounts.all ?? 0) : undefined))
    : undefined;

  const openSubcats = DOC_SUBCATEGORIES.filter((s) => s.kind !== "closed");
  const closedSubcat = DOC_SUBCATEGORIES.find((s) => s.kind === "closed");
  const showClosed = !!closedSubcat && ((docCounts.closed ?? 0) > 0 || activeKind === "closed");
  const renderedSubcats = showClosed && closedSubcat ? [...openSubcats, closedSubcat] : openSubcats;

  const inProjectScope = route.section === "project" || (route.section === "root" && !!project);
  const inProjectOverview = inProjectScope && tabParam !== "members" && tabParam !== "settings";
  const inProjectMembers = inProjectScope && tabParam === "members";
  const inStats = route.section === "stats";
  const isFavorites = route.section === "favorites";
  const favCount = useFavoritesCount();

  const groupId = inDrawer ? "studio-island-drawer" : "studio-island-nav";
  const pillId = inDrawer ? "island-active-pill-drawer" : "island-active-pill";
  const subcatVisibleAndActive = !collapsed && docsExpanded && (activeKind !== null || isKbActive);
  const docsPillarHasPill = (isDocsPillar || isKbActive) && !subcatVisibleAndActive;

  const overviewHref = effectiveProject
    ? projectHref(effectiveProject.org.slug, effectiveProject.slug)
    : org ? orgHref(org.slug) : "/";
  const membersHref = effectiveProject
    ? projectHref(effectiveProject.org.slug, effectiveProject.slug, "tab=members")
    : org ? orgManageHref(org.slug, "members") : "/orgs";
  const statsHref = moduleHref(STATS_PATH, effectiveProject, "", org);
  const footItems = [
    {
      key: "overview",
      href: overviewHref,
      label: "项目概览与待办",
      active: inProjectOverview,
      icon: LayoutGrid,
      todoCount: counts.ready && counts.todo > 0 ? counts.todo : 0,
    },
    {
      key: "members",
      href: membersHref,
      label: "成员与权限",
      active: inProjectMembers,
      icon: Users,
      todoCount: 0,
    },
    {
      key: "stats",
      href: statsHref,
      label: "数据统计",
      active: inStats,
      icon: ChartColumn,
      todoCount: 0,
    },
  ];

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* ① 岛舱头部：轻盈无框顶行 + Double-Bezel 项目胶囊 */}
      <div className={cn("shrink-0", collapsed ? "flex flex-col items-center gap-1.5 px-2 pt-3.5 pb-2" : "px-4 pt-4 pb-2")}>
        {collapsed ? (
          <>
            <OrgSwitcher collapsed />
            {onToggleCollapse && (
              <Tooltip>
                <TooltipTrigger asChild>
                  <button
                    type="button"
                    aria-label="展开侧栏"
                    onClick={onToggleCollapse}
                    className="grid size-8 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/80 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
                  >
                    <PanelLeftOpen className="size-4" />
                  </button>
                </TooltipTrigger>
                <TooltipContent side="right">展开侧栏</TooltipContent>
              </Tooltip>
            )}
            <Tooltip>
              <TooltipTrigger asChild>
                <button
                  type="button"
                  aria-label="搜索页面"
                  aria-keyshortcuts={IS_MAC ? "Meta+K" : "Control+K"}
                  onClick={onOpenSearch}
                  className="grid size-8 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/80 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
                >
                  <Search className="size-4" />
                </button>
              </TooltipTrigger>
              <TooltipContent side="right">搜索 ({IS_MAC ? "⌘K" : "Ctrl K"})</TooltipContent>
            </Tooltip>
          </>
        ) : (
          <div className={cn("flex items-center gap-1", inDrawer && "pr-8")}>
            <OrgSwitcher />
            <Tooltip>
              <TooltipTrigger asChild>
                <button
                  type="button"
                  aria-label="搜索页面"
                  aria-keyshortcuts={IS_MAC ? "Meta+K" : "Control+K"}
                  onClick={onOpenSearch}
                  className="grid size-7 shrink-0 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/80 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
                >
                  <Search className="size-3.5" />
                </button>
              </TooltipTrigger>
              <TooltipContent side="bottom">搜索 ({IS_MAC ? "⌘K" : "Ctrl K"})</TooltipContent>
            </Tooltip>
            {onToggleCollapse && (
              <Tooltip>
                <TooltipTrigger asChild>
                  <button
                    type="button"
                    aria-label="收起侧栏"
                    onClick={onToggleCollapse}
                    className="max-lg:hidden grid size-7 shrink-0 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/80 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
                  >
                    <PanelLeftClose className="size-3.5" />
                  </button>
                </TooltipTrigger>
                <TooltipContent side="bottom">收起侧栏</TooltipContent>
              </Tooltip>
            )}
          </div>
        )}

        {org ? (
          <ProjectContextCard
            org={org}
            project={project}
            projects={projects}
            effectiveProject={effectiveProject}
            route={route}
            tabParam={tabParam}
            collapsed={collapsed}
            onCreateProject={() => setCreating(true)}
          />
        ) : !collapsed ? (
          <div className="mt-2.5 rounded-[16px] bg-black/[0.03] p-1 ring-1 ring-black/[0.04] dark:bg-white/[0.04] dark:ring-white/[0.05]">
            <div className="rounded-[12px] bg-card/90 p-3 shadow-2xs">
              <p className="text-[12.5px] font-semibold text-foreground">暂未加入工作区</p>
              <Button type="button" size="sm" variant="outline" className="mt-2 w-full" asChild>
                <Link to="/orgs">创建或加入工作区</Link>
              </Button>
            </div>
          </div>
        ) : null}
      </div>

      {/* ② 岛舱核心区：Button-in-Button 创作胶囊 + 三大支柱与 8+1 呼吸目录 */}
      <div className={cn("min-h-0 flex-1 overflow-y-auto [scrollbar-width:none]", collapsed ? "px-2 py-2" : "px-3 py-2")}>
        <NewMenu variant={collapsed ? "icon" : "side"} />
        <LayoutGroup id={groupId}>
          <nav aria-label="模块" className={cn("flex flex-col", collapsed ? "items-center gap-1.5" : "gap-1")}>
            {/* 第一支柱：项目文档 */}
            {collapsed ? (
              <Tooltip>
                <TooltipTrigger asChild>
                  <Link
                    to={moduleHref("/board", effectiveProject, "", org)}
                    aria-label="项目文档"
                    aria-current={isDocsPillar ? "page" : undefined}
                    className="relative z-0 grid size-10 place-items-center rounded-[12px] outline-none transition-colors hover:bg-card/55 focus-visible:ring-[3px] focus-visible:ring-ring/80"
                  >
                    {docsPillarHasPill && <ActiveNavPill layoutId={pillId} />}
                    <ModuleMark k={1} on={isDocsPillar || isKbActive} />
                  </Link>
                </TooltipTrigger>
                <TooltipContent side="right">
                  项目文档{totalDocs !== undefined && totalDocs > 0 ? ` (${totalDocs})` : ""}
                </TooltipContent>
              </Tooltip>
            ) : (
              <div>
                <div className="flex items-center gap-0.5">
                  <Link
                    to={moduleHref("/board", effectiveProject, "", org)}
                    aria-current={isDocsPillar ? "page" : undefined}
                    className={cn(
                      "relative z-0 flex min-w-0 flex-1 items-center gap-2.5 rounded-[12px] px-2.5 py-2 text-[13.5px] font-medium outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/80",
                      isDocsPillar || isKbActive
                        ? "font-semibold text-foreground"
                        : "text-muted-foreground hover:bg-card/55 hover:text-foreground",
                    )}
                  >
                    {docsPillarHasPill && <ActiveNavPill layoutId={pillId} />}
                    <ModuleMark k={1} on={isDocsPillar || isKbActive} />
                    <span className="min-w-0 flex-1 truncate">项目文档</span>
                    {totalDocs !== undefined && totalDocs > 0 && (
                      <span className="text-[11.5px] text-faint/80 tabular-nums">{totalDocs}</span>
                    )}
                  </Link>
                  <button
                    type="button"
                    aria-expanded={docsExpanded}
                    aria-label={docsExpanded ? "收起项目文档分类" : "展开项目文档分类"}
                    onClick={() => setDocsExpanded((v) => !v)}
                    className="grid size-7 shrink-0 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/70 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
                  >
                    <ChevronDown className={cn("size-3.5 transition-transform duration-200", !docsExpanded && "-rotate-90")} />
                  </button>
                </div>

                {docsExpanded && (
                  <div className="mt-1 ml-3 flex flex-col gap-0.5 border-l border-border/45 pl-2.5">
                    {renderedSubcats.map((sub) => {
                      const isActive = activeKind === sub.kind;
                      const href = moduleHref("/board", effectiveProject, sub.kind === "all" ? "" : `kind=${encodeURIComponent(sub.kind)}`, org);
                      const n = effectiveProject && (byType || feed.loaded) ? (docCounts[sub.kind] ?? 0) : undefined;
                      return (
                        <Link
                          key={sub.kind}
                          to={href}
                          title={sub.desc}
                          aria-current={isActive ? "page" : undefined}
                          className={cn(
                            "group relative z-0 flex items-center gap-2.5 rounded-[12px] px-2.5 py-1.5 text-[13px] outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/80",
                            isActive
                              ? "font-semibold text-primary"
                              : "text-muted-foreground hover:bg-card/55 hover:text-foreground",
                          )}
                        >
                          {isActive && <ActiveNavPill layoutId={pillId} />}
                          <BreathingDot tone={sub.tone} kind={sub.kind} active={isActive} />
                          <span className="min-w-0 flex-1 truncate">{sub.label}</span>
                          {n !== undefined && n > 0 && (
                            <span className={cn("text-[11.5px] tabular-nums", isActive ? "font-semibold text-primary" : "text-faint/80")}>
                              {n}
                            </span>
                          )}
                        </Link>
                      );
                    })}
                    {/* 第 9 项：AI 提炼知识库 */}
                    <Link
                      to={moduleHref(KB_PATH, effectiveProject, "", org)}
                      aria-current={isKbActive ? "page" : undefined}
                      className={cn(
                        "group relative z-0 flex items-center gap-2.5 rounded-[12px] px-2.5 py-1.5 text-[13px] outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/80",
                        isKbActive
                          ? "font-semibold text-primary"
                          : "text-muted-foreground hover:bg-card/55 hover:text-foreground",
                      )}
                    >
                      {isKbActive && <ActiveNavPill layoutId={pillId} />}
                      <BreathingDot tone="aikb" active={isKbActive} />
                      <span className="min-w-0 flex-1 truncate">AI 提炼知识库</span>
                    </Link>
                  </div>
                )}
              </div>
            )}

            {/* 第二、三支柱：拉开垂直呼吸间距 mt-3 */}
            <div className={cn("flex flex-col", collapsed ? "mt-1.5 items-center gap-1.5" : "mt-3 gap-1")}>
              {collapsed ? (
                <>
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <Link
                        to={moduleHref("/stories", effectiveProject, "", org)}
                        aria-label="需求管理"
                        aria-current={mod === 2 ? "page" : undefined}
                        className="relative z-0 grid size-10 place-items-center rounded-[12px] outline-none transition-colors hover:bg-card/55 focus-visible:ring-[3px] focus-visible:ring-ring/80"
                      >
                        {mod === 2 && <ActiveNavPill layoutId={pillId} />}
                        <ModuleMark k={2} on={mod === 2} />
                        {counts.ready && counts.storiesHot && (
                          <span aria-hidden="true" className="absolute top-1.5 right-1.5 size-2 rounded-full bg-coral ring-2 ring-[var(--sidebar)]" />
                        )}
                      </Link>
                    </TooltipTrigger>
                    <TooltipContent side="right">
                      需求管理{counts.ready && counts.stories > 0 ? ` (${counts.stories})` : ""}
                    </TooltipContent>
                  </Tooltip>

                  <Tooltip>
                    <TooltipTrigger asChild>
                      <Link
                        to={moduleHref("/bugs", effectiveProject, "", org)}
                        aria-label="BUG 与反馈"
                        aria-current={mod === 3 ? "page" : undefined}
                        className="relative z-0 grid size-10 place-items-center rounded-[12px] outline-none transition-colors hover:bg-card/55 focus-visible:ring-[3px] focus-visible:ring-ring/80"
                      >
                        {mod === 3 && <ActiveNavPill layoutId={pillId} />}
                        <ModuleMark k={3} on={mod === 3} />
                        {counts.ready && (
                          <span
                            data-testid="my-bugs-count"
                            className={cn(
                              counts.bugs > 0
                                ? "absolute -top-0.5 -right-0.5 grid h-4 min-w-4 place-items-center rounded-full bg-coral px-1 text-[10px] font-bold leading-none text-white ring-2 ring-[var(--sidebar)] tabular-nums"
                                : "sr-only",
                            )}
                          >
                            {counts.bugs}
                          </span>
                        )}
                      </Link>
                    </TooltipTrigger>
                    <TooltipContent side="right">
                      BUG 与反馈{counts.ready ? ` (${counts.bugs})` : ""}
                    </TooltipContent>
                  </Tooltip>
                </>
              ) : (
                <>
                  <Link
                    to={moduleHref("/stories", effectiveProject, "", org)}
                    aria-current={mod === 2 ? "page" : undefined}
                    className={cn(
                      "relative z-0 flex min-w-0 items-center gap-2.5 rounded-[12px] px-2.5 py-2 text-[13.5px] font-medium outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/80",
                      mod === 2
                        ? "font-semibold text-primary"
                        : "text-muted-foreground hover:bg-card/55 hover:text-foreground",
                    )}
                  >
                    {mod === 2 && <ActiveNavPill layoutId={pillId} />}
                    <ModuleMark k={2} on={mod === 2} />
                    <span className="min-w-0 flex-1 truncate">需求管理</span>
                    {counts.ready && counts.stories > 0 && <Badge n={counts.stories} hot={counts.storiesHot} />}
                  </Link>

                  <Link
                    to={moduleHref("/bugs", effectiveProject, "", org)}
                    aria-current={mod === 3 ? "page" : undefined}
                    className={cn(
                      "relative z-0 flex min-w-0 items-center gap-2.5 rounded-[12px] px-2.5 py-2 text-[13.5px] font-medium outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/80",
                      mod === 3
                        ? "font-semibold text-primary"
                        : "text-muted-foreground hover:bg-card/55 hover:text-foreground",
                    )}
                  >
                    {mod === 3 && <ActiveNavPill layoutId={pillId} />}
                    <ModuleMark k={3} on={mod === 3} />
                    <span className="min-w-0 flex-1 truncate">BUG 与反馈</span>
                    {counts.ready && (
                      <span data-testid="my-bugs-count">
                        <Badge n={counts.bugs} hot={counts.bugsHot} />
                      </span>
                    )}
                  </Link>
                </>
              )}
            </div>

            {/* 个人收藏夹入口（与三大业务支柱轻微分隔） */}
            <div className={cn("flex flex-col border-t border-border/50", collapsed ? "mt-2 items-center pt-2" : "mt-2.5 pt-2.5")}>
              {collapsed ? (
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Link
                      to={moduleHref(FAVORITES_PATH, effectiveProject, "", org)}
                      aria-label="我的收藏"
                      aria-current={isFavorites ? "page" : undefined}
                      className={cn(
                        "relative z-0 grid size-10 place-items-center rounded-[12px] outline-none transition-colors hover:bg-card/55 focus-visible:ring-[3px] focus-visible:ring-ring/80",
                        isFavorites ? "text-foreground" : "text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {isFavorites && <ActiveNavPill layoutId={pillId} />}
                      <span
                        aria-hidden="true"
                        className={cn(
                          "clay-tile grid size-[22px] place-items-center rounded-[7px] transition-colors",
                          isFavorites
                            ? "bg-amber-400/20 text-amber-500 dark:bg-amber-400/22 dark:text-amber-400"
                            : "bg-amber-400/12 text-amber-600 dark:bg-amber-400/15 dark:text-amber-400",
                        )}
                      >
                        <Star className={cn("size-3.5", isFavorites && "fill-amber-400")} />
                      </span>
                      {favCount > 0 && (
                        <span
                          data-testid="favorites-count"
                          className="absolute -top-0.5 -right-0.5 grid h-4 min-w-4 place-items-center rounded-full bg-secondary px-1 text-[10px] font-semibold leading-none text-muted-foreground ring-2 ring-[var(--sidebar)] tabular-nums"
                        >
                          {favCount > 99 ? "99+" : favCount}
                        </span>
                      )}
                    </Link>
                  </TooltipTrigger>
                  <TooltipContent side="right">
                    我的收藏{favCount > 0 ? ` (${favCount})` : ""}
                  </TooltipContent>
                </Tooltip>
              ) : (
                <Link
                  to={moduleHref(FAVORITES_PATH, effectiveProject, "", org)}
                  aria-current={isFavorites ? "page" : undefined}
                  className={cn(
                    "relative z-0 flex min-w-0 items-center gap-2.5 rounded-[12px] px-2.5 py-2 text-[13.5px] font-medium outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/80",
                    isFavorites
                      ? "font-semibold text-primary"
                      : "text-muted-foreground hover:bg-card/55 hover:text-foreground",
                  )}
                >
                  {isFavorites && <ActiveNavPill layoutId={pillId} />}
                  <span
                    aria-hidden="true"
                    className={cn(
                      "clay-tile grid size-[22px] shrink-0 place-items-center rounded-[7px] transition-colors",
                      isFavorites
                        ? "bg-amber-400/20 text-amber-500 dark:bg-amber-400/22 dark:text-amber-400"
                        : "bg-amber-400/12 text-amber-600 dark:bg-amber-400/15 dark:text-amber-400",
                    )}
                  >
                    <Star className={cn("size-3.5", isFavorites && "fill-amber-400")} />
                  </span>
                  <span className="min-w-0 flex-1 truncate">我的收藏</span>
                  {favCount > 0 && (
                    <span data-testid="favorites-count">
                      <Badge n={favCount} />
                    </span>
                  )}
                </Link>
              )}
            </div>
          </nav>
        </LayoutGroup>
      </div>

      {/* ③ 岛舱底栏：无分割灰底、轻盈悬浮三联微图标胶囊 + 温润用户行 */}
      <div className={cn("mt-auto shrink-0 pt-2 pb-3.5", collapsed ? "flex flex-col items-center gap-1.5 px-2" : "px-3")}>
        <nav
          aria-label="项目治理与洞察"
          className={cn(
            "rounded-[15px] bg-black/[0.03] p-1 dark:bg-white/[0.04]",
            collapsed ? "flex flex-col items-center gap-1" : "grid grid-cols-3 gap-1",
          )}
        >
          {footItems.map((item) => {
            const Icon = item.icon;
            return (
              <Tooltip key={item.key}>
                <TooltipTrigger asChild>
                  <Link
                    to={item.href}
                    aria-label={item.label}
                    aria-current={item.active ? "page" : undefined}
                    className={cn(
                      "relative flex items-center justify-center rounded-[11px] outline-none transition-all focus-visible:ring-[3px] focus-visible:ring-ring/80",
                      collapsed ? "size-8" : "h-8",
                      item.active
                        ? "bg-card text-primary shadow-2xs"
                        : "text-muted-foreground hover:bg-card/65 hover:text-foreground",
                    )}
                  >
                    <Icon className="size-4" />
                    {item.todoCount > 0 && (
                      <span
                        data-testid="todo-count"
                        className={cn(
                          "absolute -top-0.5 grid h-4 min-w-4 place-items-center rounded-full bg-coral px-1 text-[10px] font-bold leading-none text-white ring-2 ring-card/90 tabular-nums",
                          collapsed ? "-right-0.5" : "right-2",
                        )}
                      >
                        {item.todoCount}
                      </span>
                    )}
                  </Link>
                </TooltipTrigger>
                <TooltipContent side={collapsed ? "right" : "top"}>
                  {item.label}{item.todoCount > 0 ? ` (${item.todoCount})` : ""}
                </TooltipContent>
              </Tooltip>
            );
          })}
        </nav>

        {me && <UserMenu collapsed={collapsed} />}
      </div>

      {creating && org && isAdmin(org) && (
        <NewProjectDialog
          org={org}
          onClose={() => setCreating(false)}
          onCreated={(p) => {
            setCreating(false);
            rememberProject(org.id, p.slug);
            navigate(moduleHref("/board", p, "", org));
          }}
        />
      )}
    </div>
  );
}

/** 没有单独加入、以组织管理员身份看到的项目（/me/projects 的 via_org） */
function ViaOrg() {
  return <small title="以工作区管理员身份查看（未单独加入该项目）" className="shrink-0 rounded-full border bg-card px-1.5 text-[11px] leading-[17px] font-normal text-muted-foreground">工作区管理员</small>;
}

/** 移动端顶栏项目切换胶囊 */
function ScopeChip({ compact }: { compact?: boolean }) {
  const { org, project, projects, effectiveProject } = useEffectiveProject();
  const [pathname, search = ""] = useLocation().split("?");
  const route = parseRouteScope(pathname, search);
  const stay = useStay();
  if (!projects.length) return null;
  const inWorkspaceLobby = route.section === "lobby" || (route.section === "root" && !project);
  const shownProject = inWorkspaceLobby ? undefined : effectiveProject;
  const idx = shownProject ? projects.findIndex((p) => p.id === shownProject.id) : -1;

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          aria-label="项目筛选"
          className={cn(
            "hit-44 inline-flex h-8 min-w-0 items-center gap-1.5 rounded-full bg-card/75 px-2.5 text-[12.5px] font-medium text-foreground shadow-2xs outline-none transition-colors hover:bg-card focus-visible:ring-[3px] focus-visible:ring-ring/80",
            compact && "max-w-[165px]",
          )}
        >
          <i
            aria-hidden="true"
            className={cn("size-[7px] shrink-0 rounded-full", idx < 0 && "bg-input")}
            style={idx >= 0 ? { background: DOT(idx) } : undefined}
          />
          <span className="truncate">{shownProject?.name ?? "工作区项目大厅"}</span>
          <ChevronDown className="size-3.5 shrink-0 text-faint" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-60">
        <DropdownMenuItem onSelect={() => navigate(org ? orgHref(org.slug) : "/")}>
          <Home className="size-4" />
          <span className="flex-1">工作区项目大厅</span>
          {inWorkspaceLobby && <Check className="text-primary" />}
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">切换项目（保留当前模块）</DropdownMenuLabel>
        {projects.map((p, j) => (
          <DropdownMenuItem
            key={p.id}
            onSelect={() => navigate(projectSwitchHref(route, project, p, stay))}
          >
            <i aria-hidden="true" className="size-2 shrink-0 rounded-full" style={{ background: DOT(j) }} />
            <span className="flex-1 truncate">{p.name}</span>
            {p.via_org && <ViaOrg />}
            {shownProject?.id === p.id && <Check className="text-primary" />}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** 「新建创作」：发布项目文档（放首位，0 项目拦截）、新建需求（项目 editor 以上）、提交 Bug（项目成员） */
function NewMenu({ variant }: { variant: "side" | "icon" | "tab" }) {
  const { createStory, createBug, canOpenPublish } = useNewItemActions();
  const [agent, setAgent] = useState(false);

  const openPublish = () => {
    if (!canOpenPublish()) return;
    setAgent(true);
  };

  return (
    <>
      <DropdownMenu>
        {variant === "tab" ? (
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              aria-label="新建创作"
              className="group flex min-w-0 flex-col items-center gap-0.5 py-0.5 text-[10.5px] font-medium text-muted-foreground outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <span className="grid size-7 place-items-center rounded-full bg-primary text-primary-foreground shadow-primary transition-transform group-hover:scale-105 group-active:scale-95">
                <Plus className="size-4 transition-transform duration-300 group-hover:rotate-90" />
              </span>
              <span>新建</span>
            </button>
          </DropdownMenuTrigger>
        ) : variant === "icon" ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  aria-label="新建创作"
                  className="group mx-auto mb-3 grid size-10 cursor-pointer place-items-center rounded-full bg-primary text-primary-foreground shadow-primary outline-none transition-all hover:brightness-105 active:scale-[0.98] focus-visible:ring-[3px] focus-visible:ring-ring/80"
                >
                  <Plus className="size-4.5 transition-transform duration-300 group-hover:rotate-90" />
                </button>
              </DropdownMenuTrigger>
            </TooltipTrigger>
            <TooltipContent side="right">新建创作</TooltipContent>
          </Tooltip>
        ) : (
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              className="group mb-3.5 flex h-10 w-full cursor-pointer items-center justify-between rounded-full bg-primary pl-4 pr-1.5 text-[13.5px] font-semibold text-primary-foreground shadow-primary outline-none transition-all hover:brightness-105 active:scale-[0.98] focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <span>新建创作</span>
              <span aria-hidden="true" className="grid size-7 place-items-center rounded-full bg-white/20 transition-transform duration-300 group-hover:rotate-90">
                <Plus className="size-4" />
              </span>
            </button>
          </DropdownMenuTrigger>
        )}
        <DropdownMenuContent
          align={variant === "tab" ? "center" : "start"}
          side={variant === "tab" ? "top" : variant === "icon" ? "right" : "bottom"}
          className="w-64"
        >
          <DropdownMenuItem onSelect={openPublish} className="items-start">
            <ModuleMark k={1} />
            <span className="grid">
              <span>发布项目文档</span>
              <small className="text-xs text-muted-foreground">报告、架构、接口与投票由 agent 发布</small>
            </span>
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={createStory} className="items-start">
            <ModuleMark k={2} />
            <span className="grid">
              <span>新建需求</span>
              <small className="text-xs text-muted-foreground">STORY，指派给成员或群组</small>
            </span>
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={createBug} className="items-start">
            <ModuleMark k={3} />
            <span className="grid">
              <span>提交 Bug</span>
              <small className="text-xs text-muted-foreground">选严重程度，截图可直接粘贴</small>
            </span>
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {agent && <PublishDocDialog onClose={() => setAgent(false)} />}
    </>
  );
}

/** 窄屏底部悬浮灵动胶囊岛（项目 / 文档 / + 新建 / 需求 / BUG） */
function TabBar() {
  const mod = useModule();
  const { org, effectiveProject } = useEffectiveProject();
  const counts = useProjectCounts(org?.id, effectiveProject?.id);

  return (
    <nav
      aria-label="移动端模块导航"
      className="studio-island rounded-full! fixed inset-x-4 bottom-[max(12px,env(safe-area-inset-bottom))] z-40 grid grid-cols-5 items-center px-2 py-1 lg:hidden"
    >
      {MODULES.map((m) => (
        <Fragment key={m.k}>
          {m.k === 2 && <NewMenu variant="tab" />}
          <Link
            to={moduleHref(m.path, effectiveProject, "", org)}
            aria-current={mod === m.k ? "page" : undefined}
            className={cn(
              "relative flex min-w-0 flex-col items-center gap-0.5 rounded-full py-1 text-[10.5px] font-medium outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/80",
              mod === m.k
                ? "bg-[var(--primary-soft)] font-semibold text-primary"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <ModuleMark k={m.k} on={mod === m.k} className="size-5 rounded-[6px] text-[11px]" />
            <span className="truncate">{m.short}</span>
            {m.k === 0 && counts.ready && counts.todo > 0 && (
              <span className="absolute top-0.5 right-2 grid h-4 min-w-4 place-items-center rounded-full bg-coral px-1 text-[10px] font-bold leading-none text-white ring-2 ring-[var(--sidebar)] tabular-nums">
                {counts.todo}
              </span>
            )}
          </Link>
        </Fragment>
      ))}
    </nav>
  );
}

/** 毛玻璃搜索胶囊：点击或 ⌘K / Ctrl K 打开命令栏 */
export function SearchButton({ label = "搜索项目、文档、需求、Bug 或操作", className }: { label?: string; className?: string }) {
  return (
    <button
      type="button"
      onClick={() => window.dispatchEvent(new Event("tk:search"))}
      aria-label="搜索页面"
      aria-keyshortcuts={IS_MAC ? "Meta+K" : "Control+K"}
      className={cn(
        "flex h-9 w-[300px] max-w-full items-center gap-2 rounded-full border border-white/65 bg-card/75 px-3.5 text-[13px] text-faint shadow-xs backdrop-blur-xl outline-none transition-all hover:bg-card/95 hover:text-muted-foreground active:scale-[0.99] focus-visible:ring-[3px] focus-visible:ring-ring/80 dark:border-white/[0.08] max-lg:hidden",
        className,
      )}
    >
      <Search className="size-3.5 shrink-0" />
      <span className="flex-1 truncate text-left">{label}</span>
      <kbd className="rounded-full bg-black/[0.04] px-2 py-0.5 font-sans text-[11px] font-medium text-faint dark:bg-white/[0.06]">
        {IS_MAC ? "⌘K" : "Ctrl K"}
      </kbd>
    </button>
  );
}

function UserMenu({ collapsed }: { collapsed?: boolean }) {
  const { me } = useSession();
  const act = useShellActions();
  if (!me) return null;

  const initial = me.user.display_name.slice(0, 1).toUpperCase();
  const avatar = (
    <span
      aria-hidden="true"
      className="grid size-8 shrink-0 place-items-center rounded-full bg-gradient-to-br from-[#4a5cf0] via-[#6574f5] to-[#8f7ef8] text-[13px] font-semibold text-white shadow-xs"
    >
      {initial}
    </span>
  );

  const menuContent = (
    <DropdownMenuContent align="end" side={collapsed ? "right" : "top"} className="w-56">
      <DropdownMenuLabel className="grid gap-0.5">
        <span className="truncate">{me.user.display_name}</span>
        <span className="truncate text-xs font-normal text-muted-foreground">{loginName(me.user)}</span>
      </DropdownMenuLabel>
      <DropdownMenuSeparator />
      <DropdownMenuItem onSelect={() => navigate("/orgs")}><Building2 />全部工作区</DropdownMenuItem>
      <DropdownMenuItem onSelect={() => navigate("/settings/tokens")}><KeyRound />访问令牌</DropdownMenuItem>
      <DropdownMenuItem onSelect={() => navigate("/settings/account")}><UserRound />账号设置</DropdownMenuItem>
      <DropdownMenuItem onSelect={() => navigate("/settings/im")}><MessageSquareText />IM 绑定</DropdownMenuItem>
      {me.user.is_superadmin && <DropdownMenuItem onSelect={() => navigate("/admin")}><ShieldCheck />系统管理</DropdownMenuItem>}
      <DropdownMenuItem onSelect={act.toggleTheme}>{act.dark ? <Sun /> : <Moon />}{act.dark ? "切换到亮色" : "切换到暗色"}</DropdownMenuItem>
      <DropdownMenuSeparator />
      <DropdownMenuItem onSelect={act.logout}><LogOut />退出登录</DropdownMenuItem>
    </DropdownMenuContent>
  );

  if (collapsed) {
    return (
      <div className="mt-1 flex flex-col items-center gap-1.5">
        <Tooltip>
          <TooltipTrigger asChild>
            <button
              type="button"
              aria-label={act.dark ? "切换到亮色" : "切换到暗色"}
              onClick={act.toggleTheme}
              className="grid size-8 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/80 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              {act.dark ? <Sun className="size-4" /> : <Moon className="size-4" />}
            </button>
          </TooltipTrigger>
          <TooltipContent side="right">{act.dark ? "切换到亮色" : "切换到暗色"}</TooltipContent>
        </Tooltip>

        <DropdownMenu>
          <Tooltip>
            <TooltipTrigger asChild>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  aria-label="账号菜单"
                  className="rounded-full outline-none transition-transform hover:scale-105 focus-visible:ring-[3px] focus-visible:ring-ring/80"
                >
                  {avatar}
                </button>
              </DropdownMenuTrigger>
            </TooltipTrigger>
            <TooltipContent side="right">{me.user.display_name}</TooltipContent>
          </Tooltip>
          {menuContent}
        </DropdownMenu>
      </div>
    );
  }

  return (
    <div className="mt-2.5 flex items-center gap-2 px-1">
      {avatar}
      <span className="min-w-0 flex-1">
        <b className="block truncate text-[13px] font-semibold text-foreground">{me.user.display_name}</b>
        <small className="block truncate text-[11px] text-faint">
          {act.org ? `${act.org.name} · ${ROLE_LABEL[act.org.my_role]}` : loginName(me.user)}
        </small>
      </span>
      <div className="flex shrink-0 items-center gap-0.5">
        <Tooltip>
          <TooltipTrigger asChild>
            <button
              type="button"
              aria-label={act.dark ? "切换到亮色" : "切换到暗色"}
              onClick={act.toggleTheme}
              className="grid size-7 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/85 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              {act.dark ? <Sun className="size-3.5" /> : <Moon className="size-3.5" />}
            </button>
          </TooltipTrigger>
          <TooltipContent side="top">{act.dark ? "切换到亮色" : "切换到暗色"}</TooltipContent>
        </Tooltip>

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              aria-label="账号菜单"
              className="grid size-7 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/85 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <Settings className="size-3.5" />
            </button>
          </DropdownMenuTrigger>
          {menuContent}
        </DropdownMenu>
      </div>
    </div>
  );
}

/** 未登录时的顶栏：品牌 + 主题切换 + 登录 */
function GuestHeader() {
  const theme = useTheme();
  const dark = theme.mode === "dark";
  const toggleTheme = () => theme.setMode(dark ? "light" : "dark");
  const loc = useLocation();
  const path = loc.split("?")[0];
  return (
    <header className="border-b border-border/60 bg-card/80 backdrop-blur-xl">
      <div className="mx-auto flex h-[54px] w-full max-w-[1440px] items-center gap-3 px-5 sm:px-8 lg:px-12">
        <Link to="/" className="flex items-center gap-2.5 rounded-md text-[16px] font-bold tracking-[-0.015em] outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80" aria-label="Team Kanban 首页">
          <BrandMark /><span className="max-sm:hidden">Team Kanban</span>
        </Link>
        <span className="ml-auto" />
        <Tooltip>
          <TooltipTrigger asChild>
            <Button variant="ghost" size="icon-sm" aria-label="切换亮/暗色" onClick={toggleTheme}>{dark ? <Sun /> : <Moon />}</Button>
          </TooltipTrigger>
          <TooltipContent>{dark ? "切换到亮色" : "切换到暗色"}</TooltipContent>
        </Tooltip>
        {!/^\/(login|register|forgot-password|reset-password)/.test(path) && (
          <Button size="sm" variant="outline" asChild><Link to={"/login?next=" + encodeURIComponent(loc)}>登录</Link></Button>
        )}
      </div>
    </header>
  );
}

/** 地址里的工作区/项目路径（或旧 ?org= / ?project=）定位不到时不渲染页面：无权访问 / 选工作区 / 项目不存在 */
function ScopeGate({ children }: { children: ReactNode }) {
  const { status, candidates, slug } = useScope();
  const org = useOrg();
  const [pathname, search = ""] = useLocation().split("?");
  const route = parseRouteScope(pathname, search);

  // 实体 UUID 详情/编辑/结果/链接页：允许透传以便改名、跨区转移自愈及公开页查看
  if (ENTITY_SECTIONS.has(route.section)) return <>{children}</>;

  if (status === "ok") return <>{children}</>;
  if (status === "loading") return <Loading />;
  if (status === "forbidden")
    return <AuthCard title="无权访问" desc="你不是这个工作区的成员，或者它不存在。"><p className="text-sm"><Link className="link" to="/">返回工作区大厅</Link></p></AuthCard>;
  if (status === "ambiguous")
    return (
      <AuthCard title="选择工作区" desc={`你所在的多个工作区都有项目「${slug}」，要看哪一个？`}>
        <div className="grid gap-2">
          {candidates.map((p) => (
            <Button
              key={p.id}
              variant="outline"
              className="justify-start"
              onClick={() => {
                const sp = new URLSearchParams(search);
                sp.delete("org");
                sp.delete("project");
                const extra = sp.toString();
                if (route.section === "story_new") navigate(storyNewHref(p.org.slug, p.slug, extra), true);
                else if (route.section === "bug_new") navigate(bugNewHref(p.org.slug, p.slug, extra), true);
                else if (route.section === "kb_new") navigate(`${kbNewHref(p.org.slug, p.slug)}${extra ? `?${extra}` : ""}`, true);
                else if (route.section === "board" || route.section === "stories" || route.section === "bugs" || route.section === "stats" || route.section === "kb") {
                  navigate(moduleHref(`/${route.section}`, p, extra, p.org), true);
                } else {
                  navigate(projectHref(p.org.slug, p.slug, extra), true);
                }
              }}
            >
              <Building2 />{p.org.name} / {p.name}
            </Button>
          ))}
        </div>
      </AuthCard>
    );
  // /:org/:project 允许 ProjectPage 回退调 /orgs/{id}/projects 二次确认并展示专属错误提示
  if (route.section === "project" && org) return <>{children}</>;
  return (
    <AuthCard title="项目不存在或你没有权限" desc={`没有找到项目「${slug}」，链接可能已失效，或者你还不是它的成员。`}>
      <p className="text-sm"><Link className="link" to={org ? orgHref(org.slug) : "/"}>返回工作区大厅</Link></p>
    </AuthCard>
  );
}

/** 已登录态外壳：悬浮磨砂工作室侧岛 + 无顶栏通顶呼吸舞台 + 移动端悬浮胶囊 */
function AuthedShell({ banner, children }: { banner?: ReactNode; children: ReactNode }) {
  const { me } = useSession();
  const mine = useMyProjects();
  const loc = useLocation();
  const [pathname, search = ""] = loc.split("?");
  const route = parseRouteScope(pathname, search);
  const { org, project, projects, slug, status, effectiveProject } = useEffectiveProject();
  const activeId = useActiveProject();
  const isFavorites = route.section === "favorites";
  const [open, setOpen] = useState(false);
  const [drawer, setDrawer] = useState(false);
  const [collapsed, setCollapsed] = useState(readIslandCollapsed);

  const toggleCollapsed = () => {
    setCollapsed((prev) => {
      const next = !prev;
      writeIslandCollapsed(next);
      return next;
    });
  };

  useEffect(() => setDrawer(false), [loc]);

  // 登录后加载个人收藏 ID 集合
  useEffect(() => {
    void ensureFavoritesLoaded(me?.user.id);
  }, [me?.user.id]);

  // 1. 旧模块路径（/board、/stories、/bugs、/stats、/kb、/kb/new）静默规范化至 /:org/... 或 /:org/:project/...
  useEffect(() => {
    if (!me || status !== "ok" || !route.isLegacy) return;
    const keepParams = new URLSearchParams(search);
    keepParams.delete("org");
    keepParams.delete("project");
    const extra = keepParams.toString();
    const hash = location.hash;

    if (route.section === "board" || route.section === "stories" || route.section === "bugs") {
      if (!mine.data) return;
      const target = project ?? getRememberedProject(org?.id, projects);
      if (!target) return;
      navigate(`${moduleHref(`/${route.section}`, target, extra, target.org)}${hash}`, true);
      return;
    }

    if (route.section === "stats") {
      if (!org || (slug && !project)) return;
      navigate(`${moduleHref(STATS_PATH, project ?? null, extra, org)}${hash}`, true);
      return;
    }

    if (route.section === "kb") {
      if (!org || (slug && !project)) return;
      navigate(`${kbHref(org.slug, project?.slug, extra)}${hash}`, true);
      return;
    }

    if (route.section === "kb_new") {
      if (!org || (slug && !project)) return;
      navigate(`${kbNewHref(org.slug, project?.slug)}${extra ? `?${extra}` : ""}${hash}`, true);
    }
  }, [me, status, route.isLegacy, route.section, search, mine.data, project, projects, org, slug]);

  // 2. 在详情页通过 useActiveProject() 暴露项目 ID 时，同步记为该工作区最近访问项目
  useEffect(() => {
    if (!me || !activeId) return;
    const ap = projects.find((p) => p.id === activeId);
    if (ap) rememberProject(org?.id, ap.slug);
  }, [me, activeId, projects, org?.id]);

  // 3. 全局快捷键 ⌘K / Ctrl+K
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() === "k" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        setOpen((o) => !o);
      }
    };
    const onSearch = () => setOpen(true);
    window.addEventListener("keydown", onKey);
    window.addEventListener("tk:search", onSearch);
    return () => (window.removeEventListener("keydown", onKey), window.removeEventListener("tk:search", onSearch));
  }, []);

  return (
    <DialogPrimitive.Root open={drawer} onOpenChange={setDrawer}>
      <div className="flex min-h-dvh items-start">
        <aside
          aria-label="侧栏"
          className={cn(
            "studio-island sticky top-3.5 my-3.5 ml-3.5 flex h-[calc(100dvh-28px)] shrink-0 flex-col overflow-hidden transition-[width] duration-300 ease-[cubic-bezier(0.22,1,0.36,1)] max-lg:hidden",
            collapsed ? "w-[68px]" : "w-[244px]",
          )}
        >
          <SideNav
            collapsed={collapsed}
            onToggleCollapse={toggleCollapsed}
            onOpenSearch={() => setOpen(true)}
          />
        </aside>

        {/* 手机抽屉：Radix Dialog 提供 role=dialog、焦点圈定、Esc 关闭 */}
        <DialogPrimitive.Portal>
          <DialogPrimitive.Overlay className="fixed inset-0 z-50 bg-black/35 backdrop-blur-[2px] lg:hidden" />
          <DialogPrimitive.Content
            aria-modal="true"
            aria-describedby={undefined}
            className="page-enter fixed inset-y-2 left-2 z-50 flex w-[min(280px,86vw)] flex-col overflow-hidden rounded-[24px] bg-[var(--sidebar)] shadow-pop backdrop-blur-xl outline-none lg:hidden"
          >
            <DialogPrimitive.Title className="sr-only">侧栏</DialogPrimitive.Title>
            <DialogPrimitive.Close
              aria-label="关闭导航"
              className="hit-44 absolute top-3.5 right-3 z-10 grid size-7 place-items-center rounded-full text-faint outline-none transition-colors hover:bg-card/80 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
            >
              <X className="size-4" />
            </DialogPrimitive.Close>
            <SideNav
              inDrawer
              onOpenSearch={() => (setDrawer(false), setOpen(true))}
            />
          </DialogPrimitive.Content>
        </DialogPrimitive.Portal>

        <div className="min-w-0 flex-1">
          <header className="sticky top-2.5 z-40 mx-3 mt-2.5 flex h-12 items-center gap-2 rounded-full border border-white/65 bg-[var(--sidebar)] px-2.5 shadow-[var(--shadow-clay-sm)] backdrop-blur-xl dark:border-white/[0.08] lg:hidden">
            <DialogPrimitive.Trigger asChild>
              <Button variant="ghost" size="icon-sm" className="hit-44 shrink-0 rounded-full" aria-label="打开导航">
                <Menu />
              </Button>
            </DialogPrimitive.Trigger>
            <Link
              to={org ? orgHref(org.slug) : "/"}
              className="hit-44 ml-0.5 shrink-0 rounded-md outline-none focus-visible:ring-[3px] focus-visible:ring-ring/80"
              aria-label="Team Kanban 首页"
            >
              <BrandMark className="size-6" />
            </Link>
            <ScopeChip compact />
            <div className="ml-auto flex shrink-0 items-center gap-0.5">
              <Button
                variant="ghost"
                size="icon-sm"
                className={cn("hit-44 shrink-0 rounded-full", isFavorites && "bg-primary-soft")}
                asChild
              >
                <Link
                  to={moduleHref(FAVORITES_PATH, effectiveProject, "", org)}
                  aria-label="我的收藏"
                  aria-current={isFavorites ? "page" : undefined}
                >
                  <Star className={cn("size-4", isFavorites && "fill-amber-400 text-amber-500 dark:fill-amber-400 dark:text-amber-400")} />
                </Link>
              </Button>
              <Button
                variant="ghost"
                size="icon-sm"
                className="hit-44 shrink-0 rounded-full"
                aria-label="搜索页面"
                onClick={() => setOpen(true)}
              >
                <Search className="size-4" />
              </Button>
            </div>
          </header>
          {banner}
          {children}
        </div>
        <TabBar />
        <CommandBar open={open} setOpen={setOpen} />
      </div>
    </DialogPrimitive.Root>
  );
}

/** 整页外壳：登录后 = 悬浮磨砂工作室侧岛 + 无顶栏通顶舞台；未登录 = 顶栏 + 内容 */
export function Shell({ banner, children }: { banner?: ReactNode; children: ReactNode }) {
  const { me } = useSession();
  const main = (
    <main className="mx-auto w-full max-w-[1440px] min-w-0 px-5 pt-6 pb-24 sm:px-8 lg:px-12 lg:pt-9 lg:pb-20">
      {me ? <ScopeGate>{children}</ScopeGate> : children}
      <footer className="mt-10 flex items-center justify-center sm:justify-end">
        <a
          href={TKANBAN_REPO}
          target="_blank"
          rel="noreferrer"
          className="inline-flex items-center gap-1.5 rounded-full px-2 py-1 text-[11px] text-faint/75 outline-none transition-colors hover:text-muted-foreground focus-visible:ring-[3px] focus-visible:ring-ring/80"
        >
          <span>AGPL-3.0 · 源码</span>
        </a>
      </footer>
    </main>
  );
  if (!me) return <>{<GuestHeader />}{banner}{main}</>;
  return <AuthedShell banner={banner}>{main}</AuthedShell>;
}
