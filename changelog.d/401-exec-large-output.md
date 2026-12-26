### Fixed

- `exec` delivers large output instead of losing it: a command that writes a lot returns its output and exit code, rather than printing nothing and failing with `streaming control frame exceeds 1 MiB`.
