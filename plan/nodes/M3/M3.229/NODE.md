---
id: M3.229
title: "M3.227 follow-ups"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths:
  - crates/slipfork/src/daemon/lifecycle/retire.rs
  - crates/slipfork/src/daemon/lifecycle/down.rs
  - crates/slipfork/src/daemon/lifecycle/up/adopt.rs
  - crates/slipfork/tests/dead_root_retire.rs
  - crates/slipfork/tests/dead_root_btrfs.rs
  - crates/slipfork/tests/critical_oneoff_live.rs
  - crates/slipfork/tests/logs_colour_live.rs
  - crates/slipfork/tests/support/dead_root.rs
  - "crates/slipfork/tests/status_surface*.rs"
  - crates/slipfork/tests/support/status_surface.rs
  - "crates/slipfork-ingress/tests/critical_ingress.rs"
  - docs/cli.md
  - docs/troubleshooting.md
  - "specs/03-under-the-hood.md"
  - Makefile
attempts: 1
max_attempts: 4
escalation: none
created: "2026-12-02T21:55"
updated: "2026-12-03T14:30"
---

# Problem

Non-blocking findings from the final M3.227 Triad round, deferred so M3.227 could close. None loses or wrongly destroys data, and none gives a wrong exit code or a doc that claims something the binary does not do.

- retire.rs world_of: the invalid-world error prints the WorldName::parse Display, which already carries its own next: line, then appends a second next: (UX MAJOR). Print only the cause line, then one next:.
- down.rs settle_detached: a gone fork row is deleted without drop_world, which can orphan its worlds/<fork> subvolume (arch, pre-existing). Route the gone-fork case through the fork drop path; down must never destroy data.
- tests/support/dead_root.rs:36: a test helper reads SLIPFORK_TEST_ROOT through std::env::var_os (arch, style only). Pass the base in from each test.
- tests/status_surface.rs is 1546 LOC, over the 500-line limit. Already that size at HEAD, so not a regression. Split it by surface.
- dead_root_btrfs.rs is ignored by plain cargo test (feature live), so the Btrfs journey runs only through make live-test. Confirm the live harness runs it at every release gate.

# Acceptance

- The invalid-world message carries exactly one next: line, and a unit test asserts it.
- A gone fork row cannot orphan worlds/<fork>: a test shows its subvolume is destroyed by the fork drop path, and down never destroys it.
- support/dead_root.rs takes its base as an argument; no test helper reads the environment.
- status_surface.rs is split so every file is under 500 LOC; wc -l proves it.
- make check and make docs-check are green, and make live-test includes slipfork/dead_root_btrfs.

# Deviation

Item 2 keeps the fork row and its data, names `slipfork drop <fork>`, and removes the row only when the fork's store is wholly absent. `down` does not call the drop path: a `down` that deleted a fork's subvolume would destroy data on a verb that promises to keep it. The drop path destroys the subvolume. `a_gone_fork_keeps_its_subvolume_through_down_and_drop_destroys_it` in `dead_root_btrfs.rs` asserts this; it is compiled here and runs under `make live-test` on a Btrfs mount (not executed in this attempt).
