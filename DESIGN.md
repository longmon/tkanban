---
name: Team Kanban
description: agent 发布、人来决定的团队看板与晨光漫射画廊工作台（Sunlit Studio Canvas · 悬浮毛玻璃侧岛 + Double-Bezel 器物卡片 + 长春花靛蓝）
colors:
  primary: "#4a5cf0"
  primary-foreground: "#ffffff"
  primary-soft: "rgb(74 92 240 / 0.09)"
  background: "#f3f4f9"
  sidebar: "rgb(255 255 255 / 0.74)"
  sidebar-foot: "transparent"
  foreground: "#14172b"
  card: "#ffffff"
  secondary: "rgb(20 23 43 / 0.04)"
  muted: "rgb(20 23 43 / 0.045)"
  muted-foreground: "#4c526b"
  faint: "#5b617a"
  border: "rgb(20 23 43 / 0.065)"
  input: "rgb(20 23 43 / 0.11)"
  input-border: "#7d849e"
  destructive: "#c93424"
  coral: "#c93424"
  coral-soft: "#fcece9"
  coral-ink: "#a8281a"
  mint: "#0c7754"
  mint-soft: "#e9f6f0"
  mint-ink: "#085c40"
  success: "#086647"
  warning: "#9a4714"
  info: "#4a5cf0"
  t-report: "#3344b8"
  t-arch: "#0f8486"
  t-flow: "#0f8486"
  t-book: "#b2650c"
  t-api: "#6941c6"
  t-vote: "#d45622"
  t-form: "#487511"
  t-task: "#0284c7"
  t-aikb: "#936412"
typography:
  display:
    fontFamily: "Onest Variable, Onest, PingFang SC, Hiragino Sans GB, Microsoft YaHei, Noto Sans CJK SC, sans-serif"
    fontSize: "28px"
    fontWeight: 600
    lineHeight: 1.25
    letterSpacing: "-0.01em"
  kpi:
    fontFamily: "Onest Variable, Onest, PingFang SC, Hiragino Sans GB, Microsoft YaHei, Noto Sans CJK SC, sans-serif"
    fontSize: "30px"
    fontWeight: 600
    lineHeight: 1.25
    letterSpacing: "-0.01em"
    fontFeature: "tnum"
  title:
    fontFamily: "Onest Variable, Onest, PingFang SC, Hiragino Sans GB, Microsoft YaHei, Noto Sans CJK SC, sans-serif"
    fontSize: "15px"
    fontWeight: 600
  body:
    fontFamily: "Onest Variable, Onest, PingFang SC, Hiragino Sans GB, Microsoft YaHei, Noto Sans CJK SC, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.55
  meta:
    fontFamily: "Onest Variable, Onest, PingFang SC, Hiragino Sans GB, Microsoft YaHei, Noto Sans CJK SC, sans-serif"
    fontSize: "13px"
    fontWeight: 400
  label:
    fontFamily: "Onest Variable, Onest, PingFang SC, Hiragino Sans GB, Microsoft YaHei, Noto Sans CJK SC, sans-serif"
    fontSize: "12px"
    fontWeight: 500
rounded:
  sm: "6px"
  md: "8px"
  lg: "10px"
  card: "20px"
  studio-card: "22px"
  side: "24px"
  bezel-shell: "26px"
  panel: "20px"
  pill: "9999px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "12px"
  lg: "16px"
  xl: "24px"
  2xl: "28px"
components:
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.primary-foreground}"
    rounded: "{rounded.pill}"
    height: "36px"
    padding: "8px 16px"
  button-secondary:
    backgroundColor: "{colors.secondary}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.pill}"
    height: "36px"
    padding: "8px 16px"
  button-outline:
    backgroundColor: "{colors.card}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.pill}"
    height: "36px"
    padding: "8px 16px"
  button-ghost-hover:
    backgroundColor: "{colors.secondary}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.pill}"
  input:
    backgroundColor: "transparent"
    textColor: "{colors.foreground}"
    rounded: "{rounded.md}"
    height: "36px"
    padding: "4px 12px"
  badge-success:
    textColor: "{colors.success}"
    rounded: "{rounded.pill}"
    padding: "2px 10px"
    typography: "{typography.label}"
  card:
    backgroundColor: "{colors.card}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.card}"
    padding: "24px"
  kpi-tile:
    backgroundColor: "{colors.card}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.panel}"
    padding: "18px"
    typography: "{typography.kpi}"
  nav-item:
    textColor: "{colors.muted-foreground}"
    rounded: "{rounded.lg}"
    padding: "8px 10px"
  nav-item-active:
    backgroundColor: "{colors.primary-soft}"
    textColor: "{colors.primary}"
    rounded: "{rounded.lg}"
    padding: "8px 10px"
---

# Design System: Team Kanban

> 本文件记录 **「晨光漫射画廊 · Sunlit Studio Canvas」** 设计系统（从「封闭后台 OA 框架 + 堆叠小药丸」向「通顶晨光空间画布 + 脱框悬浮毛玻璃侧岛 + Double-Bezel 同心器物卡片 + 减法非对称策展构图」升级），搭配 **Logo G「T-Doc 负空间轻浮雕章」**。token 定义处为 `web/src/theme.css`（`:root` 亮色、`.dark` 暗色），`web/src/index.css` 的 `@theme inline` 与 `@utility` 将其注册为 Tailwind 工具类；品牌标识组件位于 `web/src/components/brand-logo.tsx`。

## Overview

**Creative North Star: "晨光漫射画廊 × 悬浮磨砂器物"（Sunlit Studio Canvas · Floating Frosted Islands & Double-Bezel Craft）**

告别左墙 + 顶栏咬合的传统后台十字牢笼与死硬灰线表格感，以 **通顶暖灰紫调艺术馆哑光画布（`#f3f4f9`）**、**双源顶部漫射晨光 + 微细内联胶片纸感肌理** 为空间场域，其上脱框悬浮 **磨砂亚克力侧岛（`studio-island`）** 与 **双层同心圆角器物卡片（Double-Bezel：`bezel-shell` + `bezel-core`）**，保留 **长春花靛蓝（`#4a5cf0`）** 作为唯一品牌主色与空间焦点牵引。

界面在空间重构的同时严格延续 V2-1「**工作区 → 项目 → 三大支柱**」两级信息架构与「**需求管理（`/stories`）与 BUG 管理（`/bugs`）分离**」的业务边界：通过减法策展留白、半透明发丝呼吸线（`rgb(20 23 43 / 0.065)`）与高定漫反射空气影让核心文档、待决投票、需求流转与致命缺陷自然成为视觉焦点；主色**长春花靛蓝**（`#4a5cf0`）标出主行动与当前导航，**翡翠薄荷**（`#0c7754` / `#6ee7b7`）负责已完成、实时状态与脉冲信号，**朱砂珊瑚**（`#c93424`）负责告警、致命 Bug 与截止提醒。

动效采用物理流体缓动 `--ease-fluid`（`cubic-bezier(0.22, 1, 0.36, 1)`、`380ms`），悬停轻柔微浮现（`-2px` + 长春花蓝空气光晕），并在 `prefers-reduced-motion: reduce` 下全部关闭位移与缩放；`studio-island` 在 `prefers-reduced-transparency: reduce` 下自动回退为实色纯白/暗房卡底。中文走系统字体栈，拉丁与数字用自托管 `Onest Variable`，前端不引用任何外网字体或外网静态资源（全部 SVG 肌理为内联 data-URI）。

**Key Characteristics:**
- **通顶晨光画布**：`#f3f4f9` 暖灰紫调哑光画布叠加顶部双源低饱和径向柔光（固定视口不随滚动重绘）与 `opacity: 0.018`（暗色 `0.024`）内联 SVG `<feTurbulence>` 微纸感肌理
- **脱框悬浮岛舱（`studio-island`）**：`rounded-[24px]` + `rgb(255 255 255 / 0.74)` 磨砂亚克力底 + `backdrop-blur-xl` + `--shadow-island`（彻底取消 `--sidebar-foot` 后台灰底块，设为 `transparent`）
- **双层同心圆角器物（Double-Bezel）**：外槽 `bezel-shell`（`rounded-[26px]` + `6px` 内边距 + 半透明轻槽）嵌套内芯 `bezel-core`（`rounded-[20px]` + `--shadow-card`），实现 `26px - 6px = 20px` 精确同心光学边界；次要面板采用单层 `studio-card`（`rounded-[22px]`）
- **去硬线与去套娃**：边框退为 `6.5%` 透明发丝线，`clay-well` 改为无压迫半透明水彩软槽（`bg-black/[0.035] dark:bg-white/[0.05] shadow-none`），`clay-pill` 改为悬浮白瓷滑块
- **亮 / 暗双主题**：暗色模式为「**深邃暗房极光 · Ethereal Obsidian Studio**」（`#0b0d17` 画布 / `rgb(22 26 46 / 0.72)` 悬浮岛 / `#131729` 暗房卡 / `#171c31` 浮层 / `#8b9bff` 主色），以深邃靛青极光与微妙顶光微芒替代生硬白边，全表面对比度 ≥ 4.5:1

## Brand Identity: Logo G · T-Doc 负空间轻浮雕章（Monogram Page）

品牌标识采用 **Logo G 几何构型 × 长春花靛蓝轻浮雕**：

- **画布与底座**：`viewBox="0 0 64 64"`，圆角方印 `rx="15"`，底座使用轻盈垂直长春花靛蓝渐变（亮色 `#5567f5 → #4354e6`，暗色 `#697aff → #4f60ee`），内部镶嵌 `0.5px` 缩进的极细内缘描边（`x="0.5" y="0.5" width="63" height="63" rx="14.5" stroke-width="1"`），实现顶缘 `rgba(255,255,255,0.20)` 轻柔高光与底缘 `rgba(24,32,112,0.16)` 轻薄内沿。
- **文档顶梁与分类刻度**：顶部白色横梁 `rect(12, 13, 40, 10, rx=3)`，通过 `<mask>` 切出 3 道通透底釉的分类页签刻度槽（`x=22/33/43, y=13, w=2, h=4`），象征项目文档的多小类分类索引。
- **第一核心 `T` 字主干与轻量垫影**：中央纯白竖柱 `rect(27, 21, 10, 30, rx=2.5)` 与顶梁构成 Team Kanban 首字母 `T`；内部所有前景块下方垫 `1px` 极轻的深靛蓝垫层（`opacity="0.13" fill="#182070"`，偏移 `y+1` 且避开顶梁刻度槽，不用模糊 SVG filter），在 `16px–64px` 尺寸下精致通透。
- **两侧协同列与实时信号**：左侧协同列 `rect(12, 27, 11, 24, rx=3)` 与右上协同列 `rect(41, 27, 11, 15, rx=3)` 填充清透浅靛 `#c3cbff`（需求流转轨）；右下嵌入薄荷脉冲信号块 `rect(41, 45, 11, 6, rx=3)` 填充 `#6ee7b7`。
- **代码落点**：React 组件 `BrandMark`（使用 `useId()` 隔离渐变与遮罩 ID，避免多实例隐藏冲突）位于 `web/src/components/brand-logo.tsx`，同步落档于 `web/public/favicon.svg` 与 `site/favicon.svg`。

## Colors

晨光漫射画布配高对比度长春花靛蓝，翡翠薄荷与朱砂珊瑚分别承担完成/实时状态与告警/缺陷，三色互不混用。

### Primary
- **长春花靛蓝**（`primary: #4a5cf0`）：主按钮、选中导航文字、焦点环（`--ring` 同值）、票卡选中描边、品牌标底座。与白字对比度 `5.15:1`（`--primary-grad` 顶段 `#5263f2` 为 `4.75:1`），在纯白卡 `#ffffff` 上 `5.15:1`，在 `primary-soft` 叠于白卡（`#eff0fe`）上 `4.55:1`，在 `#f3f4f9` 画布上 `4.69:1`；暗色 `--primary: #8b9bff` 在 `#131729` 上 `6.96:1`、在 `#0b0d17` 上 `7.59:1`、在暗色悬浮白瓷胶囊 `#1b213a` 上 `6.21:1`。
- **水彩雾靛浅底**（`primary-soft: rgb(74 92 240 / 0.09)`；暗色 `rgb(139 155 255 / 0.13)`）：以通透 9% 水彩感浅底替代实色灰紫块，自然融入画布与白卡；用于我投的票卡、当前版本行、状态徽标与选中高亮。

### Secondary
- **朱砂珊瑚**（`coral: #c93424`）：截止时间、「等你投票」徽标、等我处理与致命 Bug 角标。作文字时用 `coral-ink`（`#a8281a`，在 `coral-soft` 上 `6.14:1`、在 `#f3f4f9` 上 `6.41:1`），浅底用 `coral-soft`（`#fcece9`）。
- **翡翠薄荷**（`mint: #0c7754`）：已完成、实时状态点（Logo G 右下脉冲点 `#6ee7b7`）、锁定提示条、「你已投」徽标、参与进度条。作文字时用 `mint-ink`（`#085c40`，在 `mint-soft` 上 `7.23:1`、在 `#f3f4f9` 上 `7.31:1`），浅底用 `mint-soft`（`#e9f6f0`）。

### Tertiary（8+1 文档小类语义色）
只用于侧栏小类树小标、类型方块、缩略图与来源胶囊，不用于大面积背景（亮色 `-ink` 在 `-f` 浅底 ≥ `5.31:1`，暗色 `-ink` 在 `-f` 与暗卡 ≥ `7.75:1`）：
- **报告**（`t-report: #3344b8`）：周报、调研报告、指标总结
- **架构图**（`t-arch: #0f8486`）：系统拓扑、模块依赖、部署结构
- **流程图**（`t-flow: #0f8486`）：业务流程、排障路径、状态流转
- **知识文档**（`t-book: #b2650c`）：工程规范、技术笔记、方案沉淀
- **接口文档**（`t-api: #6941c6`）：API 契约、字段定义、联调规范
- **投票**（`t-vote: #d45622`）：技术选型、方案表决
- **收集表单**（`t-form: #487511`）：结构化信息收集与问卷
- **任务树**（`t-task: #0284c7`）：拆解后的执行子任务树
- **AI 知识库**（`t-aikb: #936412`）：项目级 AI 知识库汇总
- **语义状态**：`success`（`#086647`）、`warning`（`#9a4714`）、`info`（`#4a5cf0`）、`destructive`（`#c93424`），在白卡与 `#f3f4f9` 画布上对比度均 ≥ `4.78:1`（暗色 ≥ `7.51:1`）。

### Neutral
- **晨光哑光画布**（`background: #f3f4f9`；暗色 `#0b0d17`）：带一丝极微妙暖灰紫调的艺术馆底台，叠加顶部双源径向漫射晨光与超细微胶片纸感。
- **悬浮磨砂侧岛**（`sidebar: rgb(255 255 255 / 0.74)` / `sidebar-foot: transparent`；暗色 `rgb(22 26 46 / 0.72)` / `transparent`）：脱框悬浮毛玻璃岛舱，取消底部灰底块。
- **器物主卡面**（`card: #ffffff`；暗色 `#131729`，浮层 `popover: #ffffff` / `#171c31`）：Double-Bezel 内核、独立艺术卡与浮层底色。
- **水彩半透软底**（`secondary: rgb(20 23 43 / 0.04)` / `muted: rgb(20 23 43 / 0.045)` / `accent: rgb(20 23 43 / 0.045)`；暗色 `rgb(255 255 255 / 0.05–0.065)`）：通透融入光场背景的分段轨道、进度条底槽、悬停底色。
- **深靛墨黑**（`foreground: #14172b`）：正文与标题（在 `#f3f4f9` 上 `16.10:1`、在 `#ffffff` 上 `17.69:1`；暗色 `#e8eaf6` 在 `#0b0d17` 上 `16.17:1`、在 `#131729` 上 `14.83:1`）。
- **二级墨灰**（`muted-foreground: #4c526b`）：说明文字、未选中导航（在 `#f3f4f9` 上 `7.01:1`、在 `#ffffff` 上 `7.70:1`、在悬浮侧岛上 `7.51:1`；暗色 `#a6acc7` 在各表面 `7.91–8.62:1`）。
- **雾灰靛**（`faint: #5b617a`）：三级文字（时间、计数、分组标题）；在 `#f3f4f9` 画布（`5.56:1`）、白卡（`6.11:1`）、悬浮侧岛（`5.96:1`）、`primary-soft` 叠于白卡/侧岛（`5.30–5.40:1`）、`muted`（`5.09–5.60:1`）上均 ≥ `5.0:1`；暗色 `#8f96b6` 在各表面 `4.93–6.65:1`。
- **发丝呼吸线与控件描边**：`border: rgb(20 23 43 / 0.065)`（暗色 `rgb(255 255 255 / 0.065)`）以 6.5% 透明发丝线消解表格僵硬感；`input: rgb(20 23 43 / 0.11)`；`input-border: #7d849e`（白卡 `3.71:1` / 画布 `3.37:1`，暗色 `#687092` 在暗卡 `3.66:1`，满足 WCAG 1.4.11）。

### Named Rules
**The Color-Means-State Rule（颜色即状态）.** 颜色严格分工：长春花靛蓝 = 品牌主操作与当前位置，翡翠薄荷 = 已完成与实时状态，朱砂珊瑚 = 要催 / 缺陷 / 告警，文档小类 = 信息分类，不做装饰；同一种含义全站只用一种颜色。

**The Ink-for-Text Rule（文字用墨色档）.** 珊瑚、翡翠和类型色作文字时一律用高对比度 `-ink` 档，亮块色只给图标、条和描边。

## Typography

**Display Font:** `Onest Variable`（自托管，回退 `Onest`、系统 sans）
**Body Font:** 同一族；中文走系统栈 `PingFang SC / Hiragino Sans GB / Microsoft YaHei / Noto Sans CJK SC`
**Label/Mono Font:** 代码与倒计时用系统等宽栈 `ui-monospace / SF Mono / Menlo / Consolas`

**Character:** 一套字族贯穿全站，层级只靠字号、字重和颜色。Onest 自带等宽数字，适合满屏计数、目录条数和 KPI。

### Hierarchy
- **Display**（600，28px，手机 22–24px，行高 1.25，-0.01em）：各页 h1 标题，详情页标题兼作共享元素过渡目标。看板、项目页用 26px。
- **KPI**（600，30px，手机 24px，等宽数字）：工作台与统计页的指标数字。
- **Title**（600，15px）：卡片标题、列表行标题。
- **Body**（400，14px，行高 1.55）：正文；agent 写的 markdown 段落最宽 80ch。
- **Meta**（400，13px）：说明、Tab 介绍、列表统计。
- **Label**（500，12px）：徽标、元信息、图例。

### Named Rules
**The Tabular Rule（数字对齐）.** 所有计数、票数、KPI、倒计时一律 `tabular-nums`，数字变化时宽度不跳。

**The No-Kicker Rule（不加小标签）.** 不用全大写小标签，不用「A · B · C」中点拼接，不在按钮文字后加箭头。

## Layout（通顶空间画布 × 悬浮岛 × 减法非对称策展）

- **破除 OA 十字牢笼：**
  - 放弃紧贴视口左缘与顶缘的满幅灰底框架与十字分割线，桌面端让通顶晨光画布直抵视口四周，左侧导航与顶部操作栏以 **脱框悬浮毛玻璃岛舱（`studio-island`）** 轻盈悬置其上（留出优雅呼吸边距），解放视野纵深。
  - 通过 **减法策展构图与非对称留白** 控制单卡信息密度：去掉冗余的套娃装饰胶囊，用留白、字号与漫反射层次自然区分主焦点与次要信息。
- **两级业务架构与三大支柱边界（长期保留）：**
  1. **第一级 · 工作区层（Organization / Workspace）**：承接项目大厅（新建 / 归档 / 切换项目）、工作区成员与全局治理；**0 项目或未选中项目时通过门控拦截引导新建或进入项目**，绝不在工作区层混放单项目的文档列表、需求列表或 BUG 列表。
  2. **第二级 · 项目层（Project）与三大支柱**：进入具体项目后，悬浮侧岛顶部提供「返回工作区大厅 + 当前项目切换器」，主体聚焦**三大业务支柱**：
     - **支柱一（C 位核心）：项目文档（默认展开 8 小类树）** —— 报告、架构图、流程图、知识文档、接口文档、投票、收集表单、任务树，并配 AI 知识库汇总入口。
     - **支柱二：需求管理（`/stories`）** —— 排除内置 `builtin=bug` 类型，承载产品规划、认领与验收。
     - **支柱三：BUG 与反馈（`/bugs`）** —— 独立管理缺陷严重程度、复现环境、来源、指派与修复状态。
     - 侧岛底部以通透无底块（`--sidebar-foot: transparent`）收拢项目概览、成员与统计等次级入口。
- **主从双栏阅读与内容区：** 主区随视口变宽、左右留白 `16 / 24 / 32px`（手机 / 平板 / 桌面）。详情页主区 + 右栏 `340px`（`≥1500px` 宽 `392px`），间距 `28px`；窄于 `1100px` 右栏移到内容下方。长文保持 `80ch` 行宽，主栏最宽 `--read-max`（`1080px`）。
- **网格：** 卡片墙与项目卡片 `repeat(auto-fill, minmax(260px, 1fr))`，间距 `16–20px`；KPI / 概览卡 `auto-fit minmax(220px, 1fr)`；工作台 KPI 支持非对称策展排布，手机 `2` 列。
- **管理端页面：** 设置面板组（`.cols-2`）`xl` 起两列；列表 + 新建表单在 `1280px` 起分成主列 + `400px` 侧栏；表单最宽 `max-w-2xl`。
- **手机端：** `<1024px` 侧栏收进抽屉，改为轻盈顶部条 + 底部标签栏。`390px` 宽度下所有核心流程完整可用、无横向溢出；可点区域 `≥44px`（`hit-44`）。

## Elevation & Depth（高定漫反射空气影与双层同心器物层次）

全站以 **漫反射空气影（Ultra-Diffused Ambient Shadows）** 与 **晨光空间光场** 取代传统的生硬灰框与厚重粘土底唇，用极度通透的大半径软阴影与 `4.5%–6.5%` 极细呼吸边建立干净的悬浮纵深。

### Atmospheric Canvas（空间光场与微纸感肌理）
- **顶部双源漫射晨光**：`body` 固定叠加左上长春花靛蓝微光（`radial-gradient(960px circle at 12% -6%, rgb(74 92 240 / 0.065), transparent 65%)`）与右上薄荷微光（`radial-gradient(820px circle at 88% -4%, rgb(52 211 153 / 0.04), transparent 60%)`），`background-attachment: fixed` 避免滚动重绘；暗色 `.dark body` 切换为 `rgb(110 130 255 / 0.08)` 与 `rgb(45 212 191 / 0.035)` 深邃极光。
- **内联微细胶片/画册纸感**：`body::before` 以 `position: fixed; inset: 0; pointer-events: none; z-index: 50; opacity: 0.018`（暗色 `0.024`）铺设纯 data-URI SVG `<feTurbulence>` 纹理，零外网请求、零交互阻塞。

### Shadow & Utility Vocabulary
- **悬浮毛玻璃岛舱**（`@utility studio-island` / `--shadow-island`）：`rounded-[24px] bg-[var(--sidebar)] backdrop-blur-xl shadow-[var(--shadow-island)]`；亮色自带 `inset 0 1px 0 rgb(255 255 255 / 0.9)` 顶缘晨光与大半径柔影，暗色配 `rgb(255 255 255 / 0.08)` 微芒。在 `@media (prefers-reduced-transparency: reduce)` 下回退为 `bg-card` 实底与 `backdrop-filter: none`。
- **Double-Bezel 双层同心器物卡片**（`@utility bezel-shell` + `@utility bezel-core`）：
  - 外层器物托槽 `bezel-shell`：`rounded-[26px] bg-black/[0.024] dark:bg-white/[0.03] p-1.5 ring-1 ring-black/[0.04] dark:ring-white/[0.05] transition-all duration-300`
  - 内层同心主舱 `bezel-core`：`rounded-[20px] bg-card text-card-foreground shadow-[var(--shadow-card)] transition-[box-shadow,transform] duration-300 ease-[var(--ease-fluid)]`（外圆角 `26px` - 内边距 `6px` = 内圆角 `20px`，实现严丝合缝的同心圆角器物感）
- **单层轻盈艺术卡片**（`@utility studio-card`）：`rounded-[22px] bg-card text-card-foreground shadow-[var(--shadow-card)] transition-[box-shadow,transform] duration-300 ease-[var(--ease-fluid)]`，适合次要卡片与管理面板。
- **灵动悬停微浮现**（`@utility studio-float`）：`hover:-translate-y-[2px] hover:shadow-[var(--shadow-card-hover)]`，悬停时泛起柔和的长春花蓝空气光晕（`rgb(74 92 240 / 0.11)` / 暗色 `rgb(139 155 255 / 0.16)`）；`prefers-reduced-motion` 下禁用位移。
- **兼容既有表层类**（`surface` / `clay-card` / `clay-card-hover` / `lift` / `clay-sm` / `clay-pill` / `clay-tile` / `clay-well`）：
  - `surface` 与 `clay-card` 升级为 `rounded-[20px]` + 漫反射 `--shadow-card`（去掉生硬外框与粘腻内阴影）；`clay-card-hover` 与 `lift` 同步接入 `-2px` 微浮现与空气光晕。
  - `clay-pill` 升级为悬浮白瓷滑块（`bg-card shadow-[0_2px_8px_-1px_rgb(20_23_43/0.07),0_0_0_1px_rgb(20_23_43/0.05)]`，暗色 `dark:bg-[#1b213a]`）。
  - `clay-well` 升级为无压迫半透明水彩软槽（`bg-black/[0.035] dark:bg-white/[0.05] shadow-none`）。
- **主按钮键帽**（`--shadow-primary` / `--shadow-primary-press`）：大半径柔光底座（`0 8px 20px -4px rgb(74 92 240 / 0.34)`）配 `1px` 柔白顶光，按下缩至 `0.97` 切入轻量内凹。
- **浮层柔影**（`--shadow-pop`）：下拉菜单、Select、对话框、命令栏、toast、图表 tooltip 使用的高海拔漫反射柔影。

### Named Rules
**The Concentric Craft Rule（同心器物与空气漫射规则）.** 卡片外框禁止生硬实线灰框或重度泥塑阴影；Double-Bezel 必须保持 `外圆角 = 内圆角 + 内边距`（`26px = 20px + 6px`）的精确同心几何，一切光影通过大半径低透明度漫射实现。

**The Floating Glass Discipline（悬浮磨砂节制原则）.** 毛玻璃只用于脱框悬浮岛（`studio-island`）与轻量吸顶/吸底控制条（`form-actions-bar`），禁止在正文卡片或长文阅读容器上滥用模糊层，并始终提供 `prefers-reduced-transparency` 回退。

## Shapes

圆角清晰递增：输入框与 Tabs `8px` → 导航项与类型图标方块 `10px` → `surface` / `clay-card` / `bezel-core` `20px` → 独立艺术卡 `studio-card` `22px` → 悬浮岛 `studio-island` `24px` → Double-Bezel 外壳 `bezel-shell` `26px`；按钮、徽标、头像、进度条、筛选胶囊一律全圆。品牌标 Logo G 采用 `64×64`、`rx="15"` 垂直渐变圆角方印与正负形 `T-Doc` 三列结构，右下嵌薄荷 `#6ee7b7` 脉冲模块。

**The Grows-With-Size Rule（圆角随尺寸增大）.** 容器越大圆角越大，嵌套时严格遵守同心圆角递减规律。

## Components

### Buttons
轻盈克制的胶囊按钮，安静利落，按下有轻快物理键程反馈。
- **Shape:** 全圆胶囊；高 `36px`（sm `32`、xs `28`、lg `40`），600 字重 `14px`。
- **Primary / Destructive:** 分别采用 `--primary-grad`（`#5263f2 → #4556e8`）与 `--destructive-grad`（`#d13826 → #c22c1b`），搭配 `--shadow-primary` / `--shadow-destructive` 空气漫射光影。
- **Hover / Press / Focus:** 主按钮悬停 `brightness(1.03)`；按下 `75ms` 缩到 `0.97`、下沉 `1px` 并切换为 `--shadow-primary-press` / `--shadow-clay-press`，松开 `320ms` 轻弹簧回弹。焦点 `3px` 主色环（80% 不透明）。
- **Outline / Secondary / Ghost:** `outline` 与 `secondary` 接入 `--shadow-clay-sm` / `--shadow-clay-pill`；`ghost` 透明底只在悬停时出水彩浅底。
- **Loading:** 左侧小 spinner、禁用、`aria-busy`。

### Tabs
- **Segmented (`TabsList` / `TabsTrigger`)**：轨道使用无压迫感 `--shadow-clay-well: none` 软槽，`TabsTrigger` 在 `data-[state=active]` 时应用 `--shadow-clay-pill` 悬浮白瓷滑块（暗色为轻盈暗房滑块）。
- **Underline (`PAGE_TABS_LIST` / `PAGE_TABS_TRIGGER`)**：页内一级下划线 Tab 保留 `bg-transparent shadow-none` 与 `border-b-2 border-primary` 简洁结构。

### Chips / Badges
- **Style:** 全圆，12px 600 字重；语义徽标用对应颜色文字 + 水彩浅底，克制数量，避免满屏小药丸堆叠。
- **State:** 「等你投票 / 等你填写」朱砂珊瑚；「你已投 / 你已填」森林翡翠；「已截止 / 第 N 版」冷灰。来源胶囊用 8 大文档小类色的 `-f` 浅底 + `-ink` 字。

### Cards / Containers
- **Double-Bezel 重点器物卡**：外层 `bezel-shell`（`26px`、`p-1.5`）+ 内层 `bezel-core`（`20px`），配合 `studio-float` 悬停微浮现。
- **单层艺术卡**：次要卡片与面板使用 `studio-card`（`22px`）或升级后的 `surface` / `clay-card`（`20px`）。
- **Internal Padding:** shadcn Card `24px`；KPI 卡 `18px`（手机 `14px`）；右栏卡 `16 × 18px`。

### Inputs / Fields
- **Style:** `1px` `input-border` 色描边（亮色 `3.71:1`、暗色 `3.66:1`，WCAG 1.4.11）、`8px` 圆角、高 `36px`；占位符二级墨灰。
- **Focus:** 描边变长春花靛蓝主色 + `3px` 主色焦点环。
- **Error / Disabled:** 朱砂红色描边与浅红环；禁用 50% 透明。

### Navigation
- **悬浮磨砂侧岛:** 桌面侧栏以 `studio-island`（`24px` 圆角 + `rgb(255 255 255 / 0.74)` + `backdrop-blur-xl`）脱框浮于画布左侧；导航项 `10px` 圆角，500 字重，选中项呈轻盈悬浮白瓷滑块或水彩浅底 + `#4a5cf0` 长春花靛蓝文字。项目文档支柱默认展开 8 小类树。
- **手机:** 轻盈顶部条 + 底部标签栏 + 抽屉导航（Radix Dialog：焦点圈定在抽屉内，Esc 关闭后焦点回到「打开导航」）。

### 票卡（Signature Component）
投票 / 表单的选项行：`68px` 高，`40px` 字母方块 + 名称 + 说明。选中时 `2px` 长春花靛蓝描边 + 水彩浅底、字母方块实色；锁定后其余卡变淡。有结果时从左侧按比例涨出填充（`500ms` 到位，新票 `400ms` 过渡），首次拿到结果时整组沿 Y 轴翻面 `500ms`。

## Do's and Don'ts

### Do:
- **Do** 所有颜色、流体缓动与空气漫射阴影从 `theme.css` 的 token 与 `index.css` 的 `@utility` 取用，亮暗两套同时维护；改色后重算对比度（正文与 `--faint` ≥ 4.5:1，控件边界 ≥ 3:1）。
- **Do** 用 `studio-island`、`bezel-shell` + `bezel-core`、`studio-card` 与 `studio-float` 营造通透晨光与器物层次，遵守 `26px = 20px + 6px` 同心圆角关系。
- **Do** 状态色作文字时用 `-ink` 档，保持信息减法与呼吸留白，不堆砌无意义的装饰小药丸。
- **Do** 数字一律 `tabular-nums`。
- **Do** 每个交互微动效都同时处理 `prefers-reduced-motion`（含 `.studio-float:hover` / `.lift:hover` / `.clay-card-hover:hover` 零位移），并保证 `studio-island` 兼容 `prefers-reduced-transparency`。
- **Do** 在 `390px` 宽度下检查无横向溢出。

### Don't:
- **Don't** 做成左墙顶栏紧锁的灰框后台牢笼、厚重泥塑阴影、高对比实心灰线或霓虹发光边框。
- **Don't** 引入外网字体、外网纹理图或花哨大跨度高饱和渐变背景（所有颗粒肌理与光场必须本地纯 CSS / 内联 SVG data-URI 实现）。
- **Don't** 用全大写小标签、「A · B · C」中点拼接、按钮文字后加箭头。
- **Don't** 做鼠标跟随光斑、报告滚动逐块揭示或庆祝彩点。
- **Don't** 在工作区层混放单项目的文档列表、需求列表或 BUG 列表，也不要把需求管理（`/stories`）与 BUG 管理（`/bugs`）合并成同一列表入口。
