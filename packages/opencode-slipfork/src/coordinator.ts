/**
 * Pure logic for `@offworldnexus/opencode-slipfork`: every CLI effect flows through the injected
 * {@link SlipforkGateway}, and every path decision is derived from the injected project root.
 *
 * The coordinator owns two rules the CLI cannot know: the plugin drops only forks it created (a
 * session that merely opens an existing checkout never destroys it), and it drops them only at
 * unload or when OpenCode removes the worktree, never on idle and never by forcing.
 */
import { basename } from "node:path";

import { flattenForkRows } from "./cli.ts";

/** `specs/03` §1: every fork checkout is `<project>/.forks/<fork>`. */
export const FORKS_DIRECTORY = ".forks";

/** One fork as `slipfork fork --json` reports it. */
export interface ForkedWorld {
  readonly fork: string;
  /** The world id (`<fork>--<world>`) the ingress routes on. */
  readonly world: string;
  /** The CLI-owned checkout directory. */
  readonly project: string;
  readonly url: string;
}

/** One service of a world in `slipfork status --json`: where it starts and what changed since. */
export interface ServiceRow {
  readonly id: string;
  readonly running: boolean;
  /** The checkout-relative folder it starts in (`.` for the root); `null` without a mounted checkout. */
  readonly folder: string | null;
  /** The in-world WORKDIR, present exactly when `folder` is. */
  readonly workdir: string | null;
  readonly url: string | null;
  /** The newest code file under `folder` changed since the service started, or `null`. */
  readonly changedSinceStart: string | null;
  /** The newest Forkfile or Dockerfile under `folder` changed since the last `up`, or `null`. */
  readonly configChangedSinceUp: string | null;
}

/** One row of `slipfork status --json`, nested under `forks`. */
export interface WorldRow {
  readonly world: string;
  readonly project: string;
  readonly path: string;
  readonly url: string;
  readonly fork?: string;
  readonly forks: WorldRow[];
  readonly services: readonly ServiceRow[];
}

/** The CLI port: fork, drop, and list, each running from an explicit directory. */
export interface SlipforkGateway {
  forkWorld(input: { fork: string; cwd: string }): Promise<ForkedWorld>;
  dropWorld(input: { fork: string; cwd: string; force: boolean }): Promise<void>;
  listWorlds(input: { cwd: string }): Promise<readonly WorldRow[]>;
}

/** One `create.before` shell event: the plugin edits `env` and leaves the command untouched. */
export interface ShellCreateBefore {
  command: string;
  cwd: string;
  timeout: number;
  shell: string;
  env: Record<string, string | undefined>;
}

/** The outcome of inspecting one shell event. */
export type ShellRouting =
  | { readonly kind: "routed"; readonly fork: string; readonly world: string }
  | {
      readonly kind: "untouched";
      readonly reason: "outside-project" | "not-a-fork" | "world-unknown";
    };

/** One worktree entry OpenCode inventories. */
export interface WorktreeEntry {
  readonly directory: string;
  readonly type: "root" | "worktree";
}

/** One fork checkout this plugin opened, with the coordinates the CLI reported. */
export interface Binding {
  readonly directory: string;
  readonly fork: string;
  readonly world: string;
  readonly url: string;
  /** `true` only for a fork this plugin created, never one it merely observed. */
  readonly owned: boolean;
}

/** Normalize trailing slashes so configured roots and event `cwd` values compare literally. */
export function normalizeDirectory(directory: string): string {
  const trimmed = directory.replace(/\/+$/, "");
  return trimmed.length === 0 ? "/" : trimmed;
}

/** `true` when `cwd` is `directory` or lives under it. */
export function isInside(directory: string, cwd: string): boolean {
  const root = normalizeDirectory(directory);
  const target = normalizeDirectory(cwd);
  return target === root || target.startsWith(`${root}/`);
}

/** The `<fork>` in `<project>/.forks/<fork>/…`, if `cwd` is inside a checkout. */
export function forkFromCheckout(projectRoot: string, cwd: string): string | undefined {
  const forks = joinForks(projectRoot);
  if (!isInside(forks, cwd)) return undefined;
  const target = normalizeDirectory(cwd);
  const rest = target === forks ? "" : target.slice(forks.length + 1);
  const fork = rest.split("/")[0];
  return fork !== undefined && fork.length > 0 ? fork : undefined;
}

/** The checkout directory the CLI owns for one fork. */
export function forkDirectory(projectRoot: string, fork: string): string {
  return `${joinForks(projectRoot)}/${fork}`;
}

function joinForks(projectRoot: string): string {
  return `${normalizeDirectory(projectRoot)}/${FORKS_DIRECTORY}`;
}

export class SlipforkWorktreeCoordinator {
  private readonly bindings = new Map<string, Binding>();
  private readonly dropped = new Set<string>();

  constructor(
    private readonly projectRoot: string,
    private readonly gateway: SlipforkGateway,
  ) {}

  /** `create`: fork from `input.sourceDirectory`, named by the suggested directory. */
  async createFork(input: {
    sourceDirectory: string;
    directory: string;
    branch?: string;
  }): Promise<{ directory: string }> {
    const forked = await this.gateway.forkWorld({
      fork: basename(normalizeDirectory(input.directory)),
      cwd: normalizeDirectory(input.sourceDirectory),
    });
    return { directory: this.adoptFork(forked) };
  }

  /** Record a fork the CLI just created; the plugin drops it at unload unless a drop is refused. */
  adoptFork(forked: ForkedWorld): string {
    const directory = normalizeDirectory(forked.project);
    this.dropped.delete(forked.fork);
    this.bindings.set(directory, {
      directory,
      fork: forked.fork,
      world: forked.world,
      url: forked.url,
      owned: true,
    });
    return directory;
  }

  /** `remove`: drop the fork behind `input.directory`, forcing only when asked. */
  async removeFork(input: { directory: string; force: boolean }): Promise<void> {
    const target = normalizeDirectory(input.directory);
    const binding = this.bindingFor(target);
    const fork = binding?.fork ?? forkFromCheckout(this.projectRoot, target) ?? basename(target);
    await this.dropFork(fork, input.force);
    this.bindings.delete(target);
  }

  /** `list`: the project root plus every fork checkout `slipfork status --json` reports. */
  async listForks(sourceDirectory: string): Promise<WorktreeEntry[]> {
    const root = normalizeDirectory(sourceDirectory);
    const forksRoot = joinForks(this.projectRoot);
    const rows = await this.gateway.listWorlds({ cwd: this.projectRoot });
    const entries: WorktreeEntry[] = [{ directory: root, type: "root" }];
    const seen = new Set<string>([root]);
    for (const row of flattenForkRows(rows)) {
      if (row.fork === undefined) continue;
      const directory = normalizeDirectory(row.path);
      if (!isInside(forksRoot, directory) || seen.has(directory)) continue;
      seen.add(directory);
      entries.push({ directory, type: "worktree" });
      this.bindings.set(directory, {
        directory,
        fork: row.fork,
        world: row.world,
        url: row.url,
        owned: this.bindings.get(directory)?.owned ?? false,
      });
    }
    return entries;
  }

  /**
   * `create.before`: when `cwd` is a fork checkout, export its world and URL.
   *
   * The command, shell, and every other environment key pass through untouched; the CLI (not
   * this plugin) resolves the world's `Forkfile` environment.
   */
  async routeShell(event: ShellCreateBefore): Promise<ShellRouting> {
    const cwd = normalizeDirectory(event.cwd);
    if (!isInside(this.projectRoot, cwd)) {
      return { kind: "untouched", reason: "outside-project" };
    }
    const binding = this.bindingFor(cwd);
    const fork = binding?.fork ?? forkFromCheckout(this.projectRoot, cwd);
    if (fork === undefined) return { kind: "untouched", reason: "not-a-fork" };
    if (binding === undefined) return { kind: "untouched", reason: "world-unknown" };
    event.env.SLIPFORK_WORLD = binding.world;
    event.env.SLIPFORK_URL = binding.url;
    return { kind: "routed", fork: binding.fork, world: binding.world };
  }

  /**
   * Plugin unload: drop every fork this plugin created, never one it only observed.
   *
   * The drop never forces. A refusal (commits only the fork holds, a dirty checkout, or a parent
   * that cannot be asked) keeps the fork on disk, and the warning carries the CLI's `next:` remedy.
   */
  async releaseAll(): Promise<string[]> {
    const warnings: string[] = [];
    for (const binding of this.bindings.values()) {
      if (!binding.owned) continue;
      try {
        await this.dropFork(binding.fork, false);
      } catch (error) {
        warnings.push(`kept fork '${binding.fork}': ${(error as Error).message}`);
      }
    }
    return warnings;
  }

  private bindingFor(directory: string): Binding | undefined {
    const target = normalizeDirectory(directory);
    let best: Binding | undefined;
    for (const binding of this.bindings.values()) {
      if (!isInside(binding.directory, target)) continue;
      if (best === undefined || binding.directory.length > best.directory.length) best = binding;
    }
    return best;
  }

  private async dropFork(fork: string, force: boolean): Promise<void> {
    if (this.dropped.has(fork)) return;
    await this.gateway.dropWorld({ fork, cwd: this.projectRoot, force });
    this.dropped.add(fork);
  }
}
