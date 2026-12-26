### Changed

- Piped `exec` (`--no-interactive`, or not attached to a terminal, with `--json` off) passes the child's stdout and stderr bytes through unchanged, each to its own stream: `\r`, escapes, empty lines, and a final line without a newline arrive as written, and stderr no longer goes to stdout. `--json` keeps its shape; a line that is not UTF-8 arrives as base64 `data`.
