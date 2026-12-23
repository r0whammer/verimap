// Summary of one guided phone test (docs/phone-test.md). Also a command:
//   node scripts/phone-test-summary.mjs [TEST_DIRECTORY]
// Without a directory it prints the newest test under .cache/phone-tests/.
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const REPORT_FORMAT = "verimap-phone-test";
export const REPORT_VERSION = 1;
const STATUSES = ["pass", "fail", "skip"];
/** A pose must be this close to a step boundary to stand for it. */
const BOUNDARY_US = 1_500_000;

const plain = (value) =>
  value !== null && typeof value === "object" && !Array.isArray(value);
const text = (value, max) => typeof value === "string" && value.length <= max;
const micros = (value) =>
  typeof value === "string" && /^(0|[1-9]\d{0,14})$/.test(value);

/** Returns the report, or throws with the first problem. */
export function parseReport(raw) {
  const report = JSON.parse(raw);
  const need = (ok, what) => {
    if (!ok) throw Error("Invalid phone test report: " + what);
  };
  need(plain(report) && report.format === REPORT_FORMAT, "format");
  need(report.version === REPORT_VERSION, "version");
  need(text(report.user_agent, 512), "user_agent");
  need(typeof report.complete === "boolean", "complete");
  need(Array.isArray(report.steps) && report.steps.length <= 32, "steps");
  for (const step of report.steps) {
    need(plain(step) && /^[a-z-]{1,32}$/.test(step.id), "step id");
    need(text(step.title, 100), "step title");
    need(STATUSES.includes(step.status), "step status");
    need(text(step.detail, 500) && text(step.note, 500), "step text");
    need(micros(step.started_us) && micros(step.ended_us), "step time");
    need(
      step.distance_m === undefined ||
        (Number.isFinite(step.distance_m) &&
          step.distance_m > 0 &&
          step.distance_m <= 100),
      "step distance",
    );
  }
  need(Array.isArray(report.videos) && report.videos.length <= 32, "videos");
  for (const video of report.videos) {
    need(
      plain(video) &&
        text(video.name, 32) &&
        text(video.mime, 100) &&
        text(video.stopped, 100),
      "video",
    );
  }
  return report;
}

/** Relative poses from desktop-poses.jsonl; unreadable lines are ignored. */
export function parsePoses(raw) {
  const poses = [];
  for (const line of raw.split("\n")) {
    if (!line) continue;
    let pose;
    try {
      pose = JSON.parse(line);
    } catch {
      continue;
    }
    if (!plain(pose) || !micros(pose.t_us)) continue;
    const p = pose.position_m;
    const placed =
      pose.tracking !== "lost" &&
      Array.isArray(p) &&
      p.length === 3 &&
      p.every(Number.isFinite);
    poses.push({
      t: Number(pose.t_us),
      lost: !placed,
      reset: pose.reset === true,
      position: placed ? p : undefined,
    });
  }
  return poses.sort((a, b) => a.t - b.t);
}

/**
 * Straight-line horizontal movement estimated between two phone times, or
 * the reason there is none. A loss or reset in between hides real motion, so
 * it gives no number instead of a wrong one.
 */
export function estimateMovement(poses, startUs, endUs) {
  const nearest = (t) =>
    poses
      .filter((p) => !p.lost && Math.abs(p.t - t) <= BOUNDARY_US)
      .sort((a, b) => Math.abs(a.t - t) - Math.abs(b.t - t))[0];
  const a = nearest(startUs);
  const b = nearest(endUs);
  if (!a || !b || a === b)
    return { reason: "no desktop position at the start or end" };
  const broken = poses.filter(
    (p) => p.t > a.t && p.t <= b.t && (p.lost || p.reset),
  ).length;
  if (broken) return { reason: "tracking was lost or restarted on the way" };
  return {
    meters: Math.hypot(
      b.position[0] - a.position[0],
      b.position[1] - a.position[1],
    ),
  };
}

// Phone-supplied text goes into a Markdown table on one line.
const cell = (value) =>
  value
    .replace(/[\p{Cc}|`<>[\]\\]/gu, " ")
    .replace(/\s+/g, " ")
    .trim();

export function summarize({ report, poses = [], build }) {
  const count = (status) =>
    report.steps.filter((step) => step.status === status).length;
  const lines = [
    "# Phone test " + (report.complete ? "complete" : "unfinished"),
    "",
    `${count("pass")} passed, ${count("fail")} failed, ${count("skip")} skipped.`,
    "",
    `- Commit: ${build?.commit ?? "unknown"}${build?.dirty ? " (with local changes)" : ""}`,
    `- Browser: ${cell(report.user_agent) || "unknown"}`,
    "",
    "| Step | Result | Detail |",
    "| --- | --- | --- |",
  ];
  for (const step of report.steps) {
    const detail = [cell(step.detail)];
    if (step.note) detail.push("Note: " + cell(step.note));
    lines.push(
      `| ${cell(step.title)} | ${step.status} | ${detail.filter(Boolean).join(". ")} |`,
    );
  }
  lines.push("", "## Desktop position estimate", "");
  const measured = report.steps.filter(
    (step) =>
      step.status !== "skip" && (step.id === "walk" || step.id === "still"),
  );
  if (!measured.length) lines.push("No still or walk step was recorded.");
  for (const step of measured) {
    const move = estimateMovement(
      poses,
      Number(step.started_us),
      Number(step.ended_us),
    );
    if (move.reason) lines.push(`- ${cell(step.title)}: ${move.reason}.`);
    else if (step.distance_m) {
      const error = move.meters - step.distance_m;
      lines.push(
        `- ${cell(step.title)}: walked ${step.distance_m} m, estimated ` +
          `${move.meters.toFixed(2)} m (${error >= 0 ? "+" : ""}${((100 * error) / step.distance_m).toFixed(0)} %).`,
      );
    } else
      lines.push(
        `- ${cell(step.title)}: drifted ${move.meters.toFixed(2)} m while still.`,
      );
  }
  const stopped = report.videos.filter((video) => video.stopped);
  if (stopped.length) {
    lines.push("", "## Incomplete video", "");
    for (const video of stopped)
      lines.push(`- ${cell(video.name)}: ${cell(video.stopped)}`);
  }
  return lines.join("\n") + "\n";
}

export function summarizeDirectory(dir) {
  const read = (name) =>
    existsSync(join(dir, name)) ? readFileSync(join(dir, name), "utf8") : "";
  const raw = read("report.json");
  if (!raw) throw Error("No report.json in " + dir);
  return summarize({
    report: parseReport(raw),
    poses: parsePoses(read("desktop-poses.jsonl")),
    build: JSON.parse(read("build.json") || "null"),
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL("../.cache/phone-tests", import.meta.url));
  const latest = () =>
    existsSync(root) &&
    readdirSync(root)
      .filter((name) => statSync(join(root, name)).isDirectory())
      .sort()
      .at(-1);
  const dir = process.argv[2] ?? (latest() && join(root, latest()));
  if (!dir) throw Error("No phone tests yet. See docs/phone-test.md.");
  console.log(dir + "\n\n" + summarizeDirectory(dir));
}
