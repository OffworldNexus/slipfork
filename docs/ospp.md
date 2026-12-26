# OSPP v1

Pair this machine with your CI once, and the pairing is recorded on disk.

```console
$ slipfork auth wss://ci.acme-shop.example/ospp
https://ci.acme-shop.example/pair#handle=<32-byte hex>
[auth] paired p256:02b1… account=alice
next: slipfork up
```

`slipfork auth` prints the pair URL and never opens a browser: open it yourself. It waits up to 120 seconds for approval, then saves `~/.local/state/slipfork/ospp.json` with mode `0600` (or `$XDG_STATE_HOME/slipfork/ospp.json` when `XDG_STATE_HOME` is set). Run it with no URL and it pairs with the saved endpoint again. A different URL is refused until you delete that file.

!!! note "This release records the pairing only"

    `slipfork up` does not subscribe to CI yet. Declare values with `secret()` in your `Forkfile` as before; they stay local. The sections after pairing describe the wire contract the daemon will speak; this release ships only `slipfork auth`.

```forkfile
# forkfile: 0.1

env common {
    SECRET_KEY = secret(SECRET_KEY, random_string(50))
}
```

```console
$ slipfork secret list
```

`slipfork secret list` shows each declared secret, always redacted. The design removes the need for `.env` files, pasted tokens, and clear-text secrets on disk. This release only records the pairing, so the values still come from your `Forkfile` and your shell.

Frames are UTF-8 JSON text messages over the `ospp-v1` WebSocket subprotocol, always at version 2. The frame set is closed: an unknown type or field is a protocol violation, never ignored, and plaintext `ws://` is accepted only on loopback.

## One daemon, one identity

The machine key (`device-key.json`), the pairing record (`ospp.json`) and the decrypted vault are per-user `0600` files under `~/.local/state/slipfork/` (or `$XDG_STATE_HOME/slipfork/`). The CLI never holds the long-lived key.

## Authentication and first pairing

The machine proves possession of its P-256 key over a transcript bound to fresh nonces. First-time enrolment adds an ALTCHA proof of work and a browser approval step.

```mermaid
sequenceDiagram
  autonumber
  participant C as slipfork daemon
  participant S as OSPP server
  participant B as browser
  C->>S: hello version 2, auth_methods p256
  S-->>C: auth_challenge nonce
  C->>S: auth_response public_key, client_nonce, signature
  S-->>C: auth_ok encryption_methods hpke-p256
  opt first pairing
    C->>S: pair_hello version 2, key_methods p256
    S-->>C: pair_challenge altcha, nonce
    C->>S: pair_begin altcha, hostname, response
    S-->>C: pair_handle url, handle
    C->>B: open url with handle in the fragment
    B->>S: human approves key fingerprint and hostname
    S-->>C: pair_approved account, machine
  end
```

| Value | Encoding |
| :--- | :--- |
| Machine public key | Compressed SEC1 P-256, 66 lowercase hex |
| Client nonce | 32 random bytes, 64 hex |
| Signature | ECDSA P-256 over SHA-256, raw `r ‖ s`, 128 hex |
| Auth transcript | `b"ospp-v1" ‖ server_nonce ‖ client_nonce` |
| Pairing transcript | `b"ospp-v1-pair" ‖ server_nonce ‖ client_nonce` |

The 32-byte handle appears only in the URL fragment, so access logs and `Referer` headers never record it.

## Frames

Seven client frames open, attach and ask; nine server frames answer, push and refuse.

| Direction | Frame | Key fields |
| :--- | :--- | :--- |
| client | `hello` | `version`, `auth_methods` |
| client | `auth_response` | `response.public_key`, `client_nonce`, `signature` |
| client | `pair_hello` | `version`, `key_methods` |
| client | `pair_begin` | `altcha`, `hostname`, `response` |
| client | `subscribe` | `id`, `remote`, `encryption`, `forkfile`, `claims` |
| client | `unsubscribe` | `id` |
| client | `dump_request` | `id`, `subscription_id`, `resource` |
| server | `auth_challenge` | `method`, `challenge.nonce` |
| server | `auth_ok` | `encryption_methods` |
| server | `pair_challenge` | `method`, `altcha`, `challenge.nonce` |
| server | `pair_handle` | `url`, `handle` |
| server | `pair_approved` | `account`, `machine` |
| server | `env_resolved` | `id`, `components` |
| server | `env_updated` | `id`, `components` |
| server | `dump_ready` | `id`, `url` |
| server | `error` | `id`, `code`, `message` |

`subscribe` carries the feature-evaluated `Forkfile` exactly once, plus the verbatim Git `remote`. Claims are **IDs only**: `vars`, `secrets`, `resources`, `domains` and `components` name what stays local; everything unclaimed resolves server-side.

## Secrets stay local

Values are sealed with HPKE against a keypair generated per subscription. The private key lives only in the daemon's memory, and each ciphertext is bound to its destination by the AAD.

| Parameter | Value |
| :--- | :--- |
| Mode | RFC 9180 Base |
| KEM / KDF | `DHKEM(P-256, HKDF-SHA256)` / `HKDF-SHA256` |
| AEAD | `AES-256-GCM` |
| `info` / `aad` | `ospp-v1-secret` / `<service>:<env_key>` |
| Ciphertext / wire | `enc` (65 bytes) ‖ sealed value, as `{ "encrypted": "<base64>" }` |

Decryption happens in the daemon, never in the CLI, and resolved values reach only the `0600` vault or the pod's tmpfs. `env_updated` reuses the `components` shape and restarts affected services in place; there is no bearer token anywhere in the client.

## Sealed resource dumps

A resource such as a PostgreSQL database arrives as an encrypted HTTPS stream written straight into the world data subvolume. A truncated stream leaves the world on its sealed base instead of a partial dump.

| Element | Value |
| :--- | :--- |
| Body | `enc` (65 bytes), then repeated frames, then one final frame |
| Frame | 4-byte big-endian plaintext length ‖ `ctx.Seal(aad, chunk)` |
| EOF | `len = 0` sealed frame, mandatory |
| `info` / `aad` | `ospp-v1-dump` / `<subscription_id>:<resource>` |
| Limits | 1 MiB chunk, 16 KiB response headers, mandatory `Content-Length` |
| Transport | `https://` anywhere, `http://` loopback only, zero redirects |

The dump URL is single-use and short-lived, and no pooled connection outlives the stream.

## Ingress is stateless

The `:80` socket accepts, then forwards the descriptor to the daemon over `ingress.accept`. The daemon resolves the world and the longest route prefix; nothing in the ingress knows a project name.

## Errors

Every refusal is an `error` frame. Handshake, pairing and authentication failures also close the socket.

The table gives the text that follows `error: ` and the `next:` remedy that `slipfork auth` prints for each server `error` code. A code outside the table prints `error: CI sent an unrecognised error code: <code>`.

| Code | `error:` text | `next:` remedy |
| :--- | :--- | :--- |
| `unsupported_version` | CI speaks a different ospp-v1 version | update slipfork to a release that speaks ospp-v1 version 2 |
| `unsupported_auth` | CI accepts no key method slipfork offers | ask the CI provider to enable the p256 key method |
| `unsupported_encryption` | CI offers no encryption slipfork can use | update slipfork to a release that supports hpke-p256 |
| `unauthorized_key` | this machine's key may not act on this project | sign in to CI as the account that owns this project, then run slipfork auth again |
| `unknown_remote` | CI does not know this project's Git remote | connect the remote in CI, then run slipfork up |
| `bad_proof` | CI could not verify this machine's signature | run slipfork auth again; if it repeats, run slipfork doctor and report the output |
| `rejected` | the pairing was denied in the browser | run slipfork auth again and approve the pairing |
| `already_paired` | this machine's key is already enrolled in CI | ask the CI owner to remove the old enrolment, then run slipfork auth again |
| `throttled` | CI is rate-limiting pairing from this machine | wait, then run slipfork auth again |
| `unresolved` | CI has no value for a template lookup in this project | add the missing CI variable or resource, then run slipfork up |
| `dump_unavailable` | CI has no sealed dump for that resource | check the resource path in the Forkfile, then run slipfork up |
| `bad_frame` | CI rejected a frame that breaks ospp-v1 | update slipfork; if it repeats, run slipfork doctor and report the output |

!!! warning "Fail closed, by design"

    There is no version negotiation, no weaker auth, no local fallback and no partial decode. A
    refusal that is not one of these codes never happened on this protocol.

## Where next

* [Under the hood](under-the-hood.md) — where the daemon and the `:80` edge sit.
* [CLI](cli.md) — `auth`, `secret` and the terminal contract.
* [Troubleshooting](troubleshooting.md) — pairing and URL failures with remedies.
