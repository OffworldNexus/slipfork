### Fixed

- `exec` returns as soon as its command ends, even when the command started a background process that still holds its output: the command's exit code comes back and the background process keeps running. Output the command wrote before it ended arrives in full; what the background process writes after the command ended is discarded.
