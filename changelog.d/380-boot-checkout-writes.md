### Fixed

- `up` no longer refuses its own boot writes when an image has a host `COPY` or `ADD`. The image digest now hashes only the files a literal host `COPY`/`ADD` source selects, so a hook or service that writes unrelated files into the checkout no longer fails the boot with `the checkout changed while the world was booting`. Editing, adding or removing a selected file still refuses the boot. A `$` variable, a glob, or a remote `ADD` source keeps the whole-context digest.
