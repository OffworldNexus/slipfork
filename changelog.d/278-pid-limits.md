### Added

- `slipfork doctor` adds a `Process limits` row that warns when you are near a task, process or open-file limit. A spawn that runs out of process slots now prints one friendly `error:` line: it names the cgroup and its numbers when that cgroup is at least 95% full, and otherwise says the per-user process limit was reached, with `next: slipfork doctor`.
