// 同步在 <head> 执行：先定语言与主题再渲染，彻底避免首屏闪烁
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
      title: "Team Kanban: Your agent publishes, your team decides",
      desc: "Open source and self-hosted. AI agents publish 8 interactive document types and Git-linked stories or bugs over MCP; your team decides in the browser and answers flow right back."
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

  function syncLabels(lang) {
    document.querySelectorAll("[data-label-zh][data-label-en]").forEach(function (el) {
      el.setAttribute("aria-label", lang === "en" ? el.dataset.labelEn : el.dataset.labelZh);
    });
  }

  function applyLang(lang) {
    root.lang = lang === "en" ? "en" : "zh-CN";
    var m = META[lang === "en" ? "en" : "zh"];
    document.title = m.title;
    var d = document.querySelector('meta[name="description"]');
    if (d) d.setAttribute("content", m.desc);
    syncLabels(lang);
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
    applyTheme(resolveTheme());
    applyLang(root.lang === "en" ? "en" : "zh");

    var themeBtn = document.getElementById("theme-toggle");
    if (themeBtn) {
      themeBtn.addEventListener("click", function () {
        var next = root.dataset.theme === "dark" ? "light" : "dark";
        applyTheme(next);
        writeStorage(THEME_KEY, next);
      });
    }

    var langBtn = document.getElementById("lang-toggle");
    if (langBtn) {
      langBtn.addEventListener("click", function () {
        var next = root.lang === "en" ? "zh" : "en";
        applyLang(next);
        writeStorage(LANG_KEY, next);
      });
    }

    // 复制命令行（使用无内联样式的隐藏文本域回退）
    document.querySelectorAll(".copy-btn").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var code = btn.parentNode.querySelector("code");
        if (!code) return;
        var text = code.textContent;
        var markCopied = function () {
          var zh = btn.querySelector('[lang="zh"]');
          var en = btn.querySelector('[lang="en"]');
          if (zh) zh.textContent = "已复制";
          if (en) en.textContent = "Copied";
          btn.classList.add("is-copied");
          setTimeout(function () {
            if (zh) zh.textContent = "复制";
            if (en) en.textContent = "Copy";
            btn.classList.remove("is-copied");
          }, 1600);
        };
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(text).then(markCopied, function () {});
        } else {
          var ta = document.createElement("textarea");
          ta.className = "sr";
          ta.value = text;
          document.body.appendChild(ta);
          ta.select();
          try {
            if (document.execCommand("copy")) markCopied();
          } catch (e) {}
          document.body.removeChild(ta);
        }
      });
    });

    // 8+1 文档类型预览切换
    var docStage = document.getElementById("doc-stage");
    var docTabs = document.querySelectorAll("[data-doc-tab]");
    docTabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        var kind = tab.dataset.docTab;
        if (!docStage || !kind) return;
        docStage.dataset.activeDoc = kind;
        docTabs.forEach(function (t) {
          var active = t === tab;
          t.classList.toggle("is-active", active);
          t.setAttribute("aria-selected", active ? "true" : "false");
        });
      });
    });

    // Step 1 OS 安装命令切换
    var osPanels = document.getElementById("os-panels");
    var osTabs = document.querySelectorAll("[data-os-tab]");
    osTabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        var os = tab.dataset.osTab;
        if (!osPanels || !os) return;
        osPanels.dataset.activeOs = os;
        osTabs.forEach(function (t) {
          var active = t === tab;
          t.classList.toggle("is-active", active);
          t.setAttribute("aria-selected", active ? "true" : "false");
        });
      });
    });

    // 首屏多场景双舞台演示
    var demo = document.getElementById("demo");
    if (!demo) return;

    var sceneTabs = demo.querySelectorAll("[data-scene-tab]");
    var replayBtn = document.getElementById("demo-replay");
    var voteButtons = demo.querySelectorAll("[data-vote-opt]");
    var voteAtEls = demo.querySelectorAll("[data-at]");
    var waitLine = demo.querySelector(".t-wait");

    var VOTE_NAMES = {
      a: "Kafka",
      b: "NATS JetStream",
      c: "PostgreSQL LISTEN/NOTIFY"
    };

    var votes = { a: 1, b: 2, c: 0 };
    var timers = [];

    function clearTimers() {
      timers.forEach(clearTimeout);
      timers = [];
    }

    function finishVoteIntro() {
      clearTimers();
      demo.classList.remove("is-playing");
      voteAtEls.forEach(function (el) { el.classList.add("on"); });
      if (waitLine) waitLine.classList.add("done");
      renderVotes();
    }

    function renderVotes() {
      var total = votes.a + votes.b + votes.c;
      var maxVotes = Math.max(votes.a, votes.b, votes.c);
      var leaders = [];

      ["a", "b", "c"].forEach(function (k) {
        var count = votes[k];
        var pct = total > 0 ? Math.round((count / total) * 100) : 0;
        var bar = demo.querySelector('[data-bar="' + k + '"]');
        var num = demo.querySelector('[data-n="' + k + '"]');
        var row = demo.querySelector('[data-vote-opt="' + k + '"]');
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
        tallyZh.textContent = "收到 " + total + " 票：Kafka " + votes.a + " 票，NATS JetStream " + votes.b + " 票，PG " + votes.c + " 票";
      }
      if (tallyEn) {
        tallyEn.textContent = total + " replies: Kafka (" + votes.a + "), NATS JetStream (" + votes.b + "), PG (" + votes.c + ")";
      }

      if (summaryZh && summaryEn) {
        if (leaders.length === 1) {
          summaryZh.textContent = leaders[0] + " 领先（" + maxVotes + "/" + total + "）。已按该结果起草接入配置。";
          summaryEn.textContent = leaders[0] + " leads (" + maxVotes + " of " + total + "). Drafting the integration plan now.";
        } else if (leaders.length > 1) {
          var joined = leaders.join(" / ");
          summaryZh.textContent = joined + " 目前平票（各 " + maxVotes + "/" + total + "）。可继续点选表决。";
          summaryEn.textContent = joined + " are tied (" + maxVotes + " of " + total + " each). Click another option to break the tie.";
        }
      }
    }

    function playVoteIntro() {
      if (window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
        finishVoteIntro();
        renderVotes();
        return;
      }

      clearTimers();
      votes = { a: 1, b: 2, c: 0 };
      voteAtEls.forEach(function (el) { el.classList.remove("on"); });
      if (waitLine) waitLine.classList.remove("done");

      ["a", "b", "c"].forEach(function (k) {
        var bar = demo.querySelector('[data-bar="' + k + '"]');
        var num = demo.querySelector('[data-n="' + k + '"]');
        var row = demo.querySelector('[data-vote-opt="' + k + '"]');
        if (bar) bar.dataset.pct = "0";
        if (num) num.textContent = "0";
        if (row) row.classList.remove("is-lead");
      });

      demo.classList.add("is-playing");

      var plan = [
        [220, 0],
        [520, 1],
        [520, 2],
        [480, 3],
        [680, 4, function () {
          var barB = demo.querySelector('[data-bar="b"]');
          var numB = demo.querySelector('[data-n="b"]');
          if (barB) barB.dataset.pct = "100";
          if (numB) numB.textContent = "1";
        }],
        [560, 5, function () {
          var barA = demo.querySelector('[data-bar="a"]');
          var barB = demo.querySelector('[data-bar="b"]');
          var numA = demo.querySelector('[data-n="a"]');
          if (barA) barA.dataset.pct = "50";
          if (barB) barB.dataset.pct = "50";
          if (numA) numA.textContent = "1";
        }],
        [560, 6, function () {
          var barA = demo.querySelector('[data-bar="a"]');
          var barB = demo.querySelector('[data-bar="b"]');
          var numB = demo.querySelector('[data-n="b"]');
          if (barA) barA.dataset.pct = "33";
          if (barB) barB.dataset.pct = "67";
          if (numB) numB.textContent = "2";
          renderVotes();
        }],
        [460, 7, function () {
          if (waitLine) waitLine.classList.add("done");
        }],
        [520, 8, function () {
          demo.classList.remove("is-playing");
        }]
      ];

      var t = 0;
      plan.forEach(function (step) {
        t += step[0];
        timers.push(setTimeout(function () {
          demo.querySelectorAll('[data-at="' + step[1] + '"]').forEach(function (el) {
            el.classList.add("on");
          });
          if (step[2]) step[2]();
        }, t));
      });
    }

    // 交互式任务树状态
    var taskNode = document.getElementById("interactive-task-node");
    var taskBtn = document.getElementById("task-complete-btn");

    function setTaskDone(done) {
      if (!taskNode) return;
      taskNode.dataset.taskDone = done ? "true" : "false";
      var ratioVal = document.getElementById("task-ratio-val");
      var progressFill = document.getElementById("task-progress-fill");
      var badgeZh = document.getElementById("task-badge-zh");
      var badgeEn = document.getElementById("task-badge-en");
      var btnZh = document.getElementById("task-btn-zh");
      var btnEn = document.getElementById("task-btn-en");
      var stateZh = document.getElementById("task-state-zh");
      var stateEn = document.getElementById("task-state-en");
      var noteZh = document.getElementById("task-note-zh");
      var noteEn = document.getElementById("task-note-en");

      if (ratioVal) ratioVal.textContent = done ? "3 / 3" : "2 / 3";
      if (progressFill) progressFill.dataset.pct = done ? "100" : "67";
      if (badgeZh) badgeZh.textContent = done ? "已完成" : "待评审";
      if (badgeEn) badgeEn.textContent = done ? "Done" : "In Review";
      if (btnZh) btnZh.textContent = done ? "恢复待评审" : "直接设为完成";
      if (btnEn) btnEn.textContent = done ? "Reopen Review" : "Mark Done";
      if (stateZh) {
        stateZh.textContent = done
          ? "进度 3/3：webhook-hmac 已变更为 done"
          : "进度 2/3：webhook-hmac 已提交待评审";
      }
      if (stateEn) {
        stateEn.textContent = done
          ? "Progress 3/3: webhook-hmac transitioned to done"
          : "Progress 2/3: webhook-hmac submitted for review";
      }
      if (noteZh) {
        noteZh.textContent = done
          ? "整棵任务树全部完成，Agent 可继续后续发布或合并。"
          : "右侧可直接点击「直接设为完成」模拟评审通过或发布者确认。";
      }
      if (noteEn) {
        noteEn.textContent = done
          ? "All tasks in the tree are complete. Agent can proceed to release."
          : "Click Mark Done on the right to transition the task to Done.";
      }
    }

    if (taskBtn) {
      taskBtn.addEventListener("click", function () {
        var currentlyDone = taskNode && taskNode.dataset.taskDone === "true";
        setTaskDone(!currentlyDone);
      });
    }

    // 切换 3 个场景
    function switchScene(scene) {
      demo.dataset.scene = scene;
      sceneTabs.forEach(function (t) {
        var active = t.dataset.sceneTab === scene;
        t.classList.toggle("is-active", active);
        t.setAttribute("aria-selected", active ? "true" : "false");
      });
      if (scene !== "vote") {
        finishVoteIntro();
      }
    }

    sceneTabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        var scene = tab.dataset.sceneTab;
        if (scene) switchScene(scene);
      });
    });

    voteButtons.forEach(function (btn) {
      btn.addEventListener("click", function () {
        var opt = btn.dataset.voteOpt;
        if (!opt) return;
        finishVoteIntro();
        votes[opt] += 1;
        renderVotes();
      });
    });

    if (replayBtn) {
      replayBtn.addEventListener("click", function () {
        var current = demo.dataset.scene || "vote";
        if (current === "tasks") {
          setTaskDone(false);
          return;
        }
        switchScene("vote");
        playVoteIntro();
      });
    }

    // 启动首屏默认投票演示
    renderVotes();
    playVoteIntro();
  });
})();
