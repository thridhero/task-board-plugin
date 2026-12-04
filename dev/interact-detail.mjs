/*
 * Dev tool only — not part of the package.
 *
 * Drives the dialog's page (`detail.html`) in a real browser and reports what it
 * sent to the plugin: an autosaved edit, a ticked checkbox, a link, an `@` file
 * completion, a paste, a send, a deletion, and — on `?new=1` — the creation of a
 * task.
 *
 *   node dev/interact-detail.mjs <port>
 */
const port = process.argv[2] || "9222";

const expression = `(async () => {
  const sent = [];
  const original = window.openidea.postMessage;
  window.openidea.postMessage = (text) => {
    try { sent.push(JSON.parse(text)); } catch (error) { sent.push({ unreadable: text }); }
    original(text);
  };
  const q = (id) => document.getElementById(id);
  const report = {};
  const step = (name, value) => { report[name] = value; };
  const tick = () => new Promise((resolve) => setTimeout(resolve, 80));

  step("form", {
    title: q("field-title").value,
    status: q("field-status").value,
    time: q("field-time").value,
    primary: q("detail-primary").textContent,
    delete: q("detail-delete").textContent,
    meta: q("detail-meta").textContent,
    previewing: !q("details-view").hidden,
    blocks: {
      headings: q("details-view").querySelectorAll("h1, h2, h3, h4").length,
      strong: q("details-view").querySelectorAll("strong").length,
      code: q("details-view").querySelectorAll("code").length,
      checks: q("details-view").querySelectorAll(".md-check").length,
      links: q("details-view").querySelectorAll("a").length,
      quote: q("details-view").querySelectorAll("blockquote").length
    }
  });

  const isNew = !q("field-title").value;

  // A paste from the clipboard: the page shrinks the bitmap, asks the plugin to
  // keep it, and inserts the reference it gets back.
  async function pasteScreenshot() {
    const canvas = document.createElement("canvas");
    canvas.width = 120;
    canvas.height = 80;
    const context = canvas.getContext("2d");
    context.fillStyle = "#e5e7eb";
    context.fillRect(0, 0, 120, 80);
    context.fillStyle = "#35374b";
    context.fillRect(10, 10, 100, 14);
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
    const file = new File([blob], "shot.png", { type: "image/png" });
    const board = new DataTransfer();
    board.items.add(file);
    const wasPreview = !q("details-view").hidden;
    q("field-details").dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: board }));
    for (let attempt = 0; attempt < 20 && !sent.some((message) => message.op === "image-added" || message.op === "paste-image"); attempt += 1) {
      await tick();
    }
    await tick();
    await tick();
    const matches = q("field-details").value.match(/!\\[[^\\]]*\\]\\(open-task:[^)]+\\)/g) || [];
    const reference = matches.length ? matches[matches.length - 1] : "";
    return {
      posted: sent.filter((message) => message.op === "paste-image").length,
      payload: (sent.find((message) => message.op === "paste-image") || {}).dataUrl ? String(sent.find((message) => message.op === "paste-image").dataUrl).slice(0, 22) : null,
      reference: reference,
      images: q("details-view").querySelectorAll(".md-image").length,
      previewedAgain: wasPreview ? !q("details-view").hidden : null,
      toasts: [...document.querySelectorAll(".toast")].map((toast) => toast.textContent)
    };
  }

  if (isNew) {
    // New form: type a title and create it; the stub answers with "created".
    q("field-title").value = "对话框里新建的任务";
    q("field-details").value = "- [ ] 第一件事\\n- [x] 第二件事";
    q("detail-primary").click();
    await tick();
    step("create", {
      posted: sent.filter((message) => message.op === "create").map((message) => message.title),
      primaryAfter: q("detail-primary").textContent,
      deleteAfter: q("detail-delete").textContent,
      previewing: !q("details-view").hidden,
      checks: q("details-view").querySelectorAll(".md-check").length,
      metaAfter: q("detail-meta").textContent
    });
  } else {
    // An existing task: status change autosaves, a checkbox ticks back into the
    // source, a link goes out as an open-url, Escape flushes a pending edit.
    q("field-status").value = "done";
    q("field-status").dispatchEvent(new Event("change"));
    await tick();
    step("statusChange", {
      updates: sent.filter((message) => message.op === "update" && message.status === "done").length,
      metaAfter: q("detail-meta").textContent
    });

    const box = q("details-view").querySelector(".md-check");
    if (box) box.click();
    await tick();
    step("checkbox", {
      checkedNow: q("details-view").querySelector(".md-check").dataset.checked,
      source: q("field-details").value.split("\\n")[Number(box.dataset.line)],
      updates: sent.filter((message) => message.op === "update").length
    });

    const link = q("details-view").querySelector("a");
    if (link) link.click();
    await tick();
    step("link", { opened: window.__opened || [] });

    // A card whose issue changed on both sides offers the two ways out.
    const conflict = q("detail-conflict");
    if (!conflict.hidden) {
      step("conflictBefore", {
        source: q("detail-source-text").textContent,
        buttons: [q("conflict-mine").textContent, q("conflict-remote").textContent]
      });
      q("conflict-remote").click();
      await tick();
      step("conflictAfter", {
        posted: sent.filter((message) => message.op === "resolve-conflict").pop() || null,
        hidden: q("detail-conflict").hidden,
        title: q("field-title").value
      });
    }

    // The details field's @: the page asks the plugin for the project's
    // files once, filters them as the query grows, and inserts the chosen path.
    async function mention() {
      q("details-edit").click();
      const field = q("field-details");
      field.value = "Look at @";
      field.setSelectionRange(field.value.length, field.value.length);
      field.dispatchEvent(new Event("input", { bubbles: true }));
      for (let attempt = 0; attempt < 20 && q("mentions").hidden; attempt += 1) await tick();
      const opened = !q("mentions").hidden;
      field.value = "Look at @detail";
      field.setSelectionRange(field.value.length, field.value.length);
      field.dispatchEvent(new Event("input", { bubbles: true }));
      await tick();
      const rows = [...q("mentions").querySelectorAll(".mention")].map((row) => row.textContent);
      field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await tick();
      const inserted = field.value;
      const closed = q("mentions").hidden;
      field.value = inserted + "@web";
      field.setSelectionRange(field.value.length, field.value.length);
      field.dispatchEvent(new Event("input", { bubbles: true }));
      await tick();
      const reopened = !q("mentions").hidden;
      field.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      return {
        asked: sent.filter((message) => message.op === "files").length,
        opened: opened,
        rows: rows,
        inserted: inserted,
        closed: closed,
        reopened: reopened,
        dismissed: q("mentions").hidden
      };
    }
    step("mention", await mention());

    step("paste", await pasteScreenshot());
    q("details-edit").click();
    q("field-details").value = q("field-details").value + "\\n\\n追加一行";
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await tick();
    step("escapeFlush", { updates: sent.filter((message) => message.op === "update").length });

    q("detail-primary").click();
    await tick();
    step("send", {
      posted: sent.filter((message) => message.op === "send").length,
      metaAfter: q("detail-meta").textContent
    });

    q("detail-delete").click();
    step("deleteArmed", { label: q("detail-delete").textContent });
    q("detail-delete").click();
    await tick();
    step("delete", { posted: sent.filter((message) => message.op === "delete").length, closed: !!window.__closed });
  }

  return JSON.stringify(report);
})()`;

async function main() {
  const response = await fetch("http://127.0.0.1:" + port + "/json/list");
  const targets = await response.json();
  const page =
    targets.find((target) => target.type === "page" && /(index|detail)\.html/.test(target.url)) ||
    targets.find((target) => target.type === "page");
  if (!page) throw new Error("no page target on the DevTools port");

  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });

  let next = 1;
  const pending = new Map();
  socket.onmessage = (event) => {
    const message = JSON.parse(event.data);
    if (message.id && pending.has(message.id)) {
      pending.get(message.id)(message);
      pending.delete(message.id);
    }
  };
  const send = (method, params) =>
    new Promise((resolve) => {
      const id = next++;
      pending.set(id, resolve);
      socket.send(JSON.stringify({ id: id, method: method, params: params || {} }));
    });

  await new Promise((resolve) => setTimeout(resolve, 2000));
  const diag = await send("Runtime.evaluate", {
    expression: `JSON.stringify({ href: location.href, ready: document.readyState, bridge: typeof window.openidea, dialog: !!(window.openidea && window.openidea.dialog) })`,
    returnByValue: true
  });
  console.error("page: " + diag.result.result.value);
  const evaluation = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (evaluation.result.exceptionDetails) throw new Error(JSON.stringify(evaluation.result.exceptionDetails));
  console.log(JSON.stringify(JSON.parse(evaluation.result.result.value), null, 2));
  socket.close();
}

main().then(
  () => process.exit(0),
  (error) => {
    console.error(String(error));
    process.exit(1);
  }
);

