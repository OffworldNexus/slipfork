### Fixed

- `up` no longer refuses a Btrfs project over a store a ledger row recorded before anything proved it usable. A row that never went live, holds no data, and records the data-home store that no mount provides (absent, or not Btrfs) moves onto the store its mount derives on the next `up`, with one note line. A checkout that moved away from such a row is adopted by the same `up`. Any other store, and a row whose store holds data, still refuses with its `next:`, unchanged.
- A Btrfs mount made after the daemon started now decides the next request without a daemon restart.
- `doctor` from a folder off Btrfs shows `⚠ Ready, but not in this folder` (exit 0) when a writable Btrfs mount exists, and fails the Storage row when the project's store cannot be used, with the same cause and remedy as `up`. Every `--json` check entry now carries `warn`.
