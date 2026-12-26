### Changed

- The Postgres `initdb` cluster is a sealed `seed` node of the snapshot store (`snapshots/<key>`), built by the daemon and leased by every world that uses it. Each world clones it into its own `PGDATA`, and a world that already owns its data never rebuilds it.
- The seed's key includes its Postgres image, so `postgres:17` and `postgres:18` seal separate seeds.
- `<store>/templates/` is no longer used. Its subvolumes are sealed read-only, so delete them once. Replace `/path/to/store` in the three commands with your store directory, the one that holds `snapshots/` and `worlds/`. The commands are the same in bash, zsh and fish:

  ```bash
  find /path/to/store/templates -mindepth 1 -maxdepth 1 -type d -exec sh -c 'btrfs property set -ts "$1" ro false && btrfs subvolume delete "$1"' _ '{}' ';'
  find /path/to/store/templates -maxdepth 1 -name '*.lock' -delete
  rmdir /path/to/store/templates
  ```
