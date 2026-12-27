// #448 acceptance: what the package ships names no language, framework, package manager or test runner,
// and no service of a trial project. The agent reads these texts, so a name here reaches every project.
//
// The scan reads every string and template literal of src/**/*.ts (comments are not strings, and module
// specifiers are not text), every other file under src/ as raw text, and the generated tool definitions for
// 0, 1 and 3 services. The 1- and 3-service cases use neutral ids: the tool text lists a project's own services
// by design, so only the package's fixed text is judged.

import { describe, expect, test } from "bun:test";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import ts from "typescript";

import { toolDefinitions } from "../src/tool-inputs.ts";

const PACKAGE_ROOT = join(import.meta.dir, "..");
const SRC = join(PACKAGE_ROOT, "src");

// A deny entry: a name, and the pattern that finds it. English words are not in the list: `go`, `next` and
// `express` match only where they name the language, the framework or a command of it.
const DENY: ReadonlyArray<readonly [string, RegExp]> = [
  // languages (names are matched in any case; the short ones only as the name)
  ["language", /\b(python|javascript|typescript|golang|ruby|php|kotlin|elixir|haskell|scala|deno|nodejs)\b/i],
  ["language", /\bNode\.?js\b|\bnode\.js\b/],
  ["language", /\b(Rust|Java|Swift|Zig|Perl|Go|C#)\s+(language|toolchain|crate|module|program|binary|runtime)s?\b/],
  ["language", /\bgo (run|test|build|mod|get|install|vet|fmt|tool|generate|work)\b/],
  ["language", /\bnode (server|--test|-e|-v|--version|\S+\.js)\b/],
  ["language", /\.(py|ts|tsx|js|jsx|mjs|cjs|rs|rb|php|java|go)\b/],
  // frameworks and libraries
  ["framework", /\b(FastAPI|Django|Flask|SvelteKit|Svelte|Vite|React|Vue|Angular|Rails|Laravel|NestJS|Nuxt|Remix|Astro|Gin)\b/],
  ["framework", /\bnext (dev|build|start)\b|\bNext\.?js\b|\bnextjs\b/i],
  ["framework", /\bexpress(\.js)?\b(?=\s+(app|server|router|middleware)\b)|\bExpress\.js\b|\bexpress\.js\b/],
  ["framework", /\b(uvicorn|gunicorn|psycopg|pgx|httpx|pydantic|sqlalchemy|tailwind)\b/i],
  // package managers and their manifests
  ["package manager", /\b(uv|pip3?|poetry|npm|npx|pnpm|yarn|bun|cargo|Cargo|Bundler|Maven|Gradle)\b/],
  ["package manager", /\b(package\.json|package-lock\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|yarn\.lock|bun\.lock|pyproject\.toml|uv\.lock|requirements\.txt|Cargo\.(toml|lock)|go\.(mod|sum)|Gemfile|pom\.xml|tsconfig\.json|\.python-version)\b/],
  ["package manager", /node_modules/],
  // test runners
  ["test runner", /\b(pytest|jest|vitest|mocha|rspec|playwright|cypress|unittest)\b/],
  ["test runner", /\b(bun test|node --test|cargo test|go test)\b/],
  // the repository's own names that are not Slipfork concepts
  ["repository", /\bCargo\b/],
  ["repository", /lab VM/i],
  ["repository", /specs\//],
  // the trial projects' service ids (tools/trial/projects/*/Forkfile): lowercase, as the Forkfile writes them
  ["trial service", /\b(web|worker|front|api)\b/],
];

export interface Hit {
  file: string;
  line: number;
  kind: string;
  match: string;
  text: string;
}

function lineAt(source: ts.SourceFile, node: ts.Node): number {
  return source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;
}

// A module specifier is a path, not text an agent reads: `node:fs` in an import is not a runtime name.
function isModuleSpecifier(node: ts.Node): boolean {
  const parent = node.parent;
  if (!parent) return false;
  if (ts.isImportDeclaration(parent) || ts.isExportDeclaration(parent) || ts.isExternalModuleReference(parent)) {
    return true;
  }
  if (ts.isCallExpression(parent)) {
    const callee = parent.expression;
    return callee.kind === ts.SyntaxKind.ImportKeyword || (ts.isIdentifier(callee) && callee.text === "require");
  }
  return false;
}

// Every string and template literal of a TypeScript file, with its line. Comments are not visited.
function literalsOf(file: string, text: string): Array<{ line: number; value: string }> {
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  const out: Array<{ line: number; value: string }> = [];
  const visit = (node: ts.Node): void => {
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
      if (!isModuleSpecifier(node)) out.push({ line: lineAt(source, node), value: node.text });
    } else if (ts.isTemplateHead(node) || ts.isTemplateMiddle(node) || ts.isTemplateTail(node)) {
      out.push({ line: lineAt(source, node), value: node.text });
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return out;
}

// Every deny term found in one piece of text, as hits at the given file and line.
export function hitsIn(file: string, line: number, text: string): Hit[] {
  const hits: Hit[] = [];
  for (const [kind, pattern] of DENY) {
    const global = new RegExp(pattern.source, pattern.flags.includes("g") ? pattern.flags : `${pattern.flags}g`);
    for (const found of text.matchAll(global)) {
      const at = found.index ?? 0;
      hits.push({
        file,
        line,
        kind,
        match: found[0],
        text: text.slice(Math.max(0, at - 30), at + found[0].length + 30).replace(/\s+/g, " "),
      });
    }
  }
  return hits;
}

function filesUnder(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...filesUnder(path));
    else out.push(path);
  }
  return out.sort();
}

export function scanSource(root: string): Hit[] {
  const hits: Hit[] = [];
  for (const path of filesUnder(root)) {
    const file = relative(PACKAGE_ROOT, path);
    const text = readFileSync(path, "utf8");
    if (path.endsWith(".ts")) {
      for (const literal of literalsOf(file, text)) hits.push(...hitsIn(file, literal.line, literal.value));
    } else {
      text.split("\n").forEach((line, index) => hits.push(...hitsIn(file, index + 1, line)));
    }
  }
  return hits;
}

// The generated tool definitions for 0, 1 and 3 services, as the agent reads them (every description and schema).
export function scanGenerated(): Hit[] {
  const cases: Array<[string, readonly string[]]> = [
    ["0 services", []],
    ["1 service", ["alpha"]],
    ["3 services", ["alpha", "bravo", "charlie"]],
  ];
  return cases.flatMap(([label, services]) => {
    const json = JSON.stringify(toolDefinitions(services), null, 2);
    return json.split("\n").flatMap((line) => hitsIn(`generated tool text, ${label}`, 0, line));
  });
}

function report(hits: Hit[]): string[] {
  return hits.map((hit) => {
    const where = hit.line > 0 ? `${hit.file}:${hit.line}` : hit.file;
    return `${where} [${hit.kind}] "${hit.match}" in: ${hit.text}`;
  });
}

describe("shipped texts name no language, framework, package manager, test runner or trial service (#448)", () => {
  test("nothing the package ships names one of them", () => {
    expect(report([...scanSource(SRC), ...scanGenerated()])).toEqual([]);
  });

  test("the detector flags the names and passes the English words and the Slipfork concepts", () => {
    const flagged = (text: string): string[] => hitsIn("probe", 1, text).map((hit) => hit.match);
    expect(flagged("service id from the Forkfile, such as api.")).toEqual(["api"]);
    expect(flagged("run `npm test` in the project")).toEqual(["npm"]);
    expect(flagged("the Go toolchain and a go vet run")).toEqual(["Go toolchain", "go vet"]);
    expect(flagged("Express the value, then go to the next page")).toEqual([]);
    expect(flagged("next: call slipfork_status with {}")).toEqual([]);
    expect(flagged("Forkfile, Dockerfile, Slipfork, postgres, valkey, crun, Btrfs")).toEqual([]);
    expect(flagged("the image's dev stage, the fork and the .forks folder")).toEqual([]);
  });
});
