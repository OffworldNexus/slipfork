### Fixed

- A daemon's convergence no longer deletes the running pods of another daemon that shares the same Btrfs mount: the `<store>/pods` sweep is now scoped to its own worlds, like the runtime pod sweep.
