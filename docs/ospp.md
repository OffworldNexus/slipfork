# OSPP v1

!!! warning "Extremely experimental"

    No production server implements OSPP yet. The only server is the loopback reference server in the
    test suite, and `slipfork up` does not use OSPP. The wire format can still change.

OSPP lets your CI/CD system export development secrets to the local environments that run Slipfork.
A world then boots with the values CI already holds, with no pasted tokens and no clear-text files.

Today it is not wired in: `slipfork up` does not talk to CI. Declare values with `secret()` in your
Forkfile, and they stay local.

```forkfile
# forkfile: 0.1

env common {
    SECRET_KEY = secret(SECRET_KEY, random_string(50))
}
```

```console
$ slipfork secret list
```

`slipfork secret list` shows each declared key, always with its value redacted.

The rest of this page is the wire contract that the pairing client implements. The client is not listed
in CLI help, shell completion or the manpage.

## The pairing record

A pairing is saved as `ospp.json`, one `0600` file in the state directory (`$XDG_STATE_HOME/slipfork/`, or
`~/.local/state/slipfork/`).

## Authentication and first pairing

The machine proves possession of its P-256 key over a transcript bound to fresh nonces. First-time
enrolment adds an ALTCHA proof of work and a browser approval step.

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

Seven client frames open, attach and ask; nine server frames answer, push and refuse. The frame set is
closed: an unknown type or field is a protocol violation, never ignored. Plaintext `ws://` is accepted
only on loopback.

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

`subscribe` carries the feature-evaluated `Forkfile` once, plus the verbatim Git `remote`. Claims are
**IDs only**: `vars`, `secrets`, `resources`, `domains` and `components` name what stays local, and
everything unclaimed resolves server-side.

## Secrets stay local

Values are sealed with HPKE. The client never sends a bearer token.

| Parameter | Value |
| :--- | :--- |
| Mode | RFC 9180 Base |
| KEM / KDF | `DHKEM(P-256, HKDF-SHA256)` / `HKDF-SHA256` |
| AEAD | `AES-256-GCM` |
| `info` / `aad` | `ospp-v1-secret` / `<service>:<env_key>` |
| Ciphertext / wire | `enc` (65 bytes) ‖ sealed value, as `{ "encrypted": "<base64>" }` |

## Sealed resource dumps

A resource such as a PostgreSQL database arrives as an encrypted HTTPS stream.

| Element | Value |
| :--- | :--- |
| Body | `enc` (65 bytes), then repeated frames, then one final frame |
| Frame | 4-byte big-endian plaintext length ‖ `ctx.Seal(aad, chunk)` |
| EOF | `len = 0` sealed frame, mandatory |
| `info` / `aad` | `ospp-v1-dump` / `<subscription_id>:<resource>` |
| Limits | 1 MiB chunk, 16 KiB response headers, mandatory `Content-Length` |
| Transport | `https://` anywhere, `http://` loopback only, zero redirects |

## Errors

Every refusal is an `error` frame. Handshake, pairing and authentication failures also close the socket.

The table gives, for each server `error` code, the text that follows `error: ` and what to do about it. A
code outside the table prints `error: CI sent an unrecognised error code: <code>`.

| Code | `error:` text | What to do |
| :--- | :--- | :--- |
| `unsupported_version` | CI speaks a different ospp-v1 version | update slipfork to a release that speaks ospp-v1 version 2 |
| `unsupported_auth` | CI accepts no key method slipfork offers | ask the CI provider to enable the p256 key method |
| `unsupported_encryption` | CI offers no encryption slipfork can use | update slipfork to a release that supports hpke-p256 |
| `unauthorized_key` | this machine's key may not act on this project | sign in to CI as the account that owns this project, then pair again |
| `unknown_remote` | CI does not know this project's Git remote | connect the remote in CI, then run slipfork up |
| `bad_proof` | CI could not verify this machine's signature | pair again; if it repeats, run slipfork doctor and report the output |
| `rejected` | the pairing was denied in the browser | pair again and approve it |
| `already_paired` | this machine's key is already enrolled in CI | ask the CI owner to remove the old enrolment, then pair again |
| `throttled` | CI is rate-limiting pairing from this machine | wait, then pair again |
| `unresolved` | CI has no value for a template lookup in this project | add the missing CI variable or resource, then run slipfork up |
| `dump_unavailable` | CI has no sealed dump for that resource | check the resource path in the Forkfile, then run slipfork up |
| `bad_frame` | CI rejected a frame that breaks ospp-v1 | update slipfork; if it repeats, run slipfork doctor and report the output |

!!! warning "Fail closed, by design"

    A refusal that is not one of these codes is not a valid OSPP outcome. There is no weaker auth, no
    local fallback and no partial decode.

## Where next

* [Under the hood](under-the-hood.md) — where the daemon and the `:80` edge sit.
* [CLI](cli.md) — `secret` and the terminal contract.
