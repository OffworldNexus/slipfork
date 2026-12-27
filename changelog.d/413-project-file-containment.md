### Fixed

- Project file reads and writes stay inside the project: the `Forkfile` is read through its held folder by `up`, `fork`, `fmt` and `migrate`, and a `Forkfile` that is a link is refused rather than followed; `migrate --write` refuses to replace one.
- `.forks` is created beneath the held project folder.
- The venv shebang check reads its shim only through links that stay in the shim's own folder.
- `COPY` and `ADD` destinations and `COPY --from` sources resolve inside the image: an absolute link in the image names a path inside the image, and relative links keep working.
