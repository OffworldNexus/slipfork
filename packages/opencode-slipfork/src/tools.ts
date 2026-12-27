/**
 * The tools' run. Each call resolves its session's checkout, runs the `slipfork` CLI there (the CLI
 * picks the world from the working directory), reads that world's status, and renders both.
 *
 * The status read after a call is bounded to ten seconds. A read that fails or times out is reported
 * as an unknown service state, never as a stale or a fresh one. The CLI runner is a port; the
 * composition root supplies the real one (`tool-runner.ts`). So are the session lookup and the
 * reader of git worktrees (`index.ts` binds both).
 *
 * A status row names its own checkout: `path` is where the world's files are, and `project` is that
 * same checkout, so rows are never matched by `project`. The main world's row is the one whose path is
 * the project folder; a fork's row is one whose path is under `<project>/.forks/`.
 */
import { buildStatusArgs, flattenForkRows, parseStatusWorlds } from "./cli.ts";
import type { CapturedRun } from "./capture.ts";
import {
  FORKS_DIRECTORY,
  type WorldRow,
  forkDirectory,
  forkFromCheckout,
  isInside,
  normalizeDirectory,
} from "./coordinator.ts";
import type { ForkSighting, MainWorld } from "./main-world.ts";
import { type Fleet, relativeFolder, renderRun, reportsNoWorld, serviceFor } from "./render.ts";
import { type SlipforkToolName, checkInput } from "./tool-inputs.ts";

/** The world name a session in the project folder itself (not a fork) reports under. */
const PROJECT_WORLD = "project";

/** The longest the status read after a call may take before its state is reported unknown. */
const FLEET_TIMEOUT_MS = 10_000;

/** The one port that runs the CLI: argv and a working directory in, bounded output out. */
export interface ToolRunner {
  run(input: {
    readonly args: readonly string[];
    readonly cwd: string;
    readonly signal?: AbortSignal;
  }): Promise<CapturedRun>;
}

/** A session as OpenCode reports it: the folder it works in, and when it was created (epoch ms). */
export interface SessionInfo {
  readonly directory: string;
  readonly createdAt: number;
}

function notAForkMessage(name: SlipforkToolName, cwd?: string): string {
  if (cwd === undefined) {
    return `${name} runs only in the project folder or a Slipfork fork checkout, and this session is in neither. next: start a session in the project folder or in its fork`;
  }
  return `${name} runs only in the project folder or a Slipfork fork checkout; this session is in ${cwd}, which is neither (a folder made with \`git worktree add\` has no world). next: call tools.opencode.worktree_create with {"name":"<new-name>"}, then tools.opencode.session.move with the directory it returns (files changed here are not carried over)`;
}

/** The row whose own checkout is this session's folder: the main row, or a fork's row. */
function pickWorld(rows: readonly WorldRow[], checkoutRoot: string): WorldRow | undefined {
  return rows.find((row) => normalizeDirectory(row.path) === checkoutRoot);
}

/** The forks of this project that have their own world: rows with a fork name, under `<root>/.forks/`. */
function forksOf(rows: readonly WorldRow[], root: string): ForkSighting[] {
  const forksRoot = `${root}/${FORKS_DIRECTORY}`;
  const forks: ForkSighting[] = [];
  for (const row of rows) {
    if (row.fork === undefined) continue;
    const path = normalizeDirectory(row.path);
    if (!isInside(forksRoot, path)) continue;
    forks.push({ fork: row.fork, path });
  }
  return forks;
}

/**
 * Reads one `status --json` run for a session in `checkoutRoot` of the project at `root`. A run that
 * failed or does not decode is an unknown state.
 */
export function readFleet(run: CapturedRun, root: string, checkoutRoot: string): Fleet {
  if (run.exitCode !== 0) return { kind: "unknown" };
  try {
    const rows = flattenForkRows(parseStatusWorlds(run.stdout.text));
    const forks = forksOf(rows, root);
    const world = pickWorld(rows, checkoutRoot);
    return world === undefined ? { kind: "read", forks } : { kind: "read", world, forks };
  } catch {
    return { kind: "unknown" };
  }
}

/** The five tools for one Slipfork project: every call resolves its session's checkout first. */
export class SlipforkTools {
  constructor(
    private readonly projectRoot: string,
    private readonly runner: ToolRunner,
    private readonly sessionOf: (sessionID: string) => Promise<SessionInfo | undefined>,
    private readonly services: readonly string[],
    /** The git worktrees made under the project at or after an instant (epoch ms), with no world. */
    private readonly worktreesSince: (since: number) => readonly string[],
  ) {}

  /** One tool call from one session: check the input, resolve the checkout, run the CLI, render. */
  async execute(
    name: SlipforkToolName,
    raw: unknown,
    context: { readonly sessionID: string; readonly signal?: AbortSignal },
  ): Promise<string> {
    const checked = checkInput(name, raw, this.services);
    if (!checked.ok && checked.needsService === undefined) return checked.message;
    const session = await this.sessionOf(context.sessionID);
    if (session === undefined) return notAForkMessage(name);
    const cwd = normalizeDirectory(session.directory);
    const root = normalizeDirectory(this.projectRoot);
    const fork =
      forkFromCheckout(root, cwd) ?? (cwd === root ? PROJECT_WORLD : undefined);
    if (fork === undefined) return notAForkMessage(name, cwd);
    const checkoutRoot = fork === PROJECT_WORLD ? root : forkDirectory(root, fork);
    if (!checked.ok) {
      return this.answerMissingService(checked.needsService ?? "", cwd, checkoutRoot, root, context.signal);
    }
    try {
      const run = await this.runner.run({ args: checked.args, cwd, signal: context.signal });
      const fleet = await this.fleetAfter(name, run, cwd, root, checkoutRoot, context.signal);
      return renderRun({
        name,
        who:
          fork === PROJECT_WORLD
            ? "this session's world (the project's main world)"
            : `this session's world (fork ${fork})`,
        cwd,
        checkoutRoot,
        services: this.services,
        checked,
        run,
        fleet,
        mainWorld: fork === PROJECT_WORLD ? this.mainWorldOf(root, session.createdAt, fleet) : undefined,
      });
    } catch (error) {
      return `${name} did not finish: ${(error as Error).message}\nnext: call slipfork_status with {} to see the world`;
    }
  }

  /**
   * An exec with several services that names none. The session's folder picks the service it is in,
   * as the CLI does; the answer is the call with that service filled in, or the status call when no
   * service folder holds the session. Nothing runs.
   */
  private async answerMissingService(
    command: string,
    cwd: string,
    checkoutRoot: string,
    root: string,
    signal: AbortSignal | undefined,
  ): Promise<string> {
    const fleet = await this.readWorld(cwd, root, checkoutRoot, signal);
    const live = fleet.kind === "read" ? (fleet.world?.services ?? []) : [];
    const svc = serviceFor(undefined, live, relativeFolder(checkoutRoot, cwd));
    const call =
      svc === undefined
        ? "slipfork_status with {}"
        : `slipfork_exec with ${JSON.stringify({ command, service: svc.id })}`;
    return `slipfork_exec needs "service" to be one of ${this.services.join(", ")}. next: call ${call}`;
  }

  /** The world's state after the call: the status call's own run, or a bounded second read. */
  private async fleetAfter(
    name: SlipforkToolName,
    run: CapturedRun,
    cwd: string,
    root: string,
    checkoutRoot: string,
    signal: AbortSignal | undefined,
  ): Promise<Fleet> {
    if (name === "slipfork_status") return readFleet(run, root, checkoutRoot);
    if (reportsNoWorld(run)) return { kind: "skipped" };
    return this.readWorld(cwd, root, checkoutRoot, signal);
  }

  /**
   * The main world's view of one call: the git worktrees made since the session began that have no
   * world. Forks are left out, since the status read already names them; a fork's folder is never a
   * worktree with no world.
   */
  private mainWorldOf(root: string, since: number, fleet: Fleet): MainWorld {
    const forkPaths = new Set(fleet.kind === "read" ? (fleet.forks ?? []).map((fork) => fork.path) : []);
    const forksRoot = `${root}/${FORKS_DIRECTORY}/`;
    const worktrees = this.worktreesSince(since).filter(
      (path) => !forkPaths.has(path) && !path.startsWith(forksRoot),
    );
    return { root, worktrees };
  }

  /** One `status --json` read, bounded to ten seconds; a read that fails or times out is unknown. */
  private async readWorld(
    cwd: string,
    root: string,
    checkoutRoot: string,
    signal: AbortSignal | undefined,
  ): Promise<Fleet> {
    const bound = AbortSignal.timeout(FLEET_TIMEOUT_MS);
    try {
      const status = await this.runner.run({
        args: buildStatusArgs(),
        cwd,
        signal: signal === undefined ? bound : AbortSignal.any([signal, bound]),
      });
      return readFleet(status, root, checkoutRoot);
    } catch {
      return { kind: "unknown" };
    }
  }
}
