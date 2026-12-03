# Log M3.239

## 2026-12-03T12:56 [conductor]

created (task) Node prequels: pods get a world-owned node_modules mounted over the checkout's

## 2026-12-03T18:16 [lead]

status ready -> active

## 2026-12-03T18:16 [lead]

attempt 1/3 started

## 2026-12-03T18:16 [lead]

base a49231421fc3ecdd869a3cb78ba1a15467784e3e

## 2026-12-03T18:28 [unknown]

M1 deviation: the node env suffix is `.node`, not `-node`: image ids allow `-`, so `app-node` (a real image id) would collide with image `app`'s node env. Image ids never contain `.`, so `<image>.node[.<lockdir>]` (with `/` written as `.`) cannot collide with a uv env. Pinned by boot::node tests.

## 2026-12-03T18:28 [unknown]

M1 deviation: the host mount point (`<checkout>/<lockdir>/node_modules`) is created by the per-user daemon process, which runs as the invoking user, not through a uid-mapped pod. It is created only when absent and is the only thing added to the checkout. Pods never write it: the overmount binds over it.

## 2026-12-03T18:48 [lead]

edited fields

## 2026-12-03T18:48 [lead]

live gate run 1: make check 0; sync 0; do_vm.py test TEST_EXIT=101 at node_modules_live: 'fail closed: pnpm is not on PATH'. The droplet has no node/npm/pnpm (sync does not provision toolchains). Fix: idempotent pinned toolchain provisioning in tools/do_vm (sync and provision), paths extended.

## 2026-12-03T18:49 [lead]

edited fields

## 2026-12-03T18:49 [lead]

CI: .github/workflows/ci.yml live job now pins Node 22.20.0 (actions/setup-node) and pnpm 12.25.1 (pnpm/action-setup), the same constants the droplet toolchain must use (tools/do_vm/config.py; implementer confirms). The live job runs make live-test, so node_modules_live runs in CI too.

## 2026-12-03T18:52 [unknown]

Toolchain pins (tools/do_vm/config.py is the one source): Node.js NODE_VERSION 22.20.0 from the official linux-x64 tarball, digest NODE_LINUX_X64_SHA256 (00bbd05e306ea68b6e13e17360d0e2f680b493ef95f2fea1c4296ff7437530bc, the node-v22.20.0-linux-x64.tar.xz line of nodejs.org SHASUMS256.txt); pnpm PNPM_VERSION 12.25.1, the same version as the test's packageManager pin. CI (.github/workflows/ci.yml) mirrors these two values and must change with them. The droplet installs both in provision and sync via render_toolchain.py, a no-op when both pins are present.

## 2026-12-03T19:08 [lead]

gate run 2 (droplet): make check 0; sync 0 (toolchain present); do_vm.py test TEST_EXIT=101 at node_modules_live.rs:236: host pnpm install failed: ERR_PNPM_IGNORED_BUILDS (pnpm 12.25.1 blocks dependency build scripts; esbuild). Fixture and tutorial front need pnpm 12's build allowance. Log: /var/tmp/m3239-test.log.

## 2026-12-03T19:10 [unknown]

pnpm 12.25.1 build allowance: a dependency's install script (esbuild under vite) runs only when pnpm-workspace.yaml says allowBuilds: {esbuild: true}. Probed with the pinned pnpm in scratch projects: allowBuilds in package.json (pnpm.allowBuilds) and onlyBuiltDependencies in package.json or pnpm-workspace.yaml still fail ERR_PNPM_IGNORED_BUILDS; only the pnpm-workspace.yaml allowBuilds map installs esbuild ("1 dependency was built"; esbuild binary runs). Fixture and tutorial use it. Follow-up: the node setup stamp hashes package.json (and the uv pyproject) but not pnpm-workspace.yaml, so an allowBuilds edit alone does not re-sync pods; file under M3.242 or a later node.

## 2026-12-03T19:15 [unknown]

Node stamp now hashes pnpm-workspace.yaml and .npmrc beside package.json and the lockfile (NODE_MANIFESTS in boot/node.rs), so an allowBuilds or registry edit alone stales the recorded install and the next up re-syncs the pods. Unit test an_edit_to_a_file_the_node_install_reads_stales_its_recorded_stamp covers create and edit of each file and an unrelated file staying current. make check on the final tree: CARGO_TARGET_DIR=/var/tmp/m3239-target make check, MAKE_CHECK_EXIT=0 (/var/tmp/m3239-make-check4.log). make check #3 was killed mid-run before this change (exit 143); its result is superseded.

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_status_live.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 137.91s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_btrfs_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.56s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/fork_flat_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.63s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_oci_live.rs test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.43s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_dockerfile_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 211.49s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_pod_runtime.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.35s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_snapshot_graph.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.70s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/pod_control_lab.rs test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.69s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/pod_run_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.52s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_world_journey.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 69.88s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_heads_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.96s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_fork_live.rs test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 135.89s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_registry_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.74s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/logs_colour_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 17.31s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/logs_last_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.90s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/uv_dev_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 25.75s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/node_modules_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 11.95s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/world_env_live.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.34s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/image_rpc/main.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.84s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/dead_root_btrfs.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.38s

## 2026-12-03T19:26 [lead]

final live gate (do_vm.py test): tests/critical_oneoff_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s

## 2026-12-03T19:26 [lead]

final live gate: sync 0; do_vm.py test 0 (/var/tmp/m3239-test2.log); unit active after the run. make check MAKE_CHECK_EXIT=0 on the same tree (/var/tmp/m3239-make-check4.log), per the owner's rule (no second run).

## 2026-12-03T19:28 [lead]

Triad: arch (2 MAJOR: lockdir env-name collision a/b vs a.b; node disk logic in rootfs.rs), tests (2 MAJOR: toolchain no-op test host-dependent; live journey lacks the delete-then-up and fork-then-up steps), UX (2 BLOCKER: tutorial pnpm 12 wording and order; 1 MAJOR node setup remedy; docs sentence count). One fix pass sent; droplet rerun after it, then commit.

## 2026-12-03T19:37 [unknown]

Triad fix pass, make check on the final tree: CARGO_TARGET_DIR=/var/tmp/m3239-target make check, MAKE_CHECK_EXIT=0 (/var/tmp/m3239-make-check5.log). Changes in this pass: node_env_name escapes % and . (a/b and a.b differ); node_env_ready and node_envs_ready moved to runtime/nodes.rs; a refused pnpm build (ERR_PNPM_IGNORED_BUILDS) gets NODE_BUILD_REMEDY via world/runtime/steps.rs, and world/up.rs failure_next joins the remedy and the slipfork logs -r pointer on one next: line; the live journey re-syncs a deleted node env and reuses the forked world's env without reinstall; NODE.md design line names <image>.node[.<lockdir>] per the M1 deviation.

## 2026-12-03T19:51 [lead]

edited fields

## 2026-12-03T19:51 [lead]

droplet rerun (after the fix pass): sync 0; do_vm.py test TEST_EXIT=101 at node_modules_live.rs:399: the new fork step failed: 'cannot switch .../.forks/feat to feat: fatal: not a git repository'. The fixture must be a git repo with a branch before fork (as the other fork tests do with lab.branch). Max attempts raised to 5 (owner-directed, fix passes).

## 2026-12-03T19:52 [lead]

fork fixture: the live test now git-inits the project and creates the fork branch before fork (as the other fork tests do). Test-only change: make check's live-feature clippy/compile of this file re-run clean (rc 0) on the final file; MAKE_CHECK_EXIT=0 from #5 covers the non-test tree.

## 2026-12-03T20:05 [lead]

droplet rerun 3: sync 0; test TEST_EXIT=101 at node_modules_live.rs:434: the fork passed its branch step, then the fork's control socket path exceeded AF_UNIX 108 bytes (/dev/shm/slipfork-runtime/nodemods-<pid>-<nanos>/...feat--nodemods/control.sock). Test scratch name too long; fix is a short runtime dir in the test.

## 2026-12-03T20:06 [unknown]

Test-only fix (no product change): the node live suite's private runtime dir is now nm-<pid> under XDG_RUNTIME_DIR, not nodemods-<pid>-<nanos>, and Run::new asserts the fork's control socket path (<runtime>/slipfork/pods/feat--nodemods/control.sock) is under the 108-byte AF_UNIX limit. The droplet failed the fork with that path over the limit. make check is not re-run: the edit touches only crates/slipfork/tests/node_modules_live.rs, which make check compiles with --no-run and never runs, and it passes the same clippy and --no-run gates here. MAKE_CHECK_EXIT=0 from make-check5 stands for the product tree.

## 2026-12-03T20:06 [lead]

socket path headroom (computed from crates/slipfork-world/src/control/mod.rs unix_path: refuses >= 100 bytes; pods root = <runtime>/slipfork/pods; control.sock = <pods>/<world>/control.sock; fork world = <fork>--<project>; names have no length cap): path = R + W + 28 must stay < 100, so R + W <= 71. With the default R=/run/user/1000 (14 bytes) a fork+project pair of 56 bytes or more is refused; a 40-char branch with an 18-char project (58) is refused. Real user bug: filed as M3.243 (length-independent socket paths).

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_status_live.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 137.56s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_btrfs_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.57s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/fork_flat_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.72s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_oci_live.rs test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.76s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_dockerfile_live.rs test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 206.32s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_pod_runtime.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.16s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_snapshot_graph.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.71s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/pod_control_lab.rs test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.66s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/pod_run_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.55s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_world_journey.rs test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 72.16s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_heads_live.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.14s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_fork_live.rs test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 144.91s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_registry_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.78s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/logs_colour_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 17.11s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/logs_last_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.17s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/uv_dev_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 25.38s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/node_modules_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 18.55s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/world_env_live.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.39s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/image_rpc/main.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.81s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/dead_root_btrfs.rs test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.44s

## 2026-12-03T20:20 [lead]

final live gate (do_vm.py test, 21 suites): tests/critical_oneoff_live.rs test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.96s

## 2026-12-03T20:20 [lead]

final live gate: sync 0; do_vm.py test 0 (/var/tmp/m3239-test2.log); unit active after the run. make check MAKE_CHECK_EXIT=0 (/var/tmp/m3239-make-check5.log) on the non-test tree; the test-only edits were compiled with the live features (clippy and --no-run rc 0). Triad: arch, tests, UX verdicts addressed in one fix pass.

## 2026-12-03T20:20 [lead]

status active -> review

## 2026-12-03T20:20 [lead]

status review -> done
