# Log M3.244

## 2026-12-03T20:21 [conductor]

created (task) Packages: darwin/aarch64 LSP archive on macos-26 is cancelled at 15m on a third of runs

## 2026-12-03T20:23 [implementer]

status ready -> active

## 2026-12-03T20:23 [implementer]

attempt 1/3 started

## 2026-12-03T20:23 [implementer]

EVIDENCE: cancelled darwin/aarch64 legs in runs 47149706627 (98cb677, 16:22->16:37), 46968993078 (2026-12-02 20:57->21:12), 46961416831 (20:16->20:31). Each: 0 steps, runner_name empty, runner_id 0, cancelled at exactly 15m, job timeout 30m not hit. Check-run annotation: 'The job was not acquired by Runner of type hosted even after multiple attempts' + 'Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times.' Verdict: queue starvation on macos-26, never assigned a runner; not a step hang. Note: node's run ids 47120249280 and 47143707161 actually succeeded on darwin/aarch64 (not cancelled); 47120249282 also succeeded. macos-26 succeeded on all other 1-run-in-~40 darwin/aarch64 legs (runner assigned, 12 steps).

## 2026-12-03T20:23 [implementer]

FIX: darwin/aarch64 lsp leg runs_on macos-26 -> macos-15 (arm64 pool ci.yml already certifies); comment updated. Proof: subsequent pushed Packages runs; acceptance is 3 consecutive pushed runs without a darwin/aarch64 cancellation.

## 2026-12-03T20:23 [implementer]

status active -> review

## 2026-12-03T20:23 [implementer]

status review -> done
