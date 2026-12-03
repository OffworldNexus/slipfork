# Log M3.238

## 2026-12-03T11:42 [lead]

created (task) M3.231 Triad follow-ups: daemon_pid pure-helper test with real processes, do_vm.py and test_do_vm.py under 500 LOC

## 2026-12-03T16:53 [lead]

added from M3.237 arch: crates/slipfork/src/daemon/lifecycle/core.rs is 510 LOC (pre-existing, over the 500 cap): split a cohesive submodule.

## 2026-12-03T17:13 [lead]

status ready -> active

## 2026-12-03T17:13 [lead]

attempt 1/3 started

## 2026-12-03T17:13 [lead]

base 98cb677ea55fab4b4e7c844555598b7662215ee0

## 2026-12-03T17:21 [lead]

attempt 1 implementer ran out of steps with the split uncompiled and tests broken. Split into two fresh attempt-2 implementers: Python harness (tools/**) and Rust test support (crates/slipfork/tests/**, core split). Scratch dir target/m3238-scratch in the repo target/ must be deleted by the lead (report; not rm'd by implementers).

## 2026-12-03T17:30 [lead]

edited fields

## 2026-12-03T17:30 [lead]

owner-approved split: critical_fork_live/status_live/registry_live (>500, pre-existing) and the SIGKILL/no-assert suites are filed as M3.242; this node's acceptance for those files is moved there. Paths extended for critical_registry_live and critical_status_live (guard).

## 2026-12-03T17:33 [implementer]

fakes replaced: FAKE_READY_EXIT and FAKE_READY_STDERR are gone; the up tests (5 sites) now copy one real shell probe from tools/tests/suites/ready_{identity_rejected,host_key_changed,cloud_init_timeout,not_yet}.sh into the fake VM state via Harness.ready_probe, and the fake ssh runs it with sh (no probe file keeps the old default: ready).

## 2026-12-03T17:33 [implementer]

fakes dropped: FAKE_UNIT_ACTIVE_TEST_EXIT and FAKE_UNIT_ACTIVE_TEST_STDERR removed from test_do_vm_test.py (the unit-inactive and both-failed cases); the same rendered USER_UNIT_ACTIVE_CHECK under real bash, with the not-active message, is already asserted by test_do_vm_units.py test_the_test_tail_requires_an_active_unit_and_names_the_next_step.

## 2026-12-03T17:33 [implementer]

reap: test_do_vm_reap.py tearDown was already complete (kill, wait, close proc.stdin); no edit needed. Harness: a suite failure keeps its own code (101) through the failed-run case that remains.

## 2026-12-03T17:33 [implementer]

verify (no commit, no cargo, no droplet): discover -s tools/tests rc=0, Ran 109 tests OK; do_vm.py --help rc=0; do_vm.py test --help rc=0; python -m do_vm --help from tools/ rc=0 (supported: tools/do_vm/__main__.py); test_live_suites rc=0 Ran 7 OK; make print-live-suites 20 lines; plan.py validate rc=0; guard.py rc=0 (1898 files); max file 426 lines (all under tools/do_vm.py tools/do_vm tools/tests <= 500).

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_status_live.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 134.12s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_btrfs_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.42s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/fork_flat_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.56s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_oci_live.rs test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.88s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_dockerfile_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 216.67s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_pod_runtime.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.48s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_snapshot_graph.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.73s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/pod_control_lab.rs test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.93s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/pod_run_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.85s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): changed_build_inputs_rebuild_and_restart_converges test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 66.37s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_heads_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.95s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_fork_live.rs test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 148.88s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_registry_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.03s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/logs_colour_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.47s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/logs_last_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.74s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/uv_dev_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 24.31s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/world_env_live.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.26s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/image_rpc/main.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.33s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/dead_root_btrfs.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.59s

## 2026-12-03T17:48 [lead]

final live gate (20 suites): tests/critical_oneoff_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s

## 2026-12-03T17:48 [lead]

final live gate: make check exit 0 (/var/tmp/m3238-make-check2.log); sync 0; do_vm.py test 0 (/var/tmp/m3238-test.log); unit active after the run; end-of-run reap printed no survivors; no lab daemons left (remaining: owner-flow gs world under /run/user/1000 and the user unit's daemon, outside lab scope).

## 2026-12-03T17:57 [implementer]

edited fields

## 2026-12-03T17:57 [implementer]

ATTEMPT 2 teardown table (Rust test support; every live suite stops its worlds then its own daemon, then asserts none left). Order everywhere: worlds down via CLI (socket-guarded) -> typed shutdown -> SIGTERM -> SIGKILL after 5s, lab-exact env (XDG_RUNTIME_DIR+XDG_STATE_HOME) via support/lab_daemons.rs or scope via support/daemon_reap.rs. Per file: critical_fork_live: Lab/ForkLab Drop down+drop -> StopOnDrop (asserts on clean exit); daemon_pid fixture SIGKILL->SIGTERM. critical_status_live: WorldGuard down -> LabEnv StopOnDrop (asserts). critical_heads_live: LabEnv StopOnDrop (now stops worlds first). critical_registry_live: Lab Drop -> StopOnDrop (worlds down, TERM/KILL). logs_last_live: Lab Drop down+drop_world -> StopOnDrop. logs_colour_live: Lab Drop down -> StopOnDrop. uv_dev_live: shared /dev/shm base runtime -> per-run private runtime dir (the reported leak); Run Drop down -> StopOnDrop. critical_oneoff_live + support/dead_root.rs Scratch: daemon_reap::reap(/dev/shm/<root>, state, data), asserts empty. critical_daemon: DaemonGuard SIGKILL -> LabDaemons exact stop (TERM/KILL) + assert; mem::forget removed. critical_cli_surface: daemon_reap::reap at both sites, asserts empty. critical_host_verbs: Lab Drop SIGKILL -> daemon_reap::reap, asserts. ansi_matrix: same. daemon_skew_live: Daemons Drop SIGKILL -> daemon_reap::reap_scope, asserts; SIGKILLs inside test bodies kept (they test SIGKILL exit semantics, not teardown). dead_root_btrfs/retire: include-only. Not run here (no Btrfs/crun on this host): live suites are compile-verified only; the droplet rerun is the lead's.

## 2026-12-03T17:57 [unknown]

M3.238 attempt 2 triad fix pass, python harness only: end-of-run reap names each leaked owner (runtime/state suffix) and fails the run on any leak; start reap names owners; survivor is one line with one next (tools/do_vm.py ssh -- ps -fp); FAKE_SLIPFORK replaced by argv-driven scripts (no env exit codes); subprocess spy removed; Fake/FAKE renamed to SCRIPT/script; cross-module helpers public, _q and _authorized_key_entries moved to shell.py, _seed_demo moved to demo.py; __main__.py deleted; test --help names LIVE_SUITES and the reap/slipfork.service gate; spec count 20. verify: unittest discover rc=1; test_live_suites rc=0; make print-live-suites=20; do_vm.py --help rc=0; test --help rc=0; plan validate rc=0; guard rc=0; Fake/FAKE_ hits=0; largest file:    425 tools/tests/do_vm_support.py

## 2026-12-03T17:58 [unknown]

M3.238 attempt 2 final verify after fixing one test assertion (owner label of the TERM-ignoring leak is runtime 5, not absent): unittest discover rc=0 (reap module rc=1); see the previous entry for the other gates.

## 2026-12-03T18:15 [lead]

make check: first run of the final tree exited 2 on one bun test (packages/opencode-slipfork contract.test.ts 'binary lookup > explicit option wins...' timed out at 5000 ms, ran 6068 ms; the Rust steps and 65 test results passed). Rerun alone: MAKE_CHECK_EXIT=0, 65 test result ok, JS 8 pass 0 fail (/var/tmp/m3238-make-check3.log). The timeout is a load flake in a test outside this node; recorded, not hidden.

## 2026-12-03T18:16 [lead]

status active -> review

## 2026-12-03T18:16 [lead]

status review -> done
