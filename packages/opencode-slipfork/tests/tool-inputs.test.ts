import { describe, expect, test } from "bun:test";

import { forkFromCheckout } from "../src/coordinator.ts";
import {
  SLIPFORK_TOOL_NAMES,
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

function refused(result: ReturnType<typeof checkInput>): string {
  if (result.ok) throw new Error("expected a refusal");
  return result.message;
}

function propertiesOf(name: string, services: readonly string[]): Record<string, unknown> {
  const definition = toolDefinitions(services).find((candidate) => candidate.name === name);
  return (definition?.input.properties ?? {}) as Record<string, unknown>;
}

describe("the five tools and their inputs", () => {
  test("the plugin registers exactly the five slipfork_* tools", () => {
    expect([...SLIPFORK_TOOL_NAMES]).toEqual([
      "slipfork_exec",
      "slipfork_logs",
      "slipfork_status",
      "slipfork_up",
      "slipfork_restart",
    ]);
    expect(toolDefinitions([]).map((definition) => definition.name)).toEqual([...SLIPFORK_TOOL_NAMES]);
  });

  test("no tool takes a project, fork, world, directory, cwd, path, worktree or url input", () => {
    for (const services of [[], ["api"], ["web", "worker"]]) {
      for (const definition of toolDefinitions(services)) {
        const properties = Object.keys(definition.input.properties as Record<string, unknown>);
        for (const forbidden of ["project", "fork", "world", "directory", "cwd", "path", "worktree", "url"]) {
          expect(properties).not.toContain(forbidden);
        }
        expect(definition.input.additionalProperties).toBe(false);
      }
    }
  });

  test("no tool takes a tail input: logs always returns the same 100 lines", () => {
    for (const definition of toolDefinitions(["web", "worker"])) {
      expect(Object.keys(definition.input.properties as Record<string, unknown>)).not.toContain("tail");
    }
    expect(refused(checkInput("slipfork_logs", { service: "web", tail: 10 }, ["web", "worker"]))).toContain(
      'has no "tail" input',
    );
  });

  test("with exactly one service, service is optional and defaults to it; another id is refused", () => {
    expect(Object.keys(propertiesOf("slipfork_exec", ["api"]))).toEqual(["command", "service"]);
    expect(Object.keys(propertiesOf("slipfork_logs", ["api"]))).toEqual(["service"]);
    expect(checkInput("slipfork_logs", {}, ["api"])).toMatchObject({ ok: true, args: ["logs", "api"], service: "api" });
    expect(checkInput("slipfork_restart", {}, ["api"])).toMatchObject({ ok: true, args: ["restart"] });
    expect(refused(checkInput("slipfork_logs", { service: "web" }, ["api"]))).toContain(
      'needs "service" to be one of api',
    );
  });

  test("with several services, service names the ids in its text, and exec and logs require it", () => {
    const exec = propertiesOf("slipfork_exec", ["web", "worker"]).service as { enum?: string[]; description: string };
    expect(exec.enum).toBeUndefined();
    expect(exec.description).toContain("web, worker");
    const execDef = toolDefinitions(["web", "worker"]).find((d) => d.name === "slipfork_exec");
    expect(execDef?.input.required).toEqual(["command", "service"]);
    const logs = toolDefinitions(["web", "worker"]).find((d) => d.name === "slipfork_logs");
    expect(logs?.input.required).toEqual(["service"]);
    // Restart keeps its optional service: without one, every service restarts.
    const restart = toolDefinitions(["web", "worker"]).find((d) => d.name === "slipfork_restart");
    expect(restart?.input.required ?? []).toEqual([]);
  });

  test("exec names its one service to the CLI, and with several it needs the one given", () => {
    expect(checkInput("slipfork_exec", { command: "pytest -q" }, ["api"])).toMatchObject({
      ok: true,
      command: "pytest -q",
      service: "api",
      args: ["exec", "api", "--", "sh", "-c", "pytest -q"],
    });
    expect(checkInput("slipfork_exec", { command: "x", service: "web" }, ["web", "worker"])).toMatchObject({
      ok: true,
      args: ["exec", "web", "--", "sh", "-c", "x"],
    });
    expect(checkInput("slipfork_exec", { command: "pytest -q" }, ["web", "worker"])).toMatchObject({
      ok: false,
      needsService: "pytest -q",
    });
  });

  test("a forbidden input is refused, and the refusal repeats the call with the agent's command", () => {
    expect(refused(checkInput("slipfork_exec", { command: "pytest -q", fork: "other" }, ["api"]))).toBe(
      'slipfork_exec takes no "fork": it always works on this session\'s own fork. next: call slipfork_exec with {"command":"pytest -q"}',
    );
  });

  test("a service the single-service Forkfile does not take is refused, with the real id", () => {
    expect(refused(checkInput("slipfork_exec", { command: "x", service: "web" }, ["api"]))).toContain(
      'needs "service" to be one of api',
    );
  });

  test("a service added to the Forkfile after load is accepted: the schema does not list the ids", () => {
    const service = propertiesOf("slipfork_exec", ["web"]).service as { enum?: string[] };
    expect(service.enum).toBeUndefined();
    expect(checkInput("slipfork_exec", { command: "x", service: "worker" }, ["web", "worker"])).toMatchObject({
      ok: true,
      service: "worker",
    });
  });

  test("a folder name is refused, and the refusal lists the real service ids", () => {
    expect(refused(checkInput("slipfork_exec", { command: "x", service: "api/" }, ["web", "worker"]))).toContain(
      'needs "service" to be one of web, worker',
    );
  });

  test("a near-miss service id is refused with the call that names the closest real id", () => {
    expect(refused(checkInput("slipfork_exec", { command: "pytest", service: "wroker" }, ["web", "worker"]))).toBe(
      'slipfork_exec needs "service" to be one of web, worker. next: call slipfork_exec with {"command":"pytest","service":"worker"}',
    );
  });

  test("a service id cannot smuggle a CLI flag", () => {
    expect(checkInput("slipfork_logs", { service: "--json" }, ["api", "web"]).ok).toBe(false);
    expect(checkInput("slipfork_restart", { service: "-s" }, ["api", "web"]).ok).toBe(false);
  });

  test("a service outside the Forkfile with no near match points at the status call", () => {
    expect(refused(checkInput("slipfork_restart", { service: "zzzzzz" }, ["web", "worker"]))).toBe(
      "slipfork_restart needs \"service\" to be one of web, worker. next: call slipfork_status with {}",
    );
  });

  test("a declared service id passes", () => {
    expect(checkInput("slipfork_restart", { service: "worker" }, ["web", "worker"]).ok).toBe(true);
  });
});

describe("fork resolution, service ids and descriptions", () => {
  test("a session inside .forks/<fork> resolves to that fork; the project root does not", () => {
    expect(forkFromCheckout("/p/notes", "/p/notes/.forks/f1/api")).toBe("f1");
    expect(forkFromCheckout("/p/notes", "/p/notes")).toBeUndefined();
  });

  test("service ids come from the Forkfile, in file order", () => {
    expect(forkfileServiceIds(FORKFILE)).toEqual(["web", "worker"]);
  });

  test("the exec description says what runs here, where paths start, and that the service defaults", () => {
    const exec = toolDefinitions(["api"]).find((d) => d.name === "slipfork_exec")?.description ?? "";
    expect(exec.startsWith("Run every test, install and script of this project here, not in the host shell")).toBe(true);
    expect(exec).toContain("the app runs in the Slipfork world");
    expect(exec).toContain("Paths are relative to the service's folder: no cd, no host paths.");
    expect(exec).toContain("Git needs your shell tool.");
    expect(exec).toContain("To check an answer, request the service's url, not from here.");
    expect(exec).toContain('"service" defaults to api.');
    // develop's worktree sentence (#457) stays on exec
    expect(exec).toContain("worktree_create");
  });

  test("the restart description says to restart after an edit, unless the service reloads, and that no service restarts all", () => {
    const restart = toolDefinitions([]).find((d) => d.name === "slipfork_restart")?.description ?? "";
    expect(restart.startsWith("Restart after you edit code, before you say the work is done")).toBe(true);
    expect(restart).toContain("unless the service reloads on its own");
    expect(restart).toContain('Without "service", all restart.');
  });

  test("status and up take no arguments", () => {
    for (const name of ["slipfork_status", "slipfork_up"]) {
      const definition = toolDefinitions(["web", "worker"]).find((d) => d.name === name);
      expect(definition?.input).toEqual({ type: "object", properties: {}, additionalProperties: false });
    }
  });

  test("exec says to make a worktree with OpenCode's tool, whatever the service count", () => {
    const sentence =
      "To work in a worktree of your own, make it with OpenCode's worktree_create tool, not with `git worktree add` (that one has no Slipfork world), then move this session into the directory it returns before you edit or run anything. In execute these are tools.opencode.worktree_create and tools.opencode.session.move.";
    for (const services of [[], ["api"], ["web", "worker"]]) {
      const exec = toolDefinitions(services).find((d) => d.name === "slipfork_exec")?.description ?? "";
      expect(exec.endsWith(` ${sentence}`)).toBe(true);
    }
  });

  test("status says that making a worktree does not move the session", () => {
    const status = toolDefinitions([]).find((d) => d.name === "slipfork_status")?.description ?? "";
    expect(status.endsWith(" Making a worktree does not move the session into it.")).toBe(true);
  });
});
