/**
 * Shared lab helpers for the off-lab journeys: the real `slipfork` binary, a private daemon runtime
 * per lab, and the allowlisted child environment the composition root hands the plugin.
 *
 * Nothing here is mocked. Every call spawns `target/debug/slipfork` (or `SLIPFORK_BIN`) with
 * private `XDG_*` directories under `/var/tmp`. The journeys live in `e2e.test.ts` and
 * `plugin-journey.test.ts`; this file is not a test.
 */
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect } from "bun:test";

import { CliSlipforkGateway, decodeCliFailure } from "../src/cli.ts";
import { SlipforkWorktreeCoordinator } from "../src/coordinator.ts";

export const REPO = fileURLToPath(new URL("../../../", import.meta.url));
const BINARY = process.env.SLIPFORK_BIN ?? join(REPO, "target", "debug", "slipfork");
const CHILD_ENV_KEYS = [
  "PATH",
  "SYSTEMROOT",
  "HOME",
  "XDG_RUNTIME_DIR",
  "XDG_STATE_HOME",
  "XDG_DATA_HOME",
] as const;

const runtimes: string[] = [];
const roots: string[] = [];

/** The `slipfork` binary the journeys run; a missing one fails with its remedy. */
export function binary(): string {
  if (!existsSync(BINARY)) {
    throw new Error(`missing ${BINARY}; next: run \`cargo build -p slipfork\` or set SLIPFORK_BIN`);
  }
  return BINARY;
}

function childEnv(
  runtime: string,
  state: string,
  data: string,
): Record<string, string | undefined> {
  const env: Record<string, string | undefined> = {};
  for (const key of CHILD_ENV_KEYS) env[key] = process.env[key];
  env.XDG_RUNTIME_DIR = runtime;
  env.XDG_STATE_HOME = state;
  env.XDG_DATA_HOME = data;
  return env;
}

export interface Lab {
  root: string;
  project: string;
  runtime: string;
  coordinator: SlipforkWorktreeCoordinator;
  env: Record<string, string | undefined>;
}

/** Reproduce the composition root's allowlisted snapshot with the probe's private `XDG_*` paths. */
export function pluginEnv(probe: Lab): Record<string, string | undefined> {
  const env: Record<string, string | undefined> = {};
  for (const key of CHILD_ENV_KEYS) env[key] = process.env[key];
  env.XDG_RUNTIME_DIR = probe.runtime;
  env.XDG_STATE_HOME = probe.env.XDG_STATE_HOME;
  env.XDG_DATA_HOME = probe.env.XDG_DATA_HOME;
  return env;
}

/** The CLI's own `message\nnext:` refusal document, decoded exactly like `src/cli.ts`. */
export function refusal(
  args: readonly string[],
  cwd: string,
  env: Record<string, string | undefined>,
): string {
  const raw = spawnSync(binary(), [...args], { cwd, env, encoding: "utf8", timeout: 30_000 });
  expect(raw.status).not.toBe(0);
  const decoded = decodeCliFailure(String(raw.stdout)) ?? decodeCliFailure(String(raw.stderr));
  expect(decoded).toBeDefined();
  expect(decoded).toContain("\nnext: ");
  if (decoded === undefined) throw new Error(`no refusal document for slipfork ${args.join(" ")}`);
  return decoded;
}

/** Git with a pinned identity, so the journeys' commits never depend on the host's config. */
export function git(directory: string, args: readonly string[]): string {
  const result = spawnSync("git", ["-C", directory, ...args], {
    encoding: "utf8",
    env: {
      PATH: process.env.PATH,
      HOME: process.env.HOME,
      GIT_AUTHOR_NAME: "slipfork test",
      GIT_AUTHOR_EMAIL: "test@slipfork.invalid",
      GIT_COMMITTER_NAME: "slipfork test",
      GIT_COMMITTER_EMAIL: "test@slipfork.invalid",
    },
    timeout: 30_000,
  });
  if (result.status !== 0) {
    throw new Error(`git ${args.join(" ")} failed: ${String(result.stderr)}`);
  }
  return String(result.stdout).trim();
}

/**
 * A private runtime must never attach to a daemon another run left behind: that would test an
 * unrelated binary. Fail closed with one line and one remedy instead of reusing it.
 */
function assertFreshRuntime(runtime: string): void {
  const socket = join(runtime, "daemon.sock");
  const pids = daemonPids(runtime);
  if (!existsSync(socket) && pids.length === 0) return;
  const remedy = pids.length > 0 ? `kill -TERM ${pids.join(" ")}` : `rm ${socket}`;
  throw new Error(
    `refusing to reuse a live daemon in ${runtime}; next: ${remedy} and rerun \`bun test\``,
  );
}

/** One project + one daemon runtime for one journey. */
export function lab(root: string): Lab {
  const project = join(root, "demo");
  mkdirSync(project, { recursive: true });
  const runtime = join(root, "runtime");
  mkdirSync(runtime, { recursive: true, mode: 0o700 });
  assertFreshRuntime(runtime);
  const state = join(root, "state");
  const data = join(root, "data");
  mkdirSync(data, { recursive: true, mode: 0o700 });
  if (!runtimes.includes(runtime)) runtimes.push(runtime);
  if (!roots.includes(root)) roots.push(root);
  const env = childEnv(runtime, state, data);
  const coordinator = new SlipforkWorktreeCoordinator(
    project,
    new CliSlipforkGateway({ binary: binary(), env }),
  );
  return { root, project, runtime, coordinator, env };
}

export function scratch(): string {
  return mkdtempSync("/var/tmp/slipfork-plugin-");
}

function daemonPids(runtime: string): number[] {
  const pids: number[] = [];
  for (const entry of readdirSync("/proc")) {
    if (!/^[0-9]+$/.test(entry)) continue;
    try {
      const environ = readFileSync(`/proc/${entry}/environ`, "utf8").split("\0");
      if (!environ.includes(`XDG_RUNTIME_DIR=${runtime}`)) continue;
      const argv = readFileSync(`/proc/${entry}/cmdline`, "utf8").split("\0");
      if (argv.includes("__daemon")) pids.push(Number(entry));
    } catch {
      // The process vanished between readdir and read: nothing to reap.
    }
  }
  return pids;
}

function sleep(ms: number): void {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

function waitFor(check: () => boolean, timeoutMs: number): boolean {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (check()) return true;
    sleep(25);
  }
  return check();
}

/** Ask the daemon to exit on its socket, then SIGTERM anything still bound to this runtime. */
function shutdown(runtime: string): void {
  const socket = join(runtime, "daemon.sock");
  if (existsSync(socket)) {
    try {
      writeFileSync(
        socket,
        `${JSON.stringify({ v: 1, id: "teardown", method: "shutdown", params: {} })}\n`,
      );
    } catch {
      // A closed socket is already gone; the pid sweep below is the backstop.
    }
    waitFor(() => !existsSync(socket), 5_000);
  }
  for (const pid of daemonPids(runtime)) {
    try {
      process.kill(pid, "SIGTERM");
    } catch {
      // Already exited.
    }
  }
  waitFor(() => daemonPids(runtime).length === 0, 5_000);
  rmSync(runtime, { recursive: true, force: true });
  const leaked = daemonPids(runtime);
  if (leaked.length > 0) {
    throw new Error(
      `slipfork __daemon still alive for ${runtime} (pids ${leaked.join(",")}); next: kill -TERM them`,
    );
  }
}

/** Stop every daemon and remove every root this file's labs created; call from `afterAll`. */
export function teardownLabs(): void {
  for (const runtime of runtimes.splice(0)) shutdown(runtime);
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
}
