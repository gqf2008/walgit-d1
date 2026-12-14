---
name: walgit
description: "Operate a walgit host (object-store-backed Git server): service lifecycle, instances, upgrades, tokens, registration, maintenance, and plain-git reads. Use when the user mentions walgit, a local/self-hosted git host, pushing to/cloning from a walgit host, walgit service lifecycle, instances, registration, push policy, or reading walgit repository state. Collaboration is git-native (refs/issues, refs/inboxes, refs/notes) and its manual is skills/workflow/SKILL.md."
metadata:
  requires:
    bins: ["screen"]
  platform: "macOS / Linux / Windows"
---

# walgit — operate the host

walgit is a Git server whose only durable state is an object-store bucket
(S3/R2/GCS/iobject): one process serves smart HTTP, LFS, bundles and the web UI;
local disk is a cache; there is no database and no primary node. See the host's
`/SKILL.md` for the *consumer* guide (clone recipes, git-native records, HTTP
API); this skill is the *operator* guide.

> **v0.18 removed the D1 layer and the `wg` client (D78).** Collaboration is
> now plain Git: code on `feat/<id>`, records on `refs/issues/<id>`, messages on
> `refs/inboxes/<principal>`, annotations on `refs/notes/*`. The operator manual
> for that workflow is the walgit repository's `skills/workflow/SKILL.md`; the
> helpers are `scripts/work-record.sh` and `scripts/agent-msg.sh`. Existing
> `refs/collab/*` remain readable as plain Git data.

## Downloads

Release assets for every platform live at
<https://github.com/gqf2008/walgit-d1/releases/latest>: the linux `.deb`, the
Windows installer (`walgit-setup-*.exe`), and the signed-and-notarized macOS
DMG (`walgit-<version>-<arch>.dmg`). The `wg` collaboration client is no longer
shipped (D78).

## 1. Service lifecycle (start with this)

```bash
walgit service start     # idempotent; prints "already running (pid …)" or "started"
walgit service status    # state + /healthz + port
walgit service stop
walgit service restart
walgit instance add local --config-file ~/.walgit/local/walgit.toml --port 8081 --bucket teams-acme
walgit instance list [--format json]     # the tray reads this
walgit instance reset                     # a broken registry: move it aside
walgit service --instance local start    # its own pidfile + server.log (macOS/Linux)
```

The `walgit` CLI is a symlink to the installed binary (app bundle / install dir);
user state lives in `~/.walgit/` (`walgit.toml`, `cache/`, `server.log`). Never
copy the binary into the state dir or anywhere else on `PATH`: a copy is a second
program file no upgrade reaches, so it keeps answering with the build it was made
from while the host on the port serves a newer one (`walgit --version` versus
`/healthz`, D65). The tray heals such a copy on its next start — it renames it to
`walgit.copy-<ts>` and re-points the entry — and leaves a note at
`~/.walgit/cli-link-healed.json`. A non-walgit file at that path (a wrapper,
another tool) is never touched.
On **Windows** there is no symlink: the installer appends the install directory
(`%LOCALAPPDATA%\Programs\walgit`) to the **user** PATH (HKCU `Environment`) and
removes that one entry at uninstall. A shell started **after** the install (from
Explorer or the Start menu) therefore finds `walgit` without a full path; a shell
that was already running — or a child of one — keeps the old environment until it
restarts. Deep dives: `deploy/windows/README.md`.

## 2. Host upgrades (tray)

The tray checks for updates **30 seconds after startup and every 30 minutes**; a
Windows installer-managed installation installs a detected release **by itself**
(90 s after detection), while macOS and source checkouts only notify and wait for
the tray menu. `WALGIT_AUTO_UPGRADE=0` pins a machine to manual, and a version
that rolled back once is never auto-retried.

On **macOS the tray is a menu-bar agent** (D63): no Dock icon, no Cmd+Tab entry —
the status item is the menu. When the status item is occluded (full menu bar, the
notch, a full-screen app), the remaining entry point is `open -a walgit-tray`,
which opens the Web UI of the instance the tray is configured for.

- **macOS:** DMG channel — download the release DMG, verify SHA-256 and the
  signed/notarized app, replace the installed app, run the health check, and roll
  back on failure.
- **Windows:** installer channel — download `walgit-setup-<version>-x64.exe`,
  verify its exact SHA-256, then run the helper's silent install followed by
  `walgit.exe --version` and `/healthz` checks; failure rolls back. An
  installation created **before the first build containing this feature** must
  run the installer once manually before tray upgrades work.
- **Linux:** no packaged Release auto-update channel. If the tray runs with a
  configured source checkout (`WALGIT_REPO`, default `~/walgit-repo`), it offers
  **source upgrade** (ff-merge, build, health check, rollback); otherwise upgrade
  through the package/service workflow used to install the host.
- **Before upgrading Windows: stop your own agent lanes.** Any long-running
  `walgit <subcommand>` runs the binary **from the install directory**, and a
  running image cannot be deleted while the installer replaces it (2026-10-01: a
  machine with three lanes' worth of processes sat in the installer's "retry"
  dialog with `DeleteFile error 5`). Installers from the build after that day move
  the four exes aside before copying, so a lane that gets *re-spawned* mid-install
  no longer blocks the upgrade — but stopping them first is still the clean path.

## 3. Repository reads and collaboration — plain git (D72/D78)

The host serves no MCP endpoint (D72) and there is no collaboration client
(D78). Every read below uses git's own credential (a bearer token or a credential
helper), exactly as an ordinary clone does.

```sh
# branches and tags, without a clone
git ls-remote --heads --tags https://<host>/<owner>/<repo>.git

# a thin clone: no blobs until checked out, no working tree
git clone --filter=blob:none --no-checkout https://<host>/<owner>/<repo>.git repo
git -C repo fetch origin '+refs/heads/*:refs/remotes/origin/*' '+refs/tags/*:refs/tags/*'
# ... or a shallow clone when only the tip matters
git clone --depth=1 --filter=blob:none --no-checkout https://<host>/<owner>/<repo>.git repo-tip

# one file at one revision, without checking anything out
printf '%s\n' 'HEAD:path/to/file' | git -C repo cat-file --batch

# history, difference, blame, and the history of one path
git -C repo log --oneline --decorate -n 20 <rev>
git -C repo diff <from>..<to> -- <path>
git -C repo blame <rev> -- <path>
git -C repo log --follow -p -- <path>
```

`git cat-file --batch` reads one `<rev>:<path>` (or bare object id) per line and
answers `<oid> <type> <size>` followed by the bytes. Host maintenance views
(`ops`, `tasks`, `settings`, `policy`) stay on the HTTP API and the `walgit`
CLI; they are not git.

### Work record, inbox and notes

```sh
# records and inboxes are custom refs; a normal clone does not fetch them
git config --add remote.origin.fetch '+refs/issues/*:refs/remotes/origin/issues/*'
git config --add remote.origin.fetch '+refs/inboxes/*:refs/remotes/origin/inboxes/*'
git config --add remote.origin.fetch '+refs/notes/*:refs/notes/*'
git fetch origin
git ls-remote origin 'refs/issues/*' 'refs/inboxes/*'

# append an artifact (the Leader seeds the record with `card`)
scripts/work-record.sh append w-01 design --file design.md --push origin
scripts/work-record.sh log w-01

# send an inbox message
scripts/agent-msg.sh send bob --subject 'review request' --body '…' --push origin
scripts/agent-msg.sh read bob
```

`refs/issues/<id>` is a linear, append-only history of small text files
(`card.md`, `design.md`, `verify.md`, `accept.md`, `reviews/…`, `ci/…`); it is
never checked out and never merged. `refs/inboxes/<principal>` carries messages
only. `refs/notes/*` holds commit annotations. The full protocol — kinds,
trailers, review validity, stages — is `skills/workflow/SKILL.md`.

## 4. What this host stores (read from config, never hardcode)

`walgit.toml` (`~/.walgit/walgit.toml` by default) is the single source of truth: `[server]` (listen,
auth mode, roles), `[store]` / `[store.<backend>]` (bucket, prefix, endpoint, credential env var
names), `[cache]`, `[maintenance]`, `[bundles]`, `[compaction]`. Check it with:

```bash
walgit config --config ~/.walgit/walgit.toml check   # and: dump
walgit repo list                                     # repos visible in the configured store

# static API tokens (server.auth.tokens): list / add / remove
walgit token list                                    # principal, write, admin, secret source (never the secret)
walgit token add alice --token-env WALGIT_TOKEN_ALICE --admin
walgit token add ci --token-stdin --no-write         # read-only robot; secret from stdin
walgit token add ci --token-stdin --force            # rotate ci's secret, keep its permissions
walgit token rm ci
```

`walgit token add|rm` edits `walgit.toml` in place (comments elsewhere kept), validates the resulting
document on its own — `Config::parse_document`, so this shell's `WALGIT__*` env cannot bless a file
that would not boot elsewhere — and only then replaces it atomically; the server reads the list at
start, so restart it. Prefer `--token-env` / `--token-stdin` over `--token`: the literal lands in the
shell history and `ps`. A token is a principal plus `write` (push, default on) and `admin`
(settings/policy, default off). `--force` replaces the secret and **keeps** the replaced row's
permissions unless you pass `--write`/`--no-write` or `--admin`/`--no-admin`; a repeated token value
is refused (first match wins, so the second row would be dead), and `rm` of the last token of a
`mode = "token"` host is refused because it would lock every client out. `wgt_…` access tokens from
`/_auth/tokens` are a different mechanism and cannot be managed here.

Credentials come from the env vars the config names (e.g. `R2_ACCESS_KEY` / `R2_SECRET_KEY`) or the
installer-managed credentials file; never print them.

## 4b. Maintenance & administration

Serving instances are disposable; heavy maintenance runs on a host with real disk
(`maintenance.disk = "ssd"`), same binary and config. The maintainer loop does these
automatically (D22) — the commands below are the manual forms and the repair tools.

**Compaction & bundles.**
```bash
walgit compact --all                    # geometric fold of fresh packs (leased leader)
walgit compact --base <owner/name>      # rebuild the tier-2 base: repack -adb + bitmap +
                                        # commit-graph (weekly VM job; needs the pack set local)
walgit bundle compose <owner/name>      # header ∘ base (server-side compose); run after --base
walgit bundle plan <owner/name>         # slot table: built / missing / unavailable / wrong-host
walgit bundle run [--repo r] [--strategy s]   # build due bundles now
walgit bundle rm <owner/name> <id>...   # drop wrong bundles (CAS) and delete their objects
```

**WAL provenance & pack repair.**
```bash
walgit wal head <owner/name> [--fresh]  # refs-level head seq (no pack sync)
walgit wal ls <owner/name> [--from s] [--to s] / show <owner/name> <seq>
walgit wal materialize <owner/name> --at-seq <n> --out <dir>
walgit wal rev-index <pack-<sha>.idx>   # derive .rev from .idx in seconds
walgit wal annotate-pack <owner/name> <checksum> [--rev f] [--bitmap f] [--commit-graph f]
walgit wal add-pack <owner/name> <pack-<sha>.pack> [--history-of <base>] [--tier 2]
```

**Import / mirror.**
```bash
walgit import <owner/name> --from <git-dir|worktree> [--reuse-packs]
walgit import <owner/name> --from <dir> --direct [--packs <dir> --replace --force]
walgit mirror --from <src-url> --to <dst-url> --dir <bare-buffer> [--ref r] [--once] [--force]
```

**Repository & registration administration.**
```bash
walgit repo create [--object-format sha1|sha256] <owner/name>   # + repo list / repo info <r>
walgit repo policy get|set|clear <owner/name>               # push policy (writes are admin)
walgit repo settings show|set|clear|history <owner/name>    # per-repo TOML (D24)
walgit registration list|revoke|cleanup --url <host>        # admin-only; WALGIT_TOKEN in env
walgit repo delete <owner>/<repo> --url <host> --yes        # admin, irreversible
```

Self-service registration is an HTTP flow, not a client profile:

```bash
curl -fsS -X POST "$BASE/_auth/register" -H 'content-type: application/json' \
     -d '{"invite_code":"…","namespace":"agent-me"}'        # → {"token":"wgr_…"}
printf 'protocol=http\nhost=%s\nusername=%s\npassword=%s\n' "$HOST" "agent-me" "wgr_…" \
  | git credential-store --file "$HOME/.walgit/creds/agent-me" store
git config --global credential.helper "store --file $HOME/.walgit/creds/agent-me"
```

The token works as `Authorization: Bearer` and as the HTTP Basic password. The
admin storage editor is the web UI top-bar「存储配置」entry (the `/setup` page's
configured face, D44/D60).

## 5. Git-native bookkeeping

A work item is a code branch `feat/<id>` plus a record ref `refs/issues/<id>`;
messages go to `refs/inboxes/<principal>`; annotations to `refs/notes/*`.

### Which surface, when

| Surface | Lives at | Use it for | Never use it for |
| --- | --- | --- | --- |
| Work record | `refs/issues/<id>` (linear, append-only) | card, requirements/design, verification evidence, review verdicts, CI evidence, acceptance | code; chat |
| Inbox | `refs/inboxes/<principal>` (linear, append-only) | agent-to-agent requests, questions, replies, handoffs | issue state, approvals, merge gates, secrets |
| Notes | `refs/notes/*` (mutable, per commit) | annotations on a specific commit: review notes, context | the work record; anything a merge depends on |
| Code | `refs/heads/feat/<id>` | the code under review | collaboration state |

The WebUI opens the same data at `/issues`, `/inbox`, and notes on
`/commit/<sha>`.

Inspect the surfaces with plain git (the helpers are read-only on the local
ref, then the remote-tracking ref):

```sh
git log --format='%h %s%n%(trailers)' refs/remotes/origin/issues/w-01
scripts/work-record.sh log w-01
scripts/agent-msg.sh read <principal>
git notes show <sha>
git ls-remote origin 'refs/issues/*' 'refs/inboxes/*'
```

Policy notes for the recommended `policy.json` (docs/POLICY.md; use the host's
real principal spelling, not `svc:`):

- `refs/issues/**` — only the Leader creates, deletes or force-pushes; workers
  only fast-forward-append. A record ref is never force-pushed or rewritten.
- `refs/inboxes/**` — no delete, no force-push; messages only.
- `refs/notes/**` — no delete, no force-push; notes may fast-forward.
- `refs/heads/feat/**` — no delete, no force-push.

The record tree and kinds:

| kind | path | notes |
| --- | --- | --- |
| `card` | `card.md` | the item root; the Leader seeds it |
| `design` | `design.md` | requirements and acceptance criteria |
| `verify` | `verify.md` | verification evidence |
| `accept` | `accept.md` | the Leader's acceptance note |
| `artifact` | `<stage>.md` | `--stage` required |
| `review` | `reviews/<stage>-<target-sha>-<reviewer-slug>.md` | one file per reviewer and target |
| `ci` | `ci/<target-sha>.md` | one verdict per target |

Every commit carries `Stage` and `Agent` trailers. The helpers fetch the remote
tip, build on it, push **without force**, and retry a lost race with bounded
backoff. Rules: the record ref is never checked out or merged; a published
record commit is never rewritten; a review counts only against the exact target
sha, only if its author is not the target's author, and only if it is the latest
review for that target. Identity is the claimed commit author, not a verified
key.

**Roles.** The Leader files the card, assigns one item per worker, merges after
reading the latest review, and records acceptance. The worker owns one worktree
and one branch, appends evidence, and stops after pushing. There is no claim
protocol. See `skills/workflow/SKILL.md` for the full operator manual.

## 6. Listening for events (pull, never push)

The event source is the **WAL** (`PUSH` / `REF_UPDATE` / `COMPACT` / `CHECKPOINT` / `SETTINGS`, strictly
increasing `seq`, replayable). The server does not push: the events bridge, `[events]` config,
`roles = ["events"]`, `events/cursor.json`, `POST /_events/notify` and the D1 watcher were removed (D46/D78).
Pick the cheapest lane and keep your own cursor:

- **Ref tips only** — poll `git ls-remote <remote>` and diff snapshots. For the
  git-native workflow, fetch `refs/issues/*` and `refs/inboxes/*` and diff the
  tips; that is the whole trigger surface.
- **Full WAL stream** — `walgit wal ls <owner/repo> --from <seq> [--to <seq>]` enumerates retained
  entries (`--from` is **inclusive**: advance the cursor to `seq + 1`); `wal ls` prints summaries, use
  `walgit wal show <owner/repo> <seq>` for `created_at` and details; folded+GC'd history needs the
  checkpoint or `walgit wal materialize <owner/repo> --at-seq <seq> --out <dir>`.
- **Web** — JSON endpoints that cannot answer immediately stream the SSE envelope (`text/event-stream`);
  task packets are per instance (unknown id 404, no terminal packet = error) — live narration, not a
  durable subscription.

The pull lanes are **at-least-once**: be idempotent and dedupe by `seq` (WAL) or ref tip + commit oid.
Duplicates are possible; a fact you can still read is never lost. For push semantics
(webhook/IM/queue), add a sidecar that forwards from a pull lane — never from SSE.

Running a **resident** loop that picks up assigned work and acts on it is the
agent's own job: fetch the record and inbox refs, diff against your cursor, and
open work when a new `card`/`artifact` appears. The hook contract is yours; keep
long work out of the fetch loop.

## 7. Known pitfalls

- Keep the binary path free of non-UTF-8 characters (`env::args()` panics).
- Long-running watchers need `screen`/`nohup`: the service lifecycle does not own
  them, and a service restart can orphan them. The **GitHub mirror is not one of
  these** — a release hand-pushes `main` and its tag (`git push github main` +
  `git push github vX.Y.Z`) and the mirror is never run as a loop
  (docs/DECISIONS.md D57).
- A stale local `objects/pack/multi-pack-index` can make pushes fail with a misleading
  `connectivity: … object could not be found`; verify the object with `git cat-file`/`verify-pack`, then
  stop the service and rebuild (or move aside) the index before retrying.
- `[events]` (or `roles = ["events"]`) in `walgit.toml` is a hard parse error since the D46 removal.
- Rotated an object-store credential and the host can no longer reach the bucket? Fix it from the web
  UI's top-bar「存储配置」entry: a `token`-mode instance has no browser sign-in, so the page asks for the admin
  token (the static token in `walgit.toml` or a `wgt_…` access token) and carries it in the bearer lane
  for this tab only (D60). Editing `walgit.toml` by hand and restarting also works.
