#!/usr/bin/env node
/*
 * One repeatable check for copying a `console` block on the built site.
 *
 * Run after `uvx zensical build --strict`:
 *
 *   node docs/javascripts/copy-console.check.mjs
 *
 * It proves, in this order: the pure extraction on fixtures shaped like the
 * Pygments output (`$ ` / `> ` prompts, `# ` comments, output lines), the script
 * is registered and shipped, and, in real headless Chrome with a real click and a
 * real clipboard read, that a `console` block copies its commands only while a
 * `text` and a `forkfile` block copy exactly as rendered, also after a
 * `navigation.instant` page swap.
 *
 * To see what a copy button puts on the clipboard:
 *
 *   node docs/javascripts/copy-console.check.mjs --click tutorial/part-2/ "slipfork ps"
 */
import { readFileSync, existsSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { join, extname, normalize } from "node:path";
import { tmpdir } from "node:os";
import { spawn, spawnSync } from "node:child_process";
import vm from "node:vm";

const SITE_DIR = "site";
const SCRIPT = "docs/javascripts/copy-console.js";

function fail(message, next) {
  console.error(`✗ ${message}`);
  console.error(`  next: ${next}`);
  process.exit(1);
}

if (!existsSync(SITE_DIR)) {
  fail(`${SITE_DIR}/ is missing`, "run `uvx zensical build --strict` first");
}

const sandbox = { document: undefined };
vm.createContext(sandbox);
vm.runInContext(readFileSync(SCRIPT, "utf8"), sandbox);
const extract = sandbox.ConsoleCopy && sandbox.ConsoleCopy.extract;
if (typeof extract !== "function") {
  fail(`${SCRIPT} did not expose ConsoleCopy.extract`, "restore the global test surface");
}

// --- (a) pure extraction ------------------------------------------------
const t = (text) => ({ kind: "text", text });
const p = (text) => ({ kind: "prompt", text });
const o = (text) => ({ kind: "output", text });
const cases = [
  ["a single command", [p("$ "), t("slipfork up\n")], "slipfork up"],
  ["a command and its output",
    [p("$ "), t("slipfork ps\n"), o("● notes  ~/notes"), t("\n"), o("  ├─ web  running"), t("\n")],
    "slipfork ps"],
  ["comments stay, output goes",
    [p("# "), t("list what is running\n"), p("$ "), t("slipfork ps\n"), o("● notes"), t("\n\n"),
      p("# "), t("ask the database\n"), p("$ "), t("psql -c 'select 1'\n"), o(" 1"), t("\n")],
    "# list what is running\nslipfork ps\n\n# ask the database\npsql -c 'select 1'"],
  ["a `\\` continuation is one runnable command",
    [p("$ "), t("slipfork up "), t("\\"), t("\n"), p("> "), t("  --fast "), t("\\"), t("\n"),
      p("> "), t("  --verbose\n"), o("started"), t("\n")],
    "slipfork up \\\n  --fast \\\n  --verbose"],
  ["several commands keep their order",
    [p("$ "), t("a\n"), o("x"), t("\n"), p("$ "), t("b\n"), o("y"), t("\n")],
    "a\nb"],
  ["a bare prompt line disappears", [p("$ "), t("\n"), p("$ "), t("a\n")], "a"],
  ["an output-only block copies stock", [o("only output"), t("\n")], null],
  ["a comment-only block copies stock", [p("# "), t("just a note\n")], null],
  ["an empty block copies stock", [], null],
];
for (const [name, segments, expected] of cases) {
  const actual = extract(segments);
  if (actual !== expected) {
    fail(`extract: ${name}: got ${JSON.stringify(actual)}, want ${JSON.stringify(expected)}`,
      "fix `extract` in docs/javascripts/copy-console.js");
  }
}

// --- (b) registered and shipped ------------------------------------------
if (!existsSync(join(SITE_DIR, "javascripts/copy-console.js"))) {
  fail("site/javascripts/copy-console.js is missing", "register it in zensical.toml `extra_javascript`");
}
if (existsSync(join(SITE_DIR, "javascripts/copy-console.check.mjs"))) {
  fail("the check file was published", "keep it in zensical.toml `exclude_docs`");
}
const part2 = readFileSync(join(SITE_DIR, "tutorial/part-2/index.html"), "utf8");
if (!/<script[^>]+src="[^"]*javascripts\/copy-console\.js"/.test(part2)) {
  fail("tutorial/part-2 does not load copy-console.js", "register it in zensical.toml `extra_javascript`");
}

// --- (c) real browser: click, then read the clipboard ---------------------
const chrome = process.env.CHROME ||
  ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"].find(
    (name) => spawnSync(name, ["--version"], { encoding: "utf8" }).status === 0);
if (!chrome) {
  if (process.env.CI) {
    fail("no Chrome found on this CI runner", "install Chrome or set CHROME=/path to it");
  }
  console.log("skipped: no Chrome found, so the clipboard check did not run (set CHROME=/path)");
  process.exit(0);
}

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css",
  ".svg": "image/svg+xml", ".json": "application/json", ".png": "image/png", ".webp": "image/webp" };

function serve() {
  const server = createServer((req, res) => {
    const url = new URL(req.url, "http://localhost");
    let path = normalize(decodeURIComponent(url.pathname)).replace(/^(\.\.[/\\])+/, "");
    let file = join(SITE_DIR, path);
    if (existsSync(file) && !extname(file)) {
      file = join(file, "index.html");
    }
    if (!existsSync(file)) {
      res.writeHead(404).end("not found");
      return;
    }
    res.writeHead(200, { "content-type": TYPES[extname(file)] || "application/octet-stream" });
    res.end(readFileSync(file));
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

// DevTools protocol over Chrome's `--remote-debugging-pipe` (fd 3 in, fd 4 out,
// NUL-terminated JSON): no WebSocket, so any Node that runs the other docs check works.
class Cdp {
  constructor(child) {
    this.child = child;
    this.next = 1;
    this.waiting = new Map();
    let buffered = "";
    child.stdio[4].on("data", (chunk) => {
      buffered += chunk;
      for (let end = buffered.indexOf("\0"); end >= 0; end = buffered.indexOf("\0")) {
        const message = JSON.parse(buffered.slice(0, end));
        buffered = buffered.slice(end + 1);
        if (message.id && this.waiting.has(message.id)) {
          const [resolve, reject] = this.waiting.get(message.id);
          this.waiting.delete(message.id);
          message.error ? reject(new Error(JSON.stringify(message.error))) : resolve(message.result);
        }
      }
    });
  }
  send(method, params = {}, sessionId) {
    const id = this.next++;
    this.child.stdio[3].write(`${JSON.stringify({ id, method, params, sessionId })}\0`);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiting.delete(id);
        reject(new Error(`${method} got no answer from Chrome in 15s`));
      }, 15000);
      this.waiting.set(id, [(value) => { clearTimeout(timer); resolve(value); },
        (error) => { clearTimeout(timer); reject(error); }]);
    });
  }
  abort(reason) {
    for (const [, reject] of this.waiting.values()) {
      reject(new Error(reason));
    }
    this.waiting.clear();
  }
}

function launch(profile) {
  const child = spawn(chrome, [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--remote-debugging-pipe",
    `--user-data-dir=${profile}`, "--window-size=1280,2000", "about:blank",
  ], { stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
  return { child, cdp: new Cdp(child) };
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function session(cdp, origin, path) {
  const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
  const call = (method, params) => cdp.send(method, params, sessionId);
  await cdp.send("Browser.grantPermissions", {
    origin, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"],
  });
  await call("Page.enable");
  await call("Page.navigate", { url: `${origin}/${path}` });
  const evaluate = async (expression) => {
    const result = await call("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true });
    if (result.exceptionDetails) {
      throw new Error(`page threw: ${JSON.stringify(result.exceptionDetails)}`);
    }
    return result.result.value;
  };
  const waitFor = async (expression, what) => {
    for (let i = 0; i < 100; i++) {
      if (await evaluate(expression).catch(() => false)) {
        return;
      }
      await sleep(100);
    }
    throw new Error(`timed out waiting for ${what}`);
  };
  return { call, evaluate, waitFor };
}

// The copy button of the first block of `lang` whose text contains `needle`,
// found by what the user sees. Returns its centre once scrolled into view.
const BLOCK = (lang, needle) => `(() => {
  const blocks = [...document.querySelectorAll(".highlight, pre.${lang}")]
    .filter((el) => ${lang === "forkfile" ? "el.matches('pre.forkfile')" : `el.classList.contains("language-${lang}")`});
  const block = blocks.find((el) => (el.querySelector("code") || el).textContent.includes(${JSON.stringify(needle)}));
  if (!block) return null;
  const code = block.querySelector("code");
  const wrapper = block.closest(".highlight") || block;
  const button = wrapper.querySelector("button[data-md-type=copy]") || (wrapper.parentElement && wrapper.parentElement.querySelector("button[data-md-type=copy]"));
  if (!button) return null;
  button.scrollIntoView({ block: "center" });
  const rect = button.getBoundingClientRect();
  return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2, shown: code.textContent };
})()`;

async function clickCopy(page, lang, needle) {
  await page.waitFor(`${BLOCK(lang, needle)} !== null`, `a ${lang} block containing ${JSON.stringify(needle)} with a copy button`);
  const at = await page.evaluate(BLOCK(lang, needle));
  await sleep(200);
  const target = await page.evaluate(BLOCK(lang, needle));
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
    await page.call("Input.dispatchMouseEvent", { type, x: target.x, y: target.y, button: "left", clickCount: 1 });
  }
  await sleep(300);
  const clipboard = await page.evaluate("navigator.clipboard.readText()");
  return { clipboard, shown: at.shown };
}

const click = process.argv.indexOf("--click");
const server = await serve();
const origin = `http://127.0.0.1:${server.address().port}`;
const profile = mkdtempSync(join(tmpdir(), "copy-console-"));
const { child, cdp } = launch(profile);
// Close Chrome, drop its profile, exit. The returned promise never settles, so
// `await done()` / `await finish()` stop the run: nothing after them can print `ok`.
const done = (code) => {
  const leave = () => {
    rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    process.exit(code);
  };
  child.once("exit", leave);
  cdp.send("Browser.close").catch(() => {});
  setTimeout(() => child.kill("SIGKILL"), 3000).unref();
  setTimeout(leave, 6000).unref();
  return new Promise(() => {});
};
child.once("exit", () => cdp.abort("Chrome exited"));
setTimeout(() => finish("the check ran past its 90s deadline", "run the check where headless Chrome works"), 90000).unref();
let failed = false;
const finish = (message, next) => {
  if (failed) {
    return new Promise(() => {});
  }
  failed = true;
  console.error(`✗ ${message}`);
  console.error(`  next: ${next}`);
  return done(1);
};

child.stdio[3].on("error", () => {});
child.once("error", (error) => finish(`could not start ${chrome}: ${error.message}`, "set CHROME=/path to a working Chrome"));

try {
  if (click > 0) {
    const [path, needle] = process.argv.slice(click + 1);
    const page = await session(cdp, origin, path);
    const { clipboard } = await clickCopy(page, "console", needle);
    console.log(clipboard);
    await done(0);
  }

  const page = await session(cdp, origin, "tutorial/part-2/");

  // (c1) the `slipfork ps` block: commands only, comments kept, no output.
  const ps = await clickCopy(page, "console", "slipfork ps");
  const lines = ps.clipboard.split("\n");
  if (!lines.includes("slipfork ps")) {
    await finish(`the copied console block lost its command: ${JSON.stringify(ps.clipboard)}`, "keep the command text, minus its prompt");
  }
  for (const line of lines) {
    if (/^[$>] /.test(line) || /[●├└│┃✓→]/.test(line)) {
      await finish(`the copied console block still carries a prompt or output: ${JSON.stringify(line)}`,
        "strip `.gp` prompts and `.go` output lines from the copy");
    }
  }
  if (ps.clipboard === ps.shown.trimEnd()) {
    await finish("the console block copied exactly as rendered", "copy-console.js is not taking over the copy");
  }

  // (c2) a `text` block copies exactly as rendered.
  const text = await clickCopy(page, "text", "✓ [1/4] image");
  if (text.clipboard !== text.shown.trimEnd()) {
    await finish(`a text block was rewritten: ${JSON.stringify(text.clipboard.slice(0, 80))}`,
      "only `.language-console` blocks may change");
  }

  // (c3) a custom `forkfile` fence copies exactly as rendered.
  const forkfile = await clickCopy(await session(cdp, origin, "forkfile/"), "forkfile", "service");
  if (forkfile.clipboard !== forkfile.shown.trimEnd()) {
    await finish(`a forkfile block was rewritten: ${JSON.stringify(forkfile.clipboard.slice(0, 80))}`,
      "only `.language-console` blocks may change");
  }

  // (c4) a `navigation.instant` swap keeps it working: follow the in-page link
  // to the next part (no reload), then copy a console block there.
  await page.evaluate("window.__stay = true");
  await page.evaluate(`document.querySelector('.md-footer a[href$="/part-3/"]').click()`);
  await page.waitFor(`location.pathname.endsWith("/tutorial/part-3/") && document.querySelector(".md-content .language-console")`,
    "the instant swap to part 3");
  if (!(await page.evaluate("window.__stay === true"))) {
    await finish("the page reloaded instead of swapping", "navigation.instant is off; the swap case is not covered");
  }
  const part3 = await page.evaluate(`document.querySelector(".md-content .language-console code").textContent`);
  const needle = part3.split("\n").find((line) => line.startsWith("$ ")).slice(2);
  const swapped = await clickCopy(page, "console", needle);
  if (swapped.clipboard.split("\n").some((line) => /^[$>] /.test(line)) || !swapped.clipboard.includes(needle)) {
    await finish(`after an instant swap the copy is ${JSON.stringify(swapped.clipboard)}`,
      "keep the listeners on `document`, never on a per-page element");
  }

  console.log("ok");
  await done(0);
} catch (error) {
  await finish(String(error && error.message || error), "run the check where headless Chrome works");
}
