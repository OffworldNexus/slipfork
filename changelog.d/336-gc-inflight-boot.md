### Fixed

- `slipfork gc` no longer clears an image node that an `up`, `restart` or `fork` has sealed but not yet leased. While a boot is in flight, `gc` skips the node sweep, names `a boot is in flight` in `nodes_skipped_reason`, and still deletes the gone-checkout worlds; run `slipfork gc` again once the boot ends.
