### Changed

- JS workspaces (pnpm, npm, yarn, bun) run in a dev world instead of being refused: each package keeps its own `node_modules` in the world, and pods never read or write the host's. A glob that matches no package, a package outside the lockfile directory, a nested workspace or a symlinked package still fails with one line and a `next:` remedy (#246).
