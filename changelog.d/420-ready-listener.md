### Fixed

- `up` and `restart` no longer report `✓ Ready` for a dev server that briefly binds its port at startup (Vite does): a request sent right after `✓ Ready` is served by the real server instead of `502 Bad Gateway`. A failed upstream connection is logged to the daemon log with its world and port.
