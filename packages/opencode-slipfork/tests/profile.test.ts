import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// The shipped sandbox profile must equal the permission profile in the spec's section 3, rule for
// rule and in order. Packing and comments may differ; the parsed JSON may not. The decision table
// below applies OpenCode's last-match rule to the shipped profile.

const here = dirname(fileURLToPath(import.meta.url));
const shipped = readFileSync(join(here, "..", "profiles", "sandbox.opencode.jsonc"), "utf8");
const spec = readFileSync(join(here, "..", "..", "..", "specs", "sandboxed-agents.md"), "utf8");

function withoutComments(text: string): string {
  return text.replace(/^\s*\/\/.*$/gm, "");
}

/** The first jsonc block of the spec's section 3. */
function specProfileBlock(): string {
  const section = spec.indexOf("## 3. The permission profile");
  if (section < 0) throw new Error("the spec has no section 3 heading");
  const open = spec.indexOf("```jsonc", section);
  if (open < 0) throw new Error("the spec's section 3 has no jsonc block");
  const close = spec.indexOf("```", open + "```jsonc".length);
  return spec.slice(open + "```jsonc".length, close);
}

type Effect = "allow" | "deny" | "ask";
interface Rule {
  readonly action: string;
  readonly resource: string;
  readonly effect: Effect;
}
interface Profile {
  readonly plugins: { readonly package: string; readonly options: Record<string, unknown> }[];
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

/** The effective decision: the last matching rule, else `ask`. */
function decide(profile: Profile, action: string, resource: string): Effect {
  let found: Effect | undefined;
  for (const rule of profile.permissions) {
    if (matches(rule.action, action) && matches(rule.resource, resource)) found = rule.effect;
  }
  return found ?? "ask";
}

const profile = JSON.parse(withoutComments(shipped)) as Profile;

describe("the shipped sandbox profile", () => {
  test("equals the spec's section 3 block", () => {
    expect(JSON.parse(withoutComments(shipped))).toEqual(JSON.parse(withoutComments(specProfileBlock())));
  });

  test("turns sandbox mode on in the plugin options", () => {
    expect(profile.plugins).toHaveLength(1);
    expect(profile.plugins[0]?.options.sandbox).toBe(true);
  });

  test("allows exactly the five gh pr forms, after the deny of every gh command", () => {
    const ghAllows = profile.permissions
      .filter((rule) => rule.action === "shell" && rule.effect === "allow" && rule.resource.startsWith("gh"))
      .map((rule) => rule.resource);
    expect(ghAllows).toEqual([
      "gh pr create *",
      "gh pr view",
      "gh pr view *",
      "gh pr checks",
      "gh pr checks *",
    ]);
    const denyIndex = profile.permissions.findIndex((rule) => rule.resource === "gh *");
    const firstAllow = profile.permissions.findIndex((rule) => rule.resource === "gh pr create *");
    expect(denyIndex).toBeGreaterThanOrEqual(0);
    expect(firstAllow).toBeGreaterThan(denyIndex);
  });
});

describe("the last-match decision table over the shipped profile", () => {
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
    ["shell", "gh pr create --title x", "allow"],
    // The profile allows the form; the floor refuses the file option (gh-floor tests).
    ["shell", "gh pr create --body-file /etc/hostname", "allow"],
    ["shell", "gh pr view 1", "allow"],
    ["shell", "gh pr checks 1", "allow"],
    ["shell", "gh pr merge 1", "deny"],
    ["shell", "gh api repos/x", "deny"],
    ["shell", "gh alias list", "deny"],
  ] as const)("%s %s -> %s", (action, resource, expected) => {
    expect(decide(profile, action, resource)).toBe(expected);
  });

  test("every sandbox tool is allowed and nothing else of the tool surface is", () => {
    for (const name of [
      "slipfork_exec",
      "slipfork_logs",
      "slipfork_status",
      "slipfork_up",
      "slipfork_restart",
    ]) {
      expect(decide(profile, name, "*")).toBe("allow");
    }
    expect(decide(profile, "slipfork_destroy", "*")).toBe("deny");
  });
});
