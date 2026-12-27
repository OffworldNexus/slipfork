"""The one list of live-suite scratch names `do_vm.py reap` may remove from the lab VM volume.

A suite that runs under `SLIPFORK_TEST_ROOT` (the Btrfs mount root, `/var/lib/slipfork` on the VM)
names its run root `<prefix>-<pid>-<nanos>[-<sequence>]`. Before #182 the same suites left `<prefix>-<pid>-<hex8>`
(and `<prefix><pid>-<hex8>` for `heads` and `restart`). Each pattern below is one suite prefix and an
anchored ERE over the whole basename that covers both generations. Patterns are never globs.

The regexes are ERE on purpose: the same strings run under bash `[[ =~ ]]` on the VM and under
Python `re` in the tests. Keep them to literals, `[0-9]`, `[0-9a-f]`, `( | )`, `{n}`, `{n,}` and anchors.
"""

from __future__ import annotations

from dataclasses import dataclass

# One pid, then a nanosecond stamp (at least 16 digits; the epoch in nanoseconds has 19 today) with an
# optional decimal `-<sequence>` that `RunRoot` appends, or exactly eight hex digits (pre-#182, never
# with a sequence). Short tails such as `world-1-2` can never match.
_TAIL = "([0-9]{16,}|[0-9]{16,}-[0-9]{1,}|[0-9a-f]{8})"


@dataclass(frozen=True, slots=True)
class ScratchPattern:
    """One suite's scratch names: `name` is the WHY shown in the reap table."""

    name: str
    regex: str
    prefixes: tuple[str, ...]
    source: str


@dataclass(frozen=True, slots=True)
class TracedPrefix:
    """A non-literal run-root argument, traced to the literal prefix it carries.

    `call_file` passes `argument` (verbatim, as written at the call) to a RunRoot constructor or a
    run-root helper; `literal_file` spells `"<prefix>"` in that suite, so the prefix is real.
    """

    prefix: str
    call_file: str
    argument: str
    literal_file: str


def _run(
    prefix: str,
    source: str,
    *,
    literal: bool = True,
    joined_legacy: bool = False,
) -> ScratchPattern:
    """`<prefix>-<pid>-<nanos|hex8>`; `joined_legacy` adds the `<prefix><pid>-<hex8>` form.

    `literal=False` marks a name no current suite spells out (a `format!` tail or a legacy-only
    name): it is covered by its pattern but carries no source literal for the drift test.
    """
    forms = [f"-[0-9]+-{_TAIL}"]
    if joined_legacy:
        forms.append("[0-9]+-[0-9a-f]{8}")
    regex = f"^{prefix}({'|'.join(forms)})$"
    return ScratchPattern(prefix, regex, (prefix,) if literal else (), source)


_IMAGE = "crates/slipfork-image/tests/critical_dockerfile_live.rs"
_OCI = "crates/slipfork-image/tests/critical_oci_live.rs"
_WORLD = "crates/slipfork/tests/critical_world_journey.rs"
_HEADS = "crates/slipfork/tests/critical_heads_live.rs"
_STATUS = "crates/slipfork/tests/critical_status_live.rs"
_WORLD_CRATE = "crates/slipfork-world/tests"

SCRATCH_PATTERNS: tuple[ScratchPattern, ...] = (
    _run("ctxoverlay", "crates/slipfork/tests/context_overlay_live.rs"),
    _run("dockerfile", _IMAGE),
    _run("dockerfile-target", _IMAGE),
    _run("dockerfile-external", _IMAGE),
    _run("dockerfile-debian", _IMAGE),
    _run("dockerfile-copy-keys", _IMAGE),
    _run("oci-hub", _OCI),
    _run("oci", _OCI),
    _run("oci-wire", _OCI),
    _run("journey", _WORLD),
    _run("heads", _HEADS, joined_legacy=True),
    _run("restart", _HEADS, joined_legacy=True),
    _run("status", _STATUS),
    _run("doctor-live", "crates/slipfork/tests/doctor_btrfs_live.rs"),
    _run("forks-exclude", "crates/slipfork/tests/forks_exclude_live.rs"),
    _run("implicit", "crates/slipfork/tests/image_implicit_live.rs"),
    _run("colour", "crates/slipfork/tests/logs_colour_live.rs"),
    _run("last", "crates/slipfork/tests/logs_last_live.rs"),
    _run("nodemods", "crates/slipfork/tests/node_modules_live/common.rs"),
    _run("boot-slots", "crates/slipfork/tests/boot_process_slots_live.rs"),
    _run("ra", "crates/slipfork/tests/root_adopt_live.rs"),
    _run("store-mount", "crates/slipfork/tests/support/store_journey.rs"),
    _run("ra-c", "legacy: a pre-#182 root-adopt sandbox", literal=False),
    _run("run-root-panic", "crates/slipfork/tests/run_root_live.rs"),
    _run("svcprops", "crates/slipfork/tests/service_props_live.rs"),
    _run("setuplock", "crates/slipfork/tests/setup_lock_live.rs"),
    _run("faildeploy", "crates/slipfork/tests/failed_deploy_live.rs"),
    _run("uvdev", "crates/slipfork/tests/uv_dev_live.rs"),
    _run("pgkey", "crates/slipfork/tests/pg_template_key_live.rs"),
    _run("fork-cost", "crates/slipfork/tests/critical_fork/fork_cost.rs"),
    _run("fork-live", "crates/slipfork/tests/critical_fork/lab.rs"),
    _run("plain-fork", "crates/slipfork/tests/critical_fork/fork_lab.rs"),
    _run("root-context", "crates/slipfork/tests/critical_fork/fork_lab.rs"),
    _run("owners-fork", "crates/slipfork/tests/critical_fork/owners.rs"),
    _run("registry-live", "crates/slipfork/tests/critical_registry_live.rs"),
    _run("handover", "crates/slipfork/tests/upgrade_handover_live.rs"),
    _run(
        "handover-install",
        "legacy: the pre-#182 handover install dir, named from the same suite",
        literal=False,
    ),
    _run("sock", f"{_WORLD_CRATE}/socket_paths_live.rs"),
    _run("world", f"{_WORLD_CRATE}/critical_btrfs_live.rs"),
    _run("pods", f"{_WORLD_CRATE}/critical_pod_runtime.rs"),
    _run("snapshot", f"{_WORLD_CRATE}/critical_snapshot_graph.rs"),
    _run("flat", f"{_WORLD_CRATE}/fork_flat_live.rs"),
    _run("pod-run", f"{_WORLD_CRATE}/pod_run_live.rs"),
    _run("env", f"{_WORLD_CRATE}/world_env_live.rs"),
    _run("slipfork-image-rpc", "crates/slipfork/tests/image_rpc/common.rs"),
    _run(
        "mv-b",
        "crates/slipfork/tests/critical_status/moved_checkout.rs (format!)",
        literal=False,
    ),
    _run(
        "prompt",
        "crates/slipfork/tests/critical_status/prompt.rs (format!)",
        literal=False,
    ),
    # `.state-<pid>` (critical_status/lab.rs) and `.state-<pid>-heads` (critical_heads_live.rs).
    ScratchPattern(
        "state-dir",
        r"^\.state-[0-9]+(-heads)?$",
        (),
        "critical_status/lab.rs and critical_heads_live.rs (format!)",
    ),
)

# Prefixes whose run root is under `/var/tmp` (plain disk, never the volume): never reaped here.
OUTSIDE_STORE: dict[str, str] = {
    "slipfork": "host suites: live_lab::host_scratch run roots under /var/tmp (format! prefix)",
    "slipfork-pty-helper": "critical_status_live.rs: run root under /var/tmp",
    "slipfork-skew": "daemon_skew_live.rs: run root under /var/tmp (format! prefix)",
    "slipfork-world": "slipfork-world pod_control_lab.rs: run root under /var/tmp",
    "slipfork-image": "slipfork-image image_core_lab.rs: plain dirs under /var/tmp",
    "slipfork-store-mount": "store_journey.rs: plain disk run root under /var/tmp (its Btrfs root is `store-mount`)",
}

_CRITICAL_REGISTRY_LAB = "crates/slipfork/tests/critical_registry/lab.rs"
_FORK_LAB = "crates/slipfork/tests/critical_fork/fork_lab.rs"
_DAEMON_SKEW = "crates/slipfork/tests/daemon_skew_live.rs"
_POD_CONTROL = "crates/slipfork-world/tests/pod_control_lab.rs"

# The non-literal prefix arguments in the suites, each traced to its literal. A new variable or
# format! prefix passed to a run-root call fails the drift test until it is listed here.
TRACED_PREFIX_ARGUMENTS: tuple[TracedPrefix, ...] = (
    TracedPrefix(
        "registry-live",
        _CRITICAL_REGISTRY_LAB,
        "prefix",
        "crates/slipfork/tests/critical_registry_live.rs",
    ),
    TracedPrefix("plain-fork", _FORK_LAB, "prefix", _FORK_LAB),
    TracedPrefix("root-context", _FORK_LAB, "prefix", _FORK_LAB),
    TracedPrefix(
        "slipfork-skew",
        _DAEMON_SKEW,
        '&format!("slipfork-skew-{prefix}")',
        _DAEMON_SKEW,
    ),
    TracedPrefix(
        "slipfork-world",
        _POD_CONTROL,
        '&format!("slipfork-world-{prefix}")',
        _POD_CONTROL,
    ),
)

# Support modules whose `create_at`/`live_run_root` take a caller's prefix and forward it unchanged.
# Every caller of them is a call site the drift scan already checks (a literal, or a traced variable).
FORWARDER_FILES: frozenset[str] = frozenset(
    {
        "crates/slipfork/tests/support/run_root.rs",
        "crates/slipfork/tests/support/live_lab.rs",
        "crates/slipfork-image/tests/support/mod.rs",
        "crates/slipfork-image/tests/support/run_root.rs",
    }
)

# Never removed, even when a pattern matched: the store, the ready marker, the live base, the
# per-user Slipfork home. No pattern matches them today; the reap checks them again by name.
PROTECTED_NAMES: tuple[str, ...] = (
    ".slipfork-store",
    ".slipfork-ready",
    ".live",
    "home-slipfork",
)
