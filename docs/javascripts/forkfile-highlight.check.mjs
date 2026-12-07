#!/usr/bin/env node
/*
 * One repeatable check for Forkfile fence highlighting on the built site.
 *
 * Run after `uvx zensical build --strict`:
 *
 *   node docs/javascripts/forkfile-highlight.check.mjs
 *
 * It is the regression guard for five things that can silently break: a
 * `forkfile` fence the lexer refuses to classify, the DOM selector drifting, the
 * token palette losing its marker scope, the quote tokenizer swallowing the rest
 * of a fence, and the docs word tables drifting from the compiler grammar.
 */
import { readFileSync, existsSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import vm from "node:vm";

const SITE_DIR = "site";
const SCRIPT = "docs/javascripts/forkfile-highlight.js";
const CSS_SRC = "docs/stylesheets/extra.css";
const CSS_BUILT = "site/stylesheets/extra.css";
const FACTS = "crates/slipfork-forkfile/src/facts.rs";

function fail(message, next) {
  console.error(`✗ ${message}`);
  console.error(`  next: ${next}`);
  process.exit(1);
}

function walk(dir) {
  const found = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      found.push(...walk(path));
    } else if (entry.name.endsWith(".html")) {
      found.push(path);
    }
  }
  return found;
}

function decode(text) {
  return text
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");
}

if (!existsSync(SITE_DIR)) {
  fail(`${SITE_DIR}/ is missing`, "run `uvx zensical build --strict` first");
}

const scriptSource = readFileSync(SCRIPT, "utf8");
const sandbox = { document: undefined };
vm.createContext(sandbox);
vm.runInContext(scriptSource, sandbox);
const lexer = sandbox.ForkfileLexer;
if (!lexer || typeof lexer.classify !== "function" || typeof lexer.tokenize !== "function") {
  fail(`${SCRIPT} did not expose ForkfileLexer.classify/tokenize`, "restore the global test surface");
}

// --- (a) every rendered forkfile fence must classify ----------------------
const pages = walk(SITE_DIR).map((path) => [path, readFileSync(path, "utf8")]);
const fences = [];
for (const [path, html] of pages) {
  const pattern = /<pre class="forkfile"><code>([\s\S]*?)<\/code><\/pre>/g;
  let match;
  while ((match = pattern.exec(html)) !== null) {
    fences.push({ path, text: decode(match[1]) });
  }
}
if (fences.length === 0) {
  fail("no `<pre class=\"forkfile\"><code>` fence on any built page",
    "keep the custom `forkfile` fence in zensical.toml and a fence in the docs");
}
for (const fence of fences) {
  if (!lexer.classify(fence.text)) {
    fail(`${fence.path}: a forkfile fence does not classify: ${JSON.stringify(fence.text.split("\n")[0])}`,
      "a top-level opener is missing from OPENER in the docs lexer");
  }
}

// (a2) titled fences (`forkfile title="notes/Forkfile"`) bypass the custom
// fence and render as `div.highlight > span.filename + pre > code`. They must
// exist, classify, and (a3) really get painted by the script.
const titled = [];
for (const [path, html] of pages) {
  const pattern = /<div class="[^"]*highlight[^"]*"><span class="filename">([^<]*)<\/span><pre>(?:<span><\/span>)?<code>([\s\S]*?)<\/code><\/pre>/g;
  let match;
  while ((match = pattern.exec(html)) !== null) {
    const entry = { path, title: decode(match[1]).trim(), text: decode(match[2].replace(/<[^>]*>/g, "")) };
    if (lexer.isForkfileTitle(entry.title)) {
      titled.push(entry);
    }
  }
}
if (titled.length === 0) {
  fail("no titled `…/Forkfile` fence on any built page",
    "keep a `forkfile title=\"notes/Forkfile\"` fence in the tutorial");
}
for (const fence of titled) {
  if (!lexer.classify(fence.text)) {
    fail(`${fence.path}: titled fence ${JSON.stringify(fence.title)} does not classify`,
      "a top-level opener is missing from OPENER in the docs lexer");
  }
}
const highlightBody = scriptSource.slice(scriptSource.indexOf("function highlight()"));
if (!highlightBody.includes("titledForkfileCodes()")) {
  fail(`${SCRIPT} highlight() no longer paints titled \`…/Forkfile\` fences`,
    "call titledForkfileCodes() from highlight()");
}
// Title fixture: a bare `Forkfile`, a directory-prefixed one, and titles that
// must stay untouched.
const titleCases = [
  ["Forkfile", true],
  ["front/Forkfile", true],
  ["notes/Forkfile", true],
  [" notes/Forkfile ", true],
  ["Dockerfile", false],
  ["docker/Dockerfile", false],
  ["MyForkfile", false],
  ["Forkfile.bak", false],
  ["notes/Forkfile/readme.md", false],
  ["app.py", false],
  ["", false],
];
for (const [title, expected] of titleCases) {
  if (typeof lexer.isForkfileTitle !== "function" || lexer.isForkfileTitle(title) !== expected) {
    fail(`isForkfileTitle(${JSON.stringify(title)}) is not ${expected}`,
      "titles `Forkfile` and `<dir>/Forkfile` are painted; every other title stays untouched");
  }
}

// (a3) behavioural: run the real script in headless Chrome over each built
// page that has a titled fence, and read the resulting DOM. Titled `Forkfile`
// code must carry the marker; every other titled block must stay unpainted.
// Skipped (loudly) only when no Chrome is installed; CI runners have one.
const chrome = process.env.CHROME ||
  ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"].find(
    (name) => spawnSync(name, ["--version"], { encoding: "utf8" }).status === 0);
if (!chrome) {
  console.log("note: no Chrome found; skipped the painted-DOM check (set CHROME=/path)");
} else {
  for (const path of new Set(titled.map((fence) => fence.path))) {
    const dump = spawnSync(chrome, [
      "--headless=new", "--no-sandbox", "--disable-gpu", "--allow-file-access-from-files",
      "--virtual-time-budget=8000", "--dump-dom", pathToFileURL(resolve(path)).href,
    ], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
    if (dump.status !== 0) {
      fail(`${chrome} could not render ${path}`, "run the check where headless Chrome works");
    }
    const painted = /<span class="filename">([^<]*)<\/span><pre[\s\S]*?<code([^>]*)>/g;
    let match;
    let forkfiles = 0;
    while ((match = painted.exec(dump.stdout)) !== null) {
      const isForkfile = lexer.isForkfileTitle(decode(match[1]));
      const marked = match[2].includes("data-forkfile-highlighted");
      forkfiles += isForkfile ? 1 : 0;
      if (isForkfile !== marked) {
        fail(`${path}: titled fence ${JSON.stringify(decode(match[1]).trim())} ${marked ? "is painted but is not a Forkfile" : "is not painted"}`,
          "highlight() must paint titled `…/Forkfile` fences and nothing else");
      }
    }
    if (forkfiles === 0) {
      fail(`${path}: headless render found no titled Forkfile fence`, "the page lost its titled fence");
    }
  }
}

// (b) the selectors the DOM walk uses must not drift.
if (!scriptSource.includes('"pre.forkfile > code"')) {
  fail(`${SCRIPT} no longer queries "pre.forkfile > code"`,
    "keep the selector matching the custom fence, not `.language-forkfile`");
}
if (!scriptSource.includes('".highlight > .filename"')) {
  fail(`${SCRIPT} no longer queries ".highlight > .filename"`,
    "keep titled `…/Forkfile` fences highlighted through their filename bar");
}

// (c) every page must still load the palette.
for (const [path, html] of pages) {
  if (!/<link\b[^>]+href="[^"]*stylesheets\/extra\.css"/.test(html)) {
    fail(`${path} does not link stylesheets/extra.css`, "keep `stylesheets/extra.css` in `extra_css`");
  }
}

// --- (d) the shipped CSS is the authored CSS, marker-scoped ____________
if (!existsSync(CSS_SRC) || !existsSync(CSS_BUILT)) {
  fail("extra.css is missing from docs/ or site/", "run the docs build, or restore docs/stylesheets/extra.css");
}
const cssSource = readFileSync(CSS_SRC);
if (!cssSource.equals(readFileSync(CSS_BUILT))) {
  fail(`${CSS_BUILT} is not a copy of ${CSS_SRC}`, "rebuild after editing the stylesheet");
}
const css = cssSource.toString("utf8");
if (css.includes(".highlight code[data-forkfile-highlighted]")) {
  fail(`${CSS_SRC} scopes tokens through a .highlight ancestor`,
    "delete `.highlight ` from the token rules; custom fences have no div.highlight");
}
if (!css.includes("code[data-forkfile-highlighted] .k")) {
  fail(`${CSS_SRC} has no unscoped \`code[data-forkfile-highlighted] .k\` rule`,
    "scope token colours through the marker alone");
}
if (!css.includes('[data-md-color-scheme="slate"] code[data-forkfile-highlighted]')) {
  fail(`${CSS_SRC} has no dark-scheme token rule`, "keep the slate block");
}

// --- (e) quoted values must terminate at their closing quote ------------
for (const [quote, cls] of [['"npm start"', "s2"], ["'a b'", "s1"]]) {
  const fence = `image api {\n  run ${quote}\n}\nservice web { port 3000 }\n`;
  const tokens = lexer.tokenize(fence);
  const strings = tokens.filter((token) => token.cls === cls);
  if (strings.length !== 3) {
    fail(`tokenize() emits ${strings.length} \`${cls}\` tokens for ${quote}, not 3`,
      "read the delimiter from the source, never the token class");
  }
  if (strings.map((token) => token.text).join("") !== quote) {
    fail(`the ${cls} tokens for ${quote} do not reconstruct the quoted value`,
      "make the string scanner stop at the matching quote character");
  }
  if (tokens.map((token) => token.text).join("") !== fence) {
    fail(`tokenize() loses or reorders text for the ${quote} fence`,
      "emit every character exactly once");
  }
}

// --- (f) docs word tables must match the compiler grammar --------------
if (!existsSync(FACTS)) {
  fail(`${FACTS} is missing`, "run the check from the repository root");
}
const facts = readFileSync(FACTS, "utf8").match(/const KEYWORDS: &\[&str\] = &\[([\s\S]*?)\];/);
if (!facts) {
  fail(`could not parse KEYWORDS from ${FACTS}`, "keep the `const KEYWORDS: &[&str] = &[...];` shape");
}
const grammar = [...facts[1].matchAll(/"([^"]+)"/g)].map((match) => match[1]).sort();
const tables = lexer.KEYWORDS || {};
const docsWords = [...new Set([
  ...Object.keys(tables.block || {}),
  ...Object.keys(tables.namedBlock || {}),
  ...Object.keys(tables.directive || {}),
])].sort();
const missing = grammar.filter((word) => !docsWords.includes(word));
const extra = docsWords.filter((word) => !grammar.includes(word));
if (missing.length || extra.length) {
  fail(`docs keyword tables drifted from facts.rs KEYWORDS (missing: ${missing.join(", ") || "none"}; extra: ${extra.join(", ") || "none"})`,
    "add the new keyword to the docs table");
}

// --- (g) adjacent console fences stay untouched -------------------------
// A standard fence renders as `<div class="language-console highlight"><pre>`.
// Custom fences have no wrapper div, which is exactly why they need the marker.
const consoleClass = 'class="language-console';
let consoleBlocks = 0;
for (const [path, html] of pages) {
  let at = html.indexOf(consoleClass);
  while (at >= 0) {
    const block = html.slice(html.lastIndexOf("<div", at), html.indexOf("</pre>", at) + 6);
    consoleBlocks += 1;
    if (block.includes("forkfile") || block.includes("data-forkfile-highlighted")) {
      fail(`${path}: a console fence carries forkfile styling`, "only `pre.forkfile > code` may be painted");
    }
    at = html.indexOf(consoleClass, at + consoleClass.length);
  }
}
if (consoleBlocks === 0) {
  fail("no `console` fence found on any built page", "keep a console example next to the forkfile ones");
}

console.log("ok");
