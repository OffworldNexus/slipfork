/**
 * The five `slipfork_*` tools: their names, their inputs, and the check that refuses any input that
 * names a project, fork, world or path. A refusal names the one call to make instead, with the
 * agent's own command or service filled in.
 *
 * The `service` input follows the Forkfile: none with exactly one service (the tools act on it),
 * the Forkfile's ids as an enum with several, and any valid id when no Forkfile can be read.
 */
import {
  buildExecArgs,
  buildLogsArgs,
  buildRestartArgs,
  buildStatusArgs,
  buildUpArgs,
} from "./cli.ts";

/** The five tools, in the order the plugin registers them. */
export const SLIPFORK_TOOL_NAMES = [
  "slipfork_exec",
  "slipfork_logs",
  "slipfork_status",
  "slipfork_up",
  "slipfork_restart",
] as const;

export type SlipforkToolName = (typeof SLIPFORK_TOOL_NAMES)[number];

/** Log lines `slipfork_logs` returns: a fixed count, never an input. */
export const LOG_LINES = 100;

type Json = Record<string, unknown>;

/** One tool as the plugin registers it. */
export interface ToolDefinition {
  readonly name: SlipforkToolName;
  readonly description: string;
  readonly input: Json;
}

/** A validated call: the `slipfork` argv, and the command and service it names. */
export interface Accepted {
  readonly ok: true;
  readonly args: readonly string[];
  readonly command: string | undefined;
  /** The service the call names, or the one service `slipfork_logs` reads. */
  readonly service: string | undefined;
}

/**
 * A refused call: one line of reason plus `next:` naming the exact call to make instead. `needsService`
 * is set when an exec with several services names no service: the tool then fills the call itself.
 */
export interface Refused {
  readonly ok: false;
  readonly message: string;
  readonly needsService?: string;
}

export type Checked = Accepted | Refused;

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

/** `true` when the tool has a `service` input for this Forkfile. */
export function takesService(name: SlipforkToolName, services: readonly string[]): boolean {
  if (name === "slipfork_status" || name === "slipfork_up") return false;
  return services.length !== 1;
}

function serviceSchema(services: readonly string[]): Json {
  if (services.length === 0) {
    return {
      type: "string",
      pattern: SERVICE_ID,
      description: "The service id from the Forkfile, such as api.",
    };
  }
  return {
    type: "string",
    enum: [...services],
    description: `The service id from the Forkfile: ${services.join(", ")}.`,
  };
}

function objectSchema(properties: Json, required: readonly string[]): Json {
  return required.length === 0
    ? { type: "object", properties, additionalProperties: false }
    : { type: "object", properties, required: [...required], additionalProperties: false };
}

/** The worktree sentence `slipfork_exec` ends with: a worktree of one's own is made by OpenCode's tool. */
const EXEC_WORKTREE =
  " To work in a worktree of your own, make it with OpenCode's worktree_create tool, not with `git worktree add` (that one has no Slipfork world), then move this session into the directory it returns before you edit or run anything. In execute these are tools.opencode.worktree_create and tools.opencode.session.move.";

function execDescription(services: readonly string[]): string {
  const base =
    "Run every test, install and script of this project here, not in the host shell: the app runs in the Slipfork world, and a host run proves nothing about it. The command runs in the service's folder. Relative paths apply only inside this command; never cd into that folder. Your file tools see the whole checkout, so put the service's folder name in their paths. Host paths do not exist in the world. Not for git: git works on the checkout itself, so commit and push with your shell tool.";
  if (services.length > 1) {
    return `${base} "service" is required: pass the service whose folder the command runs in.${EXEC_WORKTREE}`;
  }
  const choice = takesService("slipfork_exec", services) ? ' Pass "service" to choose which service runs it.' : "";
  return `${base}${choice}${EXEC_WORKTREE}`;
}

function logsDescription(services: readonly string[]): string {
  return takesService("slipfork_logs", services)
    ? `Show the last ${LOG_LINES} log lines of one service: pass "service".`
    : `Show the last ${LOG_LINES} log lines of this project's service.`;
}

function restartDescription(services: readonly string[]): string {
  const base =
    "Call slipfork_restart after you edit code, before you say the work is done: until then the running service serves the old code. A Forkfile or Dockerfile change needs slipfork_up, not restart.";
  return takesService("slipfork_restart", services)
    ? `${base} Pass "service" to restart one service; without it every service restarts.`
    : base;
}

/** The five tools' definitions for one Forkfile's services. */
export function toolDefinitions(services: readonly string[] = []): readonly ToolDefinition[] {
  const serviceProperty = (name: SlipforkToolName): Json =>
    takesService(name, services) ? { service: serviceSchema(services) } : {};
  return [
    {
      name: "slipfork_exec",
      description: execDescription(services),
      input: objectSchema(
        {
          command: {
            type: "string",
            minLength: 1,
            maxLength: MAX_COMMAND_CHARS,
            description: "The shell command, run with sh -c.",
          },
          ...serviceProperty("slipfork_exec"),
        },
        ["command", ...(services.length > 1 ? ["service"] : [])],
      ),
    },
    {
      name: "slipfork_logs",
      description: logsDescription(services),
      input: objectSchema(
        serviceProperty("slipfork_logs"),
        takesService("slipfork_logs", services) ? ["service"] : [],
      ),
    },
    {
      name: "slipfork_status",
      description:
        "Show this session's world: its fork, or the project's main world from the project folder. Lists each service's state, URL and folder, and whether it started before your last edit. Takes no arguments. Making a worktree does not move the session into it.",
      input: objectSchema({}, []),
    },
    {
      name: "slipfork_up",
      description:
        "Boot this project's world from its Forkfile, or apply a Forkfile or Dockerfile change. Takes no arguments.",
      input: objectSchema({}, []),
    },
    {
      name: "slipfork_restart",
      description: restartDescription(services),
      input: objectSchema(serviceProperty("slipfork_restart"), []),
    },
  ];
}

/** The inputs each tool accepts for this Forkfile; every other key is refused. */
function allowedKeys(name: SlipforkToolName, services: readonly string[]): string[] {
  const service = takesService(name, services) ? ["service"] : [];
  if (name === "slipfork_exec") return ["command", ...service];
  if (name === "slipfork_status" || name === "slipfork_up") return [];
  return service;
}

function validService(value: unknown, services: readonly string[]): value is string {
  if (typeof value !== "string") return false;
  return services.length === 0 ? SERVICE_PATTERN.test(value) : services.includes(value);
}

function isRefused(value: unknown): value is Refused {
  return typeof value === "object" && value !== null && (value as Refused).ok === false;
}

function refusal(name: SlipforkToolName, reason: string, call: string): Refused {
  return { ok: false, message: `${name} ${reason}. next: call ${call}` };
}

function callOf(name: SlipforkToolName, fields: Json): string {
  return `${name} with ${JSON.stringify(fields)}`;
}

/** The fields a valid repeat of the call would carry: the agent's own command and service. */
function fieldsOf(name: SlipforkToolName, input: Json, services: readonly string[]): Json {
  const fields: Json = {};
  if (name === "slipfork_exec") {
    fields.command =
      typeof input.command === "string" && input.command.trim().length > 0
        ? input.command
        : "<shell command>";
  }
  if (takesService(name, services) && validService(input.service, services)) {
    fields.service = input.service;
  }
  return fields;
}

/** The call a refusal names: the agent's own input, minus what the tool does not take. */
function repeatCall(name: SlipforkToolName, input: Json, services: readonly string[]): string {
  const fields = fieldsOf(name, input, services);
  if (name === "slipfork_logs" && takesService(name, services) && fields.service === undefined) {
    return "slipfork_status with {}";
  }
  return callOf(name, fields);
}

/** Levenshtein distance, one row at a time. */
function distance(a: string, b: string): number {
  const row = Array.from({ length: b.length + 1 }, (_, index) => index);
  for (let i = 1; i <= a.length; i += 1) {
    let diagonal = row[0] ?? 0;
    row[0] = i;
    for (let j = 1; j <= b.length; j += 1) {
      const above = row[j] ?? 0;
      row[j] = Math.min(above + 1, (row[j - 1] ?? 0) + 1, diagonal + (a[i - 1] === b[j - 1] ? 0 : 1));
      diagonal = above;
    }
  }
  return row[b.length] ?? 0;
}

/** The one service id within two edits of `value`, if there is one. */
function closest(value: string, options: readonly string[]): string | undefined {
  let best: string | undefined;
  let bestDistance = 3;
  for (const option of options) {
    const candidate = distance(value, option);
    if (candidate < bestDistance) {
      best = option;
      bestDistance = candidate;
    }
  }
  return best;
}

/** The `service` input: a Forkfile id, or a refusal naming the one call to make instead. */
function serviceOf(
  name: SlipforkToolName,
  input: Json,
  services: readonly string[],
): string | undefined | Refused {
  const value = input.service;
  if (value === undefined) return undefined;
  if (validService(value, services)) return value;
  if (services.length === 0) {
    return refusal(name, 'needs "service" to be a service id from the Forkfile', "slipfork_status with {}");
  }
  const near = typeof value === "string" ? closest(value, services) : undefined;
  const call =
    near === undefined
      ? "slipfork_status with {}"
      : callOf(name, { ...fieldsOf(name, input, services), service: near });
  return refusal(name, `needs "service" to be one of ${services.join(", ")}`, call);
}

/** Validate one tool call's input and build the CLI argv; a refusal names the call to make. */
export function checkInput(
  name: SlipforkToolName,
  raw: unknown,
  services: readonly string[] = [],
): Checked {
  const input: Json =
    typeof raw === "object" && raw !== null && !Array.isArray(raw) ? (raw as Json) : {};
  for (const key of Object.keys(input)) {
    if (FORBIDDEN_KEYS.includes(key)) {
      return refusal(
        name,
        `takes no "${key}": it always works on this session's own fork`,
        repeatCall(name, input, services),
      );
    }
  }
  const allowed = allowedKeys(name, services);
  for (const key of Object.keys(input)) {
    if (!allowed.includes(key)) {
      return refusal(name, `has no "${key}" input`, repeatCall(name, input, services));
    }
  }
  switch (name) {
    case "slipfork_exec": {
      const command = input.command;
      if (
        typeof command !== "string" ||
        command.trim().length === 0 ||
        command.length > MAX_COMMAND_CHARS
      ) {
        return refusal(
          name,
          `needs a non-empty "command" of at most ${MAX_COMMAND_CHARS} characters`,
          'slipfork_exec with {"command":"<shell command>"}',
        );
      }
      // One service: the CLI cannot pick it from the project root, so the plugin always names it.
      const only = services.length === 1 ? services[0] : undefined;
      if (only !== undefined) {
        return { ok: true, command, service: only, args: buildExecArgs(only, ["sh", "-c", command]) };
      }
      const service = serviceOf(name, input, services);
      if (isRefused(service)) return service;
      if (service === undefined && services.length > 1) {
        return {
          ok: false,
          message: `${name} needs "service" to be one of ${services.join(", ")}. next: call slipfork_status with {}`,
          needsService: command,
        };
      }
      return { ok: true, command, service, args: buildExecArgs(service, ["sh", "-c", command]) };
    }
    case "slipfork_logs": {
      const given = serviceOf(name, input, services);
      if (isRefused(given)) return given;
      const service = given ?? (services.length === 1 ? services[0] : undefined);
      if (service === undefined) {
        return refusal(name, 'needs "service"', "slipfork_status with {}");
      }
      return { ok: true, command: undefined, service, args: buildLogsArgs(service) };
    }
    case "slipfork_status":
      return { ok: true, command: undefined, service: undefined, args: buildStatusArgs() };
    case "slipfork_up":
      return { ok: true, command: undefined, service: undefined, args: buildUpArgs() };
    case "slipfork_restart": {
      const service = serviceOf(name, input, services);
      if (isRefused(service)) return service;
      return { ok: true, command: undefined, service, args: buildRestartArgs(service) };
    }
  }
}
