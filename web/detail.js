/*
 * Task Details — the page of the plugin's dialog (API 1.18).
 *
 * The platform puts it in a modal, resizable window with its own title bar,
 * Escape and a close button, so this page is only the form: title, Markdown
 * details, status, execution time and the two actions. It talks to the plugin
 * like any web view: one JSON object per message, no IDE API beyond
 * `openidea.dialog.close()`.
 */
(function () {
  "use strict";

  const ICONS = {
    send: '<path d="M21 3L10.7 13.3"/><path d="M21 3l-6.6 18-3.7-7.7L3 9.6 21 3z"/>',
    trash: '<path d="M4 7h16M9.5 7V4.5h5V7M6.5 7l1 13h9l1-13"/><path d="M10 10.5v6M14 10.5v6"/>'
  };
  const STATUS_LABEL = { todo: "ui.status.todo", doing: "ui.status.doing", done: "ui.status.done" };
  const TOAST_MS = 2600;
  /* Mirrors the plugin's limits: it counts again on its side and answers with
   * an error toast if a page is ever more generous. */
  const MAX_SHOTS = 4;
  const MAX_IMAGE_BYTES = 300 * 1024;
  const MAX_EDGE = 1600;

  const state = {
    locale: "en",
    strings: {},
    task: null,
    mode: "new",
    /* `view` opens the rendered details; `edit` (a card menu entry, or a new
     * form) opens the fields ready for typing. */
    intent: "view",
    detailsMode: "edit",
    images: {},
    afterPaste: false,
    /* The project this form belongs to; `null` until its init arrives. */
    scope: null,
    ready: false
  };

  const dom = {};
  let deleteTimer = 0;

  /* A dialog page belongs to the window that opened it: accept only the init
   * addressed to it, and only messages for that project's scope. */
  const helloNonce = Math.random().toString(36).slice(2) + "-" + Date.now().toString(36);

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

  function pad(value) {
    return String(value).padStart(2, "0");
  }

  /* -------------------------------------------------------------- bridge */

  function post(message) {
    if (!window.openidea) return;
    window.openidea.postMessage(JSON.stringify(message));
  }

  function closeDialog() {
    if (window.openidea && window.openidea.dialog) window.openidea.dialog.close();
  }

  function greet() {
    if (!window.openidea) return;
    window.openidea.onMessage(onMessage);
    post({ op: "ready", nonce: helloNonce });
  }

  function onMessage(text) {
    let message;
    try {
      message = JSON.parse(text);
    } catch (error) {
      return;
    }
    if (!message || typeof message.op !== "string") return;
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
        state.task = message.task && typeof message.task === "object" ? message.task : null;
        state.mode = state.task ? "task" : "new";
        state.intent = message.intent === "edit" ? "edit" : "view";
        state.detailsMode =
          state.task && state.intent !== "edit" && (state.task.details || "").trim() ? "preview" : "edit";
        state.images = {};
        if (window.TaskMarkdown) window.TaskMarkdown.setImages({}, t("ui.details.imageMissing"));
        dom.loading.hidden = true;
        applyStrings();
        fill();
        break;
      case "image":
        state.images[message.ref] = message.dataUrl;
        if (window.TaskMarkdown) window.TaskMarkdown.addImage(message.ref, message.dataUrl);
        if (!dom.detailsView.hidden) applyDetailsMode();
        break;
      case "image-added":
        state.images[message.ref] = message.dataUrl;
        if (window.TaskMarkdown) window.TaskMarkdown.addImage(message.ref, message.dataUrl);
        insertReference(message.ref);
        break;
      case "task":
        state.task = message.task && typeof message.task === "object" ? message.task : state.task;
        state.mode = "task";
        applyMode();
        renderMeta();
        break;      case "created":
        state.task = message.task && typeof message.task === "object" ? message.task : state.task;
        state.mode = "task";
        applyStrings();
        applyMode();
        renderMeta();
        dom.fieldTitle.focus();
        break;
      case "deleted":
        closeDialog();
        break;
      case "toast":
        toast(message.message, message.level);
        break;
    }
  }

  /* ------------------------------------------------------------- strings */

  function applyStrings() {
    dom.labelTitle.textContent = t("ui.panel.titleLabel");
    dom.labelDetails.textContent = t("ui.panel.detailsLabel");
    dom.labelStatus.textContent = t("ui.panel.statusLabel");
    dom.labelTime.textContent = t("ui.panel.timeLabel");
    dom.fieldTitle.placeholder = t("ui.panel.placeholderTitle");
    dom.fieldDetails.placeholder = t("ui.panel.placeholderDetails");
    dom.timeHint.textContent = t("ui.panel.timeHint");
    dom.timeClear.textContent = t("ui.panel.noTime");
    dom.auto.textContent = t("ui.panel.autosave");
    dom.detailsEdit.textContent = t("ui.panel.edit");
    dom.detailsPreview.textContent = t("ui.panel.preview");
    dom.detailsHint.textContent = t("ui.panel.pasteHint");
    Object.keys(STATUS_LABEL).forEach(function (status) {
      const option = dom.fieldStatus.querySelector('option[value="' + status + '"]');
      if (option) option.textContent = t(STATUS_LABEL[status]);
    });
    applyMode();
    applyDetailsMode();
  }

  /* ---------------------------------------------------------------- form */

  function fill() {
    const task = state.task;
    dom.fieldTitle.value = task ? task.title : "";
    dom.fieldDetails.value = task ? task.details || "" : "";
    dom.fieldStatus.value = task ? task.status : "todo";
    dom.fieldTime.value = task && task.executeAt ? toLocalInput(task.executeAt) : "";
    dom.timeClear.hidden = !(task && task.executeAt);
    dom.deleteButton.dataset.arm = "false";
    applyMode();
    applyDetailsMode();
    renderMeta();
    dom.fieldTitle.focus();
    if (document.activeElement === dom.fieldTitle) {
      const end = dom.fieldTitle.value.length;
      try {
        dom.fieldTitle.setSelectionRange(end, end);
      } catch (error) {
        // A field that cannot select is still usable.
      }
    }
  }

  function applyMode() {
    const taskMode = state.mode === "task";
    const armed = dom.deleteButton.dataset.arm === "true";
    dom.deleteButton.classList.toggle("button--danger", taskMode);
    dom.deleteButton.classList.toggle("button--quiet", !taskMode);
    dom.deleteButton.textContent = taskMode
      ? armed
        ? t("ui.panel.deleteConfirm")
        : t("ui.panel.delete")
      : t("ui.cancel");
    dom.primary.innerHTML = taskMode
      ? icon("send") + "<span>" + t("ui.panel.send") + "</span>"
      : "<span>" + t("ui.new") + "</span>";
    dom.primary.title = taskMode ? t("ui.panel.send") : t("ui.new");
  }

  function applyDetailsMode() {
    const preview = state.detailsMode === "preview";
    dom.fieldDetails.hidden = preview;
    dom.detailsView.hidden = !preview;
    dom.detailsEdit.classList.toggle("is-active", !preview);
    dom.detailsPreview.classList.toggle("is-active", preview);
    dom.detailsEdit.setAttribute("aria-pressed", String(!preview));
    dom.detailsPreview.setAttribute("aria-pressed", String(preview));
    if (!preview) return;
    const body = window.TaskMarkdown ? window.TaskMarkdown.render(dom.fieldDetails.value) : "";
    if (body) {
      dom.detailsView.dataset.empty = "false";
      dom.detailsView.innerHTML = body;
    } else {
      dom.detailsView.dataset.empty = "true";
      dom.detailsView.textContent = t("ui.panel.noDetails");
    }
  }

  function setDetailsMode(mode) {
    if (mode === "preview" && state.detailsMode === "edit") autosave();
    state.detailsMode = mode;
    applyDetailsMode();
    if (mode === "edit") dom.fieldDetails.focus();
  }

  function renderMeta() {
    const task = state.task;
    const parts = [];
    if (task && task.createdAt) parts.push(t("ui.panel.created") + " " + formatStamp(task.createdAt));
    if (task && task.sentAt) parts.push(t("ui.panel.sent") + " " + formatStamp(task.sentAt));
    dom.meta.textContent = parts.join(" · ");
    renderSource(task);
  }

  /** Where the card came from, and the two buttons that settle a conflict. */
  function renderSource(task) {
    const external = task && task.external ? task.external : null;
    if (!external) {
      dom.source.hidden = true;
      dom.conflict.hidden = true;
      return;
    }
    dom.source.hidden = false;
    const where = t("ui.sync.from") + " " + external.repo + "#" + external.number;
    dom.sourceText.textContent = external.detached ? where + " · " + t("ui.sync.detached") : where;
    dom.sourceOpen.textContent = external.repo + "#" + external.number;
    dom.sourceOpen.hidden = !external.url;

    dom.conflict.hidden = !external.conflict;
    if (external.conflict) {
      dom.conflictText.textContent = t("ui.sync.conflict");
      dom.conflictMine.textContent = t("ui.sync.keepMine");
      dom.conflictRemote.textContent = t("ui.sync.takeRemote");
    }
  }

  function formatStamp(ms) {
    const at = new Date(ms);
    const date = timeFormat({ year: "numeric", month: "short", day: "numeric" }).format(at);
    const time = timeFormat({ hour: "2-digit", minute: "2-digit", hour12: false }).format(at);
    return date + " " + time;
  }

  function toEpoch(value) {
    if (!value) return null;
    const at = new Date(value).getTime();
    return Number.isFinite(at) ? at : null;
  }

  function toLocalInput(ms) {
    const at = new Date(ms);
    return (
      at.getFullYear() + "-" + pad(at.getMonth() + 1) + "-" + pad(at.getDate()) +
      "T" + pad(at.getHours()) + ":" + pad(at.getMinutes())
    );
  }

  function fields() {
    return {
      title: dom.fieldTitle.value,
      details: dom.fieldDetails.value,
      status: dom.fieldStatus.value,
      executeAt: toEpoch(dom.fieldTime.value)
    };
  }

  function autosave() {
    if (state.mode !== "task" || !state.task) return;
    const next = fields();
    if (!next.title.trim()) {
      dom.fieldTitle.value = state.task.title;
      toast(t("ui.toast.titleRequired"), "error");
      return;
    }
    const same =
      next.title === state.task.title &&
      next.details === (state.task.details || "") &&
      next.status === state.task.status &&
      next.executeAt === (state.task.executeAt || null);
    if (same) return;
    post({
      op: "update",
      id: state.task.id,
      title: next.title,
      details: next.details,
      status: next.status,
      executeAt: next.executeAt
    });
  }

  function primaryAction() {
    if (state.mode === "new") {
      const next = fields();
      if (!next.title.trim()) {
        toast(t("ui.toast.titleRequired"), "error");
        dom.fieldTitle.focus();
        return;
      }
      post({ op: "create", title: next.title, details: next.details, status: next.status, executeAt: next.executeAt });
      return;
    }
    if (state.task) post({ op: "send", id: state.task.id });
  }

  function requestDelete() {
    if (state.mode === "new" || !state.task) {
      closeDialog();
      return;
    }
    if (dom.deleteButton.dataset.arm === "true") {
      const id = state.task.id;
      disarmDelete();
      post({ op: "delete", id: id });
      return;
    }
    dom.deleteButton.dataset.arm = "true";
    applyMode();
    deleteTimer = window.setTimeout(disarmDelete, 3000);
  }

  function disarmDelete() {
    if (deleteTimer) window.clearTimeout(deleteTimer);
    deleteTimer = 0;
    dom.deleteButton.dataset.arm = "false";
    applyMode();
  }

  function clearTime() {
    dom.fieldTime.value = "";
    dom.timeClear.hidden = true;
    autosave();
  }

  function toggleCheckbox(line) {
    if (!window.TaskMarkdown) return;
    const text = window.TaskMarkdown.toggle(dom.fieldDetails.value, Number(line));
    if (text === dom.fieldDetails.value) return;
    dom.fieldDetails.value = text;
    autosave();
    applyDetailsMode();
  }

  /** The conflict's two ways out: keep the local text, or take GitHub's. */
  function settleConflict(take) {
    if (!state.task) return;
    // A field being typed in is saved first, so "keep mine" keeps all of it.
    autosave();
    post({ op: "resolve-conflict", id: state.task.id, take: take });
  }

  /* ------------------------------------------------------------ screenshots */

  /** Ctrl+V with a bitmap: shrink it to a sane size, then hand it to the plugin,
   *  which stores it and answers with the reference to insert. */
  function onPaste(event) {
    const board = event.clipboardData;
    if (!board) return;
    let file = null;
    for (const item of board.items || []) {
      if (item.kind === "file" && /^image\//.test(item.type)) {
        file = item.getAsFile();
        break;
      }
    }
    if (!file) return;
    event.preventDefault();
    if (state.detailsMode === "preview") {
      // The form goes back to the preview once the reference is in place.
      state.afterPaste = true;
      setDetailsMode("edit");
    }
    const held = window.TaskMarkdown ? window.TaskMarkdown.countImages(dom.fieldDetails.value) : 0;
    if (held >= MAX_SHOTS) {
      toast(fmt("ui.toast.imageTooMany", { n: MAX_SHOTS }), "error");
      return;
    }
    encodeFile(file).then(function (dataUrl) {
      if (!dataUrl) {
        toast(t("ui.toast.imageFailed"), "error");
        return;
      }
      post({ op: "paste-image", dataUrl: dataUrl });
    });
  }

  function encodeFile(file) {
    return new Promise(function (resolve) {
      const url = URL.createObjectURL(file);
      const image = new Image();
      image.onload = function () {
        URL.revokeObjectURL(url);
        let scale = Math.min(1, MAX_EDGE / Math.max(image.naturalWidth, image.naturalHeight));
        for (let attempt = 0; attempt < 6; attempt += 1) {
          const width = Math.max(1, Math.round(image.naturalWidth * scale));
          const height = Math.max(1, Math.round(image.naturalHeight * scale));
          const dataUrl = drawToDataUrl(image, width, height);
          if (!dataUrl) break;
          if (approximateBytes(dataUrl) <= MAX_IMAGE_BYTES) {
            resolve(dataUrl);
            return;
          }
          scale *= 0.72;
          if (width < 240 || height < 160) break;
        }
        resolve(null);
      };
      image.onerror = function () {
        URL.revokeObjectURL(url);
        resolve(null);
      };
      image.src = url;
    });
  }

  function drawToDataUrl(image, width, height) {
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d");
    if (!context) return null;
    // Screenshots rarely carry transparency; white keeps any it has readable.
    context.fillStyle = "#ffffff";
    context.fillRect(0, 0, width, height);
    context.drawImage(image, 0, 0, width, height);
    try {
      return canvas.toDataURL("image/png");
    } catch (error) {
      return null;
    }
  }

  function approximateBytes(dataUrl) {
    const comma = dataUrl.indexOf(",");
    return Math.round((dataUrl.length - comma - 1) * 0.75);
  }

  /** Puts the reference where the caret is, on its own line, and saves it. */
  function insertReference(reference) {
    const alt = t("ui.details.imageAlt");
    const snippet = "![" + alt + "](" + reference + ")";
    const text = dom.fieldDetails.value;
    let at = dom.fieldDetails.selectionStart;
    if (typeof at !== "number" || at < 0) at = text.length;
    const before = text.slice(0, at);
    const after = text.slice(at);
    const lead = before === "" || before.endsWith("\n") ? "" : "\n";
    dom.fieldDetails.value = before + lead + snippet + "\n" + after;
    const caret = (before + lead + snippet).length;
    try {
      dom.fieldDetails.setSelectionRange(caret, caret);
    } catch (error) {
      // A field that cannot select is still usable.
    }
    if (state.afterPaste) {
      state.afterPaste = false;
      setDetailsMode("preview");
    } else {
      autosave();
      applyDetailsMode();
      dom.fieldDetails.focus();
    }
    toast(t("ui.toast.imageInserted"), "info");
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

  /* -------------------------------------------------------------- wiring */

  function bind() {
    dom.primary.addEventListener("click", primaryAction);
    dom.deleteButton.addEventListener("click", requestDelete);
    dom.timeClear.addEventListener("click", clearTime);
    dom.detailsEdit.addEventListener("click", function () {
      setDetailsMode("edit");
    });
    dom.detailsPreview.addEventListener("click", function () {
      setDetailsMode("preview");
    });
    dom.detailsView.addEventListener("click", function (event) {
      const check = event.target.closest(".md-check");
      if (check) {
        event.preventDefault();
        toggleCheckbox(check.dataset.line);
        return;
      }
      const link = event.target.closest("a");
      if (link) {
        event.preventDefault();
        post({ op: "open-url", url: link.getAttribute("href") || "" });
        return;
      }
      setDetailsMode("edit");
    });
    dom.detailsView.addEventListener("keydown", function (event) {
      const check = event.target.closest(".md-check");
      if (!check) return;
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        toggleCheckbox(check.dataset.line);
      }
    });
    dom.sourceOpen.addEventListener("click", function () {
      const task = state.task;
      if (task && task.external && task.external.url) {
        post({ op: "open-url", url: task.external.url });
      }
    });
    dom.conflictMine.addEventListener("click", function () {
      settleConflict("local");
    });
    dom.conflictRemote.addEventListener("click", function () {
      settleConflict("remote");
    });
    dom.fieldTitle.addEventListener("blur", autosave);
    dom.fieldDetails.addEventListener("blur", autosave);
    dom.fieldDetails.addEventListener("paste", onPaste);
    dom.fieldStatus.addEventListener("change", autosave);
    dom.fieldTime.addEventListener("change", autosave);
    // The platform closes the dialog on Escape; save the field being typed in first.
    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape") autosave();
    });
    window.addEventListener("pagehide", autosave);
  }

  function collect() {
    dom.loading = document.getElementById("loading");
    dom.labelTitle = document.getElementById("label-title");
    dom.labelDetails = document.getElementById("label-details");
    dom.labelStatus = document.getElementById("label-status");
    dom.labelTime = document.getElementById("label-time");
    dom.fieldTitle = document.getElementById("field-title");    dom.fieldDetails = document.getElementById("field-details");
    dom.detailsView = document.getElementById("details-view");
    dom.detailsEdit = document.getElementById("details-edit");
    dom.detailsPreview = document.getElementById("details-preview");
    dom.detailsHint = document.getElementById("details-hint");
    dom.fieldStatus = document.getElementById("field-status");
    dom.fieldTime = document.getElementById("field-time");
    dom.timeHint = document.getElementById("time-hint");
    dom.timeClear = document.getElementById("time-clear");
    dom.meta = document.getElementById("detail-meta");
    dom.source = document.getElementById("detail-source");
    dom.sourceText = document.getElementById("detail-source-text");
    dom.sourceOpen = document.getElementById("detail-source-open");
    dom.conflict = document.getElementById("detail-conflict");
    dom.conflictText = document.getElementById("conflict-text");
    dom.conflictMine = document.getElementById("conflict-mine");
    dom.conflictRemote = document.getElementById("conflict-remote");
    dom.deleteButton = document.getElementById("detail-delete");
    dom.auto = document.getElementById("detail-auto");
    dom.primary = document.getElementById("detail-primary");
    dom.toasts = document.getElementById("toasts");
  }

  function start() {
    collect();
    dom.fieldStatus.replaceChildren.apply(
      dom.fieldStatus,
      Object.keys(STATUS_LABEL).map(function (status) {
        const option = document.createElement("option");
        option.value = status;
        option.textContent = t(STATUS_LABEL[status]);
        return option;
      })
    );
    bind();
    greet();
  }

  start();
})();
