// Replays saved phone tests through the desktop's visual odometry, map core
// and optionally depth, and compares each with its baseline
// (docs/replay-walks.md). Needs `just build`. Started by replay-walks.ps1:
//   node scripts/replay-walks.mjs BROWSER [OPTIONS] [TEST_DIRECTORY...]
// Everything stays on this computer: the page is served on loopback only.
import {
  createReadStream,
  existsSync,
  readFileSync,
  readdirSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { basename, join, resolve } from "node:path";
import { execFileSync } from "node:child_process";
import {
  estimateMovement,
  parsePoses,
  parseReport,
} from "./phone-test-summary.mjs";
import { openBrowser, repo } from "./phone-lib.mjs";
import { typeOf } from "./site.mjs";

const USAGE = `Usage: node scripts/replay-walks.mjs BROWSER [OPTIONS] [TEST_DIRECTORY...]
  --save          store the results as the new baseline
  --depth         also run the depth model and count mapped cells (slow)
  --height M      camera height in metres (default 1.4)
  --fov DEG       long-edge field of view (default: the assumed 69)
  --vo a=1,b=2    change odometry settings (VO_DEFAULTS in live-vo.mjs)
Without directories it replays every test in .cache/phone-tests/.`;
const usage = (problem) => {
  console.error(problem + "\n" + USAGE);
  process.exit(2);
};
const [browserPath, ...args] = process.argv.slice(2);
if (!browserPath) usage("Give the path of a Chromium browser.");
let save = false;
let withDepth = false;
const options = {};
const given = [];
const bounded = (flag, text, low, high) => {
  const value = Number(text);
  if (!(value >= low && value <= high))
    usage(`${flag} needs a number from ${low} to ${high}.`);
  return value;
};
for (let i = 0; i < args.length; i += 1) {
  const arg = args[i];
  if (arg === "--save") save = true;
  else if (arg === "--depth") withDepth = true;
  else if (arg === "--height")
    options.heightM = bounded(arg, args[(i += 1)], 0.3, 3);
  else if (arg === "--fov")
    options.longFovDeg = bounded(arg, args[(i += 1)], 10, 150);
  else if (arg === "--vo") {
    const { VO_DEFAULTS } = await import("../web/public/live-vo.mjs");
    options.vo = {};
    for (const part of (args[(i += 1)] ?? "").split(",")) {
      const [name, value] = part.split("=");
      if (!Object.hasOwn(VO_DEFAULTS, name) || !value || isNaN(Number(value)))
        usage(`Unknown odometry setting "${part}".`);
      options.vo[name] = Number(value);
    }
  } else if (arg.startsWith("-")) usage(`Unknown option ${arg}.`);
  else given.push(resolve(arg));
}
if (save && options.vo)
  usage("--save with --vo would make changed settings the baseline.");

const root = join(repo, ".cache", "phone-tests");
const walks = (
  given.length
    ? given
    : existsSync(root)
      ? readdirSync(root)
          .sort()
          .map((name) => join(root, name))
      : []
).filter((dir) => given.length || existsSync(join(dir, "report.json")));
if (!walks.length) {
  console.error("No saved phone tests in .cache/phone-tests/.");
  process.exit(2);
}

// --- Page on loopback ----------------------------------------------------
const PLACES = {
  "web/public": join(repo, "web", "public"),
  "web/scripts": join(repo, "web", "scripts"),
  "web/src/wasm": join(repo, "web", "src", "wasm"),
  "live-depth": join(repo, ".cache", "live-depth"),
};
const server = createServer((req, res) => {
  const path = req.url.split("?")[0].slice(1);
  if (path === "")
    return res
      .writeHead(200, { "Content-Type": "text/html; charset=utf-8" })
      .end("<!doctype html><title>Replay</title>");
  const at = path.lastIndexOf("/");
  const [, index] = /^walk\/(\d+)$/.exec(path.slice(0, at)) ?? [];
  const dir = index ? walks[index] : PLACES[path.slice(0, at)];
  const name = path.slice(at + 1);
  const file = dir && /^[\w][\w.-]*$/.test(name) && join(dir, name);
  if (req.method !== "GET" || !file || !existsSync(file))
    return res.writeHead(404).end();
  res.writeHead(200, {
    "Content-Type": typeOf(name) ?? "application/octet-stream",
    "Cache-Control": "no-store",
  });
  createReadStream(file).pipe(res);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const origin = "http://127.0.0.1:" + server.address().port;

// --- Results -------------------------------------------------------------
/** The numbers that are compared, from one replay. */
function measure(report, result) {
  const poses = parsePoses(result.poses.join("\n"));
  const step = (id) =>
    report.steps.find((s) => s.id === id && s.status !== "skip");
  const move = (s) =>
    s && estimateMovement(poses, Number(s.started_us), Number(s.ended_us));
  const walk = step("walk");
  const walked = move(walk);
  const still = move(step("still"));
  const round = (value) =>
    value === undefined ? null : Math.round(value * 1000) / 1000;
  return {
    measured_m: walk?.distance_m ?? null,
    estimated_m: round(walked?.meters),
    walk_note: walked?.reason ?? null,
    still_drift_m: round(still?.meters),
    still_note: still?.reason ?? null,
    poses: poses.filter((pose) => !pose.lost).length,
    lost: result.lost,
    refused: result.posesRefused,
    cells: withDepth ? result.cells : null,
    state_hash: result.stateHash,
  };
}
const walkError = (r) =>
  r.measured_m === null || r.estimated_m === null
    ? undefined
    : Math.abs(r.estimated_m - r.measured_m);

/** What got worse than the baseline by more than the tolerance. */
function regressions(now, base) {
  const worse = [];
  const lost = (key, label) => {
    if (base[key] !== null && now[key] === null)
      worse.push(label + " can no longer be estimated");
  };
  lost("estimated_m", "the walked distance");
  lost("still_drift_m", "drift while still");
  if (walkError(now) > walkError(base) + 0.05)
    worse.push(
      `distance error ${walkError(base).toFixed(2)} to ${walkError(now).toFixed(2)} m`,
    );
  if (
    base.still_drift_m !== null &&
    now.still_drift_m > base.still_drift_m + 0.05
  )
    worse.push(
      `drift while still ${base.still_drift_m.toFixed(2)} to ${now.still_drift_m.toFixed(2)} m`,
    );
  if (now.lost > base.lost)
    worse.push(`tracking losses ${base.lost} to ${now.lost}`);
  if (now.poses < base.poses * 0.9)
    worse.push(`tracked positions ${base.poses} to ${now.poses}`);
  if (base.cells !== null && now.cells !== null && now.cells < base.cells * 0.9)
    worse.push(`mapped cells ${base.cells} to ${now.cells}`);
  return worse;
}
function describe(r) {
  const walk =
    r.measured_m === null
      ? "no walk step"
      : r.estimated_m === null
        ? `walk ${r.measured_m} m: ${r.walk_note}`
        : `walked ${r.measured_m} m, estimated ${r.estimated_m.toFixed(2)} m`;
  const still =
    r.still_drift_m === null
      ? `still: ${r.still_note ?? "no still step"}`
      : `drifted ${r.still_drift_m.toFixed(2)} m while still`;
  return [
    walk,
    still,
    `${r.poses} positions, ${r.lost} losses`,
    r.cells === null ? "" : `${r.cells} cells`,
  ]
    .filter(Boolean)
    .join(" · ");
}
const commit = () => {
  try {
    return execFileSync("git", ["describe", "--always", "--dirty"], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
  } catch {
    return null;
  }
};

let failed = 0;
let worseWalks = 0;
let browser;
/* Functions passed to evaluate() run in the page. */
try {
  browser = await openBrowser(browserPath, origin);
  const { page } = browser;
  await page.send("Page.navigate", { url: origin + "/" });
  await page.until("the page", () => document.title === "Replay");
  for (const [index, dir] of walks.entries()) {
    console.log("\n" + basename(dir));
    try {
      const report = parseReport(
        readFileSync(join(dir, "report.json"), "utf8"),
      );
      const videos = report.videos.filter(
        ({ name }) =>
          /^video-\d+\.webm$/.test(name) &&
          existsSync(join(dir, name)) &&
          statSync(join(dir, name)).size,
      );
      if (videos.length !== report.videos.length || !videos.length)
        throw Error("Only complete WebM video can be replayed.");
      const problems = page.problems.length;
      await page.evaluate(
        (request) => {
          globalThis.replay = undefined;
          import("/web/scripts/replay-walk-page.mjs")
            .then(({ run }) => run(request))
            .then(
              (result) => (globalThis.replay = { result }),
              (error) => (globalThis.replay = { error: String(error) }),
            );
        },
        { walk: `/walk/${index}/`, videos, options, withDepth },
      );
      const { result, error } = await page.until(
        "the replay",
        () => globalThis.replay,
        [],
        30 * 60_000,
      );
      if (error) throw Error(error);
      if (page.problems.length > problems)
        throw Error(page.problems.slice(problems).join("; "));
      const now = measure(report, result);
      console.log("  " + describe(now));
      for (const s of result.segments)
        console.log(
          `  ${s.name}: ${s.frames} frames, ` +
            (s.p95Ms === null
              ? "NOT matched to the phone clock (recorder start only)"
              : `phone time from ${s.clock} times, spread ${s.medianMs.toFixed(1)} ms median, ${s.p95Ms.toFixed(1)} ms at 95 %` +
                (s.unsure ? ", but it may be off by a frame" : "")) +
            (s.cut ? ", cut off" : ""),
        );
      if (withDepth)
        console.log(
          `  depth on ${result.depthProvider}: ${result.depthAccepted} of ${result.depthOffered} frames placed`,
        );
      const settings = {
        height_m: options.heightM ?? null,
        fov_deg: options.longFovDeg ?? null,
      };
      const file = join(dir, "baseline.json");
      if (save) {
        writeFileSync(
          file,
          JSON.stringify(
            {
              format: "verimap-walk-baseline",
              version: 1,
              commit: commit(),
              settings,
              result: now,
            },
            null,
            2,
          ) + "\n",
        );
        console.log("  Saved as the baseline.");
        continue;
      }
      if (!existsSync(file)) {
        console.log("  No baseline yet. Store one with --save.");
        continue;
      }
      const base = JSON.parse(readFileSync(file, "utf8"));
      if (base.format !== "verimap-walk-baseline" || base.version !== 1)
        throw Error("Unknown baseline.json format.");
      if (JSON.stringify(base.settings) !== JSON.stringify(settings))
        throw Error(
          `The baseline used other settings: ${JSON.stringify(base.settings)}.`,
        );
      const worse = regressions(now, base.result);
      if (worse.length) {
        worseWalks += 1;
        console.log(
          "  Baseline: " +
            describe(base.result) +
            "\n  WORSE: " +
            worse.join("; "),
        );
      } else if (JSON.stringify(now) === JSON.stringify(base.result))
        console.log("  Identical to the baseline.");
      else
        console.log("  Changed, not worse. Baseline: " + describe(base.result));
    } catch (error) {
      failed += 1;
      console.log("  FAILED: " + error.message);
    }
  }
} catch (error) {
  failed += 1;
  console.log("FAILED: " + error.message);
} finally {
  await browser?.close();
  server.closeAllConnections();
  server.close();
}
console.log(
  `\n${walks.length} replayed, ${worseWalks} worse than the baseline, ${failed} failed.`,
);
process.exitCode = failed || worseWalks ? 1 : 0;
