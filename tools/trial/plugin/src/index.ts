/**
 * `@slipfork/opencode` composition root.
 *
 * This is the only file in the package that reads `process.env`, and it reads only the six names
 * in `CHILD_ENV_KEYS` (the same allowlist idea as `editors/zed/src/lib.rs`). Everything else
 * receives the binary and environment from here, so the coordinator stays pure and the CLI
 * adapter stays a thin argv/JSON boundary.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { Plugin } from "@opencode/plugin/effect";
import * as Tool from "@opencode/schema/tool";
import { Effect } from "effect";

import { CliSlipforkGateway, resolveBinary } from "./cli.ts";
import { SlipforkWorktreeCoordinator } from "./coordinator.ts";
import { CliSandboxRunner } from "./sandbox-runner.ts";
import {
  forkfileServiceIds,
  permissionVerdict,
  sandboxContextLine,
  sandboxDefinitions,
  SANDBOX_TOOL_NAMES,
  SHELL_DESCRIPTION,
  SlipforkSandbox,
  toolInputVerdict,
} from "./trial-sandbox.ts";
import { SerialGate } from "./serial.ts";

const PLUGIN_ID = "slipfork";

/** Trial #361: the only tools a trial session keeps; every other registered tool is removed. */
const TRIAL_TOOLS: ReadonlySet<string> = new Set([
  "read",
  "glob",
  "grep",
  "edit",
  "write",
  "shell",
  ...SANDBOX_TOOL_NAMES,
]);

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

/** Run one cleanup/notification step; a failure is a warning, never a broken plugin hook. */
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
      const explicit = typeof ctx.options.binary === "string" ? ctx.options.binary : undefined;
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
      const serviceIds = readServiceIds(projectRoot);
      const coordinator = new SlipforkWorktreeCoordinator(
        projectRoot,
        new CliSlipforkGateway({ binary, env }),
      );

      // Trial #361: the sandbox tools resolve the session's own fork from its directory.
      type SessionIDOf = Parameters<typeof ctx.session.get>[0]["sessionID"];
      // The plugin API brands session ids; the sandbox passes back the id OpenCode gave it.
      const directoryOf = (sessionID: string) =>
        Effect.runPromise(
          Effect.catch(
            ctx.session.get({ sessionID: sessionID as SessionIDOf }),
            () => Effect.succeed(undefined),
          ).pipe(
            Effect.map((info) => info?.location.directory),
          ),
        );
      const sandbox = new SlipforkSandbox(
        projectRoot,
        new CliSandboxRunner({ binary, env }),
        directoryOf,
        serviceIds,
      );
      // Trial #361 phase C: shell calls of one session run one after another (commit, then push).
      const serial = new SerialGate();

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

      // Trial #361: the five sandbox tools, each fixed to the session's own fork.
      yield* ctx.tool.transform((editor) => {
        for (const tool of editor.list()) {
          if (!TRIAL_TOOLS.has(tool.id)) editor.remove(tool.id);
        }
        // The built-in shell keeps its id and gets the trial's description: one plain git command.
        editor.update("shell", (tool) => {
          tool.description = SHELL_DESCRIPTION;
        });
        for (const definition of sandboxDefinitions(serviceIds)) {
          editor.add({
            name: definition.name,
            description: definition.description,
            input: definition.input,
            options: { codemode: false },
            // Effect executors stop through Effect interruption; the signal Effect hands the
            // promise is what the sandbox passes down to the CLI runner.
            execute: (input, context) =>
              Effect.tryPromise({
                try: (signal) =>
                  sandbox
                    .execute(definition.name, input, { sessionID: context.sessionID, signal })
                    .then((content) => ({ content })),
                // The tool error channel is the tagged `Tool.Error`; the model sees its message.
                catch: (error) =>
                  new Tool.Error({ message: error instanceof Error ? error.message : String(error) }),
              }),
          });
        }
      });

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

      // Trial #383/#361: the floor under the profile, in the execute hook. A tool outside the trial
      // list is refused, and so is a shell command that is not one plain git command, or a write
      // outside the project or into .git and .opencode, whatever a later profile rule says.
      // An accepted shell call then waits for the session's previous shell call (phase C).
      yield* ctx.tool.hook("execute.before", (event) => {
        const message = !TRIAL_TOOLS.has(event.tool)
          ? `${event.tool} is not available in this trial. next: use slipfork_exec for commands in the world, or read and edit files in the project`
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
      // Trial #383: the MCP servers of the global config are removed from this project's list.
      yield* ctx.mcp.transform((editor) => {
        for (const [name] of editor.list()) editor.remove(name);
      });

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
          if (line !== undefined) {
            event.system.push({ type: "text", text: `${line} ${sandboxContextLine(serviceIds)}` });
          }
        }),
      );
    }),
});
