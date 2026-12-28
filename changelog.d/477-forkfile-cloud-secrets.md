### Fixed

- The Forkfile docs no longer say that `secret(KEY)` fetches a cloud secret. The binary reads only the local offline secret stored with `slipfork secret set`, and `secret(KEY, <generator>)` generates a value once when nothing is stored.
