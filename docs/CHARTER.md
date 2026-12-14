# CHARTER.md — walgit 的项目协作章程（D1–D79）

> 2026-11-06（D69 同期）：本文件自仓库根 `AGENTS.md` 迁入 `docs/`；根目录的
> `AGENTS.md` 现在是通用协作框架（见其开头的引用），项目特有约定以本文件为准。

This file is the **charter**: who does what, how work is dispatched, what it must pass before it
merges, and where every other document lives (§10). It is deliberately short. The system manual is
`docs/ARCHITECTURE.md`, the decision log is `docs/DECISIONS.md`, the detail behind each gate is
`docs/WORKING_RULES.md`, and release mechanics are `docs/RELEASE.md`.

Reading order: `GOAL.md` (what we want) → `docs/ARCHITECTURE.md` (what the system is) → this file
(how the team works) → `docs/DECISIONS.md` (why it is the way it is, consulted per decision).

> **No backwards compatibility (pre-1.0).** Change the shape and delete the old shape in the same
> change — no aliases, shims, deprecated routes/keys/fields. Only bucket formats (WAL, manifest, log,
> checkpoint protos) stay append-only and replayable. Full text: `docs/WORKING_RULES.md`.

## 0. Parameters

| Parameter | Value |
| --- | --- |
| Project | `walgit` — object-store-backed git host (Rust workspace + React SPA) |
| Repository root | the checkout you are in |
| Main branch (`<MAIN_BRANCH>`) | `main` |
| Member worktrees (`<WORKTREE_ROOT>`) | `.worktrees/<unit>` — a worktree is an identity, never removed (D62) |
| Member branches (`<BRANCH_PREFIX>`) | `feat/<thread>`, created inside the member's worktree, one per card |
| Build (`<BUILD_CMD>`) | `cargo build --workspace --all-targets`; SPA `just web-build` |
| Check (`<CHECK_CMD>`) | `just warnings`, `just clippy`; SPA `pnpm run build` (oxlint `--deny-warnings` + tsc) |
| Test (`<TEST_CMD>`) | `just test`; SPA `just web-test` |
| Integration (`<INTEGRATION_CMD>`) | `just e2e`, `just sim`; everything at once is `just ci` |
| Review (`<REVIEW_CMD/流程>`) | leader review + a `review` approve from a principal other than the author, recorded on `refs/issues/<id>`; review is advice and the leader confirms the merge |
| Rhythm (`<TICK_INTERVAL>`) | no timers: fetch and diff `refs/issues/*` and `refs/inboxes/*` under a supervisor or a timer (D55) |
| Decision model (`<DECISION_MODEL>`) | none — deterministic gates are commands, judgment calls are the leader's |
| Tracker (`<TRACKER>`) | git-native records: `refs/issues/<id>` (work items), `refs/inboxes/<principal>` (messages), `refs/notes/*` (annotations); `scripts/work-record.sh`, `scripts/agent-msg.sh`, `skills/workflow/SKILL.md` (D76/D78) |

## 1. Roles

### Leader (one per project)

- Owns the decomposition: turns a goal into work records (`card.md` on `refs/issues/<id>`) with
  **machine-checkable** acceptance criteria, and keeps the records honest.
- Dispatches each unowned record to a worker and supervises it (launch, timeout, budget, restart, log).
- Reviews the worker's branch/artifact, merges, pushes, and records `accept.md`.
- Escalates to the human for ambiguity, authorization or external input — never guesses.
- **Does not write the patch it reviews.** A leader that wrote a commit is not its reviewer; that
  card's review goes to another worker's principal, or the work waits for a second principal (D59).

### Worker (one per card)

- Works in **its own worktree and its own branch**: `.worktrees/<unit>`, branch `feat/<thread>`
  (D62). One item, one owner, one worktree.
- Reads the record before working (`scripts/work-record.sh log <id>`) and appends artifacts and
  verification evidence to `refs/issues/<id>`. There is no claim protocol: the leader's assignment
  and the existing branch/record serialize the work.
- Reports **every problem to the record** — an error, a red test, a missing dependency, an ambiguity —
  as a record append (`verify.md`, or a note on the record). The record is the only report channel:
  never the console alone, never a side chat.
- **Does not spawn sub-agents**, does not push to `main`, does not merge.

The set of surviving worktrees is the team's physical roster; a retired principal simply stops
receiving work — never `git worktree remove` (D62).

## 2. Delivery flow

1. **File the record** — the leader seeds `refs/issues/<id>` with `card.md`: title, body, owner, and
   acceptance criteria that a command (or a reviewer with the diff) can decide. Pure backlog with no
   owner is still written as a record.
2. **Assign it** — one worker, one worktree, one branch `feat/<id>`. There is no claim; the leader
   serializes the work and the record states the owner.
3. **Work** in your own worktree/branch; append `design`/`artifact`/`verify` records as the work
   advances, and keep every problem on the record.
4. **Hand to review** — push the branch and ask a principal other than the author to review it;
   the target is the exact tip after the leader's main-in merge.
5. **Review** — a principal other than the author judges the diff against the record's acceptance and
   appends a `review` with severity-tagged findings (`file:line` + failure scenario). A review counts
   only for the exact target sha, only if it is the latest review for that target.
6. **Merge** — no Critical/Important finding **and** all acceptance green ⇒ the leader merges
   (local merge → push → one `accept` record). Minor does not block. Anything else routes back to the
   worker as a new artifact revision, or to a fixer; genuine ambiguity is recorded as `needs-human`.

State lives in the record's files and history, not in a separate board projection.
## 3. Acceptance gates (before any merge)

```bash
just warnings      # zero rustc warnings
just clippy        # -D warnings
just test          # fast tier: lib/bins, wildcard crates, server integration
just e2e           # smart HTTP against real git
just sim           # fault-injected cluster over one truth store
just web-test      # SPA unit tests; plus `pnpm run build` for oxlint + tsc
```

A change touching `smart.rs`, receive/upload-pack, publish, sync, leases, checkpoints or bundles
also carries a round-trip note per `docs/ROUNDTRIPS.md`. A change touching the SPA also passes
`just web-build`. A release runs all of the above as `just ci`.

Blocking, on top of the commands:

- new behaviour has tests; a defect fix has a regression test;
- no deleted, skipped or weakened test to make the pipeline green;
- a user-visible surface (CLI command/flag, workflow) updates `web/SKILL.md` and
  `skills/walgit/SKILL.md` in the same change, and `scripts/check-skill-covers-cli.sh` stays green;
- cross-crate contracts, config keys and protocol docs move with the code (`docs/CONTRACT.md`,
  `walgit.example.toml`);
- the clippy gate is part of the merge bar even while CI keeps its job `continue-on-error`
  (`docs/WORKING_RULES.md`).

## 4. Rhythm

There is no scheduler. The leader advances the work by reading the records — fetch and diff
`refs/issues/*` and `refs/inboxes/*` under a supervisor or a timer — and by dispatching what is
unowned. Instance state is local and disposable; durable truth is those refs. A held,
long-polling "wait until something changes" request is not an option: refs-level polling is the
observation surface (D55). If a pass finds nothing new, report status; do not re-dispatch the same
item.

## 5. Communication and permissions

- The record is the record. Decisions, blockers, red tests and exceptions go into
  `refs/issues/<id>`; process chatter stays out of it.
- Outward or irreversible acts need the human first: pushing to `github`, cutting a release tag,
  deleting a repository, forcing history (`docs/RELEASE.md` has the release path).
- **No credentials in the conversation, the repository, a card, a commit or a command line.** The
  tokens this project needs already live in their own places (the private `sqb-private` repository,
  the macOS Keychain, environment variables); reference them, never copy them.
- Deletion, force-push and history rewriting are confirmed before execution.

## 6. Tracker and cross-team work

The tracker is git-native, not GitHub: code on `feat/<id>`, one append-only record per work item on
`refs/issues/<id>`, agent messages on `refs/inboxes/<principal>`, annotations on `refs/notes/*`. The
helpers are `scripts/work-record.sh` (`append`/`log`) and `scripts/agent-msg.sh` (`send`/`read`); the
whole protocol is `skills/workflow/SKILL.md`. Repository reads are plain git — `ls-remote`, `fetch`,
filtered clones, `cat-file --batch`, `log`, `diff`, `blame`; the host serves no MCP endpoint (D72).
The mirror's Issues, Wiki, Projects and Discussions are disabled (D46).

Cross-team or cross-repository work is a record too: background, expected result, acceptance,
owner/team, deadline and links in the body; state changes as new record commits with a note. Releases
are a separate, human-driven act — see `docs/RELEASE.md` (D57: refs reach GitHub by hand, and the
mirror is never a resident loop).

## 7. Engineering discipline

The short version; `docs/WORKING_RULES.md` is the authority.

- Small commits, one logical change each, Conventional Commits, each commit buildable.
- `main` is protected: code lands through a member branch and a merge, never by a direct commit.
- Quality gates (§3) run before the merge; a red gate blocks, it is never rerouted.
- Review is by a different principal and names the exact target sha; findings name `file:line` and the
  failure scenario.
- Contracts (protocol, API, config keys, tool schemas) change together with their docs and examples;
  breaking ones need the human.
- New dependencies need a reason; no new auth paths; no `LIST` on a hot path; no silent long work.
- The bucket is the repository — everything else is a cache or a reader of the log
  (`docs/ARCHITECTURE.md` §3).

## 8. Dispatch template (the leader copies this onto a card)

```markdown
你是本项目团队成员（worker）。仓库：<REPO_ROOT>。
工作区/分支（已建好）：.worktrees/<unit>，分支 feat/<thread>。
先读 GOAL.md、docs/ARCHITECTURE.md，以及 docs/DECISIONS.md 中与本任务相关的条目，
再读记录：`scripts/work-record.sh log <id>`（没有 claim 协议，串行化靠派工）。
只在该 worktree 内改动；不 push main、不合并、不派生下级代理。

## 记录
<id、标题、机器可判定的验收标准>

## 边界
<要做什么；明确不做什么；不重叠其他成员的文件>

## 验收
just warnings / just clippy / just test（改到 SPA 加 just web-test；改到 git 协议加 just e2e）。
新增行为有测试，修复缺陷有回归测试。

## 交付
把 artifact/verify 追加到 `refs/issues/<id>`（`scripts/work-record.sh`），再报告：
分支、commit SHA、改动摘要、红→绿证据、运行的命令与结果、剩余风险、记录 commit oid。
```

## 9. Definition of Done

A branch may merge only when:

- [ ] the target behaviour is implemented and nothing outside the card's boundary moved;
- [ ] every gate in §3 is green (including the suites the diff's area demands);
- [ ] new/changed behaviour has tests; a defect has a regression test;
- [ ] docs, examples and config keys that the change touches are updated in the same change;
- [ ] no credential, no debug output on a standard channel, no hard-coded host;
- [ ] review completed by another principal, Critical/Important findings resolved or explicitly
      dispositioned;
- [ ] commits are small, conventional and each buildable;
- [ ] the record carries `accept.md`, or the blocker is on the record.

## 10. Document map (one home per fact — link, don't duplicate)

| Doc | Who / when to read it |
|---|---|
| `GOAL.md` | Everyone, first. What walgit is for, the acceptance table, what we do not optimise for. |
| `docs/ARCHITECTURE.md` | Everyone. Constraints §1, the WAL §2, the principles a PR is judged against §3. |
| `AGENTS.md`（根） | 通用协作框架（子 agent worktree/分支、验收流程的骨架）；本文件是其项目化实例 |
| `docs/DECISIONS.md` | Anyone changing a shape or asking "why is it like this". Every decision in force (D1–D79), append-only. |
| `docs/WORKING_RULES.md` | Anyone running a gate. Test tiers, known-flaky list, clippy/warnings bar, no-backwards-compat banner. |
| `skills/workflow/SKILL.md` | Anyone starting, appending to, reviewing or reading a work item: the git-native record/inbox/notes protocol and the helpers. |
| `docs/D1_PROTOCOL.md`、`docs/D1_CI_PROTOCOL.md` | Archived (DEPRECATED) protocols for the retained `refs/collab/*` data. Not an active interface. |
| `docs/FULL_REVIEW_2026-12-09.md` | Historical 2026-12-09 full audit (baseline `639f0a4`), frozen. Its W-xx work order predates the D1/wg removal (D74–D78); it is not a live tracker or production gate. Current work uses `skills/workflow/SKILL.md` and `refs/issues/<id>`. |
| `docs/RELEASE.md` | Anyone pushing anywhere or cutting a release: remotes, credentials policy, CI signals, the GitHub mirror. |
| `README.md` | The introduction: why (the Cursor lineage), what it does, how it works briefly, running it, invariants. |
| `.github/copilot-instructions.md` | AI coding agents working in this repository (GitHub web/IDE): pointers, workflow, CI reading. |
| `docs/BUNDLE_URI_DESIGN.md` | Anyone touching bundles, the scheduler, base rebuilds, or big-repo clone/fetch UX. Design of record; normative config in §4. |
| `docs/WINDOWS.md` | Developing on a Windows host: prerequisites, test surface, `dev-store` equivalent, NTFS symlink coverage. |
| `docs/TRAY_LINUX_BACKEND.md` | Anyone touching the tray's Linux backend, the glib/gtk dependency chain, or the Dependabot glib advisory. |
| `docs/ROUNDTRIPS.md` | **Anyone touching a protocol that talks to the bucket** (publish, sync, checkpoints, compaction/leases, bundles, remote reader, store backends). Round trips are the cost model; correct is not sufficient. |
| `docs/spec/README.md` | Anyone running `just spec` or auditing the WAL contract: bounded TLA+ models, the contract map, and the open gaps. |
| `docs/POLICY.md` | Anyone touching receive-pack authorization or writing a repo policy. Normative rule language. |
| `docs/LFS.md` | Anyone touching LFS (`lfs.rs`, `lfs_upstream.rs`) or importing a repository whose LFS history lives elsewhere. |
| `docs/INTEGRITY.md` | Anyone touching import, the maintainer's `fsck`/`repair` units, or seeing `connectivity: missing object` on a push. |
| `docs/CONTRACT.md` | When you touch a crate boundary. The cross-crate contract; *extend, don't rename*; code wins where they differ. |
| `docs/reference/cursor-git-at-any-scale.md` | The source design, verbatim. Read once before touching WAL/publish/sync/placement. |
| `docs/patches/README.md` | Git client patches (bundle filter matching) and the gate for advertising filtered bundle families together. |
| `web/API.md` | UI/SDK authors and anyone changing `web/*.rs`. Wire contract, caching rules, SSE envelope, tasks, prefix-first lanes. |
| `web/sdk/README.md` | Users of `repos.js`. |
| `web/README.md` | Frontend engineers changing the React SPA, Vite build, SDK adapter, static assets, loading states. |
| `walgit.example.toml` | Every config key with its default and a comment. Change it with the code. |
| `walgit.standalone.toml` | The one-machine shape: `walgit-server --config walgit.standalone.toml` → `https://walgit.localhost:8080/`. |
| `deploy/nginx.conf.example` | An optional nginx in front; documents the `X-Accel-Redirect` byte-offload contract. |
| `deploy/tray/` | The tray app for a local deployment (macOS ships it inside the DMG): start/stop, update detection, click-to-upgrade. |
| `deploy/windows/` | The Windows installer (Inno Setup): per-user install, autostart; built into releases by `release.yml`. |
| `deploy/linux/` | The linux `.deb` assembly; built into releases by `release.yml`, validated on every PR by `ci.yml`. |
| `deploy/tray/macos/build-dmg.sh` | The macOS release DMG pipeline, run by `release.yml` and reproducible locally. |
| `Containerfile`, `flake.nix` | An OCI image; a Nix package, image and devshell. |
