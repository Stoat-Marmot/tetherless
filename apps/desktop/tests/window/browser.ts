// Opens the built page in the Edge or Chrome that is already on this PC, and tells it what to do.
import { type ChildProcess, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { extname, join, normalize } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { build } from "vite";

const PLACES = [
  process.env.BROWSER_PATH,
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
];
const TYPES: Record<string, string> = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
const root = join(import.meta.dirname, "../..");
const RULES: string = JSON.parse(readFileSync(join(root, "src-tauri/tauri.conf.json"), "utf8")).app.security.csp;

export type Setup = { count?: number; read?: number; front?: boolean; focus?: boolean; fail?: string[]; patient?: boolean; height?: number; my_name?: string | null; group?: "none" | "removed" | "left" | "unknown"; asks?: "choice" | "passphrase"; secret?: string; always?: boolean; stopped?: "moved" | "replaced"; broken?: string; needs_admin?: boolean };
export type Page = Awaited<ReturnType<Awaited<ReturnType<typeof start>>["open"]>>;

export async function start(place?: string) {
  const path = place ?? PLACES.find((place) => place && existsSync(place));
  // Not skipped, or these tests could stop running without anyone noticing.
  if (!path) throw new Error("These tests need Edge or Chrome. BROWSER_PATH can say where it is.");
  const folder = mkdtempSync(join(tmpdir(), "tetherless-page-test-"));
  const dist = join(folder, "dist");
  await build({ root, logLevel: "error", build: { outDir: dist } });
  const server = createServer((request, response) => {
    const file = normalize(join(dist, request.url === "/" ? "index.html" : (request.url ?? "")));
    if (!file.startsWith(dist) || !existsSync(file)) return void response.writeHead(404).end();
    response.writeHead(200, {
      "content-type": TYPES[extname(file)] ?? "application/octet-stream",
      // The same rules as in the app, or what they stop would only be seen there.
      "content-security-policy": RULES,
    });
    response.end(readFileSync(file));
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const address = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;

  const browser: ChildProcess = spawn(
    path,
    [
      "--headless=new",
      "--remote-debugging-port=0",
      `--user-data-dir=${join(folder, "profile")}`,
      "--no-first-run",
      "--no-default-browser-check",
      "--disable-extensions",
      "--disable-sync",
      "--disable-background-networking",
      "--disable-component-update",
      "--disable-background-timer-throttling",
      "--disable-backgrounding-occluded-windows",
      "--disable-renderer-backgrounding",
      // Nothing but our own page can be reached.
      "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
      "--no-proxy-server",
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  let next = 1;
  let stopped: Error | undefined;
  const waiting = new Map<number, { done: (value: any) => void; fail: (why: Error) => void }>();
  let timer: NodeJS.Timeout | undefined;
  const opened = new Promise<WebSocket>((done, fail) => {
    let said = "";
    timer = setTimeout(() => fail(new Error(`The browser did not start: ${said}`)), 30_000);
    browser.on("error", fail);
    browser.on("exit", () => {
      const why = new Error(`The browser stopped: ${said}`);
      stopped = why;
      fail(why);
      // Or whoever still waits for an answer would wait for ever.
      for (const asked of waiting.values()) asked.fail(why);
      waiting.clear();
    });
    browser.stderr!.on("data", (part) => {
      said += part;
      const found = /DevTools listening on (ws:\S+)/.exec(said);
      if (!found) return;
      clearTimeout(timer);
      const socket = new WebSocket(found[1]!);
      socket.onopen = () => done(socket);
      socket.onerror = () => fail(new Error("The browser does not answer"));
    });
  });
  const socket = await opened.catch(async (why) => {
    // Or the tests would wait for these for ever, instead of saying what is wrong.
    clearTimeout(timer);
    browser.kill();
    server.close();
    await rm(folder, { recursive: true, force: true, maxRetries: 20, retryDelay: 200 });
    throw why;
  });

  const problems: { session: string; text: string }[] = [];
  socket.onmessage = ({ data }) => {
    const { id, result, error, method, params, sessionId } = JSON.parse(String(data));
    if (method === "Runtime.exceptionThrown") {
      const { text, exception } = params.exceptionDetails;
      problems.push({ session: sessionId, text: exception?.description ?? text });
    }
    const asked = waiting.get(id);
    waiting.delete(id);
    if (error) asked?.fail(new Error(error.message));
    else asked?.done(result);
  };
  async function tell(method: string, params: object, sessionId?: string): Promise<any> {
    // It would never answer.
    if (stopped) throw stopped;
    const id = next++;
    socket.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((done, fail) => waiting.set(id, { done, fail }));
  }

  const app = readFileSync(join(import.meta.dirname, "app.js"), "utf8");
  return {
    /** Ends the browser at once, as a crash would. */
    async crash() {
      const gone = new Promise((done) => browser.once("exit", done));
      browser.kill("SIGKILL");
      await gone;
    },
    async open({ height = 700, ...setup }: Setup = {}) {
      const { targetId } = await tell("Target.createTarget", { url: "about:blank", newWindow: true });
      const { sessionId } = await tell("Target.attachToTarget", { targetId, flatten: true });
      const ask = (method: string, params: object = {}) => tell(method, params, sessionId);
      const size = (height: number, width = 1100) =>
        ask("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
      await Promise.all([ask("Page.enable"), ask("Runtime.enable"), size(height)]);
      await ask("Page.addScriptToEvaluateOnNewDocument", { source: `window.setup = ${JSON.stringify(setup)};${app}` });
      await ask("Page.navigate", { url: address });

      /** Works out something in the page. */
      async function get<T = any>(what: string): Promise<T> {
        const { result, exceptionDetails } = await ask("Runtime.evaluate", {
          expression: what,
          returnByValue: true,
          awaitPromise: true,
        });
        if (exceptionDetails) throw new Error(`${what}: ${exceptionDetails.exception?.description}`);
        return result.value;
      }
      async function until(what: string, limit = 15_000) {
        const end = performance.now() + limit;
        while (!(await get<boolean>(`Boolean(${what})`).catch(() => false))) {
          if (performance.now() > end) {
            const text = await get(`document.querySelector(".chat")?.innerText.slice(-600)`);
            throw new Error(`Never: ${what}\n${text}`);
          }
          await sleep(25);
        }
      }
      const chat = !setup.asks && (!setup.group || setup.group === "left");
      await until(`document.querySelector("${setup.group === "unknown" ? "main" : chat ? "li[data-number]" : ".start"}")`);
      return {
        get,
        until,
        size,
        /** Gives a file to the first place that asks for one. */
        async choose(path: string) {
          const { root } = await ask("DOM.getDocument");
          const { nodeId } = await ask("DOM.querySelector", { nodeId: root.nodeId, selector: "input[type=file]" });
          await ask("DOM.setFileInputFiles", { nodeId, files: [path] });
        },
        /** Turns the mouse wheel over the messages, as a person would. */
        async wheel(by: number) {
          await ask("Input.dispatchMouseEvent", { type: "mouseWheel", x: 500, y: 300, deltaX: 0, deltaY: by });
          await sleep(300);
        },
        async click(what: string, button: "left" | "middle" | "right" = "left", clickCount = 1) {
          // A notice that has just come moves the messages a moment later, and a click would miss.
          const at = await get<{ x: number; y: number }>(
            `(async () => {
              // The settings are longer than the window.
              if (${what}.closest(".settings")) ${what}.scrollIntoView({ block: "nearest" });
              const find = () => { const r = ${what}.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; };
              let at = find();
              for (let still = 0, frames = 0; still < 3 && frames < 60; frames++) {
                await new Promise((next) => setTimeout(next, 16));
                const now = find();
                still = now.x === at.x && now.y === at.y ? still + 1 : 0;
                at = now;
              }
              return at;
            })()`,
          );
          for (const type of ["mousePressed", "mouseReleased"]) {
            await ask("Input.dispatchMouseEvent", { type, ...at, button, clickCount });
          }
        },
        /** Holds the mouse down inside something, and lets go of it `by` further to the right. */
        async drag(what: string, by: number) {
          const at = await get<{ x: number; y: number }>(
            `(() => { const r = ${what}.getBoundingClientRect(); return { x: r.x + 20, y: r.y + r.height / 2 }; })()`,
          );
          const mouse = (type: string, x: number) =>
            ask("Input.dispatchMouseEvent", { type, x, y: at.y, button: "left", buttons: 1, clickCount: 1 });
          await mouse("mousePressed", at.x);
          await mouse("mouseMoved", at.x + by);
          await mouse("mouseReleased", at.x + by);
        },
        /** What a person can see and click, by the words on it. */
        async press(words: string) {
          const button = `[...document.querySelectorAll("dialog button, .start button, main:not(.away) button")]
            .find((b) => b.innerText.trim().startsWith(${JSON.stringify(words)}))`;
          await until(button);
          await this.click(button);
        },
        async key(key: string, code: number) {
          for (const type of ["keyDown", "keyUp"]) {
            // Without the text, Enter presses no button and sends no form.
            const text = key === "Enter" && type === "keyDown" ? "\r" : undefined;
            await ask("Input.dispatchKeyEvent", { type, key, text, code: key, windowsVirtualKeyCode: code });
          }
        },
        /** Types where the keyboard is. */
        type: (text: string) => ask("Input.insertText", { text }),
        async write(text: string) {
          await get(`document.querySelector("main textarea").focus()`);
          await ask("Input.insertText", { text });
          for (const type of ["keyDown", "keyUp"]) {
            await ask("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
          }
        },
        async close() {
          await tell("Target.closeTarget", { targetId });
          const found = problems.filter((problem) => problem.session === sessionId);
          if (found.length) throw new Error(`The page had an error: ${found[0]!.text}`);
        },
      };
    },
    async stop() {
      if (!stopped) {
        const gone = new Promise((done) => browser.once("exit", done));
        await tell("Browser.close", {}).catch(() => {});
        await Promise.race([gone, sleep(5000)]);
        browser.kill();
      }
      socket.close();
      server.close();
      await rm(folder, { recursive: true, force: true, maxRetries: 20, retryDelay: 200 });
    },
  };
}
