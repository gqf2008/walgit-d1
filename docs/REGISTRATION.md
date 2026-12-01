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

**Read and write scope.** The namespace is the token's entire scope: the
principal may read **and** write only repositories whose owner equals the
namespace. A request for another owner answers `403` on every lane (smart HTTP
upload-pack/receive-pack, LFS, bundles, the JSON API, ops/tasks). Anonymous
callers keep the `server.auth.anonymous_read` switch semantics; a registered
token is not anonymous, so it is scoped even when anonymous reading is on. The
owner listing (`GET /api/v1/owners`) and the repo list (`GET /`) are filtered to
the token's namespace. A registered token also cannot mint a `wgt_` access
token: `POST /_auth/tokens` answers `403` when issued tokens are enabled
(`server.auth.session_secret` set), and `501` when they are off — which is the
usual answer in a pure `token`-mode host. `GET /metrics` is admin-only: its
labels name repositories, so a registered (or anonymous) caller cannot scrape
the host's repository names and activity out of it.

**Namespace claim.** A successful registration writes
`host/auth/namespaces/<namespace>` with `PutMode::Create`: the name is claimed
atomically, so two callers cannot both hold it even while neither has a
repository or a principal yet. The claim names the token id; revoking the token
deletes it, and an expired claim is reclaimed by the next probe or by the admin
cleanup. The existence probe and the claim are separate objects, so two
callers can both see a free name before either claims it; the `Create` still
lets exactly one win (the loser answers `400`) — a first-come boundary, not a
correctness hole. A second registration for a name that is claimed, already a
repository owner, or a registered host principal answers `400`.

A namespace **stays taken** after revoke or expiry if the registration also
registered a host principal: `wg auth register --repo` writes the checkout's
ed25519 key as `host/principals/<namespace>`, and a principal is not deleted
by revoke/cleanup. Until it is deleted the name answers `400`; an admin can
delete any principal with `DELETE /api/v1/principals/<namespace>` (a
self-service token can delete only its own, and after revoke it holds none),
after which the namespace is claimable again.

A **corrupt** reservation (`host/auth/namespaces/<ns>` not valid JSON) fails
closed: the name answers `400` and nothing overwrites the object. There is no
runtime repair endpoint; the operator path is to delete that one bucket object
(console or object CLI) and let the next registration claim the name. Cleanup
deletes a reservation after its `expires_at`, or after a one-hour orphan grace
(`created_at + 1h`) when its record never landed — never earlier, because a
claim written by an in-flight registration looks like an orphan until its
record lands.

**Gate order.** Rate limit → namespace *syntax* (valid owner, prefix,
reserved) → invite code → existence probe and namespace claim → issue. Syntax
is judged before the invite so a wrong invite with an invalid namespace is
`400`, not `403`; the existence probe runs **after** the invite, so a caller
without the invite cannot use the endpoint to enumerate owners. Attempts that
reach `register()` count toward the per-IP limit, including a wrong invite; a
body that the HTTP layer rejects (not JSON, over 16 KiB) and a call made while
the window is closed do not.

Failure shapes:

| status | when | body |
| --- | --- | --- |
| `400` | malformed body, invalid/reserved/prefix-mismatched namespace, or a namespace already claimed by a live registration, a repository owner, or a host principal | reason |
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
| `host/auth/namespaces/<namespace>` | the live claim on a namespace: token id, `created_at`, `expires_at` |
| `host/auth/audit/<millis>-<rand>.json` | successful register / revoke / cleanup / policy change; the admin cleanup reclaims objects older than 30 days, so the audit prefix is bounded **whenever an admin runs cleanup** (nothing rotates it automatically) |

The plaintext token is **never stored**: the object key is its SHA-256, which is
also the `id` used by the admin API. Losing the bucket does not leak usable
tokens; the token exists only in the registration response.

## Immediate effects, caches and declared windows

| state | same instance | other instances sharing the bucket | restart |
| --- | --- | --- | --- |
| new registration | immediate (cache primed) | immediate (direct `GET`; cold cache) | persisted |
| revoked token | immediate (writer invalidates its entry) | **≤ `cache_ttl_secs`, default 30 s** | persists |
| policy change (enable/disable/invite/TTL) | immediate (writer invalidates) | **≤ 10 s** (policy cache) | persists |

A **corrupt** policy object fails closed: it is treated as a disabled policy
(`source = "bucket(corrupt)"`) rather than falling back to the config bootstrap,
which could silently re-enable registration. Fix or delete the object to
recover. Policy edits and `reset` are version-guarded CAS operations; an edit
reads the bytes and version in one GET, so two instances editing different
fields keep both changes.

`cache_ttl_secs` is between 1 s and 300 s (config and runtime policy alike: 0
would disable the cache entirely). The auth hot path is one cached lookup by
token hash: a bucket `GET` only on a cache miss. It never lists the prefix.
Live records and negative ("no such token") answers use separate caches, so a
flood of unknown tokens cannot evict the records real clients depend on.
Failures to read the bucket, and a lookup budget that is spent, surface as
`503`/`Unavailable` (never as a `401`, which would make git erase a
possibly-good credential).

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
4. **Namespace confinement (read and write).** A registered principal can
   read/create/push only repositories whose owner equals its namespace
   (`require_read_repo`/`require_write_repo`, plus a fail-closed check at the
   repo dispatch layer), and it is not an admin. A compromised token cannot
   touch another owner's repositories or host settings. The requested namespace
   must honour `namespace_prefix`, so the default `agent-` keeps machine
   accounts visibly separate from human/org owners. A **requested** namespace
   that is already claimed by a live registration, exists as a repository owner,
   or is a registered host principal is refused: a self-service token cannot
   take over an existing or freshly claimed owner (the claim is a `Create` on
   `host/auth/namespaces/<namespace>`, so even the window before the first push
   is covered). Generated names are random and re-rolled on collision. With an
   empty `namespace_prefix`, a generated name still starts with `agent-`; a
   client-requested name may be any valid owner.
5. **Short TTL.** Default 24 h (`token_ttl_secs`); an issued token must be
   renewed by registering again. Expired records are rejected on every lookup
   and reclaimed by the admin cleanup.
6. **Per-IP rate limit.** Default 5 registration attempts per hour per instance,
   in memory; `429` + `Retry-After`. Every attempt that reaches the handler
   counts, including a wrong invite, so an invite code cannot be brute-forced
   without touching the limit. (Two shapes never count: a body the HTTP layer
   rejects with `400` before `register()` runs, and a call answered `403`
   because registration is closed — neither does bucket work.)
   IPv6 callers are aggregated to their `/64` (an IPv4-mapped address is keyed
   as IPv4), so rotating the interface identifier does not reset the budget.
7. **Random names.** With no `namespace` request, the server generates
   `<prefix><16 hex>`, so two anonymous agents cannot collide or guess one
   another's namespace.
8. **Bounded unauthenticated lookups.** A random `wgr_` token is
   attacker-suppliable; an uncached miss would otherwise be one bucket GET.
   Each instance caps uncached token lookups at 500/s (a fixed budget): beyond
   it, the lookup is answered `503` (retryable) until the next second, without
   a bucket read — deliberately **not** `401`, which would make git erase a
   credential that may still be good. Valid tokens normally hit the cache; the
   trade-off is that a flood can briefly throttle legitimate cold lookups. The
   suppression is counted in `walgit_registration_lookup_suppressed_total`.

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

## Upgrade, rollback and mixed versions

The registry is an additive bucket format. Deploy the new server binaries
before any client starts using `POST /_auth/register`. An **older** binary
does not know the `wgr_` prefix: it matches it against its static `tokens` list
and answers `401`, so existing static-token and OIDC clients are unaffected but
newly registered tokens stop working on that instance. Roll back by running the
old binary and revoking the issued records (they remain in the bucket), or by
keeping the new binary on the hosts that serve registering agents. A mixed
fleet during a rolling upgrade is safe for static tokens/OIDC; registration
should be enabled only after every instance that verifies tokens runs the new
code. The policy object is read by the new code only; old binaries ignore it.

## Residual risks

* **Per-IP limits are per instance.** A fleet of N instances multiplies the
  budget for one source IP (each instance keeps its own window). Behind a
  reverse proxy every caller may share the proxy's TCP address, so the window
  covers all of them; put a rate limiter at the edge if that matters, or rely
  on the invite code as the primary gate.
* **Cross-instance revoke is bounded by `cache_ttl_secs`** (default 30 s, max
  300 s). The revoking instance is immediate; the window is the price of not
  reading the bucket on every request. Reuse is immediate on the revoking
  instance: for up to that window another instance may still accept the old
  token, and if the same namespace was re-registered meanwhile, both tokens
  authenticate as that namespace **on that instance** until its cache entry
  expires.
* **Client-chosen namespaces are first-come-first-served, but exclusive.** The
  first caller to claim a name holds it until the token is revoked or expires;
  a squatter can still take an unused name first, which is why the default
  random name and the invite code are the intended shape. A registration that
  is never used still pins its name for the token TTL.
* **Audit is best effort for the bucket copy.** A successful action is logged
  even when the audit object write fails; the structured server log (stderr) is
  the second copy.
* **Invite codes in `walgit.toml` are plaintext** (like any other secret in a
  config file; use an environment override). The bucket policy stores
  **unsalted SHA-256** hashes (not a password KDF): a low-entropy, human-chosen
  code is guessable if the bucket object leaks, and each issued record stores a
  16-hex **fingerprint of the code** for audit correlation, which narrows an
  offline search. Use a long random code if the bucket is not fully trusted.
* **The policy object is re-read every 10 s per instance** on the auth path
  (one small GET). The token record path is cached separately; only cache
  misses reach the bucket, and those are budgeted.
* **The lookup budget is global per instance.** A flood of unknown `wgr_`
  tokens can briefly suppress legitimate cold lookups. Warm tokens and the
  negative cache reduce the impact; a host under sustained attack should also
  rate-limit at the edge.
* **Read isolation depends on every repo lane using the namespace check.**
  The write paths, `require_read_repo` call sites and a fail-closed check in the
  repo dispatcher cover the current surface; a future repo route must use the
  same helper (the dispatcher check is the backstop for routes that go through
  `dispatch_route`, not for a new router mounted elsewhere).
* **CLI credentials on the command line.** `--token` is visible in `ps` and
  shell history; prefer `WALGIT_TOKEN` (the flag exists for compatibility).
* **Invite codes passed as CLI flags are visible too.** `wg auth register
  --invite-code <code>` puts the code in the process
  argv, readable by other local users through `ps` for as long as the command
  runs, and in shell history. Prefer the environment/credential-file form where
  it exists, or treat the code as rotating material.
* **Audit rotation is admin-driven.** Objects older than 30 days are reclaimed
  only when an admin runs the cleanup; a host that never runs it keeps an
  unbounded `host/auth/audit/` prefix (and the audit listing grows with it).
* **The host principal registry is readable host-wide.** `GET
  /api/v1/principals` returns every registered principal's name and public key
  to any caller the read policy allows — including anonymous callers when
  `anonymous_read` is on — because the D1 verification path needs other
  principals' keys, so a registered token can learn which namespaces exist on
  the host.
  Keys are public by design; treat namespace names as non-secret.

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
cache_ttl = "30s"            # cross-instance revocation window, 1s .. 300s
```

These are **bootstrap defaults**: once an admin writes
`host/auth/registration.json`, that object is the effective policy and the block
is ignored until the object is deleted. Enabling registration requires
`server.auth.mode = token` or `oidc` (`mode = none` already grants write to
everyone; validation refuses it). A policy object that stays `enabled` after a
deployment switches to `mode = none` cannot reopen the endpoint: the request
handler refuses with the same closed answer.
