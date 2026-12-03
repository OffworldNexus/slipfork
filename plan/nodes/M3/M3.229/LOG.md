# Log M3.229

## 2026-12-02T21:55 [lead]

created (task) M3.227 follow-ups

## 2026-12-03T11:50 [lead]

status ready -> active

## 2026-12-03T11:50 [lead]

attempt 1/3 started

## 2026-12-03T11:50 [lead]

base 8c6b5445df7e16d67c7da22f9fcccacaecf568e4

## 2026-12-03T12:01 [unknown]

edited fields

## 2026-12-03T12:01 [unknown]

attempt 2/3 fix pass: gone fork removed flag, drop <ROOT|FORK> docs, spec 03 line amended broken->stopped (binary already settles stopped; broken needs a convergence problem path, out of scope), Btrfs probe expects, scratch_base hoist, paths and Deviation note.

## 2026-12-03T13:50 [lead]

first live gate (do_vm.py test, TEST_EXIT=101, /var/tmp/m3229-test.log): dead_root_btrfs a_gone_fork_keeps_its_subvolume_through_down_and_drop_destroys_it (:198) and btrfs_journey_adopts_refuses_keeps_then_drops (:126) panicked: the fix pass's .expect() on is_subvolume_path turned NotFound (= destroyed) into a panic. Fix: NotFound means destroyed; other probe errors still fail.

## 2026-12-03T14:06 [lead]

edited fields

## 2026-12-03T14:06 [lead]

gate run 2 (TEST_EXIT=101): the 19 suites before critical_oneoff_live were green (20 result lines incl. dead_root_btrfs ok); critical_oneoff_live failed to COMPILE (E0432 dead_root::btrfs_base, removed by this node's support change). Fix: critical_oneoff_live reads the base in its own file; critical_oneoff_live.rs added to paths.

## 2026-12-03T14:06 [lead]

edited fields

## 2026-12-03T14:06 [lead]

scope: Makefile added to paths so make check compiles the live-gated targets (compile-only, no droplet); logs_colour_live.rs added for the pre-existing live clippy lint

## 2026-12-03T14:27 [lead]

edited fields

## 2026-12-03T14:27 [lead]

gate run 3: make check exit 2 on a flaky pipelined test in slipfork-ingress (critical_ingress keep_alive_serves_two_requests..., read helper drops bytes under load; passes 3/3 alone). Fix in the test helper; path added. Live gate run 3 (sync 0, do_vm.py test 0 with 20 suites, unit active after test) is valid for the product code, which this fix does not touch.

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_status_live.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 142.92s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_btrfs_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.37s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/fork_flat_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.84s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_oci_live.rs test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.89s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_dockerfile_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 219.43s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_pod_runtime.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.76s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_snapshot_graph.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.76s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/pod_control_lab.rs test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.74s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/pod_run_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.65s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_world_journey.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 69.51s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_heads_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.00s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_fork_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 140.06s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_registry_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.73s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): child_colour_reaches_a_real_terminal_and_every_other_viewer_is_escape_free test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.13s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/logs_last_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.70s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/uv_dev_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 25.52s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/world_env_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.36s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/image_rpc/main.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.92s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/dead_root_btrfs.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.69s

## 2026-12-03T14:27 [lead]

live gate (do_vm.py test, 20 suites, /var/tmp/m3229-test.log): tests/critical_oneoff_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s

## 2026-12-03T14:27 [lead]

live gate run 3: sync 0; do_vm.py test 0 (20 suites, cold store); unit active after test. Logs: /var/tmp/m3229-gate3.out, /var/tmp/m3229-test.log.

## 2026-12-03T14:30 [lead]

make check rc 0 after the critical_ingress fix (749 workspace tests, 0 failed; the helper now carries leftover bytes). Triad: arch pass with minors (spec 03 line 522 still says broken: noted, not in this commit); tests blockers fixed (probe NotFound semantics); UX blockers fixed (removed flag, drop docs). Deviation recorded in NODE: down keeps the row and data, the drop path destroys the subvolume.

## 2026-12-03T14:30 [lead]

status active -> review

## 2026-12-03T14:30 [lead]

status review -> done
