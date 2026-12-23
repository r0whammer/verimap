// Stores guided phone tests from the LAN demo server (docs/phone-test.md).
// A test starts with the key of a paired phone and gets its own token, so its
// uploads survive the end of the video call. Nothing here can be read back
// over the network. Everything stays in the gitignored .cache/phone-tests/.
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  renameSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseReport, summarizeDirectory } from "./phone-test-summary.mjs";

export const LIMITS = {
  chunk: 16 * 1024 * 1024,
  sensors: 49 * 1024 * 1024,
  frames: 16 * 1024 * 1024,
  report: 64 * 1024,
  poses: 8 * 1024 * 1024,
  test: 1024 * 1024 * 1024,
  tests: 8, // accepting uploads at once; the oldest closes first
};
const VIDEO = /^video-([0-9]|[12][0-9])\.(webm|mp4)$/;
const WHOLE = {
  "report.json": LIMITS.report,
  "sensors.jsonl": LIMITS.sensors,
  "frames.jsonl": LIMITS.frames,
};

const repo = fileURLToPath(new URL("..", import.meta.url));
function buildInfo() {
  try {
    const git = (...args) =>
      execFileSync("git", args, { cwd: repo, encoding: "utf8", timeout: 5000 });
    return {
      commit: git("rev-parse", "HEAD").trim(),
      dirty: git("status", "--porcelain", "--untracked-files=no") !== "",
    };
  } catch {
    return { commit: null, dirty: null };
  }
}

class Refused extends Error {
  constructor(status, message, data) {
    super(message);
    this.status = status;
    this.data = data;
  }
}

async function readBody(req, max) {
  if (Number(req.headers["content-length"]) > max)
    throw new Refused(413, "Too large.");
  const parts = [];
  let size = 0;
  for await (const part of req) {
    size += part.length;
    if (size > max) throw new Refused(413, "Too large.");
    parts.push(part);
  }
  return Buffer.concat(parts);
}

export function createPhoneTests({
  root = join(repo, ".cache", "phone-tests"),
  limits = LIMITS,
  build = buildInfo,
  log = console.log,
} = {}) {
  const tests = new Map();

  const sizeOf = (path) => (existsSync(path) ? statSync(path).size : 0);
  function reserve(test, bytes) {
    if (test.bytes + bytes > limits.test)
      throw new Refused(413, "This test reached its storage limit.");
    test.bytes += bytes;
  }

  function start() {
    const id =
      new Date().toISOString().replace(/[-:]/g, "").slice(0, 15) +
      "-" +
      randomBytes(3).toString("hex");
    const dir = join(root, id);
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    writeFileSync(join(dir, "build.json"), JSON.stringify(build()) + "\n");
    const test = {
      id,
      dir,
      token: randomBytes(32).toString("hex"),
      bytes: 0,
      poseBytes: 0,
    };
    tests.set(test.token, test);
    while (tests.size > limits.tests) tests.delete(tests.keys().next().value);
    log("Phone test " + id + " started: " + dir);
    return test;
  }

  function putWhole(test, name, body) {
    if (name === "report.json") {
      try {
        parseReport(body.toString("utf8"));
      } catch {
        throw new Refused(400, "Invalid report.");
      }
    }
    const path = join(test.dir, name);
    reserve(test, body.length - sizeOf(path));
    writeFileSync(path + ".part", body);
    renameSync(path + ".part", path);
    return { size: body.length };
  }

  // The offset makes a retried chunk harmless: the phone learns the stored
  // size and skips what already arrived.
  function appendVideo(test, name, offset, body) {
    const path = join(test.dir, name);
    const size = sizeOf(path);
    if (offset !== String(size))
      throw new Refused(409, "Unexpected offset.", { size });
    reserve(test, body.length);
    appendFileSync(path, body);
    return { size: size + body.length };
  }

  function addPoses(test, lines) {
    if (
      !Array.isArray(lines) ||
      lines.length > 500 ||
      !lines.every(
        (line) =>
          typeof line === "string" &&
          line.length <= 2048 &&
          !/[\r\n]/.test(line),
      )
    )
      throw new Refused(400, "Invalid poses.");
    if (!lines.length) return;
    const text = lines.join("\n") + "\n";
    if (test.poseBytes + text.length > limits.poses)
      throw new Refused(413, "Too many poses.");
    test.poseBytes += text.length;
    appendFileSync(join(test.dir, "desktop-poses.jsonl"), text);
  }

  /** Answers a request under /phone-test/. `room` is the live pairing room. */
  async function handle(req, res, origin, room) {
    const reply = (status, data = {}) =>
      res
        .writeHead(status, { "Content-Type": "application/json" })
        .end(JSON.stringify(data));
    try {
      if (req.method !== "POST" || req.headers.origin !== origin)
        throw new Refused(403, "Refused.");
      const url = new URL(req.url, origin);
      const action = url.pathname.slice("/phone-test/".length);
      if (action === "start" || action === "poses") {
        if (req.headers["content-type"] !== "application/json")
          throw new Refused(403, "Refused.");
        // Authorise again after the body: the room can change meanwhile.
        let body;
        try {
          body = JSON.parse((await readBody(req, 1024 * 1024)).toString());
        } catch (error) {
          throw error instanceof Refused
            ? error
            : new Refused(400, "Invalid request.");
        }
        const current = room();
        const key = typeof body?.key === "string" && body.key;
        if (action === "start") {
          if (!key || key !== current?.phone?.token)
            throw new Refused(403, "Pair the phone first.");
          current.test ??= start();
          return reply(200, { id: current.test.id, token: current.test.token });
        }
        if (!key || key !== current?.desktop.token)
          throw new Refused(410, "Pairing ended.");
        if (!current.test) throw new Refused(409, "No test has started.");
        addPoses(current.test, body.lines);
        return reply(200);
      }
      const test = tests.get(req.headers["x-phone-test"]);
      if (!test) throw new Refused(403, "Unknown phone test.");
      if (action === "finish") {
        req.resume();
        const summary = summarizeDirectory(test.dir);
        writeFileSync(join(test.dir, "summary.md"), summary);
        log("Phone test " + test.id + " saved.\n\n" + summary);
        return reply(200, { summary });
      }
      if (action !== "file") throw new Refused(404, "Not found.");
      const name = url.searchParams.get("name") ?? "";
      if (Object.hasOwn(WHOLE, name))
        return reply(
          200,
          putWhole(test, name, await readBody(req, WHOLE[name])),
        );
      if (!VIDEO.test(name)) throw new Refused(400, "Unknown file.");
      const body = await readBody(req, limits.chunk);
      return reply(
        200,
        appendVideo(test, name, url.searchParams.get("offset"), body),
      );
    } catch (error) {
      if (!(error instanceof Refused)) log("Phone test error: " + error);
      if (res.headersSent) return res.destroy();
      // Stop reading a refused body instead of buffering it.
      if (!req.complete) res.setHeader("Connection", "close");
      return reply(error.status ?? 500, {
        error: error.status ? error.message : "Could not save the test.",
        ...error.data,
      });
    }
  }
  return { handle };
}
