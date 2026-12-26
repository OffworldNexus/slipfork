### Fixed

- `fork` no longer switches the parent repository's branch when the project is a subfolder of it. It refuses such a project before it creates anything, as `fork-subfolder`, with a `next:` that says to put the Forkfile at the repository root, then run `slipfork up` and `slipfork fork` there.
