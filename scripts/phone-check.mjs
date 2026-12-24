// Checks the built map app on an Android phone plugged in over USB
// (docs/phone-check.md). Started by scripts/phone-check.ps1:
//   node scripts/phone-check.mjs ADB [BROWSER_PACKAGE]
// It drives the phone's own browser through the DevTools protocol, with real
// touch input, rotation and screen lock. The phone loads the page from its
// own loopback through `adb reverse`, so it needs no certificate or Wi-Fi.
import { createReadStream, existsSync, readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { createRun, openPhone, repo, sleep } from "./phone-lib.mjs";
import { appFile, typeOf } from "./site.mjs";

const [adbPath, browser = "app.vanadium.browser"] = process.argv.slice(2);
if (!adbPath || !/^[\w.]+$/.test(browser))
  throw Error("Usage: node scripts/phone-check.mjs ADB [BROWSER_PACKAGE]");
const PORT = 4192;
const origin = `http://127.0.0.1:${PORT}`;
const dist = join(repo, "web", "dist");
if (!existsSync(join(dist, "index.html")))
  throw Error('Run "just build" in the Nix shell first.');
const fixture = JSON.parse(
  readFileSync(join(repo, "fixtures", "replay", "demo-seed-1.json"), "utf8"),
);
const phone = openPhone(adbPath, browser);
const { adb, shell, rotate, wake } = phone;

let page;
/* Functions passed to evaluate() run in the phone's page. */
/* global document, innerWidth, innerHeight, requestAnimationFrame */
const until = (...args) => page.until(...args);
const waitText = (...args) => page.waitText(...args);
const tap = (...args) => page.tap(...args);
const tapAt = (...args) => page.tapAt(...args);
const gesture = (...args) => page.gesture(...args);
const setValue = (...args) => page.setValue(...args);
const speed = (value) => setValue(".speed select", value);
const tick = () =>
  page.evaluate(() =>
    Number(document.querySelector('[data-testid="scene-time"]').dataset.tick),
  );

/** The part of the map that nothing covers, in CSS pixels. */
const mapArea = () =>
  page.evaluate(() => {
    const canvas = document.querySelector(".map canvas");
    const r = canvas.getBoundingClientRect();
    const x = r.x + r.width / 2;
    const free = [];
    for (let y = r.top + 2; y < r.bottom; y += 4)
      if (document.elementFromPoint(x, y) === canvas) free.push(y);
    return {
      x,
      center: r.y + r.height / 2,
      top: free[0],
      bottom: free.at(-1),
      width: r.width,
    };
  });
async function picture() {
  const { x, top, bottom, width } = await mapArea();
  const { data } = await page.send("Page.captureScreenshot", {
    format: "png",
    clip: {
      x: x - width / 4,
      y: top,
      width: width / 2,
      height: bottom - top,
      scale: 1,
    },
  });
  return data;
}
/** The map once two pictures in a row match: rendering has settled. */
async function settledPicture() {
  let last = await picture();
  for (let i = 0; i < 20; i += 1) {
    await sleep(400);
    const next = await picture();
    if (next === last) return next;
    last = next;
  }
  throw Error("The map never stopped changing while idle.");
}
async function stateHash() {
  await tap("Compute state hash");
  return until("state hash", () =>
    document.querySelector('[data-testid="state-hash"]')?.textContent.trim(),
  );
}

// --- Server on this computer --------------------------------------------
const server = createServer((req, res) => {
  const file = req.method === "GET" && appFile(req.url.split("?")[0].slice(1));
  const path = file && join(dist, file);
  if (!path || !existsSync(path) || !statSync(path).isFile())
    return res.writeHead(404).end();
  res.writeHead(200, {
    "Content-Type": typeOf(file),
    "Cache-Control": "no-cache",
  });
  createReadStream(path).pipe(res);
});
await new Promise((resolve, reject) => {
  server.once("error", reject);
  server.listen(PORT, "127.0.0.1", resolve);
});

// --- Checks --------------------------------------------------------------
const { check, screenshot, fail, finish } = createRun(
  "verimap-phone-check",
  phone,
  () => page?.problems ?? [],
);
let info = {};
try {
  page = await phone.openTab(origin);
  adb("reverse", `tcp:${PORT}`, `tcp:${PORT}`);
  // Every run starts like a first visit. Only this test origin is cleared.
  await page.send("Storage.clearDataForOrigin", {
    origin,
    storageTypes: "all",
  });
  info = await phone.describe(page);
  console.log(
    `${info.model}, ${info.os}, ${info.browser}, battery ${info.battery} °C\n`,
  );

  await check("Load the app", async () => {
    const start = Date.now();
    await page.send("Page.navigate", { url: origin + "/" });
    await until(
      "page",
      () => !!document.querySelector('[data-testid="core-status"]'),
    );
    if (await page.evaluate(() => typeof WebAssembly === "undefined"))
      throw Error(
        "WebAssembly is off. Allow JavaScript JIT for 127.0.0.1 once (docs/phone-check.md).",
      );
    await waitText("core-status", "Ready", 60_000);
    await until("map", () => !!document.querySelector(".map canvas"));
    if (!(await page.evaluate(() => globalThis.isSecureContext)))
      throw Error("Not a secure context.");
    return `ready in ${((Date.now() - start) / 1000).toFixed(1)} s`;
  });
  await check("Graphics hardware", () =>
    page.evaluate(() => {
      const gl = document.createElement("canvas").getContext("webgl2");
      if (!gl) throw Error("WebGL 2 is unavailable.");
      const name = gl.getExtension("WEBGL_debug_renderer_info");
      const renderer = gl.getParameter(
        name ? name.UNMASKED_RENDERER_WEBGL : gl.RENDERER,
      );
      if (/swiftshader|llvmpipe/i.test(renderer))
        throw Error("Software rendering: " + renderer);
      return renderer;
    }),
  );
  await check("Touch targets", async () => {
    const small = await page.evaluate(() =>
      [...document.querySelectorAll("button")]
        .filter((b) => b.getClientRects().length)
        .map((b) => [b.textContent.trim(), b.getBoundingClientRect()])
        .filter(([, r]) => r.width < 43.9 || r.height < 43.9)
        .map(
          ([name, r]) => `${name} ${r.width.toFixed(0)}×${r.height.toFixed(0)}`,
        ),
    );
    if (small.length) throw Error("Under 44 px: " + small.join(", "));
  });
  await check("Pan and pinch", async () => {
    const start = await settledPicture();
    const { x, top, bottom } = await mapArea();
    const y = (top + bottom) / 2;
    await gesture([[x - 50, y]], [[x + 50, y]]);
    const panned = await settledPicture();
    if (panned === start) throw Error("One-finger pan did not move the map.");
    await gesture(
      [
        [x - 25, y],
        [x + 25, y],
      ],
      [
        [x - 110, y],
        [x + 110, y],
      ],
    );
    if ((await settledPicture()) === panned)
      throw Error("Pinch did not zoom the map.");
    await tap("Home");
    await settledPicture();
  });
  await check("Switch 2D and 3D", async () => {
    await tap("2D");
    await waitText("view-mode", "2D");
    await tap("3D");
    await waitText("view-mode", "3D");
  });
  await check("Play and select a track", async () => {
    await speed("1");
    await tap("Play");
    await until(
      "tick 40",
      () =>
        Number(
          document.querySelector('[data-testid="scene-time"]').dataset.tick,
        ) >= 40,
      [],
      60_000,
    );
    await tap("Pause");
    const row = await until("track list", () =>
      [...document.querySelectorAll('[aria-label="Tracks"] button')]
        .map((b) => b.textContent.trim())
        .find((t) => t.includes("trk:2")),
    );
    await tap(row);
    await waitText("selection-title", "trk:2");
    await tap("Center on map");
    await settledPicture();
    // Clear the selection, then pick the same track on the map itself.
    await page.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      key: "Escape",
      code: "Escape",
      windowsVirtualKeyCode: 27,
    });
    await until(
      "no selection",
      () =>
        !/trk:/.test(
          document.querySelector('[data-testid="selection-title"]')
            ?.textContent ?? "",
        ),
    );
    const { x, center } = await mapArea();
    await tapAt(x, center);
    await waitText("selection-title", "trk:2", 5000);
  });
  await check("Rotate the phone", async () => {
    const wide = () => innerWidth > innerHeight;
    rotate(1);
    await until("landscape", wide);
    await sleep(1000);
    const problem = await page.evaluate(() => {
      if (document.documentElement.scrollWidth > innerWidth + 1)
        return "The page scrolls sideways.";
      return document.querySelector(".map canvas").getBoundingClientRect()
        .height < 100
        ? "The map is too small."
        : "";
    });
    await screenshot("landscape");
    rotate(0);
    await until("portrait", () => innerWidth < innerHeight);
    if (problem) throw Error("Landscape: " + problem);
    await waitText("selection-title", "trk:2");
  });
  await check("Lock and unlock", async () => {
    const before = [await tick(), await stateHash()];
    shell("input keyevent KEYCODE_SLEEP");
    await sleep(10_000);
    wake();
    await sleep(1500);
    if (!(await page.evaluate(() => document.visibilityState === "visible")))
      throw Error("The page did not return after unlocking.");
    const after = [await tick(), await stateHash()];
    if (before.join() !== after.join())
      throw Error(`State changed: ${before} to ${after}`);
    await tap("2D");
    await waitText("view-mode", "2D");
    await tap("3D");
    await waitText("view-mode", "3D");
  });
  await check("Replay matches native Rust", async () => {
    const { tick: wanted, state_hash: hash } = fixture.checkpoints.find(
      (c) => c.tick === 300,
    );
    await speed("10");
    await tap("Play");
    await until(
      "tick 300",
      (t) =>
        Number(
          document.querySelector('[data-testid="scene-time"]').dataset.tick,
        ) >= t,
      [wanted],
      120_000,
    );
    await tap("Pause");
    await sleep(2000);
    await setValue(".scrubber", String(wanted));
    await until(
      "review",
      (t) =>
        Number(
          document.querySelector('[data-testid="scene-time"]').dataset.tick,
        ) === t,
      [wanted],
    );
    const got = await stateHash();
    if (got !== hash)
      throw Error(`Tick ${wanted} gave ${got}, native gives ${hash}`);
    if (
      await page.evaluate(() =>
        [...document.querySelectorAll("button")].some(
          (b) => b.textContent.trim() === "Return to live",
        ),
      )
    )
      await tap("Return to live");
    return hash;
  });
  await check("Frame rate while panning", async () => {
    await tap("Play");
    const { x, top, bottom } = await mapArea();
    const y = (top + bottom) / 2;
    await page.evaluate(() => {
      const f = (globalThis.frames_ = {
        n: 0,
        on: true,
        start: performance.now(),
        worst: 0,
        last: performance.now(),
      });
      const step = (now) => {
        f.n += 1;
        f.worst = Math.max(f.worst, now - f.last);
        f.last = now;
        if (f.on) requestAnimationFrame(step);
      };
      requestAnimationFrame(step);
    });
    for (let i = 0; i < 6; i += 1)
      await gesture([[x - 60, y]], [[x + 60 * (i % 2 ? 1 : -1), y + 30]], 40);
    const fps = await page.evaluate(() => {
      const f = globalThis.frames_;
      f.on = false;
      return {
        fps: (1000 * f.n) / (performance.now() - f.start),
        worst: f.worst,
      };
    });
    await tap("Pause");
    return `${fps.fps.toFixed(0)} page frames/s, longest gap ${fps.worst.toFixed(0)} ms (no pass limit)`;
  });
  await check("Tap response", () => {
    const sorted = [...page.taps].sort((a, b) => a - b);
    const at = (q) =>
      sorted[
        Math.min(sorted.length - 1, Math.floor(q * sorted.length))
      ].toFixed(0);
    return `${page.taps.length} taps, median ${at(0.5)} ms, slowest ${at(1)} ms (no pass limit)`;
  });
  await check("Start offline", async () => {
    // The first visit fills the cache; the page says so after a reload.
    await until(
      "offline copy",
      async () => !!(await navigator.serviceWorker.ready).active,
      [],
      120_000,
    );
    await page.send("Page.reload");
    await waitText("core-status", "Ready", 60_000);
    await waitText("offline-status", "Available offline", 120_000);
    adb("reverse", "--remove", `tcp:${PORT}`);
    await page.send("Page.navigate", { url: "about:blank" });
    await page.send("Page.navigate", { url: origin + "/" });
    await waitText("core-status", "Ready", 60_000);
    await until("map", () => !!document.querySelector(".map canvas"));
    // The recovered session is still there.
    const at = await until("saved session", () =>
      Number(
        document.querySelector('[data-testid="scene-time"]')?.dataset.tick,
      ),
    );
    if (!(at >= 300))
      throw Error("The saved session was not recovered (tick " + at + ").");
    return `recovered at tick ${at}`;
  });
} catch (error) {
  fail(error);
} finally {
  page?.close();
  await phone.close();
  try {
    if (adb("reverse", "--list").includes(`tcp:${PORT}`))
      adb("reverse", "--remove", `tcp:${PORT}`);
  } catch {
    // The phone may be unplugged.
  }
  server.closeAllConnections();
  server.close();
}
finish(info);
