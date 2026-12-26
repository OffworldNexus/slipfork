### Fixed

- `slipfork logs -f` survives an `up` that reboots the world. It prints one `── world <name> is rebooting; reattaching ──` line, waits for the new boot, then reattaches: the new boot's rows appear once each, and services the reboot adds are shown.
- `slipfork logs -f` ends cleanly with `── world <name> stopped ──` when `down` stops the world, with exit `0` and no remedy.
- A reboot that fails no longer leaves `logs -f` hanging: it replays the failed boot's output, then names the world that did not come back up and the next step.
- `slipfork logs -f --json` stays one parseable object per line across a reattach.
