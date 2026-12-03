/*
 * Dev tool only — not part of the package.
 *
 * Measures either page in a real browser through the DevTools protocol, for
 * reviewers (and for a model) that cannot look at a screenshot: layout sizes,
 * what overflowed, the strings that ended up on screen and the colours the
 * theme produced.
 *
 *   node dev/probe.mjs <port> [width] [height] [screenshotPath] [menu]
 *
 * `scripts/probe.ps1` starts the browser and runs this against it; `<menu>`
 * opens the first card's context menu before measuring, so its pop-up can be
 * checked and captured too.
 */
import { writeFileSync } from "node:fs";

const port = process.argv[2] || "9222";
const viewportWidth = Number(process.argv[3] || 0);
const viewportHeight = Number(process.argv[4] || 0);
const screenshotPath = process.argv[5] || "";
const withMenu = process.argv[6] === "menu";

const expression = `(() => {
  const round = (n) => Math.round(n);
  const rect = (el) => (el ? round(el.getBoundingClientRect().width) + "x" + round(el.getBoundingClientRect().height) : null);
  const color = (el, prop) => (el ? getComputedStyle(el)[prop] : null);
  const text = (id) => { const el = document.getElementById(id); return el ? el.textContent : null; };
  const value = (id) => { const el = document.getElementById(id); return el ? el.value : null; };
  const boardEl = document.getElementById("board");
  const cards = [...document.querySelectorAll(".card")];
  const columns = [...document.querySelectorAll(".column")];
  const toolbar = document.querySelector(".toolbar");
  const card = cards[0];
  const isBoard = Boolean(boardEl);
  const view = document.getElementById("details-view");
  return JSON.stringify({
    page: isBoard ? "board" : "detail",
    locale: document.documentElement.lang,
    viewport: document.documentElement.clientWidth + "x" + document.documentElement.clientHeight,
    layout: boardEl ? boardEl.dataset.layout : null,
    toolbar: rect(toolbar),
    toolbarChildren: toolbar ? [...toolbar.children].map((el) => ({ cls: el.className, rect: rect(el), text: (el.textContent || "").trim().slice(0, 24) })) : [],
    toolbarOverflow: toolbar ? toolbar.scrollWidth > toolbar.clientWidth + 1 : false,
    colors: {
      page: color(document.body, "backgroundColor"),
      text: color(document.body, "color"),
      card: color(card, "backgroundColor"),
      border: color(card, "borderTopColor"),
      accent: color(document.getElementById("new") || document.getElementById("detail-primary"), "backgroundColor")
    },
    columns: columns.map((c) => ({
      status: c.dataset.status,
      title: c.querySelector(".column__title") ? c.querySelector(".column__title").textContent : null,
      count: c.querySelector(".column__count") ? c.querySelector(".column__count").textContent : null,
      rect: rect(c)
    })),
    card: card ? {
      rect: rect(card),
      title: card.querySelector(".card__title").textContent,
      meta: card.querySelector(".card__meta") ? card.querySelector(".card__meta").textContent : null,
      rail: color(card.querySelector(".card__rail"), "backgroundColor"),
      overflowsX: card.scrollWidth > card.clientWidth + 1
    } : null,
    counts: text("counts"),
    menu: boardEl
      ? (() => {
          const el = document.getElementById("card-menu");
          if (!el || el.hidden) return { open: false };
          const box = el.getBoundingClientRect();
          return {
            open: true,
            rect: rect(el),
            items: [...el.querySelectorAll(".card-menu__item")].map((item) => item.textContent.trim()),
            focused: document.activeElement ? document.activeElement.textContent.trim() : null,
            insideViewport:
              box.left >= 0 &&
              box.top >= 0 &&
              box.right <= document.documentElement.clientWidth + 1 &&
              box.bottom <= document.documentElement.clientHeight + 1
          };
        })()
      : null,
    empty: document.getElementById("empty") ? !document.getElementById("empty").hidden : null,
    toasts: [...document.querySelectorAll(".toast")].map((t) => t.textContent),
    overflow: {
      body: document.body.scrollWidth > document.documentElement.clientWidth + 1,
      lists: [...document.querySelectorAll(".cards")].filter((l) => l.scrollWidth > l.clientWidth + 1).length,
      clampedTitles: cards.filter((c) => { const t = c.querySelector(".card__title"); return t && t.scrollHeight > t.clientHeight + 1; }).length
    },
    detail: isBoard ? null : {
      title: value("field-title"),
      status: value("field-status"),
      time: value("field-time"),
      primary: text("detail-primary"),
      delete: text("detail-delete"),
      meta: text("detail-meta"),
      source: text("detail-source-text"),
      conflict: (() => {
        const block = document.getElementById("detail-conflict");
        if (!block || block.hidden) return null;
        return { text: text("conflict-text"), buttons: [text("conflict-mine"), text("conflict-remote")] };
      })(),
      previewing: view ? !view.hidden : null,
      editing: document.getElementById("field-details") ? !document.getElementById("field-details").hidden : null,
      blocks: view ? {
        headings: view.querySelectorAll("h1, h2, h3, h4").length,
        strong: view.querySelectorAll("strong").length,
        code: view.querySelectorAll("code").length,
        checks: view.querySelectorAll(".md-check").length,
        links: view.querySelectorAll("a").length,
        quote: view.querySelectorAll("blockquote").length,
        pre: view.querySelectorAll("pre").length,
        images: view.querySelectorAll(".md-image").length,
        missing: view.querySelectorAll(".md-image-missing").length
      } : null,
      fits: (() => { const body = document.querySelector(".detail"); return body ? body.scrollHeight <= document.documentElement.clientHeight + 1 : null; })()
    }
  });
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

  if (viewportWidth && viewportHeight) {
    // Headless windows clamp their width, so the tool window's real sizes are
    // emulated instead of asked for on the command line.
    await send("Emulation.setDeviceMetricsOverride", {
      width: viewportWidth,
      height: viewportHeight,
      deviceScaleFactor: 1,
      mobile: false
    });
    await new Promise((resolve) => setTimeout(resolve, 600));
  }
  await new Promise((resolve) => setTimeout(resolve, 2500));
  if (withMenu) {
    // The board's menu is opened exactly as a right click does it, so the
    // measurement (and the screenshot) shows the real pop-up, not a mock.
    const opened = await send("Runtime.evaluate", {
      expression: `(() => {
        const card = document.querySelector(".card");
        if (!card) return { open: false };
        const box = card.getBoundingClientRect();
        const event = new MouseEvent("contextmenu", {
          bubbles: true,
          cancelable: true,
          clientX: Math.round(box.left + 24),
          clientY: Math.round(box.top + 24)
        });
        card.dispatchEvent(event);
        return { prevented: event.defaultPrevented, open: !document.getElementById("card-menu").hidden };
      })()`,
      returnByValue: true
    });
    if (opened.result.exceptionDetails) throw new Error(JSON.stringify(opened.result.exceptionDetails));
    await new Promise((resolve) => setTimeout(resolve, 300));
  }
  const evaluation = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (evaluation.result.exceptionDetails) throw new Error(JSON.stringify(evaluation.result.exceptionDetails));
  const measured = JSON.parse(evaluation.result.result.value);
  measured.url = page.url;
  console.log(JSON.stringify(measured, null, 2));

  if (screenshotPath) {
    // Captured after the emulated viewport is in place, so a 380 px tool
    // window is a 380 px picture (a headless window clamps its width).
    const shot = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(screenshotPath, Buffer.from(shot.result.data, "base64"));
  }
  socket.close();
}

main().then(
  () => process.exit(0),
  (error) => {
    console.error(String(error));
    process.exit(1);
  }
);

