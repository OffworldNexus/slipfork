import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { forkFromCheckout } from "../src/coordinator.ts";
import { CliSandboxRunner } from "../src/sandbox-runner.ts";
import { BoundedCapture, OUTPUT_HEAD_CHARS, OUTPUT_TAIL_CHARS, SlipforkSandbox } from "../src/sandbox.ts";
import {
  SANDBOX_DEFINITIONS,
  SANDBOX_TOOL_NAMES,
  SHELL_DESCRIPTION,
  checkInput,
  forkfileServiceIds,
  mcpServersToRemove,
  sandboxContextLine,
  sandboxDefinitions,
  toolsToRemove,
  type SandboxToolName,
} from "../src/sandbox-tools.ts";
import { SerialGate } from "../src/serial.ts";

const FORKFILE = `# forkfile: 0.1

image api {
    service web {
        port 8000
        run: @uv run uvicorn app:api --port $port
    }
    service worker {
        run: @uv run python worker.py
    }
}
`;

describe("the five tools and their inputs", () => {
  test("the sandbox registers exactly the five slipfork_* tools", () => {
    expect([...SANDBOX_TOOL_NAMES]).toEqual([
      "slipfork_exec",
      "slipfork_logs",
      "slipfork_status",
      "slipfork_up",
      "slipfork_restart",
    ]);
    expect(SANDBOX_DEFINITIONS.map((definition) => definition.name)).toEqual([...SANDBOX_TOOL_NAMES]);
  });

  test("no tool takes a project, fork, world, directory, cwd, path, worktree or url input", () => {
    for (const definition of SANDBOX_DEFINITIONS) {
      const properties = Object.keys((definition.input.properties as Record<string, unknown>) ?? {});
      for (const forbidden of ["project", "fork", "world", "directory", "cwd", "path", "worktree", "url"]) {
        expect(properties).not.toContain(forbidden);
      }
      expect(definition.input.additionalProperties).toBe(false);
    }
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

  test("a forbidden input is refused with the exact call to make instead", () => {
    const refusal = checkInput("slipfork_exec", { command: "pytest", fork: "other" });
    expect(refusal.ok).toBe(false);
    if (refusal.ok) return;
    expect(refusal.message).toContain('takes no "fork"');
    expect(refusal.message).toContain('slipfork_exec with {"command": "<shell command>"}');
  });

  test("a service id cannot smuggle a CLI flag", () => {
    expect(checkInput("slipfork_logs", { service: "--json" }).ok).toBe(false);
    expect(checkInput("slipfork_restart", { service: "-s" }).ok).toBe(false);
  });

  test("logs tail is bounded and defaults to 100 lines", () => {
    expect(checkInput("slipfork_logs", { service: "api", tail: 10_000 }).ok).toBe(false);
    expect(checkInput("slipfork_logs", { service: "api" })).toMatchObject({ ok: true, tail: 100 });
  });

  test("a service outside the Forkfile is refused with the ids to use", () => {
    const checked = checkInput("slipfork_restart", { service: "api" }, ["web", "worker"]);
    expect(checked.ok).toBe(false);
    if (checked.ok) return;
    expect(checked.message).toContain("one of web, worker");
    expect(checked.message).toContain("next: call");
  });

  test("a declared service id passes", () => {
    expect(checkInput("slipfork_restart", { service: "worker" }, ["web", "worker"]).ok).toBe(true);
  });
});

describe("a foreign name is refused, and the runner never runs", () => {
  let base = "";
  let marker = "";
  let binary = "";

  beforeAll(() => {
    base = mkdtempSync("/var/tmp/sandbox-foreign-");
    marker = join(base, "ran.marker");
    binary = join(base, "slipfork");
    // A real script: if the runner ever starts it, the marker file appears.
    writeFileSync(binary, `#!/bin/sh\necho ran > ${marker}\n`);
    chmodSync(binary, 0o755);
    mkdirSync(join(base, "unused"));
  });
  afterAll(() => {
    rmSync(base, { recursive: true, force: true });
  });

  const sandbox = (): SlipforkSandbox =>
    new SlipforkSandbox(base, new CliSandboxRunner({ binary, env: {} }), async () => base, ["web"]);
  const cases: readonly [SandboxToolName, Record<string, unknown>, string][] = [
    ["slipfork_exec", { command: "pytest", world: "other" }, 'slipfork_exec with {"command": "<shell command>"}'],
    ["slipfork_logs", { service: "web", world: "other" }, 'slipfork_logs with {"service": "<service id>"}'],
    ["slipfork_status", { world: "other" }, "slipfork_status with {}"],
    ["slipfork_up", { fork: "other" }, "slipfork_up with {}"],
    [
      "slipfork_restart",
      { service: "web", project: "other" },
      'slipfork_restart with {} or {"service": "<service id>"}',
    ],
  ];
  for (const [name, input, call] of cases) {
    test(`${name} with a foreign name`, async () => {
      rmSync(marker, { force: true });
      const out = await sandbox().execute(name, input, { sessionID: "s" });
      expect(out).toContain(`${name} takes no "`);
      expect(out).toContain(`next: call ${call}`);
      expect(existsSync(marker)).toBe(false);
    });
  }

  test("control: an accepted call does start the script, so the marker shows a run", async () => {
    rmSync(marker, { force: true });
    await sandbox().execute("slipfork_status", {}, { sessionID: "s" });
    expect(existsSync(marker)).toBe(true);
  });
});

describe("tool and MCP removal", () => {
  test("sandbox off removes nothing", () => {
    expect(toolsToRemove(false, ["bash", "read", "slipfork_exec", "websearch"])).toEqual([]);
    expect(mcpServersToRemove(false, ["github", "local"])).toEqual([]);
  });

  test("sandbox on removes every tool outside the sandbox list, and every MCP server", () => {
    expect(toolsToRemove(true, ["bash", "read", "shell", "slipfork_exec", "websearch"])).toEqual(["bash", "websearch"]);
    expect(mcpServersToRemove(true, ["github", "local"])).toEqual(["github", "local"]);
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

describe("fork resolution and the model's context", () => {
  test("a session inside .forks/<fork> resolves to that fork; the project root does not", () => {
    expect(forkFromCheckout("/p/notes", "/p/notes/.forks/f1/api")).toBe("f1");
    expect(forkFromCheckout("/p/notes", "/p/notes")).toBeUndefined();
  });

  test("service ids come from the Forkfile, in file order, and the enum lists them", () => {
    expect(forkfileServiceIds(FORKFILE)).toEqual(["web", "worker"]);
    const exec = sandboxDefinitions(["web", "worker"]).find((d) => d.name === "slipfork_exec");
    const service = (exec?.input.properties as Record<string, { enum?: string[] }>).service;
    expect(service?.enum).toEqual(["web", "worker"]);
  });

  test("tools without a service input are unchanged", () => {
    const status = sandboxDefinitions(["web", "worker"]).find((d) => d.name === "slipfork_status");
    expect(status?.input).toEqual({ type: "object", properties: {}, additionalProperties: false });
  });

  test("the restart description says when to call it", () => {
    const restart = sandboxDefinitions([]).find((d) => d.name === "slipfork_restart");
    expect(restart?.description).toContain("Call it after you change code");
  });

  test("the context line names the ids, the restart rule and the git-only shell", () => {
    const line = sandboxContextLine(["web", "worker"]);
    expect(line).toContain("Service ids: web, worker.");
    expect(line).toContain("slipfork_restart");
    expect(line).toContain("exactly one plain git command");
  });

  test("the shell description names the accepted forms and sends everything else to slipfork_exec", () => {
    expect(SHELL_DESCRIPTION).toContain("exactly one plain git command");
    expect(SHELL_DESCRIPTION).toContain("git push origin <branch>");
    expect(SHELL_DESCRIPTION).toContain("slipfork_exec");
  });
});

describe("shell calls of one session run one after another", () => {
  test("a second call waits until the first one leaves", async () => {
    const gate = new SerialGate(5_000);
    await gate.enter("s1", "commit");
    let pushed = false;
    const push = gate.enter("s1", "push").then(() => {
      pushed = true;
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(pushed).toBe(false);
    gate.leave("commit");
    await push;
    expect(pushed).toBe(true);
  });

  test("another session is not held back", async () => {
    const gate = new SerialGate(5_000);
    await gate.enter("s1", "a");
    const winner = await Promise.race([
      gate.enter("s2", "b").then(() => "entered"),
      new Promise<string>((resolve) => setTimeout(() => resolve("waiting"), 200)),
    ]);
    expect(winner).toBe("entered");
    gate.leave("a");
    gate.leave("b");
  });

  test("a call that never leaves delays the next one by at most the wait", async () => {
    const gate = new SerialGate(30);
    await gate.enter("s1", "stuck");
    const started = Date.now();
    await gate.enter("s1", "next");
    expect(Date.now() - started).toBeLessThan(1_000);
  });
});
