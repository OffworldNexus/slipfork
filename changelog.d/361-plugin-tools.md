### Added

- `@slipfork/opencode` gives each OpenCode session five tools: `slipfork_exec`, `slipfork_logs`, `slipfork_status`, `slipfork_up` and `slipfork_restart`. They act on the session's own fork, or on the main world from the project folder. No tool input names a project, fork, world or path. When the project or fork has no running world, each tool keeps the CLI's own output and adds `next: call slipfork_up with {}`.
