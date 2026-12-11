// 浏览器标签页标题：「{标题} · Team Kanban」。App 按路径给模块名（base），详情页用 useDocTitle 覆盖成内容标题
import { useEffect } from "react";

const APP = "Team Kanban";
let base: string | undefined;
let page: string | undefined;
const apply = () => {
  const t = page ?? base;
  document.title = t ? `${t} · ${APP}` : APP;
};

/** 路径 → 模块名；/pages/:id、/s/:token 由页面自己给（加载中、未授权时就是 Team Kanban） */
export function routeTitle(path: string): string | undefined {
  const rules: [RegExp, string][] = [
    [/^\/$/, "工作区与项目"], [/^\/board$/, "项目文档"],
    [/^\/stories$/, "需求管理"], [/^\/stories\/new$/, "新建需求"], [/^\/stories\/[^/]+\/edit$/, "编辑需求"],
    [/^\/bugs$/, "BUG / 反馈"], [/^(\/projects\/[^/]+)?\/bugs\/new$/, "新建 BUG"], [/^\/bugs\/[^/]+\/edit$/, "编辑 BUG"],
    [/^\/stats$/, "数据统计"], [/^\/kb\/new$/, "新建知识"], [/^\/kb(\/|$)/, "AI 知识库"],
    [/^\/admin(\/|$)/, "系统管理"], [/^\/orgs$/, "工作区"], [/^\/o\/[^/]+\/groups\//, "群组"], [/^\/o\//, "工作区管理"],
    [/^\/settings\//, "个人设置"], [/^\/install$/, "接入与安装"],
    [/^\/pages\/[^/]+\/results$/, "结果"], [/^\/pages\/[^/]+\/links$/, "分享链接"],
    [/^\/login$/, "登录"], [/^\/register$/, "注册"], [/^\/(verify-email|forgot-password|reset-password)$/, "账号"], [/^\/invite\//, "邀请"],
  ];
  return rules.find(([re]) => re.test(path))?.[1];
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
