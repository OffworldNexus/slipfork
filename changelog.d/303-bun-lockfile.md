### Fixed

- `@bun` installs from the lockfile bun writes: `bun.lock`, bun's text lockfile, or `bun.lockb` where bun is set to write the binary one. A `bun.lock` edit now re-installs the pods' `node_modules` on the next `up` (#303).
