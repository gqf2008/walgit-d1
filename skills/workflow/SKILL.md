---
name: workflow
description: "Work a walgit item on plain Git: code on feat/<id>, design/review/CI evidence on refs/issues/<id>, agent messages on refs/inboxes/<principal>. Use when starting, appending to, reviewing, or reading a work item without the D1/wg layer; commands scripts/work-record.sh and scripts/agent-msg.sh plus ordinary git log/show/fetch/push."
metadata:
  requires:
    bins: ["git", "bash", "awk", "sed", "tr"]
  platform: "macOS / Linux / Windows (Git Bash)"
---

# Git-native agent workflow

This is the whole protocol. There is no claim ref, fold, scheduler or signed
review. A review is **advice**; the Leader confirms and merges. Controls are
claimed authorship, `policy.json` ref protection and the Leader reading the
record.

> `docs/WORKFLOW_GIT_NATIVE.md` is the specification; this skill is the
> operator manual.

## 1. The three namespaces

| What | Where | Written by |
| --- | --- | --- |
| Code | ordinary branch `feat/<id>` | the assigned worker |
| Work record | `refs/issues/<id>` (linear, append-only) | the Leader seeds; workers append |
| Agent messages | `refs/inboxes/<principal>` (linear, append-only) | the sender |

`<id>` is a lowercase refname-safe slug: `[a-z0-9][a-z0-9-]{0,63}`. The record
ref is never checked out and never merged. The helpers write it through a
temporary index, so the product tree is untouched and you do not need a second
worktree.

### Clone / fetch once

A normal clone only follows `refs/heads/*` and tags. Add the record and inbox
refspecs to see them:

```sh
git config --add remote.origin.fetch '+refs/issues/*:refs/remotes/origin/issues/*'
git config --add remote.origin.fetch '+refs/inboxes/*:refs/remotes/origin/inboxes/*'
git fetch origin
git ls-remote origin 'refs/issues/*' 'refs/inboxes/*'
```

For a full offline backup use `git clone --mirror` (it fetches every ref).

## 2. Record tree layout

```text
card.md                          # the item: title and description
design.md                        # requirements and acceptance criteria
verify.md                        # verification evidence
accept.md                        # optional Leader acceptance note
reviews/<stage>-<target-sha>.md  # review findings for one target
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

| kind | path | required flags |
| --- | --- | --- |
| `card` | `card.md` | — |
| `design` | `design.md` | — |
| `verify` | `verify.md` | — |
| `accept` | `accept.md` | — |
| `artifact` | `<stage>.md` | `--stage` |
| `review` | `reviews/<stage>-<target-sha>.md` | `--target`, `--decision` |
| `ci` | `ci/<target-sha>.md` | `--target`, `--conclusion` |

Rules the helper enforces:

- the parent tree is preserved; only the named path is added;
- `review` and `ci` refuse to overwrite an existing target-named path (a new
  target means a new file);
- `..`, absolute paths, binary documents (NUL) and documents over the size
  cap (default 512 KiB, `WORK_RECORD_MAX_BYTES`) are refused;
- a published record commit is never rewritten; `--push` fetches the remote
  tip, builds on it, pushes **without force**, and retries a lost race with
  bounded backoff (`WORK_RECORD_RETRIES`, default 5);
- any push failure exits non-zero.

The helper writes these trailers, with `Stage` and `Agent` on every commit:

```text
review(w-01): approve final tip

Review-Of: <target sha>
Decision: approve
Reviewer: bob <bob@example.com>
Findings: reviews/verify-<target sha>.md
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
git switch feat/w-01
git merge origin/main            # resolve, run the gates, push the new tip M
git push origin feat/w-01
# re-read the latest review/CI on M, then:
git switch main && git pull --ff-only
git merge --ff-only M
git push origin main
scripts/work-record.sh append w-01 accept --body 'Merged as M.' --push origin
```

A docs-only item has no code branch: the Leader records `accept.md`; there is
no merge.

## 6. Agent messages

```sh
scripts/agent-msg.sh send bob --subject 'review request for w-01' \
    --body 'Please review the final tip M.' \
    --from 'alice <alice@example.com>' [--in-reply-to <message-id>] \
    [--push origin]

scripts/agent-msg.sh read bob [--n 20]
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
no-force push/retry discipline.

## 7. Read without the helper

```sh
git log --format='%h %s%n%b' origin/feat/w-01                  # code
git log --format='%h %s%n%(trailers)' refs/remotes/origin/issues/w-01
git show refs/remotes/origin/issues/w-01:design.md
git log --format='%h %s%n%b' refs/remotes/origin/inboxes/bob
scripts/work-record.sh log w-01
```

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
allow-all. The minimum:

- `refs/heads/main`: create/update/delete/force-push restricted to leaders;
- `refs/heads/feat/**`: no delete or force-push;
- `refs/issues/**`: only the Leader creates/deletes/force-pushes (agents only
  fast-forward append);
- `refs/inboxes/**`: no delete or force-push;
- `refs/notes/**`: no delete or force-push.

The exact JSON is in `docs/WORKFLOW_GIT_NATIVE.md` §8. Use the host's real
principal spelling (`group:<name>`, `@tag`, or an exact principal), not
`svc:`. A host defect in `policy.rs` can make some patterns fail open; fix and
test it before relying on the policy.

## 10. What is not enforced

Signatures, signed reviews, signed CI, stage order, identity verification and
CI truth. CI commits are self-reported; the Leader runs the gates. The
repository keeps the evidence; the policy protects the refs; neither proves
the content.
