/**
 * The composition root driven as OpenCode drives it: the real factory registers every hook and
 * tool, and each registered tool's own `execute` closure is called against the real `slipfork`
 * binary. Nothing is mocked; the only stand-in is OpenCode's session lookup, which returns the
 * directory a test sets.
 */
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, expect, test } from "bun:test";
import { DateTime, Effect } from "effect";

import plugin from "../src/index.ts";
import { type ShellCreateBefore, forkDirectory } from "../src/coordinator.ts";
import { binary, lab, type Lab, pluginEnv, refusal, scratch, teardownLabs } from "./lab.ts";

afterAll(() => teardownLabs(), 60_000);

type Context = { readonly sessionID: string; readonly signal?: AbortSignal };

/** One tool as the composition root registered it, with the `execute` closure it gave OpenCode. */
interface RegisteredTool {
  readonly name: string;
  readonly execute: (input: unknown, context: Context) => Effect.Effect<{ content: string }, unknown>;
}

interface Harness {
  ctx: Parameters<typeof plugin.effect>[0];
  worktrees: {
    id: string;
    create: (input: { sourceDirectory: string; directory: string; branch?: string }) => Effect.Effect<{ directory: string }, unknown>;
    remove: (input: { directory: string; force: boolean }) => Effect.Effect<void, unknown>;
    list: (source: string) => Effect.Effect<readonly { directory: string; type: "root" | "worktree" }[], unknown>;
  }[];
  shell: ((event: ShellCreateBefore) => Effect.Effect<void>)[];
  context: ((event: { sessionID: string; system: { type: "text"; text: string }[] }) => Effect.Effect<void>)[];
  /** Every session hook name the composition root registered, in order. */
  sessionHooks: string[];
  tools: RegisteredTool[];
  /** The directory OpenCode reports for the session the next call comes from. */
  sessionDirectory: string;
}

function harness(project: string): Harness {
  const harness: Harness = {
    ctx: undefined as never,
    worktrees: [],
    shell: [],
    context: [],
    sessionHooks: [],
    tools: [],
    sessionDirectory: project,
  };
  harness.ctx = {
    options: { binary: binary() },
    tool: {
      transform: (callback: (editor: { add(definition: RegisteredTool): void }) => void) =>
        Effect.sync(() => {
          callback({ add: (definition) => harness.tools.push(definition) });
          return { dispose: Effect.void };
        }),
    },
    location: {
      directory: project,
      project: { id: { global: project }, directory: project, canonical: project },
    },
    worktree: {
      transform: (callback: (editor: { add(definition: Harness["worktrees"][number]): void }) => void) =>
        Effect.sync(() => {
          callback({ add: (definition) => harness.worktrees.push(definition) });
          return { dispose: Effect.void };
        }),
    },
    shell: {
      hook: (_name: string, callback: Harness["shell"][number]) =>
        Effect.sync(() => {
          harness.shell.push(callback);
          return { dispose: Effect.void };
        }),
    },
    session: {
      get: () =>
        Effect.succeed({
          location: { directory: harness.sessionDirectory },
          time: { created: DateTime.makeUnsafe(0) },
        }),
      hook: (name: string, callback: never) =>
        Effect.sync(() => {
          harness.sessionHooks.push(name);
          if (name === "context") harness.context.push(callback);
          return { dispose: Effect.void };
        }),
    },
  } as unknown as Parameters<typeof plugin.effect>[0];
  return harness;
}

/** Run `run` with the composition root's `process.env` pointed at the probe's private runtime. */
async function withPluginEnv<T>(probe: Lab, run: () => Promise<T>): Promise<T> {
  const privateEnv = pluginEnv(probe);
  const saved = {
    XDG_RUNTIME_DIR: process.env.XDG_RUNTIME_DIR,
    XDG_STATE_HOME: process.env.XDG_STATE_HOME,
    XDG_DATA_HOME: process.env.XDG_DATA_HOME,
  };
  process.env.XDG_RUNTIME_DIR = privateEnv.XDG_RUNTIME_DIR;
  process.env.XDG_STATE_HOME = privateEnv.XDG_STATE_HOME;
  process.env.XDG_DATA_HOME = privateEnv.XDG_DATA_HOME;
  try {
    return await run();
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
}

function toolNamed(hooks: Harness, name: string): RegisteredTool {
  const found = hooks.tools.find((tool) => tool.name === name);
  if (found === undefined) throw new Error(`no registered tool ${name}; next: check the plugin's tool list`);
  return found;
}

/** One call through a registered tool's own `execute`, from a session in `directory`. */
function answer(hooks: Harness, name: string, input: unknown, directory: string): Promise<string> {
  hooks.sessionDirectory = directory;
  return Effect.runPromise(toolNamed(hooks, name).execute(input, { sessionID: "ses_journey" })).then(
    (result) => result.content,
  );
}

test("composition root: Plugin.define registers every hook and this binary documents world", async () => {
  const help = spawnSync(binary(), ["fork", "--help"], { encoding: "utf8" });
  expect(String(help.stdout)).toContain('{"fork","world","project","url","elapsed_ms","snapshot_ms"}');

  const probe = lab(scratch());
  const hooks = harness(probe.project);

  await withPluginEnv(probe, async () => {
    expect(process.env.XDG_RUNTIME_DIR).toBe(probe.runtime);
    await Effect.runPromise(Effect.scoped(plugin.effect(hooks.ctx)));

    expect(plugin.id).toBe("slipfork");
    expect(hooks.worktrees).toHaveLength(1);
    expect(hooks.shell).toHaveLength(1);
    // No session hook: no context line, no idle hook and no unload hook. A fork goes only when OpenCode
    // removes its worktree or the user drops it; idle, a restart and a config save never drop one.
    // The world a session works in is named by the tools' own results.
    expect(hooks.context).toHaveLength(0);
    expect(hooks.sessionHooks).toEqual([]);
    // The five tools are registered whenever the plugin loads, with no option needed.
    expect(hooks.tools.map((tool) => tool.name)).toEqual([
      "slipfork_exec",
      "slipfork_logs",
      "slipfork_status",
      "slipfork_up",
      "slipfork_restart",
    ]);

    const definition = hooks.worktrees[0]!;
    expect(definition.id).toBe("slipfork");

    // Both refusals equal this binary's own `message\nnext:` document from this checkout.
    const decodedFork = refusal(["fork", "feat", "--json"], probe.project, pluginEnv(probe));

    const created = await Effect.runPromise(
      definition.create({
        sourceDirectory: probe.project,
        directory: join(probe.project, ".forks", "feat"),
      }),
    ).then(
      () => "created",
      (error: Error) => error.message,
    );
    expect(created).toBe(`slipfork fork 'feat' failed: ${decodedFork}`);

    const listed = await Effect.runPromise(definition.list(probe.project));
    expect(listed).toEqual([{ directory: probe.project, type: "root" }]);

    const decodedDrop = refusal(["drop", "feat", "--json", "--force"], probe.project, pluginEnv(probe));

    const removed = await Effect.runPromise(
      definition.remove({ directory: forkDirectory(probe.project, "feat"), force: true }),
    ).then(
      () => "removed",
      (error: Error) => error.message,
    );
    expect(removed).toBe(`slipfork drop 'feat' failed: ${decodedDrop}`);

    const shellEvent: ShellCreateBefore = {
      command: "true",
      cwd: probe.project,
      timeout: 1_000,
      shell: "/bin/sh",
      env: {},
    };
    await Effect.runPromise(hooks.shell[0]!(shellEvent));
    expect(shellEvent.env).toEqual({});

  });
});

test("a service added to the Forkfile after load: exec without service is refused with both ids, and naming the new one passes", async () => {
  const probe = lab(scratch());
  writeFileSync(join(probe.project, "Forkfile"), "# forkfile: 0.1\n\nservice web {\n    port 8000\n}\n");
  const hooks = harness(probe.project);

  await withPluginEnv(probe, async () => {
    // loaded with one service: the tools are registered now
    await Effect.runPromise(Effect.scoped(plugin.effect(hooks.ctx)));
    writeFileSync(
      join(probe.project, "Forkfile"),
      "# forkfile: 0.1\n\nservice web {\n    port 8000\n}\n\nservice worker {\n    port 9000\n}\n",
    );

    // the session's own Forkfile now names two: no default, so the call names one of them
    const refused = await answer(hooks, "slipfork_exec", { command: "true" }, probe.project);
    expect(refused).toContain('needs "service" to be one of web, worker');
    expect(refused).not.toContain("--- stderr ---");

    // the new id passes input checking and reaches the CLI
    const named = await answer(hooks, "slipfork_exec", { command: "true", service: "worker" }, probe.project);
    expect(named).not.toContain('needs "service"');
    expect(named).toContain("no world is running");
  });
});

test("the registered tools answer a real CLI with no running world with the one step to take", async () => {
  const probe = lab(scratch());
  const feat = forkDirectory(probe.project, "feat");
  writeFileSync(join(probe.project, "Forkfile"), "# forkfile: 0.1\n");
  mkdirSync(feat, { recursive: true });
  writeFileSync(join(feat, "Forkfile"), "# forkfile: 0.1\n");
  const hooks = harness(probe.project);

  await withPluginEnv(probe, async () => {
    await Effect.runPromise(Effect.scoped(plugin.effect(hooks.ctx)));
    const step = "next: call slipfork_up with {}";

    // The project folder: its main world is not running. The CLI's own line is kept, the facts and
    // the one step come last.
    const exec = await answer(hooks, "slipfork_exec", { command: "true" }, probe.project);
    expect(exec).toContain("--- stderr ---\nerror: no world is running in this project\n");
    expect(exec.endsWith(`exit 1\n${step}`)).toBe(true);

    // `restart` checks Btrfs before it looks for a world, so on this scratch mount the CLI answers
    // "not on Btrfs". The no-world line for restart is keyed in `tools.test.ts` with the CLI's text.
    const restart = await answer(hooks, "slipfork_restart", {}, probe.project);
    expect(restart).toMatch(/exit 1/);

    const logs = await answer(hooks, "slipfork_logs", { service: "api" }, probe.project);
    expect(logs).toContain("exit 1");
    expect(logs).toContain("is not running and has no captured logs");
    expect(logs.endsWith(step)).toBe(true);

    expect(await answer(hooks, "slipfork_status", {}, probe.project)).toBe(
      `this session's world (the project's main world) is not running. ${step}`,
    );

    // A fork checkout: status names the fork's world, which is not running, and exec gets the CLI's own refusal.
    expect(await answer(hooks, "slipfork_status", {}, feat)).toBe(
      `this session's world (fork feat) is not running. ${step}`,
    );
    expect(await answer(hooks, "slipfork_exec", { command: "true" }, feat)).toContain("exit 1\n");

    // Inputs are still checked by the tool itself, before the CLI runs, and the refusal repeats the
    // call with the command the agent sent.
    expect(
      await answer(hooks, "slipfork_exec", { command: "true", fork: "other" }, probe.project),
    ).toBe(
      'slipfork_exec takes no "fork": it always works on this session\'s own fork. next: call slipfork_exec with {"command":"true"}',
    );
  });
});
