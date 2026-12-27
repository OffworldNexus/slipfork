# Tutorial

Let's learn by example.

We build `notes`, a FastAPI API on PostgreSQL behind a SvelteKit front, then fork that world so two changes run side by side.

## Before you begin

We'll assume you have Slipfork installed already. You can tell it's installed by running:

```console
$ slipfork doctor
```

```text
✓ Ready
  ✓  Storage         ~ · on Btrfs · this folder works
  ✓  Containers      crun 1.14.1 · rootless container sandboxing enabled
  ✓  Daemon          running · background user service active
  ✓  Domains         http://*.localhost · local domain routing active
  ✓  Process limits  81/12288 tasks · nofile 1048576
```

The check above reports Ready when every check passes, and a count of issues when one fails.

If it isn't installed yet, follow [the install guide](install.md) first.

!!! warning "Not on Btrfs?"

    Every world lives on Btrfs, so check the file system of the directory you work in:

    ```console
    $ findmnt -no FSTYPE -T .
    ```

    ```text
    btrfs
    ```

    Anything other than `btrfs` means worlds have nowhere to live. On ext4 or XFS, mount a Btrfs workspace image first; the [workspace recipe](install.md#only-on-ext4-or-xfs-mount-a-btrfs-workspace-image) on the install page does it.

## The seven parts

* [Part 1 – Boot your first world](tutorial/part-1.md): write a FastAPI service and boot it as a world.
* [Part 2 – Add a database](tutorial/part-2.md): declare PostgreSQL and query it from the API.
* [Part 3 – Add the front end](tutorial/part-3.md): put a SvelteKit page on the same domain as the API.
* [Part 4 – Fork the world](tutorial/part-4.md): fork the running world and run two changes side by side.
* [Part 5 – Dev and production](tutorial/part-5.md): build a production stage for the API and switch between the two shapes with features.
* [Part 6 – The front in production](tutorial/part-6.md): build the front for production and serve it with dev off.
* [Part 7 – Let an agent work in a world](tutorial/part-7.md): configure OpenCode so an agent works in its own fork and opens a pull request.

[Start with part 1.](tutorial/part-1.md)
