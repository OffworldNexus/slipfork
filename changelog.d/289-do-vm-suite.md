### Added

- `tools/do_vm.py suite [--repeat N] -- <cargo test args>` runs live suites on the lab VM in one command: one sync and one gate hold, `cargo test` as the `slipfork` suite user in the `do_vm.py test` environment, and lab daemons reaped at the end.
