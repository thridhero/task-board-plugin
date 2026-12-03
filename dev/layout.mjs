/*
 * Dev tool only — not part of the package.
 *
 * Prints where the dialog's (or the board's) parts actually sit, in pixels: the
 * box of every meaningful element and what is under the mouse down a vertical
 * line. Use it when a screenshot says too little.
 *
 *   node dev/layout.mjs <port> [width] [height]
 */
const port = process.argv[2] || "9222";
const width = Number(process.argv[3] || 0);
const height = Number(process.argv[4] || 0);

const expression = `(() => {
  const box = (element) => {
    if (!element) return null;
    const r = element.getBoundingClientRect();
    return Math.round(r.top) + ".." + Math.round(r.bottom) + "  x " + Math.round(r.left) + ".." + Math.round(r.right);
  };
  const pick = (selector) => box(document.querySelector(selector));
  const at = (x, y) => {
    const element = document.elementFromPoint(x, y);
    return element ? (element.id || element.className || element.tagName) : null;
  };
  const column = [];
  for (let y = 0; y < document.documentElement.clientHeight; y += 10) column.push(y + ": " + at(24, y));
  const board = document.getElementById("board");
  return JSON.stringify({
    page: board ? "board" : "detail",
    viewport: document.documentElement.clientWidth + "x" + document.documentElement.clientHeight,
    parts: {
      board: box(board),
      toolbar: pick(".toolbar"),
      columns: pick("#columns"),
      column: pick(".column"),
      card: pick(".card"),
      detail: pick(".detail"),
      detailBody: pick(".detail__body"),
      detailFoot: pick(".detail__foot"),
      titleLabel: pick("#label-title"),
      titleInput: pick("#field-title"),
      detailsLabel: pick("#label-details"),
      modes: pick(".modes"),
      markdown: pick("#details-view"),
      textarea: pick("#field-details"),
      status: pick("#field-status"),
      time: pick("#field-time"),
      meta: pick("#detail-meta"),
      primary: pick("#detail-primary"),
      deleteButton: pick("#detail-delete"),
      toasts: pick("#toasts")
    },
    vertical: column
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
  if (width && height) {
    await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
  }
  await new Promise((resolve) => setTimeout(resolve, 1200));
  const evaluation = await send("Runtime.evaluate", { expression, returnByValue: true });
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
