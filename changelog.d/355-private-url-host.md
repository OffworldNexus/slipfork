### Changed

- Breaking: a service's internal address now reads as private. `<service>.url` is `<service>.private_url`, and `<service>.host` is `<service>.private_host`. `<service>.port` is unchanged.
- The old names are removed with no alias. A `Forkfile` that still reads them fails `slipfork` check at `Forkfile:line:col` and names the new spelling.
- Rewrite each `web.url` as `web.private_url` and each `web.host` as `web.private_host` in `env` entries, `arg` values and `run:` commands. A `run:` command still reads the value through an `env` entry, now `env { WEB_PRIVATE_URL = web.private_url }`, then `$WEB_PRIVATE_URL`.
- Unchanged: `self.url`, the `<resource>.url` of a Postgres database, Valkey, an S3 bucket and a CDN.
