import { createServer } from "node:https";
import { createReadStream, existsSync, readFileSync, statSync } from "node:fs";
import { randomBytes, randomInt } from "node:crypto";
import { join } from "node:path";
import { isIPv4 } from "node:net";
import {
  PAGE_CSP,
  appFile,
  appMissingPage,
  docPage,
  docPath,
  docsIndex,
  typeOf,
} from "./site.mjs";
import { gatewayTarget, proxyHttp, proxyUpgrade } from "./gateway-proxy.mjs";
import { createPhoneTests } from "./phone-tests.mjs";

const args = process.argv.slice(2);
// Opt-in same-origin gateway proxy (docs/demo-lan.md): --gateway URL, where
// URL is a loopback gateway such as http://127.0.0.1:8740.
const flag = args.indexOf("--gateway");
const gateway =
  flag < 0 ? undefined : gatewayTarget(args.splice(flag, 2)[1] ?? "");
const [ip, port, dir] = args;
if (
  args.length !== 3 ||
  !isIPv4(ip) ||
  !/^(127\.0\.0\.1$|10\.|172\.(1[6-9]|2\d|3[01])\.|192\.168\.)/.test(ip) ||
  !dir ||
  !/^\d{1,5}$/.test(port)
)
  throw Error(
    "Usage: node scripts/live-server.mjs PRIVATE_IPV4 PORT CERT_DIRECTORY [--gateway http://127.0.0.1:PORT]",
  );
const host = ip + ":" + port;
const origin = "https://" + host;
const streams = new Set();
const phoneTests = createPhoneTests();
const files = new Set([
  "camera.html",
  "camera.mjs",
  "phone-test.mjs",
  "phone-test-steps.mjs",
  "phone-test-upload.mjs",
  "phone-test-desktop.mjs",
  "pixel.html",
  "pixel.mjs",
  "pixel-depth.mjs",
  "live.html",
  "live-viewer.mjs",
  "live-map.mjs",
  "live-map-worker.mjs",
  "cesium/Cesium.js",
  "live-peer.mjs",
  "live-clock.mjs",
  "live-sensors.mjs",
  "live-sensors-view.mjs",
  "live-frames.mjs",
  "live-depth.mjs",
  "live-depth-worker.mjs",
  "live-depth-client.mjs",
  "live-intrinsics.mjs",
  "live-vo.mjs",
  "live-vo-client.mjs",
  "live-vo-worker.mjs",
  "live-record.mjs",
  "live-walk.mjs",
  "live-walk-store.mjs",
  "live-qr.mjs",
  "site-nav.css",
]);
// Experimental live-depth assets (ADR 0004), downloaded and hash-checked by
// scripts/fetch-live-depth.sh into the gitignored .cache/live-depth/.
const depthFiles = new Map([
  ["ort.webgpu.min.mjs", "text/javascript; charset=utf-8"],
  ["ort-wasm-simd-threaded.asyncify.mjs", "text/javascript; charset=utf-8"],
  ["ort-wasm-simd-threaded.asyncify.wasm", "application/wasm"],
  ["depth-anything-v2-small.onnx", "application/octet-stream"],
]);
const token = () => randomBytes(32).toString("hex");
let room;
function expire() {
  if (!room) return;
  const now = Date.now();
  if (now > room.desktop.deadline || now > room.phone?.deadline) {
    room = undefined;
  } else if (!room.phone && now >= room.expires) {
    // Rotate only the waiting room. Never recreate a cancelled or superseded room.
    let next;
    do next = String(randomInt(100000, 1000000));
    while (next === room.code);
    room.code = next;
    room.expires = now + 300000;
    room.renewed = true;
  }
}
setInterval(expire, 1000).unref();
const peer = () => ({
  token: token(),
  deadline: Date.now() + 20000,
  queue: [],
});
const server = createServer(
  {
    // lan-key.pem matches `just demo-lan-cert`; lan.key is the older name.
    key: readFileSync(
      join(
        dir,
        existsSync(join(dir, "lan-key.pem")) ? "lan-key.pem" : "lan.key",
      ),
    ),
    cert: readFileSync(join(dir, "lan.pem")),
  },
  async (req, res) => {
    res.setHeader("Cache-Control", "no-store");
    res.setHeader("X-Frame-Options", "DENY");
    res.setHeader("X-Content-Type-Options", "nosniff");
    const reply = (status, data = {}) =>
      res
        .writeHead(status, { "Content-Type": "application/json" })
        .end(JSON.stringify(data));
    if (req.headers.host !== host) return reply(403);
    const file = req.url.split("?")[0].slice(1);
    if (file === "v1" || file.startsWith("v1/")) {
      if (!gateway)
        return reply(404, {
          error: "Gateway proxy is off. Start with --gateway (docs/demo-lan.md).",
        });
      return proxyHttp(req, res, gateway, origin);
    }
    if (file.startsWith("phone-test/"))
      return phoneTests.handle(req, res, origin, () => {
        expire();
        return room;
      });
    // The offline Cesium widget fetches these support files even without imagery.
    if (
      req.method === "GET" &&
      /^cesium\/Assets\/(Images\/ion-credit\.png|approximateTerrainHeights\.json|IAU2006_XYS\/IAU2006_XYS_\d+\.json)$/.test(
        file,
      )
    ) {
      const path = new URL("../web/public/" + file, import.meta.url);
      if (!existsSync(path)) return reply(404);
      res.writeHead(200, {
        "Content-Type": file.endsWith(".png")
          ? "image/png"
          : "application/json",
      });
      return createReadStream(path).pipe(res);
    }
    if (
      req.method === "GET" &&
      ["verimap_core.js", "verimap_core_bg.wasm"].includes(file)
    ) {
      const path = new URL("../web/src/wasm/" + file, import.meta.url);
      if (!existsSync(path))
        return reply(404, { error: "Run just wasm first." });
      res.writeHead(200, {
        "Content-Type": file.endsWith(".wasm")
          ? "application/wasm"
          : "text/javascript; charset=utf-8",
      });
      return createReadStream(path).pipe(res);
    }
    if (req.method === "GET" && files.has(file)) {
      try {
        const body = readFileSync(
          new URL("../web/public/" + file, import.meta.url),
        );
        return res.writeHead(200, { "Content-Type": typeOf(file) }).end(body);
      } catch {
        return reply(404);
      }
    }
    // Rendered repository docs: no script runs on these pages.
    if (req.method === "GET" && (file === "docs" || file.startsWith("docs/"))) {
      if (file === "docs") {
        return res.writeHead(301, { Location: "/docs/" }).end();
      }
      const doc = file === "docs/" ? "index" : docPath(file);
      const html = doc === "index" ? docsIndex() : doc && docPage(doc);
      if (!html) return reply(404);
      return res
        .writeHead(200, {
          "Content-Type": "text/html; charset=utf-8",
          "Content-Security-Policy": PAGE_CSP,
        })
        .end(html);
    }
    // The built map app (just build) from web/dist/, so every page is
    // reachable from one origin.
    const app = req.method === "GET" && appFile(file);
    if (app) {
      const path = new URL("../web/dist/" + app, import.meta.url);
      if (!existsSync(path) || !statSync(path).isFile()) {
        if (app !== "index.html") return reply(404);
        return res
          .writeHead(200, {
            "Content-Type": "text/html; charset=utf-8",
            "Content-Security-Policy": PAGE_CSP,
          })
          .end(appMissingPage());
      }
      res.writeHead(200, { "Content-Type": typeOf(app) });
      return createReadStream(path).pipe(res);
    }
    const depth = file.startsWith("live-depth/") && file.slice(11);
    if (["GET", "HEAD"].includes(req.method) && depthFiles.has(depth)) {
      const path = new URL("../.cache/live-depth/" + depth, import.meta.url);
      if (!existsSync(path))
        return reply(404, { error: "Run scripts/fetch-live-depth.sh first." });
      res.writeHead(200, { "Content-Type": depthFiles.get(depth) });
      if (req.method === "HEAD") return res.end();
      return createReadStream(path).pipe(res);
    }
    if (
      req.method !== "POST" ||
      req.url !== "/signal" ||
      req.headers.origin !== "https://" + host ||
      req.headers["content-type"] !== "application/json"
    )
      return reply(403);
    try {
      let raw = "";
      req.setEncoding("utf8");
      for await (const part of req) {
        raw += part;
        if (raw.length > 65536) return reply(413);
      }
      const { action, code, key, message } = JSON.parse(raw);
      expire();
      if (action === "create") {
        if (req.socket.remoteAddress !== ip)
          return reply(403, {
            error: "Open the viewer on the computer running VeriMap.",
          });
        room = {
          code: String(randomInt(100000, 1000000)),
          desktop: peer(),
          expires: Date.now() + 300000,
          attempts: 0,
        };
        return reply(200, { key: room.desktop.token, code: room.code });
      }
      if (action === "join") {
        if (!room || room.phone || room.code !== code) {
          if (room && !room.phone && ++room.attempts >= 8) room = undefined;
          return reply(403, {
            error: "Invalid or expired code. Check the desktop viewer.",
          });
        }
        room.phone = peer();
        return reply(200, { key: room.phone.token });
      }
      if (!room || !key) return reply(410);
      const local =
        key === room.desktop.token
          ? room.desktop
          : key === room.phone?.token
            ? room.phone
            : null;
      if (!local) return reply(410);
      const other = local === room.desktop ? room.phone : room.desktop;
      local.deadline = Date.now() + 20000;
      if (action === "leave") {
        room = undefined;
        return reply(200);
      }
      if (action === "poll") {
        const result = { messages: local.queue.splice(0) };
        if (local === room.desktop && room.renewed) {
          result.code = room.code;
          room.renewed = false;
        }
        return reply(200, result);
      }
      if (
        action === "send" &&
        other &&
        other.queue.length < 64 &&
        ["offer", "answer"].includes(message?.type) &&
        typeof message.sdp === "string"
      ) {
        // Chrome hides host addresses behind random mDNS ".local" names unless
        // the page has camera permission. Windows Firewall blocks Chrome's
        // inbound mDNS on Public networks, so peers often cannot resolve each
        // other. Substitute the sender's LAN address, which this server sees.
        const from = req.socket.remoteAddress?.replace(/^::ffff:/, "");
        const sdp = isIPv4(from)
          ? message.sdp.replace(/\b[0-9a-f-]{36}\.local\b/gi, from)
          : message.sdp;
        const candidates = sdp.match(/^a=candidate:.*$/gm) ?? [];
        console.log(
          `${local === room.desktop ? "desktop" : "phone"} ${message.type} from ${from}: ` +
            candidates
              .map((line) => line.split(" ").slice(2, 8).join(" "))
              .join(" | "),
        );
        other.queue.push({ type: message.type, sdp });
        return reply(200);
      }
      return reply(400);
    } catch {
      return reply(400);
    }
  },
);
// Only the gateway's /v1/stream upgrades, and only when the proxy is on.
server.on("upgrade", (req, socket, head) => {
  if (req.headers.host !== host || !gateway) {
    socket.on("error", () => socket.destroy());
    return socket.end(
      "HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
    );
  }
  proxyUpgrade(req, socket, head, gateway, origin, streams);
});
// Long enough for a phone test's sensor file on slow Wi-Fi.
server.requestTimeout = 60000;
server.listen(Number(port), ip, () => {
  console.log("Viewer https://" + host + "/live.html");
  console.log("Guided phone test https://" + host + "/live.html?test=1");
  if (gateway)
    console.log(
      `Gateway proxy: ${origin}/v1 -> http://${gateway.host}:${gateway.port}/v1 ` +
        `(start the gateway with --allow-origin ${origin})`,
    );
});
