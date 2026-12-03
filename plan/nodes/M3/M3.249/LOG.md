# Log M3.249

## 2026-12-03T22:03 [conductor]

created (task) CI: tools tests assume a host /run/user/1000 (test_do_vm_product red since make check runs test-tools)

## 2026-12-03T22:04 [lead]

status ready -> active

## 2026-12-03T22:04 [lead]

attempt 1/3 started

## 2026-12-03T22:04 [lead]

base 7b184c5b44ff0cd389adb829ebec7543fe2e13c6; worktree .worktrees/M3.249 (branch M3.249), local-only, no droplet.

## 2026-12-03T22:13 [lead]

local-green in worktree (MAKE_CHECK_EXIT=0, unittest 120 OK with XDG_RUNTIME_DIR unset; /var/tmp/m3249-make-check.log). Commit 478a86d on branch M3.249. Blocked: the ff merge to release/0.2.0 failed (conductor commit 7c3f23c); the rebase onto it was denied by the shell guard. Needs: rebase M3.249 onto release/0.2.0, ff merge, remove the worktree and branch.

## 2026-12-03T22:14 [conductor]

status active -> done
