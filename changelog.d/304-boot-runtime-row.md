### Changed

- A world boot that runs out of process slots shows the raw OS error on the `-v` `runtime:` row, like every other out-of-process-slots failure. Without `-v` and under `--json` nothing changes.
