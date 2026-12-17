// Minimal Markdown → HTML for serving the repository docs on the LAN demo
// server. Not a full CommonMark implementation: headings, paragraphs,
// lists (nested by indentation), fenced code, tables, block quotes, rules,
// and inline code/bold/italic/links. Every piece of source text is HTML
// escaped before markup is added, and link targets are restricted to
// relative paths, anchors, and http(s) URLs, so a document cannot inject
// script or markup.

const escape = (text) =>
  text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");

/** A heading's anchor id, GitHub style (lowercase, punctuation dropped). */
export function slug(text) {
  return text
    .toLowerCase()
    .replace(/[`*_[\]()]/g, "")
    .replace(/[^\p{L}\p{N} -]/gu, "")
    .trim()
    .replace(/ /g, "-");
}

// Relative paths and anchors, or an explicit http(s) URL. Any other scheme
// (javascript:, data:, …) drops the link.
const safeHref = (href) => {
  const scheme = /^([a-z][\w+.-]*):/i.exec(href);
  return href !== "" && (!scheme || /^https?$/i.test(scheme[1]));
};

/**
 * Inline markup on raw text. `link(href)` maps a document-relative target
 * to the URL to emit, or null to drop the link but keep its text.
 */
export function inline(raw, link = (href) => href) {
  const out = [];
  // Code spans first, so their contents are never reinterpreted.
  const parts = raw.split(/(`+[^`]*`+)/);
  // Images are shown as their alt text: a docs page never fetches remote
  // images (badges and the like).
  const noImages = (s) => s.replace(/!\[([^\]]*)\]\([^)\s]*\)/g, "$1");
  for (const part of parts) {
    const code = /^(`+)([^`]*)\1$/.exec(part);
    if (code) {
      out.push(`<code>${escape(code[2])}</code>`);
      continue;
    }
    let html = "";
    let rest = noImages(part);
    const linkPattern = /\[([^\]]*)\]\(([^)\s]*)\)/;
    let match;
    while ((match = linkPattern.exec(rest))) {
      html += emphasis(escape(rest.slice(0, match.index)));
      const label = emphasis(escape(match[1]));
      const target = safeHref(match[2]) ? link(match[2]) : null;
      html +=
        target === null ? label : `<a href="${escape(target)}">${label}</a>`;
      rest = rest.slice(match.index + match[0].length);
    }
    out.push(html + emphasis(escape(rest)));
  }
  return out.join("");
}

function emphasis(html) {
  return html
    .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
    .replace(/(^|[^\w*])\*([^*\s][^*]*)\*(?!\w)/g, "$1<em>$2</em>")
    .replace(/(^|[^\w])_([^_\s][^_]*)_(?!\w)/g, "$1<em>$2</em>");
}

const cells = (row) =>
  row
    .trim()
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split("|")
    .map((c) => c.trim());

/** Renders a Markdown document to an HTML fragment. */
export function render(source, link) {
  const lines = source.replaceAll("\r\n", "\n").split("\n");
  const html = [];
  let i = 0;
  const text = (raw) => inline(raw, link);
  while (i < lines.length) {
    const line = lines[i];
    if (/^\s*$/.test(line)) {
      i++;
      continue;
    }
    const fence = /^(\s*)(```+|~~~+)/.exec(line);
    if (fence) {
      const body = [];
      i++;
      while (i < lines.length && !lines[i].trim().startsWith(fence[2])) {
        body.push(lines[i].slice(fence[1].length));
        i++;
      }
      i++;
      html.push(`<pre><code>${escape(body.join("\n"))}</code></pre>`);
      continue;
    }
    const heading = /^(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line);
    if (heading) {
      const level = heading[1].length;
      html.push(
        `<h${level} id="${escape(slug(heading[2]))}">${text(heading[2])}</h${level}>`,
      );
      i++;
      continue;
    }
    if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      html.push("<hr />");
      i++;
      continue;
    }
    if (
      line.trim().startsWith("|") &&
      /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(lines[i + 1] ?? "")
    ) {
      const head = cells(line);
      i += 2;
      const rows = [];
      while (i < lines.length && lines[i].trim().startsWith("|")) {
        rows.push(cells(lines[i]));
        i++;
      }
      html.push(
        "<table><thead><tr>" +
          head.map((c) => `<th>${text(c)}</th>`).join("") +
          "</tr></thead><tbody>" +
          rows
            .map(
              (r) =>
                "<tr>" + r.map((c) => `<td>${text(c)}</td>`).join("") + "</tr>",
            )
            .join("") +
          "</tbody></table>",
      );
      continue;
    }
    if (/^\s*>/.test(line)) {
      const body = [];
      while (i < lines.length && /^\s*>/.test(lines[i])) {
        body.push(lines[i].replace(/^\s*>\s?/, ""));
        i++;
      }
      html.push(`<blockquote>${render(body.join("\n"), link)}</blockquote>`);
      continue;
    }
    if (/^\s*([-*+]|\d+[.)])\s+/.test(line)) {
      const block = [];
      while (
        i < lines.length &&
        (/^\s*([-*+]|\d+[.)])\s+/.test(lines[i]) ||
          (/^\s+\S/.test(lines[i]) && block.length > 0))
      ) {
        block.push(lines[i]);
        i++;
      }
      html.push(list(block, text));
      continue;
    }
    const para = [];
    while (
      i < lines.length &&
      !/^\s*$/.test(lines[i]) &&
      !/^(#{1,6}\s|\s*```|\s*~~~|\s*>|\s*([-*+]|\d+[.)])\s+)/.test(lines[i])
    ) {
      para.push(lines[i].trim());
      i++;
    }
    html.push(`<p>${text(para.join(" "))}</p>`);
  }
  return html.join("\n");
}

function list(block, text) {
  const indent = (l) => /^\s*/.exec(l)[0].length;
  const base = indent(block[0]);
  const ordered = /^\s*\d+[.)]/.test(block[0]);
  const items = [];
  for (const line of block) {
    const marker = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/.exec(line);
    if (marker && marker[1].length <= base + 1) {
      items.push({ text: [marker[3]], children: [] });
    } else if (items.length > 0) {
      const item = items[items.length - 1];
      if (marker || item.children.length > 0) item.children.push(line);
      else item.text.push(line.trim());
    }
  }
  const tag = ordered ? "ol" : "ul";
  return (
    `<${tag}>` +
    items
      .map(
        (item) =>
          `<li>${text(item.text.join(" "))}` +
          (item.children.length > 0 ? list(item.children, text) : "") +
          "</li>",
      )
      .join("") +
    `</${tag}>`
  );
}
