### Fixed

- An agent that works in a worktree of its own is told how: `slipfork_exec` and `slipfork_status` name `tools.opencode.worktree_create` and `tools.opencode.session.move`, not `git worktree add`.
- A call from the project folder names the forks that have their own world, and the git worktrees with no world, before the facts line.
- A command that names a fork folder from the project folder gets the move call, not a host-path rewrite or a "not visible to any service" hint.
- A session in a git worktree that is not a fork gets the step that makes a worktree with a world.
- `worktree_create` with no world running names the step that starts the world.
- A session in a fork gets the same project as the main folder, and a shell command in a fork the plugin did not create finds that fork's world.
