// api.md §1.3 等共用对象
export type UserBrief = { id: string; display_name: string };
/** 账号的登录名：邮箱与用户名至少有一个（api.md §3） */
export type Login = { email: string | null; username: string | null };
/** 列表副标题：优先用户名，其次邮箱 */
export const loginName = (u: Login) => u.username ?? u.email ?? "";
export type UserFull = Login & { id: string; display_name: string; email_verified: boolean; created_at: string; must_change_password?: boolean; is_superadmin?: boolean };
export type OrgRole = "owner" | "admin" | "member";
export type ProjectRole = "admin" | "editor" | "viewer";
export type Visibility = "public" | "org" | "project" | "groups";
export type PageKind = "openui" | "html" | "api";
export type PageType = "general" | "report" | "knowledge" | "flowchart" | "architecture" | "api_doc" | "vote" | "requirement" | "task" | "task_tree";
export type PageCategory = "read" | "collect" | "collab";
export type Scope = "publish" | "read_responses" | "manage";

export type Org = { id: string; name: string; slug: string; my_role: OrgRole; created_at: string };
export type Project = {
  id: string; org_id: string; name: string; slug: string; description: string;
  my_role: ProjectRole | null; created_at: string; updated_at: string;
};
/** project_id 非空 = 专属该项目的项目群组；null = 组织级群组（旧后端无这两个字段，按组织级处理） */
export type Group = {
  id: string; org_id: string; name: string; description: string; member_count: number; created_at: string;
  project_id?: string | null; project?: { id: string; name: string } | null;
};

export type Page = {
  id: string; org_id: string; project_id: string;
  title: string; kind: PageKind; version: number;
  page_type: PageType; category: PageCategory; generated_by: string | null;
  visibility: Visibility; group_ids: string[];
  accept_responses: boolean; results_visible_to: "managers" | "viewers";
  response_count: number; url: string;
  org_slug?: string; project_slug?: string; project_name?: string;
  created_by: UserBrief; created_at: string; updated_at: string;
  can_manage: boolean;
  /** 当前用户是否已提交过（后端未返回时按 false） */
  my_submitted?: boolean;
  /** 截止时间（到点后拒收）；以下字段旧后端没有，缺失时前端降级 */
  closes_at?: string | null;
  summary?: string | null;
  highlights?: Highlight[] | null;
  /** 当前版本去重参与人数 */
  respondent_count?: number;
  /** 可提交的组织内人数（public 页面为 null） */
  eligible_count?: number | null;
  /** 任务树页面的统计（其它类型为 null；旧后端无） */
  task_stats?: TaskStats | null;
  /** 已关闭时间（非空 = 已关闭，只有发布者与项目管理员能看到；旧后端无） */
  closed_at?: string | null;
  /** 能否关闭/重新打开（发布者或项目管理员；旧后端无） */
  can_close?: boolean;
  /** 需求（Story）页面的编号、状态、指派（其它类型为 null；旧后端无） */
  story?: ReqBrief | null;
};
export type ReqStatus = "active" | "done" | "on_hold" | "rejected";
/** 迁移前的状态只用于显示历史事件，不能用于当前状态或流转 */
export type LegacyReqStatus = "open" | "analyzing" | "developing" | "in_review" | "done" | "rejected" | "on_hold";
export type ItemTypeBuiltin = "story" | "incident" | "bug";
export type ItemType = {
  id: string; builtin: ItemTypeBuiltin | null; name: string; prefix: string; default_stages: string[];
  position: number; disabled: boolean; item_count: number; prefix_locked: boolean;
};
/** default_stages 为项目当前生效的阶段，org_default_stages 为组织当前的默认阶段 */
export type ProjectItemType = ItemType & { org_default_stages: string[]; overridden: boolean };
export type Stage = { id: string; name: string; position: number; link_count: number };
/** 页面列表里的需求摘要：mine = 指派给我（含我所在群组）；acceptor = 我是发起人或项目管理员（可验收） */
export type ReqBrief = {
  type: { id: string; name: string; prefix: string; builtin: ItemTypeBuiltin | null };
  /** index 从 0 起；没有当前阶段时为 null；没有阶段时 at_last_stage 为 false */
  stage: { id: string; name: string; index: number; count: number } | null; claimed: boolean; at_last_stage: boolean;
  severity: BugSeverity | null; bug_status: BugStatus | null;
  number: number; code: string; status: ReqStatus; priority: string | null; due_at: string | null; group_id: string | null;
  assignees: { type: "user" | "group"; id: string; name: string }[]; mine: boolean; acceptor: boolean;
  /** 关联项目（主项目是页面的 project_id）：只含我能看到的；看不到的只给个数 */
  linked_projects: { id: string; name: string }[]; linked_projects_hidden: number;
};
/** GET /api/stories/{id}（api.md §7.8，对外英文名 Story） */
export type ReqFile = {
  id: string; name: string; content_type: string; size: number; sha256: string; uploaded_by: UserBrief; created_at: string;
  download_url: string; inline_url: string | null; can_delete: boolean;
};
export type ReqLink = { page_id: string; stage_id: string | null; visible: true; title: string; page_type: PageType; summary: string | null; url: string; org_slug?: string; project_slug?: string; linked_at: string; closed_at: string | null; updated_at: string }
  | { page_id: string; stage_id: string | null; visible: false; linked_at: string };
export type Requirement = {
  type: { id: string; name: string; prefix: string; builtin: ItemTypeBuiltin | null; default_stages: string[] };
  stages: Stage[]; current_stage_id: string | null;
  comments_count: number; severity: BugSeverity | null; source: BugSource; env: BugEnv | null; bug_status: BugStatus | null;
  id: string; number: number; code: string; title: string; url: string;
  org: { id: string; name: string; slug: string }; project: { id: string; name: string; slug?: string };
  /** 关联项目（不含主项目 project）：只含我能看到的；看不到的只给个数 */
  linked_projects: { id: string; name: string }[]; linked_projects_hidden: number;
  status: ReqStatus; priority: string | null; due_at: string | null; body: string; visibility: Visibility;
  created_by: UserBrief; created_at: string; updated_at: string; closed_at: string | null;
  claimed_by: UserBrief | null; claimed_at: string | null;
  assignees: { users: UserBrief[]; groups: { id: string; name: string }[] };
  group: { id: string; name: string; url: string } | null;
  docs: { id: string; title: string; body: string; created_by: UserBrief; created_at: string; can_delete: boolean }[];
  files: ReqFile[];
  links: ReqLink[];
  events: { id: string; action: "created" | "claimed" | "status" | "group_created" | "assigned" | "edited" | "stage" | "stages_edited" | "comment" | "file_added" | "file_removed" | "bug_status"; from_status: ReqStatus | LegacyReqStatus | null; to_status: ReqStatus | LegacyReqStatus | null;
    note: string | null; meta: Record<string, unknown> | null; at: string; actor: UserBrief | null; via_token: boolean }[];
  me: { user_id: string; is_assignee: boolean; is_initiator: boolean; can_edit: boolean; can_edit_stages: boolean; can_claim: boolean; can_create_group: boolean; can_accept: boolean; can_contribute: boolean; transitions: ReqStatus[] };
  limits: { max_files: number; max_file_bytes: number; max_links: number; max_docs: number };
  kb_entry?: KbBrief | null;
  /** token 消耗累计（事项自身 + 关联页面）；没有记录为 null，旧后端无 */
  usage?: TokenUsage | null;
};
export type TaskStats = { total: number; done: number; in_review: number; my_todo: number; my_review: number };
export type TaskStatus = "todo" | "in_progress" | "in_review" | "done";
/** api.md §7.6：任务节点（扁平，按 parent_id 拼树） */
export type Task = {
  id: string; key: string; parent_id: string | null; position: number;
  title: string; description: string; status: TaskStatus;
  assignee: { user: UserBrief | null; label: string | null } | null;
  due_at: string | null;
  submit_note: string | null; evidence: string[];
  submitted_by: UserBrief | null; submitted_at: string | null;
  reject_reason: string | null;
  reviewed_by: UserBrief | null; reviewed_at: string | null;
  created_at: string; updated_at: string;
  can_edit: boolean; can_review: boolean; can_complete?: boolean;
};
export type TaskTree = {
  tasks: Task[];
  reviewers: { users: UserBrief[]; groups: { id: string; name: string }[]; fallback: "project_admins" | null };
  progress: { total: number; done: number; in_review: number };
  me: { user_id: string | null; can_manage: boolean; can_review: boolean };
  limits: { max_depth: number; max_nodes: number };
};
export type TaskEvent = {
  id: string; action: "created" | "edited" | "moved" | "started" | "reverted" | "submitted" | "approved" | "rejected" | "deleted" | "restored";
  from_status: TaskStatus | null; to_status: TaskStatus | null; note: string | null; evidence: string[] | null;
  meta: Record<string, unknown> | null; at: string; actor: UserBrief | null; via_token: boolean;
};
export type Highlight = { label: string; value: string };
/** pending：还没交的人，mentioned_at 为最近一次被 @ 的时间 */
export type Participation = { eligible_count: number | null; respondent_count: number; pending: (UserBrief & { mentioned_at?: string | null })[] | null };
/** GET /api/me/notifications（api.md §7.18）：mention = 有人 @ 我；responses = 我发布的页面有新提交（未读期间聚合） */
export type Notification = {
  id: string; kind: "mention" | "responses" | "comment" | "comment_mention" | "assigned";
  /** 最近的登录用户行为人（最多 3 个，最新在前）；提交提醒在我看不到结果时为空 */
  actors: UserBrief[]; count: number; guest_count: number; note: string | null; updated_at: string; read_at: string | null; read: boolean;
  page: { id: string; title: string; page_type: string; category: string; accept_responses: boolean; closes_at: string | null; my_submitted: boolean; org_slug?: string; url?: string; project: { id: string; name: string; slug?: string } };
};
/** user_id：响应所属的登录身份（前端据此丢弃别的标签页换账号后返回的响应）；unread_mentions 在翻后续页时为 null */
export type NotificationList = Paged<Notification> & { unread_mentions: number | null; user_id: string };
/** GET /api/activity */
export type Activity = {
  type: "published" | "updated" | "submitted" | "task" | "closed"; at: string; version: number;
  /** type=task：任务状态变化（started/submitted/approved/rejected） */
  task?: { action: string; title: string };
  page: { id: string; title: string; page_type: PageType; org_slug?: string; url?: string; project: { id: string; name: string; slug?: string } };
  actor: { kind: "user" | "anonymous"; name: string } | null;
};
/** GET /api/me/projects（跨组织，不分页） */
export type MyProject = {
  id: string; name: string; slug: string;
  org: { id: string; name: string; slug: string };
  role: ProjectRole; can_publish: boolean; can_read_responses: boolean;
  /** 组织 owner/admin 继承的项目 admin（没有单独加入该项目） */
  via_org?: boolean;
};

export type Respondent =
  | { type: "user"; user_id: string; display_name: string }
  | { type: "anonymous"; nickname: string };

export type Response = {
  id: string; seq: number; page_version: number; created_at: string;
  respondent: Respondent;
  share_link: { id: string; label: string } | null;
  data: Record<string, unknown>;
};

export type Paged<T> = { items: T[]; next_cursor: string | null };
export type Me = { user: UserFull; csrf_token: string; orgs: Org[] };

type Member = { user: UserBrief & Login };
/** must_change_password：仅 owner/admin 拿到，管理员建的账号尚未改过初始密码 */
export type OrgMember = Member & { role: OrgRole; joined_at: string; must_change_password?: boolean };
export type ProjectMember = Member & { role: ProjectRole; joined_at: string };
export type GroupMember = Member & { joined_at: string };
/** GET /projects/{id}/groups：本项目群组 + 已授权的组织级群组；active = 4 小时内有页面发给它 */
export type ProjectGroupGrant = {
  group: { id: string; name: string }; role: ProjectRole; created_at: string;
  id?: string; name?: string; description?: string; project_id?: string | null;
  member_count?: number; last_page_at?: string | null; active?: boolean;
};

export type Invite = {
  id: string; org_id: string; target_type: "org" | "project" | "group";
  target: { id: string; name: string };
  role: string; email: string | null; max_uses: number; use_count: number;
  created_by: UserBrief; created_at: string; expires_at: string; revoked_at: string | null;
};
export type InvitePreview = {
  org: { name: string; slug: string };
  target_type: "org" | "project" | "group"; target_name: string; role: string;
  invited_by: string; email_bound: boolean; expires_at: string;
};

export type Pat = {
  id: string; name: string; token_prefix: string;
  org: { id: string; name: string } | null; project: { id: string; name: string } | null;
  scopes: Scope[]; expires_at: string | null; last_used_at: string | null; created_at: string; revoked_at: string | null;
};

export type PageView = {
  page: {
    id: string; title: string; kind: PageKind; version: number;
    page_type: PageType; category: PageCategory; generated_by: string | null;
    accept_responses: boolean; results_visible_to: "managers" | "viewers"; updated_at: string;
    url?: string;
    project: { id: string; name: string; slug?: string }; org: { id: string; name: string; slug?: string };
    closes_at?: string | null; summary?: string | null; highlights?: Highlight[] | null;
    /** 已关闭时间（非空 = 已关闭；只有发布者与项目管理员能看到这种页面） */
    closed_at?: string | null;
  };
  /** 所查看版本的内容（version/title 为该版本快照；旧后端无这两个字段时按当前版本处理） */
  /** api：spec 为接口文档规范化 JSON（api.md §7.5） */
  content: ({ kind: "openui"; spec: string } | { kind: "api"; spec: string } | { kind: "html"; frame_url: string; frame_origin: string }) & { version?: number; title?: string };
  viewer: { type: "user"; user_id: string; display_name: string } | { type: "anonymous" };
  can_submit: boolean;
  submit_block_reason: null | "page_closed" | "read_only" | "responses_closed" | "closed" | "share_link_exhausted" | "already_submitted";
  can_view_results: boolean;
  can_manage: boolean;
  /** 能否关闭/重新打开（旧后端无） */
  can_close?: boolean;
  my_submitted?: boolean;
  /** 登录用户对所查看版本的提交；匿名、临时链接为 null */
  my_response?: MyResponse | null;
  /** 全部版本（降序）；临时链接为 null */
  versions?: { version: number; created_at: string }[] | null;
  /** 知识库条目（只在支持提炼的文档类型上有） */
  kb_entry?: KbBrief | null;
  /** token 消耗汇总；没有记录为 null，临时链接、旧后端无 */
  usage?: TokenUsage | null;
  share_link: null | { id: string; label: string; expires_at: string; remaining_uses: number | null };
  /** 参与进度（旧后端无） */
  participation?: Participation | null;
  /** 任务树页面的任务（其它类型为 null） */
  task_tree?: TaskTree | null;
};

export type MyResponse = { seq: number; page_version: number; data: Record<string, unknown>; created_at: string };

export type ShareLink = {
  id: string; page_id: string; label: string; token_prefix: string;
  expires_at: string; max_uses: number | null; use_count: number;
  has_password: boolean; created_by: UserBrief; created_at: string; revoked_at: string | null;
  status: "active" | "expired" | "revoked" | "exhausted";
  access_mode: "direct" | "password" | "email_request"; pending_requests: number;
};

/** 邮箱申请（api.md §11.1） */
export type ShareRequest = {
  id: string; share_link: { id: string; label: string; active: boolean };
  email: string; name: string; reason: string; status: "pending" | "approved" | "rejected" | "revoked"; grant_active: boolean;
  created_at: string; updated_at: string; decided_by: UserBrief | null; decided_at: string | null;
  grant_expires_at: string | null;
  /** 邮件链接兑换 grant 的首次 / 最近时间与次数（授权期内可多次兑换） */
  token_first_used_at: string | null; token_last_used_at: string | null; token_use_count: number;
};

export type AuditEntry = {
  id: number; action: string; target_type: string; target_id: string | null;
  actor: { user: UserBrief | null; pat: { id: string; name: string } | null };
  meta: Record<string, unknown>; created_at: string;
};

/** 超管面板（api.md §15） */
export type AdminUser = {
  id: string; email: string | null; username: string | null; display_name: string; is_superadmin: boolean;
  disabled: boolean; disabled_at: string | null; must_change_password: boolean; email_verified: boolean; created_at: string;
  org_count?: number;
};
export type AdminUserOrg = {
  org: { id: string; name: string; slug: string }; role: OrgRole; joined_at: string;
  projects: { id: string; name: string; role: ProjectRole }[];
  groups: { id: string; name: string; project_id: string | null }[];
};
export type AdminOrg = {
  id: string; name: string; slug: string; created_at: string; member_count: number;
  owners: (UserBrief & Login)[];
};
export type OrgStructure = {
  org: { id: string; name: string; slug: string };
  projects: { id: string; name: string; slug: string }[];
  groups: { id: string; name: string; project_id: string | null }[];
};

/** Bug 兼容接口（内部已是事项；契约见 bug-contract） */
export type BugSeverity = "critical" | "major" | "normal" | "minor";
export type BugStatus = "open" | "in_progress" | "fixed" | "closed";
export type BugSource = "web" | "mcp" | "api";
export type BugUser = { id: string; name: string };
export type BugEnv = {
  branch?: string | null; commit_hash?: string | null; commit_log?: string | null; dirty?: boolean | null;
  app_version?: string | null; os?: string | null; extra?: Record<string, unknown> | null;
};
export type BugBrief = {
  id: string; project_id: string; no: number; key: string; title: string; severity: BugSeverity; status: BugStatus;
  source: BugSource; reporter: BugUser; assignees: BugUser[]; branch: string | null; commit_hash: string | null;
  comments_count: number; files_count: number; created_at: string; updated_at: string;
  org_slug?: string; project_slug?: string; url?: string;
};
export type BugFile = { id: string; name: string; size: number; mime: string; created_at: string; url: string; inline_url: string | null; uploaded_by: string };
/** 我的 Bug（GET /me/bugs）列表项多带所属项目 */
export type MyBug = BugBrief & { project: { id: string; name: string; slug: string; org_slug: string } };
export type BugCounts = { open: number; in_progress: number; fixed: number; closed: number; critical_open: number };
/** GET /me/bugs/summary：open = 待处理 + 处理中；assigned_critical = 指派给我的致命未解决数 */
export type BugSummary = { assigned_open: number; assigned_critical: number; reported_open: number; by_project: Record<string, { open: number; critical: number }> };
export type Bug = BugBrief & {
  description: string; env: BugEnv | null; files: BugFile[]; project_name: string; can_edit: boolean; kb_entry?: KbBrief | null;
  project?: { id: string; name: string; slug?: string; org_slug?: string };
};
export type ItemComment = { id: string; author: BugUser; body: string; env: BugEnv | null; source: BugSource; created_at: string };
export type BugComment = ItemComment;
export type BugEvent = { id: string; actor: BugUser | null; action: string; detail: Record<string, unknown> | null; created_at: string };

/** GET /api/me/stats：工作台仪表盘（契约见 docs/api.md，范围与权限同 /me/summary） */
export type StatsRange = "7d" | "30d" | "quarter" | "all";
export type StatsBucket = "day" | "week" | "month";
export type Stats = {
  range: { range: StatsRange; bucket: StatsBucket; tz: string; from: string | null; to: string; prev_from: string | null };
  kpi: {
    todo: { open: number; handled: number; assigned: number };
    pages: number; pages_prev: number | null;
    story_lead_days: number | null; story_lead_days_prev: number | null;
    story_done: number; story_open: number; story_done_rate: number | null; story_done_rate_prev: number | null;
    bug_closed: number; bug_open: number; bug_close_rate: number | null; bug_close_rate_prev: number | null;
    bug_new: number; bug_reopened: number;
    bugs_open_start: number; bugs_open_end: number; bugs_open_change: number | null;
  };
  series: { bucket: string; pages: number; stories: number; bugs: number; story_done_rate: number | null; bug_close_rate: number | null; bugs_open: number }[];
  by_project: { id: string; name: string; slug: string; stories_open: number; bugs_open: number; stories_done: number; bugs_closed: number; done_rate: number | null }[];
  people: { user: { id: string; name: string }; bugs_closed: number; stories_done: number; open: number; done_rate: number | null; score: number; rank: number; rank_prev: number | null }[];
  groups: { group: { id: string; name: string; project_id: string | null }; member_count: number; bugs_closed: number; stories_done: number; open: number; done_rate: number | null; score_per_member: number; rank: number; rank_prev: number | null }[];
};

/** GET /api/me/stats/detail（数据统计页的分布类数据，契约见 docs/api.md） */
export type StoryStatusCounts = { active: number; done: number; on_hold: number; rejected: number };
export type BugStatusCounts = { open: number; in_progress: number; fixed: number; closed: number };
export type PageTypeKey = "general" | "vote" | "report" | "knowledge" | "flowchart" | "architecture" | "api_doc" | "task" | "task_tree";
export type StatsDetail = {
  scope: "me" | "org";
  range: { range: StatsRange; tz: string; from: string | null; to: string; prev_from: string | null };
  pages: {
    total: number;
    by_type: { type: PageTypeKey; n: number; n_prev: number | null }[];
    responses: number; responses_prev: number | null;
    responders: number | null;
    zero_response_pages: number;
    vote: { joined: number; visible: number } | null;
  };
  stories: {
    total: number;
    by_status: { created?: StoryStatusCounts; owned?: StoryStatusCounts; all?: StoryStatusCounts };
    lead_hist: [number, number, number, number, number];
    lead_days_p50: number | null;
  };
  bugs: {
    total: number;
    by_status: { reported?: BugStatusCounts; assigned?: BugStatusCounts; all?: BugStatusCounts; external?: BugStatusCounts };
    by_severity: { severity: BugSeverity; n: number; open: number }[];
    fix_days_avg: number | null; fix_days_avg_prev: number | null; fix_days_p50: number | null;
    external: { new: number; handled: number };
  };
  org: { members: number; active_members: number | null; projects: number; groups: number; project_groups: number } | null;
  by_project: { id: string; pages: number; members: number }[];
  backlog: {
    age: { bucket: "lt7" | "7_14" | "14_30" | "30_90" | "gt90"; stories: number; bugs: number }[];
    oldest: { kind: "story" | "bug"; id: string; no: number; title: string; project_id: string; project_slug?: string; severity: BugSeverity | null; age_days: number }[];
  } | null;
  activity: { days: { date: string; n: number }[]; active_days: number } | null;
};

/** 知识库条目（api.md §7.13）：大模型从需求 / Bug / 文档页面 / 成员提交提炼的大白话 */
export type KbSourceType = "story" | "bug" | "page" | "submitted";
export type KbStatus = "pending" | "ready" | "failed" | "manual";
export type KbEntry = {
  id: string;
  org: { id: string; name: string; slug?: string };
  project: { id: string; name: string; slug?: string } | null;
  source: { type: KbSourceType; id: string; label: string | null; url?: string; org_slug?: string; project_slug?: string };
  url?: string;
  title: string; summary: string; tags: string[]; status: KbStatus;
  model: string | null; error: string | null; attempts: number;
  created_by: UserBrief | null; edited_by: UserBrief | null;
  created_at: string; updated_at: string;
  can_edit: boolean; can_regenerate: boolean;
  /** 仅详情：后台是否启用了自动提炼；submitted 带原文 */
  enabled?: boolean; content?: string | null;
};
export type KbList = Paged<KbEntry> & { enabled: boolean };
export type TokenNums = { input_tokens: number; output_tokens: number; cache_read_tokens: number; cache_creation_tokens: number };
/** 详情接口附带的 token 消耗：总数 + 实测 / 估算各自小计 + 分模型明细 */
export type TokenUsage = TokenNums & {
  measured: TokenNums | null; estimated: TokenNums | null;
  models: (TokenNums & { model: string | null; source: "measured" | "estimated" })[];
};
/** 详情接口附带的 kb_entry：来源已有的知识条目 */
export type KbBrief = { id: string; status: KbStatus };

/** 跨工作区项目转移影响预览 / 结果统计（design §4.2～§4.3） */
export interface ProjectTransferImpact {
  pages_count: number;
  stories_count: number;
  bugs_count: number;
  kb_entries_count: number;
  removed_project_members: number;
  removed_org_groups: number;
  removed_cross_project_links: number;
  revoked_pats: number;
  removed_webhooks: number;
  webhook_conflict_names?: string[];
  slug_conflict?: boolean;
  suggested_slug?: string | null;
}

/** 批量项目转移时的 slug 冲突项 */
export interface ProjectSlugConflict {
  project_id: string;
  slug: string;
  suggested_slug: string;
}

/** POST /api/projects/{id}/transfer 响应 */
export interface ProjectTransferRes {
  dry_run: boolean;
  project: Project;
  impact: ProjectTransferImpact;
}

/** POST /api/orgs/{id}/projects/batch 响应 */
export interface BatchProjectsRes {
  action: "transfer" | "delete";
  dry_run: boolean;
  processed_ids: string[];
  conflicts?: ProjectSlugConflict[];
  impact?: ProjectTransferImpact;
}

/** POST /api/pages/batch 响应 */
export interface BatchPagesRes {
  action: "transfer" | "close" | "reopen" | "delete";
  processed_ids: string[];
  updated_count: number;
}

/** POST /api/kb/batch 响应 */
export interface BatchKbRes {
  action: "transfer" | "delete";
  processed_ids: string[];
  updated_count: number;
}

/** 个人收藏夹（GET /me/favorites 与 GET /me/favorites/ids） */
export type FavoriteKind = "doc" | "story" | "bug";
export type FavoriteCounts = { all: number; doc: number; story: number; bug: number };
export type FavoritePageSummary = {
  id: string;
  org_id: string;
  project_id: string;
  title: string;
  kind: PageKind;
  page_type: PageType;
  category: PageCategory;
  generated_by: string | null;
  closed_at: string | null;
  updated_at: string;
  created_at: string;
  created_by: UserBrief;
  summary: string | null;
  task_stats: TaskStats | null;
  story: ReqBrief | null;
  url?: string;
};
export type FavoriteItem = {
  page_id: string;
  kind: FavoriteKind;
  favorited_at: string;
  org: { id: string; name: string; slug: string };
  project: { id: string; name: string; slug: string };
  page: FavoritePageSummary;
};
export type FavoriteList = Paged<FavoriteItem> & {
  counts: FavoriteCounts;
  user_id: string;
};
export type FavoriteIds = {
  items: string[];
  user_id: string;
};

/** 系统管理 → 存储管理（/api/admin/storage/*） */
export type StorageEngine = "local" | "s3";
export type StorageItemKind = "doc" | "story" | "bug";
export type StoragePageState = "active" | "closed" | "deleted";
export type StoragePageDeletedReason = "page" | "project" | "org" | null;
export type AdminStoragePagesSort = "total_desc" | "files_desc" | "content_desc" | "updated_desc" | "created_asc";
export type AdminStorageFilesSort = "size_desc" | "created_desc" | "created_asc";

export type StorageTableStat = {
  name: string;
  table_bytes: number;
  index_bytes: number;
  total_bytes: number;
  row_estimate: number;
};

export type StorageOrgStat = {
  org_id: string;
  name: string;
  slug: string;
  deleted_at: string | null;
  page_count: number;
  deleted_page_count: number;
  content_bytes: number;
  versions_bytes: number;
  local_file_count: number;
  local_file_bytes: number;
  s3_file_count: number;
  s3_file_bytes: number;
  total_bytes: number;
};

export type AdminStorageSummary = {
  generated_at: string;
  storage_backend: StorageEngine;
  upload_dir: string;
  database: {
    total_bytes: number;
    core_tables_bytes: number;
    tables: StorageTableStat[];
  };
  pages: {
    total_count: number;
    active_count: number;
    closed_count: number;
    deleted_count: number;
    current_content_bytes: number;
    versions_count: number;
    versions_content_bytes: number;
  };
  files: {
    total_count: number;
    total_bytes: number;
    local_count: number;
    local_bytes: number;
    s3_count: number;
    s3_bytes: number;
    pending_uploads_count: number;
    pending_uploads_bytes: number;
    expired_uploads_count: number;
    expired_uploads_bytes: number;
  };
  reclaimable: {
    deleted_pages_count: number;
    deleted_pages_content_bytes: number;
    deleted_pages_files_count: number;
    deleted_pages_file_bytes: number;
    expired_uploads_count: number;
    expired_uploads_bytes: number;
    orphans_count: number;
    orphans_bytes: number;
    protected_recent_count: number;
    total_bytes: number;
  };
  top_orgs: StorageOrgStat[];
};

export type AdminStoragePage = {
  id: string;
  title: string;
  kind: PageKind;
  page_type: PageType;
  item_kind: StorageItemKind;
  item_code: string | null;
  item_type_name: string | null;
  org_id: string;
  org_name: string;
  org_slug: string;
  project_id: string;
  project_name: string;
  project_slug: string;
  state: StoragePageState;
  deleted_at: string | null;
  deleted_reason: StoragePageDeletedReason;
  closed_at: string | null;
  version: number;
  versions_count: number;
  content_bytes: number;
  versions_bytes: number;
  file_count: number;
  local_file_count: number;
  local_file_bytes: number;
  s3_file_count: number;
  s3_file_bytes: number;
  file_bytes: number;
  total_bytes: number;
  created_by: UserBrief | null;
  created_at: string;
  updated_at: string;
  url?: string;
};

export type AdminStoragePageList = {
  items: AdminStoragePage[];
  total: number;
  limit: number;
  offset: number;
};

export type FileDeleteFailure = {
  file_id: string;
  name: string;
  storage_key: string;
  storage: StorageEngine;
  size: number;
  reason: string;
};

export type PurgePagesReq = {
  ids: string[];
};

export type PurgePagesResult = {
  deleted_pages: number;
  deleted_versions: number;
  deleted_files: number;
  freed_content_bytes: number;
  freed_file_bytes: number;
  knowledge_entries_preserved: number;
  file_delete_failures: FileDeleteFailure[];
};

export type PurgeDeletedPagesReq = {
  org_id?: string | null;
  older_than_days?: number | null;
  limit?: number;
};

export type PurgeDeletedPagesResult = PurgePagesResult & {
  remaining_deleted_pages: number;
};

export type AdminStorageFile = {
  id: string;
  name: string;
  content_type: string;
  size: number;
  storage: StorageEngine;
  storage_key: string;
  s3_bucket: string | null;
  s3_key: string | null;
  created_at: string;
  uploaded_by: UserBrief | null;
  page_id: string;
  page_title: string;
  page_url?: string;
  org_id: string;
  org_name: string;
  org_slug: string;
  project_id: string;
  project_name: string;
  project_slug: string;
  item_kind: StorageItemKind;
  item_code: string | null;
  item_type_name: string | null;
  deleted: boolean;
  deleted_at: string | null;
};

export type AdminStorageFileList = {
  items: AdminStorageFile[];
  total: number;
  limit: number;
  offset: number;
};

export type DeleteFilesReq = {
  ids: string[];
};

export type DeleteFilesResult = {
  deleted_files: number;
  freed_bytes: number;
  file_delete_failures: FileDeleteFailure[];
};

export type AdminStorageOrphan = {
  key: string;
  size: number;
  modified_at: string;
  is_part: boolean;
};

export type AdminStorageOrphanList = {
  upload_dir: string;
  total_count: number;
  total_bytes: number;
  protected_recent_count: number;
  truncated: boolean;
  items: AdminStorageOrphan[];
};

export type CleanOrphansReq = {
  keys?: string[] | null;
};

export type OrphanCleanFailure = {
  key: string;
  reason: string;
};

export type CleanOrphansResult = {
  cleaned_count: number;
  freed_bytes: number;
  skipped_count: number;
  remaining_count: number;
  failures: (string | OrphanCleanFailure)[];
};
