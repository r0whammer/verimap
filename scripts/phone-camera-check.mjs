// Runs the guided phone test (docs/phone-test.md) by itself: camera.html on an
// Android phone plugged in over USB, live.html in a headless Edge on this
// computer (docs/phone-check.md). Started by scripts/phone-check.ps1 -Camera:
//   node scripts/phone-camera-check.mjs ADB CERT_DIRECTORY EDGE [BROWSER_PACKAGE]
// The phone loads the page from its own loopback through `adb reverse`. Video
// and sensors go over Wi-Fi: this computer connects out to the phone, so the
// firewall needs no change.
import { spawn } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseRecording } from "../web/public/live-record.mjs";
import { connect, createRun, openPhone, repo, sleep } from "./phone-lib.mjs";

const [adbPath, certs, edgePath, browser = "app.vanadium.browser"] =
  process.argv.slice(2);
if (!edgePath || !/^[\w.]+$/.test(browser))
  throw Error(
    "Usage: node scripts/phone-camera-check.mjs ADB CERT_DIRECTORY EDGE [BROWSER_PACKAGE]",
  );
const PORT = 4193;
const origin = `https://127.0.0.1:${PORT}`;
const phone = openPhone(adbPath, browser);
const { adb, shell, rotate, wake } = phone;
const LOCK_MS = 10_000;

const root = join(repo, ".cache", "phone-tests");
const saved = () => (existsSync(root) ? readdirSync(root) : []);
const before = new Set(saved());

let page;
let desktop;
let info = {};
const { check, fail, finish, results } = createRun(
  "verimap-phone-camera-check",
  phone,
  () => [...(page?.problems ?? []), ...(desktop?.problems ?? [])],
  { stopOnFailure: true }, // Each step of the guide needs the one before.
);

/* Functions passed to evaluate() run in a page. */
/* global document */
const textOf = (tab, selector) =>
  tab.evaluate(
    (selector) => document.querySelector(selector)?.textContent.trim() ?? "",
    selector,
  );
/** Waits for a step of the guide, or for the guide to report a failure. */
async function step(title, ms = 30_000) {
  const shown = () =>
    page.evaluate(() =>
      ["#guide-title", "#guide-live"].map(
        (selector) => document.querySelector(selector).textContent,
      ),
    );
  const end = Date.now() + ms;
  for (;;) {
    const [now, live] = await shown();
    if (now === title) return;
    if (live.startsWith("fail: ") || now === "Not saved" || Date.now() > end)
      throw Error(
        `"${title}" was not reached. The phone shows: ${now}. ${live}`,
      );
    await sleep(200);
  }
}
const desktopFrames = () =>
  desktop.evaluate(() => {
    const video = document.querySelector("video");
    return {
      frames: video.getVideoPlaybackQuality().totalVideoFrames,
      width: video.videoWidth,
      height: video.videoHeight,
      at: performance.now(),
    };
  });

// --- Server and desktop browser on this computer --------------------------
const children = [];
const profile = mkdtempSync(join(tmpdir(), "verimap-edge-"));
async function startServer() {
  const server = spawn(
    process.execPath,
    ["scripts/live-server.mjs", "127.0.0.1", String(PORT), certs],
    { cwd: repo, stdio: ["ignore", "pipe", "pipe"] },
  );
  children.push(server);
  let log = "";
  server.stderr.on("data", (data) => (log += data));
  await new Promise((resolve, reject) => {
    server.stdout.on("data", (data) => {
      if (String(data).includes("Viewer ")) resolve();
    });
    server.once("exit", () => reject(Error("The server stopped. " + log)));
  });
}
async function startDesktop() {
  children.push(
    spawn(
      edgePath,
      [
        "--headless=new",
        "--remote-debugging-port=0",
        "--user-data-dir=" + profile,
        // The certificate is self-signed; this profile exists for one run.
        "--ignore-certificate-errors",
        "--no-first-run",
        "about:blank",
      ],
      { stdio: "ignore" },
    ),
  );
  const portFile = join(profile, "DevToolsActivePort");
  for (let i = 0; !existsSync(portFile); i += 1) {
    if (i > 100) throw Error("Edge did not start.");
    await sleep(200);
  }
  const port = readFileSync(portFile, "utf8").split("\n")[0];
  const targets = await (
    await fetch(`http://127.0.0.1:${port}/json/list`)
  ).json();
  return connect(
    targets.find((target) => target.type === "page"),
    origin,
  );
}

try {
  await startServer();
  desktop = await startDesktop();
  for (const name of [
    "CAMERA",
    "ACCESS_COARSE_LOCATION",
    "ACCESS_FINE_LOCATION",
  ])
    shell(`pm grant ${browser} android.permission.${name}`);
  page = await phone.openTab(origin);
  adb("reverse", `tcp:${PORT}`, `tcp:${PORT}`);
  // Only this DevTools session accepts the self-signed certificate.
  await page.send("Security.setIgnoreCertificateErrors", { ignore: true });
  await page.send("Browser.grantPermissions", {
    origin,
    permissions: ["videoCapture", "geolocation", "sensors", "wakeLockScreen"],
  });
  info = await phone.describe(page);
  console.log(
    `${info.model}, ${info.os}, ${info.browser}, battery ${info.battery} °C\n`,
  );

  await check("Open the pairing link", async () => {
    await desktop.send("Page.navigate", { url: origin + "/live.html?test=1" });
    const link = await desktop.until("pairing link", () => {
      const link = document.querySelector("#url")?.textContent ?? "";
      return /#code=\d{6}&test=1$/.test(link) && link;
    });
    await page.send("Page.navigate", { url: link });
    await page.until(
      "the guide",
      () =>
        document.querySelector("#guide")?.hidden === false &&
        document.querySelector("#stream")?.disabled === false,
    );
  });
  await check("Connect over Wi-Fi", async () => {
    const start = Date.now();
    await page.tap("Start streaming");
    await step("Check the desktop video");
    return `live in ${((Date.now() - start) / 1000).toFixed(1)} s`;
  });
  await check("Video on the desktop", async () => {
    await desktop.until(
      "desktop video",
      () => document.querySelector("video").videoWidth > 0,
    );
    const a = await desktopFrames();
    await sleep(4000);
    const b = await desktopFrames();
    const fps = (1000 * (b.frames - a.frames)) / (b.at - a.at);
    if (!(fps >= 5)) throw Error(`Only ${fps.toFixed(1)} frames/s arrive.`);
    const light = await desktop.evaluate(() => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 32;
      const context = canvas.getContext("2d");
      context.drawImage(document.querySelector("video"), 0, 0, 32, 32);
      const { data } = context.getImageData(0, 0, 32, 32);
      let sum = 0;
      for (let i = 0; i < data.length; i += 4) sum += data[i + 1];
      return sum / 1024;
    });
    await page.tap("Pass");
    return (
      `${b.width}×${b.height} at ${fps.toFixed(0)} frames/s` +
      (light < 8 ? ", but the picture is almost black" : "")
    );
  });
  await check("Motion sensors", async () => {
    // Browsers report orientation only when it changes, so a phone lying still
    // may never send enough of it to pass the guide's step.
    let skipped = "";
    try {
      await step("GPS", 10_000);
    } catch (error) {
      const sending = await textOf(page, "#sensor-status");
      if (!/Motion: sending.*Orientation: sending/s.test(sending)) throw error;
      await page.tap("Skip");
      await step("GPS");
      skipped =
        "both sensors send, step skipped because the phone lies still; ";
    }
    const received = await textOf(desktop, "#sensors");
    const counts = /\d+ accepted · \d+ rejected · \d+ lost/.exec(received)?.[0];
    if (!counts?.includes(" 0 rejected"))
      throw Error("The desktop reports: " + received);
    return skipped + "desktop: " + counts;
  });
  await check("GPS", async () => {
    // Indoors there may be no fix, which is not a fault of the app.
    try {
      await step("Rotate to landscape", 20_000);
      return "fix received";
    } catch (error) {
      const live = await textOf(page, "#guide-live");
      if (!live.startsWith("Waiting for a fix")) throw error;
      await page.tap("Skip");
      await step("Rotate to landscape");
      return "skipped, no fix within 20 s";
    }
  });
  await check("Rotate the phone", async () => {
    rotate(1);
    await step("Rotate back to portrait");
    rotate(0);
    await step("Hold still");
  });
  await check("Hold still", async () => {
    await page.tap("Start");
    const result = await page.until(
      "still result",
      () =>
        /^(pass|fail): .*/.exec(
          document.querySelector("#guide-live").textContent,
        )?.[0],
    );
    if (!result.startsWith("pass")) throw Error(result);
    await page.tap("Continue");
    // A phone on a desk cannot walk.
    await step("Walk a measured line");
    await page.tap("Skip");
    await step("Lock and unlock");
    return result.slice(6);
  });
  await check("Lock during the call", async () => {
    shell("input keyevent KEYCODE_SLEEP");
    await desktop.until(
      '"Phone paused" on the desktop',
      () => document.querySelector("#status").textContent === "Phone paused",
      [],
      8000,
    );
    await sleep(LOCK_MS);
    const { frames } = await desktopFrames();
    wake();
    await desktop.until(
      "new video after unlocking",
      (frames) =>
        document.querySelector("video").getVideoPlaybackQuality()
          .totalVideoFrames >
        frames + 5,
      [frames],
      10_000,
    );
    await step("Test saved");
    const gap = await textOf(desktop, "#phone-gap");
    return gap || "resumed";
  });
  await check("Saved recording", async () => {
    const added = saved().filter((name) => !before.has(name));
    if (added.length !== 1)
      throw Error(`Expected one saved test, found ${added.length}.`);
    const dir = join(root, added[0]);
    const read = (name) => readFileSync(join(dir, name), "utf8");
    const report = JSON.parse(read("report.json"));
    const failed = report.steps.filter((s) => s.status === "fail");
    if (!report.complete || report.steps.length !== 9 || failed.length)
      throw Error("The test is incomplete or has failed steps: " + dir);
    if (report.videos.length !== 2)
      throw Error(
        `Expected a video before and after the lock, found ${report.videos.length}.`,
      );
    let bytes = 0;
    for (const video of report.videos) {
      const { size } = statSync(join(dir, video.name));
      if (video.stopped || size < 10_000)
        throw Error(`${video.name}: ${video.stopped || size + " bytes"}`);
      bytes += size;
    }
    const kinds = {};
    for (const { data } of parseRecording(read("sensors.jsonl")).messages) {
      const { kind } = JSON.parse(data);
      kinds[kind] = (kinds[kind] ?? 0) + 1;
    }
    for (const kind of [
      "hello",
      "motion",
      "orientation",
      "screen",
      "visibility",
    ])
      if (!kinds[kind]) throw Error(`No ${kind} messages were recorded.`);
    const frames = read("frames.jsonl").trim().split("\n").length;
    return `${(bytes / 1e6).toFixed(1)} MB video, ${frames} frame times, ${kinds.motion} motion messages`;
  });
} catch (error) {
  fail(error);
} finally {
  page?.close();
  await phone.close();
  try {
    adb("reverse", "--remove", `tcp:${PORT}`);
  } catch {
    // The phone may be unplugged.
  }
  await desktop?.send("Browser.close").catch(() => {});
  for (const child of children) child.kill();
  await sleep(500);
  rmSync(profile, {
    recursive: true,
    force: true,
    maxRetries: 10,
    retryDelay: 300,
  });
}
finish(info);
// The recording shows the room, so keep it only to look into a failure.
for (const name of saved().filter((name) => !before.has(name))) {
  if (results.every((r) => r.status === "pass"))
    rmSync(join(root, name), { recursive: true, force: true });
  else console.log("Recording kept: " + join(root, name));
}
