/**
 * The wrong-path analysis of one call. The world has no host paths and each service starts in its own
 * folder of the checkout, so a path the agent wrote for the host, or a `cd` into the folder the command
 * already starts in, gets a note and, when one call fixes it, that call. Nothing here rewrites output.
 */
import { posix } from "node:path";

import type { CapturedRun } from "./capture.ts";
import type { ServiceRow } from "./coordinator.ts";
import type { ForkSighting } from "./main-world.ts";

/** What a wrong path adds: notes, and the one call that fixes it when there is one. */
export interface Hint {
  readonly notes: readonly string[];
  readonly call?: string;
}

/** dash says `cd: can't cd to api`; bash says `cd: api: No such file or directory`. */
const CD_FAILURE = /\bcd: (?:can't cd to |.*No such file or directory)/;
/** A leading `cd <target> && <rest>` (or `;`), with the rest kept verbatim. */
const CD_PREFIX = /^\s*cd\s+("[^"]*"|'[^']*'|\S+)\s*(?:&&|;)\s*([\s\S]+)$/;

export function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** `api/ of your checkout`, or the root of the checkout for a service at its root. */
export function folderLabel(folder: string): string {
  return folder === "." ? "the root of your checkout" : `${folder}/ of your checkout`;
}

function folderPhrase(folder: string): string {
  return folder === "." ? "root folder" : `${folder}/ folder`;
}

/** A WORKDIR path shown in the output, named as the checkout folder it mounts. */
export function workdirNotes(text: string, live: readonly ServiceRow[]): string[] {
  const byWorkdir = new Map<string, string[]>();
  for (const svc of live) {
    if (svc.workdir === null || svc.workdir === "/" || svc.folder === null) continue;
    const folders = byWorkdir.get(svc.workdir) ?? [];
    folders.push(svc.folder);
    byWorkdir.set(svc.workdir, folders);
  }
  const notes: string[] = [];
  for (const [workdir, folders] of byWorkdir) {
    const shown = new RegExp(`(?<![\\w/.-])${escapeRegExp(workdir)}(?=$|[\\s'":),\\]/])`);
    if (!shown.test(text)) continue;
    const phrases = folders.map(folderPhrase).join(" and the ");
    notes.push(`note: ${workdir} in the output is the ${phrases} of your checkout`);
  }
  return notes;
}

/** A `base` followed by `/` or the end of a word: the host path of a folder of the checkout. */
function hasHostPath(text: string, base: string): boolean {
  return new RegExp(`${escapeRegExp(base)}(?:/|(?=[\\s'"();&|]|$))`).test(text);
}

/** The fork folder names a command names: `<root>/.forks/<name>`, or a relative `.forks/<name>`. */
export function namedForks(command: string, root: string): string[] {
  const pattern = new RegExp(
    `(?:${escapeRegExp(root)}/|(?<![\\w/.-]))\\.forks/([A-Za-z0-9][\\w.-]*)`,
    "g",
  );
  const names: string[] = [];
  for (const match of command.matchAll(pattern)) {
    const name = match[1];
    if (name !== undefined && !names.includes(name)) names.push(name);
  }
  return names;
}

/**
 * A command from the project's main world that names a fork the status read lists. The fork has its
 * own world, so the command never ran there: the note says so and the one call moves the session to
 * that fork's folder. A fork folder the status does not list gets no claim and no call.
 */
export function forkFolderHint(named: readonly string[], known: readonly ForkSighting[]): Hint | undefined {
  for (const name of named) {
    const fork = known.find((candidate) => candidate.fork === name);
    if (fork === undefined) continue;
    return {
      notes: [`note: fork ${name} has its own world and this command ran in the project's main world`],
      call: `tools.opencode.session.move with ${JSON.stringify({ directory: fork.path })}`,
    };
  }
  return undefined;
}

/** `true` when the command names one of these checkouts, such as a git worktree with no world. */
export function namesCheckout(command: string, paths: readonly string[]): boolean {
  return paths.some((path) => hasHostPath(command, path));
}

/**
 * A command that names the checkout's host path. The call is repeated with the path made relative to
 * the folder of the service it names (and `service` when there are several). When no service folder
 * holds the path, the file is said to be invisible to every service, and the call is the status call.
 */
export function hostPathHint(
  command: string,
  root: string,
  live: readonly ServiceRow[],
  takes: boolean,
): Hint | undefined {
  if (!hasHostPath(command, root)) return undefined;
  const candidates = live
    .flatMap((svc) => (svc.folder === null ? [] : [{ svc, folder: svc.folder }]))
    .map((candidate) => ({
      ...candidate,
      base: candidate.folder === "." ? root : `${root}/${candidate.folder}`,
    }))
    .sort((a, b) => b.base.length - a.base.length);
  const hit = candidates.find((candidate) => hasHostPath(command, candidate.base));
  if (hit === undefined) {
    if (live.length === 0) {
      return { notes: [`note: host paths do not exist in the world; ${root} is on the host`] };
    }
    return {
      notes: [
        `note: host paths do not exist in the world, and no service's folder holds ${root}: the file is not visible to any service`,
      ],
      call: "slipfork_status with {}",
    };
  }
  const relative = command.replace(
    new RegExp(`${escapeRegExp(hit.base)}(/|(?=[\\s'"();&|]|$))`, "g"),
    (_match: string, slash: string | undefined) => (slash === "/" ? "" : "."),
  );
  const fields: Record<string, string> = { command: relative };
  if (takes) fields.service = hit.svc.id;
  return {
    notes: [
      `note: host paths do not exist in the world; ${hit.svc.id} starts in ${folderLabel(hit.folder)}, so the next call's command uses paths relative to that folder; file tools keep the whole checkout`,
    ],
    call: `slipfork_exec with ${JSON.stringify(fields)}`,
  };
}

/** dash says `sh: 1: git: not found`; bash says `git: command not found`. */
const GIT_MISSING = /\bgit: (?:not found|command not found)/;
/** The status a shell gives a command it cannot find. */
const NOT_FOUND_STATUS = 127;

/**
 * A git command that failed because the service has no git (exit 127). Git is never in the world: it
 * works on the checkout itself, through the agent's shell tool. The call repeats the git part of the
 * command there, with any leading `cd` the world needs dropped; when that part is not a clean git
 * command, the call names the shell tool alone.
 */
export function gitHint(command: string, run: CapturedRun): Hint | undefined {
  if (run.exitCode !== NOT_FOUND_STATUS || !GIT_MISSING.test(run.stderr.text)) return undefined;
  let rest = command.trim();
  for (let prefix = CD_PREFIX.exec(rest); prefix !== null; prefix = CD_PREFIX.exec(rest)) {
    rest = (prefix[2] ?? "").trim();
  }
  const clean = /^git(\s|$)/.test(rest);
  return {
    notes: ["note: git is not in the world; git works on the checkout itself, so run it with your shell tool"],
    call: clean ? `your shell tool with ${JSON.stringify({ command: rest })}` : "your shell tool",
  };
}

/**
 * A `cd <target> && …` that failed. The same command without the cd is offered only when the target
 * resolves to the service's own folder; any other target is a note, and nothing is offered.
 */
export function cdHint(
  command: string,
  run: CapturedRun,
  takes: boolean,
  service: string | undefined,
  svc: ServiceRow | undefined,
): Hint | undefined {
  if (run.exitCode === 0 || !CD_FAILURE.test(`${run.stdout.text}\n${run.stderr.text}`)) {
    return undefined;
  }
  const prefix = CD_PREFIX.exec(command);
  if (prefix === null) return undefined;
  const target = (prefix[1] ?? "").replace(/^["']|["']$/g, "");
  const start =
    svc === undefined || svc.folder === null ? "the service's own folder" : folderLabel(svc.folder);
  const ownFolder = svc?.folder ?? null;
  const resolved = posix.normalize(target).replace(/\/+$/, "") || ".";
  if (ownFolder === null || resolved !== ownFolder) {
    return { notes: [`note: cd ${target} failed: this command already starts in ${start}`] };
  }
  const fields: Record<string, string> = { command: prefix[2] ?? "" };
  if (takes && service !== undefined) fields.service = service;
  return {
    notes: [
      `note: cd ${target} failed: this command already starts in ${start}, so the next call drops the cd`,
    ],
    call: `slipfork_exec with ${JSON.stringify(fields)}`,
  };
}
