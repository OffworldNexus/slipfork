#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Choose the tree the documentation site publishes from (stdlib only).

Reads tag names on stdin (one per line, as `git tag --list` prints them) and prints the
release tag whose tree the site publishes: the highest stable `vX.Y.Z` at or above
`v0.2.0`. Pre-releases, nightly stamps and tags below `v0.2.0` are never chosen, because
the docs of those releases describe the product before the current one. With no such tag
it prints `develop`, so the site keeps publishing unreleased work until the first release
tag exists.
"""

from __future__ import annotations

import re
import sys

FIRST_SITE_RELEASE = (0, 2, 0)
FALLBACK_REF = "develop"
STABLE_TAG_RE = re.compile(r"v([0-9]+)\.([0-9]+)\.([0-9]+)")


def select_site_ref(tags: list[str]) -> str:
    """The highest stable release tag at or above `FIRST_SITE_RELEASE`, else `develop`."""
    best_version: tuple[int, int, int] | None = None
    best_tag = FALLBACK_REF
    for raw in tags:
        tag = raw.strip()
        match = STABLE_TAG_RE.fullmatch(tag)
        if match is None:
            continue
        version = (int(match.group(1)), int(match.group(2)), int(match.group(3)))
        if version < FIRST_SITE_RELEASE:
            continue
        if best_version is None or version > best_version:
            best_version = version
            best_tag = tag
    return best_tag


def main() -> int:
    print(select_site_ref(sys.stdin.read().splitlines()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
