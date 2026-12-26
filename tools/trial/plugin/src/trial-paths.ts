/**
 * Where a path resolves (trial #361).
 *
 * The trial's floor judges the place a path resolves to on disk, not the name the agent typed: a
 * name that resolves inside the project is allowed, and anything else is not. A new file counts
 * where its nearest existing parent resolves. A name that cannot be resolved (broken, or looping)
 * is refused. This module reads the disk and nothing else.
 */
import { lstatSync, realpathSync } from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";

/** Where one path argument resolves, relative to the project folder's resolved location. */
export type Placed =
  | { readonly kind: "inside"; readonly rel: string }
  | { readonly kind: "outside" }
  | { readonly kind: "unresolved" };

type Walked = { readonly real: string } | { readonly unresolved: true };

/** True when the name exists in the file system, even if what it points to does not. */
function existsAsName(path: string): boolean {
  try {
    lstatSync(path);
    return true;
  } catch {
    return false;
  }
}

/** The resolved location of `abs`: existing parts resolved, a missing tail appended. */
function walk(abs: string): Walked {
  try {
    return { real: realpathSync(abs) };
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code !== "ENOENT" && code !== "ENOTDIR") return { unresolved: true };
  }
  // The name exists but does not resolve (broken, or looping): it has no place to count.
  if (existsAsName(abs)) return { unresolved: true };
  const parent = dirname(abs);
  if (parent === abs) return { unresolved: true };
  const up = walk(parent);
  if ("unresolved" in up) return up;
  return { real: join(up.real, basename(abs)) };
}

/** The project folder as it resolves on disk; the path as written when it does not exist. */
function resolvedRoot(projectRoot: string): string {
  const root = walk(resolve(projectRoot));
  return "unresolved" in root ? resolve(projectRoot) : root.real;
}

/** Where `resource` (as the agent wrote it: relative to the project, or absolute) resolves. */
export function placeInProject(projectRoot: string, resource: string): Placed {
  const walked = walk(resolve(projectRoot, resource));
  if ("unresolved" in walked) return { kind: "unresolved" };
  const rel = relative(resolvedRoot(projectRoot), walked.real);
  if (rel === ".." || rel.startsWith(`..${sep}`) || isAbsolute(rel)) return { kind: "outside" };
  return { kind: "inside", rel };
}
