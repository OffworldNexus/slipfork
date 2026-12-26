### Changed

- The docs grade every backing service with one support level (Planned, Experimental, Supported or Battle-tested), each defined by the evidence that earns it. OSPP v1 is marked extremely experimental, with no production server yet and secrets still local to `slipfork up`.
- Troubleshooting points at `slipfork logs` and `slipfork status` for the cause of a failing service, instead of naming one cause per symptom.
- The CLI reference explains when `up` reports `up to date`, when it reboots the world, and when `restart` is the right verb. The index shows a working Forkfile with the values the app receives.
