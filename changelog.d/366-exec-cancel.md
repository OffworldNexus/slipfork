### Fixed

- `exec` cancels its command when the client is killed or interrupted before the command ends: the command and every process still descended from it are killed inside the world within a few seconds, even when the command writes nothing or moves into its own session; one that detached before the cancel may survive. The service and the world keep running. A command that ends normally, including one that started a background process, is unchanged.
