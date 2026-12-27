/**
 * The five `slipfork_*` tools a sandboxed session gets, their inputs, and the check that refuses any
 * input that names a project, fork, world or path. A refusal names the one call to make instead.
 *
 * The tools take no project, fork or world input: the session's working directory picks the fork
 * (`sandbox.ts`), so a foreign name has nothing to bind to.
 */
import {
  buildExecArgs,
  buildLogsArgs,
  buildRestartArgs,
  buildStatusArgs,
  buildUpArgs,
} from "./cli.ts";

/** The five sandbox tools, in the order the plugin registers them. */
export const SANDBOX_TOOL_NAMES = [
  "slipfork_exec",
  "slipfork_logs",
  "slipfork_status",
  "slipfork_up",
  "slipfork_restart",
] as const;

export type SandboxToolName = (typeof SANDBOX_TOOL_NAMES)[number];

/** Every tool a sandboxed session keeps: the file tools, the shell and the five sandbox tools. */
export const SANDBOX_KEPT_TOOLS: ReadonlySet<string> = new Set([
  "read",
  "glob",
  "grep",
  "edit",
  "write",
  "shell",
  ...SANDBOX_TOOL_NAMES,
]);

/** The tools a session loses: with sandbox mode on, every tool outside the sandbox's list; off, none. */
export function toolsToRemove(sandbox: boolean, toolIds: readonly string[]): string[] {
  if (!sandbox) return [];
  return toolIds.filter((id) => !SANDBOX_KEPT_TOOLS.has(id));
}

/** The MCP servers a session loses: every one with sandbox mode on, none with it off. */
export function mcpServersToRemove(sandbox: boolean, names: readonly string[]): string[] {
  return sandbox ? [...names] : [];
}

type Json = Record<string, unknown>;

/** One sandbox tool as the plugin registers it. */
export interface SandboxDefinition {
  readonly name: SandboxToolName;
  readonly description: string;
  readonly input: Json;
}

/** A validated call: the `slipfork` argv (the working directory, not an argument, picks the fork). */
export interface Accepted {
  readonly ok: true;
  readonly args: readonly string[];
  /** Lines `slipfork_logs` keeps from the end of the log; zero for every other tool. */
  readonly tail: number;
}

/** A refused call: one line of reason plus `next:` naming the exact call to make instead. */
export interface Refused {
  readonly ok: false;
  readonly message: string;
}

export type Checked = Accepted | Refused;

/** The line the context hook adds to a sandboxed session, with the Forkfile's service ids. */
export function sandboxContextLine(services: readonly string[]): string {
  const ids = services.length > 0 ? ` Service ids: ${services.join(", ")}.` : "";
  return `Your shell runs exactly one plain git command; everything else runs in the world through slipfork_exec.${ids} After you change code, the Forkfile or a dependency a service loads, call slipfork_restart with its service id, or it keeps serving the old code. None of these tools takes a project, fork or world name.`;
}

/** The shell tool's description: one plain git command, nothing else. */
export const SHELL_DESCRIPTION =
  'Runs exactly one plain git command in the project: git status, git diff, git log, git add -- <paths>, git commit -m "<message>", git switch -c <branch>, or git push origin <branch>. Use slipfork_exec for anything else, such as tests, installs and scripts.';

/** The service ids a Forkfile declares, in file order. */
export function forkfileServiceIds(text: string): string[] {
  const ids: string[] = [];
  for (const match of text.matchAll(/^\s*service\s+([a-z0-9][a-z0-9_-]*)\s*\{/gm)) {
    const id = match[1];
    if (id !== undefined && !ids.includes(id)) ids.push(id);
  }
  return ids;
}

const SERVICE_ID = "^[a-z0-9][a-z0-9_-]{0,62}$";
const SERVICE_PATTERN = new RegExp(SERVICE_ID);
const MAX_COMMAND_CHARS = 4_000;
const DEFAULT_TAIL = 100;
const MAX_TAIL = 500;
const SERVICE_SCHEMA = {
  type: "string",
  pattern: SERVICE_ID,
  description: "The service id from the Forkfile, such as api.",
};

export const SANDBOX_DEFINITIONS: readonly SandboxDefinition[] = [
  {
    name: "slipfork_exec",
    description:
      "Run one shell command inside this fork's world (in the service container, from its project folder) and return the exit code and bounded output. The shell only runs git and gh, so use this for tests, installs and scripts.",
    input: {
      type: "object",
      properties: {
        command: {
          type: "string",
          minLength: 1,
          maxLength: MAX_COMMAND_CHARS,
          description: "The shell command, run with sh -c.",
        },
        service: SERVICE_SCHEMA,
      },
      required: ["command"],
      additionalProperties: false,
    },
  },
  {
    name: "slipfork_logs",
    description: "Show the last lines of one service's log in this fork's world.",
    input: {
      type: "object",
      properties: {
        service: SERVICE_SCHEMA,
        tail: { type: "integer", minimum: 1, maximum: MAX_TAIL },
      },
      required: ["service"],
      additionalProperties: false,
    },
  },
  {
    name: "slipfork_status",
    description: "Show this fork's world name and URL. Takes no arguments.",
    input: { type: "object", properties: {}, additionalProperties: false },
  },
  {
    name: "slipfork_up",
    description: "Boot or reconcile this fork's world from its Forkfile. Takes no arguments.",
    input: { type: "object", properties: {}, additionalProperties: false },
  },
  {
    name: "slipfork_restart",
    description:
      "Restart one service in this fork's world, by its Forkfile id. Call it after you change code, the Forkfile or a dependency that service loads: until then it serves the old code. With no service, every service restarts.",
    input: {
      type: "object",
      properties: { service: SERVICE_SCHEMA },
      additionalProperties: false,
    },
  },
];

/** The one call each tool takes; a refusal repeats it so the agent can retry at once. */
const USAGE: Record<SandboxToolName, string> = {
  slipfork_exec: 'slipfork_exec with {"command": "<shell command>"}',
  slipfork_logs: 'slipfork_logs with {"service": "<service id>"}',
  slipfork_status: "slipfork_status with {}",
  slipfork_up: "slipfork_up with {}",
  slipfork_restart: 'slipfork_restart with {} or {"service": "<service id>"}',
};

/** Keys that would name the project, fork or world; the tools never accept them. */
const FORBIDDEN_KEYS: readonly string[] = [
  "project",
  "fork",
  "world",
  "directory",
  "cwd",
  "path",
  "worktree",
  "url",
];

const ALLOWED: Record<SandboxToolName, readonly string[]> = {
  slipfork_exec: ["command", "service"],
  slipfork_logs: ["service", "tail"],
  slipfork_status: [],
  slipfork_up: [],
  slipfork_restart: ["service"],
};

function refuse(name: SandboxToolName, reason: string): Refused {
  return { ok: false, message: `${name} ${reason}. next: call ${USAGE[name]}` };
}

function isRefused(value: unknown): value is Refused {
  return typeof value === "object" && value !== null && (value as Refused).ok === false;
}

function serviceOf(
  name: SandboxToolName,
  input: Json,
  services: readonly string[],
): string | undefined | Refused {
  const value = input.service;
  if (value === undefined) return undefined;
  const known = services.length === 0 || (typeof value === "string" && services.includes(value));
  if (typeof value !== "string" || !SERVICE_PATTERN.test(value) || !known) {
    const named = services.length > 0 ? services.join(", ") : "a service id from the Forkfile";
    return refuse(name, `needs "service" to be one of ${named}`);
  }
  return value;
}

/** The definitions with each `service` input limited to the Forkfile's ids, when there are any. */
export function sandboxDefinitions(services: readonly string[]): readonly SandboxDefinition[] {
  if (services.length === 0) return SANDBOX_DEFINITIONS;
  const service = {
    type: "string",
    enum: [...services],
    description: `The service id from the Forkfile: ${services.join(", ")}.`,
  };
  return SANDBOX_DEFINITIONS.map((definition) => {
    const properties = definition.input.properties as Record<string, unknown> | undefined;
    if (properties === undefined || !("service" in properties)) return definition;
    return { ...definition, input: { ...definition.input, properties: { ...properties, service } } };
  });
}

/** Validate one tool call's input and build the CLI argv; a refusal names the call to make. */
export function checkInput(name: SandboxToolName, raw: unknown, services: readonly string[] = []): Checked {
  const input: Json =
    typeof raw === "object" && raw !== null && !Array.isArray(raw) ? (raw as Json) : {};
  for (const key of Object.keys(input)) {
    if (ALLOWED[name].includes(key)) continue;
    const reason = FORBIDDEN_KEYS.includes(key)
      ? `takes no "${key}": it always works on this session's own fork`
      : `has no "${key}" input`;
    return refuse(name, reason);
  }
  switch (name) {
    case "slipfork_exec": {
      const command = input.command;
      if (typeof command !== "string" || command.trim().length === 0 || command.length > MAX_COMMAND_CHARS) {
        return refuse(name, `needs a non-empty "command" of at most ${MAX_COMMAND_CHARS} characters`);
      }
      const service = serviceOf(name, input, services);
      if (isRefused(service)) return service;
      return { ok: true, args: buildExecArgs(service, ["sh", "-c", command]), tail: 0 };
    }
    case "slipfork_logs": {
      const service = serviceOf(name, input, services);
      if (isRefused(service)) return service;
      if (service === undefined) return refuse(name, 'needs a "service"');
      const tail = input.tail ?? DEFAULT_TAIL;
      if (typeof tail !== "number" || !Number.isInteger(tail) || tail < 1 || tail > MAX_TAIL) {
        return refuse(name, `needs "tail" between 1 and ${MAX_TAIL}`);
      }
      return { ok: true, args: buildLogsArgs(service), tail };
    }
    case "slipfork_status":
      return { ok: true, args: buildStatusArgs(), tail: 0 };
    case "slipfork_up":
      return { ok: true, args: buildUpArgs(), tail: 0 };
    case "slipfork_restart": {
      const service = serviceOf(name, input, services);
      if (isRefused(service)) return service;
      return { ok: true, args: buildRestartArgs(service), tail: 0 };
    }
  }
}
