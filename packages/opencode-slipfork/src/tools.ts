/**
 * The tools' run. Each call resolves its session's checkout, runs the `slipfork` CLI there (the CLI
 * picks the world from the working directory), reads that world's status, and renders both.
 *
 * The status read after a call is bounded to ten seconds. A read that fails or times out is reported
 * as an unknown service state, never as a stale or a fresh one. The CLI runner is a port; the
 * composition root supplies the real one (`tool-runner.ts`).
 */
import { buildStatusArgs, flattenForkRows, parseStatusWorlds } from "./cli.ts";
import type { CapturedRun } from "./capture.ts";
import {
  type WorldRow,
  forkDirectory,
  forkFromCheckout,
  normalizeDirectory,
} from "./coordinator.ts";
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

function notAForkMessage(name: SlipforkToolName): string {
  return `${name} runs only in the project folder or a Slipfork fork checkout, and this session is in neither. next: start a session in the project folder or in its fork`;
}

/**
 * The world this checkout belongs to: a row of this project, at this checkout's path, else (for a fork)
 * the row of this project with the fork's name. A row of another project is never this session's world.
 */
function pickWorld(
  rows: readonly WorldRow[],
  projectRoot: string,
  checkoutRoot: string,
  fork: string,
): WorldRow | undefined {
  const own = rows.filter((row) => normalizeDirectory(row.project) === projectRoot);
  const byPath = own.find((row) => normalizeDirectory(row.path) === checkoutRoot);
  if (byPath !== undefined) return byPath;
  if (fork === PROJECT_WORLD) return own.find((row) => row.fork === undefined);
  return own.find((row) => row.fork === fork);
}

/** Reads one `status --json` run. A run that failed or does not decode is an unknown state. */
function readFleet(
  run: CapturedRun,
  projectRoot: string,
  checkoutRoot: string,
  fork: string,
): Fleet {
  if (run.exitCode !== 0) return { kind: "unknown" };
  try {
    const rows = flattenForkRows(parseStatusWorlds(run.stdout.text));
    const world = pickWorld(rows, projectRoot, checkoutRoot, fork);
    return world === undefined ? { kind: "read" } : { kind: "read", world };
  } catch {
    return { kind: "unknown" };
  }
}

/** The five tools for one Slipfork project: every call resolves its session's checkout first. */
export class SlipforkTools {
  constructor(
    private readonly projectRoot: string,
    private readonly runner: ToolRunner,
    private readonly directoryOf: (sessionID: string) => Promise<string | undefined>,
    private readonly services: readonly string[] = [],
  ) {}

  /** One tool call from one session: check the input, resolve the checkout, run the CLI, render. */
  async execute(
    name: SlipforkToolName,
    raw: unknown,
    context: { readonly sessionID: string; readonly signal?: AbortSignal },
  ): Promise<string> {
    const checked = checkInput(name, raw, this.services);
    if (!checked.ok && checked.needsService === undefined) return checked.message;
    const directory = await this.directoryOf(context.sessionID);
    if (directory === undefined) return notAForkMessage(name);
    const cwd = normalizeDirectory(directory);
    const fork =
      forkFromCheckout(this.projectRoot, cwd) ??
      (cwd === normalizeDirectory(this.projectRoot) ? PROJECT_WORLD : undefined);
    if (fork === undefined) return notAForkMessage(name);
    const root = normalizeDirectory(this.projectRoot);
    const checkoutRoot = fork === PROJECT_WORLD ? root : forkDirectory(root, fork);
    if (!checked.ok) {
      return this.answerMissingService(checked.needsService ?? "", cwd, checkoutRoot, root, fork, context.signal);
    }
    try {
      const run = await this.runner.run({ args: checked.args, cwd, signal: context.signal });
      const fleet = await this.fleetAfter(name, run, cwd, root, checkoutRoot, fork, context.signal);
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
    fork: string,
    signal: AbortSignal | undefined,
  ): Promise<string> {
    const fleet = await this.readWorld(cwd, root, checkoutRoot, fork, signal);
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
    fork: string,
    signal: AbortSignal | undefined,
  ): Promise<Fleet> {
    if (name === "slipfork_status") return readFleet(run, root, checkoutRoot, fork);
    if (reportsNoWorld(run)) return { kind: "skipped" };
    return this.readWorld(cwd, root, checkoutRoot, fork, signal);
  }

  /** One `status --json` read, bounded to ten seconds; a read that fails or times out is unknown. */
  private async readWorld(
    cwd: string,
    root: string,
    checkoutRoot: string,
    fork: string,
    signal: AbortSignal | undefined,
  ): Promise<Fleet> {
    const bound = AbortSignal.timeout(FLEET_TIMEOUT_MS);
    try {
      const status = await this.runner.run({
        args: buildStatusArgs(),
        cwd,
        signal: signal === undefined ? bound : AbortSignal.any([signal, bound]),
      });
      return readFleet(status, root, checkoutRoot, fork);
    } catch {
      return { kind: "unknown" };
    }
  }
}
