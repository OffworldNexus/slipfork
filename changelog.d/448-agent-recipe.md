### Changed

- The OpenCode plugin's tool descriptions are shorter.
- A service added to the Forkfile during a session can be used by the plugin's tools, without restarting OpenCode.
- `slipfork_up` and `slipfork_restart` list each service's state.
- With one service, `slipfork_exec`, `slipfork_logs` and `slipfork_restart` take an optional `service` that defaults to it. The `service` parameter no longer shows `api` as an example service id.
