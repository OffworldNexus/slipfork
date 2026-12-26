/**
 * Keep-alive and CI watch for the one `conductor` session that owns the loop (wiring: index.ts).
 *
 * It polls instead of reacting to events: the earlier version waited for `session.idle`, which the
 * server never publishes, so it never woke anyone. Each `tick()` while `.opencode/state/AUTOPILOT` is
 * "on" reads the registered session and does at most one thing, and only when that session is idle:
 *
 *  1. A pull request into `develop` settled (green, red or stuck): wake the conductor with exactly
 *     that. Nobody spends a turn, or a lead slot, watching CI.
 *  2. Nothing is running below the conductor: nudge it, backing off while nothing progresses.
 *
 * A user interrupt (Esc) stops it until the next prompt. Only the owner turns it off (`/pause`).
 */
import { execFile } from "node:child_process";
import { appendFile, mkdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
const REPO = "OffworldNexus/slipfork";
const MINUTE = 60_000;
/** Idle time before the next nudge, indexed by consecutive nudges without progress (last repeats). */
const IDLE_BACKOFF_MS = [1 * MINUTE, 10 * MINUTE, 30 * MINUTE, 60 * MINUTE];
const FAILURE_BACKOFF_MS = 5 * MINUTE;
const CI_POLL_MS = 90_000;
/** A check still pending after this long lost its runner or its status: it never settles alone. */
export const STUCK_AFTER_MS = 60 * MINUTE;

/** A session still marked busy after this long without an update was orphaned by a server restart. */
const ORPHANED_AFTER_MS = 3 * 60 * MINUTE;
/** Children untouched for this long are finished: their own children are not looked up. */
const CHILD_WINDOW_MS = 24 * 60 * MINUTE;

export interface SessionInfo {
  id: string;
  outcome?: "succeeded" | "failed" | "interrupted";
  time: { updated: number; busy?: number; idle?: number };
}

/** True while the session's agent runs: it went busy after it last went idle. */
export function running(s: SessionInfo, now: number): boolean {
  return (s.time.busy ?? 0) > (s.time.idle ?? 0) && now - s.time.updated < ORPHANED_AFTER_MS;
}

export interface AutopilotCtx {
  session: {
    get(i: { sessionID: string }): Promise<SessionInfo>;
    list(i: { parentID: string; limit: number }): Promise<{ data: SessionInfo[] }>;
    prompt(i: { sessionID: string; text: string }): Promise<unknown>;
  };
}

export interface Check {
  status?: string;
  conclusion?: string;
  state?: string;
  startedAt?: string;
}

export interface PullRequest {
  number: number;
  isDraft: boolean;
  headRefOid: string;
  headRefName: string;
  statusCheckRollup: Check[];
}

export type Verdict = "pending" | "green" | "red" | "stuck";

const RED = new Set(["FAILURE", "ERROR", "CANCELLED", "TIMED_OUT", "STARTUP_FAILURE", "ACTION_REQUIRED"]);

/** The one-word state of a pull request's checks. Red wins as soon as one check failed. */
export function verdict(checks: readonly Check[], now: number): Verdict {
  const settled = (c: Check) => (c.state ? c.state !== "PENDING" && c.state !== "EXPECTED" : c.status === "COMPLETED");
  if (checks.some((c) => settled(c) && RED.has(c.conclusion || c.state || ""))) return "red";
  const pending = checks.filter((c) => !settled(c));
  if (pending.length > 0) {
    const old = (c: Check) => c.startedAt !== undefined && now - Date.parse(c.startedAt) > STUCK_AFTER_MS;
    return pending.every(old) ? "stuck" : "pending";
  }
  return checks.some((c) => (c.conclusion || c.state) === "SUCCESS") ? "green" : "pending";
}

const NEXT: Record<Exclude<Verdict, "pending">, (n: number) => string> = {
  green: (n) => `CI is green: run \`.opencode/bin/merge-pr ${n}\` now.`,
  red: (n) => `CI is red: resume its lead (same session) with the failing job and its log tail (\`gh pr checks ${n}\`).`,
  stuck: (n) => `a check has been pending for over an hour: \`gh run rerun <run> --job <job>\` (\`gh pr checks ${n}\` has the link).`,
};

export class Autopilot {
  private readonly announced = new Set<string>();
  private nudges = 0;
  private failures = 0;
  private marker = "";
  private lastPromptAt = 0;
  private lastIdleAt = 0;
  private lastCiPollAt = 0;
  private ticking = false;

  constructor(
    private readonly ctx: AutopilotCtx,
    private readonly root: string,
  ) {}

  private get stateDir(): string {
    return join(this.root, ".opencode", "state");
  }

  private async state(name: string): Promise<string> {
    return readFile(join(this.stateDir, name), "utf8").then((s) => s.trim(), () => "");
  }

  private async log(line: string): Promise<void> {
    await mkdir(this.stateDir, { recursive: true });
    await appendFile(join(this.stateDir, "autopilot.log"), `- ${new Date().toISOString()} ${line}\n`, "utf8");
  }

  private async output(cmd: string, args: string[]): Promise<string> {
    return run(cmd, args, { cwd: this.root, timeout: 30_000, maxBuffer: 16 * 1024 * 1024 }).then(
      (r) => r.stdout.trim(),
      () => "",
    );
  }

  /** One pass; overlapping calls are dropped, and an error is logged, never fatal to the loop. */
  async tick(now = Date.now()): Promise<void> {
    if (this.ticking) return;
    this.ticking = true;
    try {
      await this.pass(now);
    } catch (error) {
      await this.log(`tick failed: ${String(error)}`).catch(() => undefined);
    } finally {
      this.ticking = false;
    }
  }

  private async pass(now: number): Promise<void> {
    if ((await this.state("AUTOPILOT")) !== "on") return;
    // Exactly one conductor owns the loop: the session `/start` registered.
    const owner = await this.state("conductor-session");
    if (!owner) return;
    const info = await this.ctx.session.get({ sessionID: owner });
    if (running(info, now) || info.outcome === "interrupted") return;

    const settled = await this.settledPullRequests(now);
    if (settled.length > 0) {
      const lines = settled.map((s) => `- PR #${s.number} (${s.head}): ${NEXT[s.verdict](s.number)}`);
      await this.prompt(owner, now, `AUTOPILOT CI:\n${lines.join("\n")}\nDo only this, then continue the Main loop.`);
      for (const s of settled) this.announced.add(s.key);
      await this.log(`ci: ${settled.map((s) => `#${s.number} ${s.verdict}`).join(", ")}`);
      return;
    }

    if (await this.anyBelow(owner, now)) return;
    await this.nudge(owner, info, now);
  }

  private async nudge(owner: string, info: SessionInfo, now: number): Promise<void> {
    const idleAt = info.time.idle ?? 0;
    if (idleAt !== this.lastIdleAt) {
      this.lastIdleAt = idleAt;
      this.failures = info.outcome === "failed" ? this.failures + 1 : 0;
    }
    const backoff =
      this.failures > 0
        ? FAILURE_BACKOFF_MS * Math.min(this.failures, 12)
        : IDLE_BACKOFF_MS[Math.min(this.nudges, IDLE_BACKOFF_MS.length - 1)];
    if (now - Math.max(idleAt, this.lastPromptAt) < backoff) {
      // Progress (a commit, or issue and PR activity) ends a long backoff early.
      if (this.nudges === 0 || now - this.lastPromptAt < IDLE_BACKOFF_MS[1]) return;
      if ((await this.progressMarker()) === this.marker) return;
    }
    const marker = await this.progressMarker();
    this.nudges = marker === this.marker ? this.nudges + 1 : 1;
    this.marker = marker;
    await this.prompt(
      owner,
      now,
      [
        `AUTOPILOT nudge ${this.nudges}: no lead or worker is running${this.failures ? ` (after ${this.failures} failed run(s))` : ""}.`,
        "Resume at Boot step 3, then pick work from the Main loop. A background command a lead waits on counts as running.",
        "If everything left waits on the owner, check each question is an open kind:human issue and end the turn in one line.",
      ].join("\n"),
    );
    await this.log(`nudge ${this.nudges}${this.failures ? `, ${this.failures} failure(s)` : ""}`);
  }

  private async prompt(sessionID: string, now: number, text: string): Promise<void> {
    await this.ctx.session.prompt({ sessionID, text });
    this.lastPromptAt = now;
  }

  /** True when a session below `id` runs: a lead, or a worker or reviewer of an idle lead. */
  private async anyBelow(id: string, now: number): Promise<boolean> {
    const children = (await this.ctx.session.list({ parentID: id, limit: 50 })).data;
    if (children.some((c) => running(c, now))) return true;
    for (const c of children) {
      if (now - c.time.updated < CHILD_WINDOW_MS && (await this.anyBelow(c.id, now))) return true;
    }
    return false;
  }

  private async settledPullRequests(
    now: number,
  ): Promise<{ number: number; head: string; verdict: Exclude<Verdict, "pending">; key: string }[]> {
    if (now - this.lastCiPollAt < CI_POLL_MS) return [];
    this.lastCiPollAt = now;
    const fields = "number,isDraft,headRefOid,headRefName,statusCheckRollup";
    const raw = await this.output("gh", ["pr", "list", "-R", REPO, "--base", "develop", "--state", "open", "--json", fields]);
    if (!raw) return [];
    return (JSON.parse(raw) as PullRequest[]).flatMap((pr) => {
      if (pr.isDraft || pr.headRefName.startsWith("release/")) return [];
      const state = verdict(pr.statusCheckRollup, now);
      const key = `${pr.number}@${pr.headRefOid}=${state}`;
      if (state === "pending" || this.announced.has(key)) return [];
      return [{ number: pr.number, head: pr.headRefName, verdict: state, key }];
    });
  }

  private async progressMarker(): Promise<string> {
    const newest = ["-R", REPO, "--state", "all", "--limit", "1", "--search", "sort:updated-desc", "--json", "updatedAt", "--jq", ".[0].updatedAt"];
    const parts = await Promise.all([
      this.output("git", ["for-each-ref", "refs/heads", "--sort=-committerdate", "--count=1", "--format=%(objectname)"]),
      this.output("gh", ["issue", "list", ...newest]),
      this.output("gh", ["pr", "list", ...newest]),
    ]);
    return parts.join("|");
  }
}
