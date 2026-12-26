### Fixed

- `slipfork restart` returns only once the restarted services answer: a request sent right after it is served by the new process instead of `502 Bad Gateway`. A service that exits or never opens its port fails the restart with one line and `next: slipfork logs <id>`, and its row never reads `running` before it is ready.
