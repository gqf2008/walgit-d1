# Self-service registration

A caller with **no credential** can obtain a write credential over HTTP:
`POST /_auth/register` issues a short-lived bearer token bound to a namespace.
The bucket is the only durable state, so a registration made on one instance is
usable on every instance sharing the bucket and survives a restart. An admin can
close registration, rotate invite codes, revoke a token, or reclaim expired
records **at runtime** — no restart, no config edit.

Anonymous access is unchanged: registering grants a *write* principal for one
owner namespace; a caller without a token stays anonymous (read-only when
`server.auth.anonymous_read = true`).

## Protocol

### `GET /_auth/register` — public policy view

```json
{
  "enabled": true,
  "invite_required": true,
  "invite_code_count": 1,
  "opens_at": 0,
  "closes_at": 0,
  "token_ttl_secs": 86400,
  "namespace_prefix": "agent-",
  "max_per_ip_per_hour": 5,
  "cache_ttl_secs": 30,
  "source": "bucket"
}
```

`source` is `bucket` when an admin policy object exists, `config` when the
bootstrap block in `walgit.toml` is in force. No secret is ever returned.

### `POST /_auth/register` — issue a token

Body (both fields optional; an empty body is valid when no invite is required):

```json
{ "invite_code": "…", "namespace": "agent-alice" }
```

* `namespace` selects the owner the token may write. It must match
  `namespace_prefix` when that is non-empty and must be a valid repository owner
  (`[A-Za-z0-9._-]`, 1–100 chars, no leading `.`). Omitted → the server generates
  `<prefix><16 hex>`.
* The namespace is also the principal name. It can never be `anonymous`, `anon`,
  `root`, `admin`, or a principal already named by a static `server.auth.tokens`
  entry.

Success — **201**, `Cache-Control: no-store`:

```json
{
  "token": "wgr_…",
  "token_type": "bearer",
  "principal": "agent-alice",
  "namespace": "agent-alice",
  "write": true,
  "admin": false,
  "created_at": 1796094507,
  "expires_at": 1796180907
}
```

The token is presented as `Authorization: Bearer …` or as the password of HTTP
Basic (the form git uses). It authenticates in `token` and `oidc` modes.

Failure shapes:

| status | when | body |
| --- | --- | --- |
| `400` | malformed body, invalid/reserved namespace, prefix mismatch | reason |
| `403` | registration disabled, outside the window, or **invite required/rejected** (deliberately one answer — no gate oracle) | `self-service registration is closed on this host` |
| `429` | per-IP limit reached; `Retry-After` in seconds | reason |
| `503` | the bucket is unavailable (retryable) | reason |

### Admin surface (all `admin` principals)

Admin means the existing `write`/`admin` split: a self-service token has
`write = true, admin = false`, so it can push but **cannot** revoke, clean up, or
touch the policy — the server answers `403` (`401` with no credential at all).
The CLI's `wg auth revoke|list|cleanup` is only a convenient wrapper; the
authorisation decision is the server's (`require_admin`).

```sh
ADMIN='Authorization: Bearer <admin-token>'
BASE=http://127.0.0.1:8081

# Effective policy
curl -s -H "$ADMIN" $BASE/api/v1/registration

# Open registration with an invite code (runtime; no restart)
curl -s -X PUT -H "$ADMIN" -H 'content-type: application/json' \
  -d '{"enabled":true,"invite_codes":["open-sesame"]}' $BASE/api/v1/registration

# Rotate invites (plaintext in the request; only SHA-256 hashes are stored)
curl -s -X PUT -H "$ADMIN" -H 'content-type: application/json' \
  -d '{"invite_codes":["new-code"]}' $BASE/api/v1/registration

# Close registration (existing tokens stop authenticating within the window below)
curl -s -X PUT -H "$ADMIN" -H 'content-type: application/json' \
  -d '{"enabled":false}' $BASE/api/v1/registration

# Drop the bucket policy: the config bootstrap applies again
curl -s -X DELETE -H "$ADMIN" $BASE/api/v1/registration

# List tokens (includes expired records until cleanup)
curl -s -H "$ADMIN" $BASE/api/v1/registration/tokens

# Revoke one token by id
curl -s -X DELETE -H "$ADMIN" $BASE/api/v1/registration/tokens/<id>

# Reclaim expired records
curl -s -X POST -H "$ADMIN" $BASE/api/v1/registration/cleanup

# Recent audit objects
curl -s -H "$ADMIN" "$BASE/api/v1/registration/audit?limit=50"
```

`PUT` is a **merge**: an omitted field keeps its current value; `invite_codes`
is the exception — omit it to keep the codes, send `[]` to clear them, send a new
list to replace them. The merged policy is validated before anything is written
(`400` on a bad value, e.g. `cache_ttl_secs > 300`).

## What is stored where

| key | contents |
| --- | --- |
| `host/auth/registration.json` | the live policy (admin override; JSON) |
| `host/auth/registrations/<sha256(token)>` | one immutable record: id, principal, namespace, `created_at`, `expires_at`, invite fingerprint |
| `host/auth/audit/<millis>-<rand>.json` | successful register / revoke / cleanup / policy change |

The plaintext token is **never stored**: the object key is its SHA-256, which is
also the `id` used by the admin API. Losing the bucket does not leak usable
tokens; the token exists only in the registration response.

## Immediate effects, caches and declared windows

| state | same instance | other instances sharing the bucket | restart |
| --- | --- | --- | --- |
| new registration | immediate (cache primed) | immediate (direct `GET`; cold cache) | persisted |
| revoked token | immediate (writer invalidates its entry) | **≤ `cache_ttl_secs`, default 30 s** | persists |
| policy change (enable/disable/invite/TTL) | immediate (writer invalidates) | **≤ 10 s** (policy cache) | persists |

`cache_ttl_secs` is capped at 300 s. The auth hot path is one cached lookup by
token hash: a bucket `GET` only on a cache miss. It never lists the prefix.
Failures to read the bucket surface as `503`/`Unavailable` (never as a `401`,
which would make git erase a possibly-good credential).

Atomicity:

* **Register** is `PutMode::Create` on a fresh random key; a collision retries
  with a new token, so two concurrent registrations cannot overwrite each other.
* **Revoke** reads the record's version and uses a version-guarded delete; a
  concurrent revoke of the same id converges on "already gone".
* **Policy** writes read the effective policy, merge the edit, and write with
  `Create`/`Update(version)`, retrying the merge on a conflict.

## Abuse defences (chosen combination and why)

1. **Opt-in, fail closed.** `enabled = false` by default (config) and in a fresh
   bucket policy. A disabled host answers `403`, never a token.
2. **Invite codes.** The strongest gate: a host that wants a closed guest list
   sets one or more codes; only SHA-256 hashes live in the bucket. Codes are
   rotated at runtime.
3. **Registration window.** Optional absolute `opens_at` / `closes_at` (Unix
   seconds); outside it the endpoint is closed. Useful for a time-boxed event.
4. **Namespace confinement.** A registered principal can create/push only
   repositories whose owner equals its namespace (`require_write_repo`), and it
   is not an admin. A compromised token cannot touch another owner's
   repositories or host settings. The requested namespace must honour
   `namespace_prefix`, so the default `agent-` keeps machine accounts visibly
   separate from human/org owners.
5. **Short TTL.** Default 24 h (`token_ttl_secs`); an issued token must be
   renewed by registering again. Expired records are rejected on every lookup
   and reclaimed by the admin cleanup.
6. **Per-IP rate limit.** Default 5 registration attempts per hour per instance,
   in memory; `429` + `Retry-After`. Every POST counts, including a wrong
   invite, so an invite code cannot be brute-forced without touching the limit.
7. **Random names.** With no `namespace` request, the server generates
   `<prefix><16 hex>`, so two anonymous agents cannot collide or guess one
   another's namespace.

Not implemented (deliberate): ed25519 challenge–response as a registration
gate. `wg auth register` *does* register the caller's ed25519 public key as its
principal (the collab identity), but key possession is not required to obtain a
token; an invite code and the namespace/TTL limits carry that weight. Residual
risks are listed at the end.

## Client workflow (`wg auth`)

```sh
# One command on a clean machine: mint, store, wire git, (with --repo) bind the
# checkout's ed25519 identity.
wg auth register --url http://host:8081 --invite-code "$WALGIT_INVITE_CODE" \
                 --repo ./checkout

# Inspect the stored credential
wg auth status --url http://host:8081

# Push with no credential on the command line (git uses the installed helper)
git push http://host:8081/<namespace>/<repo>.git HEAD:main

# Admin-only maintenance
wg auth list    --url http://host:8081 --token "$WALGIT_TOKEN"
wg auth revoke  --url http://host:8081 --token "$WALGIT_TOKEN" --id <sha256>
wg auth cleanup --url http://host:8081 --token "$WALGIT_TOKEN"
```

The token is stored at `${XDG_CONFIG_HOME:-$HOME/.config}/git/<host>-token`
(mode `0600`) — the same file the server's `install.sh` credential helper reads
— and `wg` installs/points the URL-scoped git helper
`credential.<base-url>.helper` at it. That is the one location both `git` and
`wg` consume (`wg` itself reads it through `git credential fill`). Re-running
`wg auth register` is idempotent: if the stored token still authenticates and
covers the requested namespace, it reports "already registered" and mints
nothing; `--force` mints a fresh one.

`wg auth register` optionally records the checkout's ed25519 principal key via
`PUT /api/v1/principals/<principal>` (the same registry `wg principal` uses). An
existing identity bound to a different principal is left untouched; use
`--key <file>` to supply one explicitly.

## Residual risks

* **Per-IP limits are per instance.** A fleet of N instances multiplies the
  budget for one source IP (each instance keeps its own window). Behind a
  reverse proxy every caller may share the proxy's TCP address, so the window
  covers all of them; put a rate limiter at the edge if that matters, or rely
  on the invite code as the primary gate.
* **Cross-instance revoke is bounded by `cache_ttl_secs`** (default 30 s, max
  300 s). The revoking instance is immediate; the window is the price of not
  reading the bucket on every request.
* **Client-chosen namespaces are first-come-first-served.** Two callers asking
  for the same namespace share it. The default random name and the invite code
  are the intended shape; a host that lets strangers choose names accepts that
  squatters may take an unused name first.
* **Audit is best effort for the bucket copy.** A successful action is logged
  even when the audit object write fails; the structured server log (stderr) is
  the second copy.
* **Invite codes in `walgit.toml` are plaintext** (like any other secret in a
  config file; use an environment override). The bucket policy stores hashes
  only.

## Bootstrap configuration

```toml
[server.auth.registration]
enabled = true               # serve POST /_auth/register
invite_codes = []            # plaintext here; hashes in the bucket policy
opens_at = 0                 # Unix seconds; 0 = unbounded
closes_at = 0
token_ttl = "24h"            # 60s .. 90d
namespace_prefix = "agent-"  # empty = any valid owner
max_per_ip_per_hour = 5
cache_ttl = "30s"            # cross-instance revocation window, <= 300s
```

These are **bootstrap defaults**: once an admin writes
`host/auth/registration.json`, that object is the effective policy and the block
is ignored until the object is deleted. Enabling registration requires
`server.auth.mode = token` or `oidc` (`mode = none` already grants write to
everyone; validation refuses it).
