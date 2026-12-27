### Added

- Files that `CODEOWNERS` gives an owner are read-only in a fork's pods: no write, rename or delete, and no new file in a folder that is owned whole. Files with no owner stay writable, and the main world is not affected.
- `slipfork fork <name> --as <identity>` lets a fork change what that identity owns: `--as @user`, `--as @org/team` or an email, as a comma-separated list or repeated. The rules and identities are fixed when the fork is created, and `status` shows them.
- `.git` is read-only in every fork's pods, with or without a `CODEOWNERS`, so commit from the host. `fork` also points the fork's `core.hooksPath` at its own `.git/hooks`: host git runs nothing a fork's pod wrote into `.git`.
- `slipfork up` and `slipfork restart` lock the owned files that appeared since the fork started, and a lock comes back by itself after a host `git switch`. A fork that an older Slipfork started is locked after `slipfork down`, then `slipfork up`.
- `slipfork fork` warns about an identity that owns nothing, an invalid `CODEOWNERS` line, and a wildcard line that does not fit in the 1000 files a fork can lock one by one, counted over all wildcard lines in `CODEOWNERS` order.
- A pod can still create an owned file that does not exist yet, or a new file that only a wildcard line owns. The limits are listed in `docs/cli.md`, under "Owned files".
