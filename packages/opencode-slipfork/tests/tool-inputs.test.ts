import { describe, expect, test } from "bun:test";

import { forkFromCheckout } from "../src/coordinator.ts";
import {
  SLIPFORK_TOOL_NAMES,
  TOOL_DEFINITIONS,
  checkInput,
  forkfileServiceIds,
  toolDefinitions,
} from "../src/tool-inputs.ts";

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
  test("the plugin registers exactly the five slipfork_* tools", () => {
    expect([...SLIPFORK_TOOL_NAMES]).toEqual([
      "slipfork_exec",
      "slipfork_logs",
      "slipfork_status",
      "slipfork_up",
      "slipfork_restart",
    ]);
    expect(TOOL_DEFINITIONS.map((definition) => definition.name)).toEqual([...SLIPFORK_TOOL_NAMES]);
  });

  test("no tool takes a project, fork, world, directory, cwd, path, worktree or url input", () => {
    for (const definition of TOOL_DEFINITIONS) {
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

describe("fork resolution and service ids", () => {
  test("a session inside .forks/<fork> resolves to that fork; the project root does not", () => {
    expect(forkFromCheckout("/p/notes", "/p/notes/.forks/f1/api")).toBe("f1");
    expect(forkFromCheckout("/p/notes", "/p/notes")).toBeUndefined();
  });

  test("service ids come from the Forkfile, in file order, and the enum lists them", () => {
    expect(forkfileServiceIds(FORKFILE)).toEqual(["web", "worker"]);
    const exec = toolDefinitions(["web", "worker"]).find((d) => d.name === "slipfork_exec");
    const service = (exec?.input.properties as Record<string, { enum?: string[] }>).service;
    expect(service?.enum).toEqual(["web", "worker"]);
  });

  test("tools without a service input are unchanged", () => {
    const status = toolDefinitions(["web", "worker"]).find((d) => d.name === "slipfork_status");
    expect(status?.input).toEqual({ type: "object", properties: {}, additionalProperties: false });
  });

  test("the restart description says when to call it", () => {
    const restart = toolDefinitions([]).find((d) => d.name === "slipfork_restart");
    expect(restart?.description).toContain("Call it after you change code");
  });
});
