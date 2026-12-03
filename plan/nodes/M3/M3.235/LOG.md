# Log M3.235

## 2026-12-03T02:34 [conductor]

created (task) Upgrade: a newer CLI should hand over from an older running daemon instead of asking for a manual kill

## 2026-12-03T21:34 [unknown]

Worktree make check (branch M3.235 off eed0f72, CARGO_TARGET_DIR=/var/tmp/m3235-target, log /var/tmp/m3235-make-check-wt2.log): MAKE_CHECK_EXIT=0; 67 test result blocks ok. The one failure at test-tools was tools/tests/test_live_suites.py DriftCheckRunsAndFailsClosed.test_dropping_a_gated_suite_fails_the_check_with_a_remedy, which removed LIVE_SUITES by position ('critical_oneoff_live must be the last entry'); the fixture now removes the line for slipfork/critical_oneoff_live by name (regex on the tab-indented entry, with or without the continuation), so position does not matter. The tools tests pass (7 of 7, rc 0). The two 'FAILED' lines in the log are the per-node critical-guard's provisional reports for M1.1 and M1.181, each followed by OK: authorized. Not committed: the lead commits from the worktree.
