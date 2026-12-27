### Fixed

- The OpenCode plugin install in the docs and the plugin README no longer names `@offworldnexus/opencode-slipfork` on npm, which is not published. It installs from a Slipfork checkout with `bun install`, and the config uses the `plugins` key that OpenCode V2 reads.
