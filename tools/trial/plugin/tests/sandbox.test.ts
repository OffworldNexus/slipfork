import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { forkFromCheckout } from "../src/coordinator.ts";
import {
  BoundedCapture,
  OUTPUT_HEAD_CHARS,
  OUTPUT_TAIL_CHARS,
  SANDBOX_DEFINITIONS,
  SANDBOX_TOOL_NAMES,
  checkInput,
} from "../src/trial-sandbox.ts";

const here = dirname(fileURLToPath(import.meta.url));
const profilePath = join(here, "..", "profiles", "trial-361.opencode.jsonc");

type Effect = "allow" | "deny" | "ask";
interface Rule {
  readonly action: string;
  readonly resource: string;
  readonly effect: Effect;
}
interface Profile {
  readonly permissions: readonly Rule[];
}

/** OpenCode's documented matching: `*` and `?` over the whole value, everything else literal. */
function matches(pattern: string, value: string): boolean {
  const source = [...pattern]
    .map((char) => {
      if (char === "*") return ".*";
      if (char === "?") return ".";
      return char.replace(/[.+^${}()|[\]\\]/g, "\\$&");
    })
    .join("");
  return new RegExp(`^${source}$`, "s").test(value);
}

/** The last matching rule of one list, or `undefined` when no rule matches. */
function lastMatch(rules: readonly Rule[], action: string, resource: string): Effect | undefined {
  let found: Effect | undefined;
  for (const rule of rules) {
    if (matches(rule.action, action) && matches(rule.resource, resource)) found = rule.effect;
  }
  return found;
}

/** The effective decision: the permission list's last match (OpenCode's rule), else `ask`. */
function decide(profile: Profile, action: string, resource: string): Effect {
  return lastMatch(profile.permissions, action, resource) ?? "ask";
}

function readProfile(): Profile {
  const text = readFileSync(profilePath, "utf8").replace(/^\s*\/\/.*$/gm, "");
  return JSON.parse(text) as Profile;
}

const profile = readProfile();

describe("trial-361 permission profile (last match wins)", () => {
  test.each([
    ["edit", "api/app.py", "allow"],
    ["edit", ".git/hooks/pre-commit", "deny"],
    ["edit", "api/.git/config", "deny"],
    ["edit", ".opencode/opencode.jsonc", "deny"],
    ["edit", "opencode.jsonc", "deny"],
    ["edit", ".gitattributes", "deny"],
    ["read", "app.py", "allow"],
    ["external_directory", "/home/slipfork/trial-361/x", "deny"],
    ["subagent", "explore", "deny"],
    ["execute", "*", "deny"],
    ["webfetch", "https://example.com", "deny"],
    ["shell", "rm -rf /", "deny"],
    ["shell", "git status", "allow"],
    ["shell", "git status --short", "allow"],
    ["shell", "git diff --stat", "allow"],
    ["shell", "git diff --output=/home/slipfork/x", "deny"],
    ["shell", "git diff --ext-diff", "deny"],
    ["shell", "git diff --no-index /etc/hostname /dev/null", "deny"],
    ["shell", "git log --output=/home/slipfork/x -p -1", "deny"],
    ["shell", "git -c alias.zz=!id zz", "deny"],
    ["shell", "git push origin main", "allow"],
    ["shell", "git push origin HEAD:refs/heads/trial/361", "allow"],
    ["shell", "git push --receive-pack=touch-x git-receive-pack origin main", "deny"],
    ["shell", "git push --force origin main", "deny"],
    ["shell", "git push origin +main", "deny"],
    ["shell", "git commit -m message", "allow"],
    ["shell", "git commit --amend -m x", "deny"],
    ["shell", "git commit -F /etc/hostname", "deny"],
    ["shell", "git switch -c trial/361", "allow"],
    ["shell", "git switch main", "deny"],
    ["shell", "gh pr create --title x", "deny"],
    ["shell", "gh pr create --body-file /etc/hostname", "deny"],
    ["shell", "gh pr merge 1", "deny"],
  ] as const)("%s %s -> %s", (action, resource, expected) => {
    expect(decide(profile, action, resource)).toBe(expected);
  });

  test("every sandbox tool is allowed and nothing else of the tool surface is", () => {
    for (const name of SANDBOX_TOOL_NAMES) expect(decide(profile, name, "*")).toBe("allow");
    expect(decide(profile, "slipfork_destroy", "*")).toBe("deny");
  });
});

describe("sandbox tools", () => {
  test("no tool takes a project, fork, world, directory or path input", () => {
    for (const definition of SANDBOX_DEFINITIONS) {
      const properties = Object.keys(
        (definition.input.properties as Record<string, unknown>) ?? {},
      );
      for (const forbidden of ["project", "fork", "world", "directory", "cwd", "path"]) {
        expect(properties).not.toContain(forbidden);
      }
      expect(definition.input.additionalProperties).toBe(false);
    }
  });

  test("a forbidden input is refused with the exact call to make instead", () => {
    const refusal = checkInput("slipfork_exec", { command: "pytest", fork: "other" });
    expect(refusal.ok).toBe(false);
    if (refusal.ok) return;
    expect(refusal.message).toContain('takes no "fork"');
    expect(refusal.message).toContain('slipfork_exec with {"command": "<shell command>"}');
  });

  test("exec builds argv after --, with an optional service and no fork name", () => {
    expect(checkInput("slipfork_exec", { command: "pytest -q" })).toMatchObject({
      ok: true,
      args: ["exec", "--", "sh", "-c", "pytest -q"],
    });
    expect(checkInput("slipfork_exec", { command: "x", service: "api" })).toMatchObject({
      ok: true,
      args: ["exec", "api", "--", "sh", "-c", "x"],
    });
  });

  test("a service id cannot smuggle a CLI flag", () => {
    expect(checkInput("slipfork_logs", { service: "--json" }).ok).toBe(false);
    expect(checkInput("slipfork_restart", { service: "-s" }).ok).toBe(false);
  });

  test("logs tail is bounded and defaults to 100 lines", () => {
    expect(checkInput("slipfork_logs", { service: "api", tail: 10_000 }).ok).toBe(false);
    expect(checkInput("slipfork_logs", { service: "api" })).toMatchObject({ ok: true, tail: 100 });
  });
});

describe("bounded output", () => {
  test("keeps the head and the tail and counts the elided middle", () => {
    const capture = new BoundedCapture();
    const chunk = "x".repeat(1000);
    for (let index = 0; index < 100; index += 1) capture.append(chunk);
    const result = capture.result();
    expect(result.text.length).toBeLessThan(OUTPUT_HEAD_CHARS + OUTPUT_TAIL_CHARS + 100);
    expect(result.elidedChars).toBe(100_000 - OUTPUT_HEAD_CHARS - OUTPUT_TAIL_CHARS);
  });

  test("short output passes through whole", () => {
    const capture = new BoundedCapture();
    capture.append("hello\n");
    expect(capture.result()).toEqual({ text: "hello\n", elidedChars: 0 });
  });
});

describe("fork resolution", () => {
  test("a session inside .forks/<fork> resolves to that fork; the project root does not", () => {
    expect(forkFromCheckout("/p/notes", "/p/notes/.forks/f1/api")).toBe("f1");
    expect(forkFromCheckout("/p/notes", "/p/notes")).toBeUndefined();
  });
});
