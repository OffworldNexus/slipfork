# Changelog fragments

One PR, one fragment: add `changelog.d/<issue>-<slug>.md` instead of editing `CHANGELOG.md`, so PRs never conflict on it.
It starts with one `### Added`, `### Changed`, `### Deprecated`, `### Removed`, `### Fixed` or `### Security` heading, then `- ` bullets in the style of `CHANGELOG.md`.
Only user-visible changes get one; harness-only PRs add none.
`tools/guard.py` refuses direct `CHANGELOG.md` edits outside `release/*`.
The release runs `tools/changelog_release.py`, which assembles the fragments into `CHANGELOG.md` and deletes them.
