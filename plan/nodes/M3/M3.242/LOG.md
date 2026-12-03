# Log M3.242

## 2026-12-03T17:30 [lead]

created (task) Test-suite hygiene: split the >500-LOC critical live files and make every live suite reap its own daemon with an end-of-test assert

## 2026-12-03T18:28 [lead]

added from M3.239: crates/slipfork-world/tests/boot_dag.rs (741 at HEAD) and pod_control_lab.rs (1299 at HEAD) are over the cap; M3.239 added one setup_dir line each, accepted; split them here.

## 2026-12-03T18:53 [lead]

added from M3.239: specs/03-under-the-hood.md is 580 lines (576 at HEAD, over the cap): split it by surface.

## 2026-12-03T18:53 [lead]

dropped the specs/03-under-the-hood.md (580 lines) split item: the 500-LOC cap in AGENTS.md applies to code, not specs or docs; docs are judged on value, short paragraphs and admonitions, with no length cap.
