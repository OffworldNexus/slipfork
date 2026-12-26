import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { CliSandboxRunner } from "../src/sandbox-runner.ts";
import { SlipforkSandbox } from "../src/trial-sandbox.ts";

// Which world a session's call runs in, through the real CLI adapter. The binary is a real script
// under /var/tmp that prints its working directory and its arguments; nothing here fakes the runner.

let base = "";
let root = "";
let binary = "";

beforeAll(() => {
  base = mkdtempSync("/var/tmp/sandbox-world-");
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

function sandboxWith(sessions: Record<string, string | undefined>): SlipforkSandbox {
  const runner = new CliSandboxRunner({ binary, env: {} });
  return new SlipforkSandbox(root, runner, async (sessionID) => sessions[sessionID], ["api"]);
}

describe("each session's call runs in the world its directory names", () => {
  test("a session in a fork checkout runs in that checkout", async () => {
    const out = await sandboxWith({ s: `${root}/.forks/f1/api` }).execute("slipfork_up", {}, { sessionID: "s" });
    expect(out.startsWith("exit 0\n")).toBe(true);
    expect(out).toContain(`cwd=${root}/.forks/f1/api\n`);
  });

  test("a session in the project folder runs in the project world", async () => {
    const out = await sandboxWith({ s: root }).execute("slipfork_up", {}, { sessionID: "s" });
    expect(out).toContain(`cwd=${root}\n`);
  });

  test("exec passes its command through to the CLI from the fork checkout", async () => {
    const out = await sandboxWith({ s: `${root}/.forks/f1` }).execute(
      "slipfork_exec",
      { command: "echo hi" },
      { sessionID: "s" },
    );
    expect(out).toContain(`cwd=${root}/.forks/f1\n`);
    expect(out).toContain("sh -c echo hi");
  });

  test("a session in a folder that is neither a fork nor the project gets the next call, and nothing runs", async () => {
    const out = await sandboxWith({ s: `${root}/src` }).execute("slipfork_up", {}, { sessionID: "s" });
    expect(out).toContain("next: there is no tool call for that");
    expect(out).not.toContain("cwd=");
  });

  test("an unknown session gets the next call, and nothing runs", async () => {
    const out = await sandboxWith({}).execute("slipfork_status", {}, { sessionID: "nobody" });
    expect(out).toMatch(/runs only in a Slipfork fork checkout/);
    expect(out).toContain("next: ");
    expect(out).not.toContain("exit ");
  });
});
