import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { CliToolRunner } from "../src/tool-runner.ts";
import { SlipforkTools } from "../src/tools.ts";

// Which world a session's call runs in, through the real CLI adapter. The binary is a real script
// under /var/tmp that prints its working directory and its arguments; nothing here fakes the runner.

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

function toolsWith(sessions: Record<string, string | undefined>): SlipforkTools {
  const runner = new CliToolRunner({ binary, env: {} });
  return new SlipforkTools(root, runner, async (sessionID) => sessions[sessionID], ["api"]);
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

  test("a folder that is neither a fork nor the project gets the one step to take, and nothing runs", async () => {
    const out = await toolsWith({ s: `${root}/src` }).execute("slipfork_up", {}, { sessionID: "s" });
    expect(out).toContain("next: start a session in the project folder or in its fork");
    expect(out).not.toContain("cwd=");
  });

  test("an unknown session gets the one step to take, and nothing runs", async () => {
    const out = await toolsWith({}).execute("slipfork_status", {}, { sessionID: "nobody" });
    expect(out).toMatch(/runs only in the project folder or a Slipfork fork/);
    expect(out).toContain("next: start a session");
    expect(out).not.toContain("exit ");
  });
});
