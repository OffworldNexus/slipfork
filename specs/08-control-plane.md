# 08 — The Control Plane

Editors and coding agents should start, inspect, and stop a Slipfork environment without
reimplementing any of it. Each fact has one owner inside `slipfork`, the running daemon serves
those facts, and daemonless `ps` and `status` read the ledger read-only (`specs/03-under-the-hood.md` §7.3).

## 1. Scope

This spec covers how external tools reach a running daemon: editor extensions, the OpenCode
adapter, and coding agents. It does not cover the world `control.sock` (owned by PID 1), the OSPP
wire (`specs/05-ospp-v1.md`), or the STP test protocol (`specs/07-testing-protocol.md`).

## 2. The thin-adapter rule

- **One owner per fact.** Ledger rows, secrets, leases, and lifecycle decisions live in `slipfork`.
  An adapter owns none of them.
- **Zero CLI text scraping.** An adapter never parses the human rows of a terminal run. Structured
  `--json` output is allowed.
- **No transport is chosen here.** How an adapter reaches the daemon is pending (§ Pending).

The OpenCode plugin (`packages/opencode-slipfork/src/index.ts`) follows this shape: it resolves the
`slipfork` binary, passes an allowlisted environment, and delegates.

Zed runs `slipfork-lsp`, a standalone stdio language server (`specs/06-distribution-and-docs.md`).
Today it never reaches the daemon.

```console
$ slipfork ps --json
```

## 3. The daemon socket today

`<runtime_dir>/daemon.sock` (`0600`) speaks newline-delimited JSON frames with `"v": 1`
(`crates/slipfork/src/daemon/wire.rs`). The frame table, the streamed `event` frames, the final
`ok` or `error` frame, and the handover guarantees are owned by `specs/03-under-the-hood.md` §4 and
§4.1. This spec does not restate them.

```mermaid
sequenceDiagram
  participant C as Client (CLI or adapter)
  participant D as daemon.sock
  C->>D: request (v, id, method, params)
  D-->>C: event frames (optional stream)
  D-->>C: ok or error, same id
```

The restart gap (connects refused during a packaged unit restart) is recorded in
`specs/03-under-the-hood.md` §4.1 and is not redefined here.

## 4. String routing is internal

Two functions in `crates/slipfork/src/daemon/serving.rs` route on the request's `method` string.
`handle_connection` matches `shutdown`, `exec`, `shell`, `logs`, `image.build`, and `image.pull`
first, because those streams own the connection.

`fn dispatch` matches the rest, including `ping`, `ps`, `up`, `fork`, `drop`, `gc`, `down`,
`restart`, `env`, `secret.*`, and `ingress.accept`. Both are internal routing, not a public contract.

There is no method catalogue, no stability promise, and no handshake beyond the `v` check. A rename
is a private refactor until the pending decision lands. An unknown version or method gets a typed
error and the connection stays open.

The world `control.sock` also has a `Request` enum (`crates/slipfork-world/src/control/mod.rs`).
It belongs to a different socket and a different owner, and is never a daemon method.

## Pending: public RPC, MCP surface, client trust and release scope

Each point below awaits a `kind:human` decision in #351. Nothing in this section is settled.

**Public RPC.** Whether `daemon.sock` becomes a public RPC with a method catalogue and a version
handshake. The alternative is that it stays internal while editors and agents call `slipfork --json`. Awaits a kind:human decision (#351).

**MCP surface.** Which tools an MCP server exposes, and which actions need explicit confirmation
before they run. Awaits a kind:human decision (#351).

**Client trust.** Whether any same-user client may use `daemon.sock`, or whether a pairing token is
required. Awaits a kind:human decision (#351).

**Release scope for 0.4.0.** What ships in that release and whether the IDE adapter is published. Awaits a kind:human decision (#351).

Architect note, not a #351 question: `specs/03-under-the-hood.md` §5 names five canonical ports, while
the engineering-laws skill also names `DaemonControl`. This spec adds no port, so the architect reconciles the two lists.
