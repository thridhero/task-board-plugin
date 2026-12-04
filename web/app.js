/*
 * Task Board — the page of the plugin's tool window.
 *
 * The frame is an opaque origin with no network, no storage and no IDE API:
 * `openidea.postMessage` / `onMessage` are its only channel and the theme
 * arrives as `--openidea-*` variables. The page draws the board; the detail
 * form lives in the plugin's dialog (`detail.html`), which the plugin opens when
 * a card is activated, or from the page's own right-click menu (the browser's
 * own menu is replaced on cards only).
 */
(function () {
  "use strict";

  const COLUMNS = ["todo", "doing", "done"];
  const STATUS_LABEL = { todo: "ui.status.todo", doing: "ui.status.doing", done: "ui.status.done" };
  const TOAST_MS = 2600;
  /* Three columns only once each of them is wide enough for a card to read. */
  const WIDE = 640;
  const ICONS = {
    plus: '<path d="M12 5v14M5 12h14"/>',
    search: '<circle cx="11" cy="11" r="7.5"/><path d="M16.4 16.4L21 21"/>',
    refresh: '<path d="M20 12a8 8 0 1 1-2.3-5.6"/><path d="M20 4v4.5h-4.5"/>',
    github: '<path fill="currentColor" stroke="none" d="M12 2C6.48 2 2 6.58 2 12.26c0 4.55 2.87 8.4 6.84 9.76.5.1.68-.22.68-.49 0-.24-.01-.87-.01-1.7-2.78.62-3.37-1.37-3.37-1.37-.45-1.18-1.11-1.5-1.11-1.5-.91-.64.07-.62.07-.62 1 .07 1.53 1.06 1.53 1.06.9 1.57 2.34 1.12 2.91.85.09-.66.35-1.12.63-1.37-2.22-.26-4.56-1.14-4.56-5.06 0-1.12.39-2.03 1.03-2.75-.1-.26-.45-1.3.1-2.7 0 0 .84-.28 2.75 1.05.8-.23 1.65-.34 2.5-.34.85 0 1.7.11 2.5.34 1.91-1.33 2.75-1.05 2.75-1.05.55 1.4.2 2.44.1 2.7.64.72 1.03 1.63 1.03 2.75 0 3.93-2.34 4.8-4.57 5.05.36.32.68.94.68 1.9 0 1.37-.01 2.47-.01 2.81 0 .27.18.59.69.49A10.28 10.28 0 0 0 22 12.26C22 6.58 17.52 2 12 2Z"/>',
    chevron: '<path d="M6 9.5l6 6 6-6"/>',
    check: '<path d="M20 6.5L9.2 17.3l-4.9-4.9"/>',
    clock: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3.2 1.9"/>',
    eye: '<path d="M3 12c2.5-4 5.5-6 9-6s6.5 2 9 6c-2.5 4-5.5 6-9 6s-6.5-2-9-6Z"/><circle cx="12" cy="12" r="2.6"/>',
    pencil: '<path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"/>',
    send: '<path d="M21 3L10.7 13.3"/><path d="M21 3l-6.6 18-3.7-7.7L3 9.6 21 3z"/>',
    trash: '<path d="M4 7h16M9.5 7V4.5h5V7M6.5 7l1 13h9l1-13"/><path d="M10 10.5v6M14 10.5v6"/>'
  };

  const state = {
    locale: "en",
    strings: {},
    tasks: [],
    now: 0,
    filter: "",
    /* The project this board belongs to; `null` until its init arrives. */
    scope: null,
    ready: false,
    sync: {
      connected: false,
      syncing: false,
      lastSuccessAt: null,
      error: null,
      conflicts: 0,
      project: null,
      repo: null,
      sources: [],
      /* The menu's own search text: it narrows the list to the project the user
       * types, without changing what the board follows. */
      filter: ""
    }
  };

  const dom = {};

  /* The board has one page per window but receives messages for every window's
   * board, so `init` is addressed with this nonce and later messages carry the
   * project's scope. A page only accepts what belongs to its own project. */
  const helloNonce = Math.random().toString(36).slice(2) + "-" + Date.now().toString(36);

  /* The card menu's own state: the card it belongs to and whether the
   * keyboard opened it. */
  let menuCard = null;
  let menuTaskId = null;
  let menuFromKeyboard = false;

  /* The delete confirmation: the task it will delete and the card whose focus
   * returns when it closes. */
  let confirmTaskId = null;
  let confirmCard = null;

  /* The card that was just dropped: the element rebuilt for its new column
   * plays a short settle animation, then this is cleared. */
  let settleId = null;
  let settleTimer = 0;

  /* ---------------------------------------------------------------- text */

  function t(key) {
    const text = state.strings[key];
    if (typeof text === "string") return text;
    const tail = key.split(".");
    return tail[tail.length - 1];
  }

  function fmt(key, values) {
    let text = t(key);
    Object.keys(values).forEach(function (name) {
      text = text.split("{" + name + "}").join(String(values[name]));
    });
    return text;
  }

  function icon(name) {
    return (
      '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" ' +
      'stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
      ICONS[name] +
      "</svg>"
    );
  }

  function timeFormat(options) {
    try {
      return new Intl.DateTimeFormat(state.locale, options);
    } catch (error) {
      return new Intl.DateTimeFormat("en", options);
    }
  }

  /* -------------------------------------------------------------- bridge */

  function post(message) {
    if (!window.openidea) return;
    window.openidea.postMessage(JSON.stringify(message));
  }

  function greet() {
    if (!window.openidea) return;
    window.openidea.onMessage(onMessage);
    post({ op: "ready", nonce: helloNonce });
    window.setTimeout(function () {
      if (!state.ready && state.strings["ui.toast.connection"]) {
        toast(t("ui.toast.connection"), "error");
      }
    }, 3000);
  }

  function onMessage(text) {
    let message;
    try {
      message = JSON.parse(text);
    } catch (error) {
      return;
    }
    if (!message || typeof message.op !== "string") return;
    /* The init addressed to this page carries its nonce; other windows' inits
     * are ignored even when they arrive first. After that, messages are
     * accepted only for the scope this page was initialized with. */
    if (message.op === "init" && typeof message.nonce === "string" && message.nonce !== helloNonce) {
      return;
    }
    if (state.scope === null) {
      if (message.op !== "init") return;
      state.scope = typeof message.scope === "string" ? message.scope : "";
    } else if (typeof message.scope === "string" && message.scope !== state.scope) {
      return;
    }
    switch (message.op) {
      case "init":
        state.strings = message.strings && typeof message.strings === "object" ? message.strings : {};
        state.locale = typeof message.locale === "string" ? message.locale : "en";
        document.documentElement.lang = state.locale;
        state.tasks = Array.isArray(message.tasks) ? message.tasks : [];
        state.now = Number(message.now) || Date.now();
        readSync(message.sync);
        state.ready = true;
        applyStrings();
        renderAll();
        break;
      case "state":
        state.tasks = Array.isArray(message.tasks) ? message.tasks : [];
        state.now = Number(message.now) || Date.now();
        readSync(message.sync);
        renderAll();
        break;
      case "sync-start":
        state.sync.syncing = true;
        state.sync.pages = 0;
        renderSync();
        break;
      case "sync-progress":
        state.sync.pages = Number(message.page) || 0;
        renderSync();
        break;
      case "sync-done":
        state.sync.syncing = false;
        state.sync.pages = 0;
        state.sync.lastSuccessAt = state.now;
        state.sync.error = null;
        renderSync();
        break;
      case "sync-failed":
        state.sync.syncing = false;
        state.sync.pages = 0;
        state.sync.error = String(message.message || "");
        renderSync();
        break;
      case "sync-choose":
        state.sync.sources = readSources(message.sources);
        openSyncMenu();
        break;
      case "toast":
        toast(message.message, message.level);
        break;
    }
  }

  /* ---------------------------------------------------------------- sync */

  function readSources(value) {
    if (!Array.isArray(value)) return [];
    return value
      .filter(function (source) {
        return source && typeof source.repo === "string" && source.repo;
      })
      .map(function (source) {
        return {
          repo: String(source.repo),
          label: typeof source.label === "string" && source.label ? source.label : String(source.repo),
          /* The checkout this board lives in: the default a click pulls. */
          current: !!source.current,
          /* A folder on disk, as opposed to a repository only the settings name. */
          checkout: !!source.checkout
        };
      });
  }

  function readSync(sync) {
    if (!sync || typeof sync !== "object") return;
    state.sync.connected = !!sync.connected;
    state.sync.syncing = !!sync.syncing;
    state.sync.lastSuccessAt = Number(sync.lastSuccessAt) || null;
    state.sync.error = typeof sync.error === "string" && sync.error ? sync.error : null;
    state.sync.conflicts = Number(sync.conflicts) || 0;
    state.sync.project = typeof sync.project === "string" && sync.project ? sync.project : null;
    state.sync.repo = typeof sync.repo === "string" && sync.repo ? sync.repo : null;
    state.sync.sources = readSources(sync.sources);
    if (!dom.syncMenu || dom.syncMenu.hidden) return;
    if (state.sync.sources.length) renderSyncMenu();
    else closeSyncMenu(false);
  }

  function renderSync() {
    if (!dom.syncButton) return;
    const sync = state.sync;
    /* No token yet still shows the button: pressing it asks for one. */
    dom.syncButton.hidden = false;
    dom.syncButton.disabled = sync.syncing;
    dom.syncButton.classList.toggle("is-syncing", sync.syncing);
    dom.syncButton.dataset.conflict = sync.conflicts > 0 ? "true" : "false";
    if (dom.syncSource) {
      /* The menu is the way to another repository even when the board already
       * follows one, so it stays reachable whenever there is any candidate. */
      dom.syncSource.hidden = sync.sources.length === 0;
      dom.syncSource.disabled = sync.syncing;
    }
    let label;
    if (sync.syncing) {
      label = sync.pages ? t("ui.sync.busy") + " · " + sync.pages : t("ui.sync.busy");
    } else if (!sync.connected) {
      label = t("ui.sync.connect");
    } else {
      label = t("ui.sync.pull");
      const source = sync.project || sync.repo;
      if (source) label += " · " + source;
      label += sync.lastSuccessAt
        ? " · " + fmt("ui.sync.last", { time: formatStamp(sync.lastSuccessAt) })
        : " · " + t("ui.sync.never");
    }
    if (sync.conflicts > 0) label += " · " + fmt("ui.sync.conflicts", { n: sync.conflicts });
    dom.syncButton.title = sync.error && !sync.syncing ? sync.error : label;
    dom.syncButton.setAttribute("aria-label", label);
  }

  /** The time a pull lands at: the hour and minute, not a date nobody needs. */
  function formatStamp(ms) {
    return timeFormat({ hour: "2-digit", minute: "2-digit", hour12: false }).format(new Date(ms));
  }

  /* ------------------------------------------------------- sync source menu */

  function openSyncMenu() {
    if (!dom.syncMenu || !dom.syncButton) return;
    closeMenu(false);
    state.sync.filter = "";
    renderSyncMenu();
    dom.syncMenu.hidden = false;
    positionSyncMenu();
    const first = dom.syncMenu.querySelector(".sync-menu__filter, .card-menu__item, .sync-menu__input");
    if (first) first.focus({ preventScroll: true });
  }

  function closeSyncMenu(returnFocus) {
    if (!dom.syncMenu) return;
    const wasOpen = !dom.syncMenu.hidden;
    dom.syncMenu.hidden = true;
    dom.syncMenu.innerHTML = "";
    if (wasOpen && returnFocus && dom.syncButton) dom.syncButton.focus();
  }

  /** Draws the list of repositories plus the free-form entry that covers an
   * attached project the IDE does not expose a remote for. The row of the
   * project this board lives in is marked, because that is what a plain click
   * pulls; the search box narrows the list to the project the user types. */
  function renderSyncMenu() {
    if (!dom.syncMenu) return;
    /* The rows are rebuilt in place on every keystroke of the filter, so the
     * caret stays where the user left it. */
    const focus = document.activeElement;
    const caret = focus && focus.classList.contains("sync-menu__filter") ? focus.selectionStart : null;
    dom.syncMenu.innerHTML = "";
    dom.syncMenu.setAttribute("aria-label", t("ui.sync.choose"));

    const title = document.createElement("div");
    title.className = "sync-menu__title";
    title.textContent = t("ui.sync.choose");
    dom.syncMenu.appendChild(title);

    const hint = document.createElement("div");
    hint.className = "sync-menu__hint";
    hint.textContent = t("ui.sync.chooseHint");
    dom.syncMenu.appendChild(hint);

    const list = document.createElement("div");
    list.className = "sync-menu__list";

    /* The search field stays above the scrolling list, so a long project list
     * never hides the box that narrows it. */
    let search = null;
    if (state.sync.sources.length > 2) {
      search = document.createElement("input");
      search.type = "text";
      search.className = "sync-menu__filter";
      search.autocomplete = "off";
      search.spellcheck = false;
      search.value = state.sync.filter;
      search.placeholder = t("ui.sync.filterHint");
      search.setAttribute("aria-label", t("ui.sync.filterHint"));
      search.addEventListener("input", function () {
        state.sync.filter = search.value;
        renderSyncMenu();
      });
      dom.syncMenu.appendChild(search);
    }
    dom.syncMenu.appendChild(list);

    const wanted = normalizeSyncFilter(state.sync.filter);
    const shown = state.sync.sources.filter(function (source) {
      if (!wanted) return true;
      return (
        normalizeSyncFilter(source.label).indexOf(wanted) >= 0 ||
        normalizeSyncFilter(source.repo).indexOf(wanted) >= 0
      );
    });

    shown.forEach(function (source) {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "card-menu__item sync-menu__item";
      row.setAttribute("role", "menuitem");
      row.dataset.repo = source.repo;
      row.setAttribute("aria-current", state.sync.repo === source.repo ? "true" : "false");

      const check = document.createElement("span");
      check.className = "sync-menu__check";
      check.innerHTML = state.sync.repo === source.repo ? icon("check") : "";
      row.appendChild(check);

      const text = document.createElement("span");
      text.className = "sync-menu__text";
      const label = document.createElement("span");
      label.className = "sync-menu__label";
      label.textContent = source.label;
      const repo = document.createElement("span");
      repo.className = "sync-menu__repo";
      repo.textContent = source.repo;
      text.appendChild(label);
      text.appendChild(repo);
      if (source.current) {
        const badge = document.createElement("span");
        badge.className = "sync-menu__badge";
        badge.textContent = t("ui.sync.current");
        text.appendChild(badge);
      }
      row.appendChild(text);

      row.addEventListener("click", function () {
        chooseSyncSource(source.repo);
      });
      list.appendChild(row);
    });

    if (!shown.length) {
      const empty = document.createElement("div");
      empty.className = "sync-menu__empty";
      empty.textContent = t("ui.sync.filterEmpty");
      list.appendChild(empty);
    }

    const sep = document.createElement("div");
    sep.className = "card-menu__sep";
    sep.setAttribute("aria-hidden", "true");
    dom.syncMenu.appendChild(sep);

    const manual = document.createElement("div");
    manual.className = "sync-menu__manual";
    const input = document.createElement("input");
    input.type = "text";
    input.className = "sync-menu__input";
    input.autocomplete = "off";
    input.spellcheck = false;
    input.placeholder = t("ui.sync.manualHint");
    input.setAttribute("aria-label", t("ui.sync.manualHint"));
    const go = document.createElement("button");
    go.type = "button";
    go.className = "sync-menu__go";
    go.textContent = t("ui.sync.manualGo");
    const pull = function () {
      chooseSyncSource(input.value);
    };
    go.addEventListener("click", pull);
    input.addEventListener("keydown", function (event) {
      if (event.key !== "Enter") return;
      event.preventDefault();
      pull();
    });
    manual.appendChild(input);
    manual.appendChild(go);
    dom.syncMenu.appendChild(manual);

    if (!dom.syncMenu.hidden && search && caret !== null) {
      /* A keystroke in the filter rebuilt the rows: put the caret back where it
       * was, so typing continues instead of stopping after one letter, and
       * fit the shorter list into the window again. The menu's opening focus
       * and first placement are `openSyncMenu`'s job. */
      search.focus({ preventScroll: true });
      search.setSelectionRange(caret, caret);
      positionSyncMenu();
    }
  }

  /** The search text, compared the way the repository names are: trimmed, lower
   * case, extra spaces folded. */
  function normalizeSyncFilter(text) {
    return String(text || "")
      .replace(/\s+/g, " ")
      .trim()
      .toLowerCase();
  }

  function chooseSyncSource(repo) {
    const text = String(repo || "").trim();
    if (!text) return;
    closeSyncMenu(true);
    post({ op: "sync-now", repo: text });
  }

  function positionSyncMenu() {
    if (!dom.syncMenu || !dom.syncButton) return;
    const rect = dom.syncButton.getBoundingClientRect();
    const width = dom.syncMenu.offsetWidth;
    const height = dom.syncMenu.offsetHeight;
    let left = Math.min(rect.right - width, window.innerWidth - width - 8);
    left = Math.max(8, left);
    let top = rect.bottom + 4;
    if (top + height > window.innerHeight - 8) top = Math.max(8, rect.top - height - 4);
    dom.syncMenu.style.left = left + "px";
    dom.syncMenu.style.top = top + "px";
  }

  function syncMenuFocusables() {
    if (!dom.syncMenu) return [];
    return Array.prototype.slice.call(
      dom.syncMenu.querySelectorAll(
        ".card-menu__item, .sync-menu__filter, .sync-menu__input, .sync-menu__go"
      )
    );
  }

  /* ------------------------------------------------------------- strings */

  function applyStrings() {
    dom.newButton.textContent = t("ui.new");
    dom.emptyAction.textContent = t("ui.empty.action");
    dom.emptyTitle.textContent = t("ui.empty.title");
    dom.emptyBody.textContent = t("ui.empty.body");
    dom.filter.placeholder = t("ui.searchHint");
    dom.filter.setAttribute("aria-label", t("ui.searchHint"));
    dom.refreshButton.setAttribute("aria-label", t("ui.refresh"));
    dom.refreshButton.title = t("ui.refresh");
    dom.clearButton.setAttribute("aria-label", t("ui.clearDone"));
    dom.clearButton.title = t("ui.clearDone");
    if (dom.syncSource) {
      dom.syncSource.setAttribute("aria-label", t("ui.sync.source"));
      dom.syncSource.title = t("ui.sync.source");
    }
    if (dom.syncMenu && !dom.syncMenu.hidden) renderSyncMenu();
    dom.cardMenu.setAttribute("aria-label", t("ui.menu.label"));
    dom.menuDetailsText.textContent = t("ui.menu.details");
    dom.menuEditText.textContent = t("ui.menu.edit");
    dom.menuSendText.textContent = t("ui.menu.send");
    dom.menuDeleteText.textContent = t("ui.menu.delete");
    dom.confirmTitle.textContent = t("ui.delete.title");
    dom.confirmCancel.textContent = t("ui.cancel");
    dom.confirmDelete.textContent = t("ui.menu.deleteConfirm");
    dom.syncButton.classList.toggle("is-idle", !state.sync.connected);
    renderSync();
  }

  /* -------------------------------------------------------------- render */

  function renderAll() {
    if (!state.ready) return;
    dom.loading.hidden = true;
    dom.board.hidden = false;
    renderColumns();
    renderCounts();
    renderEmpty();
    renderSync();
  }

  function renderColumns() {
    closeMenu(false);
    const filter = state.filter.trim().toLowerCase();
    const visible = state.tasks.filter(function (task) {
      if (!filter) return true;
      return (task.title + " " + (task.details || "")).toLowerCase().indexOf(filter) >= 0;
    });
    const scroll = captureScroll();
    dom.columns.replaceChildren.apply(dom.columns, COLUMNS.map(function (status) {
      return buildColumn(status, visible);
    }));
    restoreScroll(scroll);
  }

  function buildColumn(status, visible) {
    const cards = visible
      .filter(function (task) {
        return task.status === status;
      })
      .sort(order);
    const column = document.createElement("section");
    column.className = "column";
    column.dataset.status = status;

    const head = document.createElement("header");
    head.className = "column__head";
    const title = document.createElement("h2");
    title.className = "column__title";
    title.textContent = t(STATUS_LABEL[status]);
    const count = document.createElement("span");
    count.className = "column__count";
    count.textContent = String(cards.length);
    head.append(title, count);

    const list = document.createElement("ul");
    list.className = "cards";
    list.dataset.status = status;
    if (cards.length === 0) {
      const empty = document.createElement("li");
      empty.className = "column__empty";
      empty.textContent = t("ui.column.empty");
      list.append(empty);
    } else {
      cards.forEach(function (task) {
        list.append(buildCard(task));
      });
    }

    column.append(head, list);
    return column;
  }

  function buildCard(task) {
    const overdue = isOverdue(task);
    const card = document.createElement("li");
    card.className = "card";
    if (task.id === settleId) card.classList.add("is-settling");
    card.dataset.id = task.id;
    card.dataset.status = task.status;
    card.setAttribute("role", "button");
    card.setAttribute("aria-haspopup", "menu");
    card.setAttribute("aria-controls", "card-menu");
    card.tabIndex = 0;
    card.setAttribute("aria-label", t("ui.aria.open") + ": " + task.title);
    if (overdue) card.dataset.overdue = "true";

    const rail = document.createElement("span");
    rail.className = "card__rail";
    rail.setAttribute("aria-hidden", "true");
    const pin = document.createElement("span");
    pin.className = "card__pin";
    pin.setAttribute("aria-hidden", "true");

    const title = document.createElement("span");
    title.className = "card__title";
    title.textContent = task.title;

    card.append(rail, pin, title);

    const details = window.TaskMarkdown
      ? window.TaskMarkdown.plain(task.details || "")
      : (task.details || "").trim();
    if (details) {
      const preview = document.createElement("span");
      preview.className = "card__details";
      preview.textContent = details;
      card.append(preview);
    }

    const meta = buildMeta(task, overdue);
    if (meta) card.append(meta);
    return card;
  }

  function buildMeta(task, overdue) {
    const parts = [];
    if (overdue) parts.push({ text: t("ui.time.due"), due: true });
    if (task.executeAt) parts.push({ icon: "clock", text: formatWhen(task.executeAt) });
    if (task.sentAt) parts.push({ icon: "check", text: t("ui.time.sent") });
    const external = task.external;
    if (external) {
      parts.push({ text: external.repo + "#" + external.number, issue: true });
      if (external.conflict) parts.push({ text: t("ui.sync.conflict"), conflict: true });
      else if (external.detached) parts.push({ text: t("ui.sync.detached") });
    }
    if (parts.length === 0) return null;
    const meta = document.createElement("span");
    meta.className = "card__meta";
    parts.forEach(function (part, index) {
      if (index > 0) {
        const dot = document.createElement("span");
        dot.className = "card__dot";
        dot.textContent = "·";
        meta.append(dot);
      }
      const item = document.createElement("span");
      if (part.due) item.className = "card__due";
      if (part.conflict) item.className = "card__conflict";
      if (part.issue) item.className = "card__issue";
      if (part.icon) {
        const glyph = document.createElement("span");
        glyph.innerHTML = icon(part.icon);
        item.append(glyph);
      }
      const text = document.createElement("span");
      text.textContent = part.text;
      item.append(text);
      if (part.issue) {
        item.title = t("ui.sync.from");
        item.setAttribute("aria-label", t("ui.sync.from") + " " + part.text);
      }
      meta.append(item);
    });
    return meta;
  }

  function renderCounts() {
    /* The columns count themselves; the toolbar only carries what needs acting on. */
    const due = state.tasks.filter(isOverdue).length;
    dom.counts.textContent = due > 0 ? fmt("ui.countDue", { n: due }) : "";
  }

  function renderEmpty() {
    const empty = state.tasks.length === 0;
    dom.empty.hidden = !empty;
    dom.columns.hidden = empty;
  }

  /** The manual order wins; boards from before it existed (all zeroes) keep
   *  the old creation-time order, and the id makes the result total. */
  function order(left, right) {
    const a = typeof left.order === "number" ? left.order : 0;
    const b = typeof right.order === "number" ? right.order : 0;
    if (a !== b) return a - b;
    if (left.createdAt !== right.createdAt) return left.createdAt - right.createdAt;
    return (Number(left.id) || 0) - (Number(right.id) || 0);
  }

  function isOverdue(task) {
    return task.status !== "done" && !!task.executeAt && task.executeAt <= state.now;
  }

  function formatWhen(ms) {
    const when = new Date(ms);
    const today = new Date(state.now);
    const dayDiff = calendarDiff(today, when);
    const time = timeFormat({ hour: "2-digit", minute: "2-digit", hour12: false });
    if (dayDiff === 0) return t("ui.time.today") + " " + time.format(when);
    if (dayDiff === 1) return t("ui.time.tomorrow") + " " + time.format(when);
    const options = { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: false };
    if (when.getFullYear() !== today.getFullYear()) options.year = "numeric";
    return timeFormat(options).format(when);
  }

  function calendarDiff(from, to) {
    const start = new Date(from.getFullYear(), from.getMonth(), from.getDate()).getTime();
    const end = new Date(to.getFullYear(), to.getMonth(), to.getDate()).getTime();
    return Math.round((end - start) / 86400000);
  }

  function captureScroll() {
    const map = {};
    dom.columns.querySelectorAll(".cards").forEach(function (list) {
      map[list.dataset.status] = list.scrollTop;
    });
    map.stacked = dom.columns.scrollTop;
    return map;
  }

  function restoreScroll(map) {
    dom.columns.querySelectorAll(".cards").forEach(function (list) {
      const top = map[list.dataset.status];
      if (typeof top === "number" && top > 0) list.scrollTop = top;
    });
    if (map.stacked > 0) dom.columns.scrollTop = map.stacked;
  }

  function applyLayout() {
    const width = dom.board.clientWidth || document.documentElement.clientWidth;
    dom.board.dataset.layout = width >= WIDE ? "columns" : "stacked";
  }

  /* --------------------------------------------------------------- toast */

  function toast(message, level) {
    if (!message || !dom.toasts) return;
    const item = document.createElement("div");
    item.className = "toast";
    item.dataset.level = level === "error" ? "error" : "info";
    item.textContent = message;
    dom.toasts.append(item);
    while (dom.toasts.children.length > 2) dom.toasts.firstElementChild.remove();
    window.requestAnimationFrame(function () {
      item.classList.add("is-visible");
    });
    window.setTimeout(function () {
      item.classList.remove("is-visible");
      window.setTimeout(function () {
        item.remove();
      }, 200);
    }, TOAST_MS);
  }

  /* ------------------------------------------------------------ card menu */

  /** The menu the board shows on right click (or Shift+F10) instead of the
   *  browser's own: the card's id lives here while it is open. */
  function openMenu(card, x, y, fromKeyboard) {
    if (!state.ready || !card) return;
    closeMenu(false);
    menuCard = card;
    menuTaskId = card.dataset.id;
    menuFromKeyboard = !!fromKeyboard;
    card.classList.add("is-menu-target");
    card.setAttribute("aria-expanded", "true");
    dom.cardMenu.hidden = false;
    /* Placed at (0,0) first: the measured size decides which side it opens on. */
    dom.cardMenu.style.left = "0px";
    dom.cardMenu.style.top = "0px";
    placeMenu(x, y);
    try {
      dom.menuDetails.focus({ preventScroll: true });
    } catch (error) {
      dom.menuDetails.focus();
    }
  }

  /** Keeps the menu inside the viewport, flipping it when the pointer is close
   *  to an edge; it is fixed, so the numbers are viewport coordinates. */
  function placeMenu(x, y) {
    const gap = 6;
    const width = dom.cardMenu.offsetWidth;
    const height = dom.cardMenu.offsetHeight;
    let left = x;
    let top = y;
    if (left + width > window.innerWidth - gap) left = x - width;
    if (top + height > window.innerHeight - gap) top = y - height;
    left = Math.min(Math.max(gap, left), Math.max(gap, window.innerWidth - width - gap));
    top = Math.min(Math.max(gap, top), Math.max(gap, window.innerHeight - height - gap));
    dom.cardMenu.style.left = left + "px";
    dom.cardMenu.style.top = top + "px";
  }

  /** Hides the menu and, when the keyboard opened it (or `restoreFocus` says
   *  so), puts the focus back on the card it belongs to. */
  function closeMenu(restoreFocus) {
    const card = menuCard;
    const hadFocus = !dom.cardMenu.hidden && dom.cardMenu.contains(document.activeElement);
    const restore = (restoreFocus || menuFromKeyboard) && hadFocus;
    dom.cardMenu.hidden = true;
    if (card) {
      card.classList.remove("is-menu-target");
      card.removeAttribute("aria-expanded");
    }
    menuCard = null;
    menuTaskId = null;
    menuFromKeyboard = false;
    if (restore && card) {
      try {
        card.focus({ preventScroll: true });
      } catch (error) {
        card.focus();
      }
    }
  }

  function menuItems() {
    return Array.prototype.slice.call(dom.cardMenu.querySelectorAll(".card-menu__item"));
  }

  function moveMenuFocus(step) {
    const items = menuItems();
    if (items.length === 0) return;
    const current = items.indexOf(document.activeElement);
    const next =
      current < 0 ? (step > 0 ? 0 : items.length - 1) : (current + step + items.length) % items.length;
    items[next].focus();
  }

  /** The first click opens the delete confirmation and the second, in that
   *  dialog, deletes: the frame has no native confirmation, and one stray
   *  click must not drop a card. */
  function chooseMenuAction(op) {
    if (!menuTaskId) return;
    const id = menuTaskId;
    closeMenu(true);
    post({ op: op, id: id });
  }

  function chooseMenuDelete() {
    if (!menuTaskId) return;
    const id = menuTaskId;
    const card = menuCard;
    const task = state.tasks.filter(function (item) {
      return item.id === id;
    })[0];
    closeMenu(false);
    openDeleteConfirm(id, task ? task.title : "", card);
  }

  /* ------------------------------------------------------- delete confirm */

  function openDeleteConfirm(id, title, card) {
    confirmTaskId = id;
    confirmCard = card || null;
    dom.confirmBody.textContent = fmt("ui.delete.body", { title: title });
    dom.confirm.hidden = false;
    /* Cancel, not delete, holds the focus: the safe answer is the default. */
    try {
      dom.confirmCancel.focus({ preventScroll: true });
    } catch (error) {
      dom.confirmCancel.focus();
    }
  }

  function closeDeleteConfirm(restoreFocus) {
    if (dom.confirm.hidden) return;
    dom.confirm.hidden = true;
    const card = confirmCard;
    confirmTaskId = null;
    confirmCard = null;
    if (restoreFocus && card && card.isConnected) {
      try {
        card.focus({ preventScroll: true });
      } catch (error) {
        card.focus();
      }
    }
  }

  function chooseConfirmDelete() {
    if (!confirmTaskId) return;
    const id = confirmTaskId;
    closeDeleteConfirm(false);
    post({ op: "delete", id: id });
  }

  /* ----------------------------------------------------------------- dnd */

  /* Cards are dragged with the pointer rather than the browser's own
   * drag-and-drop: the embedded web view does not carry a native drag image,
   * so a dragged card would stay put under the cursor. A copy of the card is
   * floated instead, follows the pointer, and the source card keeps its slot
   * as a dashed placeholder. */

  /* How far the pointer must travel before a press becomes a drag, so a plain
   * click still opens the card. */
  const DRAG_THRESHOLD = 4;
  /* Auto-scrolling near the edge of a column (or the stacked board). */
  const DRAG_EDGE = 32;
  const DRAG_SPEED = 10;

  /* The drag in progress: the source card, the floating copy, the pointer's
   * grab offset, and the scroll loop that runs while it hovers an edge. */
  let drag = null;
  /* The click that follows a drag's pointerup must not open the card. */
  let suppressClick = false;

  /** The column a drag is over: the whole column, not just its card list, so
   *  its head and padding are a drop zone too. */
  function columnOf(node) {
    return node && node.closest ? node.closest(".column") : null;
  }

  /** Lights up exactly one column (and its list, which the interaction tests
   *  read) and clears every other. */
  function markOver(column) {
    dom.columns.querySelectorAll(".column").forEach(function (item) {
      item.dataset.over = item === column ? "true" : "false";
    });
    dom.columns.querySelectorAll(".cards").forEach(function (list) {
      list.dataset.over = column && list.parentElement === column ? "true" : "false";
    });
  }

  function hideDropLine() {
    if (dom.dropLine) dom.dropLine.hidden = true;
  }

  /** Where a drop would land in a list: the first visible card whose middle is
   *  below the pointer is the one the dragged card should precede. The dragged
   *  card itself does not count (that also makes reordering a column work). */
  function dropSpot(list, clientY) {
    const cards = Array.prototype.slice.call(list.querySelectorAll(".card")).filter(function (card) {
      return !card.classList.contains("is-dragging");
    });
    let index = cards.length;
    for (let i = 0; i < cards.length; i += 1) {
      const rect = cards[i].getBoundingClientRect();
      if (clientY < rect.top + rect.height / 2) {
        index = i;
        break;
      }
    }
    let y;
    if (cards.length === 0) {
      y = list.getBoundingClientRect().top + 4;
    } else if (index >= cards.length) {
      y = cards[cards.length - 1].getBoundingClientRect().bottom + 4;
    } else {
      y = cards[index].getBoundingClientRect().top - 4;
    }
    return { before: index < cards.length ? cards[index].dataset.id : null, y: y };
  }

  /** The line snaps to the gap the card would fall into. */
  function showDropLine(column, clientY) {
    const list = column.querySelector(".cards");
    if (!list || !dom.dropLine) return;
    const spot = dropSpot(list, clientY);
    const rect = list.getBoundingClientRect();
    dom.dropLine.hidden = false;
    dom.dropLine.style.left = rect.left + "px";
    dom.dropLine.style.width = rect.width + "px";
    dom.dropLine.style.top = Math.round(spot.y) + "px";
  }

  function clearDragMarks() {
    dom.columns.querySelectorAll(".card.is-dragging").forEach(function (card) {
      card.classList.remove("is-dragging");
    });
    markOver(null);
    hideDropLine();
  }

  function beginDrag() {
    const card = drag.card;
    const rect = card.getBoundingClientRect();
    const ghost = card.cloneNode(true);
    ghost.classList.remove("is-dragging", "is-menu-target", "is-settling");
    ghost.classList.add("is-drag-ghost");
    ghost.removeAttribute("tabindex");
    ghost.removeAttribute("aria-expanded");
    ghost.setAttribute("aria-hidden", "true");
    ghost.style.width = rect.width + "px";
    document.body.append(ghost);
    drag.ghost = ghost;
    drag.offsetX = drag.startX - rect.left;
    drag.offsetY = drag.startY - rect.top;
    card.classList.add("is-dragging");
    document.body.classList.add("is-dragging");
    moveGhost();
  }

  function moveGhost() {
    if (!drag || !drag.ghost) return;
    drag.ghost.style.left = drag.x - drag.offsetX + "px";
    drag.ghost.style.top = drag.y - drag.offsetY + "px";
  }

  /** Points the board at whatever column is under the pointer and shows the
   *  insertion line where the card would land. */
  function updateTarget(x, y) {
    const column = columnOf(document.elementFromPoint(x, y));
    if (!column) {
      markOver(null);
      hideDropLine();
      return;
    }
    if (column.dataset.over !== "true") markOver(column);
    showDropLine(column, y);
  }

  function scrollContainer(column) {
    if (dom.board.dataset.layout === "stacked") return dom.columns;
    return column.querySelector(".cards");
  }

  /** Which container to scroll for the pointer's place, and how fast. */
  function scrollAt(x, y) {
    const column = columnOf(document.elementFromPoint(x, y));
    if (!column) return { scroller: null, dy: 0 };
    const scroller = scrollContainer(column);
    const rect = column.getBoundingClientRect();
    let dy = 0;
    if (y < rect.top + DRAG_EDGE) dy = -DRAG_SPEED;
    else if (y > rect.bottom - DRAG_EDGE) dy = DRAG_SPEED;
    return { scroller: scroller, dy: dy };
  }

  function updateAutoScroll(x, y) {
    if (!drag) return;
    const next = scrollAt(x, y);
    drag.scroller = next.scroller;
    drag.scrollDy = next.dy;
    if (!next.dy) {
      stopAutoScroll();
    } else if (!drag.scrollFrame) {
      drag.scrollFrame = window.requestAnimationFrame(stepAutoScroll);
    }
  }

  function stepAutoScroll() {
    if (!drag) return;
    drag.scrollFrame = 0;
    /* Re-read the edge every frame: in the stacked layout the columns move
     * under a pointer that is held still. */
    const next = scrollAt(drag.x, drag.y);
    drag.scroller = next.scroller;
    drag.scrollDy = next.dy;
    if (!next.dy || !next.scroller) return;
    const before = next.scroller.scrollTop;
    next.scroller.scrollTop = before + next.dy;
    if (next.scroller.scrollTop === before) return;
    updateTarget(drag.x, drag.y);
    drag.scrollFrame = window.requestAnimationFrame(stepAutoScroll);
  }

  function stopAutoScroll() {
    if (drag && drag.scrollFrame) {
      window.cancelAnimationFrame(drag.scrollFrame);
      drag.scrollFrame = 0;
    }
  }

  function dropAt(x, y) {
    const column = columnOf(document.elementFromPoint(x, y));
    if (!column) return;
    const list = column.querySelector(".cards");
    const before = list ? dropSpot(list, y).before : null;
    const id = drag.card.dataset.id;
    const task = state.tasks.filter(function (item) {
      return item.id === id;
    })[0];
    if (!task) return;
    /* The card snaps into its new place when the state comes back. */
    settleId = task.id;
    if (settleTimer) window.clearTimeout(settleTimer);
    settleTimer = window.setTimeout(function () {
      settleId = null;
      settleTimer = 0;
    }, 400);
    clearDragMarks();
    post({ op: "move", id: task.id, status: column.dataset.status, before: before });
  }

  function finishDrag() {
    if (!drag) return;
    const card = drag.card;
    const pointerId = drag.pointerId;
    stopAutoScroll();
    if (drag.ghost) drag.ghost.remove();
    card.classList.remove("is-dragging");
    try {
      if (card.hasPointerCapture && card.hasPointerCapture(pointerId)) {
        card.releasePointerCapture(pointerId);
      }
    } catch (error) {
      /* The pointer was synthetic (the interaction test) or already gone. */
    }
    document.body.classList.remove("is-dragging");
    drag = null;
    clearDragMarks();
  }

  /** Ends a drag without moving the card (Escape, a cancelled pointer). */
  function cancelDrag() {
    if (!drag || !drag.started) return;
    /* The release still produces a click; it must not open the card. The flag
     * stays until the next press, since the release may be seconds away. */
    suppressClick = true;
    finishDrag();
  }

  function onPointerDown(event) {
    if (event.button !== 0 || drag) return;
    suppressClick = false;
    const card = event.target.closest(".card");
    if (!card) return;
    drag = {
      card: card,
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      x: event.clientX,
      y: event.clientY,
      offsetX: 0,
      offsetY: 0,
      started: false,
      ghost: null,
      scroller: null,
      scrollDy: 0,
      scrollFrame: 0
    };
    try {
      card.setPointerCapture(event.pointerId);
    } catch (error) {
      /* A synthetic pointer has no capture to take; window listeners still
       * see the moves. */
    }
  }

  function onPointerMove(event) {
    if (!drag || event.pointerId !== drag.pointerId) return;
    drag.x = event.clientX;
    drag.y = event.clientY;
    if (!drag.started) {
      if (
        Math.abs(drag.x - drag.startX) < DRAG_THRESHOLD &&
        Math.abs(drag.y - drag.startY) < DRAG_THRESHOLD
      ) {
        return;
      }
      drag.started = true;
      beginDrag();
    }
    event.preventDefault();
    moveGhost();
    updateTarget(drag.x, drag.y);
    updateAutoScroll(drag.x, drag.y);
  }

  function onPointerUp(event) {
    if (!drag || event.pointerId !== drag.pointerId) return;
    if (!drag.started) {
      finishDrag();
      return;
    }
    event.preventDefault();
    drag.x = event.clientX;
    drag.y = event.clientY;
    dropAt(drag.x, drag.y);
    finishDrag();
    suppressClick = true;
    window.setTimeout(function () {
      suppressClick = false;
    }, 0);
  }

  function onPointerCancel(event) {
    if (!drag || event.pointerId !== drag.pointerId) return;
    if (drag.started) cancelDrag();
    else finishDrag();
  }

  /* -------------------------------------------------------------- wiring */

  function bind() {
    dom.newButton.addEventListener("click", function () {
      post({ op: "new-task" });
    });
    dom.emptyAction.addEventListener("click", function () {
      post({ op: "new-task" });
    });
    dom.filter.addEventListener("input", function () {
      state.filter = dom.filter.value;
      renderColumns();
    });
    dom.refreshButton.addEventListener("click", function () {
      post({ op: "state" });
    });
    dom.syncButton.addEventListener("click", function () {
      if (dom.syncButton.disabled) return;
      if (!state.sync.connected) {
        post({ op: "connect" });
        return;
      }
      if (!state.sync.repo && state.sync.sources.length > 1) {
        openSyncMenu();
        return;
      }
      post(state.sync.repo ? { op: "sync-now", repo: state.sync.repo } : { op: "sync-now" });
    });
    if (dom.syncSource) {
      dom.syncSource.addEventListener("click", function () {
        if (dom.syncSource.disabled) return;
        openSyncMenu();
      });
    }
    dom.syncMenu.addEventListener("keydown", function (event) {
      if (event.key === "Escape") {
        event.preventDefault();
        closeSyncMenu(true);
        return;
      }
      if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
      const tag = event.target && event.target.classList;
      if (tag && (tag.contains("sync-menu__input") || tag.contains("sync-menu__filter"))) return;
      const items = syncMenuFocusables();
      if (!items.length) return;
      event.preventDefault();
      const index = items.indexOf(document.activeElement);
      const step = event.key === "ArrowDown" ? 1 : -1;
      const next = index < 0 ? 0 : (index + step + items.length) % items.length;
      items[next].focus();
    });
    dom.clearButton.addEventListener("click", function () {
      post({ op: "clear-done" });
    });
    dom.columns.addEventListener("click", function (event) {
      if (suppressClick) {
        suppressClick = false;
        return;
      }
      const card = event.target.closest(".card");
      if (card) post({ op: "detail", id: card.dataset.id });
    });
    dom.columns.addEventListener("keydown", function (event) {
      const card = event.target.closest(".card");
      if (!card) return;
      if (event.key === "ContextMenu" || event.key === "Apps" || (event.shiftKey && event.key === "F10")) {
        event.preventDefault();
        const rect = card.getBoundingClientRect();
        openMenu(card, rect.left + 20, rect.top + 24, true);
        return;
      }
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        post({ op: "detail", id: card.dataset.id });
      }
    });

    /* The browser's own context menu is replaced only on a card; elsewhere it
     * still works (copying a title, for instance). */
    dom.columns.addEventListener("contextmenu", function (event) {
      const card = event.target.closest(".card");
      if (!card) {
        if (!dom.cardMenu.hidden) closeMenu(false);
        return;
      }
      event.preventDefault();
      openMenu(card, event.clientX, event.clientY, false);
    });

    dom.menuDetails.addEventListener("click", function () {
      chooseMenuAction("detail");
    });
    dom.menuEdit.addEventListener("click", function () {
      chooseMenuAction("edit");
    });
    dom.menuSend.addEventListener("click", function () {
      chooseMenuAction("send");
    });
    dom.menuDelete.addEventListener("click", chooseMenuDelete);

    dom.confirmCancel.addEventListener("click", function () {
      closeDeleteConfirm(true);
    });
    dom.confirmDelete.addEventListener("click", chooseConfirmDelete);
    /* A click on the dimmed board behind the panel is the safe answer too. */
    dom.confirm.addEventListener("click", function (event) {
      if (event.target === dom.confirm) closeDeleteConfirm(true);
    });
    dom.confirm.addEventListener("keydown", function (event) {
      if (event.key === "Escape") {
        event.preventDefault();
        closeDeleteConfirm(true);
        return;
      }
      if (event.key !== "Tab") return;
      const buttons = [dom.confirmCancel, dom.confirmDelete];
      const index = buttons.indexOf(document.activeElement);
      const step = event.shiftKey ? -1 : 1;
      event.preventDefault();
      const next = index < 0 ? 0 : (index + step + buttons.length) % buttons.length;
      buttons[next].focus();
    });

    /* The pop-up is the board's own: a right click on it opens nothing. */
    dom.cardMenu.addEventListener("contextmenu", function (event) {
      event.preventDefault();
    });

    dom.cardMenu.addEventListener("keydown", function (event) {
      if (event.key === "Escape") {
        event.preventDefault();
        closeMenu(true);
      } else if (event.key === "ArrowDown") {
        event.preventDefault();
        moveMenuFocus(1);
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        moveMenuFocus(-1);
      } else if (event.key === "Home") {
        event.preventDefault();
        const items = menuItems();
        if (items.length) items[0].focus();
      } else if (event.key === "End") {
        event.preventDefault();
        const items = menuItems();
        if (items.length) items[items.length - 1].focus();
      } else if (event.key === "Tab") {
        /* The menu is a small pop-up: Tab leaves it instead of walking it. */
        event.preventDefault();
        closeMenu(true);
      }
    });

    document.addEventListener(
      "pointerdown",
      function (event) {
        if (!dom.cardMenu.hidden && !event.target.closest("#card-menu")) closeMenu(false);
        if (
          !dom.syncMenu.hidden &&
          !event.target.closest("#sync-menu") &&
          !event.target.closest("#sync") &&
          !event.target.closest("#sync-source")
        ) {
          closeSyncMenu(false);
        }
      },
      true
    );
    window.addEventListener("blur", function () {
      closeMenu(false);
      closeSyncMenu(false);
      if (drag) finishDrag();
    });
    window.addEventListener("resize", function () {
      closeMenu(false);
      closeSyncMenu(false);
    });
    dom.columns.addEventListener(
      "scroll",
      function () {
        closeMenu(false);
        closeSyncMenu(false);
      },
      true
    );

    dom.columns.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    window.addEventListener("pointercancel", onPointerCancel);
    document.addEventListener("keydown", function (event) {
      if (event.key !== "Escape" || !drag || !drag.started) return;
      event.preventDefault();
      cancelDrag();
    });
  }

  /** Both the toolbar button and an empty board ask the plugin for a new task. */
  function collect() {
    dom.loading = document.getElementById("loading");
    dom.board = document.getElementById("board");
    dom.newButton = document.getElementById("new");
    dom.filter = document.getElementById("filter");
    dom.searchIcon = document.getElementById("search-icon");
    dom.counts = document.getElementById("counts");
    dom.clearButton = document.getElementById("clear");
    dom.syncButton = document.getElementById("sync");
    dom.syncSource = document.getElementById("sync-source");
    dom.syncMenu = document.getElementById("sync-menu");
    dom.refreshButton = document.getElementById("refresh");
    dom.columns = document.getElementById("columns");
    dom.empty = document.getElementById("empty");
    dom.emptyTitle = document.getElementById("empty-title");
    dom.emptyBody = document.getElementById("empty-body");
    dom.emptyAction = document.getElementById("empty-action");
    dom.dropLine = document.getElementById("drop-line");
    dom.cardMenu = document.getElementById("card-menu");
    dom.menuDetails = document.getElementById("card-menu-details");
    dom.menuDetailsText = document.getElementById("card-menu-details-text");
    dom.menuEdit = document.getElementById("card-menu-edit");
    dom.menuEditText = document.getElementById("card-menu-edit-text");
    dom.menuSend = document.getElementById("card-menu-send");
    dom.menuSendText = document.getElementById("card-menu-send-text");
    dom.menuDelete = document.getElementById("card-menu-delete");
    dom.menuDeleteText = document.getElementById("card-menu-delete-text");
    dom.confirm = document.getElementById("confirm");
    dom.confirmTitle = document.getElementById("confirm-title");
    dom.confirmBody = document.getElementById("confirm-body");
    dom.confirmCancel = document.getElementById("confirm-cancel");
    dom.confirmDelete = document.getElementById("confirm-delete");
    dom.toasts = document.getElementById("toasts");
  }

  function paintIcons() {
    document.querySelectorAll("[data-icon]").forEach(function (element) {
      element.innerHTML = icon(element.dataset.icon);
    });
    dom.searchIcon.innerHTML = icon("search");
  }

  function start() {
    collect();
    paintIcons();
    dom.board.dataset.layout = "columns";
    bind();
    applyLayout();
    if (typeof ResizeObserver === "function") {
      new ResizeObserver(applyLayout).observe(dom.board);
    } else {
      window.addEventListener("resize", applyLayout);
    }
    greet();
  }

  start();
})();
