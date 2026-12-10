### Fixed

- `slipfork` no longer occasionally fails with "the slipfork daemon exited (exit status: 0) before it answered" when a CLI upgrade replaces an idle daemon on a busy machine: the handover now waits until the old daemon has released its runtime lock before starting the new one (#272).
