/**
 * `@slipfork/opencode` composition root.
 *
 * This is the only file in the package that reads `process.env` (the names in `CHILD_ENV_KEYS`) and
 * the project's Forkfile. Without the `sandbox` option the plugin adds the fork worktree hooks, the
 * shell routing and one context line, and removes nothing. With `sandbox: true` it also gives each
 * session the five `slipfork_*` tools, removes every other tool and MCP server, and applies the
 * sandbox floor (`floor.ts`).
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { Plugin } from "@opencode/plugin/effect";
import * as Tool from "@opencode/schema/tool";
import { Effect } from "effect";

import { CliSlipforkGateway, resolveBinary } from "./cli.ts";
import { SlipforkWorktreeCoordinator } from "./coordinator.ts";
import { notAvailable, permissionVerdict, toolInputVerdict } from "./floor.ts";
import { parseOptions } from "./options.ts";
import { SerialGate } from "./serial.ts";
import { CliSandboxRunner } from "./sandbox-runner.ts";
import { SlipforkSandbox } from "./sandbox.ts";
import {
  forkfileServiceIds,
  mcpServersToRemove,
  sandboxContextLine,
  sandboxDefinitions,
  SANDBOX_KEPT_TOOLS,
  SHELL_DESCRIPTION,
  toolsToRemove,
} from "./sandbox-tools.ts";

const PLUGIN_ID = "slipfork";

/** The only environment names the child `slipfork` process may inherit. */
const CHILD_ENV_KEYS = [
  "PATH",
  "SYSTEMROOT",
  "HOME",
  "XDG_RUNTIME_DIR",
  "XDG_STATE_HOME",
  "XDG_DATA_HOME",
] as const;

/** An allowlisted snapshot: doctor tokens and every other ambient variable stay behind. */
function childEnv(): Record<string, string | undefined> {
  const env: Record<string, string | undefined> = {};
  for (const key of CHILD_ENV_KEYS) env[key] = process.env[key];
  return env;
}

/** The Forkfile's service ids, read once at load; none when the project has no readable Forkfile. */
function readServiceIds(projectRoot: string): string[] {
  try {
    return forkfileServiceIds(readFileSync(join(projectRoot, "Forkfile"), "utf8"));
  } catch {
    return [];
  }
}

function warn(message: string): Effect.Effect<void> {
  return Effect.sync(() => console.warn(`slipfork: ${message}`));
}

/** Run one cleanup or notification step; a failure is a warning, never a broken plugin hook. */
function absorbing(work: () => Promise<readonly string[] | void>): Effect.Effect<void> {
  return Effect.promise(async () => {
    try {
      const warnings = await work();
      for (const warning of warnings ?? []) console.warn(`slipfork: ${warning}`);
    } catch (error) {
      console.warn(`slipfork: ${(error as Error).message}`);
    }
  });
}

export default Plugin.define({
  id: PLUGIN_ID,
  effect: (ctx) =>
    Effect.gen(function* () {
      const parsed = parseOptions(ctx.options);
      if (!parsed.ok) {
        yield* warn(parsed.message);
        return;
      }
      const { binary: explicit, sandbox } = parsed.value;
      const binary = resolveBinary(explicit, {
        PATH: process.env.PATH,
        SYSTEMROOT: process.env.SYSTEMROOT,
      });
      if (binary === undefined) {
        yield* warn(
          "no `slipfork` binary found; next: install Slipfork (see docs/install.sh in the Slipfork repository) or set `binary` in .opencode/opencode.jsonc",
        );
        return;
      }

      const projectRoot = ctx.location.project.canonical;
      const env = childEnv();
      const coordinator = new SlipforkWorktreeCoordinator(
        projectRoot,
        new CliSlipforkGateway({ binary, env }),
      );

      // The only reap: unload drops the forks this plugin created. There is no idle hook, because
      // OpenCode goes idle after every reply and a dropped fork is never restored.
      yield* Effect.addFinalizer(() => absorbing(() => coordinator.releaseAll()));

      yield* ctx.worktree.transform((editor) => {
        editor.add({
          id: PLUGIN_ID,
          create: (input) =>
            Effect.tryPromise({
              try: () => coordinator.createFork(input),
              catch: (error) => error,
            }),
          remove: (input) =>
            Effect.tryPromise({
              try: () => coordinator.removeFork(input),
              catch: (error) => error,
            }),
          list: (sourceDirectory) =>
            Effect.tryPromise({
              try: () => coordinator.listForks(sourceDirectory),
              catch: (error) => error,
            }),
        });
      });

      const serviceIds = sandbox ? readServiceIds(projectRoot) : [];

      // The filters decide from `sandbox`; off, they remove nothing and the built-in tools stay.
      yield* ctx.tool.transform((editor) => {
        for (const id of toolsToRemove(sandbox, editor.list().map((tool) => tool.id))) editor.remove(id);
        if (!sandbox) return;
        // The built-in shell keeps its id and gets the one-git-command description.
        editor.update("shell", (tool) => {
          tool.description = SHELL_DESCRIPTION;
        });
        for (const definition of sandboxDefinitions(serviceIds)) {
          editor.add({
            name: definition.name,
            description: definition.description,
            input: definition.input,
            options: { codemode: false },
            execute: (input, context) => sandboxExecute(definition.name, input, context),
          });
        }
      });
      yield* ctx.mcp.transform((editor) => {
        for (const name of mcpServersToRemove(sandbox, editor.list().map(([name]) => name))) editor.remove(name);
      });

      if (!sandbox) {
        yield* ctx.shell.hook("create.before", (event) =>
          absorbing(async () => {
            const routing = await coordinator.routeShell(event);
            if (routing.kind === "untouched" && routing.reason === "world-unknown") {
              console.warn(
                `slipfork: ${event.cwd} is a fork checkout without a running world; next: run \`slipfork up\` in the project, or \`slipfork fork <name>\` again`,
              );
            }
          }),
        );

        yield* ctx.session.hook("context", (event) =>
          Effect.gen(function* () {
            const info = yield* Effect.catch(
              ctx.session.get({ sessionID: event.sessionID }),
              (error) => {
                console.warn(
                  `slipfork: cannot read session ${event.sessionID}; next: reload the OpenCode session; the plugin keeps running`,
                );
                void error;
                return Effect.succeed(undefined);
              },
            );
            if (info === undefined) return;
            const line = coordinator.describeSession(info.location.directory);
            if (line !== undefined) event.system.push({ type: "text", text: line });
          }),
        );
        return;
      }

      // Sandbox mode: the sandbox tools resolve the session's own fork from its directory.
      type SessionIDOf = Parameters<typeof ctx.session.get>[0]["sessionID"];
      // The plugin API brands session ids; the sandbox passes back the id OpenCode gave it.
      const directoryOf = (sessionID: string) =>
        Effect.runPromise(
          Effect.catch(
            ctx.session.get({ sessionID: sessionID as SessionIDOf }),
            () => Effect.succeed(undefined),
          ).pipe(Effect.map((info) => info?.location.directory)),
        );
      const sandboxTools = new SlipforkSandbox(
        projectRoot,
        new CliSandboxRunner({ binary, env }),
        directoryOf,
        serviceIds,
      );
      // A session's shell calls run one after another (a commit, then the push after it).
      const serial = new SerialGate();
      const sandboxExecute = (
        name: Parameters<SlipforkSandbox["execute"]>[0],
        input: unknown,
        context: { readonly sessionID: string; readonly signal?: AbortSignal },
      ) =>
        Effect.tryPromise({
          try: (signal) =>
            sandboxTools
              .execute(name, input, { sessionID: context.sessionID, signal })
              .then((content) => ({ content })),
          // The tool error channel is the tagged `Tool.Error`; the model sees its message.
          catch: (error) =>
            new Tool.Error({ message: error instanceof Error ? error.message : String(error) }),
        });

      // The floor under the profile: a tool outside the sandbox list, a shell command that is not
      // one accepted command, or a path that resolves outside the project is refused here, whatever
      // a later profile rule says. An accepted shell call then waits for the session's previous one.
      yield* ctx.tool.hook("execute.before", (event) => {
        const message = !SANDBOX_KEPT_TOOLS.has(event.tool)
          ? notAvailable(event.tool)
          : toolInputVerdict(event.tool, event.input, projectRoot);
        if (message !== undefined) return Effect.fail(new Tool.Error({ message }));
        if (event.tool !== "shell") return Effect.void;
        return Effect.promise(() => serial.enter(String(event.sessionID), String(event.id)));
      });
      yield* ctx.tool.hook("execute.after", (event) =>
        Effect.sync(() => {
          if (event.tool === "shell") serial.leave(String(event.id));
        }),
      );
      yield* ctx.permission.hook("evaluate", (input) =>
        Effect.sync(() => {
          const message = permissionVerdict(input, projectRoot);
          if (message !== undefined) {
            input.effect = "deny";
            input.message = message;
          }
        }),
      );
      yield* ctx.session.hook("context", (event) =>
        Effect.sync(() => {
          event.system.push({ type: "text", text: sandboxContextLine(serviceIds) });
        }),
      );
    }),
});
