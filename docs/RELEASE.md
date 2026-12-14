# walgit — where the repository lives, and how releases ship

> Split out of `AGENTS.md` on 2026-11-05 (the old "Where this repository lives",
> §6.3 and §6.4). Read it before pushing anywhere or cutting a release.

## Where this repository lives

- **Canonical: walgit** — `origin = http://127.0.0.1:8081/gqf2008/walgit.git`. Work records are
  plain Git on `refs/issues/<id>` (messages on `refs/inboxes/<principal>`); a review is advice and
  the Leader's recorded acceptance is the merge gate — all on the walgit origin, not GitHub.
- **GitHub is the release pipeline** — `github = gqf2008/walgit-d1`. **Releases go through GitHub Actions, and
  their refs get there by hand**: after `main` and the tag are on walgit, `git push github main` and
  `git push github vX.Y.Z` — nothing else carries them, and pushing the tag is what fires
  `.github/workflows/release.yml` (build linux/windows/macOS, changelog from Conventional Commits, GitHub
  Release). The `~/.walgit/sync-to-github.sh` mirror is **not** part of the
  release path: **never run it as a resident loop** — not a `screen`/watch loop, not a
  launchd/Task-Scheduler/cron job (one was installed 2026-09-29 and removed 2026-09-30; D57): a loop makes
  releases land without anyone deciding to publish them, and it pushes branch deletions while nobody is
  watching. Outside that release path nothing is pushed and nothing is mirrored by default: feature branches
  stay on walgit (below: Releases and Actions keep working; the pre-2026-09-16 PR history stays as history).
- **Release push credentials are not in this repository.** Only the `gqf2008` account can push to
  `gqf2008/walgit-d1`; its token lives in the private `sqb-private` repository at
  `secrets/keychain/github-gqf2008-oauth.txt` (also served by the macOS Keychain entry
  `GitHub - https://api.github.com`). The normally active `gh` account (`aerodesk-io`) has only `pull` on
  the mirror, so `403 Permission … denied to aerodesk-io` on a release push means "authenticate as
  gqf2008", not "retry". Never copy the token itself into this repository, an issue, a commit or a
  command line.
- The deep CI matrix still runs on the GitHub mirror's Actions (its secrets live there); walgit holds the
  code and the collaboration history. The mirror's **Issues, Wiki, Projects and Discussions are disabled**
  (2026-09-16): for collaboration it keeps only PR history (by project policy — GitHub does not enforce it)
  and Releases, while Actions/Security keep their CI/release jobs. `fork` (`gqf2008/walgit-1`) and `upstream`
  (`tobi/walgit`) are historical references — never push to them.
- The mirror tool is `~/.walgit/sync-to-github.sh`. It is **not** how releases ship and it is not to be run as
  a loop (D57); it mirrors every `refs/heads/*` and `refs/tags/*`, never `refs/collab/*`, and deletes GitHub
  branches walgit no longer has (GitHub's default branch excepted), which is exactly why it must stay a
  deliberate, watched act. If it is ever run for a one-off repair, run it by hand, never two syncs at once
  (there is no lock, and concurrent runs race the same refs).

## Reading CI signals

The CI workflow posts a **summary comment** on every PR (posted by the `summary` job in
`ci.yml`); treat it as authoritative, not raw job colors:

- **Clippy is a real signal** (issue #1 debt cleared 2026-09-03): a red `clippy (known-red
  debt)` job means the PR itself introduced warnings — fix before merging. The job's
  `continue-on-error` is historical and stays only until the ruleset requires the check.
- **Expected flaky — rerun once**: tests on the known-flaky list (`docs/WORKING_RULES.md`) may fail once;
  the sim/e2e/fast-tier/server-integration steps auto-rerun once (the windows leg's
  fast-hermetic and server-integration steps included, issue #141), and a second failure
  is a regression.
  A summary line reading `real red (already rerun once): <step>` means the failing step
  already survived its built-in retry: rerun by hand, don't treat it as a flake.
- **Real red**: anything else — investigate before merging.

## Governance and releases

- The **GitHub mirror's** `main` is protected by a ruleset — live shape, verified 2026-09-30:
  `pull_request` (0 required approvals), `deletion`, `non_fast_forward`, `required_linear_history`,
  and **no required status checks**; the repository-admin role carries `bypass_mode: always`, which is
  what lets a release push `main` directly. The canonical `main` lives in walgit and is moved by the
  Leader's recorded acceptance on `refs/issues/<id>` plus a direct push to `origin`; GitHub's copy
  follows by hand (`git push github main`, D57).
- Design decisions and Q&A: historically GitHub **Discussions** (Announcements/General/
  Ideas/Polls/Q&A/Show and tell); discussions are disabled on the mirror now — put the "why"
  on the work record (`refs/issues/<id>`) or an agent inbox (`refs/inboxes/<principal>`) instead.
- Vulnerabilities: private reporting (SECURITY.md) + Dependabot security updates +
  CodeQL scanning on PRs (results in the Security tab).
- Releases: tag `v*` triggers `release.yml` (builds the linux `.deb`, the Windows
  installer, and the signed/notarized macOS DMG, changelog from Conventional
  Commits, attaches to `gh release`; `workflow_dispatch` runs the same packaging
  path as a signing dry run and skips publication; re-pushing an existing tag
  re-attaches fresh artefacts). One installer per platform, no raw walgit
  binaries (issue #108): the `.deb`, the Windows setup executable and the
  signed/notarized macOS DMG are the only release artefacts. The standalone
  `wg` client is no longer shipped — it is not part of any package and no
  per-platform tarball/zip archives are published. Versioning is semantic;
  milestone `v0.1` is the first release target. A release is also a work
  unit: create a `refs/issues/<id>` record with the release checklist.
- Linux package runtime (`release.yml` Linux leg): the `.deb` targets the
  Debian/Ubuntu x86_64 family (Ubuntu 22.04+, glibc 2.35). `walgit` and
  `walgit-server` are built for `x86_64-unknown-linux-musl` and linked
  statically (no `NEEDED` libc, no ELF interpreter, no `GLIBC_*` version
  needs), so they are glibc-independent within that package family and
  independent of the runner's glibc. `walgit-tray` stays glibc-linked on
  purpose: winit (`x11-dl`, `wayland-sys`) dlopens the desktop's
  X11/Wayland libraries at runtime, and a musl-static binary resolves
  `dlopen` to musl's stub ("Dynamic loading not supported"). It is built
  inside an `ubuntu:22.04` container so the shipped tray requires at most
  glibc 2.35; it also needs a desktop session with X11 or Wayland and a
  StatusNotifier host. The `.deb` declares `Depends: libc6, libgcc-s1` for
  the tray; the two musl binaries use neither library.
  The release job verifies the staged payload before assembling the `.deb`:
  `file`/`readelf` assert `walgit` and `walgit-server` are static (no
  `NEEDED` entries, no `PT_INTERP`, no `GLIBC_*` version needs), both
  `--version` outputs contain the release version, and the tray's required
  `GLIBC_*` versions are <= 2.35. After packaging, the job extracts the
  `.deb` in a fresh `ubuntu:22.04` container, checks its declared deps are
  present, runs both `--version` commands, and runs the tray with
  `WALGIT_BOOTSTRAP_ONLY=1` (returns before the winit loop), failing on any
  non-zero exit. The musl build is release-only (tag / `workflow_dispatch`),
  not part of the PR fast tier.

- **D67** **Agents are told one interface: MCP. The HTTP API stays, undocumented in SKILL.md
  (2026-11-01, cc-ai-mcp-only-interface).** The host keeps its JSON API (`/{o}/{r}/api/…`) — it is
  the browser's lane, the SDK's lane, and what the retired host MCP projection used to mirror (D64;
  endpoint removed by D72) — but the agent-facing documents
  (`web/SKILL.md`, `skills/walgit/SKILL.md`) no longer describe it as a way to *interact*: no
  endpoint paths, no query recipes, no "POST to …" instructions. An agent reads, writes, watches and
  reports through plain Git: records on `refs/issues/<id>`, messages on
  `refs/inboxes/<principal>` (D72 made repository reads `git`; D78 removed the MCP surface);
  `git` moves bytes; the `walgit` binary is for what a client cannot do from
  outside — minting an identity, signing an entry when no signer is available, the fold, host
  operations. Both SKILL.md files therefore state the same thing at their head: *git is the
  interface, the CLI is for local/privileged acts* (D72 later made repository reads plain git and
  removed the host endpoint; D78 moved collaboration to plain Git refs). The normative protocol docs (`docs/D1_PROTOCOL.md`,
  `docs/D1_CI_PROTOCOL.md`), `web/API.md` and the SPA's API page keep documenting the HTTP surface —
  "undocumented in the agent guide" is a documentation boundary, never a deprecation, and no endpoint
  may be removed on the strength of this decision: an MCP tool was a projection of an endpoint that
  had to keep working for browsers, edges and scripts (D72 removed that projection, not the
  endpoints themselves). The one CLI group kept in `web/SKILL.md` in
  fact-shaped form is `walgit repo …`, for a shell or CI job that is not an MCP client, and it was
  explicitly "same answers, prefer MCP" until D72 retired the agent projection.
