// 浏览器端到端：对真实后端（空库）跑。用法：
//   BASE=http://127.0.0.1:8080 node web/e2e/e2e.mjs [截图目录]
// 前提：后端以 PUBLIC_URL=$BASE、PAGES_ORIGIN=同端口另一主机名（127.0.0.1 ↔ localhost）启动，库是空的。
// 浏览器：CHROME 环境变量，缺省找 ~/.cache/ms-playwright 下的 headless shell。任一场景失败则退出码 1。
// 超管场景：SA_EMAIL / SA_PASSWORD 为已由 SUPERADMIN_EMAILS 引导成超管的账号（scripts/e2e.sh 会准备）；未设置则跳过。
import { chromium } from "playwright-core";
import { execSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";

const BASE = (process.env.BASE ?? "http://127.0.0.1:8080").replace(/\/$/, "");
const OUT = process.argv[2] ?? "/tmp/tkanban-e2e";
mkdirSync(OUT, { recursive: true });
const exe = process.env.CHROME ?? execSync("ls -d ~/.cache/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell | tail -1").toString().trim();

// ---------- 种子数据（Node fetch，手动带 cookie + CSRF） ----------
async function call(sess, method, path, body) {
  const headers = {};
  if (body !== undefined) headers["Content-Type"] = "application/json";
  if (sess?.cookie) headers.Cookie = sess.cookie;
  if (sess?.csrf && method !== "GET") headers["X-CSRF-Token"] = sess.csrf;
  const r = await fetch(BASE + "/api" + path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await r.text();
  if (!r.ok) throw new Error(`${method} ${path} → ${r.status} ${text}`);
  return text ? JSON.parse(text) : null;
}
async function register(email, display_name, invite_token) {
  const r = await fetch(BASE + "/api/auth/register", {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ email, password: "password1234", display_name, invite_token }),
  });
  if (r.status !== 201) throw new Error(`register ${email} → ${r.status} ${await r.text()}`);
  const j = await r.json();
  return { cookie: r.headers.get("set-cookie").split(";")[0], csrf: j.csrf_token, user: j.user };
}

const demo = await register("demo@example.com", "Demo");
const org = await call(demo, "POST", "/orgs", { name: "演示组织", slug: "demo" });
const project = await call(demo, "POST", `/orgs/${org.id}/projects`, { name: "演示项目", slug: "demo", description: "e2e 数据" });
const IDS = {};
const addPage = async (title, kind, content, extra = {}) =>
  (IDS[title] = (await call(demo, "POST", "/pages", { project_id: project.id, title, kind, content, visibility: "public", results_visible_to: "viewers", ...extra })).id);
const exDir = new URL("../examples/", import.meta.url);
for (const f of readdirSync(exDir).filter((f) => f.endsWith(".openui")).sort()) await addPage(`示例：${f}`, "openui", readFileSync(new URL(f, exDir), "utf8"));
await addPage("示例：html 表单", "html", `<!doctype html><html><body style="font-family:sans-serif">
<h2>HTML 页面</h2><form data-kanban><label>喜欢的颜色 <select name="color"><option>红</option><option>蓝</option></select></label>
<label><input type="checkbox" name="tags" value="a" checked>a</label><label><input type="checkbox" name="tags" value="b" checked>b</label>
<button>提交</button></form><button id="js">kanban.submit</button>
<script>document.getElementById('js').onclick=()=>kanban.submit({via:'js'}).then(r=>alert('ok '+r.seq),e=>alert('err '+e.message))</script>
<div style="height:900px;background:linear-gradient(#eee,#ccc)">高内容测试 resize</div></body></html>`);
const share = async (title, body) => (await call(demo, "POST", `/pages/${IDS[title]}/share-links`, { expires_in: 86400, ...body })).url.replace(/^.*\/s\//, "/s/");
const OPEN = await share("示例：report.openui", { label: "公开", max_uses: 3 });
const PW = await share("示例：table.openui", { label: "有密码", password: "1234" });

// 权限：组织成员 member（只在群组里，不在项目里）、组织外 outsider
const inv = await call(demo, "POST", `/orgs/${org.id}/invites`, { target_type: "org", role: "member", max_uses: 1 });
const member = await register("member@example.com", "Member");
await call(member, "POST", `/invites/by-token/${inv.url.split("/").pop()}/accept`, {});
await register("outsider@example.com", "Outsider");
const group = await call(demo, "POST", `/orgs/${org.id}/groups`, { name: "评审组" });
await call(demo, "POST", `/groups/${group.id}/members`, { user_id: member.user.id });
const vote = readFileSync(new URL("vote.openui", exDir), "utf8");
await addPage("仅项目可见", "openui", vote, { visibility: "project" });
await addPage("评审组可见", "openui", vote, { visibility: "groups", group_ids: [group.id] });
// 带默认值的投票：RadioGroup defaultValue="B"、Slider defaultValue=[4]，都必填；不改直接提交应成功
await addPage("默认值投票", "openui", vote.replace('RadioGroup("choice", [optA, optB, optC], null,', 'RadioGroup("choice", [optA, optB, optC], "B",')
  .replace("[choiceField, commentField]", "[choiceField, scoreField, commentField]")
  .replace("commentField =", `scoreField = FormControl("信心", Slider("score", "discrete", 1, 5, 1, [4], null, { required: true }))\ncommentField =`));
// 任务树：Member 负责，Demo 评审（组织可见，Member 不在项目里也能看）
const TASKS = (await call(demo, "POST", "/pages", { project_id: project.id, title: "支付上线清单", kind: "openui", page_type: "task_tree", visibility: "org",
  summary: "支付通道上线的任务清单", reviewers: { users: ["demo@example.com"] },
  tasks: [{ key: "launch", title: "支付上线", assignee: "member@example.com", children: [{ key: "api", title: "接口联调", assignee: "member@example.com" }] }] })).id;
// 页面类型：只读报告（故意带表单，验证前端不渲染提交入口）、流程图（Mermaid）、知识库（目录）
await addPage("只读报告", "openui", vote, { page_type: "report", model: "Claude Opus 5.5" });
await addPage("流程图", "openui", String.raw`root = Stack([d])
d = Diagram("flowchart LR\n  A[提交需求] --> B{评审}\n  B -->|通过| C[开发]\n  B -->|驳回| A\n  subgraph 上线\n    C --> D[发布]\n  end", "需求流程")`, { page_type: "flowchart" });
await addPage("知识库", "openui", String.raw`root = Stack([md])
md = MarkDownRenderer("## 安装\n\n下载二进制。\n\n### Linux\n\n解压即可。\n\n## 配置\n\n运行 tkanban add。\n\n## 常见问题\n\n见下文。")`, { page_type: "knowledge" });
// 接口文档（kind=api，结构化 JSON；示例值含单引号与中文，验证代码转义）
await addPage("支付接口文档", "api", JSON.stringify({
  title: "支付网关 API", description: "**下单**与查单接口", version: "1.0",
  servers: [{ name: "测试", url: "https://sandbox.pay.example.com/v1" }, { name: "生产", url: "https://api.pay.example.com/v1" }],
  auth: { type: "header", name: "X-Api-Key", value: "{{API_KEY}}" },
  groups: [
    { name: "订单", endpoints: [
      { method: "POST", path: "/orders", title: "创建订单",
        body: { content_type: "application/json", fields: [{ name: "amount", type: "integer", required: true, example: 100 }, { name: "subject", type: "string", example: "会员 'VIP'" }] },
        responses: [{ status: "200", example: { order_id: "o_1" } }], errors: [{ code: "INVALID_AMOUNT", description: "金额不合法" }] },
      { method: "GET", path: "/orders/{order_id}", title: "查询订单", params: [{ name: "order_id", in: "path", example: "o 1" }] },
    ] },
    { name: "退款", endpoints: [{ method: "POST", path: "/refunds", title: "申请退款", body: { fields: [{ name: "order_id", type: "string", required: true }] } }] },
  ],
}), { page_type: "api_doc", model: "Claude Opus 5.5", summary: "支付下单、查单、退款接口" });
// 截止：API 不允许设过去的时间，建一个 3 秒后截止的投票页，用到时轮询 view 直到 submit_block_reason=closed（后端无该字段时跳过）
let CLOSING = null;
try {
  const p = await call(demo, "POST", "/pages", { project_id: project.id, title: "即将截止的投票", kind: "openui", content: vote, page_type: "vote",
    visibility: "project", results_visible_to: "viewers", closes_at: new Date(Date.now() + 3000).toISOString() });
  if (p.closes_at) CLOSING = IDS["即将截止的投票"] = p.id;
} catch (e) { console.log("skip closes_at seed:", e.message.split("\n")[0]); }

// 关闭页面：组织可见的投票 + 临时链接（关闭后成员与链接都看不到，重新打开恢复）
await addPage("关闭测试投票", "openui", vote, { page_type: "vote", visibility: "org" });
const CLOSE_SHARE = await share("关闭测试投票", { label: "关闭测试" });
await addPage("草稿投票", "openui", vote, { page_type: "vote" });

// ---------- 浏览器 ----------
const browser = await chromium.launch({ executablePath: exe });
const ctx = await browser.newContext({ viewport: { width: 1200, height: 900 } });
await ctx.grantPermissions(["clipboard-read", "clipboard-write"], { origin: BASE });
const page = await ctx.newPage();
const errors = [];
const watch = (p) => {
  p.on("console", (m) => m.type() === "error" && !/status of 40[134]/.test(m.text()) && errors.push(m.text()));
  p.on("pageerror", (e) => errors.push("pageerror " + e.message));
};
watch(page);
let failed = 0;
const step = async (name, fn) => {
  const errorStart = errors.length;
  try {
    await fn();
    if (errors.length > errorStart) throw new Error("前端控制台报错：" + errors.slice(errorStart).join("\n"));
    console.log("ok  ", name);
  }
  catch (e) { writeFileSync(`${OUT}/fail-${name}.txt`, e.stack ?? String(e)); failed++; console.log("FAIL", name, e.message.split("\n")[0]); await page.screenshot({ path: `${OUT}/fail-${name}.png` }).catch(() => {}); }
};
const toast = (t) => page.locator(".toast", { hasText: t }).first().waitFor({ timeout: 5000 });
const toast2 = (p, t) => p.locator(".toast", { hasText: t }).first().waitFor({ timeout: 5000 });
const login = async (p, email) => {
  await p.goto(BASE + "/login");
  await p.getByLabel("用户名或邮箱", { exact: true }).fill(email);
  await p.fill("input[type=password]", "password1234");
  await p.getByRole("button", { name: "登录" }).click();
  await p.waitForURL((u) => !u.pathname.startsWith("/login"));
};
// 工作台「等我处理」默认只显示前 8 条：等列表出来后，有「全部待办（还有 N 件）」就点开，避免目标被折叠
const expandTodo = async (p) => {
  const todo = p.getByRole("region", { name: "等我处理" });
  await todo.locator("#todo-list li").first().waitFor();
  const more = todo.getByRole("button", { name: /^全部待办（还有 \d+ 件）/ });
  if (await more.count()) await more.click();
  return todo;
};
// 网页结果表的数据列（表头显示 OpenUI 标签，原始列名在 data-col）与 CSV 数据列（去掉 7 个固定列）
const tableCols = () => page.locator("table thead th[data-col]").evaluateAll((ths) => ths.map((t) => t.dataset.col));
const csvCols = (id) => page.evaluate(async (id) => {
  const t = await (await fetch(`/api/pages/${id}/responses.csv`)).text();
  return t.replace(/^﻿/, "").split("\r\n")[0].split(",").slice(7);
}, id);

await step("share-anon-render", async () => {
  await page.goto(BASE + OPEN);
  await page.getByText("2026 Q3 运营报告").waitFor();
  await page.screenshot({ path: `${OUT}/share-report.png`, fullPage: true });
});
await step("share-anon-nickname-required", async () => {
  const btn = page.getByRole("button", { name: "提交反馈" });
  // 记录按钮是否出现过 shake（抖动 300ms 后类名即移除）
  await btn.evaluate((e) => new MutationObserver(() => e.classList.contains("shake") && (window.__shook = true)).observe(e, { attributeFilter: ["class"] }));
  await btn.click();
  await toast("昵称");
  // 提交失败：按钮抖动 + 标红，按钮旁红字写明原因
  if ((await btn.getAttribute("aria-invalid")) !== "true") throw new Error("failed submit button not aria-invalid");
  if (!(await page.evaluate(() => window.__shook))) throw new Error("failed submit button did not shake");
  await page.getByRole("alert").filter({ hasText: "昵称" }).waitFor();
});
await step("share-anon-submit", async () => {
  await page.fill("#relay-nick", "小明");
  await page.getByText("有帮助", { exact: true }).click();
  await page.locator("textarea").first().fill("不错");
  // 提交成功：按钮变「已提交」并有一圈柔光（随后自动切到结果，按钮被隐藏，所以用 MutationObserver 记录），失败提示消失
  await page.evaluate(() => new MutationObserver(() => document.querySelector("button.submit-glow") && (window.__glow = document.querySelector("button.submit-glow").textContent))
    .observe(document.body, { subtree: true, attributeFilter: ["class"] }));
  await page.getByRole("button", { name: "提交反馈" }).click();
  await toast("已提交（#1）");
  await page.waitForFunction(() => window.__glow?.includes("已提交"), null, { timeout: 3000 });
  if (await page.getByRole("alert").filter({ hasText: "昵称" }).count()) throw new Error("error reason still shown after success");
});
await step("share-results-auto-after-submit", async () => {
  // 结果对访客可见：提交后自动切到结果（同页展开），选项显示 OpenUI 标签，我的选择有确认标记
  await page.getByRole("region", { name: "结果" }).waitFor();
  await page.locator("td", { hasText: "小明" }).waitFor();
  await page.locator(".tally-title[data-col=score]", { hasText: "这份报告对你有帮助吗？" }).waitFor();
  await page.locator(".tally-row[data-mine]", { hasText: "有帮助" }).waitFor();
  // 右栏「查看全部结果」变成展开态
  await page.getByRole("button", { name: "收起结果", expanded: true }).waitFor();
  await page.screenshot({ path: `${OUT}/share-results.png`, fullPage: true });
});
await step("share-anon-locked-after-reload", async () => {
  // 匿名访客：localStorage 记住这一版已提交，刷新后原题锁定
  await page.reload();
  await page.getByText("2026 Q3 运营报告").first().waitFor();
  await page.locator("button[data-locked]", { hasText: "已提交（第 1 版）" }).waitFor();
  if ((await page.getByRole("radio", { name: "有帮助" }).getAttribute("aria-checked")) !== "true") throw new Error("chip not prefilled");
  if (!(await page.getByRole("radio", { name: "一般" }).evaluate((e) => e.className.includes("opacity-45")))) throw new Error("other chip not dimmed");
  if (await page.locator("#relay-nick").count()) throw new Error("nickname bar shown when locked");
});
await step("share-password-unlock", async () => {
  await page.goto(BASE + PW);
  await page.getByText("需要密码").waitFor();
  await page.fill("input[type=password]", "bad");
  await page.getByRole("button", { name: "解锁" }).click();
  await page.getByText("密码错误").waitFor();
  await page.fill("input[type=password]", "1234");
  await page.getByRole("button", { name: "解锁" }).click();
  await page.getByText("待确认的发布清单").waitFor();
});
await step("html-anon-nickname", async () => {
  await page.goto(BASE + "/");
  await page.evaluate(() => localStorage.removeItem("relay_nickname"));
  await page.goto(BASE + "/pages/" + IDS["示例：html 表单"]);
  const el = page.locator("iframe.html-frame");
  if ((await el.getAttribute("sandbox")) !== "allow-scripts allow-forms") throw new Error("iframe sandbox attr");
  const src = new URL(await el.getAttribute("src"));
  if (src.origin === new URL(BASE).origin) throw new Error("frame served from main origin: " + src.origin);
  await page.frameLocator("iframe.html-frame").getByRole("button", { name: "提交" }).waitFor();
  const fr = page.frames().find((f) => f.url().startsWith(src.origin));
  if ((await fr.evaluate(() => self.origin)) !== "null") throw new Error("iframe origin not opaque");
  const frame = page.frameLocator("iframe.html-frame");
  await frame.getByRole("button", { name: "提交" }).click();
  await page.waitForFunction(() => document.activeElement?.id === "relay-nick", null, { timeout: 5000 });
  await page.fill("#relay-nick", "阿花");
  await frame.getByRole("button", { name: "提交" }).click();
  await toast("已提交（#1）");
});
await step("html-anon-locked-after-reload", async () => {
  // HTML 页面：外壳把 localStorage 里的提交经 relay:init 交给桥接脚本，表单回填并锁定
  await page.reload();
  const frame = page.frameLocator("iframe.html-frame");
  await frame.locator("form[data-kanban-status=submitted]").waitFor();
  await frame.getByRole("button", { name: "已提交（第 1 版）" }).waitFor();
  if (!(await frame.locator("select[name=color]").isDisabled())) throw new Error("html select not disabled");
});
await step("table-example-submit", async () => {
  await page.goto(BASE + "/pages/" + IDS["示例：table.openui"]);
  await page.getByText("待确认的发布清单").waitFor();
  await page.getByText("支付回调重试").last().click();
  await page.getByRole("button", { name: "确认" }).click();
  await toast("已提交");
  await page.screenshot({ path: `${OUT}/table.png`, fullPage: true });
});
await step("login", async () => {
  await page.goto(BASE + "/pages/does-not-exist/results");
  await page.waitForURL(/\/login\?next=/);
  await page.getByLabel("用户名或邮箱", { exact: true }).fill("demo@example.com");
  await page.fill("input[type=password]", "password1234");
  await page.getByRole("button", { name: "登录" }).click();
  await page.waitForURL(/does-not-exist\/results/);
});
await step("org-project-pages", async () => {
  await page.goto(BASE + "/o/demo");
  await page.locator("main").getByText("演示项目").click();
  await page.waitForURL((u) => u.pathname === "/" && u.searchParams.get("project") === "demo");
  await page.getByRole("navigation", { name: "模块" }).getByRole("link", { name: /看板/ }).click();
  await page.locator(".tile-title", { hasText: "示例：vote.openui" }).waitFor();
  await page.screenshot({ path: `${OUT}/project.png`, fullPage: true });
});
let voteUrl;
const rail = () => page.getByRole("complementary", { name: "页面信息" });
/** 票卡：按选项完整标签（radio/checkbox 的 aria-label，如「B. NATS」）找到整张卡 */
const ticket = (p, label) => p.locator("[data-ticket]").filter({ has: p.getByRole("radio", { name: label, exact: true }) });
/** 原题锁定：label 票卡选中（data-on，带「你投的/你选的」标签），其余置灰（data-dim），提交按钮「已提交（第 N 版）」，表单控件 inert */
async function assertLocked(p, label, version) {
  await p.locator("button[data-locked]", { hasText: `已提交（第 ${version} 版）` }).waitFor();
  const opts = await p.locator("[role=form] [data-ticket]").evaluateAll((ls) => ls.map((l) => [l.querySelector("[aria-label]")?.getAttribute("aria-label"), l.hasAttribute("data-on"), l.hasAttribute("data-dim"), /你(投|选)的/.test(l.textContent)]));
  const on = opts.filter(([t]) => t === label);
  if (!on.length || !on.every(([, sel, dim, tag]) => sel && !dim && tag)) throw new Error("selected ticket not highlighted: " + JSON.stringify(opts));
  if (!opts.filter(([t]) => t !== label).every(([, sel, dim]) => !sel && dim)) throw new Error("other tickets not dimmed: " + JSON.stringify(opts));
  // 已提交：所有输入控件都在 inert 里（票卡只 inert 控件，投票人名单仍可交互）
  if (await p.locator("fieldset[data-locked] :is(input, textarea, button, [role=radio], [role=checkbox]):not([inert] *)").count()) throw new Error("locked form not inert");
}
await step("vote-submit-logged-in", async () => {
  await page.locator(".tile-title", { hasText: "示例：vote.openui" }).click();
  await page.getByText("技术选型投票").waitFor();
  voteUrl = page.url();
  if (await page.locator("#relay-nick").count()) throw new Error("logged-in user should not see nickname");
  await ticket(page, "B. NATS").click();
  await page.locator("textarea").first().fill("部署简单");
  await page.getByRole("button", { name: "提交" }).click();
  await toast("已提交（#1）");
  // 提交后自动显示结果（结果对查看者可见）
  await page.getByRole("region", { name: "结果" }).waitFor();
  await page.locator(".tally-row[data-mine]", { hasText: "B. NATS" }).waitFor();
  // 原题锁定（内容一直在上方）：选中票卡高亮、其余置灰，按钮「已提交（第 1 版）」；题头锁定提示卡写明选择
  await assertLocked(page, "B. NATS", 1);
  await page.locator(".locknote", { hasText: "B. NATS" }).waitFor();
  // 票卡上显示比例：每张卡都有「N 票 · P%」，我投的卡 1 票 100%
  await ticket(page, "B. NATS").locator(".ticket-num", { hasText: "1 票 · 100%" }).waitFor();
  if ((await page.locator("[data-ticket] .ticket-num").count()) !== 3) throw new Error("ticket ratios missing");
  // 「你的回答」卡
  await page.getByRole("heading", { name: "你的回答" }).waitFor();
});
await step("vote-locked-after-reload-and-duplicate-rejected", async () => {
  await page.reload();
  await page.getByText("技术选型投票").waitFor();
  await assertLocked(page, "B. NATS", 1);
  if ((await page.locator("textarea").first().inputValue()) !== "部署简单") throw new Error("textarea not prefilled");
  // 同一版本重复提交：服务端 409 already_submitted
  const r = await fetch(`${BASE}/api/pages/${voteUrl.split("/").pop()}/responses`, { method: "POST",
    headers: { "Content-Type": "application/json", Cookie: demo.cookie, "X-CSRF-Token": demo.csrf },
    body: JSON.stringify({ data: { action: "提交", form: "vote", values: { choice: "A" }, params: {} } }) });
  const j = await r.json();
  if (r.status !== 409 || j.error?.code !== "already_submitted") throw new Error(`duplicate → ${r.status} ${JSON.stringify(j)}`);
});
await step("vote-default-value-submit", async () => {
  // 默认选中项不改直接提交：不报「必填」，提交值即默认项，原题回填锁定显示该默认项
  const id = IDS["默认值投票"];
  await page.goto(BASE + "/pages/" + id);
  await page.getByText("技术选型投票").waitFor();
  await ticket(page, "B. NATS").and(page.locator("[data-on]")).waitFor();
  await page.getByRole("button", { name: "提交" }).click();
  await toast("已提交（#1）");
  await assertLocked(page, "B. NATS", 1);
  const mine = await call(demo, "GET", `/pages/${id}/responses`);
  const v = mine.responses?.[0]?.data?.values;
  if (v?.choice !== "B" || JSON.stringify(v?.score) !== "[4]") throw new Error("submitted values " + JSON.stringify(v));
  await page.reload();
  await assertLocked(page, "B. NATS", 1);
});
await step("vote-draft", async () => {
  // 保存草稿只存本浏览器：刷新后恢复、服务端无回复；提交后回复数为 1、草稿清除
  const id = IDS["草稿投票"];
  const draftKey = `relay_draft_${id}_v1`;
  await page.goto(BASE + "/pages/" + id);
  await page.getByText("技术选型投票").waitFor();
  await ticket(page, "A. Kafka").click();
  await page.locator("textarea").first().fill("草稿理由");
  await page.getByRole("button", { name: "保存草稿" }).click();
  await toast("草稿已保存（仅存本浏览器）");
  await page.reload();
  await toast("已恢复草稿");
  await ticket(page, "A. Kafka").and(page.locator("[data-on]")).waitFor();
  if ((await page.locator("textarea").first().inputValue()) !== "草稿理由") throw new Error("draft textarea not restored");
  const before = await call(demo, "GET", `/pages/${id}/responses`);
  if (before.responses?.length) throw new Error("draft reached server: " + before.responses.length);
  await page.getByRole("button", { name: "提交", exact: true }).click();
  await toast("已提交（#1）");
  await assertLocked(page, "A. Kafka", 1);
  if (await page.getByRole("button", { name: "保存草稿" }).count()) throw new Error("draft button shown after submit");
  const after = await call(demo, "GET", `/pages/${id}/responses`);
  const v = after.responses?.[0]?.data?.values;
  if (after.responses?.length !== 1 || v?.choice !== "A" || v?.comment !== "草稿理由") throw new Error("responses " + JSON.stringify(after.responses));
  if ((await page.evaluate((k) => localStorage.getItem(k), draftKey)) !== null) throw new Error("draft not cleared");
});
await step("copy-link", async () => {
  await rail().getByRole("button", { name: "复制链接" }).click();
  await toast("已复制链接");
  const got = await page.evaluate(() => navigator.clipboard.readText());
  if (got !== page.url()) throw new Error("clipboard " + got);
});
await step("results-page", async () => {
  await page.goto(voteUrl + "/results");
  await page.locator(".tally-title[data-col=choice]", { hasText: "方案" }).waitFor();
  // 计数有 450ms 滚动动画，等到终值
  const n = page.locator(".tally-row", { hasText: "B. NATS" }).locator(".tally-n").first();
  await n.filter({ hasText: /^1$/ }).waitFor({ timeout: 3000 }).catch(async () => { throw new Error("tally B = " + (await n.textContent())); });
  await page.screenshot({ path: `${OUT}/results.png`, fullPage: true });
});
await step("results-live-update", async () => {
  const id = voteUrl.split("/").pop();
  // 另开一个匿名上下文按契约提交（public 页面），结果页应经 SSE 实时追加
  const r = await fetch(`${BASE}/api/pages/${id}/responses`, { method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ nickname: "路人", data: { action: "提交", form: "vote", values: { choice: "C", seq: "撞名" }, params: {} } }) });
  if (r.status !== 201) throw new Error("submit " + r.status);
  await page.locator("td", { hasText: /^C\. PostgreSQL/ }).waitFor({ timeout: 5000 });
});
await step("csv-matches-table", async () => {
  const id = voteUrl.split("/").pop();
  const [t, c] = [await tableCols(), await csvCols(id)];
  // 网页明细隐藏 OpenUI 内部表单名 form 列、action 显示为「操作」；其余列与 CSV 一致，CSV 本身不变
  if (!c.includes("form") || t.includes("form")) throw new Error(`form column: table ${t} csv ${c}`);
  if (JSON.stringify(t) !== JSON.stringify(c.filter((x) => x !== "form")) || !c.includes("values.seq")) throw new Error(`table ${t} ≠ csv ${c}`);
  if ((await page.locator("table thead th[data-col=action]").textContent()) !== "操作") throw new Error("action header not localized");
});
await step("versions-resubmit-and-history", async () => {
  const id = voteUrl.split("/").pop();
  // 更新内容 → 第 2 版：重新进入工作台待办，详情提示可以重新提交
  await call(demo, "PATCH", `/pages/${id}`, { content: vote.replace("每次点击「提交」记一票。", "第二版：补充了评估维度。") });
  await page.goto(BASE + "/");
  await expandTodo(page);
  await page.locator("#todo-list li", { hasText: "示例：vote.openui" }).getByRole("link", { name: /^(投票|填写)$/ }).waitFor();
  await page.goto(voteUrl);
  await page.getByText("第二版：补充了评估维度。").waitFor();
  await page.getByText("页面已更新到第 2 版，可以重新提交。").waitFor();
  if (await page.locator("button[data-locked]").count()) throw new Error("v2 should not be locked");
  await ticket(page, "A. Kafka").click();
  await page.getByRole("button", { name: "提交" }).click();
  await toast("已提交");
  await assertLocked(page, "A. Kafka", 2);
  await page.screenshot({ path: `${OUT}/locked-v2.png`, fullPage: true });
  // ?version=1：旧内容、只读，显示我当时的选择
  await page.goto(voteUrl + "?version=1");
  await page.getByText("你在看第 1 版，当前是第 2 版。历史版本只读。").waitFor();
  await page.getByText("每次点击「提交」记一票。").waitFor();
  if (await page.getByText("第二版：补充了评估维度。").count()) throw new Error("v1 shows v2 content");
  await assertLocked(page, "B. NATS", 1);
  await page.screenshot({ path: `${OUT}/history-v1.png`, fullPage: true });
  await page.getByRole("combobox", { name: "版本" }).waitFor();
  await page.getByRole("button", { name: "回到最新版" }).click();
  await page.waitForURL(voteUrl);
  await page.getByText("第二版：补充了评估维度。").waitFor();
});
await step("detail-rail-version-switch", async () => {
  // 右栏版本列表：点第 1 版 → ?version=1 只读历史；点当前版本回来
  const versions = rail().getByRole("heading", { name: "版本" }).locator("xpath=..");
  await versions.getByRole("button", { name: /第 1 版/ }).click();
  await page.waitForURL(/\?version=1$/);
  await page.getByText("你在看第 1 版，当前是第 2 版。历史版本只读。").waitFor();
  await versions.locator("button[aria-current]", { hasText: "第 1 版" }).waitFor();
  await versions.getByRole("button", { name: /当前版本/ }).click();
  await page.waitForURL(voteUrl);
  await page.getByText("第二版：补充了评估维度。").waitFor();
});
await step("html-frame-submit", async () => {
  await page.goto(BASE + "/board?project=demo");
  await page.locator(".tile-title", { hasText: "示例：html 表单" }).click();
  const frame = page.frameLocator("iframe.html-frame");
  await frame.getByRole("button", { name: "提交" }).waitFor();
  // 列表标题 → 页面走 View Transition，过渡期间（≤ 600ms）iframe 收不到点击，等过渡结束
  await page.waitForFunction(() => !document.getAnimations().some((a) => a.effect?.pseudoElement?.startsWith("::view-transition")));
  page.once("dialog", (d) => d.accept());
  await frame.getByRole("button", { name: "提交" }).click();
  await toast("已提交（#2）");
  const h = await page.locator("iframe.html-frame").evaluate((e) => e.style.height);
  if (parseInt(h) < 900) throw new Error("resize not applied: " + h);
  await page.goto(BASE + `/pages/${IDS["示例：html 表单"]}/results`);
  await page.locator("td", { hasText: "a; b" }).first().waitFor();
  const [t, c] = [await tableCols(), await csvCols(IDS["示例：html 表单"])];
  if (JSON.stringify(t) !== JSON.stringify(c)) throw new Error(`table ${t} ≠ csv ${c}`);
});
await step("links-create", async () => {
  await page.goto(voteUrl + "/links");
  await page.getByRole("button", { name: "新建链接" }).click(); // 列表页只放列表，新建在弹窗里
  await page.getByRole("dialog", { name: "新建链接" }).getByRole("button", { name: "创建链接" }).click();
  await page.getByText("链接只显示这一次").waitFor();
});
await step("tokens-create", async () => {
  await page.goto(BASE + "/settings/tokens");
  await page.getByRole("button", { name: "新建令牌" }).click(); // 新建在弹窗里
  await page.fill("input[placeholder*=笔记本]", "test");
  await page.getByRole("button", { name: "创建令牌" }).click();
  await page.getByText("令牌只显示这一次").waitFor();
  await page.getByRole("button", { name: "复制提示词" }).waitFor(); // 安装 / 升级提示词
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "撤销" }).first().waitFor();
});
await step("tokens-clear-scope", async () => {
  const { pat } = await call(demo, "POST", "/tokens", {
    name: "范围测试令牌", scopes: ["publish"], org_id: org.id, project_id: project.id,
  });
  await page.goto(BASE + "/settings/tokens");
  const row = page.getByRole("row").filter({ hasText: pat.name });
  const dialog = page.getByRole("dialog", { name: /^编辑令牌/ });
  const open = () => row.getByRole("button", { name: "编辑" }).click();
  const save = async () => {
    await dialog.getByRole("button", { name: "保存" }).click();
    await dialog.waitFor({ state: "hidden" });
    return (await call(demo, "GET", "/tokens")).items.find(({ id }) => id === pat.id);
  };
  await open();
  await dialog.getByRole("combobox", { name: "限定项目" }).click();
  await page.getByRole("option", { name: "不限项目", exact: true }).click();
  const orgOnly = await save();
  if (orgOnly.org.id !== org.id || orgOnly.project !== null) throw new Error("清除项目限制应保留组织");
  await row.getByRole("cell", { name: org.name, exact: true }).waitFor();

  await open();
  await dialog.getByRole("combobox", { name: "限定项目" }).click();
  await page.getByRole("option", { name: project.name, exact: true }).click();
  await dialog.getByRole("combobox", { name: "限定组织" }).click();
  await page.getByRole("option", { name: "不限组织", exact: true }).click();
  const unrestricted = await save();
  if (unrestricted.org !== null || unrestricted.project !== null) throw new Error("清除组织限制应同时清除项目");
  await row.getByRole("cell", { name: "全部组织", exact: true }).waitFor();
});
await step("page-meta-edit", async () => {
  // 页面设置在详情页操作条「管理」里；改为公开要在对话框里确认
  await page.goto(BASE + "/pages/" + IDS["仅项目可见"]);
  await rail().getByRole("button", { name: "管理" }).click();
  await page.getByRole("dialog", { name: "管理页面" }).waitFor();
  await page.getByRole("combobox", { name: "可见性" }).click(); // 页面设置异步加载，按名字等到它出现
  await page.getByRole("option", { name: "公开（持链接即可）" }).click();
  await page.getByRole("button", { name: "保存" }).click();
  await page.getByRole("alertdialog").getByText("改为公开？").waitFor();
  await page.getByRole("button", { name: "取消" }).click();
  await page.getByRole("alertdialog").waitFor({ state: "detached" });
  await page.getByRole("combobox", { name: "可见性" }).click(); // 页面设置异步加载，按名字等到它出现
  await page.getByRole("option", { name: "项目成员" }).click();
  await page.getByRole("button", { name: "保存" }).click();
  await toast("已保存");
  await page.getByRole("button", { name: "删除页面" }).click();
  await page.getByRole("alertdialog").getByText("删除页面「仅项目可见」？").waitFor();
  await page.getByRole("button", { name: "取消" }).click();
  await page.getByRole("alertdialog").waitFor({ state: "detached" });
  await page.keyboard.press("Escape");
  await page.getByRole("dialog", { name: "管理页面" }).waitFor({ state: "detached" });
});
await step("project-group-create", async () => {
  // 项目页「成员与权限」→ 新建项目群组：出现在列表里，标「项目群组」，成员数 1（创建者自动加入）
  // 新建在弹窗里；群组成员管理是独立页面（带返回、URL 可直达）
  await page.goto(BASE + "/o/demo/p/demo?tab=members");
  await page.getByRole("button", { name: "新建项目群组" }).click();
  await page.fill("input[placeholder*=前端组]", "前端组");
  await page.getByRole("button", { name: "创建群组" }).click();
  await toast("已创建项目群组");
  const row = page.locator(".list-row", { hasText: "前端组" });
  await row.getByText("项目群组").waitFor();
  await row.locator(".list-stat", { hasText: "1" }).waitFor();
  await page.screenshot({ path: `${OUT}/project-groups.png`, fullPage: true });
  await row.getByRole("link", { name: "成员" }).click();
  await page.waitForURL(/\/o\/demo\/groups\/[0-9a-f-]+$/);
  await page.getByRole("heading", { name: "前端组" }).waitFor();
  await page.getByText("demo@example.com").waitFor();
  await page.getByRole("button", { name: "添加成员" }).click();
  await page.getByRole("dialog", { name: "添加成员" }).waitFor();
  await page.keyboard.press("Escape");
  await page.getByRole("link", { name: "返回" }).click();
  await page.waitForURL((u) => u.pathname === "/" && u.searchParams.get("project") === "demo" && u.searchParams.get("tab") === "members");
});
await step("page-meta-project-group", async () => {
  // 页面设置的群组候选：本项目群组在前（带「本项目」），再组织级群组；选本项目群组保存
  await page.goto(BASE + "/pages/" + IDS["仅项目可见"]);
  await rail().getByRole("button", { name: "管理" }).click();
  const dlg = page.getByRole("dialog", { name: "管理页面" });
  await dlg.getByRole("combobox", { name: "可见性" }).click();
  await page.getByRole("option", { name: "指定群组" }).click();
  await dlg.getByText("前端组（本项目）").waitFor();
  const labels = await dlg.locator("[data-slot=checkbox]").evaluateAll((cs) => cs.map((c) => c.parentElement.textContent));
  if (labels[0] !== "前端组（本项目）" || !labels.includes("评审组")) throw new Error("group candidates: " + JSON.stringify(labels));
  await dlg.getByText("前端组（本项目）").click();
  await dlg.getByRole("button", { name: "保存" }).click();
  await toast("已保存");
  const pg = await call(demo, "GET", `/pages/${IDS["仅项目可见"]}`);
  const groups = (await call(demo, "GET", `/projects/${project.id}/groups`)).items;
  const fe = groups.find((g) => g.name === "前端组");
  if (pg.visibility !== "groups" || pg.group_ids.join() !== fe.id || !fe.active) throw new Error("saved: " + JSON.stringify([pg.visibility, pg.group_ids, fe]));
  await page.keyboard.press("Escape");
  // 恢复原状，不影响后面的权限场景
  await call(demo, "PATCH", `/pages/${IDS["仅项目可见"]}`, { visibility: "project" });
});
await step("read-only-no-submit", async () => {
  await page.goto(BASE + "/pages/" + IDS["只读报告"]);
  await page.getByText("技术选型投票").waitFor();
  await page.getByText("报告", { exact: true }).first().waitFor(); // 题头面包屑里的类型
  if (await page.getByRole("button", { name: "提交" }).count()) throw new Error("read-only page shows submit button");
  if (await page.getByRole("button", { name: /查看全部结果/ }).count()) throw new Error("read-only page shows results button");
  if (await page.getByText("不接受提交").count()) throw new Error("read-only page shows block notice");
  await page.screenshot({ path: `${OUT}/read-only.png`, fullPage: true });
});
await step("read-only-anon-no-nickname", async () => {
  const c2 = await browser.newContext();
  const p = await c2.newPage();
  watch(p);
  try {
    await p.goto(BASE + "/pages/" + IDS["只读报告"]);
    await p.getByText("技术选型投票").waitFor();
    if (await p.locator("#relay-nick").count()) throw new Error("read-only page shows nickname input");
    if (await p.getByRole("button", { name: "提交" }).count()) throw new Error("read-only page shows submit button");
  } finally { await c2.close(); }
});
await step("generated-by-meta", async () => {
  await page.goto(BASE + "/pages/" + IDS["只读报告"]);
  await page.locator(".band").getByText("Claude Opus 5.5 生成", { exact: true }).waitFor();
  await page.goto(BASE + "/pages/" + IDS["流程图"]); // 未带 model
  await page.getByText("需求流程").waitFor();
  if (await page.locator(".band").getByText(/ 生成$/).count()) throw new Error("page without model shows generated_by");
  await page.goto(BASE + "/board?project=demo");
  await page.locator(".tile").getByText("Claude Opus 5.5", { exact: true }).first().waitFor(); // 卡片底部只写模型名（带星标图标）
});
await step("mermaid-diagram", async () => {
  await page.goto(BASE + "/pages/" + IDS["流程图"]);
  await page.locator(".diagram-svg svg").first().waitFor({ timeout: 15000 });
  await page.getByText("需求流程").waitFor();
  const labels = await page.locator(".diagram-svg svg").first().textContent();
  if (!labels.includes("评审") || !labels.includes("发布")) throw new Error("diagram labels missing: " + labels);
  await page.screenshot({ path: `${OUT}/flowchart.png`, fullPage: true });
  await page.getByRole("button", { name: "放大查看" }).click();
  await page.locator("[role=dialog] .diagram-svg svg").first().waitFor();
  await page.keyboard.press("Escape");
});
await step("knowledge-toc", async () => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(BASE + "/pages/" + IDS["知识库"]);
  const toc = page.getByRole("navigation", { name: "目录" });
  await toc.waitFor();
  const items = await toc.locator("a").allTextContents();
  if (JSON.stringify(items) !== JSON.stringify(["安装", "Linux", "配置", "常见问题"])) throw new Error("toc " + items);
  await page.screenshot({ path: `${OUT}/knowledge.png`, fullPage: true });
  await page.setViewportSize({ width: 1200, height: 900 });
});
await step("api-doc", async () => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.evaluate(() => localStorage.removeItem("tk.apidoc.lang"));
  await page.goto(BASE + "/pages/" + IDS["支付接口文档"]);
  const card = page.locator("[data-endpoint='POST /orders']");
  await card.waitFor();
  // 目录：分组 + method 色块，搜索过滤
  const nav = page.getByRole("navigation", { name: "接口目录" });
  await nav.getByPlaceholder(/搜索/).fill("退款");
  if ((await nav.locator("a").count()) !== 1) throw new Error("search filter");
  await nav.getByPlaceholder(/搜索/).fill("");
  // 切语言：代码随之变化，并记住选择
  await card.getByRole("tab", { name: "Python" }).click();
  const code = card.getByTestId("code");
  if (!(await code.textContent()).includes("requests.post(")) throw new Error("python code");
  if ((await page.evaluate(() => localStorage.getItem("tk.apidoc.lang"))) !== "python") throw new Error("lang not stored");
  // 复制代码：剪贴板 = 代码原文
  await card.locator(".code-block").filter({ has: page.getByTestId("code") }).getByRole("button", { name: "复制代码" }).click();
  await toast("已复制 Python 代码");
  if ((await page.evaluate(() => navigator.clipboard.readText())) !== (await code.textContent())) throw new Error("clipboard code");
  // 切环境：Base URL 与代码里的地址随之变化；复制完整 URL
  await page.getByRole("radio", { name: "生产" }).click();
  if ((await page.getByTestId("base-url").textContent()) !== "https://api.pay.example.com/v1") throw new Error("base url");
  if (!(await code.textContent()).includes(`"https://api.pay.example.com/v1/orders"`)) throw new Error("code url after env switch");
  const q = page.locator("[data-endpoint='GET /orders/{order_id}']");
  await q.getByRole("button", { name: "复制完整 URL" }).click();
  if ((await page.evaluate(() => navigator.clipboard.readText())) !== "https://api.pay.example.com/v1/orders/o%201") throw new Error("copy url");
  // 复制参数名
  await card.getByRole("button", { name: "复制参数名 amount" }).click();
  if ((await page.evaluate(() => navigator.clipboard.readText())) !== "amount") throw new Error("copy param");
  await page.reload();
  await page.locator("[data-endpoint='POST /orders']").getByRole("tab", { name: "Python", selected: true }).waitFor();
  if (await page.getByRole("button", { name: "提交" }).count()) throw new Error("api doc shows submit");
  await page.screenshot({ path: `${OUT}/api-doc.png`, fullPage: true });
  // 窄屏：目录收进折叠块，无横向滚动
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByText("接口目录").first().waitFor();
  if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) throw new Error("api doc horizontal overflow at 390px");
  await page.screenshot({ path: `${OUT}/api-doc-390.png`, fullPage: true });
  await page.setViewportSize({ width: 1200, height: 900 });
  // 卡片：类型名与接口数
  await page.goto(BASE + "/board?project=demo");
  const tile = page.locator(".tile", { hasText: "支付接口文档" });
  await tile.getByText("接口文档", { exact: true }).waitFor();
  await tile.getByText("3 个", { exact: true }).waitFor();
});
await step("list-filter-chips", async () => {
  await page.goto(BASE + "/board?project=demo");
  await page.locator(".tile-title", { hasText: "示例：vote.openui" }).waitFor();
  const filters = page.getByRole("group", { name: "筛选" });
  const titles = async () => (await page.locator(".tile-title").allTextContents()).sort();
  // 类型分段（按钮文字带计数，如「报告 1」）
  await filters.getByRole("button", { name: /^报告/ }).click();
  // 切换时旧格子淡出（layout 重排），等格子真正变成 1 个再断言
  await page.waitForFunction(() => document.querySelectorAll(".tile-title").length === 1);
  let t = await titles();
  if (JSON.stringify(t) !== JSON.stringify(["只读报告"])) throw new Error("报告: " + t);
  if (!(await filters.getByRole("button", { pressed: true }).textContent()).startsWith("报告")) throw new Error("pressed chip");
  await filters.getByRole("button", { name: /^全部/ }).click();
  await page.locator(".tile-title", { hasText: "支付接口文档" }).waitFor();
  await page.screenshot({ path: `${OUT}/project-filter.png`, fullPage: true });
  // 只读页面在看板可见，但不应进入工作台待办。
  await page.goto(BASE + "/?project=demo");
  await expandTodo(page);
  await page.locator("#todo-list li", { hasText: "评审组可见" }).getByRole("link", { name: /^(投票|填写)$/ }).waitFor();
  const readOnly = ["只读报告", "流程图", "知识库", "支付接口文档"];
  const pending = await page.locator("#todo-list li b").allTextContents();
  if (pending.some((title) => readOnly.includes(title))) throw new Error("只读页面进入等我处理：" + pending);
});

await step("tab-in-url", async () => {
  await page.goto(BASE + "/o/demo/p/demo");
  await page.getByRole("tab", { name: "成员与群组" }).click();
  await page.waitForURL((u) => u.searchParams.get("tab") === "members");
  await page.reload();
  await page.getByRole("tab", { name: "成员与群组", selected: true }).waitFor();
  await page.getByText("项目群组").first().waitFor();
  await page.goto(BASE + "/o/demo?tab=members");
  await page.getByRole("tab", { name: "成员", exact: true, selected: true }).waitFor();
});
await step("cmdk-search-jump", async () => {
  await page.goto(BASE + "/board");
  await page.locator(".tile").first().waitFor();
  await page.keyboard.press("Control+k");
  await page.getByPlaceholder("搜索项目、页面，或输入操作").fill("vote.openui");
  await page.getByRole("option", { name: /示例：vote\.openui/ }).click();
  await page.waitForURL(voteUrl);
  await page.getByText("技术选型投票").waitFor();
  // 顶栏搜索框也能打开命令栏
  await page.getByRole("button", { name: "搜索页面" }).click();
  await page.getByPlaceholder("搜索项目、页面，或输入操作").waitFor();
  await page.screenshot({ path: `${OUT}/command.png` });
  await page.keyboard.press("Escape");
});
await step("todo-count-after-submit", async () => {
  await page.goto(BASE + "/");
  const todo = page.getByRole("region", { name: "等我处理" });
  const count = todo.locator("b").first();
  await count.waitFor();
  const before = parseInt(await count.textContent());
  await expandTodo(page);
  await todo.locator("li", { hasText: "评审组可见" }).waitFor();
  await page.goto(BASE + "/pages/" + IDS["评审组可见"]);
  await ticket(page, "A. Kafka").click();
  await page.getByRole("button", { name: "提交", exact: true }).click();
  await toast("已提交");
  await page.goto(BASE + "/");
  await page.waitForFunction((b) => parseInt(document.querySelector("#todo b")?.textContent) === b - 1, before);
  await todo.locator("li").first().waitFor();
  if (await todo.locator("li", { hasText: "评审组可见" }).count()) throw new Error("已提交页面仍在待办里");
});
await step("activity-rail", async () => {
  // 活动图表已从工作台移到数据统计页（系统 → 新增趋势），支持切成表格。
  await page.goto(BASE + "/stats?tab=sys");
  const activity = page.locator("section").filter({ has: page.getByRole("heading", { name: "新增趋势", exact: true }) });
  await activity.getByRole("button", { name: "表格", exact: true }).click();
  await activity.getByRole("table").waitFor();
  await activity.getByRole("columnheader", { name: "页面", exact: true }).waitFor();
  await page.screenshot({ path: `${OUT}/home-activity.png` });
});
await step("closed-page-not-submittable", async () => {
  if (!CLOSING) return console.log("     skip: 后端未返回 closes_at");
  // 轮询 view 直到截止生效（建页时设的是 3 秒后）
  const deadline = Date.now() + 10000;
  let v;
  do {
    v = await call(demo, "GET", `/pages/${CLOSING}/view`);
    if (v.submit_block_reason === "closed") break;
    await new Promise((ok) => setTimeout(ok, 250));
  } while (Date.now() < deadline);
  if (v.submit_block_reason !== "closed" || v.can_submit) throw new Error("view not closed: " + JSON.stringify([v.can_submit, v.submit_block_reason]));
  const res = await fetch(`${BASE}/api/pages/${CLOSING}/responses`, { method: "POST",
    headers: { "Content-Type": "application/json", Cookie: demo.cookie, "X-CSRF-Token": demo.csrf },
    body: JSON.stringify({ data: { action: "提交", form: "vote", values: { choice: "A" }, params: {} } }) });
  const j = await res.json();
  if (res.status !== 409 || !["closed", "responses_closed"].includes(j.error?.code)) throw new Error(`closed submit → ${res.status} ${JSON.stringify(j)}`);
  await page.goto(BASE + "/pages/" + CLOSING);
  await page.getByText("已截止，不再接受提交").waitFor();
  await page.locator(".band", { hasText: "已截止" }).waitFor();
  if (await page.getByRole("button", { name: "提交" }).count()) throw new Error("closed page shows submit button");
  // 截止页不进「等我处理」
  await page.goto(BASE + "/");
  await expandTodo(page);
  if (await page.locator("#todo-list li", { hasText: "即将截止的投票" }).count()) throw new Error("截止页面仍在待办里");
});
await step("perm-outsider-404", async () => {
  const c2 = await browser.newContext();
  const p = await c2.newPage();
  watch(p);
  try {
    await login(p, "outsider@example.com");
    for (const t of ["仅项目可见", "评审组可见"]) {
      await p.goto(BASE + "/pages/" + IDS[t]);
      await p.getByText("页面不存在，或你没有查看权限。").waitFor();
    }
    await p.goto(BASE + "/pages/" + IDS["示例：vote.openui"]); // public 仍可见
    await p.getByText("技术选型投票").waitFor();
  } finally { await c2.close(); }
});
await step("perm-group-member", async () => {
  const c2 = await browser.newContext();
  const p = await c2.newPage();
  watch(p);
  try {
    await login(p, "member@example.com");
    await p.goto(BASE + "/pages/" + IDS["评审组可见"]);
    await p.getByText("技术选型投票").waitFor();
    await p.goto(BASE + "/pages/" + IDS["仅项目可见"]);
    await p.getByText("页面不存在，或你没有查看权限。").waitFor();
  } finally { await c2.close(); }
});
await step("perm-anon-login-hint", async () => {
  const c2 = await browser.newContext();
  const p = await c2.newPage();
  try {
    await p.goto(BASE + "/pages/" + IDS["仅项目可见"]);
    await p.getByText("页面不存在，或需要登录后才能查看。").waitFor();
  } finally { await c2.close(); }
});
await step("page-close-reopen", async () => {
  // 管理员在「管理」里关闭（二次确认）→ 成员看不到、临时链接失效 → 首页「已关闭」分段可找到 → 横幅「重新打开」→ 成员可见可投
  const id = IDS["关闭测试投票"];
  await page.goto(BASE + "/pages/" + id);
  await rail().getByRole("button", { name: "管理" }).click();
  await page.getByRole("dialog", { name: "管理页面" }).getByRole("button", { name: "关闭页面" }).click();
  await page.getByRole("alertdialog").getByText("关闭页面「关闭测试投票」？").waitFor();
  await page.getByRole("button", { name: "确认关闭" }).click();
  await toast("已关闭");
  await page.getByRole("dialog", { name: "管理页面" }).getByRole("button", { name: "关闭", exact: true }).click();
  await page.getByRole("dialog", { name: "管理页面" }).waitFor({ state: "detached" });
  await page.getByRole("status", { name: "页面已关闭" }).waitFor();
  const c2 = await browser.newContext();
  const p = await c2.newPage();
  watch(p);
  try {
    await p.goto(BASE + CLOSE_SHARE);
    await p.getByText("页面不存在，或需要登录后才能查看。").waitFor();
    await login(p, "member@example.com");
    await p.goto(BASE + "/pages/" + id);
    await p.getByText("页面不存在，或你没有查看权限。").waitFor();
    // 管理员：看板「已关闭」分段里有它，「全部」里没有
    await page.goto(BASE + "/board");
    const seg = page.getByRole("group", { name: "筛选" });
    await seg.getByRole("button", { name: /^全部/ }).waitFor();
    if (await page.locator(".tile-title", { hasText: "关闭测试投票" }).count()) throw new Error("closed page shown under 全部");
    await seg.getByRole("button", { name: /^已关闭/ }).click();
    await page.locator("article", { hasText: "关闭测试投票" }).getByText("已关闭").waitFor();
    await page.locator(".tile-title", { hasText: "关闭测试投票" }).click();
    await page.getByRole("status", { name: "页面已关闭" }).getByRole("button", { name: "重新打开" }).click();
    await toast("已重新打开");
    await page.getByRole("status", { name: "页面已关闭" }).waitFor({ state: "detached" });
    // 成员可见可投；临时链接恢复
    await p.goto(BASE + "/pages/" + id);
    await p.getByText("技术选型投票").waitFor();
    await ticket(p, "A. Kafka").click();
    await p.getByRole("button", { name: "提交" }).click();
    await p.locator(".toast", { hasText: "已提交（#1）" }).first().waitFor({ timeout: 5000 });
    const c3 = await browser.newContext();
    const a = await c3.newPage();
    try {
      await a.goto(BASE + CLOSE_SHARE);
      await a.getByText("技术选型投票").waitFor();
    } finally { await c3.close(); }
  } finally { await c2.close(); }
});
await step("admin-create-account-force-change", async () => {
  // 管理员在成员 tab 建账号（加入项目 + 群组，系统生成一次性密码）→ 新账号登录被要求改密码 → 改完进入首页
  const c2 = await browser.newContext();
  const p = await c2.newPage();
  watch(p);
  const c3 = await browser.newContext();
  const q = await c3.newPage();
  watch(q);
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + "/o/demo?tab=members");
    await p.getByRole("button", { name: "新建账号" }).click();
    const dlg = p.getByRole("dialog", { name: "新建账号" });
    await dlg.locator("input[type=email]").fill("newbie@example.com");
    await dlg.getByLabel("姓名").fill("Newbie");
    await dlg.getByText("演示项目", { exact: true }).click();
    await dlg.getByRole("combobox", { name: "演示项目 角色" }).waitFor();
    await dlg.getByText("评审组", { exact: true }).click();
    await dlg.getByRole("button", { name: "创建账号" }).click();
    const done = p.getByRole("dialog", { name: "账号已就绪" });
    await done.getByText("初始密码只显示这一次").waitFor();
    const pw = (await done.locator("code").innerText()).trim();
    if (pw.length < 16) throw new Error("generated password too short: " + pw);
    await p.screenshot({ path: `${OUT}/account-created.png` });
    await done.getByRole("button", { name: "关闭" }).click();
    await p.locator("tr", { hasText: "newbie@example.com" }).getByText("待改初始密码").waitFor();

    await q.goto(BASE + "/login");
    await q.getByLabel("用户名或邮箱", { exact: true }).fill("newbie@example.com");
    await q.fill("input[type=password]", pw);
    await q.getByRole("button", { name: "登录" }).click();
    await q.getByRole("heading", { name: "请先修改密码" }).waitFor();
    await q.screenshot({ path: `${OUT}/force-change-password.png` });
    await q.fill("input[autocomplete=current-password]", pw);
    await q.fill("input[autocomplete=new-password]", "newbie-pass-123");
    await q.getByRole("button", { name: "修改密码并进入" }).click();
    await q.getByRole("heading", { name: "请先修改密码" }).waitFor({ state: "detached" });
    await q.waitForURL((u) => u.pathname === "/");
    await q.goto(BASE + "/board");
    await q.getByText("评审组可见").first().waitFor(); // 群组授权生效：首页动态里能看到评审组页面
  } finally { await c2.close(); await c3.close(); }
});
await step("list-add-edit-dialogs", async () => {
  // 列表页只放列表 +「新增」+ 每行「编辑」：简单表单在弹窗里，复杂设置是独立页面
  await page.goto(BASE + "/o/demo?tab=members");
  const row = page.locator("tr", { hasText: "member@example.com" });
  await row.getByRole("button", { name: "编辑" }).click();
  const dlg = page.getByRole("dialog", { name: "修改 Member 的组织角色" });
  await dlg.getByRole("combobox", { name: "角色" }).waitFor();
  await page.screenshot({ path: `${OUT}/org-member-edit-dialog.png` });
  await dlg.getByRole("button", { name: "取消" }).click();
  await dlg.waitFor({ state: "detached" });
  await page.screenshot({ path: `${OUT}/org-members.png`, fullPage: true });
  await page.goto(BASE + "/o/demo");
  await page.locator("main").getByRole("button", { name: "新建项目", exact: true }).click();
  await page.getByRole("dialog", { name: "新建项目" }).waitFor();
  await page.keyboard.press("Escape");
  await page.goto(BASE + "/o/demo?tab=groups");
  await page.locator(".list-row", { hasText: "评审组" }).getByRole("button", { name: "编辑" }).click();
  await page.getByRole("dialog", { name: "编辑群组" }).waitFor();
  await page.keyboard.press("Escape");
  await page.goto(BASE + "/o/demo?tab=invites");
  await page.getByRole("button", { name: "新建邀请" }).click();
  await page.getByRole("dialog", { name: "发出邀请" }).getByRole("button", { name: "生成邀请链接" }).click();
  await page.getByText("邀请链接只显示这一次").waitFor();
  await page.keyboard.press("Escape");
  await page.goto(BASE + "/o/demo?tab=settings");
  await page.getByRole("button", { name: "编辑" }).click();
  await page.getByRole("dialog", { name: "编辑组织" }).waitFor();
  await page.keyboard.press("Escape");
  await page.goto(BASE + "/o/demo/p/demo?tab=settings");
  await page.getByRole("button", { name: "编辑" }).click();
  await page.getByRole("dialog", { name: "编辑项目" }).waitFor();
  await page.keyboard.press("Escape");
  await page.screenshot({ path: `${OUT}/project-settings.png`, fullPage: true });
  await page.goto(BASE + "/o/demo/p/demo?tab=members");
  await page.locator("tr", { hasText: "demo@example.com" }).getByRole("button", { name: "编辑" }).click();
  await page.getByRole("dialog", { name: /的项目角色$/ }).waitFor();
  await page.keyboard.press("Escape");
  await page.screenshot({ path: `${OUT}/project-members.png`, fullPage: true });
  // 非超管看不到「系统管理」，直接访问 /admin 显示无权限
  await page.getByRole("button", { name: "账号菜单" }).click();
  if (await page.getByRole("menuitem", { name: "系统管理" }).count()) throw new Error("non-superadmin sees 系统管理");
  await page.keyboard.press("Escape");
  await page.goto(BASE + "/admin");
  await page.getByRole("heading", { name: "无权访问" }).waitFor();
});
await step("superadmin-create-assign-disable", async () => {
  // 超管建账号并分配组织（项目 + 群组）→ 新账号登录改密 → 超管禁用 → 该账号被踢下线、不能再登录
  if (!process.env.SA_EMAIL) return console.log("skip: SA_EMAIL 未设置");
  const c2 = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const p = await c2.newPage();
  watch(p);
  const c3 = await browser.newContext();
  const q = await c3.newPage();
  watch(q);
  try {
    await p.goto(BASE + "/login");
    await p.getByLabel("用户名或邮箱", { exact: true }).fill(process.env.SA_EMAIL);
    await p.fill("input[type=password]", process.env.SA_PASSWORD);
    await p.getByRole("button", { name: "登录" }).click();
    await p.waitForURL((u) => !u.pathname.startsWith("/login"));
    await p.getByRole("button", { name: "账号菜单" }).click();
    await p.getByRole("menuitem", { name: "系统管理" }).click();
    await p.waitForURL(/\/admin$/);
    await p.locator("tr", { hasText: "demo@example.com" }).waitFor();
    await p.waitForTimeout(400); // 等路由淡入结束再截图
    await p.screenshot({ path: `${OUT}/admin-users.png`, fullPage: true });

    await p.getByRole("button", { name: "新增账号" }).click();
    const dlg = p.getByRole("dialog", { name: "新增账号" });
    await dlg.locator("input[type=email]").fill("ada@example.com");
    await dlg.getByLabel("姓名").fill("Ada");
    await dlg.getByRole("button", { name: "添加组织" }).click();
    await dlg.getByRole("combobox", { name: "组织", exact: true }).click();
    await p.getByRole("option", { name: "演示组织" }).click();
    await dlg.getByText("演示项目", { exact: true }).click();
    await dlg.getByRole("combobox", { name: "演示项目 角色" }).waitFor();
    await dlg.getByText("评审组", { exact: true }).click();
    await p.screenshot({ path: `${OUT}/admin-new-user-dialog.png` });
    await dlg.getByRole("button", { name: "创建账号" }).click();
    const done = p.getByRole("dialog", { name: "账号已就绪" });
    await done.getByText("初始密码只显示这一次").waitFor();
    const pw = (await done.locator("code").innerText()).trim();
    await done.getByRole("button", { name: "关闭" }).click();
    const row = p.locator("tr", { hasText: "ada@example.com" });
    await row.getByText("待改密").waitFor();

    await q.goto(BASE + "/login");
    await q.getByLabel("用户名或邮箱", { exact: true }).fill("ada@example.com");
    await q.fill("input[type=password]", pw);
    await q.getByRole("button", { name: "登录" }).click();
    await q.getByRole("heading", { name: "请先修改密码" }).waitFor();
    await q.fill("input[autocomplete=current-password]", pw);
    await q.fill("input[autocomplete=new-password]", "ada-pass-12345");
    await q.getByRole("button", { name: "修改密码并进入" }).click();
    await q.getByRole("heading", { name: "请先修改密码" }).waitFor({ state: "detached" });
    await q.waitForURL((u) => u.pathname === "/");
    await q.goto(BASE + "/board");
    await q.getByText("评审组可见").first().waitFor(); // 群组分配生效

    await row.getByRole("link", { name: "编辑" }).click();
    await p.waitForURL(/\/admin\/users\/[0-9a-f-]+$/);
    const org = p.getByRole("region", { name: "组织 演示组织" });
    await org.getByText("演示项目").waitFor();
    await org.getByText("评审组").waitFor();
    await p.waitForTimeout(400);
    await p.screenshot({ path: `${OUT}/admin-user-detail.png`, fullPage: true });
    p.once("dialog", (d) => d.accept());
    await p.getByRole("button", { name: "禁用账号" }).click();
    await p.getByText("已禁用", { exact: true }).first().waitFor();

    // 被禁用的账号：下一次请求即被踢回登录页；再登录提示已停用
    await q.goto(BASE + "/");
    await q.waitForURL(/\/login/);
    await q.getByLabel("用户名或邮箱", { exact: true }).fill("ada@example.com");
    await q.fill("input[type=password]", "ada-pass-12345");
    await q.getByRole("button", { name: "登录" }).click();
    await q.getByText("账号已被停用").waitFor();

    await p.getByRole("button", { name: "启用账号" }).click();
    await toast2(p, "已启用");
  } finally {
    await q.screenshot({ path: `${OUT}/admin-assigned-account.png`, fullPage: true }).catch(() => {});
    writeFileSync(`${OUT}/admin-assigned-account.txt`, await q.locator("body").innerText().catch(() => ""));
    await c2.close(); await c3.close();
  }
});
await step("task-tree-review", async () => {
  // 发布任务树 → 负责人勾选完成进入待评审 → 评审人驳回（必须填理由）→ 再提交 → 评审通过 → 进度更新
  const cm = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const pm = await cm.newPage();
  watch(pm);
  const cd = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const pd = await cd.newPage();
  watch(pd);
  const toastOn = (p, t) => p.locator(".toast", { hasText: t }).first().waitFor({ timeout: 5000 });
  const submit = async (note) => {
    await pm.goto(BASE + "/pages/" + TASKS);
    await pm.getByRole("button", { name: "勾选完成：接口联调" }).click();
    const dlg = pm.getByRole("dialog", { name: "完成并提交评审" });
    await dlg.getByLabel("完成说明").fill(note);
    await dlg.getByLabel("证据链接").fill("https://ci.example.com/run/1");
    await dlg.getByRole("button", { name: "提交评审" }).click();
    await toastOn(pm, "已提交评审");
    await pm.locator("li[data-task=api][data-status=in_review]").waitFor();
  };
  try {
    await login(pm, "member@example.com");
    // 父节点有未完成子任务：勾选圈提示不能提交
    await pm.goto(BASE + "/pages/" + TASKS);
    await pm.getByRole("tree", { name: "任务树" }).getByText("接口联调").waitFor();
    await submit("联调通过");
    await login(pd, "demo@example.com");
    // 首页卡片：待你评审 1 项
    await pd.goto(BASE + "/board");
    await pd.locator("article.tile", { hasText: "支付上线清单" }).getByText("待你评审 1 项").waitFor();
    await pd.goto(BASE + "/pages/" + TASKS);
    await pd.getByRole("region", { name: "待你评审" }).or(pd.locator("[aria-label=待你评审]")).getByText("接口联调").waitFor();
    await pd.locator("li[data-task=api]").getByRole("button", { name: "评审" }).click();
    const rd = pd.getByRole("dialog", { name: "评审任务" });
    await rd.getByText("联调通过").waitFor();
    await rd.getByRole("button", { name: "驳回" }).click();
    await rd.getByRole("alert").filter({ hasText: "驳回必须写理由" }).waitFor();
    await rd.getByLabel("评审意见").fill("缺少回调验签");
    await rd.getByRole("button", { name: "驳回" }).click();
    await toastOn(pd, "已驳回");
    // 负责人看到被驳回与理由，再提交
    await pm.goto(BASE + "/pages/" + TASKS);
    await pm.locator("li[data-task=api]").getByText("缺少回调验签").waitFor();
    await pm.locator("li[data-task=api]").getByText("被驳回", { exact: true }).waitFor();
    await submit("已补回调验签");
    await pd.goto(BASE + "/pages/" + TASKS);
    await pd.locator("li[data-task=api]").getByRole("button", { name: "评审" }).click();
    await pd.getByRole("dialog", { name: "评审任务" }).getByRole("button", { name: "通过" }).click();
    await toastOn(pd, "已通过");
    await pd.locator("li[data-task=api][data-status=done]").waitFor();
    await pd.getByText("1 / 2 已完成").first().waitFor();
    // 历史时间线：两次提交、一次驳回、一次通过
    await pd.locator("li[data-task=api]").getByRole("button", { name: "接口联调", exact: true }).click();
    const hist = pd.locator("li[data-task=api] ol");
    await hist.getByText("评审通过").waitFor();
    if ((await hist.getByText("提交评审").count()) !== 2) throw new Error("history should have 2 submits");
    await hist.getByText("缺少回调验签").waitFor();
    await pd.screenshot({ path: `${OUT}/task-tree.png`, fullPage: true });
  } finally { await cm.close(); await cd.close(); }
});
// 需求：产品经理（demo）在独立页面建需求（上传附件、写正文、指派群组）→ 追加补充说明、关联页面 → 被指派群组成员首页「等我处理」看到 →
// 认领自动建需求群组 → 开始开发 → 提交验收 → 发起人验收完成
let REQ_ID = null, TEAM_ID = null;
await step("story-flow", async () => {
  // 被指派者用 member（注册有每小时限额）：新建「需求组」并授权给项目，前面的权限场景已跑完
  const team = await call(demo, "POST", `/orgs/${org.id}/groups`, { name: "需求组" });
  TEAM_ID = team.id;
  await call(demo, "POST", `/groups/${team.id}/members`, { user_id: member.user.id });
  await call(demo, "PUT", `/projects/${project.id}/groups/${team.id}`, { role: "viewer" });
  const cm = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const pm = await cm.newPage();
  watch(pm);
  const cd = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const pd = await cd.newPage();
  watch(pd);
  try {
    await login(pm, "demo@example.com");
    await pm.goto(BASE + `/stories/new?project=${project.id}`);
    await pm.getByRole("heading", { name: "新建需求" }).waitFor();
    await pm.getByLabel("标题", { exact: true }).fill("支持订单部分退款");
    await pm.getByRole("textbox", { name: "正文（Markdown）", exact: true }).filter({ visible: true }).pressSequentially("## 背景\n用户希望**部分退款**。\n\n## 验收标准\n- 后台可以按金额退款\n- 退款记录可查");
    await pm.getByRole("combobox", { name: "优先级" }).click();
    await pm.getByRole("option", { name: "P1" }).click();
    await pm.locator("[data-req-assign]").getByText("需求组").click();
    const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==", "base64");
    await pm.locator("input[type=file]").setInputFiles([{ name: "原型图.png", mimeType: "image/png", buffer: png }, { name: "../需求说明.txt", mimeType: "text/plain", buffer: Buffer.from("部分退款说明") }]);
    await pm.screenshot({ path: `${OUT}/story-new.png`, fullPage: true });
    await pm.getByRole("button", { name: "创建需求" }).click();
    await pm.waitForURL(/\/pages\/[0-9a-f-]{36}$/);
    REQ_ID = pm.url().split("/").pop();
    await pm.locator("[data-req-code]").getByText("STORY-1").waitFor();
    const files = pm.locator("[data-req-files]");
    await files.getByText("原型图.png").waitFor();
    await files.getByText("需求说明.txt", { exact: true }).waitFor();
    // 补充说明（弹窗）
    await pm.getByRole("button", { name: "追加说明" }).click();
    const dd = pm.getByRole("dialog", { name: "追加补充说明" });
    await dd.getByLabel("标题", { exact: true }).fill("接口草案");
    await dd.getByRole("textbox", { name: "正文", exact: true }).filter({ visible: true }).pressSequentially("- `POST /refunds`\n- 金额单位：分");
    await dd.getByRole("button", { name: "追加" }).click();
    await toast2(pm, "已追加补充说明");
    await pm.locator("[data-req-doc]").getByText("接口草案").waitFor();
    // 关联已有页面（弹窗，粘贴链接）
    await pm.locator("[data-req-links]").getByRole("button", { name: "关联页面", exact: true }).click();
    const ld = pm.getByRole("dialog", { name: "关联已有页面" });
    await ld.getByLabel("或粘贴页面链接").fill(`${BASE}/pages/${TASKS}`);
    await ld.getByRole("button", { name: "关联" }).click();
    await toast2(pm, "已关联");
    await pm.locator("[data-link-current]").getByText("支付上线清单").waitFor();
    // 附件下载头：attachment + nosniff
    const head = await pm.evaluate(async (u) => { const r = await fetch(u); return [r.status, r.headers.get("content-disposition"), r.headers.get("x-content-type-options")]; },
      await files.getByRole("link", { name: "需求说明.txt", exact: true }).getAttribute("href"));
    if (head[0] !== 200 || !head[1].startsWith("attachment") || head[2] !== "nosniff") throw new Error("download headers: " + head.join());
    // 被指派群组成员：首页「等我处理」→ 去认领 → 认领自动建群组
    await login(pd, "member@example.com");
    await pd.goto(BASE + "/");
    const todo = await expandTodo(pd);
    await todo.getByText("STORY-1 支持订单部分退款", { exact: true }).waitFor();
    await todo.getByText("STORY-1", { exact: false }).first().waitFor();
    await pd.screenshot({ path: `${OUT}/story-home.png` });
    await todo.locator("li", { hasText: "支持订单部分退款" }).getByRole("link", { name: "认领", exact: true }).click();
    await pd.getByRole("button", { name: "认领", exact: true }).click();
    await toast2(pd, "已认领");
    await pd.getByRole("tab", { name: "信息", exact: true }).click();
    await pd.getByRole("region", { name: "需求群组" }).getByRole("link", { name: "STORY-1 支持订单部分退款" }).waitFor();
    await pd.locator("[data-req-status=active]").waitFor();
    if (await pd.getByRole("button", { name: "完成", exact: true }).count()) throw new Error("被指派者不能确认完成");
    await pd.locator("[data-stage-switch]").click();
    await pd.getByRole("menuitem", { name: "上线计划", exact: true }).click();
    await pd.getByRole("dialog").getByLabel("说明（可选）").fill("退款接口与后台页面已完成");
    await pd.getByRole("dialog").getByRole("button", { name: "确定" }).click();
    await toast2(pd, "已切换阶段");
    await pm.goto(BASE + "/");
    const acceptTodo = await expandTodo(pm);
    await acceptTodo.locator("li", { hasText: "支持订单部分退款" }).getByRole("link", { name: "确认完成", exact: true }).waitFor();
    await pm.goto(BASE + "/pages/" + REQ_ID);
    await pm.getByRole("button", { name: "完成", exact: true }).click();
    await pm.getByRole("dialog").getByRole("button", { name: "确定" }).click();
    await pm.locator("[data-req-status=done]").waitFor();
    await pm.getByRole("tab", { name: "状态历史", exact: true }).click();
    const hist = pm.locator("[data-req-history]");
    await hist.getByText("退款接口与后台页面已完成").waitFor();
    await hist.getByText("创建了需求群组").waitFor();
    await pm.screenshot({ path: `${OUT}/story-detail.png`, fullPage: true });
  } finally { await cm.close(); await cd.close(); }
});
await step("story-stages", async () => {
  const item = await call(demo, "POST", "/pages", { project_id: project.id, title: "阶段操作验证", kind: "openui", page_type: "requirement", visibility: "project", story: { priority: "P1", body: "## 背景\n验证阶段编辑。\n\n" + Array.from({ length: 8 }, (_, i) => `## 验收 ${i + 1}\n${"阶段和产出保持一致。\n\n".repeat(5)}`).join("\n") } });
  const report = await call(demo, "POST", "/pages", { project_id: project.id, title: "阶段验证报告", kind: "openui", page_type: "report", visibility: "project", content: 'root = Stack([])' });
  const c2 = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c2.newPage(); watch(p);
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + `/pages/${item.id}`);
    await p.locator('[data-stage-current][data-stage="需求"]').waitFor();
    if (await p.locator("[data-stage]").count() !== 7) throw new Error("应有七个默认阶段");
    await p.locator("[data-stage-switch]").click();
    await p.getByRole("menuitem", { name: "接口文档", exact: true }).click();
    await p.getByRole("dialog").getByRole("button", { name: "确定" }).click();
    await p.locator('[data-stage-current][data-stage="接口文档"]').waitFor();
    await p.locator('[data-stage="需求"]').getByText("0", { exact: true }).waitFor();
    await p.locator('[data-stage="接口文档"]').getByText("缺", { exact: true }).waitFor();
    await p.locator('[data-stage="设计输出"]').getByText("未开始", { exact: true }).waitFor();
    await p.getByRole("button", { name: "调整阶段", exact: true }).click();
    const d = p.locator("[data-stages-dialog]");
    await d.locator('input[value="设计输出"]').fill("设计");
    await d.getByRole("button", { name: "＋ 加一个阶段" }).click();
    await d.getByRole("textbox").last().fill("数据迁移");
    await d.getByRole("button", { name: "＋ 加一个阶段" }).click();
    await d.getByRole("textbox").last().fill("发布复盘");
    await d.getByRole("button", { name: "保存", exact: true }).click();
    await p.locator('[data-stage="数据迁移"]').waitFor();
    const names = await p.locator("[data-stage]").evaluateAll((els) => els.map((el) => el.dataset.stage));
    if (names.join() !== "需求,需求确认,定版需求,接口文档,设计,验收,上线计划,数据迁移,发布复盘") throw new Error("阶段名称或顺序错误：" + names);
    const design = p.locator('[data-link-group="设计"]');
    await p.locator("[data-req-links]").getByRole("button", { name: "关联页面", exact: true }).click();
    await p.getByLabel("或粘贴页面链接").fill(`${BASE}/pages/${report.id}`);
    await p.getByRole("dialog").getByRole("combobox", { name: "放到阶段" }).click();
    await p.getByRole("option", { name: "设计", exact: true }).click();
    await p.getByRole("dialog").getByRole("button", { name: "关联", exact: true }).click();
    await design.getByText("阶段验证报告").waitFor();
    await design.getByRole("button", { name: "页面操作" }).click();
    await p.getByRole("menuitem", { name: "移到阶段 ▸" }).click();
    await p.getByRole("menuitem", { name: "未分阶段", exact: true }).click();
    await p.locator("[data-unstaged]").getByText("阶段验证报告").waitFor();
    await p.reload();
    await p.locator("[data-unstaged]").getByText("阶段验证报告").waitFor();
    if (await design.count()) throw new Error("移走后「设计」分组应隐藏");
    // 右栏只留阶段进度与跳到主栏的锚点，检查九阶段紧凑列表。
    mkdirSync("/tmp/kanban-codex/task9-shots", { recursive: true });
    for (const [width, height] of [[1440,900], [1100,800], [390,844]]) {
      await p.setViewportSize({ width, height });
      await p.evaluate(() => scrollTo(0, 0));
      const header = p.locator("[data-req] section.band");
      const layout = await header.evaluate((el) => {
        const title = el.querySelector("h1").getBoundingClientRect();
        const code = el.querySelector("[data-req-code]").getBoundingClientRect();
        const stage = el.querySelector("[data-stage-switch]");
        const meta = stage.parentElement;
        const authorEl = meta.querySelector("span");
        const author = authorEl.getBoundingClientRect();
        const claim = [...el.querySelectorAll("button")].find((b) => b.textContent === "认领");
        const actions = claim.parentElement.getBoundingClientRect();
        const style = getComputedStyle(stage);
        return { title: { x: title.x, y: title.y, width: title.width, bottom: title.bottom }, code: { x: code.x, bottom: code.bottom },
          stage: { x: stage.getBoundingClientRect().x, bottom: stage.getBoundingClientRect().bottom },
          authorY: author.y, authorFont: getComputedStyle(authorEl).fontSize, authorColor: getComputedStyle(authorEl).color, stageColor: style.color, metaBottom: meta.getBoundingClientRect().bottom, actions: { x: actions.x, y: actions.y },
          padding: parseFloat(style.paddingLeft), font: style.fontSize, metaFont: getComputedStyle(meta).fontSize,
          primary: [...claim.parentElement.querySelectorAll('[data-variant="default"]')].map((b) => b.textContent) };
      });
      if (layout.title.y < layout.code.bottom || layout.actions.y < layout.metaBottom || Math.abs(layout.actions.x - layout.title.x) > 1) throw new Error("题头必须按胶囊、整行标题、元信息、左对齐操作排列");
      if (layout.title.width < (await header.boundingBox()).width - 64) throw new Error("标题必须占满题头可用宽度");
      if (layout.padding !== 0 || layout.font !== layout.metaFont || layout.font !== layout.authorFont || layout.stageColor !== layout.authorColor || Math.abs(layout.stage.x - layout.title.x) > 1) throw new Error("阶段元信息必须同缩进同字号");
      if (layout.primary.join() !== "认领") throw new Error("有认领时只能认领为实心主按钮");
      if (width >= 1100) {
        if (Math.abs(layout.authorY - (layout.stage.bottom - 20)) > 5) throw new Error("阶段与提出人应在同一行");
        const compact = await p.locator("[data-stage]").evaluateAll((els) => els.filter((el) => !el.hasAttribute("data-stage-current")).every((el) => el.getBoundingClientRect().height <= 38));
        if (!compact) throw new Error("收起阶段应只占约 36px 一行");
        const docs = await p.locator("[data-stage-panel] [data-panel-docs]").boundingBox();
        if (docs.y + docs.height > height) throw new Error("九阶段下应能同时看到补充说明锚点");
        if (await p.locator("[data-stage-panel]").getByText("阶段验证报告").count()) throw new Error("右栏不应再列关联页面");
      }
      if (width < 1100) {
        await p.getByRole("button", { name: "阶段与产出", exact: true }).waitFor();
        if (await p.locator("[data-stage-panel]").count()) throw new Error("窄屏不应渲染右栏");
      }
      if (width < 1400) await p.getByRole("button", { name: "目录 ▾" }).waitFor();
      if (await p.evaluate(() => document.documentElement.scrollWidth > innerWidth)) throw new Error("详情页横向溢出");
      await p.screenshot({ path: `/tmp/kanban-codex/task9-shots/${width}x${height}-v2.png` });
      if (width === 1440) {
        await p.evaluate(() => scrollTo(0, 400));
        await p.waitForFunction(() => Math.abs(document.querySelector("[data-stage-panel]").getBoundingClientRect().top - 76) < 2);
        await p.screenshot({ path: "/tmp/kanban-codex/task9-shots/1440x900-sticky-v2.png" });
      }
      if (width < 1100) {
        await p.getByRole("button", { name: "阶段与产出", exact: true }).click();
        await p.getByRole("dialog").locator('[data-stage-current]').waitFor();
        await p.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"));
        await p.screenshot({ path: "/tmp/kanban-codex/task9-shots/390x844-panel-v2.png" });
      }
    }
    // 认领后的各状态也只能有一个实心按钮。
    await call(demo, "POST", `/stories/${item.id}/claim`, {});
    await p.setViewportSize({ width: 1440, height: 900 });
    for (const [status, label] of [[null, "完成"], ["on_hold", "恢复"], ["active", "完成"], ["done", "重新打开"], ["active", "完成"], ["rejected", "重新打开"]]) {
      if (status) {
        await call(demo, "POST", `/stories/${item.id}/status`, { status, note: "验证按钮主次" });
      }
      await p.reload();
      await p.locator(`[data-req-status="${status ?? "active"}"]`).waitFor();
      const primary = p.locator('[data-req] section.band [data-variant="default"]');
      if (await primary.count() !== 1 || await primary.textContent() !== label) throw new Error(`${status} 状态应仅「${label}」为实心主按钮`);
    }
    console.log("ok   story-stages-layout：三种宽度题头、九阶段紧凑列表、各状态唯一主按钮");
  } finally { await c2.close(); }
});
// 关联页面与补充说明在事项页内预览，关闭后保留原位置。
await step("story-peek", async () => {
  const item = await call(demo, "POST", "/pages", { project_id: project.id, title: "预览抽屉验证", kind: "openui", page_type: "requirement", visibility: "project", story: { body: "## 背景\n" + "正文滚动位置应保留。\n\n".repeat(90) } });
  const r = await call(demo, "GET", `/stories/${item.id}`);
  await call(demo, "POST", `/stories/${item.id}/links`, { page_id: IDS["支付接口文档"], stage_id: r.stages.find((s) => s.name === "接口文档").id });
  await call(demo, "POST", `/stories/${item.id}/docs`, { title: "预览补充说明", body: "## 范围说明\n" + "首期只支持国内手机号。\n\n".repeat(60) });
  const c = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c.newPage(); watch(p);
  const shots = "/tmp/kanban-codex/task10-shots";
  mkdirSync(shots, { recursive: true });
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + `/pages/${item.id}?panel=stages`);
    const stage = p.locator('[data-link-group="接口文档"]');
    if (await stage.getByRole("link", { name: /支付接口文档/ }).getAttribute("href") !== `/pages/${IDS["支付接口文档"]}`) throw new Error("关联页面应是普通链接");
    const previewButton = stage.getByRole("button", { name: "预览 支付接口文档", exact: true });
    await previewButton.scrollIntoViewIfNeeded();
    const before = await p.evaluate(() => scrollY);
    const url = p.url();
    await previewButton.click();
    const peek = p.locator("[data-peek]");
    await peek.locator("[data-endpoint]").first().waitFor();
    if (await peek.getByRole("navigation", { name: "路径" }).count() || await peek.getByRole("button", { name: /^(管理|分享链接|复制链接)$/ }).count()) throw new Error("预览不应出现路径或页面管理按钮");
    const href = await peek.getByRole("link", { name: "新窗口打开" }).getAttribute("href");
    if (!href.startsWith("/pages/")) throw new Error("新窗口链接错误");
    await p.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"));
    const box = await peek.boundingBox();
    if (Math.abs(box.width - 880) > 1) throw new Error("桌面预览宽度错误");
    const header = peek.locator(":scope > header");
    const top = (await header.boundingBox()).y;
    await peek.locator('[data-sheet-scroll]').evaluate((el) => { el.scrollTop = 500; });
    if ((await header.boundingBox()).y !== top) throw new Error("抽屉头部随内容滚动");
    await peek.locator('[data-sheet-scroll]').evaluate((el) => { el.scrollTop = 0; });
    await p.screenshot({ path: `${shots}/1440x900-api.png` });
    await p.keyboard.press("Escape");
    await peek.waitFor({ state: "hidden" });
    if (await p.evaluate(() => scrollY) !== before || p.url() !== url) throw new Error("关闭预览改变了滚动位置或地址");
    // 补充说明在主栏内联展开：最新一篇默认展开，点标题收起
    const doc = p.locator("[data-req-doc]", { hasText: "预览补充说明" });
    await doc.getByText("首期只支持国内手机号。", { exact: false }).first().waitFor();
    await doc.locator("summary").click();
    if (await doc.locator("details").evaluate((el) => el.open)) throw new Error("补充说明应能收起");
    await p.screenshot({ path: `${shots}/1440x900-doc.png` });
    await p.setViewportSize({ width: 390, height: 844 });
    await p.getByRole("button", { name: "阶段与产出", exact: true }).click();
    await p.getByRole("dialog").getByRole("heading", { name: "阶段与产出", exact: true }).waitFor();
    await p.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"));
    const bottom = await p.getByRole("dialog").boundingBox();
    if (bottom.height > 844 * .75 + 1 || Math.abs(bottom.y + bottom.height - 844) > 1) throw new Error("底部抽屉尺寸错误");
    await p.screenshot({ path: `${shots}/390x844-panel.png` });
    await p.keyboard.press("Escape");
  } finally { await c.close(); }
});

// Bug：项目筛选后的 Bug 列表 → 新建（描述里插图、严重程度）→ 详情（编号、内联图、附件）→ 列表可见与搜索 → 改状态带备注 → 评论带图
await step("bug-flow", async () => {
  const c2 = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c2.newPage();
  watch(p);
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==", "base64");
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + "/bugs?project=demo");
    await p.getByRole("link", { name: "新建 Bug", exact: true }).first().click();
    await p.waitForURL((u) => u.pathname === `/projects/${project.id}/bugs/new`);
    await p.getByLabel("标题", { exact: true }).fill("退款金额为 0 时报错");
    await p.getByRole("combobox", { name: "严重程度" }).click();
    await p.getByRole("option", { name: "严重" }).click();
    await p.getByRole("textbox", { name: "描述（Markdown）", exact: true }).filter({ visible: true }).pressSequentially("## 复现步骤\n1. 退款填 0\n\n");
    await p.waitForTimeout(1000); // 等上一段输入同步，避免与插图互相覆盖
    await p.getByRole("group", { name: "描述（Markdown）", exact: true }).locator("input[type=file]").setInputFiles([{ name: "报错截图.png", mimeType: "image/png", buffer: png }]);
    await p.getByRole("group", { name: "描述（Markdown）", exact: true }).locator("img[src^='blob:']:visible").waitFor();
    await p.waitForTimeout(1000); // 编辑器默认延迟 800ms，同步完成后再提交；等 Markdown 编辑器把输入同步给表单
    await p.getByRole("button", { name: "提交 Bug" }).click();
    await p.waitForURL(/\/pages\/[0-9a-f-]{36}$/);
    const bugId = p.url().split("/").pop();
    await p.locator("[data-bug-key]").getByText("BUG-1").waitFor();
    await p.locator("[data-bug-status=open]").first().waitFor();
    await p.getByRole("region", { name: "描述" }).locator("img[src*='inline=1']").waitFor();
    await p.getByRole("region", { name: "附件" }).getByText("报错截图.png").waitFor();
    // 列表可见 + 标题搜索
    await p.goto(BASE + "/bugs?project=demo");
    await p.locator("[data-bug-row=BUG-1]").getByText("退款金额为 0 时报错").waitFor();
    await p.locator("[data-bug-row=BUG-1]").getByText("严重").waitFor();
    await p.getByRole("searchbox", { name: "搜索标题" }).fill("不存在的标题");
    await p.keyboard.press("Enter");
    await p.getByText("没有符合条件的 Bug").waitFor();
    await p.getByRole("searchbox", { name: "搜索标题" }).fill("退款");
    await p.keyboard.press("Enter");
    await p.locator("[data-bug-row=BUG-1]").getByRole("link").click();
    await p.waitForURL(new RegExp(`/pages/${bugId}$`));
    // 改状态（带备注）
    await p.locator("[data-stage-switch]").click();
    await p.getByRole("menuitem", { name: "定位", exact: true }).click();
    await p.getByLabel("说明（可选）").fill("定位到金额校验");
    await p.getByRole("button", { name: "确定", exact: true }).click();
    await toast2(p, "已切换阶段");
    await p.getByRole("tab", { name: "状态历史", exact: true }).click();
    await p.locator("[data-bug-status=in_progress]").first().waitFor();
    await p.locator("[data-bug-history]").getByText("定位到金额校验").first().waitFor();
    // 评论带图
    const box = p.getByRole("textbox", { name: "写评论", exact: true }).filter({ visible: true });
    await box.pressSequentially("已加校验，见截图\n");
    // 评论框是普通 textarea：粘贴图片后上传，并在光标处插入 ![名](inline_url)
    await box.evaluate((el, b64) => {
      const dt = new DataTransfer();
      dt.items.add(new File([Uint8Array.from(atob(b64), (c) => c.charCodeAt(0))], "修复后.png", { type: "image/png" }));
      el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
    }, png.toString("base64"));
    await p.waitForFunction(() => /!\[修复后\.png\]\([^)]*inline=1/.test(document.querySelector("textarea[aria-label='写评论']")?.value ?? ""));
    await p.getByRole("button", { name: "发表评论" }).click();
    await toast2(p, "已发表评论");
    const cm = p.locator("[data-bug-comments] article");
    await cm.getByText("已加校验，见截图").waitFor();
    await cm.locator("img[src*='inline=1']").waitFor();
    await p.screenshot({ path: `${OUT}/bug-detail.png`, fullPage: true });
    await p.goto(BASE + "/bugs?project=demo");
    await p.locator("[data-bug-row=BUG-1] [data-bug-status=in_progress]").waitFor();
    await p.screenshot({ path: `${OUT}/bug-list.png`, fullPage: true });
    // 项目 viewer（member 经「需求组」）：能看能评论，看不到状态流转、编辑和别人附件的删除
    const c3 = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const pv = await c3.newPage();
    watch(pv);
    try {
      await login(pv, "member@example.com");
      await pv.goto(BASE + "/bugs/" + bugId);
      await pv.locator("[data-bug-key]").getByText("BUG-1").waitFor();
      await pv.getByRole("region", { name: "附件", exact: true }).getByText("报错截图.png", { exact: true }).waitFor();
      if (await pv.getByRole("button", { name: "删除 报错截图.png" }).count()) throw new Error("viewer should not delete others' files");
      await pv.locator("[data-bug-comments] article").getByText("已加校验，见截图").waitFor();
      if (await pv.getByRole("region", { name: "状态", exact: true }).count() || await pv.locator("[data-stage-switch]").count()) throw new Error("viewer should not see status transitions");
      if (await pv.getByRole("link", { name: "编辑" }).count()) throw new Error("viewer should not see edit");
      await pv.getByRole("textbox", { name: "写评论", exact: true }).filter({ visible: true }).pressSequentially("我也遇到了");
      await pv.getByRole("button", { name: "发表评论" }).click();
      await toast2(pv, "已发表评论");
    } finally { await c3.close(); }
  } finally { await c2.close(); }
});
// Bug 入口：新建菜单、项目选择、跨项目列表分段、工作台待办、项目统计筛选；亮 / 暗 / 390 截图
await step("bug-prominence", async () => {
  const hot = await call(demo, "POST", `/projects/${project.id}/bugs`, { title: "支付回调超时", severity: "critical", assignee_ids: ["me"] });
  const c2 = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c2.newPage();
  watch(p);
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + "/");
    const nav = p.getByRole("navigation", { name: "模块" });
    // 当前徽标统计全部未解决 Bug：上一场景的处理中 Bug + 本场景指派给我的 Bug。
    await nav.getByTestId("my-bugs-count").getByText("2", { exact: true }).waitFor();

    // 工作台待办：包含指派给我的 Bug
    const card = await expandTodo(p);
    await card.getByText(`${hot.key} ${hot.title}`, { exact: true }).waitFor();

    await p.screenshot({ path: `${OUT}/bug-home.png` });
    // 新建 Bug（无当前项目）：先选项目
    await p.getByRole("button", { name: "新建", exact: true }).click();
    await p.getByRole("menuitem", { name: /提交 Bug/ }).click();
    await p.waitForURL((u) => u.pathname === "/bugs/new");
    await p.getByRole("combobox", { name: "项目" }).click();
    await p.getByRole("option", { name: /演示项目$/ }).click(); // 明确选项目（默认是列表第一个，不依赖项目顺序）
    await p.getByLabel("标题", { exact: true }).fill("导出 CSV 乱码");
    await p.waitForTimeout(1000); // 编辑器默认延迟 800ms，同步完成后再提交；等 Markdown 编辑器把输入同步给表单
    await p.getByRole("button", { name: "提交 Bug" }).click();
    await p.waitForURL(/\/pages\/[0-9a-f-]{36}$/);
    await p.locator("[data-bug-key]").getByText(/^BUG-\d+$/).waitFor();
    // 我的 Bug：指派给我 / 我报告的 / 全部未解决
    await nav.getByRole("link", { name: /BUG \/ 反馈/ }).click();
    await p.waitForURL((u) => u.pathname === "/bugs");
    await p.getByRole("heading", { name: "BUG / 反馈" }).waitFor();
    const row = (t) => p.locator("[data-bug-list] tr", { hasText: t });
    await row(hot.title).getByText("演示项目").waitFor();
    await p.getByRole("tab", { name: /^我报告的/ }).click();
    await row("导出 CSV 乱码").waitFor();
    await row("退款金额为 0 时报错").waitFor();
    await p.getByRole("tab", { name: /^全部未解决/ }).click();
    await row(hot.title).waitFor();
    if ((await p.locator("[data-bug-list] tbody tr").first().getAttribute("data-severity")) !== "critical") throw new Error("critical should sort first");
    await p.screenshot({ path: `${OUT}/bug-mine.png`, fullPage: true });
    // 从项目概览切到 Bug 模块，保留项目筛选，检查统计条
    await p.goto(BASE + "/o/demo/p/demo");
    await p.getByRole("navigation", { name: "项目" }).getByRole("link", { name: /^演示项目/ }).and(p.locator('[aria-current="true"]')).waitFor();
    // 新建菜单按当前项目进入表单，返回链接也应保留项目筛选。
    await p.getByRole("button", { name: "新建", exact: true }).click();
    await p.getByRole("menuitem", { name: /提交 Bug/ }).click();
    await p.waitForURL((u) => u.pathname === `/projects/${project.id}/bugs/new`);
    await p.locator("[data-bug-form]").getByRole("link", { name: "Bug", exact: true }).and(p.locator('a[href="/bugs?project=demo"]')).click();
    await nav.getByRole("link", { name: /BUG \/ 反馈/ }).click();
    await p.waitForURL((u) => u.pathname === "/bugs" && u.searchParams.get("project") === "demo");
    const stats = p.getByRole("group", { name: "Bug 统计" });
    await row("导出 CSV 乱码").waitFor(); // 未筛选时普通 Bug 在列表里
    await stats.locator("[data-stat=critical_open]").click();
    // 筛选是重新请求列表：等普通 Bug 消失（而不是立刻数，旧列表在新请求返回前仍在）
    await row("导出 CSV 乱码").waitFor({ state: "detached" });
    await row(hot.title).waitFor();
    const sev = await p.locator("[data-bug-list] tbody tr").evaluateAll((rs) => rs.map((r) => r.getAttribute("data-severity")));
    if (!sev.length || sev.some((x) => x !== "critical")) throw new Error("critical filter should hide normal bugs: " + sev);
    await p.screenshot({ path: `${OUT}/bug-project.png`, fullPage: true });
    // 暗色 + 390
    await p.evaluate(() => localStorage.setItem("openui-theme-mode", '"dark"'));
    await p.goto(BASE + "/bugs");
    await row(hot.title).waitFor();
    await p.screenshot({ path: `${OUT}/bug-mine-dark.png`, fullPage: true });
    await p.setViewportSize({ width: 390, height: 844 });
    await p.goto(BASE + "/");
    await (await expandTodo(p)).getByText(`${hot.key} ${hot.title}`, { exact: true }).waitFor();
    if (await p.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) throw new Error("home horizontal overflow at 390 with bug card");
    await p.screenshot({ path: `${OUT}/bug-home-mobile-dark.png`, fullPage: true });
    await p.goto(BASE + "/bugs");
    await row(hot.title).waitFor();
    if (await p.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) throw new Error("/bugs horizontal overflow at 390");
  } finally { await c2.close(); }
});
// 新建需求选择类型、调整阶段，列表按类型和当前阶段筛选。
await step("item-new-and-list", async () => {
  const c = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c.newPage(); watch(p);
  const shots = "/tmp/kanban-codex/task11-shots";
  mkdirSync(shots, { recursive: true });
  const shot = async (name) => {
    await p.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running" || a.effect?.getComputedTiming().iterations === Infinity));
    await p.screenshot({ path: `${shots}/${name}.png` });
  };
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + `/stories/new?project=${project.id}`);
    await p.getByRole("button", { name: /异常排查.*INC/ }).click({ timeout: 5000 });
    const chain = p.getByRole("group", { name: "阶段" });
    if (await chain.locator("[data-stage-name]").count() !== 4) throw new Error("异常排查应带 4 个阶段");
    await chain.getByRole("button", { name: "调整", exact: true }).click();
    await p.evaluate(() => scrollTo(0, 100));
    await shot("new-incident-1440x900");
    await chain.getByRole("button", { name: "删除第 2 个阶段" }).click();
    await p.getByLabel("标题", { exact: true }).fill("排查登录异常");
    await p.getByRole("button", { name: "创建需求", exact: true }).click();
    await p.waitForURL(/\/pages\/[0-9a-f-]{36}$/);
    const code = await p.locator("[data-req-code]").innerText();
    if (!code.startsWith("INC-")) throw new Error("异常排查编号应以 INC- 开头");
    if (await p.locator("[data-stage]").count() !== 3) throw new Error("调整后应有 3 个阶段");
    const itemId = p.url().split("/").pop();
    await p.goto(BASE + `/stories/${itemId}/edit`);
    await p.getByRole("heading", { name: `编辑 ${code}` }).waitFor();
    if (await p.getByRole("group", { name: "需求类型", exact: true }).count() || await p.getByRole("group", { name: "阶段", exact: true }).count()) throw new Error("编辑已有事项不应修改类型或阶段");
    await p.goto(BASE + "/stories?type=INC");
    await p.locator(`[data-story-row="${code}"]`).waitFor();
    if (await p.locator("[data-story-row]").evaluateAll((rows) => rows.some((r) => !r.dataset.storyRow.startsWith("INC-")))) throw new Error("类型标签混入其他类型");
    if (await p.getByRole("columnheader", { name: "类型", exact: true }).count()) throw new Error("具体类型不应显示类型列");
    if (await p.getByRole("combobox", { name: "当前阶段" }).innerText() !== "当前阶段：全部") throw new Error("未选阶段应显示当前阶段：全部");
    await p.getByRole("combobox", { name: "当前阶段" }).click();
    await p.getByRole("option", { name: "收集现象", exact: true }).click();
    if (await p.getByRole("combobox", { name: "当前阶段" }).innerText() !== "当前阶段：收集现象") throw new Error("选中阶段应保留当前阶段标签");
    await p.locator(`[data-story-row="${code}"]`).waitFor();
    await p.goto(BASE + "/stories");
    await p.getByRole("columnheader", { name: "类型", exact: true }).waitFor();
    if (await p.getByRole("combobox", { name: "当前阶段" }).count()) throw new Error("全部类型不应显示当前阶段筛选");
    await p.locator('[data-story-row^="STORY-"]').first().waitFor();
    await shot("list-all-1440x900");
    await p.getByRole("tab", { name: "需求", exact: true }).click();
    await p.getByRole("combobox", { name: "当前阶段" }).click();
    await p.getByRole("option", { name: "需求", exact: true }).click();
    await p.getByRole("option", { name: "需求", exact: true }).waitFor({ state: "hidden" });
    await p.locator("[data-story-row]").first().waitFor();
    if (await p.getByRole("combobox", { name: "当前阶段" }).innerText() !== "当前阶段：需求") throw new Error("需求阶段应显示当前阶段：需求");
    mkdirSync("/tmp/kanban-codex/task12-shots", { recursive: true });
    await p.screenshot({ path: "/tmp/kanban-codex/task12-shots/list-stage-1440x900.png" });
    await shot("list-story-stage-1440x900");
    await p.setViewportSize({ width: 390, height: 844 });
    if (await p.evaluate(() => document.documentElement.scrollWidth > innerWidth)) throw new Error("事项列表在 390px 横向溢出");
    await shot("list-390x844");
    await p.setViewportSize({ width: 1440, height: 900 });
    await p.goto(BASE + `/stories/new?project=${project.id}&type=INC`);
    await p.getByRole("button", { name: /异常排查.*INC/, pressed: true }).waitFor();
    if (await p.getByRole("group", { name: "阶段", exact: true }).locator("[data-stage-name]").count() !== 4) throw new Error("类型链接应预选异常排查及默认阶段");
    const types = await call(demo, "GET", `/projects/${project.id}/item-types`);
    const storyType = types.items.find((t) => t.builtin === "story");
    const override = await call(demo, "POST", `/orgs/${org.id}/projects`, { name: "阶段默认验证", slug: "item-default" });
    await call(demo, "PUT", `/projects/${override.id}/item-types/${storyType.id}`, { default_stages: ["项目确认", "完成准备"] });
    await p.goto(BASE + `/stories/new?project=${override.id}`);
    await p.getByRole("button", { name: /需求.*STORY/, pressed: true }).waitFor();
    const defaults = p.getByRole("group", { name: "阶段", exact: true });
    await defaults.getByText("项目确认", { exact: true }).waitFor();
    if (await defaults.locator("[data-stage-name]").count() !== 2) throw new Error("新建页应使用项目生效阶段");
    await defaults.getByRole("button", { name: "调整", exact: true }).click();
    await defaults.getByLabel("第 1 个阶段名称", { exact: true }).fill("临时调整");
    await p.getByRole("combobox", { name: "主项目", exact: true }).click();
    await p.getByRole("option", { name: `${org.name} / ${project.name}`, exact: true }).click();
    await defaults.getByText("需求确认", { exact: true }).waitFor();
    if (await defaults.locator("[data-stage-name]").count() !== 7 || await defaults.getByText("临时调整", { exact: true }).count()) throw new Error("切换项目应重置阶段");
    if (await defaults.getByRole("textbox").count()) throw new Error("切换项目应收起阶段调整");
  } finally { await c.close(); }
});
// 组织管理事项类型，项目可单独设置阶段并恢复跟随。
await step("item-types-settings", async () => {
  const c = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c.newPage(); watch(p);
  const shots = "/tmp/kanban-codex/task12-shots";
  mkdirSync(shots, { recursive: true });
  const shot = async (name) => {
    await p.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running" || a.effect?.getComputedTiming().iterations === Infinity));
    await p.screenshot({ path: `${shots}/${name}-1440x900.png` });
  };
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + `/o/${org.slug}?tab=types`);
    const types = p.locator("[data-item-types]");
    await types.waitFor({ timeout: 5000 });
    await types.getByRole("button", { name: /需求.*STORY/ }).waitFor();
    await types.getByRole("button", { name: /异常排查.*INC/ }).waitFor();
    await types.getByRole("button", { name: /Bug.*BUG/ }).click();
    if (await types.getByRole("button", { name: "停用这个类型", exact: true }).count()) throw new Error("内置 Bug 不能停用");
    await types.getByRole("button", { name: /需求.*STORY/ }).click();
    await types.getByText(/已有 \d+ 条事项，前缀不能再改/).waitFor();
    if (!await types.getByLabel("编号前缀", { exact: true }).isDisabled()) throw new Error("已有事项的前缀应锁定");
    if (await types.getByRole("button", { name: "停用这个类型", exact: true }).count()) throw new Error("内置需求不能停用");
    await shot("org-types");
    await types.getByRole("button", { name: "＋ 新增类型", exact: true }).click();
    const dialog = p.getByRole("dialog");
    await dialog.getByLabel("名称", { exact: true }).fill("运营活动");
    await dialog.getByLabel("编号前缀", { exact: true }).fill("ACT");
    for (const [i, name] of ["方案", "配置", "上线"].entries()) {
      await dialog.getByRole("button", { name: "＋ 加一个阶段", exact: true }).click();
      await dialog.getByLabel(`第 ${i + 1} 个阶段名称`, { exact: true }).fill(name);
    }
    await shot("new-type");
    await dialog.getByRole("button", { name: "创建类型", exact: true }).click();
    await dialog.waitFor({ state: "hidden" });
    await types.getByRole("button", { name: /运营活动.*ACT/ }).waitFor();
    await p.reload();
    await types.getByRole("button", { name: /运营活动.*ACT/ }).waitFor();
    await p.goto(BASE + `/o/${org.slug}/p/${project.slug}?tab=settings`);
    const panel = p.locator("[data-project-item-types]");
    const story = panel.locator("[data-item-type]", { hasText: "STORY" });
    await story.getByText("跟随组织", { exact: true }).waitFor();
    await story.getByRole("button", { name: "本项目单独设置", exact: true }).click();
    if (await dialog.getByRole("textbox").count() !== 7) throw new Error("单独设置应预填组织的 7 个阶段");
    await dialog.getByRole("button", { name: "删除第 5 个阶段", exact: true }).click();
    await dialog.getByRole("button", { name: "保存", exact: true }).click();
    await dialog.waitFor({ state: "hidden" });
    await story.getByText("本项目单独一套", { exact: true }).waitFor();
    if (await story.getByText("设计输出", { exact: true }).count()) throw new Error("项目阶段应已删除设计输出");
    if (await panel.getByText("跟随组织", { exact: true }).count() !== 3) throw new Error("其余三个类型应跟随组织");
    await shot("project-types");
    await p.goto(BASE + `/stories/new?project=${project.id}`);
    const chain = p.getByRole("group", { name: "阶段", exact: true });
    await chain.getByText("需求确认", { exact: true }).waitFor();
    if (await chain.locator("[data-stage-name]").count() !== 6 || await chain.getByText("设计输出", { exact: true }).count()) throw new Error("新建需求应采用项目单独设置的阶段");
    await p.goto(BASE + `/o/${org.slug}/p/${project.slug}?tab=settings`);
    p.once("dialog", (d) => d.accept());
    await story.getByRole("button", { name: "改回跟随组织", exact: true }).click();
    await story.getByText("跟随组织", { exact: true }).waitFor();
    await p.goto(BASE + `/stories/new?project=${project.id}`);
    await chain.getByText("设计输出", { exact: true }).waitFor();
    if (await chain.locator("[data-stage-name]").count() !== 7) throw new Error("恢复跟随后应采用组织的 7 个阶段");
  } finally { await c.close(); }
});

// 左侧菜单常驻「新建需求」：项目 editor 及以上可见（项目页带 ?project=），viewer 看不到；窄屏抽屉里同样有
await step("story-nav-entry", async () => {
  if (!TEAM_ID) throw new Error("story-flow failed");
  const c2 = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c2.newPage(); watch(p);
  const openNew = () => p.getByRole("button", { name: "新建", exact: true }).filter({ visible: true }).first().click();
  const entry = () => p.getByRole("menuitem", { name: /^新建需求/ });
  try {
    await login(p, "member@example.com");
    await p.goto(BASE + "/");
    await p.getByRole("navigation", { name: "模块" }).getByRole("link", { name: /工作台/ }).waitFor();
    await openNew();
    if (await entry().count()) throw new Error("viewer 不应有新建需求入口");
    await p.keyboard.press("Escape");
    await call(demo, "PUT", `/projects/${project.id}/groups/${TEAM_ID}`, { role: "editor" });
    await p.reload();
    await openNew(); await entry().click();
    await p.waitForURL((u) => u.pathname === "/stories/new");
    await p.getByRole("heading", { name: "新建需求" }).waitFor();
    await p.goto(BASE + "/?project=demo");
    await openNew(); await entry().click();
    await p.waitForURL((u) => u.pathname === "/stories/new" && u.searchParams.get("project") === project.id);
    await p.screenshot({ path: `${OUT}/nav-default.png` });
    await p.setViewportSize({ width: 390, height: 844 });
    await p.goto(BASE + "/");
    await openNew(); await entry().waitFor();
    await p.screenshot({ path: `${OUT}/nav-mobile-drawer.png` });
    await entry().click();
    await p.getByRole("heading", { name: "新建需求" }).waitFor();
  } finally {
    await call(demo, "PUT", `/projects/${project.id}/groups/${TEAM_ID}`, { role: "viewer" });
    await c2.close();
  }
});
await step("mobile-dark", async () => {
  await page.setViewportSize({ width: 375, height: 800 });
  await page.evaluate(() => localStorage.setItem("openui-theme-mode", '"dark"'));
  await page.goto(voteUrl);
  await page.getByText("技术选型投票").waitFor();
  await page.screenshot({ path: `${OUT}/mobile-dark-vote.png`, fullPage: true });
  await page.goto(voteUrl + "/results");
  await page.locator(".tally").first().waitFor();
  await page.screenshot({ path: `${OUT}/mobile-dark-results.png`, fullPage: true });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  if (overflow) throw new Error("horizontal page overflow at 375px");
  await page.goto(BASE + "/board");
  await page.locator(".tile").first().waitFor();
  await page.screenshot({ path: `${OUT}/mobile-dark-home.png`, fullPage: true });
  if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) throw new Error("home horizontal overflow at 375px");
});
await step("reduced-motion", async () => {
  // 开启「减少动态效果」：页面正常，所有动画/过渡时长归零，无运行中的动画残留
  const c2 = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
  const p = await c2.newPage();
  watch(p);
  const settled = async (where) => {
    await p.waitForTimeout(100);
    const r = await p.evaluate(() => ({
      running: document.getAnimations().filter((a) => a.playState === "running" && a.effect?.getComputedTiming().duration > 0).map((a) => a.animationName ?? a.transitionProperty ?? "waapi"),
      hidden: [...document.querySelectorAll(".list > *, .bento > *")].filter((e) => getComputedStyle(e).opacity !== "1").length,
    }));
    if (r.running.length || r.hidden) throw new Error(`${where}: running ${r.running} hidden rows ${r.hidden}`);
  };
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + "/board?project=demo");
    await p.locator(".tile-title", { hasText: "示例：vote.openui" }).waitFor();
    await settled("project");
    await p.goto(BASE + "/?project=demo");
    const ind = p.locator("[data-slot=tabs-indicator]").first();
    if ((await ind.evaluate((e) => getComputedStyle(e).transitionDuration)).split(",").some((d) => d.trim() !== "0s")) throw new Error("indicator transition not zeroed");
    await p.goto(BASE + "/board?project=demo");
    await p.getByRole("group", { name: "筛选" }).getByRole("button", { name: /^报告/ }).click();
    await p.locator(".tile-title", { hasText: "只读报告" }).click(); // 格子 → 页面（减少动态时不走 View Transition）
    await p.getByText("技术选型投票").waitFor();
    await settled("vote");
    await p.goto(BASE + "/pages/" + IDS["示例：report.openui"]);
    await p.getByText("2026 Q3 运营报告").waitFor();
    await settled("report");
    await p.screenshot({ path: `${OUT}/reduced-motion-report.png`, fullPage: true });
  } finally { await c2.close(); }
});
// 事项列表沿用当前模块导航；旧项目地址已经跳转到工作台，不再断言旧项目标签。
await step("story-tab-wide", async () => {
  if (!REQ_ID) throw new Error("story-flow failed");
  const c2 = await browser.newContext({ viewport: { width: 1920, height: 1080 } });
  const p = await c2.newPage(); watch(p);
  const pageW = async () => (await p.locator(".page-enter > *").first().boundingBox()).width;
  const same = (a, b, what) => { if (Math.abs(a - b) > 2) throw new Error(`${what} width ${a} != ${b}`); };
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + "/board?project=demo");
    await p.locator(".tile").first().waitFor();
    const full = await pageW();
    // 保留原有 Bug 列表、新建、详情和编辑的宽屏检查，入口改为当前模块地址。
    await p.goto(BASE + "/bugs?project=demo");
    await p.locator("[data-bug-row=BUG-1]").waitFor();
    same(await pageW(), full, "bugs tab");
    await p.screenshot({ path: `${OUT}/bug-tab-1920.png` });
    await p.goto(BASE + "/bugs?tab=reported");
    await p.locator("[data-bug-row=BUG-1]").waitFor();
    same(await pageW(), full, "/bugs");
    await p.screenshot({ path: `${OUT}/bug-mine-1920.png` });
    const bugId = (await p.locator("[data-bug-row=BUG-1] a").first().getAttribute("href")).split("/").pop();
    await p.goto(BASE + "/bugs/new");
    await p.getByRole("combobox", { name: "项目" }).waitFor();
    same(await pageW(), full, "/bugs/new");
    const main = await p.getByRole("textbox", { name: "描述（Markdown）", exact: true }).filter({ visible: true }).boundingBox();
    const side = await p.getByRole("complementary", { name: "Bug 属性" }).boundingBox();
    if (!(side.x > main.x + main.width)) throw new Error("bug form should be main + side columns at 1920");
    await p.screenshot({ path: `${OUT}/bug-new-1920.png` });
    await p.goto(BASE + "/projects/" + project.id + "/bugs/new");
    await p.getByRole("complementary", { name: "Bug 属性" }).waitFor();
    same(await pageW(), full, "/projects/:pid/bugs/new");
    await p.goto(BASE + "/pages/" + bugId);
    await p.locator("[data-bug-key]").waitFor();
    same(await pageW(), full, "/bugs/:id");
    await p.screenshot({ path: `${OUT}/bug-detail-1920.png`, fullPage: true });
    await p.goto(BASE + "/bugs/" + bugId + "/edit");
    await p.getByRole("complementary", { name: "Bug 属性" }).waitFor();
    same(await pageW(), full, "/bugs/:id/edit");
    await p.goto(BASE + "/stories?project=demo&tab=finished");
    await p.locator("[data-story-row=STORY-1]").getByText("支持订单部分退款").waitFor();
    if (Math.abs(await pageW() - full) > 2) throw new Error("事项列表应与看板同宽");
    if (await p.getByRole("link", { name: "新建需求", exact: true }).getAttribute("href") !== `/stories/new?project=${project.id}`) throw new Error("新建需求缺少项目");
    await p.screenshot({ path: `${OUT}/story-tab-1920.png` });
    await p.locator("[data-story-row=STORY-1]").getByRole("link").click();
    await p.waitForURL(new RegExp(`/pages/${REQ_ID}$`));
    await p.locator("[data-stage-panel]").waitFor();
    await p.goto(BASE + "/stories?project=demo&tab=finished");
    await p.locator("[data-story-row=STORY-1]").waitFor();
    await p.setViewportSize({ width: 1440, height: 900 });
    await p.screenshot({ path: `${OUT}/story-tab-1440.png` });
    await p.goto(BASE + "/bugs?project=demo");
    await p.locator("[data-bug-row=BUG-1]").waitFor();
    await p.screenshot({ path: `${OUT}/bug-tab-1440.png` });
    await p.setViewportSize({ width: 390, height: 844 });
    if (await p.evaluate(() => document.documentElement.scrollWidth > innerWidth)) throw new Error("bugs tab horizontal overflow at 390");
    await p.screenshot({ path: `${OUT}/bug-tab-390.png`, fullPage: true });
    await p.goto(BASE + "/stories?project=demo&tab=finished");
    await p.locator("[data-story-row=STORY-1]").waitFor();
    await p.evaluate(() => localStorage.setItem("openui-theme-mode", '"dark"'));
    await p.setViewportSize({ width: 390, height: 844 });
    await p.reload();
    await p.locator("[data-story-row=STORY-1]").waitFor();
    if (await p.evaluate(() => document.documentElement.scrollWidth > innerWidth)) throw new Error("事项列表在 390px 横向溢出");
    await p.screenshot({ path: `${OUT}/story-tab-mobile-dark.png`, fullPage: true });
    await p.goto(BASE + "/bugs/new");
    await p.getByRole("complementary", { name: "Bug 属性" }).waitFor();
    if (await p.evaluate(() => document.documentElement.scrollWidth > innerWidth)) throw new Error("/bugs/new horizontal overflow at 390");
    await p.screenshot({ path: `${OUT}/bug-new-mobile-dark.png`, fullPage: true });
  } finally { await c2.close(); }
});
// 详情右栏固定为 380px；新建表单仍与 Bug 表单同宽。
await step("story-wide", async () => {
  if (!REQ_ID) throw new Error("story-flow failed");
  const c2 = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c2.newPage();
  watch(p);
  const settle = () => p.waitForFunction(() => document.getAnimations().every((x) => x.playState !== "running"));
  const box = async (sel) => (await p.locator(sel).first().boundingBox());
  try {
    await login(p, "demo@example.com");
    // Bug 详情（对照）：整页宽度与正文主栏宽度
    await p.goto(BASE + "/bugs?project=demo");
    const bugHref = await p.locator("[data-bug-row=BUG-1] a").first().getAttribute("href");
    await p.goto(BASE + bugHref);
    await p.locator("[data-bug-key]").waitFor();
    await settle();
    const bugPage = await box("[data-bug]");
    await p.screenshot({ path: `${OUT}/bug-detail-1440.png` });
    await p.goto(BASE + "/bugs/new");
    await p.getByRole("complementary", { name: "Bug 属性" }).waitFor();
    const bugForm = await box("[data-bug-form]");
    // 需求详情
    await p.goto(BASE + "/pages/" + REQ_ID);
    await p.locator("[data-req-code]").getByText("STORY-1").waitFor();
    await settle();
    const reqPage = await box("[data-req]");
    const reqMain = await box("[data-req] > div > div");
    if (reqPage.width < bugPage.width - 1) throw new Error(`story detail narrower than bug detail: ${reqPage.width} < ${bugPage.width}`);
    if (Math.abs(reqMain.width - (reqPage.width - 380 - 28)) > 2) throw new Error(`正文应给面板预留 380px，并留 28px 间距：${reqMain.width}`);
    if (await p.locator("[data-stage-panel]").evaluate((el) => getComputedStyle(el).position) !== "sticky") throw new Error("阶段面板必须吸顶");
    const side = await p.locator("[data-stage-panel]").boundingBox();
    if (!(side.x > reqMain.x + reqMain.width)) throw new Error("story detail should be main + side columns at 1440");
    await p.screenshot({ path: `${OUT}/story-detail-1440.png` });
    await p.setViewportSize({ width: 390, height: 844 });
    await settle();
    if (await p.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) throw new Error("story detail horizontal overflow at 390");
    await p.screenshot({ path: `${OUT}/story-detail-390.png`, fullPage: true });
    await p.setViewportSize({ width: 1440, height: 900 });
    // 新建需求：与 Bug 新建页同宽，主栏（正文）+ 右栏（需求属性）
    await p.goto(BASE + `/stories/new?project=${project.id}`);
    await p.getByRole("heading", { name: "新建需求" }).waitFor();
    const form = await box("[data-req-form]");
    if (form.width < bugForm.width - 1) throw new Error(`new story form narrower than new bug form: ${form.width} < ${bugForm.width}`);
    const body = await p.getByRole("textbox", { name: "正文（Markdown）", exact: true }).filter({ visible: true }).boundingBox();
    const props = await p.getByRole("complementary", { name: "需求属性" }).boundingBox();
    if (!(props.x > body.x + body.width)) throw new Error("new story form should be main + side columns at 1440");
    // 右栏里的字段单列排布，不溢出右栏（指派的成员 / 群组上下排）
    const fs = await p.locator("[data-req-assign] fieldset").evaluateAll((els) => els.map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.right, r.y]; }));
    if (fs.length !== 2 || fs.some(([, right]) => right > props.x + props.width + 1) || fs[1][2] <= fs[0][2]) throw new Error("assignee fieldsets should stack inside side column: " + JSON.stringify([fs, props]));
    await settle();
    await p.screenshot({ path: `${OUT}/story-new-1440.png` });
  } finally { await c2.close(); }
});
await step("sidebar-project-nav", async () => {
  const c2 = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c2.newPage();
  watch(p);
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + "/board");
    const nav = p.getByRole("navigation", { name: "项目" });
    const proj = nav.getByRole("link", { name: /^演示项目/ });
    await proj.click();
    await p.waitForURL((u) => u.pathname === "/board" && u.searchParams.get("project") === "demo");
    if (await nav.locator("ul, li").count()) throw new Error("项目筛选不应有子项");
    await proj.and(p.locator('[aria-current="true"]')).waitFor();
    await p.getByRole("navigation", { name: "模块" }).getByRole("link", { name: /工作台/ }).click();
    const tabs = p.getByRole("tablist").first();
    await tabs.getByRole("tab", { name: "概览", selected: true }).waitFor();
    const title = p.getByRole("heading", { name: "演示项目", exact: true });
    const besideTitle = async () => {
      const h = await title.boundingBox(), b = await tabs.boundingBox();
      if (!(b.x > h.x && b.x - h.x - h.width < 60 && Math.abs(b.y + b.height / 2 - h.y - h.height / 2) < 8)) throw new Error("项目分段应紧跟标题");
    };
    if (await p.locator("main header > span [role=tablist]").count()) throw new Error("项目分段不应出现在面包屑行");
    await besideTitle();
    await tabs.getByRole("tab", { name: "成员与群组" }).click();
    await p.waitForURL((u) => u.searchParams.get("tab") === "members" && u.searchParams.get("project") === "demo");
    await p.getByRole("heading", { name: "直接成员" }).waitFor();
    await besideTitle();
    await tabs.getByRole("tab", { name: "设置" }).click();
    await p.getByRole("heading", { name: "基本信息" }).waitFor();
    await p.waitForURL((u) => u.searchParams.get("tab") === "settings" && u.searchParams.get("project") === "demo");
    await besideTitle();
    await tabs.getByRole("tab", { name: "概览" }).click();
    await p.getByRole("heading", { name: "演示项目", exact: true }).waitFor();
    await p.screenshot({ path: `${OUT}/project-nav.png` });
    await p.evaluate(() => localStorage.setItem("openui-theme-mode", '"dark"'));
    await p.setViewportSize({ width: 390, height: 844 });
    await p.reload();
    await tabs.waitFor();
    if (await p.evaluate(() => document.documentElement.scrollWidth > innerWidth)) throw new Error("项目页在 390 像素下横向溢出");
    const h = await title.boundingBox(), b = await tabs.boundingBox();
    if (b.x + b.width > 390 || !(b.y >= h.y + h.height - 1 || Math.abs(b.y + b.height / 2 - h.y - h.height / 2) < 8)) throw new Error("窄屏项目分段应换行且不遮挡标题");
    await p.screenshot({ path: `${OUT}/project-nav-mobile-dark.png` });
    await p.getByRole("button", { name: "打开导航" }).click();
    await proj.and(p.locator('[aria-current="true"]')).waitFor();
    if (await nav.locator("ul, li").count()) throw new Error("窄屏项目筛选不应有子项");
    await p.screenshot({ path: `${OUT}/project-nav-drawer-dark.png` });
    await proj.click();
    await p.waitForURL((u) => u.searchParams.get("project") === "demo");
  } finally { await c2.close(); }
});
const task6Shots = "/tmp/kanban-codex/p2task6-shots";
mkdirSync(task6Shots, { recursive: true });
const task6Shot = async (p, name) => {
  await p.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running" || a.effect?.getComputedTiming().iterations === Infinity));
  await p.screenshot({ path: `${task6Shots}/${name}.png` });
};
// 所有事项共用评论，刷新后仍可见。
await step("item-comments", async () => {
  const item = await call(demo, "POST", "/pages", { project_id: project.id, title: "评论验收需求", kind: "openui", page_type: "requirement", visibility: "project", story: { body: "需求正文" } });
  const c = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c.newPage(); watch(p);
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + "/pages/" + item.id);
    await p.getByRole("tab", { name: "状态历史", exact: true }).click();
    await p.getByRole("textbox", { name: "写评论", exact: true }).filter({ visible: true }).pressSequentially("需求评论刷新后仍可见");
    await p.getByRole("button", { name: "发表评论", exact: true }).click();
    await toast2(p, "已发表评论");
    await p.reload();
    await p.locator("[data-item-comments] article").getByText("需求评论刷新后仍可见").waitFor();
    await p.locator("[data-req-history]").getByText("发表了评论").waitFor();
    await task6Shot(p, "story-comments-1440x900");
  } finally { await c.close(); }
});
// 旧 Bug 链接替换历史记录，统一详情保留环境、评论、附件与权限。
await step("bug-legacy-link", async () => {
  const bug = await call(demo, "POST", `/projects/${project.id}/bugs`, { title: "统一详情验收 Bug", severity: "major", description: "## 复现步骤\n退款填 0 时提示错误。", env: { branch: "fix/refund", commit_hash: "1234567890abcdef", dirty: true, app_version: "2.7.0", os: "macOS", commit_log: "修正金额校验", extra: { 浏览器: "Chrome" } } });
  await call(demo, "POST", `/stories/${bug.id}/comments`, { body: "已复现，准备修复", env: { branch: "fix/refund", commit_hash: "1234567890abcdef" } });
  const c = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await c.newPage(); watch(p);
  try {
    await login(p, "demo@example.com");
    await p.goto(BASE + "/stories/new?project=" + project.id);
    await p.getByRole("heading", { name: "新建需求", exact: true }).waitFor();
    await p.getByRole("group", { name: "需求类型", exact: true }).getByRole("button", { name: /需求.*STORY/ }).waitFor();
    if (await p.getByRole("group", { name: "需求类型", exact: true }).getByRole("button", { name: /Bug/ }).count()) throw new Error("新建需求不得混入 Bug 类型");
    await p.goto(BASE + `/stories?org=${org.slug}&project=${project.slug}`);
    await p.getByRole("heading", { name: "需求管理", exact: true }).waitFor();
    await p.locator('[data-story-row^="STORY-"]').first().waitFor();
    if (await p.locator(`[data-story-row="${bug.key}"]`).count()) throw new Error("需求列表不得混入 Bug");
    if (await p.getByRole("tab", { name: "Bug", exact: true }).count()) throw new Error("需求类型筛选不得混入 Bug");
    await p.goto(BASE + `/stories?org=${org.slug}&project=${project.slug}&type=BUG`);
    await p.waitForURL((u) => u.pathname === "/bugs" && u.searchParams.get("org") === org.slug && u.searchParams.get("project") === project.slug);
    await p.goto(BASE + `/projects/${project.id}/bugs/new`);
    await p.goto(BASE + `/stories/new?project=${project.id}&type=BUG`);
    await p.waitForURL((u) => u.pathname === `/projects/${project.id}/bugs/new`);
    await p.goto(BASE + "/bugs/" + bug.id);
    await p.waitForURL((u) => u.pathname === `/pages/${bug.id}`);
    await p.goBack();
    await p.waitForURL((u) => u.pathname === `/projects/${project.id}/bugs/new`);
    await p.goto(BASE + "/pages/" + bug.id);
    await p.locator(`[data-bug][data-bug-key="${bug.key}"][data-bug-status=open]`).waitFor();
    await p.getByRole("region", { name: "描述", exact: true }).getByText("退款填 0 时提示错误。").waitFor();
    await p.getByRole("link", { name: "编辑", exact: true }).and(p.locator(`a[href="/bugs/${bug.id}/edit"]`)).waitFor();
    await p.getByRole("tab", { name: "信息", exact: true }).click();
    const env = p.getByRole("region", { name: "环境信息", exact: true });
    for (const text of ["fix/refund", "1234567890abcdef", "2.7.0", "macOS", "Chrome"]) await env.getByText(text, { exact: true }).waitFor();
    await env.scrollIntoViewIfNeeded();
    await task6Shot(p, "bug-info-1440x900");
    await p.getByRole("tab", { name: "状态历史", exact: true }).click();
    await p.locator("[data-item-comments][data-bug-comments] article").getByText("已复现，准备修复").waitFor();
    await p.locator("[data-bug-comments] article").getByText("fix/refund @ 12345678", { exact: true }).waitFor();
    await p.locator("[data-bug-history]").getByText("发表了评论").waitFor();
    await task6Shot(p, "bug-activity-1440x900");
    await p.setViewportSize({ width: 390, height: 844 });
    await task6Shot(p, "bug-detail-390x844");
    await p.getByRole("button", { name: "阶段与产出", exact: true }).click();
    await p.getByRole("tab", { name: "信息", exact: true }).click();
    await env.getByText("macOS", { exact: true }).waitFor();
    if (await p.evaluate(() => document.documentElement.scrollWidth > innerWidth)) throw new Error("Bug 详情在 390px 横向溢出");
    await env.scrollIntoViewIfNeeded();
    await task6Shot(p, "bug-info-390x844");
  } finally { await c.close(); }
});
console.log("console errors:", errors.length ? errors : "none");
await browser.close();
if (failed || errors.length) { console.log(`${failed} 个场景失败`); process.exit(1); }
