### Fixed

- `up` that restarts a down service returns only once that service answers: a request sent right after `✓ Ready` is served by the new process instead of `502 Bad Gateway`. A service that exits or never opens its port fails `up` with one line and `next: slipfork logs <id>`.
