/**
 * The tools' run. Each call resolves its session's fork checkout, runs the `slipfork` CLI there
 * (the CLI picks the world from the working directory), and renders what came back.
 *
 * Output is bounded: the head and the tail of each stream are kept and the middle is counted. The
 * CLI runner is a port; the composition root supplies the real one (`tool-runner.ts`).
 */
import { flattenForkRows, parseStatusWorlds } from "./cli.ts";
import { forkFromCheckout, normalizeDirectory } from "./coordinator.ts";
import { checkInput, type Accepted, type SlipforkToolName } from "./tool-inputs.ts";

/** Characters kept from the start and from the end of one command's output; the middle is elided. */
export const OUTPUT_HEAD_CHARS = 16_384;
export const OUTPUT_TAIL_CHARS = 16_384;

/** The world name a session in the project folder itself (not a fork) reports under. */
export const PROJECT_WORLD = "project";

/** The one step a session with no running world is told; the CLI's own output is kept above it. */
export const NO_WORLD_NEXT = "next: call slipfork_up with {}";

/**
 * The CLI's own lines for a world that is not running (`specs/03`): `exec` and `restart` say the
 * first, a `logs` for a service that is not up says the second. The tools key on these, never rewrite them.
 */
const NO_WORLD_MARKERS = [
  "no world is running in this project",
  "is not running and has no captured logs",
];

/** One bounded stream and the number of characters elided from its middle. */
export interface Captured {
  readonly text: string;
  readonly elidedChars: number;
}

/** One finished CLI run; both streams are already bounded. */
export interface CapturedRun {
  readonly exitCode: number;
  readonly stdout: Captured;
  readonly stderr: Captured;
}

/** The one port that runs the CLI: argv and a working directory in, bounded output out. */
export interface ToolRunner {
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

/** True when the CLI's output says the world is not running. */
function noWorld(run: CapturedRun): boolean {
  const text = `${run.stdout.text}\n${run.stderr.text}`;
  return NO_WORLD_MARKERS.some((marker) => text.includes(marker));
}

/** Shape one finished CLI run into the text the agent reads. */
export function renderRun(
  name: SlipforkToolName,
  forkName: string,
  checked: Accepted,
  run: CapturedRun,
): string {
  const stdout = run.stdout.text.replace(/\n+$/, "");
  const stderr = run.stderr.text.replace(/\n+$/, "");
  if (name === "slipfork_logs") {
    if (run.exitCode !== 0) {
      const detail = [stdout, stderr].filter((part) => part.length > 0).join("\n");
      const next = noWorld(run) ? NO_WORLD_NEXT : "next: call slipfork_status with {} to see the world";
      return `exit ${run.exitCode}\n${detail}\n${next}`;
    }
    return stdout.split("\n").slice(-checked.tail).join("\n");
  }
  if (name === "slipfork_status") {
    try {
      const row = flattenForkRows(parseStatusWorlds(run.stdout.text)).find((candidate) =>
        forkName === PROJECT_WORLD ? candidate.fork === undefined : candidate.fork === forkName,
      );
      if (row === undefined) {
        const who = forkName === PROJECT_WORLD ? "this project" : `fork ${forkName}`;
        return `${who} has no running world. ${NO_WORLD_NEXT}`;
      }
      return `world ${row.world}\nurl ${row.url}\npath ${row.path}`;
    } catch (error) {
      return `slipfork_status could not read the fleet: ${(error as Error).message}\n${NO_WORLD_NEXT}`;
    }
  }
  const parts = [`exit ${run.exitCode}`];
  if (stdout.length > 0) parts.push(stdout);
  if (stderr.length > 0) parts.push(`--- stderr ---\n${stderr}`);
  if (run.exitCode !== 0 && noWorld(run)) parts.push(NO_WORLD_NEXT);
  if (name === "slipfork_up" && run.exitCode !== 0) {
    parts.push("next: fix the failure named above in the Forkfile or the service, then call slipfork_up with {}");
  }
  return parts.join("\n");
}

function notAForkMessage(name: SlipforkToolName): string {
  return `${name} runs only in the project folder or a Slipfork fork checkout, and this session is in neither. next: start a session in the project folder or in its fork`;
}

/** The five tools for one Slipfork project: every call resolves its session's fork first. */
export class SlipforkTools {
  constructor(
    private readonly projectRoot: string,
    private readonly runner: ToolRunner,
    private readonly directoryOf: (sessionID: string) => Promise<string | undefined>,
    private readonly services: readonly string[] = [],
  ) {}

  /** One tool call from one session: check the input, resolve the fork, run the CLI, render. */
  async execute(
    name: SlipforkToolName,
    raw: unknown,
    context: { readonly sessionID: string; readonly signal?: AbortSignal },
  ): Promise<string> {
    const checked = checkInput(name, raw, this.services);
    if (!checked.ok) return checked.message;
    const directory = await this.directoryOf(context.sessionID);
    if (directory === undefined) return notAForkMessage(name);
    const cwd = normalizeDirectory(directory);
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
