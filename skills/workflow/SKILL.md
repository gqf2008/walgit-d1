---
name: workflow
description: "Work a walgit item on plain Git: code on feat/<id>, design/review/CI evidence on refs/issues/<id>, agent messages on refs/inboxes/<principal>. Use when starting, appending to, reviewing, or reading a work item without the D1/wg layer; commands scripts/work-record.sh and scripts/agent-msg.sh plus ordinary git log/show/fetch/push."
metadata:
  requires:
    bins: ["git", "bash", "awk", "sed", "tr", "mktemp", "od", "date", "cut", "grep", "wc", "cat", "sleep", "rm"]
  platform: "macOS / Linux / Windows (Git Bash)"
---

# Git-native agent workflow

This is the whole protocol. There is no claim ref, fold, scheduler or signed
review. A review is **advice**; the Leader confirms and merges. Controls are
claimed authorship, `policy.json` ref protection and the Leader reading the
record.

> This skill is the normative specification and the operator manual.

## 1. The four surfaces

| Surface | What it is | Written by |
| --- | --- | --- |
| Code | ordinary branch `feat/<id>` | the assigned worker |
| Work record | `refs/issues/<id>` (linear, append-only) | the Leader seeds; workers append |
| Agent messages | `refs/inboxes/<principal>` (linear, append-only) | the sender |
| Annotations | `refs/notes/*` (mutable, per commit) | anyone attaching a note |

### Which surface, when

| Surface | Use it for | Never use it for |
| --- | --- | --- |
| `refs/issues/<id>` | one work item's durable record: card/title, requirements and design, verification evidence, review verdicts, CI evidence, acceptance | code (that belongs on `feat/<id>`); chat |
| `refs/inboxes/<principal>` | agent-to-agent requests, questions, replies and handoffs | issue state, approvals, merge gates, secrets |
| `refs/notes/*` | mutable annotations on a specific commit: review notes, context | the work record; anything a merge depends on |
| `feat/<id>` | the code under review | collaboration state |

One line per surface: **work state → record; messages → inbox; commit notes →
notes; code → branch.** Never force-push or rewrite an append-only record ref,
never put a `Decision:` trailer in an inbox, and never gate a merge on a note.
`refs/collab/*` is retained historical data only; do not write it.

`<id>` is a lowercase refname-safe slug: `[a-z0-9][a-z0-9-]{0,63}`. The record
ref is never checked out and never merged. The helpers write it through a
temporary index, so the product tree is untouched and you do not need a second
worktree.

The helpers read the local ref first; when it is absent they read
`refs/remotes/origin/issues/<id>` or `refs/remotes/origin/inboxes/<principal>`,
which the fetch refspec below maintains. A first append/send with no local ref
parents on the remote-tracking tip; `git fetch origin
'+refs/issues/*:refs/issues/*'` copies the refs locally instead.

### Clone / fetch once

A normal clone only follows `refs/heads/*` and tags. Add the record, inbox and
notes refspecs to see them:

```sh
git config --add remote.origin.fetch '+refs/issues/*:refs/remotes/origin/issues/*'
git config --add remote.origin.fetch '+refs/inboxes/*:refs/remotes/origin/inboxes/*'
git config --add remote.origin.fetch '+refs/notes/*:refs/notes/*'
git fetch origin
git ls-remote origin 'refs/issues/*' 'refs/inboxes/*'
```

For a full offline backup use `git clone --mirror` (it fetches every ref).

### One copy-pasteable example per surface

```sh
# code
git switch -c feat/w-01 origin/main

# record: read, then append evidence
scripts/work-record.sh log w-01
scripts/work-record.sh append w-01 verify --body 'just test: 120 passed' --push origin
# equivalent read: git log --format='%h %s%n%(trailers)' refs/remotes/origin/issues/w-01

# inbox: read, then send a message
scripts/agent-msg.sh read leader
scripts/agent-msg.sh send leader --subject 'w-01 review request' \
    --body 'Please review the final tip M.' --push origin

# notes: annotate one commit, then publish (plain git)
git notes add -m 'reviewed: parser handles empty input' <sha>
git notes show <sha>
git push origin refs/notes/commits
```

The WebUI opens the same data at `/issues`, `/inbox`, and notes on
`/commit/<sha>`.

## 2. Record tree layout

```text
card.md                          # the item: title and description
design.md                        # requirements and acceptance criteria
verify.md                        # verification evidence
accept.md                        # optional Leader acceptance note
reviews/<stage>-<target-sha>-<reviewer-slug>.md  # one file per reviewer
ci/<target-sha>.md               # optional CI log summary
```

The default stages are `design`, `implement`, `verify`. Acceptance is the
Leader's merge decision, not a fourth stage; `accept.md` only records it.
`workflow/pipeline.toml` lists the default order and feedback edges as
**guidance**, not an enforced state machine (see §8).

## 3. Start an item

The Leader seeds the record at assignment (only the Leader's token may create
`refs/issues/**` under the recommended policy):

```sh
scripts/work-record.sh append w-01 card \
    --body '# Add the parser

Acceptance: `just test` is green and the parser handles empty input.' \
    --from 'leader <leader@example.com>' --push origin
```

The worker then creates the code branch and claims nothing (there is no claim
protocol; the Leader assigns work):

```sh
git fetch origin
git switch -c feat/w-01 origin/main
```

## 4. Append artifacts

```sh
scripts/work-record.sh append <id> <kind> (--body <text>|--file <path>) \
    [--stage <name>] [--target <sha>] [--decision <d>] \
    [--reviewer <name>] [--conclusion <c>] [--runner <name>] \
    [--log <url|path>] [--supersedes <sha>] [--from <principal>] \
    [--subject <text>] [--author 'Name <email>'] [--push <remote>]
script_output="$(scripts/work-record.sh ...)"   # stdout: the new commit oid
```

Kinds and destination paths:

| kind | path | notes |
| --- | --- | --- |
| `card` | `card.md` | rewrites the path |
| `design` | `design.md` | rewrites; revisions use `--supersedes` |
| `verify` | `verify.md` | rewrites; revisions use `--supersedes` |
| `accept` | `accept.md` | rewrites |
| `artifact` | `<stage>.md` | `--stage` required (e.g. `--stage implement` for `implement.md`); rewrites |
| `review` | `reviews/<stage>-<target-sha>-<reviewer-slug>.md` | `--target`; `--decision` defaults to `comment`; one file per reviewer |
| `ci` | `ci/<target-sha>.md` | `--target`, `--conclusion`; one verdict per target |

`--body <text>` or `--file <path>` is required for every kind. `card`,
`design`, `verify`, `accept` and `artifact` rewrite their fixed path on each
append (use `--supersedes` to record a revision). `review` and `ci` refuse an
existing same-path record: a different reviewer of the same target is a new
file, while the same reviewer and target is refused.

Rules the helper enforces:

- the parent tree is preserved; only the named path is added;
- `review` and `ci` refuse to overwrite an existing same-path record (a new
  target or a different reviewer is a new file);
- `--target` is a 7-64 hex commit sha, never a branch name;
- `..`, absolute paths, binary documents (NUL) and documents over the size
  cap (default 512 KiB, `WORK_RECORD_MAX_BYTES`) are refused;
- a published record commit is never rewritten; `--push` fetches the remote
  tip, builds on it, pushes **without force**, and retries a lost race with
  bounded backoff (`WORK_RECORD_RETRIES`, default 5). Only a
  non-fast-forward/stale race is retried; a policy refusal is not;
- a local ref that is ahead of the remote is built on, so the push
  fast-forwards; only true divergence (unpublished commits on both sides) is
  refused;
- any push failure exits non-zero. The bookkeeping refs
  `refs/work-record/remote/<id>` (and `refs/inbox-msg/remote/inbox` for
  messages) are safe to prune.

The helper writes these trailers, with `Stage` and `Agent` on every commit:

```text
review(w-01): approve final tip

Review-Of: <target sha>
Decision: approve
Reviewer: bob <bob@example.com>
Findings: reviews/verify-<target sha>-<reviewer-slug>.md
Stage: verify
Agent: bob <bob@example.com>
```

```text
ci(w-01): tests

Commit: <final code tip M>
Conclusion: success
Runner: runner-a
Log: https://ci.example/runs/17
Stage: verify
Agent: runner-a <runner-a@example.com>
```

A reopen appends a new artifact with `Supersedes: <old-sha>`; the new artifact
needs its own review. See §5.

## 5. Review and acceptance

For a documentation stage the target is the last record commit with
`Stage: <stage>`. For code delivery the target is the **current tip `M` of
`origin/feat/<id>` after the Leader's main-in merge**, not an earlier
`implement` commit.

```sh
# a reviewer with a different claimed identity:
scripts/work-record.sh append w-01 review \
    --body 'Read the diff and the gates; no findings.' \
    --target "$(git rev-parse origin/feat/w-01)" \
    --decision approve --stage verify \
    --from 'bob <bob@example.com>' --push origin
```

A review counts only when:

- `Review-Of` equals the target SHA;
- the target is reachable from `origin/feat/<id>` (code) or
  `refs/issues/<id>` (artifact);
- it is the **latest** review for that target (a later request-changes blocks
  an earlier approve);
- its author is not the target's author;
- `Decision: approve`.

Git cannot prove ordering between the code branch and the record ref; the
exact target SHA is the check. Anyone with write access can append an approve
under any author string. This is **procedural review**: the Leader reads the
latest decision and accepts responsibility. Pages say "author (claim)" and
"reviewed by (claim)", never "verified".

The Leader (only) runs the final merge:

```sh
git fetch origin
git switch -c feat/w-01 --track origin/feat/w-01
git merge origin/main            # resolve, run the gates, push the new tip
git push origin feat/w-01
M=$(git rev-parse origin/feat/w-01)
# re-read the latest review/CI on M, then:
git switch main && git pull --ff-only
git merge --ff-only "$M"
git push origin main
scripts/work-record.sh append w-01 accept --body 'Merged as M.' --push origin
```

A docs-only item has no code branch: the Leader records `accept.md`; there is
no merge.

## 6. Agent messages

```sh
scripts/agent-msg.sh send bob --subject 'review request for w-01' \
    --body 'Please review the final tip M.' \
    --from 'alice <alice@example.com>' --push origin
# --file <path> replaces --body <text>; --in-reply-to <message-id> and
# --message-id <id> are optional.

scripts/agent-msg.sh read bob [--n 20]   # --n 0 shows all
```

Each message is an empty-tree commit with the envelope in trailers:

```text
message: review request for w-01

Please review the final tip M.

From: alice <alice@example.com>
To: bob <bob@example.com>
Message-ID: <generated or supplied>
Reply-To: <optional parent message-id>
```

Inboxes are messages only: never issue state, approvals or merge gates. Do not
put a `Decision` trailer there. The helper is append-only and uses the same
no-force push/retry discipline. `--message-id` defaults to a generated unique
id. `AGENT_MSG_MAX_BYTES` (default 512 KiB) caps the body and
`AGENT_MSG_RETRIES` (default 5) caps lost-race retries. The helper normalizes
the body to end with one newline; a final non-empty line that looks like
`From:`, `To:`, `Message-ID:` or `Reply-To:` (case-insensitive, optional
whitespace before the colon) is refused as a trailer splice.

## 7. Read without the helper

```sh
git log --format='%h %s%n%b' origin/feat/w-01                  # code
git log --format='%h %s%n%(trailers)' refs/remotes/origin/issues/w-01
git show refs/remotes/origin/issues/w-01:design.md
git log --format='%h %s%n%b' refs/remotes/origin/inboxes/bob
scripts/work-record.sh log w-01
```

The helpers read the local ref first, then the `refs/remotes/origin/...` ref
that the fetch refspec maintains.

The WebUI opens the same data at
`/commits/refs/issues/<id>` and `/commits/refs/inboxes/<principal>`
(`kind: "ref"`); the Issues and Inbox tabs are separate pages.

## 8. Stages are guidance

`workflow/pipeline.toml` names the default stages and feedback edges. It is
not a state machine: Git enforces nothing here, and the Leader decides which
earlier results remain usable after a change. The record preserves every old
review as evidence even after it stops counting for the current target.

## 9. Ref protection

Use a full `policy.json` envelope; a missing file or empty `rules` is
allow-all. The minimum for this workflow:

- `refs/heads/main`: create/update/delete/force-push restricted to leaders;
- `refs/heads/feat/**`: no delete or force-push;
- `refs/issues/**`: only the Leader creates/deletes/force-pushes (agents only
  fast-forward append);
- `refs/inboxes/**`: no delete or force-push;
- `refs/notes/**`: no delete or force-push.

```json
{
  "version": 1,
  "groups": [
    { "name": "leaders", "members": ["alice@example.com"] },
    { "name": "agents",  "members": ["bob@example.com", "carol@example.com"] }
  ],
  "rules": [
    {
      "name": "lock-main",
      "match": { "refs": ["refs/heads/main"] },
      "effect": { "protect": { "restricts": ["create", "update", "delete", "force-push"], "bypass": ["group:leaders"] } }
    },
    {
      "name": "work-code-no-rewrite",
      "match": { "refs": ["refs/heads/feat/**"] },
      "effect": { "protect": { "restricts": ["delete", "force-push"], "bypass": ["group:leaders"] } }
    },
    {
      "name": "issue-record-create-and-no-rewrite",
      "match": { "refs": ["refs/issues/**"] },
      "effect": { "protect": { "restricts": ["create", "delete", "force-push"], "bypass": ["group:leaders"] } }
    },
    {
      "name": "agent-inbox-append-only",
      "match": { "refs": ["refs/inboxes/**"] },
      "effect": { "protect": { "restricts": ["delete", "force-push"], "bypass": ["group:leaders"] } }
    },
    {
      "name": "notes-annotations",
      "match": { "refs": ["refs/notes/**"] },
      "effect": { "protect": { "restricts": ["delete", "force-push"], "bypass": ["group:leaders"] } }
    }
  ]
}
```

Use the host's actual principal spelling in `members`; `svc:` is not a host
spelling — the accepted forms are an exact principal, an `@tag`, or
`group:<name>`. The example uses exact email principals. Only the Leader may
create `refs/issues/**` (the seed); ordinary agents may append (fast-forward
update) but may not create, delete or force-push. Agents may create/update
`refs/heads/feat/**`, but not delete or force-push. The `**` patterns cover
nested refs. A host defect in `policy.rs` can make some patterns fail open;
fix and test it before relying on the policy.

## 10. What is not enforced

Signatures, signed reviews, signed CI, stage order, identity verification and
CI truth. CI commits are self-reported; the Leader runs the gates. The
repository keeps the evidence; the policy protects the refs; neither proves
the content.
