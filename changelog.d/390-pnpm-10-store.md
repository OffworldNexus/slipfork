### Fixed

- pnpm 10 now uses the store Slipfork shares between pods, as later versions do. Before, it kept a `.pnpm-store` folder in the checkout. A `node_modules` installed from that folder is linked again at the next `pnpm install`.
