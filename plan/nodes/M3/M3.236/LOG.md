# Log M3.236

## 2026-12-03T02:39 [unknown]

created (task) M3.233 gate follow-ups: env concurrency, LOC splits, weak tests, stale-daemon UX, pnpm audit

## 2026-12-03T12:56 [lead]

edited fields

## 2026-12-03T12:56 [lead]

paths set (were empty); pnpm/npm/yarn/bun item closed by pointing at M3.239

## 2026-12-03T14:30 [lead]

status ready -> active

## 2026-12-03T14:30 [lead]

attempt 1/3 started

## 2026-12-03T14:30 [lead]

base 31c04a5df672600ffdb7d7a5cf7edbdfe2fecfd7

## 2026-12-03T14:37 [lead]

implementer stopped at attempt 1 with clippy red (unused std::fs in up/mod.rs) and verification not run; continued in the same session with the full verification and wc -l list.

## 2026-12-03T14:52 [unknown]

attempt 1 disposition. FIXED: (1) ensure_env EEXIST: create-race adoption already in base 575d61e; ensure_world_env now returns the original create error when the probe fails (no unwrap_or). Test concurrent_ensure_env_adopts_one_subvolume (live). (2) fork env+pod probes: unwrap_or(false) replaced by is_live_subvolume (NotFound=absent, other errors propagate); env probes run before the fork env dir exists. Test a_fork_fails_closed_when_an_env_probe_errors (live; self-referential symlink gives ELOOP). (3) plain-file leftover: destroy_if_present used remove_dir_all, which refuses a regular file, so the leftover could never be replaced; now remove_file. Test a_plain_file_leftover_is_replaced_by_a_subvolume (live). (4) world_env_live RunGuard deletes through the engine on drop (covers the three live tests).

## 2026-12-03T14:52 [unknown]

FIXED (cont): (5) engine.rs 472 LOC: env code to engine/envs.rs, checkout strip to engine/strip.rs, teardown.rs. (6) boot.rs 487 LOC: UV_POD_ENV, UV_PROJECT_VENV, uv_interpreter_mismatch, strip_ansi moved to boot/uv.rs; boot/tests.rs asserts the literal pairs (mutation of the constant fails the test). (7) up/mod.rs 452 LOC: is_idle -> up/idle.rs IdleGate struct; HOST_BOOT_STEM and boot_log_dir -> up/boot_log.rs; new boot_log::open drives the real stale-removal and host-log path; tests -> up/tests.rs. (8) lease.rs 496 LOC: uv workspace pyproject.toml digest enters the head (spec_head); test a_workspace_manifest_outside_the_image_context_moves_the_head. (9) steps.rs: visible_tail drops uv hint rows from the generic failure body; test an_unindented_error_after_a_hint_block_keeps_its_cause. (10) stale-daemon remedy names slipfork down first, kill pid as fallback, pkill scoped to USER. (11) shebang remedy no longer hardcodes python:3.14-slim. (12) supervisor.log strings -> host.boot.log (daemon/boot.rs, ui/report/failure.rs). (13) docs/cli.md, specs/02-cli-ux.md: python:3.14-slim; README:76 names the world venv. (14) slipfork logs excludes host.boot from service capture ids. (15) critical_world_journey: after first up, envs/good/app/bin/python exists and checkout .venv is absent.

## 2026-12-03T14:52 [unknown]

FIXED (cont): (16) StampStore::distrust test (stamp.rs) and the StampStore gating; (17) critical_world_journey venv assertion added (live).

## 2026-12-03T14:52 [unknown]

FAIL-BEFORE/PASS-AFTER (non-live, real mutation, source restored and cmp-verified): stamp distrust removed -> a_matching_stamp_over_a_broken_env FAILS; manifest head removed -> a_workspace_manifest_outside FAILS; stale supervisor.log removal removed -> boot_log_never_lands FAILS; no_cache ignored -> no_cache_never_idles FAILS; uv pod env constant drifted -> table_matches_the_declared FAILS (the pre-fix assertion compared the constant to itself, so it passed under the same drift; before-state per code reading); hint rows kept in body -> an_unindented_error_after FAILS. All pass on the fixed tree. LIVE (world_env_live x4, critical_world_journey venv assertion) fail-before/pass-after NOT RUN HERE: this host has no Btrfs mount and no loop device (XFS home, losetup ENOENT). Lead's droplet live gate must record before/after for these.

## 2026-12-03T14:52 [unknown]

DEFERRED with reason: (a) strip_ansi -> console::strip_ansi_codes: slipfork-forkfile is a pure compiler crate with no terminal dependency; the 12-line strip stays until an owner decides the dependency. (b) setup_envs_ready deleted-env test: needs a full HostEnv, WorldHeads and a compiled Forkfile fixture; not built this attempt. The Idle decision with envs_ready=false is covered by the IdleGate unit test. (c) env_stale_stamps (runtime/pods.rs) test: needs a constructed WorldRuntime; the contract is covered at StampStore::distrust. (d) critical_cli_surface:556 socket flake: daemon/client/mod.rs already retries NotFound and ConnectionRefused for 20s, so the finding's cause does not match the code; needs reproduction under load, no change made. (e) critical_fork_live timing bound and leaked lab daemons: droplet-load items owned by the M3.231 harness and the quiet-droplet measurement; not touched here. (f) pnpm/npm/yarn/bun: closed by pointing at M3.239, no work here. (g) stale-daemon handover: M3.235.

## 2026-12-03T14:52 [unknown]

OPEN RISK for the owner: a pyproject-only edit now moves the head (lease), so up reconciles; but the uv install step's stamp still hashes uv.lock only (SetupNode patterns), so the setup may not re-run. Fixing that changes patterns, which crates/slipfork-forkfile/tests/critical_forkfile.rs pins; that file is outside M3.236 paths, so it needs its own authorization.

## 2026-12-03T14:56 [lead]

stale gate stopped before the droplet sync (local make check passed: 65 ok). One final gate runs after the fix pass.

## 2026-12-03T15:07 [unknown]

ATTEMPT 2 consolidated Triad fix pass (same tree, edits held until MAKE_CHECK_EXIT=0 in gate.out). TESTS: T1 world_env_live RunGuard unlinks the self-referential symlink before drop_world, reports every drop/unlink/remove failure with its path to stderr, and panics on a clean run that leaked. The fork test registers the symlink with the guard. T2 uv_envs_ready: new test a_deleted_uv_env_under_a_matching_head_is_not_ready (rootfs.rs, tempdir StoreLayout); setup_envs_ready: new wrapper test a_deleted_env_under_a_matching_head_is_not_ready (up/plan.rs, real HostEnv/WorldHeads/Forkfile on disk). The setup_envs_ready deferral from attempt 1 is withdrawn. T3 capture_ids: NON_SERVICE_CAPTURES = host.boot, supervisor, slirp4netns excluded; test capture_ids_lists_only_service_captures seeds all four plus boot.log and asserts [boot]. T6 identity pid-branch asserts next starts with 'next: run slipfork down' in both pid-branch tests. T8 journey: host .venv sentinel (dir + pyvenv.cfg) recorded before up; ino/dev compared after up (live; compile-checked here).

## 2026-12-03T15:07 [unknown]

ARCH: A1 envs.rs ensure_world_env checks presence with symlink_metadata (new entry_present: only NotFound is absent; other errors propagate). A2 a probe failure after a failed create is kept as context in the returned error (both causes in the message). A3 lease head: spec_head returns Result; only NotFound reads the uv manifest as absent; other errors fail with code lease-head; new test an_unreadable_workspace_manifest_fails_the_head. A4 spec_head moved to crates/slipfork/src/daemon/lease/head.rs; lease.rs 470, head.rs 78. A5 DEFERRED: snapshot/store/mod.rs:188, snapshot/slot.rs:152, resources/pg/template.rs:276 are outside M3.236 paths (not in the node's paths list); unwrap_or(false) left in place there, owner to take. UX: U1 visible_tail strips terminal escapes from kept lines (crate::ui::strip); test a_kept_error_line_loses_its_escapes. U2 remedy now: run slipfork down if worlds are up; otherwise kill <pid> (the stale daemon); then run slipfork up. U3 world/up.rs:151 comment now names host.boot.log.

## 2026-12-03T15:07 [unknown]

FAIL-BEFORE / PASS-AFTER (non-live, real mutation, source restored and cmp-verified): capture filter removed -> capture_ids_lists FAILS, left [boot, host.boot, slirp4netns, supervisor] vs right [boot]; visible_tail strip removed -> a_kept_error_line_loses_its_escapes FAILS; manifest read error swallowed -> an_unreadable_workspace_manifest_fails_the_head FAILS (mutation via a never-taken guard arm); uv_envs_ready forced true -> a_deleted_uv_env_under_a_matching_head FAILS; setup_envs_ready forced true -> a_deleted_env_under_a_matching_head FAILS. Attempt-1 mutations (distrust, manifest head, stale log removal, no_cache, pod env constant, hint rows) still fail as recorded in attempt 1. LIVE (world_env_live x4 incl. the probe-error fork and plain-file leftover, critical_world_journey .venv inode check): before/after NOT RUN HERE (no Btrfs mount, no loop device); lead's live gate records them. Both were compile-checked with the live features.

## 2026-12-03T15:07 [unknown]

PARTIAL: the pyproject-only edit moves the lease head (A3 path, test a_workspace_manifest_outside_the_image_context_moves_the_head) but the uv install step's own stamp still covers uv.lock only, so a pyproject-only edit does NOT rebuild the uv venv. Closing it needs the planner stamp to include pyproject.toml, which crates/slipfork-forkfile/tests/critical_forkfile.rs pins (outside M3.236 paths). Owner: M3.240. NOT closed as FIXED here.

## 2026-12-03T15:07 [unknown]

DEFERRAL WORDING: critical_cli_surface:556 socket flake: not reproduced; the 20 s NotFound retry budget in daemon/client/mod.rs was exhausted under load. No change made; needs a reproduction under load.

## 2026-12-03T15:07 [unknown]

GATE RECORD (final tree, after all edits): cargo fmt --check rc=0; clippy --workspace --all-targets -D warnings rc=0; cargo test -p slipfork-world -p slipfork-forkfile -p slipfork rc=0 (632 passed, 0 failed, 1 ignored); live-feature --no-run rc=0; guard.py rc=0; critical_guard.py --base 31c04a5 --node M3.236 rc=0; tools/check_docs_honesty.py rc=0; make check rc=0 (758 Rust tests passed, 0 failed). The live Btrfs tests and the droplet run are the lead's live gate and were NOT run here.

## 2026-12-03T15:18 [lead]

final gate (sync 0): do_vm.py test TEST_EXIT=101, critical_world_journey world_up_restart_down_journey: the new venv assertion (critical_world_journey.rs:1286, M3.236's T8) failed after up; reproduced alone on the droplet (/var/tmp/m3236-journey.log). The assertion is M3.236's, added without a live run; the implementer is diagnosing it (symlink/dangling bin/python vs a missing env dir). The 19 other suites before it are green in /var/tmp/m3229-test.log; the run is not counted as passing.

## 2026-12-03T15:19 [lead]

edited fields

## 2026-12-03T15:19 [lead]

owner: the pyproject.toml stamp gap is a correctness bug in this node (not a deferral): stamp key includes pyproject.toml and workspace member manifests; a lab test edits only pyproject.toml and sees it installed after up. M3.240 absorbed into M3.236. Paths extended with critical_forkfile.rs.

## 2026-12-03T15:27 [unknown]

LIVE FAILURE (droplet, world_up_restart_down_journey alone, 3.2 s), critical_world_journey.rs:1286. Diagnosis: my M3.236 check asserted world_env/bin/python is_file(). uv links bin/python to the interpreter inside the image, which exists only in the pod, so on the host the link dangles and is_file() is false although the venv is correct. The message printed the env directory path, not which entry was missing, so the droplet log cannot show whether the directory itself existed. The fixture (journey project()) always writes pyproject.toml and uv.lock, so the first up must create the world venv. Fix: the store path is derived only from StoreLayout::at(store_root).world_env(world 'good', 'app'); the check now probes entries with symlink_metadata: the env directory must be a directory, bin/python must exist as a link or file (not followed), and pyvenv.cfg (uv's regular-file marker) must be a regular file. The failure message names the entry that is missing and includes the up stderr. The checkout .venv inode/dev check is unchanged. If the env directory is absent after up, the new message names it with the up stderr; the assertion is not weakened. Not verified live here (no droplet run by me).

## 2026-12-03T15:27 [unknown]

PARTIAL -> FIXED (correctness, owner directive): the uv install stamp now hashes the workspace pyproject.toml beside the lockfile (crates/slipfork-forkfile/src/boot/inputs.rs stamp_inputs, shared by the planner and SetupNode::is_current). patterns stay as declared, so crates/slipfork-forkfile/tests/critical_forkfile.rs (pinned, outside the paths) is untouched. A missing manifest hashes as absent; a missing declared pattern still never current. Head-level test kept (lease a_workspace_manifest_outside_the_image_context_moves_the_head, a_uv_lock_edit..., an_unreadable_workspace_manifest_fails_the_head). Unit test a_pyproject_edit_stales_the_uv_install_stamp (real disk, boot_plan): before fix (uv term removed by mutation) it FAILS at the stale assertion; after fix it PASSES. Live lab test pyproject_only_edit_reinstalls_the_pod_env (critical_world_journey.rs, real uv, real pods, registry egress): up, then a pyproject-only edit adding six, then up; asserts six is absent before and present after in the world venv. BEFORE (live, old stamp): the second up skips uv sync and six stays absent, so the test fails by construction; AFTER: expected pass. The before/after live run is for the droplet and is NOT run here. Procedure for the owner: temporarily make inputs.rs tool==Some(uv) false, run the test alone, restore, run again.

## 2026-12-03T15:27 [unknown]

M3.240 pointer retired by this change: the pyproject-only rebuild is fixed here, so M3.240 is not needed for the stamp; M3.240 is still the right home only if the droplet run shows otherwise.

## 2026-12-03T15:27 [unknown]

GATE (local, after attempt-3 edits): make check rc=0 (759 Rust tests passed, 0 failed); cargo fmt --check rc=0; clippy -D warnings rc=0; journey --no-run (features live) rc=0; check_docs_honesty rc=0; guard rc=0; critical_guard --base 31c04a5 --node M3.236 rc=0. Droplet: journey script /var/tmp/m3236-journey.sh (mirrors tools/do_vm.py suite_command env; runs world_up_restart_down_journey and pyproject_only_edit_reinstalls_the_pod_env alone, serial); the lead runs it; not run here.

## 2026-12-03T15:30 [lead]

journey run (droplet, alone, synced tree): world_up_restart_down_journey PASS (27.69 s) after the venv check fix; pyproject_only_edit_reinstalls_the_pod_env FAIL: uv sync installed six, then up refused 'the checkout changed while the world was booting' because uv rewrote uv.lock during the boot (the head guard counts the step's own write). Fix in progress: the step's own lock write must not trip the guard; outside edits still refuse. Log: /var/tmp/m3236-journey3.log.

## 2026-12-03T16:07 [unknown]

DROPLET journey3 (/var/tmp/m3236-journey3.log): world_up_restart_down_journey PASSES (27.7 s). pyproject_only_edit_reinstalls_the_pod_env FAILS BEFORE THE FIX: the pod's uv sync installed six, then up refused with checkout-drift 'the checkout changed while the world was booting'. Cause: uv sync rewrote uv.lock (fixture lock stale after a pyproject-only dependency add); uv.lock feeds the head through the image context and the setup stamp, so the publish guard saw drift from the step's own write.

## 2026-12-03T16:07 [unknown]

FIX (mechanism): crates/slipfork/src/daemon/lease/refresh.rs. The uv step (world/runtime/steps.rs) snapshots the head spec and every checkout file digest before uv sync and after it succeeds (.slipfork excluded). It records {pre, post} heads only when the tree diff is exactly uv.lock files and nothing else (any other path, including pyproject.toml, Forkfile, app code, makes the record clear). The boot adopts the current head (daemon/boot.rs checkout_matches, used by publish and keep_serving) only when the planned head == pre and the current head == post; the planned lease then takes the post head (spec, world_epoch, derived head). Any other move refuses with the same checkout-drift message. boot_log::open clears any refresh record at each boot start. The pyproject stamp fix (boot/inputs.rs stamp_inputs) is unchanged and the pinned critical_forkfile test is untouched.

## 2026-12-03T16:07 [unknown]

TESTS: unit, real disk, no mocks: refresh::tests::a_lock_only_write_is_the_only_refreshable_change (lock-only rewrite earns a refresh; lock + manifest edit earns none) and refresh::tests::an_edit_before_or_after_the_step_refuses_the_adoption (accept only exact pre->post; edit before, after, or cleared refuses). Mutations (restored, cmp-verified): accept always true -> an_edit_before_or_after FAILS; record absorbs any change -> a_lock_only FAILS. Live: pyproject_only_edit_reinstalls_the_pod_env (second up must succeed with no checkout-drift and six must be installed); the droplet run is the lead's; before = journey3 failure above.

## 2026-12-03T16:07 [unknown]

PATH EXCEPTION (flag): crates/slipfork/src/daemon/mod.rs changed one line, 'mod lease;' -> 'pub(crate) mod lease;', because the world runtime (steps.rs) must reach the refresh record and daemon/mod.rs is not in M3.236 paths. Revert it if the owner prefers a different route.

## 2026-12-03T16:07 [unknown]

RESIDUALS: (a) the tree snapshot walks the whole checkout (excluding .slipfork) twice per uv step; large trees (node_modules) cost time at each uv step. (b) A non-uv write by another step into the checkout during the uv sync window makes the diff non-lock, so the boot refuses (safe direction). (c) The uv setup stamp recorded at boot holds the pre-step digest, so the next boot runs uv sync once more (idempotent) before the head settles to Idle.

## 2026-12-03T16:07 [unknown]

GATE (final, after the refresh change): make check rc=0 (log /var/tmp/m3236-make-final.log; 761 Rust tests passed, 0 failed); cargo fmt --check rc=0; test (3 crates) rc=0 (635 passed); live-feature --no-run rc=0; journey --no-run rc=0; tools/check_docs_honesty.py rc=0; tools/guard.py rc=0; tools/critical_guard.py --base 31c04a5 --node M3.236 rc=0. Droplet script: /var/tmp/m3236-journey.sh (runs world_up_restart_down_journey and pyproject_only_edit_reinstalls_the_pod_env alone, serial; not run here).

## 2026-12-03T16:07 [lead]

edited fields

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): live_boots_once_paints_the_panel_reconciles_orphans_and_replays_logs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 140.92s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): btrfs_lifecycle test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.59s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/fork_flat_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.77s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): native_oci_pull_lifecycle test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.82s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/critical_dockerfile_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 216.72s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/critical_pod_runtime.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.96s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/critical_snapshot_graph.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.77s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/pod_control_lab.rs test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.68s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/pod_run_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.56s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/critical_world_journey.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 70.66s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/critical_heads_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.88s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/critical_fork_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 150.07s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/critical_registry_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.07s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): child_colour_reaches_a_real_terminal_and_every_other_viewer_is_escape_free test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.33s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/logs_last_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.82s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/uv_dev_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 24.73s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/world_env_live.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/image_rpc/main.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.69s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/dead_root_btrfs.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.41s

## 2026-12-03T16:21 [lead]

final live gate (do_vm.py test, 20 suites, synced tree): tests/critical_oneoff_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.33s

## 2026-12-03T16:21 [lead]

final live gate: do_vm.py test TEST_EXIT=0 (/var/tmp/m3236-test-final.log); unit active after test (/var/tmp/m3236-unit-final.log). Journey alone on the droplet (/var/tmp/m3236-journey4.log): world_up_restart_down_journey ok (25.56 s), pyproject_only_edit_reinstalls_the_pod_env ok (3.41 s). make check rc 0 on the final tree: /var/tmp/m3236-make-final.log (761 Rust tests). Node LOG disposition table: see the earlier entries; the pyproject stamp gap is FIXED here (M3.240 absorbed).

## 2026-12-03T16:23 [lead]

make check rc 0 on the final tree (/var/tmp/m3236-make-final2.log, 65 ok). Triad: arch pass (minors fixed); tests blockers fixed (RunGuard unlink order, deleted-env tests, capture ids test, uv.lock/stamp correctness); UX MAJOR fixed (ANSI strip in the failure body). Deferred: A5 (three unwrap_or(false) sites outside paths) and the critical_cli_surface flake (not reproduced).

## 2026-12-03T16:23 [lead]

status active -> review

## 2026-12-03T16:23 [lead]

status review -> done
