// Same-origin proxy from the LAN live server (scripts/live-server.mjs) to a
// native gateway on loopback (docs/gateway.md, docs/demo-lan.md). Off unless
// the live server gets --gateway. It forwards only the gateway's documented
// v1 paths, only to 127.0.0.1, with allow-listed headers in both directions,
// a bounded command body and bounded WebSocket frames. The gateway still
// checks the browser's Origin against its --allow-origin list and the bearer
// token on commands; this proxy adds no authority of its own.
import { request } from "node:http";

/** The gateway's own command body limit (64 KiB). */
export const BODY_LIMIT = 65536;
/** Client-to-gateway WebSocket frames; the gateway ignores client messages over 4 KiB. */
export const CLIENT_FRAME_LIMIT = 4096;
/** Gateway-to-client frames: one committed event each. */
export const SERVER_FRAME_LIMIT = 16 * 1024 * 1024;
/** Concurrent proxied streams; the gateway itself accepts 32 subscribers. */
export const MAX_STREAMS = 32;
const TIMEOUT_MS = 10000;

/**
 * Parses the --gateway value. Only http://127.0.0.1:PORT is accepted: the
 * proxy never forwards to another host, and the gateway's port stays private.
 */
export function gatewayTarget(value) {
  const match = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})$/.exec(value ?? "");
  const port = match ? Number(match[1]) : 0;
  if (port < 1 || port > 65535)
    throw Error(
      "--gateway must look like http://127.0.0.1:8740 (a loopback gateway).",
    );
  return { host: "127.0.0.1", port };
}

const ROUTES = new Map([
  ["/v1/health", { method: "GET" }],
  ["/v1/snapshot", { method: "GET" }],
  ["/v1/checkpoint", { method: "GET" }],
  [
    "/v1/events",
    { method: "GET", query: /^(after=\d{1,20}(&limit=\d{1,7})?|limit=\d{1,7})$/ },
  ],
  ["/v1/commands", { method: "POST" }],
  ["/v1/stream", { method: "GET", query: /^(after=\d{1,20})?$/, upgrade: true }],
]);

/**
 * Checks a request line against the gateway's routes. Returns the upstream
 * path (rebuilt from the validated parts, never the raw URL) or an HTTP
 * status for the refusal.
 */
export function gatewayPath(method, url, upgrade = false) {
  const at = url.indexOf("?");
  const path = at < 0 ? url : url.slice(0, at);
  const query = at < 0 ? "" : url.slice(at + 1);
  const route = ROUTES.get(path);
  if (!route) return { status: 404 };
  if (method !== route.method || upgrade !== Boolean(route.upgrade))
    return { status: 405 };
  if (query && !route.query?.test(query)) return { status: 400 };
  return { path: query ? path + "?" + query : path };
}

/**
 * Applies the same-origin rule: a request may carry only this site's
 * Origin, and a command or stream must carry it.
 */
export function originAllowed(headers, origin, required) {
  return headers.origin === undefined ? !required : headers.origin === origin;
}

/** Request headers forwarded to the gateway (everything else is dropped). */
export function upstreamHeaders(headers, target, extra = {}) {
  const out = { host: `${target.host}:${target.port}`, ...extra };
  for (const name of ["accept", "authorization", "content-type", "origin"])
    if (typeof headers[name] === "string") out[name] = headers[name];
  return out;
}

/** Response headers passed back to the browser (hop-by-hop ones never are). */
export function downstreamHeaders(headers) {
  const out = {};
  for (const name of ["content-type", "retry-after", "www-authenticate"])
    if (typeof headers[name] === "string") out[name] = headers[name];
  return out;
}

const json = (res, status, error) => {
  if (res.headersSent) return res.destroy();
  res
    .writeHead(status, { "Content-Type": "application/json" })
    .end(JSON.stringify({ error }));
};

/** Proxies one HTTP request for /v1/… to the gateway. */
export async function proxyHttp(req, res, target, origin) {
  const route = gatewayPath(req.method, req.url);
  if (route.status) return json(res, route.status, "not_a_gateway_route");
  const post = req.method === "POST";
  if (!originAllowed(req.headers, origin, post))
    return json(res, 403, "origin_not_allowed");
  let body;
  if (post) {
    if (req.headers["content-type"] !== "application/json")
      return json(res, 415, "json_required");
    if (Number(req.headers["content-length"]) > BODY_LIMIT)
      return json(res, 413, "too_large");
    const parts = [];
    let size = 0;
    try {
      for await (const part of req) {
        size += part.length;
        if (size > BODY_LIMIT) return json(res, 413, "too_large");
        parts.push(part);
      }
    } catch {
      return res.destroy();
    }
    body = Buffer.concat(parts);
  }
  const extra = body ? { "content-length": String(body.length) } : {};
  const upstream = request({
    host: target.host,
    port: target.port,
    method: req.method,
    path: route.path,
    headers: upstreamHeaders(req.headers, target, extra),
    timeout: TIMEOUT_MS,
  });
  upstream.on("response", (reply) => {
    res.writeHead(reply.statusCode, downstreamHeaders(reply.headers));
    reply.pipe(res);
    reply.on("error", () => res.destroy());
  });
  upstream.on("timeout", () => upstream.destroy(Error("timeout")));
  upstream.on("error", () => json(res, 502, "gateway_unreachable"));
  res.on("close", () => upstream.destroy());
  upstream.end(body);
}

/**
 * Returns a function that is fed each chunk of a WebSocket byte stream in
 * order and returns false once any frame's payload exceeds `limit`. It reads
 * only frame headers (RFC 6455 §5.2) and never buffers payloads.
 */
export function frameGuard(limit) {
  let header = [];
  let skip = 0;
  return (chunk) => {
    let i = 0;
    while (i < chunk.length) {
      if (skip > 0) {
        const n = Math.min(skip, chunk.length - i);
        skip -= n;
        i += n;
        continue;
      }
      header.push(chunk[i++]);
      if (header.length < 2) continue;
      const short = header[1] & 127;
      const extended = short === 126 ? 2 : short === 127 ? 8 : 0;
      const need = 2 + extended + (header[1] & 128 ? 4 : 0);
      if (header.length < need) continue;
      let length = short;
      if (extended === 2) length = (header[2] << 8) | header[3];
      if (extended === 8) {
        // Anything over 2^32 bytes is far beyond every limit used here.
        if (header.slice(2, 6).some((byte) => byte !== 0)) return false;
        length = header.slice(6, 10).reduce((sum, byte) => sum * 256 + byte, 0);
      }
      if (length > limit) return false;
      skip = length;
      header = [];
    }
    return true;
  };
}

const refuse = (socket, status, text) => {
  socket.end(
    `HTTP/1.1 ${status} ${text}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`,
  );
};

const STATUS_TEXT = {
  400: "Bad Request",
  403: "Forbidden",
  404: "Not Found",
  405: "Method Not Allowed",
  409: "Conflict",
  502: "Bad Gateway",
  503: "Service Unavailable",
};

/** Copies `from` to `to` through a frame guard, with backpressure. */
function relay(from, to, limit, close) {
  const guard = frameGuard(limit);
  const feed = (chunk) => {
    if (!guard(chunk)) return close();
    if (!to.write(chunk)) from.pause();
  };
  from.on("data", feed);
  to.on("drain", () => from.resume());
  return feed;
}

/**
 * Proxies a WebSocket upgrade for /v1/stream. `streams` is the set of open
 * proxied streams, bounded by MAX_STREAMS.
 */
export function proxyUpgrade(req, socket, head, target, origin, streams) {
  socket.on("error", () => socket.destroy());
  const fail = (status) =>
    refuse(socket, status, STATUS_TEXT[status] ?? "Error");
  const route = gatewayPath(req.method, req.url, true);
  if (route.status) return fail(route.status);
  if (!originAllowed(req.headers, origin, true)) return fail(403);
  const key = req.headers["sec-websocket-key"];
  if (
    String(req.headers.upgrade).toLowerCase() !== "websocket" ||
    req.headers["sec-websocket-version"] !== "13" ||
    !/^[A-Za-z0-9+/]{22}==$/.test(key ?? "")
  )
    return fail(400);
  if (streams.size >= MAX_STREAMS) return fail(503);
  streams.add(socket);
  socket.on("close", () => streams.delete(socket));
  // No Sec-WebSocket-Extensions: frames stay uncompressed, so the guards
  // bound real message sizes.
  const upstream = request({
    host: target.host,
    port: target.port,
    path: route.path,
    headers: upstreamHeaders(req.headers, target, {
      connection: "Upgrade",
      upgrade: "websocket",
      "sec-websocket-key": key,
      "sec-websocket-version": "13",
    }),
    timeout: TIMEOUT_MS,
  });
  upstream.on("upgrade", (reply, gateway, upstreamHead) => {
    gateway.setTimeout(0);
    const accept = reply.headers["sec-websocket-accept"];
    if (!/^[A-Za-z0-9+/]{27}=$/.test(accept ?? "")) {
      gateway.destroy();
      return fail(502);
    }
    const close = () => {
      gateway.destroy();
      socket.destroy();
    };
    gateway.on("error", close);
    gateway.on("close", close);
    socket.on("close", close);
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n" +
        `Connection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    const down = relay(gateway, socket, SERVER_FRAME_LIMIT, close);
    const up = relay(socket, gateway, CLIENT_FRAME_LIMIT, close);
    if (upstreamHead.length) down(upstreamHead);
    if (head.length) up(head);
  });
  upstream.on("response", (reply) => {
    reply.resume();
    fail(reply.statusCode);
  });
  upstream.on("timeout", () => upstream.destroy(Error("timeout")));
  upstream.on("error", () => {
    if (!socket.destroyed) fail(502);
  });
  socket.on("close", () => upstream.destroy());
  upstream.end();
}
