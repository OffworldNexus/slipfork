### Added

- `slipfork auth [endpoint-url]` pairs this machine with an OSPP v1 endpoint: it prints the pair URL to open, waits up to 120 seconds for approval, and saves `<state_dir>/ospp.json` with mode `0600`. `--ospp-endpoint` and `--json` are supported. A URL that differs from the saved record is refused before any connection.
