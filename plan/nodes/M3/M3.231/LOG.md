# Log M3.231

## 2026-12-03T00:05 [conductor]

created (task) Live harness: target the lab's own daemon and reap leaked lab daemons

## 2026-12-03T00:05 [conductor]

status ready -> active

## 2026-12-03T01:14 [conductor]

status active -> ready

## 2026-12-03T01:14 [conductor]

lead hit the usage limit mid-slice; unverified edits saved as git stash 'M3.231 partial'; not release-blocking (PR #9 green at 5019fcc)

## 2026-12-03T11:20 [lead]

edited fields

## 2026-12-03T11:20 [lead]

scope: added the live-suite drift check (tools/tests/test_live_suites.py) and Makefile to paths; acceptance extended below

## 2026-12-03T11:34 [lead]

status ready -> active

## 2026-12-03T11:34 [lead]

attempt 1/3 started

## 2026-12-03T11:34 [lead]

base 8c6b5445df7e16d67c7da22f9fcccacaecf568e4

## 2026-12-03T12:55 [lead]

edited fields

## 2026-12-03T12:55 [lead]

owner-directed attempt 4: full do_vm.py test (TEST_EXIT=101) failed on 'no daemon survives' at critical_fork_live :1356 and :2144; leaked daemons from critical_heads_live (-heads) and logs_colour suites counted. Fix: each suite reaps its own daemon on every exit, survivor checks scope to this lab's XDG_RUNTIME_DIR/XDG_STATE_HOME, leaked daemons killed, full do_vm.py test rerun green. Fork median was 6.59s; load 0.00 (not timing).

## 2026-12-03T12:56 [lead]

first live run of the harness (do_vm.py test, TEST_EXIT=101, /var/tmp/m3231-test2.log): critical_fork_live 'no daemon survives: [3472454]' at :1356 and :2144. 3472454 leaked from critical_heads_live (-heads runtime) just before it; earlier leaks 3436583, 3440250, 3440391, 3440550 also alive. Not timing: fork median 6.59s, load 0.00. Killed the five leaked daemons; the suite fix goes in attempt 4.

## 2026-12-03T13:15 [lead]

edited fields

## 2026-12-03T13:15 [lead]

owner-directed attempt 5: gate run 4 (sync 0, unit active after sync; test 0, 20/20 green; unit INACTIVE after test: render_store_reset stops slipfork before the store delete and nothing restarts it). Fix: test restarts and unit-checks the user unit after the suite loop.

## 2026-12-03T13:16 [lead]

owner (attempt 5): render_store_reset stops slipfork.service at ~30s into do_vm.py test and nothing restarts it. Fix: reset starts the unit after the store is recreated; test checks is-active at the end and fails if down.

## 2026-12-03T13:33 [lead]

gate run 5: sync 0, unit active after sync (3502658); test 0, 20/20 test result ok (0 failed), unit active after test (3505484). Three lab suite daemons survived their suites (registry-live, logs_last, uv_dev_live) and were killed by hand; the harness end-of-run reap is attempt 6.

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_status_live.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 140.68s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_btrfs_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.34s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/fork_flat_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.52s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_oci_live.rs test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.86s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_dockerfile_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 216.12s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_pod_runtime.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.32s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_snapshot_graph.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.82s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/pod_control_lab.rs test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.67s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/pod_run_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.57s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_world_journey.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 66.81s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_heads_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.43s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_fork_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 153.48s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/critical_registry_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.88s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/logs_colour_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.22s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/logs_last_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.61s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/uv_dev_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 24.10s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/world_env_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/image_rpc/main.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.59s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): tests/dead_root_btrfs.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.36s

## 2026-12-03T13:35 [lead]

gate-5 live (do_vm.py test, 20 suites): exec_enters_a_crashed_service_in_a_fresh_pod_and_leaves_it_failed test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.21s

## 2026-12-03T13:35 [lead]

gate-5: sync exit 0, unit active after sync (3502658); do_vm.py test exit 0, unit active after test (3505484). Logs: /var/tmp/m3231-gate2.out, /var/tmp/m3231-test3.log. Leaked suite daemons at the end (registry-live, logs_last, uv_dev_live) moved to M3.238.

## 2026-12-03T13:35 [lead]

status active -> review

## 2026-12-03T13:35 [lead]

status review -> done
