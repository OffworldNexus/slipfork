### Added

- `slipfork owners [PATH]...` says whether this fork may change each path, or everything it changed.
  - With no `PATH` it checks uncommitted and new files, and the commits its `HEAD`, branches and tags hold since its first commit, minus what the parent and remote-tracking refs reach.
  - A folder is refused when an owned file lies beneath it, and a dangling link is refused.
  - It exits `1` when a path is refused and names every owner that would unlock it. Outside a fork every path is allowed. `--json` prints `{"fork","identities","paths"}`, and a refusal is `{"error":{"code":"owned-path",…}}`.
- A failed setup, hook or `exec` whose output says `Read-only file system` or `resource busy` for an owned file in a fork names the owner the fork lacks, and the `next:` remedy.

### Changed

- `fork` refuses a parent fork whose own `slipfork owners` check fails, or whose owner record is missing until `slipfork up` writes it, so a fork of a fork never makes a refused change look original.
- A fork whose owner record was adopted from an older build no longer excuses the owned files it already changed: `slipfork owners` reports them.
- The lock notices of `fork` say that an owned file the plan does not lock is checked by `slipfork owners`, not that it stays writable.
