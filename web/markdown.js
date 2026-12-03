/*
 * A small Markdown renderer for a task's details.
 *
 * The page is an opaque-origin frame with no network, so the formatting is
 * local: no third-party bundle, no fetch. Everything is escaped before any
 * markup is produced, links are only made for http(s) URLs, and checkboxes
 * remember which source line they came from so the page can toggle them back.
 *
 * Supported: `#` headings (1–4), fenced code blocks, paragraphs and line
 * breaks, **bold**, *italic*, ~~strikethrough~~, `code`, [links](https://…),
 * ordered and unordered lists, `- [ ]` / `- [x]` checkboxes, blockquotes and
 * horizontal rules.
 */
(function () {
  "use strict";

  var ESCAPES = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
  var CHECK =
    '<svg viewBox="0 0 24 24" width="10" height="10" fill="none" stroke="currentColor" ' +
    'stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
    '<path d="M20 6.5L9.2 17.3l-4.3-4.3"/></svg>';

  /* Pasted screenshots: `![alt](open-task:name)` — only a reference the plugin
   * itself handed the page can be shown, and only as the data URL it sent, so a
   * hostile details text cannot make the frame load anything. */
  var images = {};
  var missingText = "";

  function escapeHtml(text) {
    return String(text).replace(/[&<>"']/g, function (character) {
      return ESCAPES[character];
    });
  }

  function picture(alt, reference) {
    var data = images[reference];
    if (!data) {
      return '<span class="md-image-missing" data-ref="' + escapeHtml(reference) + '">' + (missingText || alt) + "</span>";
    }
    return '<img class="md-image" src="' + escapeHtml(data) + '" alt="' + alt + '">';
  }

  /** Inline formatting of already-escaped text. */
  function inline(raw) {
    var text = escapeHtml(raw);
    // Code spans are parked first, so `*` inside them stays literal.
    var codes = [];
    text = text.replace(/`([^`\n]+)`/g, function (_, code) {
      codes.push(code);
      return "\u0000" + (codes.length - 1) + "\u0001";
    });
    // Pasted screenshots come before the link rule: the reference is not http(s).
    text = text.replace(/!\[([^\]]*)\]\((open-task:[^)\s]+)\)/g, function (_, alt, reference) {
      return picture(alt, reference);
    });
    // Only http(s) becomes a link; anything else stays as written.
    text = text.replace(/\[([^\]\n]+)\]\((https?:\/\/[^)\s]+)\)/g, '<a href="$2" rel="noreferrer">$1</a>');
    text = text.replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
    text = text.replace(/__([^_\n]+)__/g, "<strong>$1</strong>");
    text = text.replace(/~~([^~\n]+)~~/g, "<del>$1</del>");
    text = text.replace(/(^|[^*])\*([^*\s][^*\n]*?)\*/g, "$1<em>$2</em>");
    text = text.replace(/(^|[^_])_([^_\s][^_\n]*?)_/g, "$1<em>$2</em>");
    text = text.replace(/\u0000(\d+)\u0001/g, function (_, index) {
      return "<code>" + codes[Number(index)] + "</code>";
    });
    return text;
  }

  function checkbox(checked, line) {
    return (
      '<span class="md-check" role="checkbox" tabindex="0" aria-checked="' + (checked ? "true" : "false") +
      '" data-checked="' + (checked ? "true" : "false") + '" data-line="' + line + '">' +
      (checked ? CHECK : "") +
      "</span>"
    );
  }

  function startsBlock(line) {
    return (
      /^(?:```|~~~)/.test(line) ||
      /^#{1,6}\s+/.test(line) ||
      /^\s*(?:---|\*\*\*|___)\s*$/.test(line) ||
      /^\s*>\s?/.test(line) ||
      /^\s*(?:[-*+]|\d+\.)\s+/.test(line)
    );
  }

  function render(source) {
    var lines = String(source || "").replace(/\r\n?/g, "\n").split("\n");
    var out = [];
    var index = 0;

    while (index < lines.length) {
      var line = lines[index];

      if (/^\s*$/.test(line)) {
        index += 1;
        continue;
      }

      var fence = /^(?:```|~~~)\s*([^`~]*)$/.exec(line);
      if (fence) {
        var language = fence[1].trim();
        var code = [];
        index += 1;
        while (index < lines.length && !/^(?:```|~~~)\s*$/.test(lines[index])) {
          code.push(lines[index]);
          index += 1;
        }
        index += 1;
        out.push(
          "<pre><code" + (language ? ' data-language="' + escapeHtml(language) + '"' : "") + ">" +
            escapeHtml(code.join("\n")) +
            "</code></pre>"
        );
        continue;
      }

      var heading = /^(#{1,6})\s+([^\n]+)$/.exec(line);
      if (heading) {
        var level = Math.min(heading[1].length, 4);
        out.push("<h" + level + ">" + inline(heading[2].trim()) + "</h" + level + ">");
        index += 1;
        continue;
      }

      if (/^\s*(?:---|\*\*\*|___)\s*$/.test(line)) {
        out.push("<hr>");
        index += 1;
        continue;
      }

      if (/^\s*>\s?/.test(line)) {
        var quote = [];
        while (index < lines.length && /^\s*>\s?/.test(lines[index])) {
          quote.push(lines[index].replace(/^\s*>\s?/, ""));
          index += 1;
        }
        out.push("<blockquote>" + quote.map(inline).join("<br>") + "</blockquote>");
        continue;
      }

      var item = /^\s*([-*+]|\d+\.)\s+(.+)$/.exec(line);
      if (item) {
        var ordered = /\d+\./.test(item[1]);
        var items = [];
        while (index < lines.length) {
          var next = /^\s*([-*+]|\d+\.)\s+(.+)$/.exec(lines[index]);
          if (!next || /\d+\./.test(next[1]) !== ordered) break;
          var body = next[2];
          var box = /^\[([ xX])\]\s+(.+)$/.exec(body);
          var line_index = index;
          if (box) {
            items.push(
              '<li class="md-item-md-check">' + checkbox(box[1] !== " ", line_index) + "<span>" + inline(box[2]) + "</span></li>"
            );
          } else {
            items.push("<li>" + inline(body) + "</li>");
          }
          index += 1;
        }
        out.push(ordered ? "<ol>" + items.join("") + "</ol>" : "<ul>" + items.join("") + "</ul>");
        continue;
      }

      var paragraph = [];
      while (index < lines.length && !/^\s*$/.test(lines[index]) && !startsBlock(lines[index])) {
        paragraph.push(inline(lines[index].trim()));
        index += 1;
      }
      if (paragraph.length) out.push("<p>" + paragraph.join("<br>") + "</p>");
    }

    return out.join("");
  }

  /** The details as one plain line, for a card's preview. */
  function plain(source) {
    return String(source || "")
      .replace(/\r\n?/g, "\n")
      .replace(/^(?:```|~~~)[^`~]*$/gm, "")
      .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
      .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
      .replace(/^(#{1,6})\s+/gm, "")
      .replace(/^\s*>\s?/gm, "")
      .replace(/^\s*(?:---|\*\*\*|___)\s*$/gm, "")
      .replace(/^\s*[-*+]\s+(?:\[[ xX]\]\s*)?/gm, "")
      .replace(/^\s*\d+\.\s+/gm, "")
      .replace(/`([^`\n]+)`/g, "$1")
      .replace(/(~~|\*\*|__)([^~\n]+?)\1/g, "$2")
      .replace(/\*([^*\n]+?)\*/g, "$1")
      .replace(/\s+/g, " ")
      .trim();
  }

  /** `[ ]` ↔ `[x]` on one source line; the text is returned unchanged when
   *  the line holds no checkbox. */
  function toggle(source, line) {
    var lines = String(source || "").replace(/\r\n?/g, "\n").split("\n");
    var index = Number(line);
    if (!Number.isInteger(index) || index < 0 || index >= lines.length) return source;
    if (/\[[xX]\]/.test(lines[index])) lines[index] = lines[index].replace(/\[[xX]\]/, "[ ]");
    else if (/\[ \]/.test(lines[index])) lines[index] = lines[index].replace(/\[ \]/, "[x]");
    else return source;
    return lines.join("\n");
  }

  /** The data URLs of the task's screenshots, keyed by the reference the
   *  details carry. A new form starts from an empty map; `missing` is what a
   *  reference without a picture shows. */
  function setImages(map, missing) {
    images = {};
    if (map && typeof map === "object") {
      Object.keys(map).forEach(function (reference) {
        if (typeof map[reference] === "string") images[reference] = map[reference];
      });
    }
    missingText = typeof missing === "string" ? missing : "";
  }

  function addImage(reference, dataUrl) {
    if (typeof reference === "string" && typeof dataUrl === "string") images[reference] = dataUrl;
  }

  /** How many `![…](open-task:…)` references a text holds. */
  function countImages(source) {
    var matches = String(source || "").match(/!\[[^\]]*\]\(open-task:[^)\s]+\)/g);
    return matches ? matches.length : 0;
  }

  window.TaskMarkdown = {
    render: render,
    plain: plain,
    toggle: toggle,
    setImages: setImages,
    addImage: addImage,
    countImages: countImages
  };
})();
