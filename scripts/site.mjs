// Site pages for the LAN demo server (scripts/live-server.mjs): the shared
// navigation, rendered repository docs under /docs/, and safe resolution of
// built map-app files under web/dist/. See docs/demo-lan.md.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { posix } from "node:path";
import { render } from "./markdown.mjs";

const repo = new URL("../", import.meta.url);
const GITHUB = "https://github.com/r0whammer/verimap/blob/main/";

export const PAGES = [
  ["/", "Map app"],
  ["/live.html", "Live viewer"],
  ["/camera.html", "Phone camera"],
  ["/pixel.html", "WebXR depth scan"],
  ["/docs/", "Docs"],
];

const escape = (text) =>
  text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");

/** The shared navigation, with `current` marked as the current page. */
export function nav(current) {
  return (
    '<nav class="site-nav" aria-label="VeriMap pages">' +
    '<span class="site-brand">VeriMap</span>' +
    PAGES.map(
      ([href, label]) =>
        `<a href="${href}"${href === current ? ' aria-current="page"' : ""}>${label}</a>`,
    ).join("") +
    "</nav>"
  );
}

/** Content-Security-Policy for server-rendered pages: no script at all. */
export const PAGE_CSP =
  "default-src 'self'; script-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

function page(title, current, body) {
  return `<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width,initial-scale=1" />
    <title>${escape(title)} · VeriMap</title>
    <link rel="stylesheet" href="/site-nav.css" />
    <style>
      :root { color-scheme: dark; background: #091721; color: #edf6ff; font: 1rem/1.6 system-ui, sans-serif; }
      body { max-width: 60rem; margin: auto; padding: clamp(1rem, 3vw, 2.5rem); }
      a { color: #73e8c6; }
      code, pre { font-family: ui-monospace, monospace; font-size: 0.9em; background: #132a38; border-radius: 0.3rem; }
      code { padding: 0.1em 0.3em; }
      pre { padding: 0.8rem; overflow-x: auto; }
      pre code { padding: 0; background: none; }
      table { border-collapse: collapse; display: block; overflow-x: auto; }
      th, td { border: 1px solid #35505e; padding: 0.3rem 0.6rem; text-align: left; vertical-align: top; }
      blockquote { margin: 0; padding-left: 1rem; border-left: 3px solid #35505e; color: #acc2cc; }
      .muted { color: #acc2cc; }
      li + li { margin-top: 0.2rem; }
    </style>
  </head>
  <body>
    ${nav(current)}
    <main>
${body}
    </main>
  </body>
</html>
`;
}

/**
 * Maps a link in the document at repository path `from` to a URL: other
 * docs to /docs/…, anything else in the repository to GitHub, anchors and
 * absolute URLs unchanged. Returns null for a path outside the repository.
 */
export function docLink(from, href) {
  if (/^(https?:|#|\/)/i.test(href)) return href;
  const [path, hash = ""] = href.split(/(?=#)/);
  const target = posix.normalize(posix.join(posix.dirname(from), path));
  if (target.startsWith("..")) return null;
  if (target === "README.md") return "/docs/README.md" + hash;
  if (target === "docs" || target === "docs/") return "/docs/" + hash;
  if (target.startsWith("docs/") && target.endsWith(".md"))
    return "/docs/" + target.slice(5) + hash;
  return GITHUB + target + hash;
}

/** Repository path for a /docs/ URL path, or null if it is not a doc. */
export function docPath(file) {
  if (file === "docs/README.md" && !existsSync(new URL("docs/README.md", repo)))
    return "README.md";
  return /^docs\/[\w-]+(\/[\w-]+)*\.md$/.test(file) ? file : null;
}

const titleOf = (source, fallback) =>
  /^#\s+(.+)$/m.exec(source)?.[1].replace(/[`*]/g, "") ?? fallback;

/** A rendered doc page, or null if the file does not exist. */
export function docPage(path) {
  const url = new URL(path, repo);
  if (!existsSync(url)) return null;
  const source = readFileSync(url, "utf8");
  const body =
    '<p class="muted"><a href="/docs/">All docs</a> · ' +
    `<a href="${GITHUB}${escape(path)}">View on GitHub</a></p>\n` +
    render(source, (href) => docLink(path, href));
  return page(titleOf(source, path), "/docs/", body);
}

function listDocs(dir) {
  const url = new URL(dir + "/", repo);
  if (!existsSync(url)) return [];
  return readdirSync(url)
    .filter((name) => name.endsWith(".md"))
    .sort()
    .map((name) => {
      const path = `${dir}/${name}`;
      const source = readFileSync(new URL(name, url), "utf8");
      return [path, titleOf(source, name)];
    });
}

/** The /docs/ index: README, guides, decisions, benchmarks. */
export function docsIndex() {
  const group = (heading, docs) =>
    docs.length === 0
      ? ""
      : `<h2>${heading}</h2><ul>` +
        docs
          .map(
            ([path, title]) =>
              `<li><a href="${escape(docLink("README.md", path))}">${escape(title)}</a> <span class="muted">${escape(path)}</span></li>`,
          )
          .join("") +
        "</ul>";
  const body =
    "<h1>Docs</h1>" +
    '<p class="muted">Rendered from the repository on this computer. The project overview is the README; current progress is in Status.</p>' +
    group("Project", [["README.md", "README"]]) +
    group("Guides and reference", listDocs("docs")) +
    group("Decisions (ADRs)", listDocs("docs/adr")) +
    group("Benchmarks", listDocs("docs/benchmarks"));
  return page("Docs", "/docs/", body);
}

/** Shown at / when the map app has not been built. */
export function appMissingPage() {
  return page(
    "Map app",
    "/",
    "<h1>Map app not built</h1><p>Run <code>just build</code> on this computer, then reload. The live viewer, phone camera and docs work without it.</p>",
  );
}

const TYPES = new Map([
  [".html", "text/html; charset=utf-8"],
  [".js", "text/javascript; charset=utf-8"],
  [".mjs", "text/javascript; charset=utf-8"],
  [".css", "text/css; charset=utf-8"],
  [".json", "application/json"],
  [".webmanifest", "application/manifest+json"],
  [".wasm", "application/wasm"],
  [".png", "image/png"],
  [".svg", "image/svg+xml"],
  [".jpg", "image/jpeg"],
  [".ttf", "font/ttf"],
  [".woff", "font/woff"],
  [".woff2", "font/woff2"],
  [".xml", "application/xml"],
  [".glb", "model/gltf-binary"],
  [".ktx2", "image/ktx2"],
]);

/** Content type for a served file name. */
export function typeOf(file) {
  return TYPES.get(posix.extname(file)) ?? "application/octet-stream";
}

/**
 * The web/dist/ file for a request path of the built map app, or null.
 * Only the app shell, hashed assets, icons, Cesium runtime, manifest and
 * service worker are served; dot segments and other characters are refused.
 */
export function appFile(file) {
  if (file === "" || file === "index.html") return "index.html";
  if (/^(sw\.js|manifest\.webmanifest)$/.test(file)) return file;
  if (
    /^(assets|icons|cesium)\/[\w.@-]+(\/[\w.@-]+)*$/.test(file) &&
    !file.split("/").some((segment) => segment === "." || segment === "..")
  )
    return file;
  return null;
}
