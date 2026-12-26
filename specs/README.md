# Slipfork Specifications

Slipfork runs your cloud environment locally in a box; CI is the clutch. From one `Forkfile`, Slipfork builds and runs your images, databases, caches, S3 buckets, and workers behind one `.localhost` domain — **100% Docker-free** on native Btrfs + `crun`.

```console
$ slipfork up
• image     api       cached                     1ms
✓ resource  pg        postgres 18 ready         38ms
✓ resource  cache     valkey 9 ready             7ms
✓ resource  uploads   s3 (private) ready         1ms
✓ setup     api       uv sync (up to date)       0ms
✓ service   web       running -> /api           1.4s
✓ Ready -> http://demo.localhost
```

Snapshotting typically takes a few hundred milliseconds (median about `230ms`) and stays in the same order of magnitude as the project grows; the full cold 8-component boot first responds at a median `~6-7s` on the 4-vCPU dev VM (app start-up dominates), asserted `< 15.0s` there.

```mermaid
flowchart LR
  FF["Forkfile\n(# forkfile: 0.1)"] --> Up["slipfork up\n(reactive tokio DAG)"]
  Up --> World["http://demo.localhost\n(crun + native Btrfs S3 + PG18 + Valkey 9)"]
  World ==>|"slipfork fork\n(CoW snapshot)"| Fork["http://feat-auth--demo.localhost\n(.forks/feat-auth + cloned DB/S3/stamps)"]
```

!!! info "Clean-sheet contract"
    Published `README.md` and `docs/` document strictly what runs in the shipped `slipfork` binary. Pre-release target UX and system contracts live here in `specs/` first.

---

## Three Core Bets

1. **One zero-boilerplate `Forkfile` for cloud and local:** Services live inside their enclosing `image` block, `@uv` / `@pnpm` synthesize deduplicated lockfile setup nodes, and explicit `s3` policies (`private` vs `public-read` + `cdn <id>`) keep local dev and cloud in lockstep.
2. **Two-tier `fork` latency on Btrfs + `crun` (zero Docker):** Your checkout, cached image subvolumes, golden `postgres:18` template, Valkey AOF, native Rust S3 store, and `.slipfork-lease.json` live on Btrfs, so Slipfork's own clone typically takes a few hundred milliseconds on the 4-vCPU reference VM (median about `230ms`; asserted: the fork is a copy-on-write subvolume, and a checkout 128x larger costs at most 10x as much). A full cold start of the real FastAPI (`uvicorn --reload`) + SvelteKit (`vite dev`) demo medians `~6-7s` on the 4-vCPU dev VM and is asserted `< 15.0s` there — dominated by app start-up inside the pods (uvicorn bind, vite first-request transforms), not by the clone; a warm fork reports `cached` and `up to date` and re-runs nothing.
3. **High-craft `clap` CLI, append-only status line & real-PTY `shell`:** Interactive ANSI TTYs keep settled rows as ordinary scrollback and redraw exactly one in-place status line (`\r\x1b[2K`): the active phase row while working, a spinner + 24-cell bar panel between phases; plain append-only rows with zero `\x1b[` and zero `\r` under `NO_COLOR`/`TERM=dumb`. Pipes keep clean `→ [i/n]` / `✓` rows, `--json` stays pure JSON, and `slipfork shell <target>` attaches a real kernel PTY across services, images, Postgres, and Valkey.

---

## Specification Suite

| Spec | Scope |
| :--- | :--- |
| **[01 — The `Forkfile` Specification](./01-forkfile.md)** | `# forkfile: 0.1` header, enclosing `image` scopes & build `arg`s, explicit `s3` `policy` + `cdn <id>`, strict RFC 1123 labels, `route`, and `@<tool>` auto-prequels. |
| **[02 — The CLI UX](./02-cli-ux.md)** | `clap` 4.6 derive CLI, append-only boot output (one in-place status line, settled rows as scrollback), unified real-PTY `slipfork shell <target>`, status trees, copy-on-write snapshot `fork` (typically a few hundred milliseconds) with `cached` warm boots, component `logs`, and `doctor`. |
| **[03 — How It Works Under the Hood](./03-under-the-hood.md)** | Btrfs subvolume layout, native Rust S3 on `:8333`, direct-exec PG18 + Valkey 9, parallel fork boot DAG, `.slipfork-lease.json`, and `SCM_RIGHTS` PTY/ingress IPC. |
| **[04 — The Testing Plan](./04-testing-plan.md)** | Real Btrfs + `crun` lab E2E journeys asserting the two-tier `fork` contract (the CoW clone is a subvolume that stays in the same order of magnitude as the project grows, `snapshot_ms` measured at a median of about `230ms`; median cold start `~6-7s` on 4 vCPU, asserted `< 15.0s`), native S3 SigV4/policy parity, append-only status-line & `shell <target>` PTY capture, and fail-closed gates. |
| **[05 — The `OSPP v1` Wire Specification](./05-ospp-v1.md)** | Closed 16-frame WebSocket protocol, P-256 pairing (`slipfork auth`), `hpke-p256` in-memory secrets, sealed dump streams, and `snow.yml` migration. |
| **[06 — Distribution & Documentation](./06-distribution-and-docs.md)** | Native `.deb`/`.rpm`/Arch/Alpine/portable releases, generated completions & manpage, `docs/install.sh`, `@slipfork/opencode`, and honesty-gated Zensical docs. |
| **[07 — The `slipfork test` Contract](./07-testing-protocol.md)** | Warm copy-on-write test slots forked from sealed `SnapshotStore` nodes, hermetic `ResourceMode::Test` rules, output that survives in `SLIPFORK_OUTPUT_DIR`, and failure replay through `ReportRenderer`. The STP v1 wire and CLI flags stay pending. |
| **[08 — The Control Plane](./08-control-plane.md)** | How editors and agents reach a running daemon: the thin-adapter rule (zero CLI text scraping, one owner per fact), the existing `daemon.sock` frames by reference to `03` §4, and the internal string dispatch. The public RPC, MCP surface, client trust and 0.4.0 release scope stay pending (#351). |
