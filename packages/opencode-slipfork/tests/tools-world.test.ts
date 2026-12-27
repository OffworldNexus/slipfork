import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";

import { CliToolRunner } from "../src/tool-runner.ts";
import { type SessionInfo, SlipforkTools } from "../src/tools.ts";
import { gitWorktreesSince } from "../src/worktrees.ts";

// Which world a session's call runs in, through the real CLI adapter. The binary is a real script
// under /var/tmp that prints its working directory and its arguments (its status read is therefore
// not a document, and the state is unknown). Git is the real `git`, in a disk repository. The forks
// and worktrees a status document names are covered by `tools.test.ts`, which reads real documents.

let base = "";
let root = "";
let binary = "";

beforeAll(() => {
  base = mkdtempSync("/var/tmp/slipfork-tools-world-");
  mkdirSync(join(base, "project", ".forks", "f1", "api"), { recursive: true });
  mkdirSync(join(base, "project", "src"), { recursive: true });
  root = realpathSync(join(base, "project"));
  binary = join(base, "slipfork");
  writeFileSync(binary, '#!/bin/sh\necho "cwd=$(pwd -P)"\necho "argv=$*"\n');
  chmodSync(binary, 0o755);
});

afterAll(() => {
  rmSync(base, { recursive: true, force: true });
});

/** The sessions a test names, each created at `createdAt`; a name with no folder is unknown. */
function sessionsOf(
  folders: Record<string, string | undefined>,
  createdAt: number,
): (sessionID: string) => Promise<SessionInfo | undefined> {
  return async (sessionID) => {
    const directory = folders[sessionID];
    return directory === undefined ? undefined : { directory, createdAt };
  };
}

function toolsWith(sessions: Record<string, string | undefined>): SlipforkTools {
  const runner = new CliToolRunner({ binary, env: {} });
  return new SlipforkTools(root, runner, sessionsOf(sessions, 0), ["api"], (since) =>
    gitWorktreesSince(root, since),
  );
}

describe("each session's call runs in the world its directory names", () => {
  test("a session in a fork checkout runs in that checkout", async () => {
    const out = await toolsWith({ s: `${root}/.forks/f1/api` }).execute("slipfork_up", {}, { sessionID: "s" });
    expect(out).toContain("exit 0");
    expect(out).toContain(`cwd=${root}/.forks/f1/api\n`);
  });

  test("a session in the project folder runs in the project world", async () => {
    const out = await toolsWith({ s: root }).execute("slipfork_up", {}, { sessionID: "s" });
    expect(out).toContain(`cwd=${root}\n`);
  });

  test("exec passes its command through to the CLI from the fork checkout, with the facts last", async () => {
    const out = await toolsWith({ s: `${root}/.forks/f1` }).execute(
      "slipfork_exec",
      { command: "echo hi" },
      { sessionID: "s" },
    );
    expect(out).toContain(`cwd=${root}/.forks/f1\n`);
    expect(out).toContain("argv=exec api -- sh -c echo hi");
    // The status read after the call answers with no status document, so the state is unknown.
    expect(out).toContain("service state unknown");
    expect(out.endsWith("exit 0")).toBe(true);
  });

  test("a folder that is neither a fork nor the project names the folder, and the worktree step", async () => {
    const out = await toolsWith({ s: `${root}/src` }).execute("slipfork_up", {}, { sessionID: "s" });
    expect(out).toContain(
      `this session is in ${root}/src, which is neither (a folder made with \`git worktree add\` has no world)`,
    );
    expect(out).toContain(
      'next: call tools.opencode.worktree_create with {"name":"<new-name>"}, then tools.opencode.session.move with the directory it returns',
    );
    expect(out).not.toContain("cwd=");
  });

  test("an unknown session gets the one step to take, and nothing runs", async () => {
    const out = await toolsWith({}).execute("slipfork_status", {}, { sessionID: "nobody" });
    expect(out).toMatch(/runs only in the project folder or a Slipfork fork/);
    expect(out).toContain("next: start a session");
    expect(out).not.toContain("exit ");
  });
});

describe("a worktree made with git: named from the project folder, and no world of its own", () => {
  const SINCE = Date.now() - 60_000;
  const PAST = new Date("2000-01-01T00:00:00Z");
  let repo = "";
  let feat = "";
  let old = "";

  beforeAll(() => {
    repo = join(base, "repo");
    mkdirSync(repo);
    git(repo, ["init", "-q"]);
    git(repo, ["commit", "-q", "--allow-empty", "-m", "init"]);
    git(repo, ["worktree", "add", "-q", ".worktrees/old", "-b", "old"]);
    // A worktree a person made long before this session: its bookkeeping is dated in the past.
    utimesSync(join(repo, ".git", "worktrees", "old", "gitdir"), PAST, PAST);
    git(repo, ["worktree", "add", "-q", ".worktrees/feat", "-b", "feat"]);
    repo = realpathSync(repo);
    feat = join(repo, ".worktrees", "feat");
    old = join(repo, ".worktrees", "old");
  });

  test("the worktrees made since the session began are named; the older one is not", () => {
    expect(gitWorktreesSince(repo, SINCE)).toEqual([feat]);
    expect(gitWorktreesSince(repo, SINCE)).not.toContain(old);
  });

  test("a project with no git folder names no worktrees", () => {
    expect(gitWorktreesSince(root, 0)).toEqual([]);
  });

  test("exec from the project folder names the worktree; the unreadable status keeps it", async () => {
    const tools = new SlipforkTools(
      repo,
      new CliToolRunner({ binary, env: {} }),
      sessionsOf({ s: repo }, SINCE),
      ["api"],
      (since) => gitWorktreesSince(repo, since),
    );
    const out = await tools.execute("slipfork_exec", { command: "echo hi" }, { sessionID: "s" });
    expect(out).toContain("service state unknown");
    expect(out).toContain(
      `note: ${feat} is a git worktree with no Slipfork world: this call ran on the main checkout, not on those files. tools.opencode.worktree_create makes a worktree with a world`,
    );
    expect(out).not.toContain(`note: ${old} is a git worktree`);
  });

  test("a session in that worktree gets the worktree step, and nothing runs", async () => {
    const tools = new SlipforkTools(
      repo,
      new CliToolRunner({ binary, env: {} }),
      sessionsOf({ s: feat }, SINCE),
      ["api"],
      (since) => gitWorktreesSince(repo, since),
    );
    const out = await tools.execute("slipfork_exec", { command: "echo hi" }, { sessionID: "s" });
    expect(out).toContain(
      `this session is in ${feat}, which is neither (a folder made with \`git worktree add\` has no world)`,
    );
    expect(out).toContain("next: call tools.opencode.worktree_create with");
    expect(out).not.toContain("argv=");
  });
});

/** One git command in a test repository, with a fixed identity so commits do not depend on the host. */
function git(cwd: string, args: readonly string[]): void {
  const run = spawnSync("git", ["-c", "commit.gpgsign=false", ...args], {
    cwd,
    encoding: "utf8",
    env: {
      PATH: process.env.PATH ?? "",
      HOME: process.env.HOME ?? "",
      GIT_AUTHOR_NAME: "slipfork tests",
      GIT_AUTHOR_EMAIL: "tests@slipfork.invalid",
      GIT_COMMITTER_NAME: "slipfork tests",
      GIT_COMMITTER_EMAIL: "tests@slipfork.invalid",
    },
  });
  if (run.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${run.stderr}`);
}
