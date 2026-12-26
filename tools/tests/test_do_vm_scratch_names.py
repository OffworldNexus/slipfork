"""The reap's scratch-name list against the Rust live suites: a new prefix without a pattern fails."""

from __future__ import annotations

import re
import unittest
from dataclasses import dataclass
from pathlib import Path

from do_vm_support import REPO_ROOT  # noqa: F401  (also puts tools/ on sys.path for `do_vm`)

from do_vm.scratch_names import (
    FORWARDER_FILES,
    OUTSIDE_STORE,
    PROTECTED_NAMES,
    SCRATCH_PATTERNS,
    TRACED_PREFIX_ARGUMENTS,
)

# Calls that name a run root, and the index of their prefix argument (`create_at(dir, prefix)`).
CALL = re.compile(r"\b(live_run_root(?:_or_home_cache)?|create_(?:plain_)?at)\(")
PREFIX_ARGUMENT = {
    "live_run_root": 0,
    "live_run_root_or_home_cache": 0,
    "create_at": 1,
    "create_plain_at": 1,
}
DECLARATION = re.compile(r"\bfn\s+$")
LITERAL = re.compile(r'"([a-z][a-z0-9-]*)"')
FORMAT_STEM = re.compile(r'&?format!\(\s*"([a-z][a-z0-9-]*)-\{')
# The fork lab's `with_fixture(world, prefix, ...)`: the prefix is the second literal.
WITH_FIXTURE = re.compile(r'\bwith_fixture\(\s*"[^"]*",\s*"([a-z][a-z0-9-]*)"', re.S)

# Names that must never match a pattern: the store, markers, the per-user home, the milestone trees,
# logs, short-tailed look-alikes of real prefixes, and near-misses with no pid or no tail.
NEVER_MATCH = (
    ".slipfork-store",
    ".slipfork-ready",
    ".live",
    "home-slipfork",
    "home-m3127",
    "home",
    "m3252-private",
    "m3127-private",
    "m31xx",
    "m32xx-tree",
    "t-m3127",
    "t",
    "tmp",
    "tests",
    "images",
    "demo-build",
    "root-home",
    "live",
    "fork.log",
    "heads",
    "heads-4242",
    "restart-x",
    "ra-4242",
    "ra-4242-1",
    "status-4242-abc",
    "world-1-2",
    "env-1-2",
    ".state",
    ".state-x",
)

# Pattern names whose shape is not `<prefix>-<pid>-<tail>`, with their own samples.
SPECIAL_SAMPLES = {"state-dir": (".state-4242", ".state-4242-heads")}

# The pre-#182 `<prefix><pid>-<hex8>` form (no separator before the pid) exists only for these two.
JOINED_LEGACY = ("heads", "restart")


@dataclass(frozen=True)
class CallSite:
    file: str
    argument: str
    kind: str  # literal | format | variable
    prefix: str | None


def call_arguments(text: str, open_at: int) -> list[str]:
    """The top-level arguments of the call whose `(` is at `open_at`, spanning lines and strings."""
    depth = 0
    args: list[str] = []
    current: list[str] = []
    index = open_at + 1
    in_string = False
    while index < len(text):
        char = text[index]
        if in_string:
            current.append(char)
            if char == "\\":
                current.append(text[index + 1])
                index += 2
                continue
            if char == '"':
                in_string = False
        elif char == '"':
            in_string = True
            current.append(char)
        elif char in "([{":
            depth += 1
            current.append(char)
        elif char in ")]}":
            if depth == 0:
                tail = "".join(current).strip()
                if tail:
                    args.append(tail)
                return args
            depth -= 1
            current.append(char)
        elif char == "," and depth == 0:
            args.append("".join(current).strip())
            current = []
        else:
            current.append(char)
        index += 1
    raise AssertionError(f"unterminated call at offset {open_at}")


def run_root_files() -> list[Path]:
    return sorted((REPO_ROOT / "crates").glob("*/tests/**/*.rs"))


def call_sites() -> list[CallSite]:
    """Every call that passes a prefix to a run root, classified by how the prefix is written."""
    sites: list[CallSite] = []
    for path in run_root_files():
        text = path.read_text(encoding="utf-8")
        relative = path.relative_to(REPO_ROOT).as_posix()
        for match in CALL.finditer(text):
            if DECLARATION.search(text[max(0, match.start() - 16) : match.start()]):
                continue
            args = call_arguments(text, match.end() - 1)
            index = PREFIX_ARGUMENT[match.group(1)]
            if len(args) <= index:
                continue  # a zero-argument local wrapper: its own body is scanned
            argument = args[index]
            literal = LITERAL.fullmatch(argument)
            stem = FORMAT_STEM.match(argument)
            if literal:
                sites.append(CallSite(relative, argument, "literal", literal.group(1)))
            elif stem:
                sites.append(CallSite(relative, argument, "format", stem.group(1)))
            else:
                sites.append(CallSite(relative, argument, "variable", None))
    return sites


def literal_prefixes(sites: list[CallSite]) -> set[str]:
    """Every prefix the suites spell: direct literals, `with_fixture` literals, and traced ones."""
    found = {site.prefix for site in sites if site.kind == "literal"}
    found |= {site.prefix for site in sites if site.kind == "format" and site.prefix}
    for path in run_root_files():
        found |= set(WITH_FIXTURE.findall(path.read_text(encoding="utf-8")))
    found |= {traced.prefix for traced in TRACED_PREFIX_ARGUMENTS}
    return found


class ScratchNameDriftTests(unittest.TestCase):
    """The Rust suites and the reap list must agree on every run-root prefix."""

    def setUp(self) -> None:
        self.sites = call_sites()
        self.found = literal_prefixes(self.sites)

    def test_the_scan_sees_the_suites(self) -> None:
        self.assertGreaterEqual(len(self.found), 40, sorted(self.found))
        for known in (
            "heads",
            "restart",
            "journey",
            "sock",
            "env",
            "slipfork-image-rpc",
            "registry-live",
            "plain-fork",
            "ctxoverlay",
            "slipfork",
        ):
            self.assertIn(known, self.found)

    def test_every_non_literal_prefix_is_traced_or_forwarded(self) -> None:
        for site in self.sites:
            if site.kind == "literal" or site.file in FORWARDER_FILES:
                continue
            traced = [
                entry
                for entry in TRACED_PREFIX_ARGUMENTS
                if entry.call_file == site.file and entry.argument == site.argument
            ]
            self.assertTrue(
                traced,
                f"{site.file} passes the non-literal prefix `{site.argument}` to a run root; "
                "list it in TRACED_PREFIX_ARGUMENTS with the literal it carries",
            )

    def test_every_traced_prefix_is_a_real_call_and_a_real_literal(self) -> None:
        for entry in TRACED_PREFIX_ARGUMENTS:
            self.assertTrue(
                any(
                    site.file == entry.call_file and site.argument == entry.argument
                    for site in self.sites
                ),
                f"`{entry.prefix}` is traced to {entry.call_file} `{entry.argument}`, which is no "
                "longer a run-root call; remove the entry",
            )
            literal_text = (REPO_ROOT / entry.literal_file).read_text(encoding="utf-8")
            self.assertIn(
                f'"{entry.prefix}',
                literal_text,
                f"`{entry.prefix}` is not spelled in {entry.literal_file}",
            )

    def test_forwarder_files_exist(self) -> None:
        for relative in sorted(FORWARDER_FILES):
            self.assertTrue((REPO_ROOT / relative).is_file(), relative)

    def test_every_literal_prefix_has_exactly_one_pattern_or_an_outside_exemption(
        self,
    ) -> None:
        for prefix in sorted(self.found):
            if prefix in OUTSIDE_STORE:
                continue
            owners = [
                pattern.name
                for pattern in SCRATCH_PATTERNS
                if prefix in pattern.prefixes
            ]
            self.assertEqual(
                len(owners),
                1,
                f"run-root prefix `{prefix}` has {len(owners)} patterns; add it to "
                "SCRATCH_PATTERNS or OUTSIDE_STORE",
            )

    def test_every_declared_prefix_is_still_spelled_in_a_suite(self) -> None:
        for pattern in SCRATCH_PATTERNS:
            for prefix in pattern.prefixes:
                self.assertIn(
                    prefix,
                    self.found,
                    f"pattern `{pattern.name}` claims prefix `{prefix}`, which no suite spells",
                )

    def test_outside_store_prefixes_never_also_match_a_pattern_prefix(self) -> None:
        declared = {
            prefix for pattern in SCRATCH_PATTERNS for prefix in pattern.prefixes
        }
        self.assertEqual(declared & set(OUTSIDE_STORE), set())


class ScratchPatternShapeTests(unittest.TestCase):
    """Each pattern matches its own generations and nothing else."""

    def samples_of(self, pattern) -> tuple[str, ...]:
        if pattern.name in SPECIAL_SAMPLES:
            return SPECIAL_SAMPLES[pattern.name]
        names = [
            f"{pattern.name}-4242-1700000000000000000",
            f"{pattern.name}-4242-1700000000000000000-12",  # built as RunRoot builds it
            f"{pattern.name}-4242-0a1b2c3d",
        ]
        if pattern.name in JOINED_LEGACY:
            names.append(f"{pattern.name}4242-0a1b2c3d")
        return tuple(names)

    def test_every_pattern_matches_its_current_and_legacy_names_and_only_its_own(
        self,
    ) -> None:
        for pattern in SCRATCH_PATTERNS:
            for sample in self.samples_of(pattern):
                owners = [
                    other.name
                    for other in SCRATCH_PATTERNS
                    if re.fullmatch(other.regex, sample)
                ]
                self.assertEqual(
                    owners,
                    [pattern.name],
                    f"`{sample}` must match exactly `{pattern.name}`, matched {owners}",
                )

    def test_heads_and_restart_keep_the_joined_pre_182_form(self) -> None:
        for name in JOINED_LEGACY:
            pattern = next(p for p in SCRATCH_PATTERNS if p.name == name)
            self.assertIsNotNone(re.fullmatch(pattern.regex, f"{name}4242-0a1b2c3d"))
            self.assertIsNotNone(
                re.fullmatch(pattern.regex, f"{name}-4242-1700000000000000000")
            )

    def test_a_nanosecond_tail_needs_sixteen_digits_or_eight_hex(self) -> None:
        pattern = next(p for p in SCRATCH_PATTERNS if p.name == "world")
        self.assertIsNotNone(
            re.fullmatch(pattern.regex, "world-4242-1700000000000000000")
        )
        self.assertIsNotNone(re.fullmatch(pattern.regex, "world-4242-0a1b2c3d"))
        self.assertIsNone(re.fullmatch(pattern.regex, "world-4242-123456789012345"))
        self.assertIsNone(re.fullmatch(pattern.regex, "world-1-2"))

    def test_a_run_root_sequence_is_optional_decimal_and_only_on_the_nanos_form(
        self,
    ) -> None:
        pattern = next(p for p in SCRATCH_PATTERNS if p.name == "world")
        for name in (
            "world-4242-1700000000000000000",
            "world-4242-1700000000000000000-0",
            "world-4242-1700000000000000000-12",
            "world-4242-1700000000000000000-18446744073709551615",
        ):
            self.assertIsNotNone(re.fullmatch(pattern.regex, name), name)
        for name in (
            "world-4242-1700000000000000000-",  # an empty sequence
            "world-4242-1700000000000000000-x",  # a non-digit sequence
            "world-4242-1700000000000000000-1a",  # a hex sequence
            "world-4242-1700000000000000000-7-8",  # two suffixes
            "world-4242-1700000000000000000--7",  # a doubled separator
            "world-4242-1700000000000000000-7 ",  # trailing junk
            "world-4242-0a1b2c3d-7",  # the pre-#182 hex form never carried a sequence
            "world-4242-12345678901234-7",  # 14 digits is no nanosecond stamp
            "world-4242-7",  # a sequence with no stamp
        ):
            self.assertIsNone(re.fullmatch(pattern.regex, name), name)

    def test_names_the_reap_must_never_touch_match_no_pattern(self) -> None:
        for name in NEVER_MATCH + PROTECTED_NAMES:
            matches = [p.name for p in SCRATCH_PATTERNS if re.fullmatch(p.regex, name)]
            self.assertEqual(matches, [], f"`{name}` must not match a scratch pattern")

    def test_every_pattern_regex_is_anchored_ere(self) -> None:
        for pattern in SCRATCH_PATTERNS:
            self.assertTrue(pattern.regex.startswith("^"), pattern.name)
            self.assertTrue(pattern.regex.endswith("$"), pattern.name)
            self.assertNotIn("(?", pattern.regex, pattern.name)
            self.assertNotIn("*", pattern.regex.replace("[0-9]", ""), pattern.name)


if __name__ == "__main__":
    unittest.main()
