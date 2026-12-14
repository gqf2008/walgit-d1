import type { Commit, CommitTrailer } from "./api";

/**
 * Client-side derivation for the git-native workflow pages
 * (skills/workflow/SKILL.md §3–§5). Everything here is a pure function of
 * the data the read API already serves: commit subjects name their event kind
 * (`design(<id>):` …), trailers carry the envelope, and an issue's state is a
 * replay of its ref — nothing is stored anywhere else.
 */

export type EventKind = "card" | "design" | "verify" | "accept" | "review" | "ci" | "artifact";

export interface IssueEvent {
  commit: Commit;
  /** "plain" = an ordinary commit (no typed subject prefix). */
  kind: EventKind | "plain";
  /** The `(<id>)` captured by a typed subject prefix, else null. */
  id: string | null;
  /** Trailers as `key → value` (trimmed; the first occurrence of a key wins). */
  trailers: Record<string, string>;
}

const KIND_RE = /^(card|design|verify|accept|review|ci|artifact)\(([^)\s]+)\):\s*/i;

/** Split a subject into its typed prefix and the rest (`design(w-01): x`). */
export function parseSubject(subject: string): { kind: EventKind | "plain"; id: string | null; rest: string } {
  const m = KIND_RE.exec(subject);
  if (!m) return { kind: "plain", id: null, rest: subject };
  return { kind: m[1]!.toLowerCase() as EventKind, id: m[2]!, rest: subject.slice(m[0].length) };
}

export function eventOf(commit: Commit): IssueEvent {
  const { kind, id } = parseSubject(commit.subject);
  const trailers: Record<string, string> = {};
  for (const t of commit.trailers ?? []) {
    const k = t.key.trim();
    if (!(k in trailers)) trailers[k] = t.value.trim();
  }
  return { commit, kind, id, trailers };
}

/**
 * OID equality for trailer values: full (40-hex SHA-1 / 64-hex SHA-256) and
 * abbreviated (≥7 hex) forms name the same object when one is a prefix of the
 * other. Values shorter than 7 are never matched (a short prefix could collide;
 * true ambiguity cannot be detected from one value without the full OID list).
 */
export function sameOid(a: string | null | undefined, b: string | null | undefined): boolean {
  if (!a || !b) return false;
  const x = a.trim().toLowerCase();
  const y = b.trim().toLowerCase();
  if (!x || !y) return false;
  if (x === y) return true;
  if (!/^[0-9a-f]{7,64}$/.test(x) || !/^[0-9a-f]{7,64}$/.test(y)) return false;
  return x.startsWith(y) || y.startsWith(x);
}

/** Case-insensitive trailer lookup (`Stage` and `stage` are the same key). */
export function trailerOf(event: IssueEvent, key: string): string | undefined {
  const k = key.toLowerCase();
  for (const [name, value] of Object.entries(event.trailers)) {
    if (name.toLowerCase() === k) return value;
  }
  return undefined;
}

// ---- issue derivation ---------------------------------------------------------

export type DecisionState =
  | { state: "confirmed"; merge: IssueEvent }
  | { state: "advice"; review: IssueEvent; verdict: string }
  | { state: "awaiting" };

export interface CiState {
  event: IssueEvent;
  conclusion: string;
  /** The commit the CI run bound itself to (`Commit:` trailer). */
  commit: string | null;
  runner: string | null;
  log: string | null;
  /** True when the bound commit is the merged tip (or the branch tip). */
  onFinalTip: boolean;
}

export interface IssueDerived {
  id: string;
  /** Work-item title: the oldest fetched event's subject without its prefix. */
  title: string;
  /** Claimed author of the seed event. */
  author: string;
  /** Newest event's commit date (ISO). */
  updated: string;
  /** Events as fetched — newest first. */
  events: IssueEvent[];
  /** Events in the fetched page (>= the real count when `more`). */
  count: number;
  more: boolean;
  merged: boolean;
  decision: DecisionState;
  ci: CiState | null;
  /** `feat/<id>` when that branch exists in the fetched branch list. */
  codeBranch: string | null;
  /** Latest `Stage:` trailer on the ref, if any. */
  stage: string | null;
  /** Review advice for the sidebar/card (same event as `decision` when advice).
   * `current` resolves the Review-Of target against what the record can show:
   * true when it is the `feat/<id>` tip or the latest record commit of its
   * `Stage`; false when a newer record commit of that stage exists; null when
   * the target is not in the loaded history (unknown — never "stale"). */
  review: {
    reviewer: string | null;
    verdict: string | null;
    target: string | null;
    findings: string | null;
    current: boolean | null;
  } | null;
}

/**
 * Design §4 target rule: a code review targets the current `feat/<id>` tip
 * (or the merged tip `M`); a documentation-stage review targets the last
 * record commit carrying that stage. A complete record with a code branch
 * whose review target matches none of those is stale (false); a truncated
 * record, or an artifact target not in the loaded page, is unknown (null).
 */
export function reviewIsCurrent(
  target: string | null,
  events: IssueEvent[],
  codeTip: string | null,
  mergeCommit?: string | null,
  more = false,
): boolean | null {
  if (!target) return null;
  if (codeTip && sameOid(target, codeTip)) return true;
  if (mergeCommit && sameOid(target, mergeCommit)) return true;
  const match = events.find((e) => sameOid(target, e.commit.sha));
  if (match) {
    const stage = trailerOf(match, "Stage");
    if (stage) {
      const latest = events.find((e) => (trailerOf(e, "Stage") ?? "").toLowerCase() === stage.toLowerCase());
      return !!latest && sameOid(target, latest.commit.sha);
    }
  }
  // The record is whole and has a code branch: nothing current matches, so the
  // advice described an object that is no longer the target.
  if (!more && codeTip) return false;
  return null;
}

/**
 * `Commit:` of the newest `accept` event, when the Leader recorded one. The
 * helper writes only `Stage`/`Agent` on accept, so this is normally null; the
 * parser tolerates an optional trailer for callers that add it.
 */
function mergeCommitOf(events: IssueEvent[]): string | null {
  const accepted = events.find((e) => e.kind === "accept");
  return accepted ? (trailerOf(accepted, "Commit") ?? null) : null;
}

export interface DeriveOpts {
  /** Tip of `feat/<id>` when that branch exists (else null/absent): code-branch
   * presence, the CI final-tip check and the review-target comparison. */
  codeTip?: string | null;
  /** Work-item title from the card artifact; overrides the subject heuristic. */
  title?: string;
}

/**
 * Derive one issue's state from its (newest-first) commit page. A work item is
 * "merged" when the Leader's `accept` event exists; otherwise the latest
 * review's `Decision` is advice; otherwise it is awaiting review. CI is "on
 * final tip" only when its bound `Commit:` equals the accept event's
 * `Commit:` (when present) or the tip of the code branch.
 */
export function deriveIssue(id: string, commits: Commit[], more: boolean, opts: DeriveOpts = {}): IssueDerived {
  const events = commits.map(eventOf);
  const acceptedEvent = events.find((e) => e.kind === "accept") ?? null;
  const reviewEvent = events.find((e) => e.kind === "review") ?? null;
  const ciEvent = events.find((e) => e.kind === "ci") ?? null;
  const codeTip = opts.codeTip ?? null;
  const codeBranch = codeTip ? `feat/${id}` : null;

  // The seed (first event) is the oldest commit of the ref; it is only in the
  // fetched page when the page holds the whole history.
  const seed = !more && events.length > 0 ? events[events.length - 1] : null;
  const newest = events[0] ?? null;
  const titleFrom = seed ?? newest;
  const title = opts.title ?? (titleFrom ? parseSubject(titleFrom.commit.subject).rest || id : id);

  let decision: DecisionState;
  if (acceptedEvent) decision = { state: "confirmed", merge: acceptedEvent };
  else if (reviewEvent) {
    const verdict = trailerOf(reviewEvent, "Decision") ?? "";
    decision = { state: "advice", review: reviewEvent, verdict };
  } else decision = { state: "awaiting" };

  let ci: CiState | null = null;
  if (ciEvent) {
    const commitTrailer = trailerOf(ciEvent, "Commit") ?? null;
    const mergeCommit = acceptedEvent ? trailerOf(acceptedEvent, "Commit") : null;
    const onFinalTip = !!commitTrailer && (sameOid(commitTrailer, mergeCommit) || sameOid(commitTrailer, codeTip));
    ci = {
      event: ciEvent,
      conclusion: trailerOf(ciEvent, "Conclusion") ?? "",
      commit: commitTrailer,
      runner: trailerOf(ciEvent, "Runner") ?? null,
      log: trailerOf(ciEvent, "Log") ?? null,
      onFinalTip,
    };
  }

  let review: IssueDerived["review"] = null;
  if (reviewEvent) {
    const target = trailerOf(reviewEvent, "Review-Of") ?? null;
    review = {
      reviewer: trailerOf(reviewEvent, "Reviewer") ?? reviewEvent.commit.author,
      verdict: trailerOf(reviewEvent, "Decision") ?? null,
      target,
      findings: trailerOf(reviewEvent, "Findings") ?? null,
      current: reviewIsCurrent(target, events, codeTip, mergeCommitOf(events), more),
    };
  }

  const stage = events.map((e) => trailerOf(e, "Stage")).find((s) => s) ?? null;

  return {
    id,
    title,
    // Truncated history: the seed is not in the page, so the claimed author is
    // unknown — never present the newest event's author as the item's author.
    author: seed?.commit.author ?? "",
    updated: newest?.commit.commit_date ?? "",
    events,
    count: events.length,
    more,
    merged: !!acceptedEvent,
    decision,
    ci,
    codeBranch,
    stage,
    review,
  };
}

/** "merged" → filled, "in review" → warn, "draft" → plain (issues list dot). */
export type IssueDot = "merged" | "review" | "draft";
export function issueDot(d: IssueDerived): IssueDot {
  if (d.merged) return "merged";
  if (d.decision.state === "advice") return "review";
  return "draft";
}

/** Sort issues newest-first by their latest event (stable on the id). */
export function sortIssuesNewestFirst(rows: IssueDerived[]): IssueDerived[] {
  return rows.toSorted((a, b) => {
    const ta = a.updated ? Date.parse(a.updated) : 0;
    const tb = b.updated ? Date.parse(b.updated) : 0;
    return tb - ta || a.id.localeCompare(b.id);
  });
}

/** Substring filter over title/id/author (case-insensitive; empty = all). */
export function filterIssues(rows: IssueDerived[], q: string): IssueDerived[] {
  const needle = q.trim().toLowerCase();
  if (!needle) return rows;
  return rows.filter((r) => `${r.title}\n${r.id}\n${r.author}`.toLowerCase().includes(needle));
}

// ---- inbox messages -----------------------------------------------------------

export interface InboxMessage {
  commit: Commit;
  from: string | null;
  to: string | null;
  messageId: string | null;
  replyTo: string | null;
  /** The message text (the commit body without the envelope trailers). */
  body: string;
}

/** One inbox message = one (usually empty-tree) commit; trailers are the envelope. */
export function messageOf(commit: Commit): InboxMessage {
  const e = eventOf(commit);
  return {
    commit,
    from: trailerOf(e, "From") ?? null,
    to: trailerOf(e, "To") ?? null,
    messageId: trailerOf(e, "Message-ID") ?? null,
    replyTo: trailerOf(e, "Reply-To") ?? null,
    body: commit.body,
  };
}

// ---- commit chips (commits page / issue timeline) -----------------------------

export type ChipTone = "plain" | "ok" | "warn" | "merge";
export interface CommitChip {
  label: string;
  tone: ChipTone;
}

/**
 * Badges for one commit row: the typed subject as a chip, plus verdicts from
 * the trailers (`Decision: approve`, `Conclusion: success`), plus `merge` for
 * a two-parent commit.
 */
export function commitChips(commit: Commit): CommitChip[] {
  const e = eventOf(commit);
  const chips: CommitChip[] = [];
  if (commit.parents.length > 1) chips.push({ label: "merge", tone: "merge" });
  if (e.kind !== "plain") chips.push({ label: e.kind, tone: e.kind === "accept" ? "ok" : "plain" });
  const decision = trailerOf(e, "Decision");
  if (decision) chips.push({ label: decision, tone: decision.toLowerCase() === "approve" ? "ok" : "warn" });
  const conclusion = trailerOf(e, "Conclusion");
  if (conclusion) chips.push({ label: conclusion, tone: conclusion.toLowerCase() === "success" ? "ok" : "warn" });
  return chips;
}

// ---- notes --------------------------------------------------------------------

/** The `git notes` command that prints one note (`refs/notes/commits` is the default ref). */
export function noteCommand(refName: string, sha: string): string {
  const short = sha.slice(0, 7);
  const m = /^refs\/notes\/(.+)$/.exec(refName);
  if (!m || m[1] === "commits") return `git notes show ${short}`;
  return `git notes --ref=${m[1]} show ${short}`;
}

/** Cap an untrusted text body for display (record files are plain text). */
export function capText(text: string, max = 4000): string {
  return text.length > max ? `${text.slice(0, max)}\n…` : text;
}

/** Trailer list → plain object (first wins), for small tables. */
export function trailersOf(list: CommitTrailer[] | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  for (const t of list ?? []) {
    const k = t.key.trim();
    if (!(k in out)) out[k] = t.value.trim();
  }
  return out;
}
