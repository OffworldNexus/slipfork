/**
 * What a call run from the project's main world says about the other places work can happen: the
 * forks that have their own world, and git worktrees that have none. A session in the project folder
 * runs on the main checkout, so an agent that edits a fork or a worktree needs to hear that here.
 *
 * Each list gives at most three lines. When there are more, the last line counts the rest.
 */

/** One fork of this project that has its own world, as the status read names it. */
export interface ForkSighting {
  readonly fork: string;
  readonly path: string;
}

/**
 * The main-world facts of one call: the project root, and the git worktrees made since the session
 * began that have no world and are not forks. The forks come from the call's own status read.
 */
export interface MainWorld {
  readonly root: string;
  readonly worktrees: readonly string[];
}

const MAX_LINES = 3;

/** The lines for forks with their own world, already filtered to the ones the call did not name. */
export function forkLines(forks: readonly ForkSighting[]): string[] {
  const shown = forks.slice(0, forks.length > MAX_LINES ? MAX_LINES - 1 : MAX_LINES);
  const lines = shown.map(
    (fork) =>
      `note: this call ran in the project's main world. Fork ${fork.fork} has its own world: to work there, first move this session with tools.opencode.session.move({"directory":"${fork.path}"})`,
  );
  const more = forks.length - shown.length;
  if (more > 0) {
    const noun = more === 1 ? "fork has" : "forks have";
    lines.push(`note: ${more} more ${noun} their own world; \`slipfork status\` lists them`);
  }
  return lines;
}

/** The lines for git worktrees with no world: each path, then a count of the rest. */
export function worktreeLines(paths: readonly string[]): string[] {
  const shown = paths.slice(0, paths.length > MAX_LINES ? MAX_LINES - 1 : MAX_LINES);
  const lines = shown.map(
    (path) =>
      `note: ${path} is a git worktree with no Slipfork world: this call ran on the main checkout, not on those files. tools.opencode.worktree_create makes a worktree with a world`,
  );
  const more = paths.length - shown.length;
  if (more > 0) {
    const noun = more === 1 ? "git worktree has" : "git worktrees have";
    lines.push(`note: ${more} more ${noun} no Slipfork world; \`git worktree list\` lists them`);
  }
  return lines;
}
