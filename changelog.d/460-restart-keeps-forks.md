### Changed

- `@offworldnexus/opencode-slipfork` no longer drops a session's forks when OpenCode unloads the plugin, so restarting OpenCode, saving its config or updating the plugin keeps every fork. A fork goes only when OpenCode removes its worktree, which passes on OpenCode's own `force` flag and no other, or when you run `slipfork drop <fork>`. `slipfork status` lists the forks that remain.
