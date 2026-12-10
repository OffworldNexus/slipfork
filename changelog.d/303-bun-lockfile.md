### Fixed

- `@bun` installs from the lockfile bun writes: `bun.lock`, bun's text lockfile, or `bun.lockb` where bun is set to write the binary one. A `bun.lock` edit now re-installs the pods' `node_modules` on the next `up`, and a project that uses `@bun` without either lockfile is refused with one line and a `next:` remedy (#303).
