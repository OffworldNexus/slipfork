---
id: M3.249
title: "CI: tools tests assume a host /run/user/1000 (test_do_vm_product red since make check runs test-tools)"
kind: task
status: done
owner: implementer
priority: 3
depends_on: []
paths: ["tools/tests/**", "tools/do_vm/**", tools/do_vm.py]
attempts: 1
max_attempts: 3
escalation: none
created: "2026-12-03T22:03"
updated: "2026-12-03T22:14"
---

# Problem
CI run 47201453010 (a5c1d48), job 'fmt + clippy -D warnings + workspace tests + zed + plugin', fails in make check's new test-tools step: test_do_vm_product.ProductTests.test_product_install_copies_verifies_and_reruns_without_writes (AssertionError: install: cannot change owner and permissions of '/run/user/1000': No such file or directory) and three more test_product_install_* tests. They depend on a host runtime dir that exists on a developer box, not on a GitHub runner. They were never run in CI before M3.243 wired test-tools into make check.

# Fix
Make these tests hermetic: the rendered/executed install must target a per-test scratch root (disk-backed, /var/tmp on Linux) passed in by the test, never the host's /run/user/<uid>. No skipping, no weakened assertions; the product code path under test stays the same.

# Acceptance
- pytest/unittest for tools/tests passes on a clean runner (verify locally with XDG_RUNTIME_DIR unset and /run/user/<uid> unreadable, e.g. in a bwrap/unshare or a container); CI check job green on the pushed commit.
- make check; commit [M3.249]; done; no push.
