import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import type { SlipforkToolName } from "../src/tool-inputs.ts";
import { CliToolRunner } from "../src/tool-runner.ts";
import {
  BoundedCapture,
  OUTPUT_HEAD_CHARS,
  OUTPUT_TAIL_CHARS,
  SlipforkTools,
  renderRun,
} from "../src/tools.ts";

describe("a foreign name is refused, and the CLI never runs", () => {
  let base = "";
  let marker = "";
  let binary = "";

  beforeAll(() => {
    base = mkdtempSync("/var/tmp/slipfork-tools-foreign-");
    marker = join(base, "ran.marker");
    binary = join(base, "slipfork");
    // A real script: if the runner ever starts it, the marker file appears.
    writeFileSync(binary, `#!/bin/sh\necho ran > ${marker}\n`);
    chmodSync(binary, 0o755);
  });
  afterAll(() => {
    rmSync(base, { recursive: true, force: true });
  });

  const tools = (): SlipforkTools =>
    new SlipforkTools(base, new CliToolRunner({ binary, env: {} }), async () => base, ["web"]);
  const cases: readonly [SlipforkToolName, Record<string, unknown>, string][] = [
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
      const out = await tools().execute(name, input, { sessionID: "s" });
      expect(out).toContain(`${name} takes no "`);
      expect(out).toContain(`next: call ${call}`);
      expect(existsSync(marker)).toBe(false);
    });
  }

  test("control: an accepted call does start the script, so the marker shows a run", async () => {
    rmSync(marker, { force: true });
    await tools().execute("slipfork_status", {}, { sessionID: "s" });
    expect(existsSync(marker)).toBe(true);
  });
});

describe("a world that is not running gets the one step, after the CLI's own line", () => {
  // The CLI's exact no-world lines (from the built binary): exec and restart say the first, logs the second.
  const run = (stderr: string) => ({
    exitCode: 1,
    stdout: { text: "", elidedChars: 0 },
    stderr: { text: stderr, elidedChars: 0 },
  });
  const checked = { ok: true as const, args: [], tail: 100 };
  const step = "next: call slipfork_up with {}";
  const exact = "error: no world is running in this project\nnext: run `slipfork up` first\n";

  test("exec and restart keep the CLI's lines and add the step last", () => {
    for (const name of ["slipfork_exec", "slipfork_restart"] as const) {
      const out = renderRun(name, "feat", checked, run(exact));
      expect(out).toBe(`exit 1\n--- stderr ---\n${exact.trimEnd()}\n${step}`);
    }
  });

  test("logs for a service that is not up gets the step too, and keeps the CLI's line", () => {
    const logs = "✗ 'api' is not running and has no captured logs\nnext: list recorded runs with `slipfork logs --runs`\n";
    const out = renderRun("slipfork_logs", "feat", checked, run(logs));
    expect(out).toContain("is not running and has no captured logs");
    expect(out.endsWith(step)).toBe(true);
  });

  test("a failure that is not a missing world gets no step", () => {
    const out = renderRun("slipfork_exec", "feat", checked, run("error: `x` is not on Btrfs\n"));
    expect(out).not.toContain(step);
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
