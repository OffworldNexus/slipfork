/**
 * Keep-alive for the top-level `conductor` session (see index.ts for wiring).
 *
 * Re-prompts the conductor when it goes idle while `.opencode/state/AUTOPILOT` is "on" (gitignored
 * local state). Never after a user interrupt (Esc). Only the owner turns it off (`/pause`).
 *
 * Progress = a new commit on any local branch (leads commit in worktrees, which share refs) or newer
 * GitHub issue/PR activity. Without progress the nudges back off (IDLE_BACKOFF_MS) instead of
 * stopping: a lead grinding through a live Btrfs gate makes no commits for a while, and an owner
 * answer left on a `kind:human` issue must still be picked up hours later.
 */
import { execFile } from "node:child_process";
import { appendFile, mkdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
const AGENT = "conductor";
/** Delay before the next nudge, indexed by consecutive nudges without progress (last repeats). */
const IDLE_BACKOFF_MS = [5_000, 2 * 60_000, 10 * 60_000, 30 * 60_000];
const FAILURE_BACKOFF_MS = 60_000;

interface Tracker {
  idleWithoutProgress: number;
  lastMarker: string;
  failures: number;
}

export interface AutopilotCtx {
  session: {
    get(i: { sessionID: string }): Promise<unknown>;
    prompt(i: { sessionID: string; text: string }): Promise<unknown>;
  };
}

export class Autopilot {
  private readonly trackers = new Map<string, Tracker>();
  private readonly timers = new Set<ReturnType<typeof setTimeout>>();

  constructor(
    private readonly ctx: AutopilotCtx,
    private readonly root: string,
  ) {}

  private get stateDir(): string {
    return join(this.root, ".opencode", "state");
  }

  private async flag(): Promise<string> {
    try {
      return (await readFile(join(this.stateDir, "AUTOPILOT"), "utf8")).trim();
    } catch {
      return "off";
    }
  }

  private async output(cmd: string, args: string[]): Promise<string> {
    return run(cmd, args, { cwd: this.root })
      .then((r) => r.stdout.trim())
      .catch((error: unknown) => {
        console.error(`[slipfork-autopilot] ${cmd} ${args[0]} failed`, error);
        return `${cmd}-unavailable`;
      });
  }

  private async progressMarker(): Promise<string> {
    const newest = ["--state", "all", "--limit", "1", "--search", "sort:updated-desc", "--json", "updatedAt", "--jq", ".[0].updatedAt"];
    const [commit, issue, pr] = await Promise.all([
      this.output("git", ["for-each-ref", "refs/heads", "--sort=-committerdate", "--count=1", "--format=%(objectname)"]),
      this.output("gh", ["issue", "list", ...newest]),
      this.output("gh", ["pr", "list", ...newest]),
    ]);
    return `${commit}|${issue}|${pr}`;
  }

  private async log(line: string): Promise<void> {
    await mkdir(this.stateDir, { recursive: true });
    await appendFile(join(this.stateDir, "autopilot.log"), `- ${new Date().toISOString()} ${line}\n`, "utf8");
  }

  async onIdle(sessionID: string): Promise<void> {
    const info = (await this.ctx.session.get({ sessionID })) as {
      parentID?: string;
      agent?: string;
      outcome?: "succeeded" | "failed" | "interrupted";
      location?: { directory?: string };
    };
    if (info.parentID || info.agent !== AGENT || info.outcome === "interrupted") return;
    const dir = info.location?.directory;
    if (dir && !String(dir).startsWith(this.root)) return;
    if ((await this.flag()) !== "on") return;
    // Exactly one conductor owns the loop: the session `/start` registered. Any other conductor
    // session (an older loop, a forked chat) is never woken, so two hierarchies cannot run at once.
    const owner = await readFile(join(this.stateDir, "conductor-session"), "utf8").then((s) => s.trim(), () => "");
    if (owner && owner !== sessionID) return;

    const t = this.trackers.get(sessionID) ?? { idleWithoutProgress: 0, lastMarker: "", failures: 0 };
    const marker = await this.progressMarker();
    t.idleWithoutProgress = marker === t.lastMarker ? t.idleWithoutProgress + 1 : 0;
    t.lastMarker = marker;
    t.failures = info.outcome === "failed" ? t.failures + 1 : 0;
    this.trackers.set(sessionID, t);

    const idleDelay = IDLE_BACKOFF_MS[Math.min(t.idleWithoutProgress, IDLE_BACKOFF_MS.length - 1)];
    const delay = t.failures > 0 ? FAILURE_BACKOFF_MS * Math.min(t.failures, 10) : idleDelay;
    if (t.idleWithoutProgress > 0) {
      await this.log(`no progress for ${t.idleWithoutProgress} nudge(s); next nudge in ${Math.round(delay / 1000)}s`);
    }
    const text = [
      `AUTOPILOT nudge (nudges without progress: ${t.idleWithoutProgress}` +
        (t.failures ? `, after ${t.failures} failed execution(s)` : "") +
        ").",
      "Autopilot is on: keep the loop going. Reload skills dx-first, engineering-laws, issue-tracker, dispatch and git-workflow if they are not in context.",
      "If subagents you launched are still running, do not re-dispatch their issues: end your turn, their reports wake you.",
      "Otherwise resume at Boot step 3 (merge green PRs, merged worktrees, owner answers, triage, curator) and continue the Main loop.",
      "If everything left waits on the owner, make sure each question is an open kind:human issue, then end your turn quietly:",
      "this nudge comes back later. Never turn autopilot off yourself and never use the question tool.",
    ].join("\n");
    const timer = setTimeout(() => {
      this.timers.delete(timer);
      void this.ctx.session
        .prompt({ sessionID, text })
        .catch((error: unknown) => console.error("[slipfork-autopilot] prompt failed", error));
    }, delay);
    this.timers.add(timer);
  }

  dispose(): void {
    for (const t of this.timers) clearTimeout(t);
    this.timers.clear();
  }
}
