### Fixed

- A build context, or its `Dockerfile`, that is a symlink or resolves outside the project now refuses the boot with a `next:` line, in the main world and in forks alike. Ordinary subfolder contexts boot as before.
- Each pod launch binds the build context folder it finds inside the project, through a descriptor opened beneath the project. A context folder replaced while a pod runs is bound at that pod's next launch (`slipfork restart`).
- Every file a build hashes or copies, and every file `slipfork fork` copies from a plain checkout, is opened beneath the project. A file or folder replaced by a link during the work is refused.
- Folders the daemon creates inside a build context (`node_modules` and `.venv` masks), and its own files in `.slipfork/`, are created beneath the project. A `.slipfork` or `.forks` folder that is a symlink is refused.
- An `ADD` source that is a link leading outside the build context is refused before any byte of its target is read. A relative link to a file inside the context still works; an absolute link is refused wherever it points.
- A `uv` image's `pyproject.toml` that is a symlink is refused before any byte of its target is read.
