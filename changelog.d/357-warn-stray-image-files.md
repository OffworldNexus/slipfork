### Added

- A build warns once per image when a host `COPY`/`ADD` brings in `.env`, `.venv`, `node_modules`, `__pycache__` or a private key, and names the `.dockerignore` to edit. The warning shows on cached builds, in `up --json` and in `slipfork docker build`; nothing is excluded and no build fails. `.git` is never copied into an image, so it is never reported.
- A managed `pnpm`, `npm` or `bun` install that finds no `package.json` while `dev` is off says the checkout is not mounted and names the `slipfork features +dev` fix.
