/*
 * Dev tool only — not part of the package.
 *
 * Checks `web/markdown.js` without a browser: loads it into a stand-in window
 * and asserts what each construct produces, that markup in the input is
 * escaped, and that a checkbox can be toggled back into the source line.
 *
 *   node dev/markdown-test.mjs
 */
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const source = readFileSync(join(here, "..", "web", "markdown.js"), "utf8");

const window = {};
new Function("window", source)(window);
const { render, plain, toggle, setImages, addImage, countImages } = window.TaskMarkdown;

let failures = 0;
function check(name, actual, expected) {
  const ok = typeof expected === "function" ? expected(actual) : actual === expected;
  if (!ok) {
    failures += 1;
    console.log(`FAIL ${name}\n  got:      ${JSON.stringify(actual)}\n  expected: ${typeof expected === "function" ? expected.toString() : JSON.stringify(expected)}`);
  } else {
    console.log(`ok   ${name}`);
  }
}

const sample = [
  "### 验收标准",
  "",
  "把登录重试改成**指数退避**：",
  "",
  "- [x] 三次失败后每 30 秒重试",
  "- [ ] 补一个单测",
  "- 上限 5 次",
  "",
  "1. 先跑单测",
  "2. 再提 PR",
  "",
  "> 注意灰度开关",
  "",
  "```rust",
  "fn retry() -> u8 { 5 }",
  "```",
  "",
  "见 [设计文档](https://example.com/design)，`max_retries` 是常量。",
  "",
  "---",
  "",
  "第一行",
  "第二行"
].join("\n");

const html = render(sample);
check("heading", html.includes("<h3>验收标准</h3>"), true);
check("bold", html.includes("<strong>指数退避</strong>"), true);
check("checkbox checked", /data-checked="true"[^>]*data-line="4"/, () => html.includes('data-checked="true"') && html.includes('data-line="4"'));
check("checkbox unchecked", /data-checked="false"/, () => html.includes('data-checked="false"'));
check("unordered list", html.includes("<ul>"), true);
check("ordered list", html.includes("<ol>"), true);
check("quote", html.includes("<blockquote>注意灰度开关</blockquote>"), true);
check("code block", html.includes('<pre><code data-language="rust">fn retry() -&gt; u8 { 5 }</code></pre>'), true);
check("rule", html.includes("<hr>"), true);
check("link", html.includes('<a href="https://example.com/design" rel="noreferrer">设计文档</a>'), true);
check("inline code", html.includes("<code>max_retries</code>"), true);
check("line break inside a paragraph", html.includes("<p>第一行<br>第二行</p>"), true);

const hostile = render('<img src=x onerror="window.hacked = 1">\n\n<script>window.hacked = 2</script>\n\n[click](javascript:alert(1))');
check("markup is escaped", hostile.includes("&lt;img"), true);
check("script is escaped", hostile.includes("&lt;script&gt;"), true);
check("no element is created", /<(img|script)/, () => !/<(img|script)/.test(hostile));
check("javascript link stays text", hostile.includes("javascript:alert(1)"), true);
check("javascript link is not a link", hostile.includes("<a href=\"javascript"), false);

check("plain drops markers", plain(sample), (text) =>
  !text.includes("**") && !text.includes("###") && !text.includes("`") && text.includes("验收标准 把登录重试改成指数退避")
);
check("plain keeps the link text only", plain("see [docs](https://example.com)"), "see docs");

check("toggle checks a box", toggle("- [ ] one", 0), "- [x] one");
check("toggle unchecks", toggle("- [x] one", 0), "- [ ] one");
check("toggle ignores a line without a box", toggle("- plain", 0), "- plain");
check("toggle ignores a line out of range", toggle("- [ ] one", 9), "- [ ] one");
check("toggle keeps the other lines", toggle("a\n- [ ] b\nc", 1), "a\n- [x] b\nc");

/* Pasted screenshots: only a mapped reference becomes an image. */
const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==";
setImages({}, "截图已不在");
const noImage = render("复现步骤\n\n![截图](open-task:shot-1.png)");
check("an unmapped shot is not an image", /<(img|script)/, () => !/<(img|x)/.test(noImage));
check("an unmapped shot shows the missing text", noImage.includes("截图已不在"), true);
check("the reference is kept for debugging", noImage.includes('data-ref="open-task:shot-1.png"'), true);

addImage("open-task:shot-1.png", PNG);
const withImage = render("复现步骤\n\n![截图](open-task:shot-1.png)");
check("a mapped shot becomes an image", withImage.includes('<img class="md-image" src="' + PNG + '" alt="截图">'), true);
check("a foreign scheme is never an image", render("![x](open-task:../../etc/passwd)").includes("<img"), false);
check("an http image is not loaded", render("![x](https://example.com/a.png)").includes("<img"), false);

check("countImages counts the references", countImages("a\n![x](open-task:1.png)\n![y](open-task:2.png)"), 2);
check("countImages ignores links", countImages("![x](https://example.com)"), 0);
check("plain keeps the alt text of a shot", plain("见 ![截图](open-task:shot-1.png) 这里"), (text) => text.includes("见 截图 这里"));
check("setImages clears the map", (() => { setImages({}, "截图已不在"); return render("![x](open-task:shot-1.png)").includes("<img"); })(), false);

console.log(failures === 0 ? "\nall markdown checks passed" : `\n${failures} markdown check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
