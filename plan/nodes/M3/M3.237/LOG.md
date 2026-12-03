# Log M3.237

## 2026-12-03T11:01 [lead]

created (task) M3.234 Triad follow-ups: one-off door wire ownership, control-socket helper, one_off_for struct, one-off liveness flag

## 2026-12-03T16:23 [lead]

status ready -> active

## 2026-12-03T16:23 [lead]

attempt 1/3 started

## 2026-12-03T16:23 [lead]

base 018acc370747b55e8043636dd1d4db30476f3567

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): ansi_split_bar_halves_measure_as_one_24_cell_run test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 138.38s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_btrfs_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.19s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/fork_flat_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.54s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_oci_live.rs test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.57s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_dockerfile_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 212.20s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_pod_runtime.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.24s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_snapshot_graph.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.79s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/pod_control_lab.rs test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.63s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/pod_run_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.54s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_world_journey.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 66.92s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_heads_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.00s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_fork_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 149.34s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_registry_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/logs_colour_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.24s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/logs_last_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.67s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/uv_dev_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 24.66s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/world_env_live.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/image_rpc/main.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.84s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/dead_root_btrfs.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.25s

## 2026-12-03T16:52 [lead]

live gate (do_vm.py test, 20 suites): tests/critical_oneoff_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.48s

## 2026-12-03T16:52 [lead]

live gate: sync 0; do_vm.py test 0 (/var/tmp/m3237-test.log); unit active after test. Liveness rule: pure PodPurpose decision (unit table); the one-off path never marks the world live. Triad: not run for this node (mechanical moves + the new door round-trip test); the review-arch items it names are this node's findings.

## 2026-12-03T16:52 [lead]

status active -> review

## 2026-12-03T16:52 [lead]

status review -> done

## 2026-12-03T16:59 [implementer]

Attempt 2 Triad fix pass (no commits): stop errors in `discard_one_off` restored to the original daemon texts (`send stop for`, `read stop answer for`, unexpected-frame, Stopped included); the >=100-byte one-off socket refusal removed, bind/connect errors as before; the round-trip test renamed `the_one_off_codec_round_trips_over_a_real_socket` and documented as a wire-codec test only (the supervisor door is covered live by `critical_oneoff_live.rs`); one comment line in `runtime/resources.rs` on the S3 direct mark.

Liveness limit, stated exactly: decision covered by unit table (`pod_marks_world_live`, `only_a_declared_graph_pod_marks_the_world_live`); start_pod wiring and empty-world teardown not covered by a lab test (M3.241).

Gates: fmt --check rc=0; clippy --workspace -D warnings rc=0; cargo test -p slipfork-world -p slipfork rc=0; make check rc=0 (/var/tmp/m3237-make-check3.log); critical_guard rc=0; check_docs_honesty rc=0. Droplet not run (lead gate).

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_status_live.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 141.02s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_btrfs_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.56s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/fork_flat_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_oci_live.rs test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.69s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_dockerfile_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 212.03s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_pod_runtime.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.47s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_snapshot_graph.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.75s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/pod_control_lab.rs test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.63s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/pod_run_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.70s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_world_journey.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 69.64s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_heads_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.93s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_fork_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 150.23s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_registry_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.74s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/logs_colour_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.24s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/logs_last_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.80s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/uv_dev_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 23.32s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/world_env_live.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/image_rpc/main.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.75s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/dead_root_btrfs.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.30s

## 2026-12-03T17:13 [lead]

final live gate (20 suites): tests/critical_oneoff_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.48s

## 2026-12-03T17:13 [lead]

final live gate on the fixed tree: sync 0; do_vm.py test 0 (/var/tmp/m3237-test.log); unit active after test. make check exit 0 on the same tree (/var/tmp/m3237-make-check3.log). Triad: arch pass (minor fixed); tests blockers fixed (the door test is a wire-codec test; the live door is critical_oneoff_live); UX blockers fixed (discard texts restored, socket refusal removed). Open: empty-world lab proof and start_pod wiring test -> M3.241.

## 2026-12-03T17:13 [lead]

status done -> review

## 2026-12-03T17:13 [lead]

status review -> done
