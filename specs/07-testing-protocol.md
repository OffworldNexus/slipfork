# 07 — The `slipfork test` Contract

`slipfork test` forks warm, copy-on-write slots from the sealed state the app boots from. Test runs do not read host state or write the shared store, and their output survives the slot.

```console
$ slipfork test          # forks a warm slot from a sealed node; reads no host state
$ slipfork test          # output from this run survives the slot in SLIPFORK_OUTPUT_DIR
```

The runner's wire and the command flags are not defined yet; they are the last section of this file.

```mermaid
stateDiagram-v2
  [*] --> Sealed: SnapshotStore seals a node (read-only)
  Sealed --> Warm: CoW fork into a TestSlot
  Warm --> Running: run starts in ResourceMode::Test
  Running --> Warm: run ends, slot available for reuse
  Warm --> Reaped: reap
  Reaped --> [*]
```

## 1. Owners

This contract adds no new owner. Each concern belongs to an existing type.

| Concern | Owner | Source |
| :--- | :--- | :--- |
| Desired test graph: setup and fixture nodes, one head | `BuildGraph` | `crates/slipfork-world/src/snapshot/graph.rs:24` |
| Sealed read-only nodes, reuse, the only writer of `snapshots/` | `SnapshotStore` | `crates/slipfork-world/src/snapshot/store/mod.rs:140` |
| Slot subvolume create and destroy | `WorldEngine` (`BtrfsEngine`) | `specs/03` §5 |
| Slot fork lifecycle | `ForkLedger` | `crates/slipfork-world/src/ledger/mod.rs:90` |
| Per-world durable record of what runs | `Lease` | `crates/slipfork-world/src/snapshot/lease.rs:25` |
| Failure and output rendering | `ReportRenderer` | `crates/slipfork/src/ui/report/render.rs:17` |

`TestSlot` and `ResourceMode::Test` are new names. Code slices add them; this file defines what they do. `SLIPFORK_PROTOCOL_FD` is the reserved name of the runner's protocol channel; what travels on it is pending.

## 2. Slot lifecycle

- **Warm fork.** A `TestSlot` is a writable copy-on-write fork of one sealed `SnapshotStore` node. A node that is not yet sealed is not used as a warm source; the store rebuilds it first, as `specs/03` §6.2 does before reuse.
- **Reuse.** A warm slot serves later runs of the same sealed node instead of being forked again.
- **Reap.** The slot's subvolume is destroyed through the engine. The ledger no longer tracks the slot, and the sealed source node is untouched.
- **Ledger.** `ForkLedger` tracks slot forks and never touches Btrfs itself (`ledger/mod.rs:4-6`).

## 3. Hermetic `ResourceMode::Test`

!!! warning "No host reads, no shared-store writes"
    A run in `ResourceMode::Test` reads no host state. It writes only inside its own slot and `SLIPFORK_OUTPUT_DIR`, and it never writes to the shared store.

- **Service data.** What Postgres, Valkey and S3 write during a run stays in the slot and is discarded when the slot is reaped.
- **Host name.** A slot is reached at `test-<slot>.<world>.localhost`.

## 4. Output that survives: `SLIPFORK_OUTPUT_DIR`

Test output written to `SLIPFORK_OUTPUT_DIR` lives outside the slot's subvolume. Reaping the slot deletes none of it, and a failed run keeps its output for replay.

## 5. Failure replay through `ReportRenderer`

A failed run is shown through `ReportRenderer`. Its `Failure` value (`crates/slipfork/src/ui/report/failure.rs:33`) carries the stable code, the message and one remedy. Human output closes a failed report with exactly one `next:` line (`crates/slipfork/src/ui/report/render.rs:5`). JSON output uses the existing `{"error":{code,message,next}}` shape.

Replay re-renders the output kept under `SLIPFORK_OUTPUT_DIR`.

## 6. Testing this contract

- Slot behaviour is proved on real Btrfs and `crun` in the lab. The zero-mock and real-disk rules in `specs/04-testing-plan.md:16-17` apply unchanged.
- Slot behaviour joins an existing lab journey instead of booting a new world, to stay within the suite budget in `specs/04` §5.

## Pending: STP v1 wire and CLI flags

This section awaits the owner decision in #332 question 1 (`kind:human`).
