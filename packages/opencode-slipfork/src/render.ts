/**
 * What one tool call says back: the CLI's own output kept whole, then only the lines the tool adds.
 *
 * Top to bottom: the body (stdout, `--- stderr ---` and stderr, owner lines the bound cut), the notes
 * (the service state when it is unknown, the owner count, WORKDIR, host path and `cd` notes), the stale
 * lines (each names its restart or up call), the facts line (exit code, and the service, state, URL and
 * folder when the call knows them), and at most one `next:` line.
 *
 * `next:` rule: the tool adds at most one. A `next:` line the CLI printed on stderr for a failure, or an
 * owner line's own `next:`, stands in its place and gets no tool `next:`. Slipfork's own no-world error
 * has its shell `next:` line replaced by the call that starts the world. No command or output is rewritten.
 */
import { type CapturedRun, isNextLine } from "./capture.ts";
import type { ServiceRow, WorldRow } from "./coordinator.ts";
import { type ForkSighting, type MainWorld, forkLines, worktreeLines } from "./main-world.ts";
import { type Accepted, LOG_LINES, type SlipforkToolName, takesService } from "./tool-inputs.ts";
import {
  cdHint,
  folderLabel,
  forkFolderHint,
  gitHint,
  hostPathHint,
  namedForks,
  namesCheckout,
  workdirNotes,
} from "./wrong-path.ts";

/** The call a session with no running world is told to make. */
const NO_WORLD_CALL = "slipfork_up with {}";
const NO_WORLD_MARKERS = [
  "no world is running in this project",
  "is not running and has no captured logs",
];
/** The one line a second status read that failed or timed out leaves behind. */
export const UNKNOWN_STATE = "service state unknown";

/** What the tool knows about the world after the call. */
export type Fleet =
  /** The call itself said no world is running, so no second read was made. */
  | { readonly kind: "skipped" }
  /** The read failed, timed out, or answered something that is not a status document. */
  | { readonly kind: "unknown" }
  /**
   * The read answered; `world` is absent when this checkout has no running world. `forks` are the
   * project's forks that have their own world, as the same read named them.
   */
  | { readonly kind: "read"; readonly world?: WorldRow; readonly forks?: readonly ForkSighting[] };

/** One finished call and what the tool knows about its world. */
export interface Situation {
  readonly name: SlipforkToolName;
  /** Names the session's world in the status line. */
  readonly who: string;
  /** The session's folder on the host. */
  readonly cwd: string;
  /** The checkout the session works in, on the host: the project or its fork checkout. */
  readonly checkoutRoot: string;
  /** The Forkfile's service ids. */
  readonly services: readonly string[];
  readonly checked: Accepted;
  readonly run: CapturedRun;
  readonly fleet: Fleet;
  /** Set when the session is in the project folder: the main world's view of forks and worktrees. */
  readonly mainWorld?: MainWorld;
}

interface Plan {
  readonly body: readonly string[];
  readonly notes: readonly string[];
  readonly stale: readonly string[];
  readonly facts: string;
  /** The one call the tool offers, without the `next: call ` prefix. */
  readonly call?: string;
  /** A complete `next:` line, for a remedy that is not one call. */
  readonly nextLine?: string;
}

/**
 * `true` when the CLI refused the call before anything ran: a failure whose stderr is the CLI's own
 * `error:` line with a `next:` remedy. An owner line means the command ran, so it does not count.
 */
export function refusedBeforeRun(run: CapturedRun): boolean {
  if (run.exitCode === 0) return false;
  if ([...run.stdout.pinned, ...run.stderr.pinned].some(isNextLine)) return false;
  const lines = run.stderr.text.split("\n");
  return lines.some((line) => line.startsWith("error:")) && lines.some(isNextLine);
}

/** `true` when the CLI said no world is running for this call. */
export function reportsNoWorld(run: CapturedRun): boolean {
  if (run.exitCode === 0) return false;
  const text = `${run.stdout.text}\n${run.stderr.text}`;
  return NO_WORLD_MARKERS.some((marker) => text.includes(marker));
}

/** Shape one finished call into the text the agent reads. */
export function renderRun(s: Situation): string {
  switch (s.name) {
    case "slipfork_exec":
      return renderExec(s);
    case "slipfork_logs":
      return renderLogs(s);
    case "slipfork_status":
      return renderStatus(s);
    case "slipfork_up":
      return renderUp(s);
    case "slipfork_restart":
      return renderRestart(s);
  }
}

function renderExec(s: Situation): string {
  const { run, checked } = s;
  const noWorld = reportsNoWorld(run);
  const live = liveOf(s);
  const takes = takesService("slipfork_exec", s.services);
  const svc = serviceFor(checked.service, live, relativeFolder(s.checkoutRoot, s.cwd));
  const command = checked.command ?? "";
  // A fork folder or a no-world worktree named from the main world gets no path rewrite: it is elsewhere.
  const named = s.mainWorld === undefined ? [] : namedForks(command, s.mainWorld.root);
  const fork = noWorld ? undefined : forkFolderHint(named, knownForks(s));
  const elsewhere =
    s.mainWorld !== undefined &&
    (named.length > 0 || namesCheckout(command, s.mainWorld.worktrees));
  const host = elsewhere ? undefined : hostPathHint(command, s.checkoutRoot, live, takes);
  const cd = cdHint(command, run, takes, checked.service ?? svc?.id, svc);
  const git = gitHint(command, run);
  const stale = staleOf(live, s.services);
  return finish(
    {
      body: bodyOf(run, noWorld),
      notes: [
        ...unknownNote(s),
        ...ownerCountNote(run),
        ...mainWorldNotes(s),
        ...workdirNotes(combined(run), svc === undefined ? live : [svc]),
        ...(fork?.notes ?? []),
        ...(git?.notes ?? []),
        ...(host?.notes ?? []),
        ...(cd?.notes ?? []),
      ],
      stale: stale.lines,
      facts: factsOf(run.exitCode, svc, ranFolder(run, svc)),
      call: noWorld ? NO_WORLD_CALL : (fork?.call ?? git?.call ?? host?.call ?? cd?.call ?? stale.call),
    },
    run,
    noWorld,
  );
}

function renderLogs(s: Situation): string {
  const { run } = s;
  const noWorld = reportsNoWorld(run);
  const live = liveOf(s);
  const svc = serviceFor(s.checked.service, live, undefined);
  const stale = staleOf(live, s.services);
  const body =
    run.exitCode === 0
      ? [...tailLines(run.stdout.text), ...stderrBlock(run, false)]
      : bodyOf(run, noWorld);
  return finish(
    {
      body,
      notes: [
        ...unknownNote(s),
        ...ownerCountNote(run),
        ...mainWorldNotes(s),
        ...workdirNotes(combined(run), svc === undefined ? live : [svc]),
      ],
      stale: stale.lines,
      facts: factsOf(run.exitCode, svc, ranFolder(run, svc)),
      call: noWorld ? NO_WORLD_CALL : stale.call,
    },
    run,
    noWorld,
  );
}

function renderStatus(s: Situation): string {
  const { run } = s;
  const noWorld = reportsNoWorld(run);
  if (run.exitCode !== 0) {
    return finish(
      {
        body: bodyOf(run, noWorld),
        notes: [],
        stale: [],
        facts: `exit ${run.exitCode}`,
        call: noWorld ? NO_WORLD_CALL : undefined,
      },
      run,
      noWorld,
    );
  }
  if (s.fleet.kind !== "read") {
    return finish(
      { body: [UNKNOWN_STATE], notes: mainWorldNotes(s), stale: [], facts: "exit 0" },
      run,
      false,
    );
  }
  const world = s.fleet.world;
  if (world === undefined) {
    return `${s.who} is not running. next: call ${NO_WORLD_CALL}`;
  }
  const lines = [
    `world ${world.world}`,
    `url ${world.url}`,
    `host path ${world.path}, which does not exist in the world`,
  ];
  for (const svc of world.services) {
    const folder = svc.folder === null ? "" : ` · folder ${folderName(svc.folder)}`;
    const url = svc.url === null ? "" : ` · url ${svc.url}`;
    lines.push(`service ${svc.id} ${stateOf(svc)}${folder}${url}`);
  }
  const stale = staleOf(world.services, s.services);
  return finish(
    {
      body: lines,
      notes: mainWorldNotes(s),
      stale: stale.lines,
      facts: "exit 0",
      call: stale.call,
    },
    run,
    false,
  );
}

function renderUp(s: Situation): string {
  const { run } = s;
  const noWorld = reportsNoWorld(run);
  const live = liveOf(s);
  const world = s.fleet.kind === "read" ? s.fleet.world : undefined;
  const stale = staleOf(live, s.services);
  const facts =
    world === undefined
      ? `exit ${run.exitCode}`
      : `exit ${run.exitCode} · world ${world.world} · url ${world.url}${servicesOf(live)}`;
  const failed = run.exitCode !== 0 && !noWorld;
  return finish(
    {
      body: bodyOf(run, noWorld),
      notes: [...unknownNote(s), ...ownerCountNote(run), ...mainWorldNotes(s)],
      stale: stale.lines,
      facts,
      call: noWorld ? NO_WORLD_CALL : run.exitCode === 0 ? stale.call : undefined,
      nextLine: failed
        ? "next: fix the failure named above in the Forkfile or the service, then call slipfork_up with {}"
        : undefined,
    },
    run,
    noWorld,
  );
}

function renderRestart(s: Situation): string {
  const { run } = s;
  const noWorld = reportsNoWorld(run);
  const live = liveOf(s);
  const stale = staleOf(live, s.services);
  return finish(
    {
      body: bodyOf(run, noWorld),
      notes: [...unknownNote(s), ...ownerCountNote(run), ...mainWorldNotes(s)],
      stale: stale.lines,
      facts: `exit ${run.exitCode}${servicesOf(live)}`,
      call: noWorld ? NO_WORLD_CALL : stale.call,
    },
    run,
    noWorld,
  );
}

/** Joins a plan, with at most one `next:` line; a CLI `next:` for this failure stands in for it. */
function finish(plan: Plan, run: CapturedRun, noWorld: boolean): string {
  const lines = [...plan.body, ...plan.notes, ...plan.stale, plan.facts];
  if (!cliNext(run, noWorld)) {
    if (plan.nextLine !== undefined) lines.push(plan.nextLine);
    else if (plan.call !== undefined) lines.push(`next: call ${plan.call}`);
  }
  return lines.join("\n");
}

/**
 * `true` when a `next:` line of the CLI stands: an owner line's remedy (always), or a failure's own
 * remedy on stderr. A no-world error never counts: its shell `next:` is replaced by the tool's call.
 */
function cliNext(run: CapturedRun, noWorld: boolean): boolean {
  if (noWorld) return false;
  const owner = [...run.stdout.pinned, ...run.stderr.pinned].some(isNextLine);
  if (owner) return true;
  const failed = run.exitCode !== 0 && [...run.stderr.text.split("\n")].some(isNextLine);
  return failed;
}

function liveOf(s: Situation): readonly ServiceRow[] {
  return s.fleet.kind === "read" ? (s.fleet.world?.services ?? []) : [];
}

function unknownNote(s: Situation): string[] {
  return s.fleet.kind === "unknown" ? [UNKNOWN_STATE] : [];
}

/**
 * The main-world lines. Forks with their own world: the ones this call did not name, and only when
 * the status was read. Worktrees with no world: whenever the call ran. Neither shows when no world ran.
 */
function mainWorldNotes(s: Situation): string[] {
  if (s.mainWorld === undefined || reportsNoWorld(s.run)) return [];
  const named = new Set(namedForks(s.checked.command ?? "", s.mainWorld.root));
  const forks = knownForks(s).filter((fork) => !named.has(fork.fork));
  return [...forkLines(forks), ...worktreeLines(s.mainWorld.worktrees)];
}

/** The forks of this project the status read listed; none when the read was unknown or skipped. */
function knownForks(s: Situation): readonly ForkSighting[] {
  return s.fleet.kind === "read" ? (s.fleet.forks ?? []) : [];
}

function combined(run: CapturedRun): string {
  return `${run.stdout.text}\n${run.stderr.text}`;
}

/** The `--- stderr ---` block; a no-world error loses the shell `next:` line the tool replaces. */
function stderrBlock(run: CapturedRun, noWorld: boolean): string[] {
  const lines = run.stderr.text.replace(/\n+$/, "").split("\n");
  const kept = noWorld ? lines.filter((line) => !isNextLine(line)) : lines;
  const text = kept.join("\n").replace(/\n+$/, "");
  return text.length === 0 ? [] : ["--- stderr ---", text];
}

/** The stdout and stderr the CLI printed, then the owner lines the bound cut and the kept text lacks. */
function bodyOf(run: CapturedRun, noWorld: boolean): string[] {
  const stdout = run.stdout.text.replace(/\n+$/, "");
  const out: string[] = stdout.length > 0 ? [stdout] : [];
  out.push(...stderrBlock(run, noWorld));
  const kept = new Set(combined(run).split("\n"));
  const missing = [...run.stdout.pinned, ...run.stderr.pinned].filter((line) => !kept.has(line));
  return [...out, ...missing];
}

/** The owner lines the pin cap cut: named by count, so the agent knows some were not shown. */
function ownerCountNote(run: CapturedRun): string[] {
  const dropped = run.stdout.pinnedDropped + run.stderr.pinnedDropped;
  return dropped === 0 ? [] : [`note: ${dropped} more owner lines were not pinned`];
}

function tailLines(text: string): string[] {
  if (text.trim().length === 0) return [];
  return [text.replace(/\n+$/, "").split("\n").slice(-LOG_LINES).join("\n")];
}

function stateOf(svc: ServiceRow): string {
  return svc.running ? "running" : "stopped";
}

/** ` · services <id> <state>, …`, or nothing when no service is known. */
function servicesOf(live: readonly ServiceRow[]): string {
  return live.length === 0
    ? ""
    : ` · services ${live.map((svc) => `${svc.id} ${stateOf(svc)}`).join(", ")}`;
}

function factsOf(code: number, svc: ServiceRow | undefined, ran: string | undefined): string {
  const parts = [`exit ${code}`];
  if (svc !== undefined) {
    parts.push(`service ${svc.id}`, stateOf(svc));
    if (svc.url !== null) parts.push(`url ${svc.url}`);
  }
  if (ran !== undefined) parts.push(`ran in ${ran}`);
  return parts.join(" · ");
}

/** `ran in <folder>` for a call that ran in a service's folder; none for a call the CLI refused. */
function ranFolder(run: CapturedRun, svc: ServiceRow | undefined): string | undefined {
  if (svc === undefined || svc.folder === null || refusedBeforeRun(run)) return undefined;
  return folderLabel(svc.folder);
}

function folderName(folder: string): string {
  return folder === "." ? "root" : `${folder}/`;
}

/** The checkout-relative folder of the session, `.` at the root, or undefined outside the checkout. */
export function relativeFolder(root: string, cwd: string): string | undefined {
  if (cwd === root) return ".";
  return cwd.startsWith(`${root}/`) ? cwd.slice(root.length + 1) : undefined;
}

function contains(folder: string, relative: string): boolean {
  return folder === "." || relative === folder || relative.startsWith(`${folder}/`);
}

/**
 * The service a call ran in: the one it names, the only one, or else the deepest service folder that
 * holds the session's folder (the CLI picks an image by the working directory).
 */
export function serviceFor(
  explicit: string | undefined,
  live: readonly ServiceRow[],
  relative: string | undefined,
): ServiceRow | undefined {
  if (explicit !== undefined) return live.find((svc) => svc.id === explicit);
  if (live.length === 1) return live[0];
  if (relative === undefined) return undefined;
  let best: ServiceRow | undefined;
  for (const svc of live) {
    if (svc.folder === null || !contains(svc.folder, relative)) continue;
    if (best === undefined || svc.folder.length > (best.folder ?? "").length) best = svc;
  }
  return best;
}

/**
 * The stale lines, each naming the call that clears it, and the call the tool offers for the first one.
 * A changed Forkfile or Dockerfile names `slipfork_up`. With several services the restart names the
 * stale service; with one, it takes no argument.
 */
function staleOf(live: readonly ServiceRow[], services: readonly string[]): { lines: string[]; call?: string } {
  const restartArgs = (id: string): string =>
    services.length === 1 ? "{}" : JSON.stringify({ service: id });
  const lines: string[] = [];
  let call: string | undefined;
  const config = live.find((svc) => svc.configChangedSinceUp !== null);
  if (config?.configChangedSinceUp) {
    lines.push(
      `the Forkfile or a Dockerfile changed since your last up (${config.configChangedSinceUp}); call slipfork_up with {}`,
    );
    call = NO_WORLD_CALL;
  }
  for (const svc of live) {
    if (!svc.running || svc.changedSinceStart === null) continue;
    const restart = `slipfork_restart with ${restartArgs(svc.id)}`;
    lines.push(`${svc.id} started before your last edit (${svc.changedSinceStart}); call ${restart}`);
    if (call === undefined) call = restart;
  }
  return call === undefined ? { lines } : { lines, call };
}
