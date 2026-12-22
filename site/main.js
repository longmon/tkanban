// 同步在 <head> 执行：先定语言与主题再渲染，彻底避免首屏闪烁
// 严格遵循 CSP：零内联样式赋值，仅通过 class 与 data-* 驱动界面状态
(function () {
  var root = document.documentElement;
  var THEME_KEY = "tk-site-theme";
  var LANG_KEY = "tk-lang";

  var META = {
    zh: {
      title: "Team Kanban：Agent 发布，团队拍板",
      desc: "开源、可自托管。AI Agent 通过 MCP 发布 8 类交互文档并追踪代码联动的需求与 Bug，团队在浏览器查看与拍板，结果长轮询回到 Agent。"
    },
    en: {
      title: "Team Kanban: Agents publish, your team decides",
      desc: "Open source and self-hosted. AI agents publish 8 interactive document types and Git-linked work over MCP; your team decides in the browser and answers flow right back."
    }
  };

  function readStorage(key) {
    try { return localStorage.getItem(key); } catch (e) { return null; }
  }

  function writeStorage(key, val) {
    try { localStorage.setItem(key, val); } catch (e) {}
  }

  function resolveTheme() {
    var saved = readStorage(THEME_KEY);
    if (saved === "light" || saved === "dark") return saved;
    return window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }

  function applyTheme(theme) {
    root.dataset.theme = theme;
    var meta = document.getElementById("theme-color-meta");
    if (meta) meta.setAttribute("content", theme === "dark" ? "#0b0d17" : "#f3f4f9");
  }

  function resolveLang() {
    var saved = readStorage(LANG_KEY);
    if (saved === "zh" || saved === "en") return saved;
    var nav = (navigator.languages && navigator.languages[0]) || navigator.language || "zh";
    return /^zh/i.test(nav) ? "zh" : "en";
  }

  function syncLocalizedAttrs(lang) {
    var isEn = lang === "en";
    document.querySelectorAll("[data-label-zh][data-label-en]").forEach(function (el) {
      el.setAttribute("aria-label", isEn ? el.dataset.labelEn : el.dataset.labelZh);
    });
    document.querySelectorAll("[data-alt-zh][data-alt-en]").forEach(function (el) {
      el.setAttribute("alt", isEn ? el.dataset.altEn : el.dataset.altZh);
    });
  }

  function currentLang() {
    return root.lang === "en" ? "en" : "zh";
  }

  function applyLang(lang) {
    var normalized = lang === "en" ? "en" : "zh";
    root.lang = normalized === "en" ? "en" : "zh-CN";
    var m = META[normalized];
    document.title = m.title;
    var d = document.querySelector('meta[name="description"]');
    if (d) d.setAttribute("content", m.desc);
    syncLocalizedAttrs(normalized);
  }

  applyTheme(resolveTheme());
  applyLang(resolveLang());

  if (window.matchMedia) {
    var darkMq = window.matchMedia("(prefers-color-scheme: dark)");
    var onSchemeChange = function (ev) {
      if (!readStorage(THEME_KEY)) applyTheme(ev.matches ? "dark" : "light");
    };
    if (darkMq.addEventListener) darkMq.addEventListener("change", onSchemeChange);
  }

  document.addEventListener("DOMContentLoaded", function () {
    var prefersReduced = !!(window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches);
    var galleryChangeHooks = [];

    applyTheme(resolveTheme());
    applyLang(currentLang());

    // 主题切换
    var themeBtn = document.getElementById("theme-toggle");
    if (themeBtn) {
      themeBtn.addEventListener("click", function () {
        var next = root.dataset.theme === "dark" ? "light" : "dark";
        applyTheme(next);
        writeStorage(THEME_KEY, next);
      });
    }

    // 语言切换
    var langBtn = document.getElementById("lang-toggle");
    if (langBtn) {
      langBtn.addEventListener("click", function () {
        var next = root.lang === "en" ? "zh" : "en";
        applyLang(next);
        writeStorage(LANG_KEY, next);
        galleryChangeHooks.forEach(function (fn) { fn(); });
      });
    }

    // 移动端导航抽屉
    var mobileBtn = document.getElementById("mobile-nav-toggle");
    var mobileDrawer = document.getElementById("mobile-nav-drawer");
    function setMobileMenu(open) {
      if (!mobileBtn || !mobileDrawer) return;
      mobileBtn.setAttribute("aria-expanded", open ? "true" : "false");
      mobileDrawer.hidden = !open;
    }
    if (mobileBtn && mobileDrawer) {
      mobileBtn.addEventListener("click", function () {
        setMobileMenu(mobileDrawer.hidden);
      });
      mobileDrawer.querySelectorAll("a").forEach(function (a) {
        a.addEventListener("click", function () { setMobileMenu(false); });
      });
      document.addEventListener("click", function (ev) {
        if (!mobileDrawer.hidden && !mobileDrawer.contains(ev.target) && !mobileBtn.contains(ev.target)) {
          setMobileMenu(false);
        }
      });
    }

    // 一键复制命令（无内联样式回退）
    function copyTextWithFeedback(btn, text) {
      var markCopied = function () {
        var zh = btn.querySelector('[lang="zh"]');
        var en = btn.querySelector('[lang="en"]');
        var prevZh = zh ? zh.dataset.orig || zh.textContent : "";
        var prevEn = en ? en.dataset.orig || en.textContent : "";
        if (zh) { zh.dataset.orig = prevZh; zh.textContent = "已复制"; }
        if (en) { en.dataset.orig = prevEn; en.textContent = "Copied"; }
        btn.classList.add("is-copied");
        setTimeout(function () {
          if (zh) zh.textContent = zh.dataset.orig || "复制";
          if (en) en.textContent = en.dataset.orig || "Copy";
          btn.classList.remove("is-copied");
        }, 1600);
      };
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(markCopied, function () {
          fallbackCopy(text, markCopied);
        });
      } else {
        fallbackCopy(text, markCopied);
      }
    }

    document.querySelectorAll(".copy-btn").forEach(function (btn) {
      if (btn.id === "ai-prompt-copy") return;
      btn.addEventListener("click", function () {
        var box = btn.closest(".cmd-box");
        var code = box ? box.querySelector("code") : null;
        if (!code) return;
        copyTextWithFeedback(btn, code.textContent);
      });
    });

    // AI 提示词双 Tab 切换与按当前语言复制（绝不混复制中英文）
    var promptPanels = document.getElementById("prompt-panels");
    var promptTabs = document.querySelectorAll("[data-prompt-tab]");
    var promptCopyBtn = document.getElementById("ai-prompt-copy");
    promptTabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        if (!promptPanels || !tab.dataset.promptTab) return;
        promptPanels.dataset.activePrompt = tab.dataset.promptTab;
        promptTabs.forEach(function (t) {
          var active = t === tab;
          t.classList.toggle("is-active", active);
          t.setAttribute("aria-selected", active ? "true" : "false");
        });
      });
    });
    if (promptCopyBtn && promptPanels) {
      promptCopyBtn.addEventListener("click", function () {
        var activeKey = promptPanels.dataset.activePrompt || "server";
        var activePanel = promptPanels.querySelector('[data-prompt-panel="' + activeKey + '"]');
        if (!activePanel) return;
        var langSel = currentLang() === "en" ? 'pre[lang="en"] code' : 'pre[lang="zh"] code';
        var code = activePanel.querySelector(langSel);
        if (!code) return;
        copyTextWithFeedback(promptCopyBtn, code.textContent);
      });
    }

    function fallbackCopy(text, onDone) {
      var ta = document.createElement("textarea");
      ta.className = "sr";
      ta.value = text;
      document.body.appendChild(ta);
      ta.select();
      try {
        if (document.execCommand("copy")) onDone();
      } catch (e) {}
      document.body.removeChild(ta);
    }

    // Step 1 OS 安装方式切换
    var osPanels = document.getElementById("os-panels");
    var osTabs = document.querySelectorAll("[data-os-tab]");
    osTabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        if (!osPanels || !tab.dataset.osTab) return;
        osPanels.dataset.activeOs = tab.dataset.osTab;
        osTabs.forEach(function (t) {
          var active = t === tab;
          t.classList.toggle("is-active", active);
          t.setAttribute("aria-selected", active ? "true" : "false");
        });
      });
    });

    // Step 3 多客户端 MCP 配置切换
    var clientPanels = document.getElementById("client-panels");
    var clientTabs = document.querySelectorAll("[data-client-tab]");
    clientTabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        if (!clientPanels || !tab.dataset.clientTab) return;
        clientPanels.dataset.activeClient = tab.dataset.clientTab;
        clientTabs.forEach(function (t) {
          var active = t === tab;
          t.classList.toggle("is-active", active);
          t.setAttribute("aria-selected", active ? "true" : "false");
        });
      });
    });

    // ---------- Lightbox 高清灯箱 ----------
    var GALLERY = [
      {
        src: "assets/screenshots/01-documents-hub.webp",
        url: "kanban.acme.dev/acme/nexus/board",
        zh: "项目文档中心 · 8+1 文档树",
        en: "Project Document Hub · 8+1 doc tree"
      },
      {
        src: "assets/screenshots/02-interactive-report.webp",
        url: "kanban.acme.dev/acme/nexus/report-q4",
        zh: "OpenUI 交互式报告",
        en: "OpenUI interactive reports"
      },
      {
        src: "assets/screenshots/03-architecture-diagram.webp",
        url: "kanban.acme.dev/acme/nexus/arch-settle",
        zh: "系统架构图与 Mermaid 拓扑",
        en: "Architecture diagrams & Mermaid"
      },
      {
        src: "assets/screenshots/04-vote-results.webp",
        url: "kanban.acme.dev/acme/nexus/mq-poll/results",
        zh: "投票收集与实时结果明细",
        en: "Live vote tallies & CSV export"
      },
      {
        src: "assets/screenshots/05-task-tree.webp",
        url: "kanban.acme.dev/acme/nexus/nats-migration",
        zh: "层级任务树与评审验收",
        en: "Nested task trees & reviews"
      },
      {
        src: "assets/screenshots/06-stories.webp",
        url: "kanban.acme.dev/acme/nexus/stories",
        zh: "需求管理（独立业务入口）",
        en: "Stories (dedicated track)"
      },
      {
        src: "assets/screenshots/07-bugs.webp",
        url: "kanban.acme.dev/acme/nexus/bugs",
        zh: "BUG / 反馈（独立业务入口）",
        en: "Bugs & feedback (dedicated track)"
      },
      {
        src: "assets/screenshots/08-knowledge-base.webp",
        url: "kanban.acme.dev/acme/nexus/kb",
        zh: "AI 提炼知识库",
        en: "Fact-distilled AI Knowledge Base"
      },
      {
        src: "assets/screenshots/09-stats.webp",
        url: "kanban.acme.dev/acme/nexus/stats",
        zh: "数据统计",
        en: "Analytics dashboard"
      },
      {
        src: "assets/screenshots/10-dark-mode.webp",
        url: "kanban.acme.dev/acme/nexus/report-q4",
        zh: "深邃暗房暗色模式",
        en: "Obsidian dark mode"
      }
    ];

    var lightbox = document.getElementById("lightbox");
    var lbBackdrop = document.getElementById("lightbox-backdrop");
    var lbImg = document.getElementById("lightbox-img");
    var lbTitle = document.getElementById("lightbox-title");
    var lbUrl = document.getElementById("lightbox-url");
    var lbCounter = document.getElementById("lightbox-counter");
    var lbPrev = document.getElementById("lightbox-prev");
    var lbNext = document.getElementById("lightbox-next");
    var lbClose = document.getElementById("lightbox-close");
    var lbIndex = 0;
    var lbOpener = null;

    function renderLightbox(idx) {
      var safeIdx = ((idx % GALLERY.length) + GALLERY.length) % GALLERY.length;
      lbIndex = safeIdx;
      var item = GALLERY[safeIdx];
      var isEn = currentLang() === "en";
      if (lbImg) {
        lbImg.src = item.src;
        lbImg.alt = isEn ? item.en : item.zh;
      }
      if (lbTitle) lbTitle.textContent = isEn ? item.en : item.zh;
      if (lbUrl) lbUrl.textContent = item.url;
      if (lbCounter) lbCounter.textContent = (safeIdx + 1) + " / " + GALLERY.length;
    }

    function openLightbox(idx, opener) {
      if (!lightbox) return;
      lbOpener = opener || document.activeElement;
      renderLightbox(idx);
      lightbox.hidden = false;
      document.body.classList.add("is-locked");
      if (lbClose) lbClose.focus();
    }

    function closeLightbox() {
      if (!lightbox || lightbox.hidden) return;
      lightbox.hidden = true;
      document.body.classList.remove("is-locked");
      if (lbOpener && lbOpener.focus) lbOpener.focus();
      lbOpener = null;
    }

    if (lbBackdrop) lbBackdrop.addEventListener("click", closeLightbox);
    if (lbClose) lbClose.addEventListener("click", closeLightbox);
    if (lbPrev) lbPrev.addEventListener("click", function () { renderLightbox(lbIndex - 1); });
    if (lbNext) lbNext.addEventListener("click", function () { renderLightbox(lbIndex + 1); });

    document.addEventListener("keydown", function (ev) {
      if (ev.key === "Escape") {
        if (lightbox && !lightbox.hidden) {
          closeLightbox();
          return;
        }
        if (mobileDrawer && !mobileDrawer.hidden) {
          setMobileMenu(false);
          if (mobileBtn) mobileBtn.focus();
        }
      } else if (lightbox && !lightbox.hidden) {
        if (ev.key === "ArrowLeft") renderLightbox(lbIndex - 1);
        if (ev.key === "ArrowRight") renderLightbox(lbIndex + 1);
      }
    });

    galleryChangeHooks.push(function () {
      if (lightbox && !lightbox.hidden) renderLightbox(lbIndex);
    });

    // Hero 真机截图点击放大
    var heroTrigger = document.getElementById("hero-frame-trigger");
    if (heroTrigger) {
      heroTrigger.addEventListener("click", function () {
        var idx = root.dataset.theme === "dark" ? 9 : 1;
        openLightbox(idx, heroTrigger);
      });
    }

    // Section 3 需求与 BUG 缩略图放大
    document.querySelectorAll("[data-lightbox-src]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var src = btn.dataset.lightboxSrc;
        var found = GALLERY.findIndex(function (g) { return g.src === src; });
        openLightbox(found >= 0 ? found : 0, btn);
      });
    });

    // ---------- Section 2: 主从焦点真机画廊 ----------
    var galleryTabs = Array.prototype.slice.call(document.querySelectorAll("[data-gallery-idx]"));
    var showcaseImg = document.getElementById("showcase-img");
    var showcaseUrl = document.getElementById("showcase-url");
    var galleryCaption = document.getElementById("gallery-caption");
    var showcaseSub = document.getElementById("showcase-theme-sub");
    var subShotBtns = document.querySelectorAll("[data-sub-shot]");
    var showcaseImgBtn = document.getElementById("showcase-img-btn");
    var showcaseZoomBtn = document.getElementById("showcase-zoom-btn");
    var activeGalleryIdx = 0;
    var activeSubShot = "stats";

    function currentGalleryItem() {
      if (activeGalleryIdx === 8 && activeSubShot === "dark") return GALLERY[9];
      return GALLERY[activeGalleryIdx];
    }

    function currentGalleryLightboxIdx() {
      return activeGalleryIdx === 8 && activeSubShot === "dark" ? 9 : activeGalleryIdx;
    }

    function renderGallery() {
      var item = currentGalleryItem();
      var isEn = currentLang() === "en";
      if (showcaseImg) {
        showcaseImg.src = item.src;
        showcaseImg.alt = isEn ? item.en : item.zh;
      }
      if (showcaseUrl) showcaseUrl.textContent = item.url;
      if (galleryCaption) galleryCaption.dataset.activeMeta = String(activeGalleryIdx);
      if (showcaseSub) showcaseSub.hidden = activeGalleryIdx !== 8;
      galleryTabs.forEach(function (t, i) {
        var active = i === activeGalleryIdx;
        t.classList.toggle("is-active", active);
        t.setAttribute("aria-selected", active ? "true" : "false");
      });
      subShotBtns.forEach(function (b) {
        b.classList.toggle("is-active", b.dataset.subShot === activeSubShot);
      });
    }

    galleryChangeHooks.push(renderGallery);

    galleryTabs.forEach(function (tab, i) {
      tab.addEventListener("click", function () {
        activeGalleryIdx = i;
        renderGallery();
      });
      tab.addEventListener("mouseenter", function () {
        var preload = new Image();
        preload.src = GALLERY[i].src;
      });
      tab.addEventListener("keydown", function (ev) {
        var next = -1;
        if (ev.key === "ArrowDown" || ev.key === "ArrowRight") next = (i + 1) % galleryTabs.length;
        if (ev.key === "ArrowUp" || ev.key === "ArrowLeft") next = (i - 1 + galleryTabs.length) % galleryTabs.length;
        if (next >= 0) {
          ev.preventDefault();
          activeGalleryIdx = next;
          renderGallery();
          galleryTabs[next].focus();
        }
      });
    });

    subShotBtns.forEach(function (btn) {
      btn.addEventListener("click", function () {
        activeSubShot = btn.dataset.subShot === "dark" ? "dark" : "stats";
        renderGallery();
      });
    });

    if (showcaseImgBtn) {
      showcaseImgBtn.addEventListener("click", function () {
        openLightbox(currentGalleryLightboxIdx(), showcaseImgBtn);
      });
    }
    if (showcaseZoomBtn) {
      showcaseZoomBtn.addEventListener("click", function () {
        openLightbox(currentGalleryLightboxIdx(), showcaseZoomBtn);
      });
    }

    renderGallery();

    // ---------- Section 1: MCP 客户端剧场（3 场景全动态步进 + 全景动画切换） ----------
    var mcpSection = document.getElementById("mcp-demo");
    var modeTabs = document.querySelectorAll("[data-mcp-mode-tab]");
    var theater = document.getElementById("theater");
    if (!mcpSection || !theater) return;

    var sceneTabs = theater.querySelectorAll("[data-scene-tab]");
    var playBtn = document.getElementById("theater-play-btn");
    var replayBtn = document.getElementById("theater-replay-btn");
    var progressFill = document.getElementById("theater-progress-fill");
    var voteButtons = theater.querySelectorAll("[data-vote-opt]");
    var taskApproveBtn = document.getElementById("task-approve-btn");
    var taskCompleteBtn = document.getElementById("task-complete-btn");
    var taskReopenBtn = document.getElementById("task-reopen-btn");
    var taskNode = document.getElementById("interactive-task-node");

    var VOTE_NAMES = {
      a: "Apache Kafka",
      b: "NATS JetStream",
      c: "PostgreSQL LISTEN/NOTIFY"
    };

    var STEP_COUNT = 6;
    var STEP_DURATION = 1150;
    var activeScene = "vote";
    var activeStep = 0;
    var isPlaying = !prefersReduced;
    var timerId = null;

    var votes = { a: 1, b: 2, c: 0 };
    var taskState = "in_review"; // pending | in_review | done
    var taskActionKind = "review"; // review | direct

    function stopTimer() {
      if (timerId !== null) {
        clearTimeout(timerId);
        timerId = null;
      }
    }

    function updatePlayAttr() {
      theater.dataset.playing = isPlaying ? "true" : "false";
    }

    function renderVotes() {
      var total = votes.a + votes.b + votes.c;
      var maxVotes = Math.max(votes.a, votes.b, votes.c);
      var leaders = [];

      ["a", "b", "c"].forEach(function (k) {
        var count = votes[k];
        var pct = total > 0 ? Math.round((count / total) * 100) : 0;
        var bar = theater.querySelector('[data-bar="' + k + '"]');
        var num = theater.querySelector('[data-n="' + k + '"]');
        var row = theater.querySelector('[data-vote-opt="' + k + '"]');
        if (bar) bar.dataset.pct = String(pct);
        if (num) num.textContent = String(count);
        if (row) row.classList.toggle("is-lead", count > 0 && count === maxVotes);
        if (count > 0 && count === maxVotes) leaders.push(VOTE_NAMES[k]);
      });

      var tallyZh = document.getElementById("vote-tally-zh");
      var tallyEn = document.getElementById("vote-tally-en");
      var summaryZh = document.getElementById("vote-summary-zh");
      var summaryEn = document.getElementById("vote-summary-en");

      if (tallyZh) {
        tallyZh.textContent = "收到 " + total + " 票：NATS JetStream " + votes.b + " 票，Kafka " + votes.a + " 票，PG " + votes.c + " 票";
      }
      if (tallyEn) {
        tallyEn.textContent = total + " votes: NATS JetStream (" + votes.b + "), Kafka (" + votes.a + "), PG (" + votes.c + ")";
      }
      if (summaryZh && summaryEn) {
        if (leaders.length === 1) {
          summaryZh.textContent = leaders[0] + " 领先（" + maxVotes + "/" + total + "）。已继续调用 publish_page 创建迁移任务树。";
          summaryEn.textContent = leaders[0] + " leads (" + maxVotes + " of " + total + "). Generating the migration task tree next.";
        } else if (leaders.length > 1) {
          var joined = leaders.join(" / ");
          summaryZh.textContent = joined + " 目前平票（各 " + maxVotes + "/" + total + "）。继续点选投票即可打破平局。";
          summaryEn.textContent = joined + " are tied (" + maxVotes + " of " + total + " each). Click an option to break the tie.";
        }
      }
    }

    function applyVoteForStep(step) {
      if (step < 3) {
        ["a", "b", "c"].forEach(function (k) {
          var bar = theater.querySelector('[data-bar="' + k + '"]');
          var num = theater.querySelector('[data-n="' + k + '"]');
          var row = theater.querySelector('[data-vote-opt="' + k + '"]');
          if (bar) bar.dataset.pct = "0";
          if (num) num.textContent = "0";
          if (row) row.classList.remove("is-lead");
        });
      } else if (step === 3) {
        var bBar = theater.querySelector('[data-bar="b"]');
        var aBar = theater.querySelector('[data-bar="a"]');
        var cBar = theater.querySelector('[data-bar="c"]');
        if (bBar) bBar.dataset.pct = "50";
        if (aBar) aBar.dataset.pct = "50";
        if (cBar) cBar.dataset.pct = "0";
        var nA = theater.querySelector('[data-n="a"]');
        var nB = theater.querySelector('[data-n="b"]');
        var nC = theater.querySelector('[data-n="c"]');
        if (nA) nA.textContent = "1";
        if (nB) nB.textContent = "1";
        if (nC) nC.textContent = "0";
      } else {
        renderVotes();
      }
      theater.querySelectorAll("[data-who]").forEach(function (chip) {
        var idx = Number(chip.dataset.who);
        chip.classList.toggle("is-visible", step >= 3 && idx <= (step === 3 ? 2 : 3));
      });
    }

    function renderTaskNode() {
      if (!taskNode) return;
      taskNode.dataset.taskState = taskState;
      var ratioVal = document.getElementById("task-ratio-val");
      var taskBar = document.getElementById("task-progress-fill");
      var badgeZh = document.getElementById("task-badge-zh");
      var badgeEn = document.getElementById("task-badge-en");
      var stateZh = document.getElementById("task-term-state-zh");
      var stateEn = document.getElementById("task-term-state-en");
      var noteZh = document.getElementById("task-term-note-zh");
      var noteEn = document.getElementById("task-term-note-en");

      var isDone = taskState === "done";
      var pct = isDone ? 100 : (activeStep === 0 ? 0 : 67);
      var ratio = isDone ? "3 / 3" : (activeStep === 0 ? "0 / 3" : "2 / 3");
      if (ratioVal) ratioVal.textContent = ratio;
      if (taskBar) taskBar.dataset.pct = String(pct);

      if (badgeZh && badgeEn) {
        if (taskState === "pending") {
          badgeZh.textContent = "待处理";
          badgeEn.textContent = "Pending";
        } else if (taskState === "in_review") {
          badgeZh.textContent = "待评审";
          badgeEn.textContent = "In Review";
        } else {
          badgeZh.textContent = "已完成";
          badgeEn.textContent = "Done";
        }
      }

      if (stateZh && stateEn && noteZh && noteEn) {
        if (isDone) {
          var verb = taskActionKind === "review" ? "review_task(approved)" : "update_task(status=done)";
          stateZh.textContent = verb + " 已回传：hmac-check 状态已变更为 done (3/3)";
          stateEn.textContent = verb + " synced: hmac-check is now done (3/3)";
          noteZh.textContent = "整棵任务树全部通过，Agent 可继续执行后续发布步骤。";
          noteEn.textContent = "All subtasks complete. The agent can proceed to release.";
        } else {
          stateZh.textContent = "review_task / update_task 已回传：hmac-check 状态待评审 (2/3)";
          stateEn.textContent = "Synced back: hmac-check is awaiting review (2/3)";
          noteZh.textContent = "点击右侧「通过」或「直接设为完成」即可体验实时回传。";
          noteEn.textContent = "Click Approve or Mark Done on the right to see the terminal sync live.";
        }
      }
    }

    function applyStepState(step) {
      activeStep = Math.max(0, Math.min(STEP_COUNT - 1, step));
      var pct = Math.round(((activeStep + 1) / STEP_COUNT) * 100);
      if (progressFill) progressFill.dataset.pct = String(pct);

      // 更新步骤指示胶囊
      var activeStepBar = theater.querySelector('.step-pills[data-steps-scene="' + activeScene + '"]');
      if (activeStepBar) {
        activeStepBar.querySelectorAll("[data-step-btn]").forEach(function (pill) {
          var s = Number(pill.dataset.stepBtn);
          pill.classList.toggle("is-current", s === activeStep);
          pill.classList.toggle("is-done", s < activeStep);
        });
      }

      // 更新终端逐行显现
      theater.querySelectorAll('.term-log[data-term-scene="' + activeScene + '"] li').forEach(function (li) {
        var req = Number(li.dataset.step || 0);
        li.classList.toggle("is-visible", req <= activeStep);
        if (li.classList.contains("t-wait")) {
          li.classList.toggle("is-wait-done", activeStep >= req + 1);
        }
      });

      // 场景专属联动
      if (activeScene === "vote") {
        applyVoteForStep(activeStep);
      } else if (activeScene === "tasks") {
        var n1 = theater.querySelector('.task-node[data-node-id="1"]');
        var n2 = theater.querySelector('.task-node[data-node-id="2"]');
        var evChip = document.getElementById("task-evidence-chip");
        if (n1) n1.dataset.done = activeStep >= 1 ? "true" : "false";
        if (n2) n2.dataset.done = activeStep >= 1 ? "true" : "false";
        if (evChip) evChip.classList.toggle("is-visible", activeStep >= 3);
        if (activeStep < 2) {
          taskState = "pending";
        } else if (activeStep < 5 && taskState === "pending") {
          taskState = "in_review";
        } else if (activeStep === 5 && taskState === "pending") {
          taskState = "in_review";
        }
        renderTaskNode();
      } else if (activeScene === "context") {
        theater.querySelectorAll("[data-ctx-reveal]").forEach(function (el) {
          var req = Number(el.dataset.ctxReveal || 0);
          el.classList.toggle("is-visible", activeStep >= req);
        });
      }
    }

    function scheduleNext() {
      stopTimer();
      if (!isPlaying || mcpSection.dataset.mcpMode !== "theater") return;
      timerId = setTimeout(function () {
        if (activeStep < STEP_COUNT - 1) {
          applyStepState(activeStep + 1);
          scheduleNext();
        } else {
          // 停留在完整结果帧，点击重放或切换场景可再播
          isPlaying = false;
          updatePlayAttr();
        }
      }, STEP_DURATION);
    }

    function switchScene(scene, startFromZero) {
      activeScene = scene;
      theater.dataset.scene = scene;
      sceneTabs.forEach(function (t) {
        var active = t.dataset.sceneTab === scene;
        t.classList.toggle("is-active", active);
        t.setAttribute("aria-selected", active ? "true" : "false");
      });
      if (scene === "vote" && startFromZero) {
        votes = { a: 1, b: 2, c: 0 };
      }
      if (scene === "tasks" && startFromZero) {
        taskState = "pending";
      }
      var initialStep = prefersReduced ? STEP_COUNT - 1 : 0;
      applyStepState(startFromZero ? initialStep : activeStep);
      isPlaying = !prefersReduced;
      updatePlayAttr();
      scheduleNext();
    }

    // 切换模式 A（剧场） / 模式 B（全景录制动画）
    modeTabs.forEach(function (btn) {
      btn.addEventListener("click", function () {
        var mode = btn.dataset.mcpModeTab === "replay" ? "replay" : "theater";
        mcpSection.dataset.mcpMode = mode;
        modeTabs.forEach(function (t) {
          var active = t === btn;
          t.classList.toggle("is-active", active);
          t.setAttribute("aria-selected", active ? "true" : "false");
        });
        if (mode === "replay") {
          stopTimer();
        } else if (isPlaying) {
          scheduleNext();
        }
      });
    });

    sceneTabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        if (tab.dataset.sceneTab) switchScene(tab.dataset.sceneTab, true);
      });
    });

    theater.querySelectorAll("[data-step-btn]").forEach(function (pill) {
      pill.addEventListener("click", function () {
        stopTimer();
        isPlaying = false;
        updatePlayAttr();
        var s = Number(pill.dataset.stepBtn);
        if (activeScene === "tasks" && s >= 2 && taskState === "pending") taskState = "in_review";
        applyStepState(s);
      });
    });

    if (playBtn) {
      playBtn.addEventListener("click", function () {
        if (isPlaying) {
          isPlaying = false;
          stopTimer();
        } else {
          if (activeStep >= STEP_COUNT - 1) {
            if (activeScene === "vote") votes = { a: 1, b: 2, c: 0 };
            if (activeScene === "tasks") taskState = "pending";
            applyStepState(0);
          }
          isPlaying = true;
          scheduleNext();
        }
        updatePlayAttr();
      });
    }

    if (replayBtn) {
      replayBtn.addEventListener("click", function () {
        switchScene(activeScene, true);
      });
    }

    // 交互投票
    voteButtons.forEach(function (btn) {
      btn.addEventListener("click", function () {
        var opt = btn.dataset.voteOpt;
        if (!opt) return;
        stopTimer();
        isPlaying = false;
        updatePlayAttr();
        votes[opt] += 1;
        applyStepState(STEP_COUNT - 1);
        renderVotes();
      });
    });

    // 交互任务评审
    if (taskApproveBtn) {
      taskApproveBtn.addEventListener("click", function () {
        stopTimer();
        isPlaying = false;
        updatePlayAttr();
        taskActionKind = "review";
        taskState = "done";
        applyStepState(STEP_COUNT - 1);
      });
    }
    if (taskCompleteBtn) {
      taskCompleteBtn.addEventListener("click", function () {
        stopTimer();
        isPlaying = false;
        updatePlayAttr();
        taskActionKind = "direct";
        taskState = "done";
        applyStepState(STEP_COUNT - 1);
      });
    }
    if (taskReopenBtn) {
      taskReopenBtn.addEventListener("click", function () {
        stopTimer();
        isPlaying = false;
        updatePlayAttr();
        taskState = "in_review";
        applyStepState(4);
      });
    }

    // 初始化默认场景
    updatePlayAttr();
    applyStepState(prefersReduced ? STEP_COUNT - 1 : 0);
    if (!prefersReduced) scheduleNext();
  });
})();
