### Fixed

- Forking a linked `git worktree` no longer switches the parent worktree's branch. The fork gets its own `.git`, a private copy of the repository's refs, objects and config, so the parent's `HEAD`, branch and index stay as they were. A branch the fork makes is fork-only, and `drop` keeps it as before.
- A fork of a main checkout no longer carries the parent's `worktrees/` registry, so `git worktree list` in the fork shows only the fork and `git worktree remove` cannot delete the parent's linked worktrees.
- `drop` without `-f` refuses a fork of a subfolder project (no `.git` of its own, inside another repository) as `fork-state-unverified`, naming the fork's path. Before, it read the enclosing repository's clean status and deleted the fork's uncommitted edits.
