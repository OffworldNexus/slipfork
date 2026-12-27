### Fixed

- A transient registry failure no longer fails a build at once: a `5xx` or `429` status, or a connection the registry drops, retries up to three times with a 1 s, 2 s and 4 s backoff. Each wait prints one line in default output, such as `` `https://registry-1.docker.io/v2/library/python/manifests/3.13-slim` returned HTTP 502; retrying in 1s (1/3) ``. Auth failures, `404`s, other `4xx`s, DNS, TLS and timeouts still fail on the first try (#434)
