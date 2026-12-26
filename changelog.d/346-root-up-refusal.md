### Fixed

- `slipfork up` refuses to run under `sudo` (root with the invoking user's `SUDO_UID`). It exits non-zero with one `next:` line telling you to run `slipfork up` as your user, not with sudo, before it writes anything to the store or starts the daemon. A root-owned entry can no longer break every later `up`. A genuine root login is not refused.
