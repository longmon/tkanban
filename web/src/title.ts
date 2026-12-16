// 浏览器标签页标题：「{标题} · Team Kanban」。App 按路径给模块名（base），详情页用 useDocTitle 覆盖成内容标题
import { useEffect } from "react";

const APP = "Team Kanban";
let base: string | undefined;
let page: string | undefined;
const apply = () => {
  const t = page ?? base;
  document.title = t ? `${t} · ${APP}` : APP;
};

/** 路径 → 模块名；详情页与 /s/:token 由页面自己用 useDocTitle 覆盖 */
export function routeTitle(path: string): string | undefined {
  const rules: [RegExp, string | undefined][] = [
    // A. 一级静态系统 / 全局路由
    [/^\/$/, "工作区与项目"],
    [/^\/favorites$/, "我的收藏"],
    [/^\/orgs$/, "工作区"],
    [/^\/login$/, "登录"],
    [/^\/register$/, "注册"],
    [/^\/(verify-email|forgot-password|reset-password)$/, "账号"],
    [/^\/invite\//, "邀请"],
    [/^\/settings\//, "个人设置"],
    [/^\/install$/, "接入与安装"],
    [/^\/admin(\/|$)/, "系统管理"],
    [/^\/s\//, undefined],
    // B. 旧链接兼容路由
    [/^\/pages\/[^/]+\/results$/, "结果"],
    [/^\/pages\/[^/]+\/links$/, "分享链接"],
    [/^\/pages\/[^/]+$/, undefined],
    [/^\/board$/, "项目文档"],
    [/^\/stories$/, "需求管理"],
    [/^\/stories\/new$/, "新建需求"],
    [/^\/stories\/[^/]+\/edit$/, "编辑需求"],
    [/^\/bugs$/, "BUG / 反馈"],
    [/^(\/projects\/[^/]+)?\/bugs\/new$/, "新建 BUG"],
    [/^\/bugs\/[^/]+\/edit$/, "编辑 BUG"],
    [/^\/bugs\/[^/]+$/, undefined],
    [/^\/stats$/, "数据统计"],
    [/^\/kb\/new$/, "新建知识"],
    [/^\/kb(\/|$)/, "AI 知识库"],
    [/^\/o\/[^/]+\/groups\//, "群组"],
    [/^\/o\/[^/]+\/p\/[^/]+$/, "项目概览"],
    [/^\/o\//, "工作区管理"],
    // C. 工作区级规范路由
    [/^\/[^/]+\/manage$/, "工作区管理"],
    [/^\/[^/]+\/groups\/[^/]+$/, "群组"],
    [/^\/[^/]+\/stats$/, "数据统计"],
    [/^\/[^/]+\/kb\/new$/, "新建知识"],
    [/^\/[^/]+\/kb(\/|$)/, "AI 知识库"],
    // D. 项目级规范路由
    [/^\/[^/]+\/[^/]+\/board$/, "项目文档"],
    [/^\/[^/]+\/[^/]+\/stories$/, "需求管理"],
    [/^\/[^/]+\/[^/]+\/stories\/new$/, "新建需求"],
    [/^\/[^/]+\/[^/]+\/stories\/[^/]+\/edit$/, "编辑需求"],
    [/^\/[^/]+\/[^/]+\/bugs$/, "BUG / 反馈"],
    [/^\/[^/]+\/[^/]+\/bugs\/new$/, "新建 BUG"],
    [/^\/[^/]+\/[^/]+\/bugs\/[^/]+\/edit$/, "编辑 BUG"],
    [/^\/[^/]+\/[^/]+\/stats$/, "数据统计"],
    [/^\/[^/]+\/[^/]+\/kb\/new$/, "新建知识"],
    [/^\/[^/]+\/[^/]+\/kb(\/|$)/, "AI 知识库"],
    [/^\/[^/]+\/[^/]+\/[^/]+\/results$/, "结果"],
    [/^\/[^/]+\/[^/]+\/[^/]+\/links$/, "分享链接"],
    [/^\/[^/]+\/[^/]+\/[^/]+$/, undefined],
    // 2 段项目主页 & 1 段工作区主页
    [/^\/[^/]+\/[^/]+$/, "项目概览"],
    [/^\/[^/]+$/, "工作区"],
  ];
  const hit = rules.find(([re]) => re.test(path));
  return hit?.[1];
}

/** App 用：当前路由的模块名（未匹配任何路由时传「页面不存在」） */
export function useBaseTitle(t: string | undefined) {
  useEffect(() => {
    base = t;
    apply();
  }, [t]);
}

/** 页面用：有标题时覆盖模块名，卸载或变成 undefined 时退回模块名 */
export function useDocTitle(t: string | null | undefined) {
  useEffect(() => {
    if (!t) return;
    page = t;
    apply();
    return () => {
      page = undefined;
      apply();
    };
  }, [t]);
}
