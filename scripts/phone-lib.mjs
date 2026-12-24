// Shared parts of the USB phone checks (docs/phone-check.md): adb, a small
// DevTools client that drives a page with touch input, and the check runner.
import { execFileSync, spawn } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const repo = fileURLToPath(new URL("..", import.meta.url));
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const DEVTOOLS = 9334;

/** The one phone connected over USB, with `browser` installed. */
export function openPhone(adbPath, browser) {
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
  const wake = () =>
    shell("input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard");
  const screencap = () =>
    execFileSync(adbPath, ["-s", ready[0][0], "exec-out", "screencap", "-p"], {
      maxBuffer: 64 * 1024 * 1024,
    });
  let tab;

  /** Opens a blank tab in the phone's browser and attaches to it. */
  async function openTab(origin) {
    wake();
    rotate(0);
    shell(
      `am start -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -p ${browser}`,
    );
    adb("forward", `tcp:${DEVTOOLS}`, "localabstract:chrome_devtools_remote");
    const devtools = `http://127.0.0.1:${DEVTOOLS}/json/`;
    for (let i = 0; !tab; i += 1) {
      try {
        tab = await (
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
    const page = await connect(tab, origin);
    await page.send("Page.bringToFront");
    return page;
  }
  async function describe(page) {
    return {
      model: shell("getprop ro.product.model"),
      os: `Android ${shell("getprop ro.build.version.release")}, build ${shell("getprop ro.build.version.incremental")}`,
      browser: (await page.send("Browser.getVersion")).product,
      battery: /temperature: (\d+)/.exec(shell("dumpsys battery"))?.[1] / 10,
      commit: execFileSync("git", ["describe", "--always", "--dirty"], {
        cwd: repo,
        encoding: "utf8",
      }).trim(),
    };
  }
  /** Closes the tab and puts back the rotation settings. */
  async function close() {
    if (tab)
      await fetch(`http://127.0.0.1:${DEVTOOLS}/json/close/${tab.id}`, {
        signal: AbortSignal.timeout(3000),
      }).catch(() => {});
    const quiet = (fn) => {
      try {
        fn();
      } catch {
        // Best effort: the phone may be unplugged.
      }
    };
    for (const [name, value] of saved)
      quiet(() =>
        shell(
          /^\d+$/.test(value)
            ? `settings put system ${name} ${value}`
            : `settings delete system ${name}`,
        ),
      );
    quiet(() => adb("forward", "--remove", `tcp:${DEVTOOLS}`));
  }
  return { adb, shell, rotate, wake, screencap, openTab, describe, close };
}

/**
 * Attaches to a page over DevTools. Page errors, and requests to anything but
 * `origin`, collect in `problems`. Drives the page as a person would.
 */
export async function connect(target, origin) {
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
      reject(Error("The browser closed the page."));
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
        reject(Error(method + " timed out in the browser."));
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

  /* Functions passed to evaluate() run in the page. */
  /* global document, requestAnimationFrame */
  async function until(what, fn, args = [], ms = 30_000) {
    const end = Date.now() + ms;
    for (;;) {
      const value = await evaluate(fn, ...args);
      if (value) return value;
      if (Date.now() > end) throw Error("Timed out waiting for " + what);
      await sleep(200);
    }
  }
  const text = (id) =>
    evaluate(
      (id) =>
        document.querySelector(`[data-testid="${id}"]`)?.textContent ?? "",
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
    send("Input.dispatchTouchEvent", {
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
    if (point.covered)
      throw Error(`Button "${name}" is covered or off screen.`);
    await tapAt(point.x, point.y);
    taps.push(
      await until(
        "the click on " + name,
        () =>
          globalThis.tapped &&
          Math.max(1, globalThis.tapped - globalThis.lifted),
        [],
        5000,
      ),
    );
  }
  const setValue = (selector, value) =>
    evaluate(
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
  return {
    send,
    evaluate,
    problems,
    until,
    text,
    waitText,
    gesture,
    tapAt,
    tap,
    taps,
    setValue,
    close: () => socket.close(),
  };
}

/** A headless Chromium or Edge on this computer, with its own new profile. */
export async function openBrowser(path, origin, flags = []) {
  const profile = mkdtempSync(join(tmpdir(), "verimap-browser-"));
  const child = spawn(
    path,
    [
      "--headless=new",
      "--remote-debugging-port=0",
      "--user-data-dir=" + profile,
      "--no-first-run",
      // CI's Linux runners do not allow Chromium's sandbox. Only pages from
      // this repository are opened there.
      ...(process.env.CI && process.platform === "linux"
        ? ["--no-sandbox"]
        : []),
      ...flags,
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  let failure;
  let log = "";
  child.stderr.on("data", (data) => (log = (log + data).slice(-2000)));
  child.once("error", (error) => (failure = error));
  let page;
  async function close() {
    await page?.send("Browser.close").catch(() => {});
    child.kill();
    await sleep(500);
    rmSync(profile, {
      recursive: true,
      force: true,
      maxRetries: 10,
      retryDelay: 300,
    });
  }
  try {
    const portFile = join(profile, "DevToolsActivePort");
    for (let i = 0; !existsSync(portFile); i += 1) {
      if (failure) throw failure;
      if (i > 100) throw Error(`The browser did not start: ${path}\n${log}`);
      await sleep(200);
    }
    const port = readFileSync(portFile, "utf8").split("\n")[0];
    const targets = await (
      await fetch(`http://127.0.0.1:${port}/json/list`)
    ).json();
    page = await connect(
      targets.find((target) => target.type === "page"),
      origin,
    );
  } catch (error) {
    await close();
    throw error;
  }
  return { page, close };
}

/** Runs named checks, printing each and saving a screenshot and a report. */
export function createRun(
  format,
  phone,
  problems,
  { stopOnFailure = false } = {},
) {
  const out = join(
    repo,
    ".cache",
    "phone-checks",
    new Date().toISOString().replace(/[-:]/g, "").slice(0, 15),
  );
  mkdirSync(out, { recursive: true });
  const results = [];
  async function screenshot(name) {
    const png = phone.screencap();
    writeFileSync(join(out, name + ".png"), png);
  }
  async function check(name, fn) {
    // Nothing works if the first check, loading the page, fails.
    const needed = stopOnFailure ? results : results.slice(0, 1);
    if (needed.some((r) => r.status === "FAIL")) return;
    const started = Date.now();
    const before = problems().length;
    let status = "pass";
    let detail;
    try {
      detail = (await fn()) ?? "";
      const found = problems().slice(before);
      if (found.length) throw Error("Page errors: " + found.join("; "));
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
  /** Records a failure outside any check. */
  function fail(error) {
    results.push({ name: "Run", status: "FAIL", detail: error.message, ms: 0 });
    console.log("FAIL  " + error.message);
  }
  function finish(info) {
    writeFileSync(
      join(out, "report.json"),
      JSON.stringify({ format, version: 1, ...info, results }, null, 2) + "\n",
    );
    const failed = results.filter((r) => r.status !== "pass").length;
    console.log(
      `\n${results.length - failed} passed, ${failed} failed. Screenshots and report: ${out}`,
    );
    process.exitCode = failed ? 1 : 0;
  }
  return { check, screenshot, fail, finish, results };
}
