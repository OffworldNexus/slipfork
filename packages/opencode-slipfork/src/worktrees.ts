/**
 * The git worktrees of one project that were made since a moment and have no Slipfork world. Git keeps
 * a bookkeeping folder per linked worktree: `<project>/.git/worktrees/<name>/gitdir` holds the path of
 * that worktree's `.git` file, and its mtime is when `git worktree add` made it. Forks are left out by
 * the caller, which knows the world rows; a worktree that was removed (its folder is gone) is left out here.
 *
 * Reads only. A project with no `.git` folder, or one git will not let us read, has no worktrees here.
 */
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join } from "node:path";

/** The worktree folders `git worktree add` made under `projectRoot` at or after `since` (epoch ms). */
export function gitWorktreesSince(projectRoot: string, since: number): string[] {
  const bookkeeping = join(projectRoot, ".git", "worktrees");
  let names: string[];
  try {
    names = readdirSync(bookkeeping);
  } catch {
    return [];
  }
  const paths: string[] = [];
  for (const name of names) {
    const gitdir = join(bookkeeping, name, "gitdir");
    try {
      if (statSync(gitdir).mtimeMs < since) continue;
      const worktree = dirname(readFileSync(gitdir, "utf8").trim());
      if (existsSync(worktree)) paths.push(worktree);
    } catch {
      // An entry that cannot be read is no worktree we can name.
    }
  }
  return paths.sort();
}
