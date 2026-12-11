// 页面分类规则：哪些页面「等我处理」、需求卡片的状态文字（纯函数，工作台、看板、需求列表共用）
import { isClosed, REQ_STATUS_LABEL, toneOf } from "../ui";
import type { Page } from "../types";

/** 任务树页面里等我处理的项数：待我评审 + 分配给我的待办/进行中 */
export const taskTodo = (p: Page) => (p.task_stats ? p.task_stats.my_review + p.task_stats.my_todo : 0);
/** 需求里等我处理的：进行中且指派给我（含我所在群组）、未认领；或我是发起人或项目管理员、已到最后阶段 */
export const reqTodo = (p: Page) => {
  const r = p.story;
  return !!r && r.type.builtin !== "bug" && r.status === "active" && ((r.mine && !r.claimed) || (r.acceptor && r.at_last_stage));
};
/** 等我处理：收集类、仍接受提交、未截止、我还没交当前版本；任务树里有待我评审或分配给我的未完成任务；需求见 reqTodo。已关闭页面不算 */
export const isTodo = (p: Page, now = Date.now()) =>
  !p.closed_at && ((p.category === "collect" && p.accept_responses && !p.my_submitted && !isClosed(p.closes_at, now)) || taskTodo(p) > 0 || reqTodo(p));
/** 需求卡片的状态文字：待我处理时说要做什么 */
export const reqChip = (p: Page) => {
  const r = p.story!;
  return reqTodo(p) ? (r.mine && !r.claimed ? "待你认领" : "待你确认完成") : REQ_STATUS_LABEL[r.status];
};
export const reqAssignees = (p: Page) => p.story!.assignees.map((a) => a.name).join("、") || "未指派";
/** 左导航「等我处理」计数：收集类每页算 1，任务树按项数算 */
export const todoWeight = (p: Page, now = Date.now()) => (p.closed_at ? 0 : p.task_stats ? taskTodo(p) : isTodo(p, now) ? 1 : 0);
export const verb = (p: Page) => (toneOf(p.page_type, p.category) === "vote" ? "投" : "交");
export const unit = (p: Page) => (toneOf(p.page_type, p.category) === "vote" ? "票" : "份");
