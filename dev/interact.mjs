/*
 * Dev tool only — not part of the package.
 *
 * Drives the board's own interactions in a real browser (`index.html`) and
 * reports what it sent to the plugin: new task, a card's dialog request, the
 * card context menu (details, edit, send to agent, delete in two clicks,
 * keyboard and edge placement), a drag between columns, the filter and
 * clear-done.
 *
 *   node dev/interact.mjs <port>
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
  const cards = () => [...document.querySelectorAll(".card")];
  const report = {};
  const step = (name, value) => { report[name] = value; };
  const tick = () => new Promise((resolve) => setTimeout(resolve, 80));
  // The page drags with pointer events; a helper to drive them like a mouse.
  const pointer = (type, target, x, y, id) =>
    target.dispatchEvent(
      new PointerEvent(type, {
        bubbles: true,
        cancelable: true,
        pointerId: id,
        pointerType: "mouse",
        isPrimary: true,
        button: type === "pointermove" ? -1 : 0,
        buttons: type === "pointerup" ? 0 : 1,
        clientX: x,
        clientY: y
      })
    );

  step("cardsAtStart", cards().length);

  // The toolbar asks the plugin for the dialog's empty form.
  q("new").click();
  await tick();
  step("newTask", { posted: sent.filter((message) => message.op === "new-task").length, stubDialog: window.__dialog || null });

  // A card asks for that task's dialog.
  const first = cards()[0];
  const firstId = first ? first.dataset.id : null;
  if (first) first.click();
  await tick();
  step("cardDetail", {
    posted: sent.filter((message) => message.op === "detail").map((message) => message.id),
    id: firstId,
    stubDialog: window.__dialog || null
  });

  // A press and release without movement is still a click: it opens the card
  // instead of starting a drag.
  const clickCard = cards()[1] || cards()[0];
  let pointerClick = null;
  if (clickCard) {
    const rect = clickCard.getBoundingClientRect();
    const x = Math.round(rect.left + rect.width / 2);
    const y = Math.round(rect.top + rect.height / 2);
    const before = sent.filter((message) => message.op === "detail").length;
    pointer("pointerdown", clickCard, x, y, 9);
    pointer("pointerup", clickCard, x, y, 9);
    clickCard.click();
    await tick();
    pointerClick = {
      posted: sent.filter((message) => message.op === "detail").length - before,
      id: clickCard.dataset.id
    };
  }
  step("cardPointerClick", pointerClick);

  // The filter narrows the columns without touching the plugin.
  q("filter").value = "插件";
  q("filter").dispatchEvent(new Event("input"));
  await tick();
  step("filter", { cards: cards().length });
  q("filter").value = "";
  q("filter").dispatchEvent(new Event("input"));
  await tick();

  // Right click on a card replaces the browser's own menu with the board's:
  // details, edit, and delete (two clicks, since the frame has no confirm()).
  const qMenu = () => q("card-menu");
  async function openCardMenu(card) {
    const rect = card.getBoundingClientRect();
    const context = new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
      clientX: Math.round(rect.left + 24),
      clientY: Math.round(rect.top + 24)
    });
    card.dispatchEvent(context);
    await tick();
    return context;
  }

  if (cards()[0]) {
    const target = cards()[0];
    const opened = await openCardMenu(target);
    const box = qMenu().getBoundingClientRect();
    step("cardMenu", {
      prevented: opened.defaultPrevented,
      open: !qMenu().hidden,
      items: [...qMenu().querySelectorAll(".card-menu__text")].map((el) => el.textContent),
      focused: document.activeElement ? document.activeElement.textContent.trim() : null,
      expanded: target.getAttribute("aria-expanded"),
      rect: [Math.round(box.left), Math.round(box.top)],
      insideViewport:
        box.left >= 0 &&
        box.top >= 0 &&
        box.right <= document.documentElement.clientWidth + 1 &&
        box.bottom <= document.documentElement.clientHeight + 1
    });

    const onMenu = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    qMenu().dispatchEvent(onMenu);
    step("cardMenuOnMenu", { prevented: onMenu.defaultPrevented });

    q("card-menu-details").click();
    await tick();
    step("cardMenuDetails", {
      posted: sent.filter((message) => message.op === "detail").map((message) => message.id),
      closed: qMenu().hidden,
      stubDialog: window.__dialog || null
    });

    await openCardMenu(target);
    q("card-menu-edit").click();
    await tick();
    step("cardMenuEdit", {
      posted: sent.filter((message) => message.op === "edit").map((message) => message.id),
      closed: qMenu().hidden,
      stubDialog: window.__dialog || null
    });

    await openCardMenu(target);
    q("card-menu-send").click();
    await tick();
    const sentCard = cards().find((item) => item.dataset.id === target.dataset.id);
    const sentMeta = sentCard ? sentCard.querySelector(".card__meta") : null;
    step("cardMenuSend", {
      posted: sent.filter((message) => message.op === "send").map((message) => message.id),
      closed: qMenu().hidden,
      markedSent: !!(sentMeta && sentMeta.textContent.indexOf("已发送") >= 0)
    });

    /* The send's state update re-rendered the columns, so this card is a new
       element from here on. */
    const targetId = target.dataset.id;
    const live = cards().find((item) => item.dataset.id === targetId) || cards()[0];

    // Outside a card the browser's menu is left alone.
    const native = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 4, clientY: 4 });
    document.querySelector(".toolbar").dispatchEvent(native);
    step("cardMenuOutside", { prevented: native.defaultPrevented, open: !qMenu().hidden });

    // Shift+F10 opens the same menu from the keyboard; Escape closes it.
    const keyboard = new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true, cancelable: true });
    live.dispatchEvent(keyboard);
    await tick();
    step("cardMenuKeyboard", {
      prevented: keyboard.defaultPrevented,
      open: !qMenu().hidden,
      focused: document.activeElement ? document.activeElement.textContent.trim() : null
    });
    document.activeElement.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })
    );
    await tick();
    step("cardMenuEscape", {
      closed: qMenu().hidden,
      focusedCard: document.activeElement ? document.activeElement.dataset.id : null,
      expanded: live.getAttribute("aria-expanded")
    });

    // Near the viewport's corner the menu flips back inside instead of spilling.
    const edge = new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
      clientX: window.innerWidth - 6,
      clientY: window.innerHeight - 6
    });
    live.dispatchEvent(edge);
    await tick();
    const edgeBox = qMenu().getBoundingClientRect();
    step("cardMenuEdge", {
      prevented: edge.defaultPrevented,
      rect: [Math.round(edgeBox.left), Math.round(edgeBox.top)],
      insideViewport:
        edgeBox.left >= 0 &&
        edgeBox.top >= 0 &&
        edgeBox.right <= document.documentElement.clientWidth + 1 &&
        edgeBox.bottom <= document.documentElement.clientHeight + 1
    });
    document.activeElement.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })
    );
    await tick();

    // Deleting asks first in a dialog of the page's own: cancel and Escape
    // keep the card, the dialog's delete removes it.
    await openCardMenu(live);
    q("card-menu-delete").click();
    await tick();
    const confirm = q("confirm");
    const asked = {
      menuClosed: qMenu().hidden,
      open: !confirm.hidden,
      title: q("confirm-title").textContent,
      body: q("confirm-body").textContent,
      focused: document.activeElement ? document.activeElement.id : null,
      posted: sent.filter((message) => message.op === "delete").length
    };
    q("confirm-cancel").click();
    await tick();
    const cancelled = {
      open: !confirm.hidden,
      posted: sent.filter((message) => message.op === "delete").length,
      focusedCard: document.activeElement ? document.activeElement.dataset.id : null
    };

    await openCardMenu(live);
    q("card-menu-delete").click();
    await tick();
    confirm.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await tick();
    const escaped = {
      open: !confirm.hidden,
      posted: sent.filter((message) => message.op === "delete").length
    };

    await openCardMenu(live);
    q("card-menu-delete").click();
    await tick();
    q("confirm-delete").click();
    await tick();
    step("cardMenuDelete", {
      asked: asked,
      cancelled: cancelled,
      escaped: escaped,
      posted: sent.filter((message) => message.op === "delete").map((message) => message.id),
      closed: confirm.hidden,
      menuClosed: qMenu().hidden,
      cards: cards().length,
      removed: !cards().some((item) => item.dataset.id === targetId)
    });
  }

  // Drag a card into the done column the way a pointer does: press, move past
  // the threshold, cross into the column, release.
  const card = cards().find((item) => item.dataset.status !== "done");
  const doneList = document.querySelector('.cards[data-status="done"]');
  const ghostPos = () => {
    const el = document.querySelector(".is-drag-ghost");
    return el ? { left: parseFloat(el.style.left), top: parseFloat(el.style.top) } : null;
  };
  let move = null;
  let ghost = null;
  if (card && doneList) {
    const from = card.getBoundingClientRect();
    const to = doneList.getBoundingClientRect();
    const startX = Math.round(from.left + from.width / 2);
    const startY = Math.round(from.top + from.height / 2);
    const endX = Math.round(to.left + to.width / 2);
    const endY = Math.round(to.top + 8);
    pointer("pointerdown", card, startX, startY, 1);
    pointer("pointermove", card, startX + 6, startY + 6, 1);
    const ghostStart = ghostPos();
    pointer("pointermove", card, endX, endY, 1);
    const ghostEnd = ghostPos();
    const overBeforeDrop = document.querySelector('.column[data-over="true"]');
    pointer("pointerup", card, endX, endY, 1);
    await tick();
    move = sent.filter((message) => message.op === "move").pop() || null;
    ghost = {
      started: !!ghostStart,
      moved: !!(ghostStart && ghostEnd && (ghostStart.left !== ghostEnd.left || ghostStart.top !== ghostEnd.top)),
      followsPointer: !!ghostEnd && Math.abs(ghostEnd.left - (endX - (startX - from.left))) < 2,
      overBeforeDrop: overBeforeDrop ? overBeforeDrop.dataset.status : null
    };
  }
  step("drag", {
    op: move ? move.op : null,
    status: move ? move.status : null,
    id: move ? move.id : null,
    before: move ? move.before : null,
    movedInDom: !!cards().find((item) => item.dataset.id === (move ? move.id : "x") && item.dataset.status === "done"),
    listOver: doneList ? doneList.dataset.over : null,
    ghost: ghost
  });

  // Reorder inside one column: the last done card is dropped above the first.
  const doneCards = () => [...document.querySelectorAll('.cards[data-status="done"] .card')];
  let reorder = null;
  if (doneList && doneCards().length >= 2) {
    const top = doneCards()[0];
    const bottom = doneCards()[doneCards().length - 1];
    const from = bottom.getBoundingClientRect();
    const target = top.getBoundingClientRect();
    const startX = Math.round(from.left + from.width / 2);
    const startY = Math.round(from.top + from.height / 2);
    const endX = Math.round(target.left + target.width / 2);
    const endY = Math.round(target.top - 1);
    pointer("pointerdown", bottom, startX, startY, 2);
    pointer("pointermove", bottom, startX + 6, startY - 6, 2);
    pointer("pointermove", bottom, endX, endY, 2);
    pointer("pointerup", bottom, endX, endY, 2);
    await tick();
    const message = sent.filter((item) => item.op === "move").pop() || null;
    reorder = {
      op: message ? message.op : null,
      status: message ? message.status : null,
      id: message ? message.id : null,
      before: message ? message.before : null,
      firstAfter: doneCards()[0] ? doneCards()[0].dataset.id : null,
      sameStatus: message ? message.status === "done" : null
    };
  }
  step("reorder", reorder);

  // Clear done goes back to the plugin.
  q("clear").click();
  await tick();
  step("clearDone", { posted: sent.filter((message) => message.op === "clear-done").length });

  // The GitHub button asks the plugin for a pull and shows what it changed.
  const sync = q("sync");
  const beforePull = cards().length;
  sync.click();
  await tick();
  step("sync", {
    hidden: sync.hidden,
    disabled: sync.disabled,
    label: sync.getAttribute("aria-label"),
    posted: sent.filter((message) => message.op === "sync-now" || message.op === "connect").map((message) => message.op),
    cardsBefore: beforePull,
    cardsAfter: cards().length,
    spinning: sync.classList.contains("is-syncing")
  });

  step("layout", document.getElementById("board").dataset.layout);
  step("escapeLeaks", sent.filter((message) => message.op === "escape").length);

  // The check-mark button beside the cloud opens the repository menu; picking
  // another checkout sends it with the next pull.
  const source = q("sync-source");
  const menu = q("sync-menu");
  step("syncSourceHidden", source.hidden);
  source.click();
  await tick();
  const rows = [...menu.querySelectorAll(".sync-menu__item")];
  step("syncSourceMenu", {
    hidden: menu.hidden,
    rows: rows.map((row) => row.dataset.repo),
    checked: rows.filter((row) => row.getAttribute("aria-current") === "true").map((row) => row.dataset.repo)
  });
  if (rows[1]) rows[1].click();
  await tick();
  step("syncSourcePick", sent.filter((message) => message.op === "sync-now" && message.repo).map((message) => message.repo));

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
    expression: `JSON.stringify({ href: location.href, ready: document.readyState, bridge: typeof window.openidea, cards: document.querySelectorAll(".card").length })`,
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

