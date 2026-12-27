### Fixed

- A fork reserves the `CODEOWNERS` places GitHub reads before the one in use with an empty folder that git does not list, not an empty file, so a fork stays clean for `git status`, `git add -A` and `slipfork drop`.
- An owned empty folder stays locked after `slipfork down` then `slipfork up`.
- A fork made by 0.2.0 keeps its empty file locked, unless a `CODEOWNERS` line gives that path to an identity the fork holds. To give the place its folder, run `slipfork down`, delete the file, then `slipfork up`.
