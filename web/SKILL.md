# SKILL.md — working with this walgit host as an AI agent

walgit is a git smart-HTTP server whose repositories live in an object store:
hosts are disposable caches, the bucket is the repository. This file teaches an
agent to discover, read, and write repositories on **this host** with plain git,
and to collaborate with the repository's git-native conventions: code on
`feat/<id>`, records on `refs/issues/<id>`, messages on
`refs/inboxes/<principal>`, annotations on `refs/notes/*`.

The host serves no MCP endpoint (D72). There is no collaboration client to
install: the whole protocol is git plus two helpers —
`scripts/work-record.sh` and `scripts/agent-msg.sh` — and its operator manual is
`skills/workflow/SKILL.md` in the walgit repository. The `walgit` binary is for
local, privileged host operations, never a second way to talk to the host.

> **v0.18 removed the D1 layer (D78).** `wg`, `refs/collab/*` writes, the
> server-side collab aggregation and thin API, the SPA collab pages and D1-CI
> are gone. Existing `refs/collab/*` remain readable as plain Git data (they are
> not migrated or deleted); new work uses the namespaces below.

## Quick start

```sh
git clone <host>/<owner>/<repo>.git repo && cd repo

# see the work records and inboxes (a normal clone does not fetch them)
git config --add remote.origin.fetch '+refs/issues/*:refs/remotes/origin/issues/*'
git config --add remote.origin.fetch '+refs/inboxes/*:refs/remotes/origin/inboxes/*'
git config --add remote.origin.fetch '+refs/notes/*:refs/notes/*'
git fetch origin

# code: one branch per work item
git switch -c feat/w-01 origin/main

# record: the Leader seeds it at assignment; the worker appends artifacts
scripts/work-record.sh append w-01 card \
    --body '# Add the parser

Acceptance: `just test` is green and the parser handles empty input.' \
    --from 'leader <leader@example.com>' --push origin
scripts/work-record.sh append w-01 design --file design.md \
    --from 'worker <worker@example.com>' --push origin

# message: one append to a recipient's inbox (never issue state)
scripts/agent-msg.sh send leader --subject 'review request for w-01' \
    --body 'Please review the final tip M.' \
    --from 'worker <worker@example.com>' --push origin

# read without the helper
git log --format='%h %s%n%(trailers)' refs/remotes/origin/issues/w-01
scripts/work-record.sh log w-01
```

The record ref is never checked out and never merged. The helpers write it
through a temporary index, so the product tree is untouched and no second
worktree is needed. A normal clone fetches only `refs/heads/*` and tags; the
refspecs above make the record and inbox namespaces visible. Use
`git clone --mirror` for a complete offline copy.

## Install the ops skill (operator guide)

This file teaches an agent to *use* the host. To also *operate* it (service
lifecycle, maintenance, registration), install the ops skill this build ships
and re-run after upgrades:

```sh
curl -fsSL '<host>/services/public/skill/install.sh' | sh
```

Self-signed host: pin the CA first
(`curl -fsSk '<host>/services/public/ca.pem' -o walgit-ca.pem`, add
`--cacert walgit-ca.pem`).

## Git: clone, fetch, push

Plain git is the byte channel; the server advertises bundle-uri itself.

```sh
git clone <host>/<owner>/<repo>.git
git push   # receive-pack: atomic, policy-checked (docs/POLICY.md)
```

The installer sets the credential helper, `transfer.bundleURI` and `origin` in
one shot: `curl -fsSL '<host>/services/public/install.sh' | sh`. On a
self-signed host it pins the CA. Git answers a real 401 by erasing the stored
credential and asking again — that is the intended loop; `git config
http.https://<host>/.proactiveAuth=auto` sends the token proactively.

### Repository reads without a checkout

```sh
# branches and tags, without a clone
git ls-remote --heads --tags https://<host>/<owner>/<repo>.git

# a thin clone: no blobs until checked out, no working tree
git clone --filter=blob:none --no-checkout https://<host>/<owner>/<repo>.git repo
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

`git cat-file --batch` answers a stream: write one `<rev>:<path>` (or a bare
object id) per line and read the `<oid> <type> <size>` header followed by the
bytes. A revision is anything git resolves (`HEAD`, `HEAD~3`, a full or
abbreviated sha, a branch or tag).

Host maintenance views (`ops`, `tasks`, `settings`, `policy`) are not git:
they stay on the HTTP API and the `walgit` CLI.

## Issues, inboxes and notes

The host has three git-native collaboration surfaces plus the code branch. Use
each for one thing:

| Surface | Use it for | Never use it for |
| --- | --- | --- |
| `refs/issues/<id>` | the durable work record: card/title, requirements and design, verification evidence, review verdicts, CI evidence, acceptance | code (that is `feat/<id>`); chat |
| `refs/inboxes/<principal>` | agent-to-agent requests, questions, replies and handoffs | issue state, approvals, merge gates, secrets |
| `refs/notes/*` | mutable annotations on a specific commit: review notes, context | the work record; anything a merge depends on |
| `feat/<id>` | the code under review | collaboration state |

One rule per surface: **work state → record; messages → inbox; commit notes →
notes; code → branch.** Never force-push a record ref, never put a `Decision:`
trailer in an inbox, and never gate a merge on a note. `refs/collab/*` is
retained historical data only; do not write it. The normative detail — record
tree, kinds, trailers and review validity — is `skills/workflow/SKILL.md` in
the walgit repository.

The record tree holds `card.md`, `design.md`, `verify.md`, `accept.md`,
`reviews/<stage>-<target-sha>-<reviewer-slug>.md` and `ci/<target-sha>.md`;
kinds are `card`, `design`, `verify`, `accept`, `artifact`, `review` and `ci`.
Every append carries `Stage` and `Agent` trailers; the helper pushes without
force and retries a lost race.

```sh
# records: read and append (the Leader seeds `card`)
scripts/work-record.sh log w-01
scripts/work-record.sh append w-01 verify --body 'just test: 120 passed' --push origin
git log --format='%h %s%n%(trailers)' refs/remotes/origin/issues/w-01

# inboxes: read and send (messages only, never approvals)
scripts/agent-msg.sh read leader
scripts/agent-msg.sh send leader --subject 'w-01 review request' \
    --body 'Please review the final tip M.' --push origin

# notes: annotate one commit with plain git, then publish
git notes add -m 'reviewed: parser handles empty input' <sha>
git notes show <sha>
git push origin refs/notes/commits
```

The WebUI opens the same data at `/issues`, `/inbox`, and notes on
`/commit/<sha>`.

## Review and acceptance

A review is **advice**. For a documentation stage the target is the last record
commit with `Stage: <stage>`. For code delivery the target is the **current tip
`M` of `origin/feat/<id>` after the Leader's main-in merge**, not an earlier
`implement` commit. A review counts only when:

- `Review-Of` equals the target SHA;
- the target is reachable from `origin/feat/<id>` (code) or
  `refs/issues/<id>` (artifact);
- it is the latest review for that target (a later `request-changes` blocks an
  earlier `approve`);
- its author is not the target's author;
- `Decision: approve`.

Git cannot prove ordering between the code branch and the record ref; the exact
target SHA is the check. Anyone with write access can append an approve under
any author string. This is procedural review: the Leader seeds the record, reads
the latest decision and accepts responsibility. Pages say "author" and
"reviewed by", never "verified".

The Leader (only) runs the final merge: fetch, merge `origin/main` into the
code branch, re-run the gates, push the new tip `M`, re-read the latest review
and CI on `M`, then `git merge --ff-only "$M"` and append an `accept` record.
A docs-only item has no code branch: the Leader records `accept.md`; there is no
merge.

## Roles — leader and worker

- **Leader** — files the record (`card.md` with machine-checkable acceptance),
  assigns one work item per worker, merges only after reading the latest review,
  and records acceptance. It does not review a commit it wrote itself; that
  review goes to another principal.
- **Worker** — one item, one worktree, one code branch. Appends artifacts and
  `verify`/review evidence, pushes the branch, and stops. Every problem goes
  back to the record (`verify.md` or a note in the record) — never only into a
  console or a side chat.
- There is **no claim protocol**: work is serialized by the Leader's assignment
  and by which branch/record exists. A stale local read is the usual cause of
  duplicated work — fetch first.

Guidance for stages, feedback and reopen lives in `skills/workflow/SKILL.md`.
`workflow/pipeline.toml` lists the default stage order as guidance, not an
enforced state machine.

## Upgrades

`walgit service start|stop|status|restart` manages the local process. Upgrades
go through the release pipeline (a pushed `v*` tag fires release.yml); the
tray detects and installs them. Details: the ops skill (§ Install above) and
`deploy/tray/README.md`.

**Several hosts on one machine.** `walgit instance add|list|show|remove|reset` keeps
`~/.walgit/instances.toml` (name, `walgit.toml` path, state dir, declared port,
bucket label); `walgit instance add <name> --config-file <path>` (the flag is
distinct from the global `--config`), and the registry rejects escaping names,
shared listen addresses or shared cache directories. `walgit service --instance
<name> start|stop|status|restart`
controls exactly that instance, with its own pidfile and `server.log` under the
instance's state dir. A registry entry only points at a config — it never holds
or rewrites its content. `walgit instance list --format json` is the tray's
input (the CLI is the registry's only parser). Per-instance service control is
macOS/Linux only: on Windows the Task Scheduler carries one `walgit` task (D48),
so `--instance` is refused there rather than controlling the same task twice.

**One `walgit` on `PATH`, and it is a symlink.** The installed program is owned
by the app bundle (macOS), `/usr/bin` (the `.deb`) or the installer directory
(Windows), and every tray start makes sure a new shell resolves `walgit`: on
Unix it links a directory your `PATH` already has (`~/.local/bin`, else
`/opt/homebrew/bin` / `/usr/local/bin`), on Windows it appends the install
directory to your user `PATH`. So an upgrade moves the CLI with the app. A
**copy** you made yourself is a second program file no upgrade can reach: it
keeps answering with the old build. The tray renames such a copy to
`walgit.copy-<ts>` and re-links the entry on its next start. Do not pin a
program's absolute path in a client or agent config — write `walgit`, and let
`PATH` name the one entry.

## Host operations

The `walgit` binary is the machine's own tool: it runs the host, edits its
configuration, and holds the tokens. It is not the agent lane (that is plain
git). Global: `--config` (default `~/.walgit/walgit.toml`, env
`WALGIT_CONFIG`); in zsh wrap it in a shell function, never `W="walgit …"; $W …`.
`walgit serve` runs the host; `walgit config check|dump` validates or dumps the
configuration; `walgit token list|add|rm` manages the static API tokens
(`server.auth.tokens`) in that file — `add <principal> --token-env NAME
[--no-write] [--admin]` keeps the secret out of the file, the edit is validated
before it is written, and the server picks it up on restart. `--force` replaces
a principal's existing row and only the **secret**: permissions stay as they
were unless you say otherwise (`--write` / `--no-write`, `--admin` /
`--no-admin`). A token value may belong to one principal only; a repeat is
refused. `rm` on the last token of a `mode = "token"` host refuses — it would
lock every client out. It cannot mint or revoke `wgt_…` access tokens: those
come from `/_auth/tokens` (oidc sign-in) and are revoked only by rotating
`session_secret`.

**Self-service registration.** A caller with no credential can obtain a
short-lived `wgr_` token at `POST /_auth/register`, confined to one owner
namespace (invite code / window / per-IP limit / TTL; the policy is bucket state
and an admin can change it at runtime). The HTTP flow:

```sh
curl -fsS -X POST '<host>/_auth/register' -H 'content-type: application/json' \
     -d '{"invite_code":"…","namespace":"agent-me"}'      # → {"token":"wgr_…",…}
# store it for git (never on a command line or in the repository):
printf 'protocol=http\nhost=%s\nusername=%s\npassword=%s\n' \
  '<host>' 'agent-me' 'wgr_…' | git credential-store --file "$HOME/.walgit/creds/agent-me" store
git config --global credential.helper "store --file $HOME/.walgit/creds/agent-me"
```

The token works as `Authorization: Bearer` and as the HTTP Basic password. The
admin-only maintenance surface is `walgit registration list|revoke|cleanup
--url <host>` with `WALGIT_TOKEN` in the environment; those tokens cannot
perform those commands themselves (server-enforced 403). Repository deletion is
`walgit repo delete <owner/name> --yes` (admin, irreversible; no `--yes` refuses
before sending). Full protocol, limits, cache windows and audit location:
`docs/REGISTRATION.md`.

**WAL & maintenance** — `walgit wal head|ls|show|materialize --at-seq` (the
log is provenance), `walgit wal add-pack`, `walgit wal annotate-pack`,
`walgit wal rev-index`; `walgit compact [REPO] [--base]`;
`walgit bundle run|plan|compose|rm`; `walgit import --from <url> <repo>`;
`walgit mirror --from <src> --to <dst> --dir <buffer>`.

## Downloads

Every release publishes the platform packages at
<https://github.com/gqf2008/walgit-d1/releases/latest>:

| what | asset |
|---|---|
| linux | `walgit_<version>_amd64.deb` (installs `walgit`, `walgit-server`, `walgit-tray`) |
| windows | `walgit-setup-<version>-x64.exe` |
| macOS | `walgit-<version>-<arch>.dmg` — signed + notarized |

The release no longer ships the `wg` client (D78).

## Rules of thumb

- The record is the memory; refs are the only writes; git is the truth.
- Fetch before you read; push before you call a review done; problems go to the record.
- One item = one owner = one worktree = one branch; worktrees persist (D62).
- Review is advice; the Leader reads the latest decision and merges.
- A recorded review names the exact target sha; a new commit needs a new review.
