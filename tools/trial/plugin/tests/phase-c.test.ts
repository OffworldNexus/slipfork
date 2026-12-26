import { describe, expect, test } from "bun:test";

import {
  checkInput,
  forkfileServiceIds,
  sandboxContextLine,
  sandboxDefinitions,
  SHELL_DESCRIPTION,
} from "../src/trial-sandbox.ts";
import { SerialGate } from "../src/serial.ts";

// Trial #361 phase C: the fixes for the phase-B causes (restart, service ids, shell, serial shell).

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

describe("service ids come from the Forkfile", () => {
  test("every declared service, in file order", () => {
    expect(forkfileServiceIds(FORKFILE)).toEqual(["web", "worker"]);
  });
  test("the enum on each tool's service input lists them; tools without one are unchanged", () => {
    const defs = sandboxDefinitions(["web", "worker"]);
    const exec = defs.find((d) => d.name === "slipfork_exec");
    const status = defs.find((d) => d.name === "slipfork_status");
    const service = (exec?.input.properties as Record<string, { enum?: string[] }>).service;
    expect(service?.enum).toEqual(["web", "worker"]);
    expect(status?.input).toEqual({ type: "object", properties: {}, additionalProperties: false });
  });
  test("a service id not in the Forkfile is refused, and the refusal names the ids", () => {
    const checked = checkInput("slipfork_restart", { service: "api" }, ["web", "worker"]);
    expect(checked.ok).toBe(false);
    if (checked.ok) return;
    expect(checked.message).toContain("one of web, worker");
    expect(checked.message).toContain("next: call");
  });
  test("a declared id passes", () => {
    const checked = checkInput("slipfork_restart", { service: "worker" }, ["web", "worker"]);
    expect(checked.ok).toBe(true);
  });
});

describe("the context line names the ids and the restart rule", () => {
  test("it lists the service ids", () => {
    expect(sandboxContextLine(["web", "worker"])).toContain("Service ids: web, worker.");
  });
  test("it says when to restart and that the shell is git only", () => {
    const line = sandboxContextLine(["web"]);
    expect(line).toContain("slipfork_restart");
    expect(line).toContain("exactly one plain git command");
  });
});

describe("the restart description says when to call it", () => {
  test("slipfork_restart says to call it after a code, Forkfile or dependency change", () => {
    const restart = sandboxDefinitions([]).find((d) => d.name === "slipfork_restart");
    expect(restart?.description).toContain("Call it after you change code");
  });
});

describe("the shell description says one plain git command", () => {
  test("it names the accepted forms and sends everything else to slipfork_exec", () => {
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
    await gate.enter("s2", "b");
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
