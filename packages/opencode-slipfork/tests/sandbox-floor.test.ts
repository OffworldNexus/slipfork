import { afterAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";

import { permissionVerdict, toolInputVerdict } from "../src/floor.ts";
import { shellVerdict } from "../src/git-floor.ts";

// The sandbox floor, run on harmless markers in a scratch folder. Every refusal names the next call.

const scratch = mkdtempSync("/var/tmp/sandbox-floor-");
const ROOT = join(scratch, "notes");
mkdirSync(ROOT, { recursive: true });
afterAll(() => rmSync(scratch, { recursive: true, force: true }));

describe("the shell floor accepts the listed git forms", () => {
  for (const command of [
    "git status",
    "git status --short",
    "git status --porcelain",
    "git status -s",
    "git diff",
    "git diff --cached --stat",
    "git log --oneline",
    "git log --oneline -p",
    "git log -5",
    "git log --decorate -3",
    "git log --oneline -5 -- api/app.py",
    "git show --no-patch -s",
    "git ls-files --others --exclude-standard",
    "git add -- api/app.py",
    'git add "api/app.py"',
    'git commit -m "add the notes endpoint"',
    'git commit --message "add the notes endpoint"',
    "git commit -m 'two words'",
    'git commit -m "says \\"hi\\" {ok: true}"',
    'git commit -m "a \\$5 and a \\\\ slash"',
    "git commit -m 'costs $5 ~ fine'",
    "git switch -c trial/361",
    "git push origin HEAD",
    "git push -u origin trial/361",
    "git push --set-upstream origin trial/361",
    'git push "origin" "HEAD"',
  ]) {
    test(command, () => expect(shellVerdict(command, ROOT)).toBeUndefined());
  }
});

describe("the shell floor refuses each form and names the next call", () => {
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
    ["git push -f origin HEAD", /-f is refused for git push/],
    ["git push origin +HEAD:main", /is not a branch name at origin/],
    ["git commit -F msg.txt", /-F is refused for git commit/],
    ["git commit", /needs -m <message>/],
    ["git remote add x /tmp", /git remote is not in the sandbox's list/],
    ["git add ../outside.txt", /staging/],
    ["git add .opencode/opencode.jsonc", /staging/],
    ["git diff --output=/tmp/x", /is refused/],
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

describe("git options: exact spelling of the accepted list only", () => {
  const refused: readonly [string, RegExp][] = [
    ["git add --pathspec-from-file=list.txt", /--pathspec-from-file=list\.txt is refused for git add/],
    ["git add --pathspec-from-file list.txt", /--pathspec-from-file is refused for git add/],
    ["git add --fil=x -- api", /--fil=x is refused for git add/],
    ["git add -A", /-A is refused for git add/],
    ["git log -Oorder.txt", /-Oorder\.txt is refused for git log/],
    ["git log -5x", /-5x is refused for git log/],
    ["git log -3 -p -Oorder.txt", /-Oorder\.txt is refused for git log/],
    ["git status -5", /-5 is refused for git status/],
    ["git log --output=x", /--output=x is refused for git log/],
    ["git ls-files --others --exclude-from=ignore.txt", /--exclude-from=ignore\.txt is refused for git ls-files/],
    ["git diff --ext-diff", /--ext-diff is refused for git diff/],
    ["git diff --fil=x", /--fil=x is refused for git diff/],
    ["git push --forc origin HEAD", /--forc is refused for git push/],
    ["git push --set-upstrea origin HEAD", /--set-upstrea is refused for git push/],
    ["git push --delete origin x", /--delete is refused for git push/],
    ["git status -sb", /-sb is refused for git status/],
    ["git commit --message=x", /--message=x is refused for git commit/],
    ["git commit -am x", /-am is refused for git commit/],
    ["git switch -f trial/361", /-f is refused for git switch/],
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
    ['git diff "--output=/tmp/marker"', /--output=\/tmp\/marker is refused/],
    ['git push "-f" origin HEAD', /-f is refused for git push/],
    ['git commit -"F" msg.txt', /-F is refused for git commit/],
    ['git commit -m "two words" "-F"', /-F is refused for git commit/],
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
  test("permission: a plain git status passes the floor", () => {
    expect(permissionVerdict({ action: "shell", resources: ["git status"] }, ROOT)).toBeUndefined();
  });
  test("permission: a gh form the floor accepts passes the floor; the profile decides", () => {
    expect(permissionVerdict({ action: "shell", resources: ["gh pr view 1"] }, ROOT)).toBeUndefined();
  });
  test("permission: a gh form outside the list is refused", () => {
    expect(permissionVerdict({ action: "shell", resources: ["gh pr merge 1"] }, ROOT)).toMatch(
      /gh pr merge is not in the sandbox's list/,
    );
  });
  test("permission: a tool outside the sandbox is refused with the call to make", () => {
    expect(permissionVerdict({ action: "bash", resources: ["*"] }, ROOT)).toMatch(
      /bash is not available in a sandboxed session. next: use slipfork_exec/,
    );
  });
  test("execute: shell input.command is checked", () => {
    expect(toolInputVerdict("shell", { command: "git status; touch m" }, ROOT)).toMatch(
      /one plain git command only/,
    );
    expect(toolInputVerdict("shell", { command: "git status" }, ROOT)).toBeUndefined();
  });
  test("execute: a quoted refused option is refused, a normal commit passes", () => {
    expect(toolInputVerdict("shell", { command: 'git diff "--output=/tmp/marker"' }, ROOT)).toMatch(/is refused/);
    expect(toolInputVerdict("shell", { command: 'git commit -m "two words"' }, ROOT)).toBeUndefined();
  });
  test("execute: a shell call without a command is refused", () => {
    expect(toolInputVerdict("shell", {}, ROOT)).toMatch(/the command is empty/);
  });
  test("execute: a read outside the project is refused", () => {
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
