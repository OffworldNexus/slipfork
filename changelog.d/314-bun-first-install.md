### Fixed

- A fresh `@bun` project no longer needs a lockfile: the first `up` installs and writes `bun.lock`, like `@pnpm`, `@npm` and `@yarn`. The refusal added in #303 is gone (#314).
