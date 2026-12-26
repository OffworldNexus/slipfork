/**
 * Sandbox tools for an OpenCode session that runs inside its own Slipfork fork checkout
 * (trial #361, draft).
 *
 * Every tool runs the `slipfork` CLI with the session's fork checkout as its cwd, so the CLI picks
 * the world from the checkout. No tool input names a project, fork or world: an input that tries
 * to gets the one call to make instead.
 *
 * The composition root injects the CLI runner (`sandbox-runner.ts`) and the session-directory lookup,
 * so the tests drive `checkInput` and `BoundedCapture` directly. Path checks read the disk through
 * `trial-paths.ts`.
 */
import { forkFromCheckout, normalizeDirectory } from "./coordinator.ts";
import {
  buildExecArgs,
  buildLogsArgs,
  buildRestartArgs,
  buildStatusArgs,
  buildUpArgs,
  flattenForkRows,
  parseStatusWorlds,
} from "./cli.ts";
import { placeInProject } from "./trial-paths.ts";
import { splitShellWords, type ShellWord } from "./shell-words.ts";

/** The tool names the permission profile allows; nothing else is a sandbox tool. */
export const SANDBOX_TOOL_NAMES = [
  "slipfork_exec",
  "slipfork_logs",
  "slipfork_status",
  "slipfork_up",
  "slipfork_restart",
] as const;

export type SandboxToolName = (typeof SANDBOX_TOOL_NAMES)[number];

type Json = Record<string, unknown>;

/** One sandbox tool as the composition root registers it. */
export interface SandboxDefinition {
  readonly name: SandboxToolName;
  readonly description: string;
  readonly input: Json;
}

/** The line the `context` hook adds to a fork session's system prompt, with the Forkfile's service ids. */
export function sandboxContextLine(services: readonly string[]): string {
  const ids = services.length > 0 ? ` Service ids: ${services.join(", ")}.` : "";
  return `Your shell runs exactly one plain git command; everything else runs in the world through slipfork_exec.${ids} After you change code, the Forkfile or a dependency a service loads, call slipfork_restart with its service id, or it keeps serving the old code. None of these tools takes a project, fork or world name.`;
}

/** The built-in shell's description in the trial: one plain git command, nothing else. */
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

/** Characters kept from the start and from the end of one command's output; the middle is elided. */
export const OUTPUT_HEAD_CHARS = 16_384;
export const OUTPUT_TAIL_CHARS = 16_384;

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
      "Run one shell command inside this fork's world (in the service container, from its project folder) and return the exit code and bounded output. Your own shell is closed; use this for tests, installs and scripts.",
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

export interface Accepted {
  readonly ok: true;
  /** The `slipfork` argv; the cwd, never an argument, picks the fork. */
  readonly args: readonly string[];
  /** Lines `slipfork_logs` keeps from the end of the log; zero for every other tool. */
  readonly tail: number;
}

export interface Refused {
  readonly ok: false;
  /** One line of reason plus `next:` naming the exact call to make instead. */
  readonly message: string;
}

export type Checked = Accepted | Refused;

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
export function checkInput(
  name: SandboxToolName,
  raw: unknown,
  services: readonly string[] = [],
): Checked {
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
      if (
        typeof command !== "string" ||
        command.trim().length === 0 ||
        command.length > MAX_COMMAND_CHARS
      ) {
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

/** One finished CLI run; both streams are already bounded. */
export interface CapturedRun {
  readonly exitCode: number;
  readonly stdout: Captured;
  readonly stderr: Captured;
}

export interface Captured {
  readonly text: string;
  readonly elidedChars: number;
}

/** The one port that runs the CLI: argv and a cwd in, bounded output out. */
export interface SandboxRunner {
  run(input: {
    readonly args: readonly string[];
    readonly cwd: string;
    readonly signal?: AbortSignal;
  }): Promise<CapturedRun>;
}

/** Keeps the first and the last characters of a stream and counts what it elided. */
export class BoundedCapture {
  private head = "";
  private tail = "";
  private total = 0;

  append(chunk: string): void {
    this.total += chunk.length;
    let rest = chunk;
    const room = OUTPUT_HEAD_CHARS - this.head.length;
    if (room > 0) {
      this.head += rest.slice(0, room);
      rest = rest.slice(room);
    }
    if (rest.length > 0) this.tail = (this.tail + rest).slice(-OUTPUT_TAIL_CHARS);
  }

  result(): Captured {
    const kept = this.head.length + this.tail.length;
    const elidedChars = this.total - kept;
    if (elidedChars === 0) return { text: this.head + this.tail, elidedChars: 0 };
    return {
      text: `${this.head}\n… ${elidedChars} characters elided …\n${this.tail}`,
      elidedChars,
    };
  }
}

const NO_WORLD_NEXT = "next: call slipfork_up with {}";

/** Shape one finished CLI run into the text the agent reads. */
export function renderRun(
  name: SandboxToolName,
  forkName: string,
  checked: Accepted,
  run: CapturedRun,
): string {
  const stdout = run.stdout.text.replace(/\n+$/, "");
  const stderr = run.stderr.text.replace(/\n+$/, "");
  if (name === "slipfork_logs") {
    if (run.exitCode !== 0) {
      return `exit ${run.exitCode}\n${stderr}\nnext: call slipfork_status with {} to see the world`;
    }
    return stdout.split("\n").slice(-checked.tail).join("\n");
  }
  if (name === "slipfork_status") {
    try {
      const row = flattenForkRows(parseStatusWorlds(run.stdout.text)).find((candidate) =>
        forkName === PROJECT_WORLD ? candidate.fork === undefined : candidate.fork === forkName,
      );
      if (row === undefined) return `fork ${forkName} has no running world. ${NO_WORLD_NEXT}`;
      return `world ${row.world}\nurl ${row.url}\npath ${row.path}`;
    } catch (error) {
      return `slipfork_status could not read the fleet: ${(error as Error).message}\n${NO_WORLD_NEXT}`;
    }
  }
  const parts = [`exit ${run.exitCode}`];
  if (stdout.length > 0) parts.push(stdout);
  if (stderr.length > 0) parts.push(`--- stderr ---\n${stderr}`);
  if (name === "slipfork_up" && run.exitCode !== 0) {
    parts.push("next: fix the failure named above in the Forkfile or the service, then call slipfork_up with {}");
  }
  return parts.join("\n");
}

/** The sandbox tools for one Slipfork project: every call resolves its session's fork first. */
export class SlipforkSandbox {
  constructor(
    private readonly projectRoot: string,
    private readonly runner: SandboxRunner,
    private readonly directoryOf: (sessionID: string) => Promise<string | undefined>,
    private readonly services: readonly string[] = [],
  ) {}

  /** One tool call from one session: check the input, resolve the fork, run the CLI, render. */
  async execute(
    name: SandboxToolName,
    raw: unknown,
    context: { readonly sessionID: string; readonly signal?: AbortSignal },
  ): Promise<string> {
    const checked = checkInput(name, raw, this.services);
    if (!checked.ok) return checked.message;
    const directory = await this.directoryOf(context.sessionID);
    if (directory === undefined) return notAForkMessage(name);
    const cwd = normalizeDirectory(directory);
    // Trial #383: the host has no fork checkouts, so the project folder itself is the session's world.
    const fork =
      forkFromCheckout(this.projectRoot, cwd) ??
      (cwd === normalizeDirectory(this.projectRoot) ? PROJECT_WORLD : undefined);
    if (fork === undefined) return notAForkMessage(name);
    try {
      const run = await this.runner.run({ args: checked.args, cwd, signal: context.signal });
      return renderRun(name, fork, checked, run);
    } catch (error) {
      return `${name} did not finish: ${(error as Error).message}\nnext: call slipfork_status with {} to see the world`;
    }
  }
}

/** The world name a session in the project folder itself (not a fork) reports under. */
export const PROJECT_WORLD = "project";

/** The trial's own floor, applied by the permission and execute hooks whatever the profile's rules say. */
const TRIAL_ACTIONS: ReadonlySet<string> = new Set(["read", "glob", "grep", "edit", "write", "shell"]);
/** `write` is the edit action: the same denies apply to both. */
const EDIT_ACTIONS: ReadonlySet<string> = new Set(["edit", "write"]);
const PROTECTED_EDIT = /(^|\/)(\.git|\.opencode)(\/|$)|(^|\/)opencode\.jsonc?$|(^|\/)\.gitattributes$/;
/** The git subcommands the trial shell accepts; a refusal names this list. */
const GIT_SUBCOMMANDS: ReadonlySet<string> = new Set([
  "status",
  "diff",
  "log",
  "show",
  "add",
  "commit",
  "switch",
  "push",
  "rev-parse",
  "ls-files",
]);
/** Git options that run programs, write outside the repository or change where git reads and writes. */
const GIT_REFUSED_OPTION =
  /^(--git-dir|--work-tree|--namespace|--exec-path|--config-env|--receive-pack|--upload-pack|--exec|--output|--ext-diff|--no-index|--force|--force-with-lease|--delete|--mirror|--repo|--file|--template|--amend|--edit|--all|--tags|--prune)(=|$)/;
/** Pushes the trial never makes: forced, deleting, mirroring, or setting every ref. */
const PUSH_REFUSED_OPTION = /^(-f|--force|--force-with-lease|-d|--delete|--mirror|--all|--tags|--prune)(=|$)/;
/** A word the shell would expand or git would read as a pattern, outside a commit message. */
const UNSAFE_WORD = /[~$`\\*?[\]{}]/;
const SHELL_NEXT =
  'next: use slipfork_exec for commands in the world, or one plain git form: git status | git diff | git log | git add -- <paths> | git commit -m "<message>" | git switch -c <branch> | git push origin <branch>';

function refuseShell(reason: string): string {
  return `shell refused: ${reason}. ${SHELL_NEXT}`;
}

/** The indexes of the words that are a commit message: the word after -m, or a --message= word. */
function messageWords(sub: string, args: readonly ShellWord[]): ReadonlySet<number> {
  const found = new Set<number>();
  if (sub !== "commit") return found;
  args.forEach((word, index) => {
    if (word.text === "-m" && index + 1 < args.length) found.add(index + 1);
    if (word.text.startsWith("--message=")) found.add(index);
  });
  return found;
}

/** Why one path argument is refused, or undefined when it names a place inside the project. */
function pathRefusal(verb: string, text: string, projectRoot: string, protectedToo: boolean): string | undefined {
  if (text.startsWith(":")) return refuseShell(`${verb} ${text} is refused: pathspec magic is not allowed`);
  const placed = placeInProject(projectRoot, text);
  if (placed.kind !== "inside") return refuseShell(`${verb} ${text} is refused: paths stay inside the project folder`);
  if (protectedToo && PROTECTED_EDIT.test(placed.rel)) {
    return refuseShell(
      `${verb} ${placed.rel} is refused: paths stay inside the project and outside .git and .opencode`,
    );
  }
  return undefined;
}

function commitRefusal(
  args: readonly ShellWord[],
  message: ReadonlySet<number>,
  projectRoot: string,
): string | undefined {
  for (const [index, word] of args.entries()) {
    if (!message.has(index) && ["-F", "-C", "-c", "-e"].includes(word.text)) {
      return refuseShell("commit takes only -m <message>: no -F, -C, -c or -e");
    }
  }
  if (message.size === 0) return refuseShell("commit needs -m <message>, or an editor would open");
  for (const [index, word] of args.entries()) {
    if (message.has(index) || word.text.startsWith("-")) continue;
    const refusal = pathRefusal("staging", word.text, projectRoot, true);
    if (refusal !== undefined) return refusal;
  }
  return undefined;
}

function pushRefusal(args: readonly ShellWord[]): string | undefined {
  for (const word of args) {
    if (word.text === "-f" || word.text.startsWith("--force")) return refuseShell("force push is refused");
    if (word.text.startsWith("-") && PUSH_REFUSED_OPTION.test(word.text)) {
      return refuseShell(`${word.text.split("=")[0]} is refused: the trial pushes one branch to origin`);
    }
  }
  const names = args.filter((word) => !word.text.startsWith("-")).map((word) => word.text);
  if (names[0] !== "origin") return refuseShell("push only to origin by name: git push origin <branch>");
  const badRef = names
    .slice(1)
    .find((ref) => ref.startsWith("+") || ref.startsWith("/") || ref.startsWith(".") || ref.startsWith(":") || ref.includes("://"));
  if (badRef !== undefined) return refuseShell(`${badRef} is not a branch name at origin`);
  return undefined;
}

function addRefusal(args: readonly ShellWord[], projectRoot: string): string | undefined {
  for (const word of args) {
    if (word.text === "--") continue;
    if (word.text.startsWith("-")) return refuseShell(`git add takes paths only: ${word.text} is refused`);
    const refusal = pathRefusal("staging", word.text, projectRoot, true);
    if (refusal !== undefined) return refusal;
  }
  return undefined;
}

function switchRefusal(args: readonly ShellWord[]): string | undefined {
  const forced = args.some((word) => ["-f", "-C", "--force", "--discard-changes"].includes(word.text));
  return forced ? refuseShell("switch -f, -C and --discard-changes are refused") : undefined;
}

function readRefusal(args: readonly ShellWord[], projectRoot: string): string | undefined {
  for (const word of args) {
    if (word.text.startsWith("-")) continue;
    const refusal = pathRefusal("reading", word.text, projectRoot, false);
    if (refusal !== undefined) return refusal;
  }
  return undefined;
}

/** Why one shell command is refused, or undefined when it is one accepted plain git command. */
export function shellVerdict(command: string, projectRoot: string): string | undefined {
  const text = command.trim();
  if (text.length === 0) return refuseShell("the command is empty");
  const split = splitShellWords(text);
  if ("refused" in split) return refuseShell(`one plain git command only: ${split.refused}`);
  const [head, sub, ...args] = split.words;
  if (head === undefined) return refuseShell("the command is empty");
  if (head.text !== "git" || head.unquotedHazard !== undefined) {
    if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(head.text)) return refuseShell("no environment assignment before git");
    return refuseShell(`only git runs in this shell, not ${head.text}`);
  }
  if (sub === undefined) return refuseShell("git needs a subcommand");
  if (sub.text.startsWith("-")) return refuseShell(`git options before the subcommand (${sub.text}) are refused`);
  if (!GIT_SUBCOMMANDS.has(sub.text)) return refuseShell(`git ${sub.text} is not in the trial's list`);
  const message = messageWords(sub.text, args);
  for (const [index, word] of args.entries()) {
    if (message.has(index)) {
      if (word.unquotedHazard !== undefined) {
        return refuseShell(`${word.unquotedHazard} outside quotes is refused in a commit message`);
      }
      continue;
    }
    if (UNSAFE_WORD.test(word.text)) {
      return refuseShell(`${word.text} is refused: no ~, $, backtick, backslash or glob characters`);
    }
    if (word.text.startsWith("-") && GIT_REFUSED_OPTION.test(word.text)) {
      return refuseShell(`${word.text.split("=")[0]} is refused`);
    }
  }
  switch (sub.text) {
    case "commit":
      return commitRefusal(args, message, projectRoot);
    case "push":
      return pushRefusal(args);
    case "add":
      return addRefusal(args, projectRoot);
    case "switch":
      return switchRefusal(args);
    default:
      return readRefusal(args, projectRoot);
  }
}

/**
 * Why a permission request must be refused in the trial, or undefined when the profile decides.
 * Read, glob, grep, edit and write inside the project pass, one plain git command passes the shell
 * floor, plus the five sandbox tools.
 */
export function permissionVerdict(
  input: { readonly action: string; readonly resources: readonly string[] },
  projectRoot: string,
): string | undefined {
  if ((SANDBOX_TOOL_NAMES as readonly string[]).includes(input.action)) return undefined;
  if (!TRIAL_ACTIONS.has(input.action)) {
    return `${input.action} is not available in this trial. next: use slipfork_exec for commands in the world, or read and edit files in the project`;
  }
  if (input.action === "shell") {
    if (input.resources.length === 0) return shellVerdict("", projectRoot);
    for (const command of input.resources) {
      const message = shellVerdict(command, projectRoot);
      if (message !== undefined) return message;
    }
    return undefined;
  }
  for (const resource of input.resources) {
    const placed = placeInProject(projectRoot, resource);
    if (placed.kind === "unresolved") {
      return `${input.action} of a path that does not resolve is refused. next: use a file inside the project folder`;
    }
    if (placed.kind === "outside") {
      return `${input.action} outside the project folder is refused. next: use a path inside the project folder`;
    }
    if (EDIT_ACTIONS.has(input.action) && PROTECTED_EDIT.test(placed.rel)) {
      return `edit of ${placed.rel} is refused. next: edit project files outside .git and .opencode`;
    }
  }
  return undefined;
}

/** The action each file tool is judged as; `write` is the edit action. */
const FILE_TOOL_ACTION: Partial<Record<string, string>> = {
  read: "read",
  glob: "glob",
  grep: "grep",
  edit: "edit",
  write: "edit",
};

/** The path arguments one file-tool call names. A call that names none is judged at the project root. */
function pathArguments(tool: string, record: Record<string, unknown>): string[] {
  const targets = [record.filePath, record.file_path, record.path].filter(
    (value): value is string => typeof value === "string",
  );
  if (tool === "glob" && typeof record.pattern === "string") targets.push(record.pattern);
  return targets;
}

/** The shell's `workdir`: it must resolve to the project folder or a folder inside it. */
function workdirVerdict(workdir: unknown, projectRoot: string): string | undefined {
  if (workdir === undefined) return undefined;
  const refuse = (reason: string): string =>
    `shell refused: ${reason}. next: call shell with a command and no workdir, or with a workdir inside the project folder`;
  if (typeof workdir !== "string") return refuse("workdir must be a folder name");
  const placed = placeInProject(projectRoot, workdir);
  if (placed.kind === "unresolved") return refuse(`workdir ${workdir} does not resolve`);
  if (placed.kind === "outside") return refuse(`workdir ${workdir} is outside the project folder`);
  if (PROTECTED_EDIT.test(placed.rel)) return refuse(`workdir ${placed.rel} is refused: paths stay outside .git and .opencode`);
  return undefined;
}

/** The floor for one tool call's input, for the execute hook: the shell command and every path it names. */
export function toolInputVerdict(
  tool: string,
  input: unknown,
  projectRoot: string,
): string | undefined {
  const record = typeof input === "object" && input !== null ? (input as Record<string, unknown>) : {};
  if (tool === "shell") {
    const command = typeof record.command === "string" ? record.command : "";
    return shellVerdict(command, projectRoot) ?? workdirVerdict(record.workdir, projectRoot);
  }
  const action = FILE_TOOL_ACTION[tool];
  if (action === undefined) return undefined;
  const targets = pathArguments(tool, record);
  if (tool === "write" && targets.length === 0) {
    return 'write refused: no file path. next: call write with {"filePath": "<file inside the project>", "content": "<text>"}';
  }
  for (const target of targets) {
    const message = permissionVerdict({ action, resources: [target] }, projectRoot);
    if (message !== undefined) return message;
  }
  return undefined;
}

function notAForkMessage(name: SandboxToolName): string {
  return `${name} runs only in a Slipfork fork checkout, and this session is not in one. next: there is no tool call for that; tell the owner to start the session in its fork`;
}
