# 设计规范（方向 A：长春花工作台）

改 UI 以本文为依据。token 唯一定义处是 `web/src/theme.css`（`:root` 亮色、`.dark` 暗色），`web/src/index.css` 的 `@theme inline` 把它们注册成 Tailwind 工具类（`bg-primary`、`bg-primary-soft`、`bg-tone-f`、`text-tone-ink`、`shadow-pop`、`ease-rise` 等）。组件是 shadcn/ui（`web/src/components/ui`，`web/components.json` 已按官方方式初始化，可用 `npx shadcn@latest add` 管理；新增组件须把默认样式映射到本文 token），OpenUI 渲染组件 kanbanLibrary 在 `web/src/openui-lib`，两者共用同一套 token。

方向：熟悉的三栏工作台，白净安静；唯一的大胆是右栏那块长春花蓝的实色「等我处理」面板，眼睛第一落点永远是要你做的事。雾白画布 + 白卡 + 夜墨字 + 长春花蓝主色；珊瑚表示截止与提醒，薄荷表示已完成、实时与锁定。圆角卡片 14、面板 18、按钮与小块 10、胶囊 999。卡片只用 1px 描边、无阴影，只有浮层（菜单、对话框、命令栏、toast）一档柔影 `0 8px 24px rgb(22 26 51 / .10)`。不用渐变背景、毛玻璃、手写体；不用全大写小标签、「A · B · C」中点拼接、按钮文字后加 →。

信息架构（四大模块）：登录后左侧固定导航 = 品牌、组织切换、四个模块（0 工作台 / 1 看板 / 2 需求管理 / 3 BUG / 反馈，编号方块用类型色：投票蓝、架构紫、流程橙、珊瑚；带计数，等我处理与致命 Bug 用珊瑚角标）、组织切换下方是主按钮「新建」菜单（新建需求 / 提交 Bug / 发布页面 = MCP 接入说明）、项目列表（全局筛选 `?project=`，切模块时保留；分组标题右侧「+」新建项目，只对组织 owner / admin 显示，建好后自动选中为筛选）、底部当前用户与设置菜单；内容区顶栏 = 项目筛选胶囊（可清除）、搜索（⌘K 命令栏）。`lg`（1024）以下收成顶部条 + 抽屉（含「新建」）+ 底部标签栏（四个模块，中间一格「新建」）。首页 `/` 是数据仪表盘（数据来自 `GET /api/me/stats`）：标题 + 导出 CSV →「等我处理」一行紧凑入口（可展开成最多 10 行的列表）→ 时间范围 / 项目 / 成员三个大号筛选（写在地址栏 `range`、`bucket`、`member`，项目沿用 `?project=`）→ 左 3×2 KPI（第二排带小折线；「等我处理」没有历史值，不画折线）+ 右「活动」细柱图（每期页面、需求、Bug 三根并排，带浅色底轨，按日 / 周 / 月切换，`range=all` 只按月）→ 积压最多（珊瑚到橙渐变）/ 完成最好（绿渐变）→ 成员排行 / 群组排行（名次 + 升降三角，带读屏文字）。每块都有「表格」视图。项目主页 `/?project=slug` 的「概览」是同一个仪表盘固定在该项目（另有成员与群组 / 设置分段，`?tab=`）。页面详情：面包屑「看板 / 组织 / 项目」、题头、锁定提示条、主区 + 右栏（实时结果、版本、还没参与的人、页面信息、分享链接 / 复制链接 / 管理）。

需求管理（`/stories`）与 BUG / 反馈（`/bugs`）是独立业务入口。需求列表及新建需求的类型选项排除内置 Bug，保留异常排查和自定义非 Bug 类型；Bug 使用独立提交表单、严重程度、环境、来源和缺陷状态。共用事项详情组件时，导航选中、面包屑、详情文案和返回入口依实际类型归属对应业务。桌面侧栏、手机导航、命令菜单与新建菜单保持一致；后续同步上游 UI 时须保留这一区分（见 [同步约定](../AGENTS.md)）。

## 1. 颜色 token

| token | 亮色 | 暗色 | 用途 |
|---|---|---|---|
| `--background` | `#f6f7fb` | `#12142a` | 画布（雾白） |
| `--foreground` | `#161a33` | `#e8eaf6` | 正文、标题（夜墨） |
| `--card` / `--popover` | `#ffffff` | `#1a1d38` / `#1f2342` | 卡片、侧栏、弹层 |
| `--primary` | `#4a5cf0` | `#8b9bff` | 主按钮、等我处理面板、选中导航字色、票卡选中描边、焦点环（长春花蓝） |
| `--primary-foreground` | `#ffffff` | `#12142a` | 主色上的文字 |
| `--primary-soft` | `#eef0ff` | `#262c5c` | 选中导航底、我投的票卡底、当前版本行、倒计时圈轨道 |
| `--muted` | `#eceef5` | `#23274a` | 分段控件底、进度条轨道、骨架屏 |
| `--secondary` / `--accent` | `#f1f2f7` | `#23274a` / `#262a4e` | 灰徽标底（第 N 版 / 已截止）、悬停底 |
| `--muted-foreground` | `#5a6078` | `#a7acc7` | 二级文字 |
| `--faint` | `#666b83` | `#9097b8` | 三级文字（时间、计数、分组标题；在画布、白卡、muted、secondary、primary-soft 上都 ≥ 4.5:1） |
| `--border` | `#e4e7f0` | `rgb(255 255 255 / .09)` | 卡片 1px 描边 |
| `--input` | `#d5d9e6` | `rgb(255 255 255 / .16)` | 卡片悬停描边、缩略图连线、开关关闭态轨道 |
| `--input-border` | `#878da6` | `#676c95` | 表单控件（输入框、文本域、下拉、复选、单选）静止描边，卡片与画布上 ≥ 3:1（WCAG 1.4.11） |
| `--coral` / `-soft` / `-ink` | `#ee5c49` / `#fff0ec` / `#c53d2b` | `#ff8a7a` / `#3a2232` / `#ff9d8f` | 截止、提醒、「等你投票」徽标、等我处理角标；作文字用 `-ink` |
| `--mint` / `-soft` / `-ink` | `#019e86` / `#e3f6f1` / `#0c6b5a` | `#3cc9ad` / `#15343a` / `#6fdcc6` | 已完成、实时点、锁定提示条、「你已投」徽标、参与进度条 |
| `--destructive` / `--success` / `--warning` / `--info` | `#cb2b17` / `#077764` / `#a5481c` / `#2f63a6` | `#ff8a7a` / `#6fdcc6` / `#f2b266` / `#84b4f0` | 状态色 |

### 仪表盘图表色（`--dash-*`）

活动图三系列用品牌类型色重排后的前三位：亮 `#4a5cf0` `#019e86` `#8e63f2`，暗 `#6b7dff` `#14a08a` `#9a73f5`。它们并排出现，按相邻对用 dataviz 的 `validate_palette.js` 校验，亮暗都通过（最差相邻 CVD ΔE 21.2）；三色对白卡都 ≥ 3:1，另配图例和表格视图。暗色没直接用暗色类型色，因为那组太亮、不过亮度带。底轨 `--dash-track`、网格 `--dash-grid`、小折线面积 `--dash-wash`（主色 10%）；进度榜渐变 `--dash-bad-*`（珊瑚 → 橙）与 `--dash-good-*`（薄荷 → 绿）；涨跌 `--dash-up` / `--dash-down`。头像与项目色块用固定的深色类型色，不随暗色变浅，保证白字对比。

数据统计页（`/stats`）另加三组，组件在 `components/dash-charts.tsx`（`HBars`、`StackBars`、`Heatmap`）：

- **状态堆叠条**四段依次为 待处理 `--dash-st0`（亮 `#f0604c`，暗 `#e8604d`）、进行中 `--dash-1`、已完成 / 已修复 `--dash-2`、已拒绝 / 已关闭 `--dash-3`。按相邻对跑 `validate_palette.js`，亮暗都通过（最差相邻 CVD ΔE 亮 21.2、暗 16.9）。先试过「珊瑚 / 橙 / 绿 / 灰」，橙和珊瑚太近，灰的色度也不够，所以放弃。段间留 2px 间隙，段下直接写数，配图例和表格视图。
- **严重程度** `--dash-sev0..3`：珊瑚单色相，从致命到轻微由深到浅（暗色反过来，由亮到暗）；固定按严重程度排序，每行前面有文字，不只靠颜色区分。
- **活跃热力** `--dash-h0..4`：长春花单色相五级，`h0` 和底轨同色，表示 0；`h1..h3` 在 `h0` 与 `h4` 之间按 OKLCH 明度等距（亮 `#bbc6ff` `#8e9cfc` `#6770f0`，暗 `#37438a` `#495be0` `#7184fe`），保证第一档和空格、卡片能分开；浅档对卡片不到 3:1，靠悬停数值和表格视图兜底。图例写「少 → 多」。

入口：侧栏四个模块下方，隔一条细分隔线，单独一项「数据统计」，用柱状图图标、不编号（它是只读视图，不是第五个模块）；放在项目列表上方，所以同样受项目筛选控制。手机端在左上角菜单（抽屉）里；工作台标题旁有「查看统计」链接；Ctrl K 搜「统计」也能找到。

「知识库」（`/kb`）紧跟在「数据统计」下面，同样不编号、受项目筛选控制，图标用书本（`BookOpenText`），Ctrl K 搜「知识」可达。列表是白卡：来源类型小胶囊（需求橙 `flow`、Bug 珊瑚 `form`、文档蓝 `book`、成员提交绿 `report` 的糖纸色）、非「已提炼」时再加状态胶囊（待提炼灰、提炼失败珊瑚、人工修改主色浅底）、标题、摘要前 3 行、标签与来源编号。页面类型 `knowledge` 在前端统一称「知识文档」，避免与这个菜单重名。

### 页面类型色

每种类型一组变量：强调色 `--t-x`（图标、缩略图描边）、浅底 `--t-x-f`（图标方块、缩略图填充；`-l` 同值，保留变量名）、文字色 `--t-x-ink`。元素加 `data-tone="vote|form|report|flow|arch|book|task|api"` 后用 `bg-tone-f` / `bg-tone` / `text-tone` / `text-tone-ink`。

| 类型 | 亮 强调 / 浅底 / 文字 | 暗 强调 / 浅底 / 文字 |
|---|---|---|
| 投票 `vote` | `#4a5cf0` / `#eef0ff` / `#4352d6` | `#8b9bff` / `#262c5c` / `#a5b1ff` |
| 报告 `report` | `#019e86` / `#e3f6f1` / `#077764` | `#3cc9ad` / `#15343a` / `#6fdcc6` |
| 流程 `flow` | `#d17706` / `#fff3e3` / `#a85c0a` | `#f5a54a` / `#3a2c25` / `#f7b366` |
| 架构 `arch` | `#8e63f2` / `#f2ecff` / `#6c45cf` | `#ab8cff` / `#2d2557` / `#bea6ff` |
| 表单 `form` | `#ee5c49` / `#fff0ec` / `#c53d2b` | `#ff8a7a` / `#3a2232` / `#ff9d8f` |
| 知识库 `book` | `#0c93d8` / `#e5f4fd` / `#1672a6` | `#5bb8f0` / `#17304a` / `#7cc8f5` |
| 任务树 / 需求 `task` | `#d9488f` / `#fdedf5` / `#b0326f` | `#f07ab5` / `#3d1f33` / `#f59cc8` |
| 接口文档 `api` | 复用架构紫 `arch` 一组 | 复用架构紫 `arch` 一组 |

### 对比度核对（WCAG AA：正文 ≥ 4.5:1，大字/图形 ≥ 3:1）

改任何颜色后重算这张表。半透明底按其下层颜色混合后计算（徽标浅底叠在卡片上）；✗ 表示该主题未达标。2026-11-15 polish 后按 `theme.css` 全量重算，共 107 组 × 亮暗 = 214 项，未达标 10 项，均为装饰线或有文字 / 数值 / 表格视图兜底的图表色，见「结果」列。

| 组合 | 要求 | 亮 前景 / 背景 | 亮 | 暗 前景 / 背景 | 暗 | 结果 |
|---|---|---|---|---|---|---|
| 正文/中性：foreground / background | ≥4.5 | `#161a33` / `#f6f7fb` | 15.95 | `#e8eaf6` / `#12142a` | 15.12 | 通过 |
| 正文/中性：foreground / card | ≥4.5 | `#161a33` / `#ffffff` | 17.08 | `#e8eaf6` / `#1a1d38` | 13.73 | 通过 |
| 正文/中性：foreground / popover | ≥4.5 | `#161a33` / `#ffffff` | 17.08 | `#e8eaf6` / `#1f2342` | 12.73 | 通过 |
| 正文/中性：foreground / muted | ≥4.5 | `#161a33` / `#eceef5` | 14.73 | `#e8eaf6` / `#23274a` | 12.00 | 通过 |
| 正文/中性：foreground / secondary | ≥4.5 | `#161a33` / `#f1f2f7` | 15.28 | `#e8eaf6` / `#23274a` | 12.00 | 通过 |
| 次要文字：muted-foreground / background | ≥4.5 | `#5a6078` / `#f6f7fb` | 5.81 | `#a7acc7` / `#12142a` | 8.08 | 通过 |
| 次要文字：muted-foreground / card | ≥4.5 | `#5a6078` / `#ffffff` | 6.21 | `#a7acc7` / `#1a1d38` | 7.34 | 通过 |
| 次要文字：muted-foreground / muted | ≥4.5 | `#5a6078` / `#eceef5` | 5.36 | `#a7acc7` / `#23274a` | 6.41 | 通过 |
| 次要文字：muted-foreground / secondary | ≥4.5 | `#5a6078` / `#f1f2f7` | 5.56 | `#a7acc7` / `#23274a` | 6.41 | 通过 |
| 次要文字：muted-foreground / primary-soft | ≥4.5 | `#5a6078` / `#eef0ff` | 5.49 | `#a7acc7` / `#262c5c` | 5.87 | 通过 |
| 三级文字 faint：faint / background | ≥4.5 | `#666b83` / `#f6f7fb` | 4.91 | `#9097b8` / `#12142a` | 6.30 | 通过 |
| 三级文字 faint：faint / card | ≥4.5 | `#666b83` / `#ffffff` | 5.26 | `#9097b8` / `#1a1d38` | 5.72 | 通过 |
| 三级文字 faint：faint / popover | ≥4.5 | `#666b83` / `#ffffff` | 5.26 | `#9097b8` / `#1f2342` | 5.30 | 通过 |
| 三级文字 faint：faint / muted | ≥4.5 | `#666b83` / `#eceef5` | 4.53 | `#9097b8` / `#23274a` | 5.00 | 通过 |
| 三级文字 faint：faint / secondary | ≥4.5 | `#666b83` / `#f1f2f7` | 4.70 | `#9097b8` / `#23274a` | 5.00 | 通过 |
| 三级文字 faint：faint / primary-soft | ≥4.5 | `#666b83` / `#eef0ff` | 4.64 | `#9097b8` / `#262c5c` | 4.57 | 通过 |
| 主色：primary-foreground / primary（主按钮） | ≥4.5 | `#ffffff` / `#4a5cf0` | 5.15 | `#12142a` / `#8b9bff` | 7.10 | 通过 |
| 主色：primary 文字 / card（链接、text-primary） | ≥4.5 | `#4a5cf0` / `#ffffff` | 5.15 | `#8b9bff` / `#1a1d38` | 6.45 | 通过 |
| 主色：primary 文字 / background | ≥4.5 | `#4a5cf0` / `#f6f7fb` | 4.81 | `#8b9bff` / `#12142a` | 7.10 | 通过 |
| 主色：primary 文字 / primary-soft（选中导航） | ≥4.5 | `#4a5cf0` / `#eef0ff` | 4.54 | `#8b9bff` / `#262c5c` | 5.15 | 通过 |
| 主色：destructive 按钮文字（亮 white / 暗 primary-foreground） | ≥4.5 | `#ffffff` / `#cb2b17` | 5.39 | `#12142a` / `#ff8a7a` | 7.91 | 通过 |
| 主色：secondary-foreground / secondary（次按钮） | ≥4.5 | `#161a33` / `#f1f2f7` | 15.28 | `#e8eaf6` / `#23274a` | 12.00 | 通过 |
| 徽标：success / success 12% on card | ≥4.5 | `#077764` / `#e1efec` | 4.63 | `#6fdcc6` / `#243449` | 7.66 | 通过 |
| 徽标：warning / warning 15% on card | ≥4.5 | `#a5481c` / `#f2e4dd` | 4.75 | `#f2b266` / `#3a333f` | 6.54 | 通过 |
| 徽标：info / info 12% on card | ≥4.5 | `#2f63a6` / `#e6ecf4` | 5.12 | `#84b4f0` / `#272f4e` | 6.09 | 通过 |
| 徽标：destructive / destructive 10% on card | ≥4.5 | `#cb2b17` / `#faeae8` | 4.61 | `#ff8a7a` / `#31283f` | 6.10 | 通过 |
| 徽标：destructive 文字 / card | ≥4.5 | `#cb2b17` / `#ffffff` | 5.39 | `#ff8a7a` / `#1a1d38` | 7.18 | 通过 |
| 徽标：coral-ink / coral-soft | ≥4.5 | `#c53d2b` / `#fff0ec` | 4.64 | `#ff9d8f` / `#3a2232` | 7.20 | 通过 |
| 徽标：coral-ink / card | ≥4.5 | `#c53d2b` / `#ffffff` | 5.15 | `#ff9d8f` / `#1a1d38` | 8.20 | 通过 |
| 徽标：mint-ink / mint-soft | ≥4.5 | `#0c6b5a` / `#e3f6f1` | 5.73 | `#6fdcc6` / `#15343a` | 8.03 | 通过 |
| 徽标：mint-ink / card | ≥4.5 | `#0c6b5a` / `#ffffff` | 6.43 | `#6fdcc6` / `#1a1d38` | 9.97 | 通过 |
| 徽标：success / card | ≥4.5 | `#077764` / `#ffffff` | 5.48 | `#6fdcc6` / `#1a1d38` | 9.97 | 通过 |
| 徽标：warning / card | ≥4.5 | `#a5481c` / `#ffffff` | 5.93 | `#f2b266` / `#1a1d38` | 8.88 | 通过 |
| 徽标：info / card | ≥4.5 | `#2f63a6` / `#ffffff` | 6.08 | `#84b4f0` / `#1a1d38` | 7.65 | 通过 |
| 徽标：primary-foreground / primary（默认 Badge） | ≥4.5 | `#ffffff` / `#4a5cf0` | 5.15 | `#12142a` / `#8b9bff` | 7.10 | 通过 |
| 页面类型色：t-vote-ink / t-vote-f（来源胶囊文字） | ≥4.5 | `#4352d6` / `#eef0ff` | 5.43 | `#a5b1ff` / `#262c5c` | 6.47 | 通过 |
| 页面类型色：t-vote-ink / card | ≥4.5 | `#4352d6` / `#ffffff` | 6.15 | `#a5b1ff` / `#1a1d38` | 8.09 | 通过 |
| 页面类型色：t-vote 图标 / t-vote-f（图标方块，非文字 ≥3） | ≥3 | `#4a5cf0` / `#eef0ff` | 4.54 | `#8b9bff` / `#262c5c` | 5.15 | 通过 |
| 页面类型色：t-vote 图标 / card（非文字 ≥3） | ≥3 | `#4a5cf0` / `#ffffff` | 5.15 | `#8b9bff` / `#1a1d38` | 6.45 | 通过 |
| 页面类型色：t-form-ink / t-form-f（来源胶囊文字） | ≥4.5 | `#c53d2b` / `#fff0ec` | 4.64 | `#ff9d8f` / `#3a2232` | 7.20 | 通过 |
| 页面类型色：t-form-ink / card | ≥4.5 | `#c53d2b` / `#ffffff` | 5.15 | `#ff9d8f` / `#1a1d38` | 8.20 | 通过 |
| 页面类型色：t-form 图标 / t-form-f（图标方块，非文字 ≥3） | ≥3 | `#ee5c49` / `#fff0ec` | 3.02 | `#ff8a7a` / `#3a2232` | 6.30 | 通过 |
| 页面类型色：t-form 图标 / card（非文字 ≥3） | ≥3 | `#ee5c49` / `#ffffff` | 3.35 | `#ff8a7a` / `#1a1d38` | 7.18 | 通过 |
| 页面类型色：t-report-ink / t-report-f（来源胶囊文字） | ≥4.5 | `#077764` / `#e3f6f1` | 4.89 | `#6fdcc6` / `#15343a` | 8.03 | 通过 |
| 页面类型色：t-report-ink / card | ≥4.5 | `#077764` / `#ffffff` | 5.48 | `#6fdcc6` / `#1a1d38` | 9.97 | 通过 |
| 页面类型色：t-report 图标 / t-report-f（图标方块，非文字 ≥3） | ≥3 | `#019e86` / `#e3f6f1` | 3.00 | `#3cc9ad` / `#15343a` | 6.41 | 通过 |
| 页面类型色：t-report 图标 / card（非文字 ≥3） | ≥3 | `#019e86` / `#ffffff` | 3.37 | `#3cc9ad` / `#1a1d38` | 7.95 | 通过 |
| 页面类型色：t-flow-ink / t-flow-f（来源胶囊文字） | ≥4.5 | `#a85c0a` / `#fff3e3` | 4.57 | `#f7b366` / `#3a2c25` | 7.40 | 通过 |
| 页面类型色：t-flow-ink / card | ≥4.5 | `#a85c0a` / `#ffffff` | 5.00 | `#f7b366` / `#1a1d38` | 9.08 | 通过 |
| 页面类型色：t-flow 图标 / t-flow-f（图标方块，非文字 ≥3） | ≥3 | `#d17706` / `#fff3e3` | 3.02 | `#f5a54a` / `#3a2c25` | 6.61 | 通过 |
| 页面类型色：t-flow 图标 / card（非文字 ≥3） | ≥3 | `#d17706` / `#ffffff` | 3.31 | `#f5a54a` / `#1a1d38` | 8.12 | 通过 |
| 页面类型色：t-arch-ink / t-arch-f（来源胶囊文字） | ≥4.5 | `#6c45cf` / `#f2ecff` | 5.37 | `#bea6ff` / `#2d2557` | 6.66 | 通过 |
| 页面类型色：t-arch-ink / card | ≥4.5 | `#6c45cf` / `#ffffff` | 6.19 | `#bea6ff` / `#1a1d38` | 7.90 | 通过 |
| 页面类型色：t-arch 图标 / t-arch-f（图标方块，非文字 ≥3） | ≥3 | `#8e63f2` / `#f2ecff` | 3.49 | `#ab8cff` / `#2d2557` | 5.24 | 通过 |
| 页面类型色：t-arch 图标 / card（非文字 ≥3） | ≥3 | `#8e63f2` / `#ffffff` | 4.03 | `#ab8cff` / `#1a1d38` | 6.21 | 通过 |
| 页面类型色：t-book-ink / t-book-f（来源胶囊文字） | ≥4.5 | `#1672a6` / `#e5f4fd` | 4.68 | `#7cc8f5` / `#17304a` | 7.34 | 通过 |
| 页面类型色：t-book-ink / card | ≥4.5 | `#1672a6` / `#ffffff` | 5.26 | `#7cc8f5` / `#1a1d38` | 8.96 | 通过 |
| 页面类型色：t-book 图标 / t-book-f（图标方块，非文字 ≥3） | ≥3 | `#0c93d8` / `#e5f4fd` | 3.02 | `#5bb8f0` / `#17304a` | 6.14 | 通过 |
| 页面类型色：t-book 图标 / card（非文字 ≥3） | ≥3 | `#0c93d8` / `#ffffff` | 3.40 | `#5bb8f0` / `#1a1d38` | 7.49 | 通过 |
| 页面类型色：t-task-ink / t-task-f（来源胶囊文字） | ≥4.5 | `#b0326f` / `#fdedf5` | 5.27 | `#f59cc8` / `#3d1f33` | 7.26 | 通过 |
| 页面类型色：t-task-ink / card | ≥4.5 | `#b0326f` / `#ffffff` | 5.95 | `#f59cc8` / `#1a1d38` | 8.20 | 通过 |
| 页面类型色：t-task 图标 / t-task-f（图标方块，非文字 ≥3） | ≥3 | `#d9488f` / `#fdedf5` | 3.53 | `#f07ab5` / `#3d1f33` | 5.66 | 通过 |
| 页面类型色：t-task 图标 / card（非文字 ≥3） | ≥3 | `#d9488f` / `#ffffff` | 3.98 | `#f07ab5` / `#1a1d38` | 6.39 | 通过 |
| 焦点与边界：ring 80% / card（焦点环，≥3） | ≥3 | `#6e7df3` / `#ffffff` | 3.58 | `#7482d7` / `#1a1d38` | 4.63 | 通过 |
| 焦点与边界：ring 80% / background（焦点环，≥3） | ≥3 | `#6c7bf2` / `#f6f7fb` | 3.41 | `#7380d4` / `#12142a` | 4.98 | 通过 |
| 焦点与边界：input 描边 / card（输入框边界，1.4.11 ≥3） | ≥3 | `#878da6` / `#ffffff` | 3.29 | `#676c95` / `#1a1d38` | 3.25 | 通过 |
| 焦点与边界：border 描边 / card（卡片分界，装饰性，仅参考） | ≥3 | `#e4e7f0` / `#f6f7fb` | 1.15 ✗ | `#27293d` / `#12142a` | 1.27 ✗ | 豁免：装饰性分界，不是控件边界（1.4.11 不要求） |
| 焦点与边界：coral 截止/角标点 / card（≥3） | ≥3 | `#ee5c49` / `#ffffff` | 3.35 | `#ff8a7a` / `#1a1d38` | 7.18 | 通过 |
| 焦点与边界：mint 实时点/进度条 / card（≥3） | ≥3 | `#019e86` / `#ffffff` | 3.37 | `#3cc9ad` / `#1a1d38` | 7.95 | 通过 |
| 焦点与边界：primary 进度/选中描边 / card（≥3） | ≥3 | `#4a5cf0` / `#ffffff` | 5.15 | `#8b9bff` / `#1a1d38` | 6.45 | 通过 |
| 图表：chart-1 / card（≥3） | ≥3 | `#4a5cf0` / `#ffffff` | 5.15 | `#8b9bff` / `#1a1d38` | 6.45 | 通过 |
| 图表：chart-2 / card（≥3） | ≥3 | `#da6c1e` / `#ffffff` | 3.42 | `#f59d4f` / `#1a1d38` | 7.69 | 通过 |
| 图表：chart-3 / card（≥3） | ≥3 | `#1e907f` / `#ffffff` | 3.92 | `#2ac3bb` / `#1a1d38` | 7.54 | 通过 |
| 图表：chart-4 / card（≥3） | ≥3 | `#0f92f7` / `#ffffff` | 3.24 | `#5197c6` / `#1a1d38` | 5.16 | 通过 |
| 图表：chart-5 / card（≥3） | ≥3 | `#c83846` / `#ffffff` | 5.11 | `#e07084` / `#1a1d38` | 5.34 | 通过 |
| 图表：dash-1 / card（≥3） | ≥3 | `#4a5cf0` / `#ffffff` | 5.15 | `#6b7dff` / `#1a1d38` | 4.70 | 通过 |
| 图表：dash-2 / card（≥3） | ≥3 | `#019e86` / `#ffffff` | 3.37 | `#14a08a` / `#1a1d38` | 5.03 | 通过 |
| 图表：dash-3 / card（≥3） | ≥3 | `#8e63f2` / `#ffffff` | 4.03 | `#9a73f5` / `#1a1d38` | 4.81 | 通过 |
| 图表：dash-st0 / card（≥3） | ≥3 | `#f0604c` / `#ffffff` | 3.24 | `#e8604d` / `#1a1d38` | 4.86 | 通过 |
| 图表：dash-bad-a / card（≥3） | ≥3 | `#ee5c49` / `#ffffff` | 3.35 | `#ff7a66` / `#1a1d38` | 6.44 | 通过 |
| 图表：dash-bad-b / card（≥3） | ≥3 | `#f5a03a` / `#ffffff` | 2.11 ✗ | `#e8902a` / `#1a1d38` | 6.62 | 豁免：渐变条起点，终点 dash-bad-a ≥ 3，条旁有百分比与表格视图 |
| 图表：dash-good-a / card（≥3） | ≥3 | `#019e86` / `#ffffff` | 3.37 | `#14a08a` / `#1a1d38` | 5.03 | 通过 |
| 图表：dash-good-b / card（≥3） | ≥3 | `#4fd18b` / `#ffffff` | 1.94 ✗ | `#3cc98a` / `#1a1d38` | 7.76 | 豁免：渐变条终点，起点 dash-good-a ≥ 3，条旁有百分比与表格视图 |
| 图表：dash-sev0 / card（严重程度，≥3） | ≥3 | `#b8321f` / `#ffffff` | 5.98 | `#ff9d8f` / `#1a1d38` | 8.20 | 通过 |
| 图表：dash-sev1 / card（严重程度，≥3） | ≥3 | `#e0533d` / `#ffffff` | 3.84 | `#f07a68` / `#1a1d38` | 6.02 | 通过 |
| 图表：dash-sev2 / card（严重程度，≥3） | ≥3 | `#ee8573` / `#ffffff` | 2.55 ✗ | `#c95a4a` / `#1a1d38` | 3.95 | 豁免：每行前有文字与数字，另有表格视图 |
| 图表：dash-sev3 / card（严重程度，≥3） | ≥3 | `#f2a596` / `#ffffff` | 1.98 ✗ | `#9a4639` / `#1a1d38` | 2.59 ✗ | 豁免：每行前有文字与数字，另有表格视图 |
| 图表：dash-h1 / card（热力，≥3 或配数字） | ≥3 | `#bbc6ff` / `#ffffff` | 1.66 ✗ | `#37438a` / `#1a1d38` | 1.83 ✗ | 豁免：热力格悬停显示数值并有表格视图；h1 与空格 h0 可区分（亮 1.46 / 暗 1.59） |
| 图表：dash-h2 / card（热力，≥3 或配数字） | ≥3 | `#8e9cfc` / `#ffffff` | 2.53 ✗ | `#495be0` / `#1a1d38` | 3.02 | 豁免：热力格悬停显示数值并有表格视图；h1 与空格 h0 可区分（亮 1.46 / 暗 1.59） |
| 图表：dash-h3 / card（热力，≥3 或配数字） | ≥3 | `#6770f0` / `#ffffff` | 4.08 | `#7184fe` / `#1a1d38` | 5.04 | 通过 |
| 图表：dash-h4 / card（热力，≥3 或配数字） | ≥3 | `#3c4bd0` / `#ffffff` | 6.75 | `#a5b1ff` / `#1a1d38` | 8.09 | 通过 |
| 图表：dash-up 文字 / card | ≥4.5 | `#077764` / `#ffffff` | 5.48 | `#6fdcc6` / `#1a1d38` | 9.97 | 通过 |
| 图表：dash-down 文字 / card | ≥4.5 | `#d03b3b` / `#ffffff` | 4.80 | `#ff8a7a` / `#1a1d38` | 7.18 | 通过 |
| 图表：muted-foreground 轴标签 / card | ≥4.5 | `#5a6078` / `#ffffff` | 6.21 | `#a7acc7` / `#1a1d38` | 7.34 | 通过 |
| 硬编码：white / #1e2a5a（组织头像 shell.tsx:396） | ≥4.5 | `#ffffff` / `#1e2a5a` | 13.69 | `#ffffff` / `#1e2a5a` | 13.69 | 通过 |
| 硬编码：white / #6c4cf5（AVATAR_BG ui.tsx:619） | ≥4.5 | `#ffffff` / `#6c4cf5` | 5.26 | `#ffffff` / `#6c4cf5` | 5.26 | 通过 |
| 硬编码：white / #9e5627（AVATAR_BG ui.tsx:619） | ≥4.5 | `#ffffff` / `#9e5627` | 5.51 | `#ffffff` / `#9e5627` | 5.51 | 通过 |
| 硬编码：white / #ae4064（AVATAR_BG ui.tsx:619） | ≥4.5 | `#ffffff` / `#ae4064` | 5.65 | `#ffffff` / `#ae4064` | 5.65 | 通过 |
| 硬编码：white / #286cac（AVATAR_BG ui.tsx:619） | ≥4.5 | `#ffffff` / `#286cac` | 5.48 | `#ffffff` / `#286cac` | 5.48 | 通过 |
| 硬编码：white / #1a776d（AVATAR_BG ui.tsx:619） | ≥4.5 | `#ffffff` / `#1a776d` | 5.38 | `#ffffff` / `#1a776d` | 5.38 | 通过 |
| 硬编码：white / #42782a（AVATAR_BG ui.tsx:619） | ≥4.5 | `#ffffff` / `#42782a` | 5.31 | `#ffffff` / `#42782a` | 5.31 | 通过 |
| 硬编码：white / #4352d6（AVA workbench.tsx:160） | ≥4.5 | `#ffffff` / `#4352d6` | 6.15 | `#ffffff` / `#4352d6` | 6.15 | 通过 |
| 硬编码：white / #0c7f6b（AVA workbench.tsx:160） | ≥4.5 | `#ffffff` / `#0c7f6b` | 4.93 | `#ffffff` / `#0c7f6b` | 4.93 | 通过 |
| 硬编码：white / #6c45cf（AVA workbench.tsx:160） | ≥4.5 | `#ffffff` / `#6c45cf` | 6.19 | `#ffffff` / `#6c45cf` | 6.19 | 通过 |
| 硬编码：white / #a85c0a（AVA workbench.tsx:160） | ≥4.5 | `#ffffff` / `#a85c0a` | 5.00 | `#ffffff` / `#a85c0a` | 5.00 | 通过 |
| 硬编码：white / #1672a6（AVA workbench.tsx:160） | ≥4.5 | `#ffffff` / `#1672a6` | 5.26 | `#ffffff` / `#1672a6` | 5.26 | 通过 |
| 硬编码：white / #c8402e（AVA workbench.tsx:160） | ≥4.5 | `#ffffff` / `#c8402e` | 4.97 | `#ffffff` / `#c8402e` | 4.97 | 通过 |

## 2. 字体

- 拉丁字母与数字：**Onest**（自带等宽数字 tnum，OFL；可变字重，自托管 `@fontsource-variable/onest`，由 `web/src/main.tsx` 引入，按 unicode-range 只拉用到的子集；CSP 为 `font-src 'self' data:`，不能用 Google Fonts CDN）。
- 中文：**系统栈**（PingFang SC / Hiragino Sans GB / Microsoft YaHei / Noto Sans CJK SC / Noto Sans SC），不加载中文网络字体。
- 字重 600 做标题与数字；数字一律 `tabular-nums`，倒计时圈与「9 / 15」用等宽字体。

| 层级 | 字号 / 字重 | 用法 |
|---|---|---|
| 首页问候 | 26px（手机 22px）/ 600 | 「下午好，林晓」 |
| 详情大标题 | 28px（手机 24px）/ 600 | 题头 h1，带 `data-vt` 做共享元素过渡 |
| 卡片标题 | 15px / 600 | |
| 等我处理面板标题 / 待办卡标题 | 16px / 14px，600 | |
| 报告关键数字 | 20px / 600 | 卡片 kpi 格 |
| 正文 | 14px / 400，行高 1.55 | |
| 次要文字 | 12–13px，`muted-foreground` / `faint` | |

## 3. 圆角

`--radius: 10px`：`rounded-lg` = 10px（按钮、输入框、小块）。专用：卡片 `rounded-[14px]`、右栏卡片 16px、等我处理面板 18px、待办卡 13px、分段控件 11px（选中块 8px）、类型图标方块 10px（详情 14px）、徽标与头像 `rounded-full`。

## 4. 阴影

零阴影：层级只靠颜色深浅与尺寸。

| 工具类 | 用途 |
|---|---|
| `shadow-pop` | 唯一一档投影：下拉菜单、Select、对话框（含「管理页面」）、AlertDialog、命令栏、toast、图表 tooltip |
| `shadow-card` | 值为 1px `border` 色描边（不是投影）：`surface` 工具类 = `rounded-[20px] bg-card shadow-card`，OpenUI 卡片沿用；筛选分段的选中块 |
| `shadow-card-hover` | 值为 1px `input` 色描边 |

`shadow-primary` / `shadow-primary-press` 保留变量名，值为 `none`。

## 5. 动效

原则：静止时外观与无动效时完全一致，只在交互、数据变化或首次进入时出现；每个动效都要能回答「它告诉用户什么」；时长 150–500ms；悬停只换颜色。交互组件 Tabs / Dialog / AlertDialog / DropdownMenu / Tooltip / Accordion / Checkbox / RadioGroup / Switch 用 animate-ui（基于 motion）；格子墙、正在发生、票卡翻面等页面级动效用 motion（`motion/react`）；其余用浏览器原生能力（CSS、View Transitions、IntersectionObserver）。全部随包打进 bundle，符合 CSP `script-src 'self'`。

| 变量 | 值 | 用途 |
|---|---|---|
| `--dur-fast` | 150ms | 颜色切换、格子淡出 |
| `--dur-base` | 200ms | 默认过渡、命令栏缩放淡入 |
| `--dur-slow` | 250ms | 路由切换淡入 |
| `--dur-flip` | 500ms | 票卡翻面、填充上涨 |
| `--ease-standard` | `cubic-bezier(.2,.8,.2,1)` | 统一缓动 |
| `--ease-rise` | `cubic-bezier(.22,1,.36,1)` | 填充上涨、格子入场与重排、进度环 |
| `--ease-pop` | `cubic-bezier(.3,1.5,.5,1)` | 只用于 ≤ 24px 的小元素弹入 |
| `--ease-spring` | `linear(…)` 过冲约 5% | 按钮松开回弹 |

| 动效 | 规范 | 实现位置 |
|---|---|---|
| **标志：投票翻面** | 提交成功、票卡第一次拿到结果时，整组票卡沿 Y 轴翻面 500ms（前 250ms 转到侧面 `rotateY 0→90°`，切换成结果态，后 250ms 从 `-90°` 转回），透视 2400px；页面加载时已是结果态则不翻 | `openui-lib/forms.tsx` `Tickets` / `useFlip` |
| **标志：票卡填充上涨** | 结果态票卡底部（竖排大行为左侧）按得票比例涨出填充：首次出现 `scaleY 0→1` 500ms `--ease-rise`；之后新票到达时高度/宽度 400ms 过渡；我投的卡填充为 `primary-soft` | `forms.tsx`、`index.css` `.ticket-fill` |
| 首页格子错落入场 | 本次会话首页第一次加载：格子淡入、上移 14px、从 .98 放大，350ms，每格错开 40ms，第 11 格起同时；之后切筛选、翻页、返回不再播 | `pages/feed.tsx`（模块级 `played`） |
| 切换筛选/项目重排 | 格子 `layout` 350ms 平滑重排到新位置（dense 网格），离开的格子 150ms 淡出缩小，新格子 200ms 淡入；筛选分段与顶栏项目胶囊的选中块 `layoutId` 弹簧滑动 300ms | `pages/feed.tsx`、`shell.tsx` |
| 倒计时滚动 | 待办格倒计时每整分钟刷新；数字变化时旧值上移淡出、新值自下滚入，300ms | `pages/feed.tsx` `Roll`、`ui.tsx` `useNow` |
| 实时动态新事件 | 30 秒轮询（页面不可见时暂停，回来立即拉），新事件从顶部滑入（`y -14→0` 300ms），其余条目 `layout` 下移 | `pages/feed.tsx` `ActivityFeed` |
| 标题共享元素过渡 | 点格子标题进入详情：标题（`data-vt`）作为 `page-title` 300ms 移到题头 h1，其余内容交叉淡入；浏览器后退时反向（格子墙有模块级缓存，返回时立即渲染）；最多等目标 300ms；不支持 View Transitions 时直接切换 | `router.tsx`、`pages/feed.tsx`、`pages/view.tsx`、`index.css` |
| 进度环 | 参与人数变化时 `stroke-dashoffset` 500ms 过渡 | `pages/view.tsx` `Progress` |
| 迷你结果条 / 结果明细计数条 | 首次出现从 0 生长（`scaleX` 360ms），数字滚动到终值（450ms）；新提交到达时宽度过渡、整行闪一下主色底 | `pages/feed.tsx`、`pages/results.tsx`、`openui-lib/util.tsx` `CountUp` |
| 提交确认 | 提交按钮「✓ 已提交」勾描边画出 + 外圈柔光 480ms；结果可见时 900ms 后展开结果明细 | `forms.tsx`、`pages/view.tsx` |
| 命令栏 | 打开/关闭 200ms 缩放（95%↔100%）+ 淡入淡出 | `components/ui/command.tsx` |
| 路由切换 | 内容区 `.page-enter` 淡入 + 上移 4px，250ms | `main.tsx`、`index.css` |
| 按钮按下回弹 | 按下 75ms 缩到 `.97` 并下沉 1px；松开 320ms `--ease-spring` | `button.tsx`、`index.css` |
| 骨架屏微光 | `bg-muted` 上一道浅色高光扫过，1.4s 一轮 | `skeleton.tsx`、`index.css` |
| 图表首次绘制 | 550ms，只在首次进入视口时播一次 | `openui-lib/charts-impl.tsx` |

- 不做：鼠标跟随微光、噪点纹理、悬停抬起/放大、报告滚动逐块揭示、庆祝彩点。
- `prefers-reduced-motion: reduce`：所有 CSS 过渡与动画时长、延迟归零，去掉位移/缩放；票卡不翻面、填充直接到位；格子不错落入场；骨架屏微光、闪底色、成功柔光、勾描边不播；数字直接显示终值；不走 View Transitions；animate-ui 用 `AnimateUIProvider tempo=0.01`，motion 用 `MotionConfig reducedMotion="user"` + 默认过渡时长 0（`ui.tsx` `REDUCED`）。新增动效必须同时处理这两处。

## 6. 组件状态规范

| 状态 | 规范 |
|---|---|
| hover | 主按钮 `brightness(1.04)`；secondary/ghost 胶囊换 `accent` 底；格子不位移不放大（整格可点，标题是拉伸链接）；未选票卡底色换 `accent` |
| active（按下） | 按钮 `scale(.97)` + 下沉 1px（松开走 `--ease-spring` 回弹）；票卡 `scale(.99)`，chip `scale(.97)` |
| focus-visible | `ring-[3px] ring-ring/80`（与背景 ≥ 3:1）；票卡用 `has-[:focus-visible]` 在整卡上显示；格子在拉伸链接的 `::after` 上显示 |
| disabled | `opacity-50`、`pointer-events-none` |
| selected | 票卡：**3px 主色描边 + 卡片底**，字母变主色；Chips：主色描边 + 10% 主色底；顶栏项目胶囊：李子墨底 + 白字（`layoutId` 滑动底块）；筛选分段：白底胶囊滑动 |
| locked（已提交） | 每版每人限交一次。原题按提交数据回填：选中票卡加「✓ 你投的」标签（`data-on`），其余票卡 70% 不透明（`data-dim`），Chips 未选项 `opacity-45 saturate-50`，文本框只读；整组 `inert`；按钮「✓ 已提交（第 N 版）」；题头右侧锁定提示卡「你已投给 B. NATS / 第 N 版答案已锁定」；结果对我可见时票卡涨出比例。登录用户取 view 的 `my_response`，匿名访客与临时链接访问取 localStorage（`relay_resp_{page_id}_v{version}`）；HTML 页面由桥接脚本按 relay:init 的 `my_response` 回填锁定 |
| 历史版本 | 多于 1 个版本时题头元信息里有「第 N 版」下拉，右栏「版本」列表可切换（都写 URL `?version=N`）；看历史版本时主区顶部主色浅底提示「你在看第 N 版，当前是第 M 版」+「回到最新版」，内容一律只读；交过上一版、当前版未交时提示「页面已更新到第 M 版，可以重新提交」，格子墙里它重新变成待办格 |
| closed（已截止） | `closes_at` 已过或 view `submit_block_reason="closed"`：提示「已截止，不再接受提交」，表单只读、不渲染提交按钮，题头胶囊显示「已截止」；结果可见时票卡直接显示比例；格子墙不再把它算作待办 |
| loading | `<Button loading>`：显示旋转 spinner、禁用、`aria-busy`，防止重复提交；数据加载用 `Skeleton`（`bg-muted` 底 + 微光扫过） |
| success | 提交按钮短暂（1.8s）变为「✓ 已提交」（勾描边画出 + 外圈淡绿柔光）并不可再点；同时 `toast.ok()`（带绿色勾） |
| error | 校验失败：字段下方红字 + 提交按钮抖动；提交失败：按钮抖动并 `aria-invalid` 标红，按钮旁红字写明原因，`toast.err()` 带红色叹号并写明原因 |

滑块：拇指 20px 白色，拖动时放大 1.1，右上角数值变主色并略放大。

## 7. 图表配色

| 序号 | 亮色 | 暗色 |
|---|---|---|
| `--chart-1` | `#6c4cf5` 葡萄紫（主色） | `#9c86ff` |
| `--chart-2` | `#da6c1e` 杏橙 | `#f59d4f` |
| `--chart-3` | `#1e907f` 海盐青 | `#2ac3bb` |
| `--chart-4` | `#0f92f7` 晴空蓝 | `#5197c6` |
| `--chart-5` | `#c83846` 樱桃红 | `#e07084` |

- 首色取主色，其余四色以类型强调色（杏子、海盐、晴空、樱花）为锚点，在 OKLCH 网格（L 0.35–0.9、C 0.08–0.22、每 10°）里搜索：正常视觉与 protan / deutan / tritan 三种色弱模拟（Machado 2009，严重度 1.0）下任意两色 OKLab ΔE ≥ 8（亮色最小 8.4：deutan 下海盐青 vs 樱桃红；暗色最小 8.1：deutan 下青 vs 粉红），与卡片底对比均 ≥ 3:1（亮色最低 3.24，暗色最低 5.36），并取离锚点最近的一组。
- 按序号取色，序列超过 5 个循环取色——超过 5 个应拆图或合并为「其他」。
- 堆叠柱用 1px 卡片色描边分隔；网格线虚线 `border` 色；坐标轴文字 `muted-foreground`。
- 交互：悬停图例项或图形，对应系列保持不透明、其余降到 30%；tooltip 用 popover 底 + `shadow-pop`。
- 环形图中心显示占比最大的一项（如「52%」+「直销」），不显示合计。

## 8. 布局

外壳：登录后左侧导航 220px（≥ 1500 宽 248px），sticky 满高；`lg` 以下隐藏，改为 56px 顶部条（菜单按钮、品牌、搜索图标），导航进左侧抽屉。内容最宽 1920px，左右留白 16 / 24 / 32px。搜索框（⌘K / Ctrl K 命令栏）放在各页标题行右侧。

### 工作台（首页、项目页）

- 头部：问候语（首页）/ 项目名（项目页）+ 副标题「本周新增 N 个页面，有 M 件事等你处理」+ 搜索框；下方类型分段：全部 / 投票 / 报告 / 流程与架构 / 表单 / 知识文档，带计数。
- 卡片网格 `repeat(auto-fill,minmax(260px,1fr))`、间距 16px，按 `updated_at` 分组「今天 / 本周（含昨天）/ 更早」。卡片：类型图标方块 + 项目名 + 「某人 发布，时间」+ 状态徽标（等你投票 / 等你填写 珊瑚、你已投 / 你已填 薄荷、已截止 / 第 N 版 灰）、标题（拉伸链接，整卡可点）、内容预览（收集类前 6 张懒加载结果条，否则显示「n / N 人已投」与进度条；报告 `highlights` 三格或 `summary`；流程 / 架构通用缩略图；知识库 `summary` 按行显示为目录）、底部「✦ 模型」或发布者 + 票数与截止。
- 右栏 340px（≥ 1500 宽 372px）：实色「等我处理」面板（收集类、接受提交、未截止、我没交当前版本；按截止升序；倒计时圈按剩余时间占比走，剩余 < 2 天变珊瑚；按钮「去投票 / 去填写」；提交后卡片向右滑出）+「实时动态」（`GET /api/activity`，最多 12 条，30 秒轮询，接口 404 时不显示）。窄于 1280 时面板移到卡片上方（没有待办时隐藏）、动态移到卡片下方。
- 空状态：「接入 agent」引导（建令牌 + 复制 MCP 配置）。

### 页面详情

- 面包屑（组织 / 项目 / 标题）+ 搜索框；题头：48px 类型图标、28px 标题、元信息（类型、发布者、生成模型、第 N 版或版本下拉、更新时间、截止（珊瑚））。已提交时薄荷色锁定提示条「你在第 N 版投给了 B. NATS，答案已锁定…」。
- 主区 + 右栏 340px（≥ 1500 宽 392px），间距 28px；**窄于 1100px 时右栏移到内容下方**。
- 主区：OpenUI / HTML 内容 →「你的回答」（主色左边线）→「大家的理由」卡片网格（最多 6 条）→ 结果明细折叠区（`aria-label="结果"`，`?panel=results` 直达）→ 同项目的相关页面（只取列表缓存，最多 3 个）。
- 右栏：实时结果（「n / N 人已投」、薄荷进度条；已提交 / 截止 / 历史版本且结果可见时显示第一个选项字段的结果条，我的选择高亮，弹簧动效；提交者头像）、版本列表（点选写 `?version=`）、还没参与的人（`participation.pending`）、页面信息、按钮「分享链接 / 复制链接 / 管理」。「管理」打开对话框（页面设置与临时链接）。
- 票卡：单选 / 多选一律竖排选项行（68px 高：40px 字母方块、名称、说明；选中 2px 主色描边 + 主色浅底、字母方块实色；锁定后其余 50% 透明；有结果时从左侧按比例填充并显示票数），不撑破承托卡；选项标签「B. NATS」拆成字母 B + 名称 NATS，没有字母前缀时按序号补 A、B、C；radio / checkbox 本体视觉隐藏，承担键盘与读屏（`aria-label` 为完整标签）。

### 管理端页面

组织页、项目成员与设置、令牌、账号、组织列表：`Page`，1024px 居中。

| 场景 | 规则 |
|---|---|
| 组织 / 项目卡片 | `grid-cols-[repeat(auto-fill,minmax(260px,1fr))]`（`TILES`） |
| 列表 + 新建表单 | `.split`：`xl`（≥1280）起主列 + 右侧栏 400px，以下上下堆叠 |
| 设置类面板 | `.cols-2`：`xl` 起两列分组 |
| 表单控件 | `.form` 最宽 `max-w-2xl`；搜索框 `.search` 最宽 `max-w-md` |
| 结果（独立页 `/pages/:id/results`） | 有统计时 `xl` 起左侧统计 360px、右侧明细；详情页内嵌时统计单列在上、明细在下 |

### OpenUI 内容

- KPI、图表卡、表格自身是 `surface`；已在卡片里的表格/表单/图表不再加表面（`InSurface` 上下文）。外壳题头 h1 已是页面标题，正文第一个 `large-heavy` 标题与之相同时隐藏。
- 多列规则：KPI / Snippet / Overview 卡 `auto-fit minmax(220px,1fr)`；纵向 Stack 中连续 ≥ 2 个图表卡自动并排（≥1280px 两列，≥1800px 三列）；横向 `Stack(…, "row", …, wrap=true)` 子项 `flex: 1 1 220px`；环形/饼图容器宽 ≥ 420px 时图例放右侧。
- 文本输入框最宽 `max-w-3xl`；正文段落 `.md p/li` 最宽 `80ch`。
- 自动多列与票卡只改渲染，不改提交数据格式（`{action, form, values, params}`，见 `docs/api.md`）。

### Markdown 编辑器

需求正文、补充说明与 Bug 描述 / 评论统一使用按需加载的 Vditor（默认即时渲染 `ir`，工具栏可切换分屏预览 `sv`，中文界面）；展示端仍用 `Md`。编辑器只从站内 `/vditor/dist` 读取静态资源，亮暗主题随根元素 `.dark` 切换；圆角、边框、字体和焦点颜色沿用站点 token。正文用大尺寸（宽屏撑满视口剩余高度、不超出屏幕，矮屏保底 360px；窄屏约 `60dvh`），评论用约 6 行的小尺寸，工具栏可换行且正文不撑破窄屏。图片粘贴、拖拽与上传使用同一附件回调；新建需求尚无 id 时关闭上传并保留创建后上传的提示。与 `Md` 展示保持一致：不做代码高亮，行内 / 块公式与 mermaid、echarts、PlantUML、markmap 等图表都按普通文本 / 代码显示，站内只发布 Lute、中文语言包、图标与亮暗主题等运行时必需资源（见 `web/vite.config.ts` 白名单）。
