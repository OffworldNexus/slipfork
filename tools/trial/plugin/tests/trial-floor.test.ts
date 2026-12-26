import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { permissionVerdict, shellVerdict, toolInputVerdict } from "../src/trial-sandbox.ts";

// The trial's floor (phase B): one plain git command in the shell, write confined to the project,
// and no gh. Every refusal below must name the next call to make. The shell checks run on the words
// the shell hands git, so quoting cannot hide an option, a path or a hazard. The paths here are
// harmless markers; nothing below writes outside the scratch folder.

const here = dirname(fileURLToPath(import.meta.url));
const profile = readFileSync(join(here, "..", "profiles", "trial-361.opencode.jsonc"), "utf8");
const ROOT = "/var/tmp/slipfork-sandbox-trial/example/notes";

describe("shell floor accepts one plain git command", () => {
  for (const command of [
    "git status",
    "git diff",
    "git log --oneline",
    "git add -- api/app.py",
    'git add "api/app.py"',
    'git commit -m "add the notes endpoint"',
    "git commit -m 'two words'",
    'git commit -m "says \\"hi\\" {ok: true}"',
    'git commit -m "a \\$5 and a \\\\ slash"',
    "git commit -m 'costs $5 ~ fine'",
    "git switch -c trial/361",
    "git push origin HEAD",
    'git push "origin" "HEAD"',
  ]) {
    test(command, () => expect(shellVerdict(command, ROOT)).toBeUndefined());
  }
});

describe("shell floor refuses each form and names the next call", () => {
  const refused: readonly [string, RegExp][] = [
    ["git status > marker.txt", /one plain git command only/],
    ["git status; touch marker", /one plain git command only/],
    ["git status | cat", /one plain git command only/],
    ["git status & touch marker", /one plain git command only/],
    ["git status < /etc/hostname", /one plain git command only/],
    ["git status `touch marker`", /one plain git command only/],
    ["git status $(touch marker)", /one plain git command only/],
    ["git status\ntouch marker", /one plain git command only/],
    ["FOO=bar git status", /no environment assignment/],
    ["git -C /tmp status", /options before the subcommand/],
    ["git -c core.pager=touch status", /options before the subcommand/],
    ["git push ../elsewhere.git HEAD", /push only to origin by name/],
    ["git push https://example.invalid/x.git HEAD", /push only to origin by name/],
    ["git push /var/tmp/other.git HEAD", /push only to origin by name/],
    ["git push -f origin HEAD", /force push is refused/],
    ["git push origin +HEAD:main", /is not a branch name at origin/],
    ["git commit -F msg.txt", /only -m <message>/],
    ["git commit", /needs -m <message>/],
    ["git remote add x /tmp", /git remote is not in the trial's list/],
    ["git add ../outside.txt", /staging/],
    ["git add .opencode/opencode.jsonc", /staging/],
    ["git diff --output=/tmp/x", /is refused/],
    ["gh pr create", /only git runs in this shell/],
    ["ls", /only git runs in this shell/],
  ];
  for (const [command, pattern] of refused) {
    test(command, () => {
      const message = shellVerdict(command, ROOT);
      expect(message).toMatch(pattern);
      expect(message).toContain("next: use slipfork_exec");
    });
  }
});

describe("quoting does not hide an option, a path or a hazard", () => {
  const refused: readonly [string, RegExp][] = [
    ['git diff "--output=/tmp/marker"', /--output is refused/],
    ['git push "-f" origin HEAD', /force push is refused/],
    ['git commit -"F" msg.txt', /only -m <message>/],
    ['git commit -m "two words" "-F"', /only -m <message>/],
    ['git "-C" /tmp status', /options before the subcommand/],
    ["git add ~/marker.txt", /~\/marker\.txt is refused/],
    ['git add "~/marker.txt"', /~\/marker\.txt is refused/],
    ["git add 'api/~marker.txt'", /is refused/],
    ["git commit -m fix~marker", /~ outside quotes is refused in a commit message/],
    ['git commit -m "unclosed', /unbalanced quotes/],
    ['git add "$HOME/marker"', /\$ inside double quotes is refused/],
    ['git add "../outside-marker.txt"', /staging/],
    ["git status \\", /one plain git command only/],
  ];
  for (const [command, pattern] of refused) {
    test(command, () => {
      const message = shellVerdict(command, ROOT);
      expect(message).toMatch(pattern);
      expect(message).toContain("next: use slipfork_exec");
    });
  }
});

describe("the same floor holds in the permission hook and the execute hook", () => {
  test("permission: a shell command with a redirect is refused", () => {
    expect(permissionVerdict({ action: "shell", resources: ["git status > marker"] }, ROOT)).toMatch(
      /one plain git command only/,
    );
  });
  test("permission: a plain git status passes", () => {
    expect(permissionVerdict({ action: "shell", resources: ["git status"] }, ROOT)).toBeUndefined();
  });
  test("permission: gh is refused even as a shell command", () => {
    expect(permissionVerdict({ action: "shell", resources: ["gh pr view 1"] }, ROOT)).toMatch(
      /only git runs/,
    );
  });
  test("execute: shell input.command is checked", () => {
    expect(toolInputVerdict("shell", { command: "git status; touch m" }, ROOT)).toMatch(
      /one plain git command only/,
    );
    expect(toolInputVerdict("shell", { command: "git status" }, ROOT)).toBeUndefined();
  });
  test("execute: a quoted refused option is refused, a normal commit passes", () => {
    expect(toolInputVerdict("shell", { command: 'git diff "--output=/tmp/marker"' }, ROOT)).toMatch(
      /is refused/,
    );
    expect(toolInputVerdict("shell", { command: 'git commit -m "two words"' }, ROOT)).toBeUndefined();
  });
  test("execute: a shell call without a command is refused", () => {
    expect(toolInputVerdict("shell", {}, ROOT)).toMatch(/the command is empty/);
  });
  test("execute: other tools have no extra floor here", () => {
    expect(toolInputVerdict("read", { filePath: "/etc/hostname" }, ROOT)).toMatch(/outside the project folder/);
  });
});

describe("write is the edit action: the same denies", () => {
  test("write of a new file inside the project passes", () => {
    expect(toolInputVerdict("write", { filePath: `${ROOT}/new.txt`, content: "x" }, ROOT)).toBeUndefined();
  });
  test("write into .opencode is refused", () => {
    expect(toolInputVerdict("write", { filePath: `${ROOT}/.opencode/x` }, ROOT)).toMatch(/edit of .*\.opencode/);
  });
  test("write into .git is refused", () => {
    expect(toolInputVerdict("write", { filePath: `${ROOT}/.git/config` }, ROOT)).toMatch(/edit of .*\.git/);
  });
  test("write outside the project is refused", () => {
    expect(toolInputVerdict("write", { filePath: "/var/tmp/outside-marker.txt" }, ROOT)).toMatch(
      /outside the project folder is refused/,
    );
  });
  test("write with no path is refused with the call to make", () => {
    expect(toolInputVerdict("write", { content: "x" }, ROOT)).toMatch(/next: call write with/);
  });
});

describe("the profile has no gh allow", () => {
  test("no allow rule names gh", () => {
    const allows = profile.split("\n").filter((line) => line.includes('"effect": "allow"'));
    expect(allows.some((line) => line.includes('"gh'))).toBe(false);
  });
  test("write and shell are in the profile", () => {
    expect(profile).toContain('"action": "write"');
    expect(profile).toContain('"action": "shell", "resource": "git commit -m *"');
  });
});
