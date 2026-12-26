### Fixed

- A catch-all `route / rewrite <path>` keeps the slash between the destination and the request path: `/api/users` forwards `/v1/api/users`, not `/v1api/users` (#275).
- A `route` path with a trailing slash (`route /old/`) now covers the requests under it in every route mode, so `/old/users` matches it instead of falling through, and `rewrite /v1` forwards `/v1/users` (#275).
