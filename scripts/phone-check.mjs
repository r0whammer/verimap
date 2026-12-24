// Checks the built map app on an Android phone plugged in over USB
// (docs/phone-check.md). Started by scripts/phone-check.ps1:
//   node scripts/phone-check.mjs ADB [BROWSER_PACKAGE]
// It drives the phone's own browser through the DevTools protocol, with real
// touch input, rotation and screen lock. The phone loads the page from its
// own loopback through `adb reverse`, so it needs no certificate or Wi-Fi.
import { execFileSync } from "node:child_process";
import {
  createReadStream,
  existsSync,
  mkdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { appFile, typeOf } from "./site.mjs";

const [adbPath, browser = "app.vanadium.browser"] = process.argv.slice(2);
if (!adbPath || !/^[\w.]+$/.test(browser))
  throw Error("Usage: node scripts/phone-check.mjs ADB [BROWSER_PACKAGE]");
const PORT = 4192;
const DEVTOOLS = 9334;
const origin = `http://127.0.0.1:${PORT}`;
const repo = fileURLToPath(new URL("..", import.meta.url));
const dist = join(repo, "web", "dist");
if (!existsSync(join(dist, "index.html")))
  throw Error('Run "just build" in the Nix shell first.');
const fixture = JSON.parse(
  readFileSync(join(repo, "fixtures", "replay", "demo-seed-1.json"), "utf8"),
);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// --- Phone ---------------------------------------------------------------
const run = (...args) =>
  execFileSync(adbPath, args, { encoding: "utf8", timeout: 30_000 }).trim();
const devices = run("devices")
  .split("\n")
  .slice(1)
  .map((line) => line.trim().split(/\s+/))
  .filter(([id]) => id);
const ready = devices.filter(([, state]) => state === "device");
if (ready.length !== 1)
  throw Error(
    devices.some(([, state]) => state === "unauthorized")
      ? "Unlock the phone and allow USB debugging for this computer."
      : `Expected one phone over USB, found ${ready.length}.`,
  );
const adb = (...args) => run("-s", ready[0][0], ...args);
const shell = (command) => adb("shell", command);
if (
  !shell("pm list packages " + browser)
    .split(/\s+/)
    .includes("package:" + browser)
)
  throw Error(`${browser} is not installed on the phone.`);
const setting = (name) => shell(`settings get system ${name}`);
const saved = ["accelerometer_rotation", "user_rotation"].map((name) => [
  name,
  setting(name),
]);
const rotate = (quarter) => {
  shell("settings put system accelerometer_rotation 0");
  shell("settings put system user_rotation " + quarter);
};
const wake = () => shell("input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard");

// --- Page over DevTools --------------------------------------------------
async function connect(target) {
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = () => reject(Error("DevTools connection refused."));
  });
  const waiting = new Map();
  const problems = [];
  let id = 0;
  socket.onclose = () => {
    for (const { reject } of waiting.values())
      reject(Error("The phone's browser closed the page."));
    waiting.clear();
  };
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (message.id) {
      const call = waiting.get(message.id);
      waiting.delete(message.id);
      if (message.error) call?.reject(Error(message.error.message));
      else call?.resolve(message.result);
    } else if (message.method === "Runtime.exceptionThrown") {
      const { exceptionDetails: e } = message.params;
      problems.push(e.exception?.description ?? e.text);
    } else if (
      message.method === "Runtime.consoleAPICalled" &&
      message.params.type === "error"
    ) {
      problems.push(
        message.params.args.map((a) => a.value ?? a.description).join(" "),
      );
    } else if (message.method === "Network.requestWillBeSent") {
      const { url } = message.params.request;
      if (!/^(data|blob):/.test(url) && !url.startsWith(origin + "/"))
        problems.push("External request: " + url);
    }
  };
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const own = ++id;
      const timer = setTimeout(() => {
        waiting.delete(own);
        reject(Error(method + " timed out on the phone."));
      }, 30_000);
      const settle = (done) => (value) => {
        clearTimeout(timer);
        done(value);
      };
      waiting.set(own, { resolve: settle(resolve), reject: settle(reject) });
      socket.send(JSON.stringify({ id: own, method, params }));
    });
  for (const domain of ["Page", "Runtime", "Network"])
    await send(domain + ".enable");
  const evaluate = async (fn, ...args) => {
    const result = await send("Runtime.evaluate", {
      expression: `(${fn})(...${JSON.stringify(args)})`,
      awaitPromise: true,
      returnByValue: true,
    });
    if (result.exceptionDetails)
      throw Error(
        result.exceptionDetails.exception?.description ?? "Page error",
      );
    return result.result.value;
  };
  return { send, evaluate, problems, close: () => socket.close() };
}

let page;
/* Functions passed to evaluate() run in the phone's page. */
/* global document, innerWidth, innerHeight, requestAnimationFrame */
async function until(what, fn, args = [], ms = 30_000) {
  const end = Date.now() + ms;
  for (;;) {
    const value = await page.evaluate(fn, ...args);
    if (value) return value;
    if (Date.now() > end) throw Error("Timed out waiting for " + what);
    await sleep(200);
  }
}
const text = (id) =>
  page.evaluate(
    (id) => document.querySelector(`[data-testid="${id}"]`)?.textContent ?? "",
    id,
  );
const waitText = (id, wanted, ms) =>
  until(
    `${id} "${wanted}"`,
    (id, wanted) =>
      document
        .querySelector(`[data-testid="${id}"]`)
        ?.textContent.includes(wanted),
    [id, wanted],
    ms,
  );

const touch = (type, points) =>
  page.send("Input.dispatchTouchEvent", {
    type,
    touchPoints: points.map(([x, y], id) => ({ x, y, id })),
  });
async function tapAt(x, y) {
  await touch("touchStart", [[x, y]]);
  await touch("touchEnd", []);
}
async function gesture(from, to, steps = 12) {
  await touch("touchStart", from);
  for (let i = 1; i <= steps; i += 1) {
    await touch(
      "touchMove",
      from.map(([x, y], f) => [
        x + ((to[f][0] - x) * i) / steps,
        y + ((to[f][1] - y) * i) / steps,
      ]),
    );
    await sleep(16);
  }
  await touch("touchEnd", []);
}
const taps = [];
/** Taps an enabled button by its text and waits for the click it causes, as a
 * person would. Fails if something covers it. */
async function tap(name) {
  const point = await until(
    "button " + name,
    async (name) => {
      const button = [...document.querySelectorAll("button")].find(
        (b) =>
          !b.disabled &&
          b.getClientRects().length &&
          (b.textContent.trim() === name ||
            b.getAttribute("aria-label") === name),
      );
      if (!button) return null;
      button.scrollIntoView({ block: "nearest" });
      await new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
      const r = button.getBoundingClientRect();
      const [x, y] = [r.x + r.width / 2, r.y + r.height / 2];
      const hit = document.elementFromPoint(x, y);
      globalThis.tapped = undefined;
      button.addEventListener(
        "click",
        () => (globalThis.tapped = performance.now()),
        { once: true },
      );
      addEventListener("touchend", (e) => (globalThis.lifted = e.timeStamp), {
        once: true,
        capture: true,
      });
      return { x, y, covered: !(hit && button.contains(hit)) };
    },
    [name],
  );
  if (point.covered) throw Error(`Button "${name}" is covered or off screen.`);
  await tapAt(point.x, point.y);
  taps.push(
    await until(
      "the click on " + name,
      () =>
        globalThis.tapped && Math.max(1, globalThis.tapped - globalThis.lifted),
      [],
      5000,
    ),
  );
}
const setValue = (selector, value) =>
  page.evaluate(
    (selector, value) => {
      const element = document.querySelector(selector);
      Object.getOwnPropertyDescriptor(
        Object.getPrototypeOf(element),
        "value",
      ).set.call(element, value);
      element.dispatchEvent(
        new Event(element.tagName === "SELECT" ? "change" : "input", {
          bubbles: true,
        }),
      );
    },
    selector,
    value,
  );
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
const out = join(
  repo,
  ".cache",
  "phone-checks",
  new Date().toISOString().replace(/[-:]/g, "").slice(0, 15),
);
mkdirSync(out, { recursive: true });
const results = [];
async function screenshot(name) {
  const png = execFileSync(
    adbPath,
    ["-s", ready[0][0], "exec-out", "screencap", "-p"],
    { maxBuffer: 64 * 1024 * 1024 },
  );
  writeFileSync(join(out, name + ".png"), png);
}
async function check(name, fn) {
  if (results[0]?.status === "FAIL") return; // Nothing works without the app.
  const started = Date.now();
  const before = page?.problems.length ?? 0;
  let status = "pass";
  let detail;
  try {
    detail = (await fn()) ?? "";
    const problems = page.problems.slice(before);
    if (problems.length) throw Error("Page errors: " + problems.join("; "));
  } catch (error) {
    status = "FAIL";
    detail = error.message.slice(0, 500);
  }
  await screenshot(
    String(results.length + 1).padStart(2, "0") +
      "-" +
      name.toLowerCase().replace(/\W+/g, "-"),
  ).catch(() => {});
  results.push({ name, status, detail, ms: Date.now() - started });
  console.log(
    `${status}  ${name}${detail ? ": " + detail : ""} (${((Date.now() - started) / 1000).toFixed(1)} s)`,
  );
}

let target;
let info = {};
try {
  wake();
  rotate(0);
  shell(
    `am start -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -p ${browser}`,
  );
  adb("reverse", `tcp:${PORT}`, `tcp:${PORT}`);
  adb("forward", `tcp:${DEVTOOLS}`, "localabstract:chrome_devtools_remote");
  const devtools = `http://127.0.0.1:${DEVTOOLS}/json/`;
  for (let i = 0; !target; i += 1) {
    try {
      target = await (
        await fetch(devtools + "new?about:blank", {
          method: "PUT",
          signal: AbortSignal.timeout(5000),
        })
      ).json();
    } catch (error) {
      if (i >= 20)
        throw Error(
          "The phone's browser does not accept DevTools: " + error.message,
        );
      await sleep(500);
    }
  }
  // Chromium browsers share one DevTools name: make sure this is the right one.
  const version = await (
    await fetch(devtools + "version", { signal: AbortSignal.timeout(5000) })
  ).json();
  if (version["Android-Package"] !== browser)
    throw Error(
      `DevTools answered for ${version["Android-Package"]}, not ${browser}. Close the other browser.`,
    );
  page = await connect(target);
  await page.send("Page.bringToFront");
  // Every run starts like a first visit. Only this test origin is cleared.
  await page.send("Storage.clearDataForOrigin", {
    origin,
    storageTypes: "all",
  });
  info = {
    model: shell("getprop ro.product.model"),
    os: `Android ${shell("getprop ro.build.version.release")}, build ${shell("getprop ro.build.version.incremental")}`,
    browser: (await page.send("Browser.getVersion")).product,
    battery: /temperature: (\d+)/.exec(shell("dumpsys battery"))?.[1] / 10,
    commit: execFileSync("git", ["describe", "--always", "--dirty"], {
      cwd: repo,
      encoding: "utf8",
    }).trim(),
  };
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
    const sorted = [...taps].sort((a, b) => a - b);
    const at = (q) =>
      sorted[
        Math.min(sorted.length - 1, Math.floor(q * sorted.length))
      ].toFixed(0);
    return `${taps.length} taps, median ${at(0.5)} ms, slowest ${at(1)} ms (no pass limit)`;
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
  results.push({ name: "Run", status: "FAIL", detail: error.message, ms: 0 });
  console.log("FAIL  " + error.message);
} finally {
  writeFileSync(
    join(out, "report.json"),
    JSON.stringify(
      { format: "verimap-phone-check", version: 1, ...info, results },
      null,
      2,
    ) + "\n",
  );
  const quiet = (fn) => {
    try {
      fn();
    } catch {
      // Best effort: the phone may be unplugged.
    }
  };
  page?.close();
  if (target)
    await fetch(`http://127.0.0.1:${DEVTOOLS}/json/close/${target.id}`, {
      signal: AbortSignal.timeout(3000),
    }).catch(() => {});
  for (const [name, value] of saved)
    quiet(() =>
      shell(
        /^\d+$/.test(value)
          ? `settings put system ${name} ${value}`
          : `settings delete system ${name}`,
      ),
    );
  quiet(() => adb("forward", "--remove", `tcp:${DEVTOOLS}`));
  if (run("-s", ready[0][0], "reverse", "--list").includes(`tcp:${PORT}`))
    quiet(() => adb("reverse", "--remove", `tcp:${PORT}`));
  server.closeAllConnections();
  server.close();
}
const failed = results.filter((r) => r.status !== "pass").length;
console.log(
  `\n${results.length - failed} passed, ${failed} failed. Screenshots and report: ${out}`,
);
process.exitCode = failed ? 1 : 0;
