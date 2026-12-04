/*
 * Dev preview only — not part of the package.
 *
 * Stands in for the IDE's frame bridge so either page can be rendered in a
 * browser: the board (`?page=board`, the tool-window web view) or the detail
 * form (`?page=detail`, the dialog's page). `?id=1` opens a task in the dialog,
 * `?new=1` its empty form. The JSON it exchanges is the plugin's own.
 *
 * `scripts/preview.ps1` copies this next to `web/` and drives the captures.
 */
(function () {
  "use strict";

  const params = new URLSearchParams(location.search);
  const page = location.pathname.indexOf("detail.html") >= 0 ? "detail" : "board";
  const theme = params.get("theme") === "light" ? "light" : "dark";
  const locale = params.get("locale") === "en" ? "en" : "zh-CN";
  const startId = params.get("id") || (params.get("new") === "1" ? "" : "1");
  /* The detail page's intent: `view` renders the details it carries, `edit`
   * (what a card menu opens) starts with the fields. */
  const intent = params.get("intent") === "edit" ? "edit" : "view";

  const DARK = {
    "--openidea-bg": "#1e1f22",
    "--openidea-bg-elevated": "#2b2d30",
    "--openidea-bg-hover": "#35373b",
    "--openidea-bg-selected": "#2e436e",
    "--openidea-bg-input": "#191a1c",
    "--openidea-fg": "#bcbec4",
    "--openidea-fg-strong": "#dfe1e5",
    "--openidea-fg-muted": "#7a7e85",
    "--openidea-border": "#393b40",
    "--openidea-focus-ring": "#3574f0",
    "--openidea-accent": "#3574f0",
    "--openidea-fg-on-accent": "#ffffff",
    "--openidea-link": "#589df6",
    "--openidea-danger": "#db5c5c",
    "--openidea-warning": "#d8a33c",
    "--openidea-success": "#62b543",
    "--openidea-info": "#6ba6ff",
    "--openidea-font-ui": 'system-ui, "Segoe UI", sans-serif',
    "--openidea-font-mono": '"Cascadia Mono", Consolas, ui-monospace, monospace',
    "--openidea-font-size": "13px"
  };

  const LIGHT = {
    "--openidea-bg": "#f7f8fa",
    "--openidea-bg-elevated": "#ffffff",
    "--openidea-bg-hover": "#eceef1",
    "--openidea-bg-selected": "#d4e2fb",
    "--openidea-bg-input": "#ffffff",
    "--openidea-fg": "#1e1f22",
    "--openidea-fg-strong": "#000000",
    "--openidea-fg-muted": "#6c707e",
    "--openidea-border": "#d3d5db",
    "--openidea-focus-ring": "#3574f0",
    "--openidea-accent": "#3574f0",
    "--openidea-fg-on-accent": "#ffffff",
    "--openidea-link": "#1a6bd8",
    "--openidea-danger": "#c94f4f",
    "--openidea-warning": "#b07b14",
    "--openidea-success": "#2e7d32",
    "--openidea-info": "#1a6bd8",
    "--openidea-font-ui": 'system-ui, "Segoe UI", sans-serif',
    "--openidea-font-mono": '"Cascadia Mono", Consolas, ui-monospace, monospace',
    "--openidea-font-size": "13px"
  };

  const vars = theme === "light" ? LIGHT : DARK;
  const root = document.documentElement;
  root.dataset.theme = theme;
  root.style.colorScheme = theme;
  Object.keys(vars).forEach(function (name) {
    root.style.setProperty(name, vars[name]);
  });

  const strings = Object.assign({}, window.__EN__ || {}, locale === "zh-CN" ? window.__ZH__ || {} : {});

  const MIN = 60000;
  const HOUR = 60 * MIN;
  const now = Date.now();
  let next = 1;
  const tasks = [];
  const seedOrder = {};

  function seed(title, details, status, executeAt, sentAt) {
    const task = {
      id: String(next++),
      title: title,
      details: details,
      status: status,
      order: seedOrder[status] || 0,
      createdAt: now - next * HOUR,
      updatedAt: now - next * HOUR
    };
    seedOrder[status] = (seedOrder[status] || 0) + 1;
    if (executeAt) task.executeAt = executeAt;
    if (sentAt) task.sentAt = sentAt;
    tasks.push(task);
  }

  /** The page's own order: manual position first, then creation, then id. */
  function byOrder(left, right) {
    const a = typeof left.order === "number" ? left.order : 0;
    const b = typeof right.order === "number" ? right.order : 0;
    if (a !== b) return a - b;
    if (left.createdAt !== right.createdAt) return left.createdAt - right.createdAt;
    return (Number(left.id) || 0) - (Number(right.id) || 0);
  }

  /** The free place after the last card of a column. */
  function nextOrder(status) {
    return (
      tasks
        .filter(function (task) {
          return task.status === status;
        })
        .reduce(function (max, task) {
          return Math.max(max, task.order || 0);
        }, -1) + 1
    );
  }

  function renumber(status) {
    tasks
      .filter(function (task) {
        return task.status === status;
      })
      .sort(byOrder)
      .forEach(function (task, index) {
        task.order = index;
      });
  }

  /** Drops `task` directly before `before` (or last) and renumbers the column. */
  function place(task, status, before) {
    const column = tasks
      .filter(function (item) {
        return item !== task && item.status === status;
      })
      .sort(byOrder);
    let at = before
      ? column.findIndex(function (item) {
          return item.id === String(before);
        })
      : -1;
    if (at < 0) at = column.length;
    column.splice(at, 0, task);
    column.forEach(function (item, index) {
      item.order = index;
    });
  }

  seed(
    "把登录重试改成指数退避",
    "### 验收标准\n\n**目标**：三次失败后每 30 秒重试一次，上限 5 次。\n\n" +
      "- [x] 退避时间改成 30 秒\n" +
      "- [ ] 补单测 `retry_policy_test`\n" +
      "- [ ] 更新 README 的重试说明\n\n" +
      "> 灰度开关 `auth.retry.v2` 默认关闭\n\n" +
      "实现见 [重试中间件](https://example.com/docs/retry)。\n\n" +
      "![截图](open-task:shot-1.png)",
    "doing",
    now + 45 * MIN
  );
  seed("补齐插件市场的中文文案", "manifest 里的每条命令、视图和提示都要有 zh-CN 译文，缺的补上。", "todo", now - 6 * MIN);
  seed("整理 0.1.56 的变更日志", "", "todo", null, now - 2 * HOUR);
  seed(
    "Review PR #128：看板拖拽",
    "- 列之间拖动后要写库\n" +
      "- 卡片在窄窗口下不换行\n\n" +
      "```js\nonDrop: (id, status) => update(id, status)\n```",
    "doing",
    now + 20 * HOUR
  );
  seed("删掉旧的 feature flag 开关", "灰度已全量，移除开关和死代码。", "done", null, now - 26 * HOUR);
  seed("看板卡片支持拖拽改状态", "在列之间拖动卡片，松手后写库。", "todo", now + 3 * HOUR);

  // A sample screenshot (300x150 dialog on a dark background) so the preview
  // can show a pasted image without a clipboard.
  const SHOT_PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAASwAAACWCAIAAADrOSKFAAACY0lEQVR42u3dL07DYBjA4XeEEE4ComkyboAiTCI4AgIU4EAgEOAABYIjIJAjKG6AWCbYARaOQBAER5a038efbKFZn8etXRDf+OVt+rHSKcpuAP9nwRKACEGEgAhBhIAIQYSACEGEgAhBhIAIQYSACEGEgAhBhMBsLU7rB/UfHq0mbdPb3DAJweUoIEIQISBCECEgQohW7xP+NPrz48mXH0dn+fcvPe9Pvnxfu8q///rlYvLl3uqhzxiTMFlg7ZFMgbVHMgXWHoH2RpjqLXU81VvqeKo3HSLC7yde9Wx+4lXP5kvTISIERAgiBEQILY4wvx9YPZvfD6yeze8H2i1EhLkOU8dTHaaOp0pTICLM9ZafkNXe8hOy2psCab5OUXbD4y0gPN4CXI4CIgQRAiKE8KXevxmPX8tixYLSHoPhyCQEl6OACEGEgAhBhIAIQYSACEGEgAhBhEA0+b8yfdnZPbD603J7c2kRTEJAhCBCQIQgQkCEELYowl11MAlBhIAIQYSACEGEgAhBhEA0brP+7r5v9ZmF7a2eSQiIEEQIiBBECIgQwhZFzMt9ZDAJQYSACEGEgAhBhIAIQYRA+D4h4Vt/JiEgQhAhIEIQISBCCFsU4Q41mIQgQkCEIEJAhCBCQIQgQkCEIEJAhCBCIBr4B9zrJ2/zt5pPp8t+pTAJQYSACEGEgAhBhIAIQYSACEGEgAhBhIAIQYSACEGEgAhBhEA04fEWngQBJiGIEBAhiBDCjZmpGQxHFhR+q1OUXasALkdBhIAIQYSACEGEgAhBhIAIQYSACEGEgAhBhIAIQYTADH0CBQRg+SeO1oMAAAAASUVORK5CYII=";
  const shots = { "open-task:shot-1.png": SHOT_PNG };

  /* The GitHub button's state, as the plugin would send it. The sample board
   * has one imported card in conflict, so the previews show both marks. */
  let sync = {
    connected: true,
    syncing: false,
    lastSuccessAt: now - 30 * MIN,
    error: null,
    conflicts: 1,
    project: "Acme Roadmap",
    repo: "acme/api",
    sources: [
      { repo: "acme/api", label: "api", current: true, checkout: true },
      { repo: "acme/web", label: "web", current: false, checkout: true },
      { repo: "acme/docs", label: "docs", current: false, checkout: true }
    ],
    login: "octocat"
  };
  tasks[0].external = {
    provider: "github",
    repo: "acme/api",
    number: 41,
    url: "https://github.com/acme/api/issues/41",
    itemId: "PVTI_41",
    remoteUpdatedAt: now - 2 * HOUR,
    remoteStatus: "Todo",
    localHash: "0",
    detached: false,
    conflict: true,
    conflictSnapshot: { title: "补齐插件市场的中文文案", details: "", status: "done" }
  };

  /* `?empty=1` paints the empty state, after the sample card above: truncating
   * first would make that `tasks[0]` write throw and leave the page unrendered. */
  if (params.get("empty") === "1") {
    tasks.length = 0;
  }

  const listeners = [];

  function emit(message) {
    const text = JSON.stringify(message);
    listeners.forEach(function (listener) {
      listener(text);
    });
  }

  function state() {
    return { op: "state", tasks: tasks, now: Date.now(), sync: sync };
  }

  function toast(key, level) {
    emit({ op: "toast", level: level || "info", message: strings[key] || key });
  }

  function find(id) {
    return tasks.find(function (task) {
      return task.id === id;
    });
  }

  /** The `open-task:` references a task's details carry. */
  function shotsIn(task) {
    if (!task) return [];
    const found = (task.details || "").match(/\]\(open-task:[^)\s]+\)/g) || [];
    return found.map(function (match) {
      return match.slice(2, -1);
    });
  }

  function applyEdit(task, message) {
    const previous = task.status;
    const status = message.status || previous;
    // A status change appends to the new column; editing fields keeps the place.
    const order = status === previous ? task.order : nextOrder(status);
    task.title = String(message.title || "").trim();
    task.details = message.details || "";
    task.status = status;
    task.order = order;
    if (previous !== status) renumber(previous);
    if (message.executeAt) task.executeAt = message.executeAt;
    else delete task.executeAt;
    task.updatedAt = Date.now();
  }

  function handleBoard(message) {
    switch (message.op) {
      case "ready":
        emit({ op: "init", locale: locale, strings: strings, tasks: tasks, now: Date.now(), sync: sync });
        break;
      case "state":
        emit(state());
        break;
      case "sync-now":
        // A pull the preview can show without a network: one issue joins the
        // board, and the button reports what it did. The repository menu's pick
        // (when the page sends one) becomes the board's remembered source.
        emit({ op: "sync-start" });
        if (typeof message.repo === "string" && message.repo) sync.repo = message.repo;
        seed("Newer issue from GitHub", "Pulled by the preview stub.", "todo", null);
        tasks[tasks.length - 1].external = {
          provider: "github",
          repo: sync.repo || "acme/api",
          number: 77,
          url: "https://github.com/" + (sync.repo || "acme/api") + "/issues/77",
          itemId: "PVTI_77",
          remoteUpdatedAt: Date.now(),
          remoteStatus: "Todo",
          localHash: "0",
          detached: false,
          conflict: false
        };
        sync.syncing = false;
        sync.lastSuccessAt = Date.now();
        sync.error = null;
        emit({ op: "sync-done", added: 1, updated: 0, detached: 0, conflicts: 1, truncated: false });
        emit(state());
        break;
      case "connect":
        sync.connected = true;
        emit(state());
        break;
      case "clear-done":
        for (let index = tasks.length - 1; index >= 0; index -= 1) {
          if (tasks[index].status === "done") tasks.splice(index, 1);
        }
        emit(state());
        break;
      case "update": {
        const task = find(String(message.id));
        if (!task) return;
        applyEdit(task, message);
        emit(state());
        break;
      }
      case "move": {
        const task = find(String(message.id));
        if (!task) return;
        const previous = task.status;
        task.status = message.status || previous;
        task.updatedAt = Date.now();
        place(task, task.status, message.before);
        if (previous !== task.status) renumber(previous);
        emit(state());
        break;
      }
      case "send": {
        const task = find(String(message.id));
        if (!task) {
          toast("msg.error.noTask", "error");
          break;
        }
        task.sentAt = Date.now();
        emit(state());
        toast("msg.info.sent");
        break;
      }
      case "delete": {
        // The card menu deletes through the same op the dialog uses.
        const index = tasks.findIndex(function (task) {
          return task.id === String(message.id);
        });
        if (index >= 0) tasks.splice(index, 1);
        emit(state());
        toast("msg.info.deleted");
        break;
      }
      case "edit":
        // The preview has no dialog: record what the page asked for, so the
        // interaction test can see the menu entry's message.
        window.__dialog = { op: message.op, id: message.id || null };
        break;
      case "resolve-conflict": {
        const task = find(String(message.id));
        if (task && task.external) {
          if (message.take === "remote" && task.external.conflictSnapshot) {
            const snapshot = task.external.conflictSnapshot;
            task.title = snapshot.title;
            task.details = snapshot.details;
            task.status = snapshot.status;
          }
          task.external.conflict = false;
          task.external.localHash = "1";
          sync.conflicts = 0;
        }
        emit(state());
        break;
      }
      default:
        // `detail` and `new-task` ask the plugin for the dialog, which a
        // browser preview has none of: record them for the interaction test.
        window.__dialog = { op: message.op, id: message.id || null };
        break;
    }
  }

  function handleDetail(message) {
    switch (message.op) {
      case "ready": {
        const task = find(startId) || null;
        emit({
          op: "init",
          locale: locale,
          strings: strings,
          task: task,
          now: Date.now(),
          intent: intent
        });
        shotsIn(task).forEach(function (reference) {
          if (shots[reference]) emit({ op: "image", ref: reference, dataUrl: shots[reference] });
        });
        break;
      }
      case "update": {
        const task = find(String(message.id));
        if (!task) return;
        applyEdit(task, message);
        emit({ op: "task", task: task });
        break;
      }
      case "create": {
        const status = message.status || "todo";
        const task = {
          id: String(next++),
          title: String(message.title || "").trim(),
          details: message.details || "",
          status: status,
          order: nextOrder(status),
          createdAt: Date.now(),
          updatedAt: Date.now()
        };
        if (message.executeAt) task.executeAt = message.executeAt;
        tasks.push(task);
        emit({ op: "created", task: task });
        toast("msg.info.created");
        break;
      }
      case "send": {
        const task = find(String(message.id));
        if (!task) return;
        task.sentAt = Date.now();
        emit({ op: "task", task: task });
        toast("msg.info.sent");
        break;
      }
      case "snooze": {
        const task = find(String(message.id));
        if (!task) return;
        task.executeAt = Date.now() + (Number(message.minutes) || 10) * MIN;
        delete task.notifiedAt;
        emit({ op: "task", task: task });
        toast("msg.info.snoozed");
        break;
      }
      case "delete": {
        const index = tasks.findIndex(function (task) {
          return task.id === String(message.id);
        });
        if (index >= 0) tasks.splice(index, 1);
        emit({ op: "deleted" });
        break;
      }
      case "open-url":
        window.__opened = (window.__opened || []).concat(String(message.url || ""));
        break;
      case "files":
        emit({
          op: "files",
          files: [
            "Cargo.toml",
            "README.md",
            "README.zh-CN.md",
            "docs/github-issue-sync.md",
            "locales/en.json",
            "locales/zh-CN.json",
            "plugin.toml",
            "scripts/build.ps1",
            "src/dispatch.rs",
            "src/github.rs",
            "src/i18n.rs",
            "src/lib.rs",
            "src/model.rs",
            "src/protocol.rs",
            "web/app.js",
            "web/detail.js",
            "web/detail.html",
            "web/dialog.css",
            "web/style.css"
          ],
          truncated: false
        });
        break;
      case "paste-image": {
        // A browser preview has no plugin to store the bytes; keep them in
        // memory and answer exactly as the plugin does.
        const reference = "open-task:shot-pasted-" + Date.now() + ".png";
        shots[reference] = message.dataUrl;
        emit({ op: "image-added", ref: reference, dataUrl: message.dataUrl });
        break;
      }
      case "resolve-conflict": {
        const task = find(String(message.id));
        if (task && task.external) {
          if (message.take === "remote" && task.external.conflictSnapshot) {
            const snapshot = task.external.conflictSnapshot;
            task.title = snapshot.title;
            task.details = snapshot.details;
            task.status = snapshot.status;
          }
          task.external.conflict = false;
          task.external.localHash = "1";
          sync.conflicts = 0;
          emit({ op: "task", task: task });
          toast("msg.info.conflictResolved");
        }
        break;
      }
      default:
        break;
    }
  }

  const listenersFor = page === "detail" ? handleDetail : handleBoard;

  window.openidea = {
    postMessage: function (text) {
      let message;
      try {
        message = JSON.parse(text);
      } catch (error) {
        return;
      }
      listenersFor(message);
    },
    onMessage: function (listener) {
      if (typeof listener === "function") listeners.push(listener);
    },
    get theme() {
      return { dark: theme === "dark", vars: Object.assign({}, vars) };
    },
    onThemeChange: function () {},
    dialog: {
      close: function () {
        window.__closed = true;
      }
    }
  };
})();


