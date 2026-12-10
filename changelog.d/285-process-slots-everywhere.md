### Changed

- Every out-of-process-slots failure prints the same friendly `error:` line with `next: slipfork doctor`, also for `run-once` setup and hook pods, `exec`, PTY `shell`, one-off `exec` pods and image builds. The raw OS error moves to the `-v` `runtime:` row, except for a world boot, which keeps the friendly line alone.
