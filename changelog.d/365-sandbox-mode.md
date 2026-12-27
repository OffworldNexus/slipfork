### Added

- `@slipfork/opencode` option `"sandbox": true` gives each OpenCode session its own fork and five tools (`slipfork_exec`, `slipfork_logs`, `slipfork_status`, `slipfork_up`, `slipfork_restart`). No tool input names a project, fork, world or path. The session's other tools and MCP servers are removed, and its shell runs one plain git command, or `gh pr create`, `gh pr view` or `gh pr checks`, on the host. The plugin checks each request itself. The shipped profile `profiles/sandbox.opencode.jsonc` is the recommended permission set.
