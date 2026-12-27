### Fixed

- The OpenCode plugin reads `slipfork fork --json` and `drop --json` as they stream: progress event lines come first, then the one result or `{"error":…}`. An `opencode run --worktree=<name>` no longer fails with "slipfork fork did not print a JSON object" (#440).
