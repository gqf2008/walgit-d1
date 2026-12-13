import { api, ApiError, type Commit, type RefInfo, type RefPage } from "./api";
import { reportError } from "./data";
import { messageOf, deriveIssue, type InboxMessage, type IssueDerived } from "./workflow";

/**
 * Data plumbing for the git-native workflow pages: bounded, parallel loads
 * through the read API, cached by `useData` keys. The issues list is
 * O(work items × commits) remote reads — every issue ref costs one commits
 * page (≤ 100 commits), one card blob and one ref lookup (memoized per repo +
 * branch for the paint); that cost is inherent to deriving state from refs
 * (design §9) and is explained on the page's "How a human reads it" card.
 */

const PREFIX = "refs/issues/";

// Branch tips and cards are name-addressed and reused across a paint (and by
// the record page after a list visit): short TTL memo so one "Older" click
// does not re-fetch 50 lookups. Successful answers are shared; a failure is
// dropped from the memo, so a later caller retries instead of inheriting it.
const memo = new Map<string, { at: number; p: Promise<unknown> }>();
const MEMO_TTL = 15_000;
function cached<T>(key: string, fn: () => Promise<T>): Promise<T> {
  const hit = memo.get(key);
  if (hit && Date.now() - hit.at < MEMO_TTL) return hit.p as Promise<T>;
  const p = fn().catch((e: unknown) => {
    memo.delete(key);
    throw e;
  });
  memo.set(key, { at: Date.now(), p });
  return p;
}

/** Branch page for the commits sidebar (the per-issue question uses refByName). */
export async function loadBranchPage(repo: string, n = 50): Promise<{ refs: RefInfo[]; more: boolean }> {
  const page = await api.refList(repo, "branches", { n });
  return { refs: page.refs, more: page.more };
}

export async function loadBranchList(repo: string, n = 50): Promise<RefInfo[]> {
  return (await loadBranchPage(repo, n)).refs;
}

/** `refs/heads/<branch>` tip, or null when the branch does not exist. A 401 /
 * 5xx still surfaces (only a genuine 404 means "absent"). */
export function loadBranchTip(repo: string, branch: string): Promise<string | null> {
  return cached(`branch-tip:${repo}:${branch}`, async () => {
    try {
      const ref = await api.refByName(repo, `refs/heads/${branch}`);
      return ref.sha;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  });
}

/** One issue's events (newest first), bounded by `n` (≤ 100 per the brief). */
export async function loadIssueEvents(repo: string, id: string, n = 100, skip = 0): Promise<{ commits: Commit[]; more: boolean }> {
  const page = await api.commits(repo, `refs/issues/${id}`, "", skip, n);
  return { commits: page.commits, more: page.more };
}

function escapeRegex(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** The work-item title lives in the card artifact: its first Markdown
 * heading, with the record's own id prefix ("# w-01 — …") stripped. A missing
 * card (404) is "no title"; any other failure surfaces so the caller can
 * report it instead of pretending the record has no card. */
export async function loadIssueTitle(repo: string, id: string): Promise<string | null> {
  return cached(`issue-title:${repo}:${id}`, async () => {
    try {
      const blob = await api.blob(repo, `refs/issues/${id}`, "card.md");
      if (!blob.contents) return null;
      const m = /^#\s+(.+)$/m.exec(blob.contents);
      if (!m) return null;
      const prefix = new RegExp(`^${escapeRegex(id)}\\s*[—–-]\\s*`, "i");
      return m[1]!.replace(prefix, "").trim() || null;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  });
}

/** The optional metadata of one issue: code-branch tip and card title. Failures
 * on either are reported and degrade to null — they must not kill the row. */
export interface IssueMeta {
  codeTip: string | null;
  title: string | null;
}

export async function loadIssueMeta(repo: string, id: string): Promise<IssueMeta> {
  const [branch, title] = await Promise.allSettled([loadBranchTip(repo, `feat/${id}`), loadIssueTitle(repo, id)]);
  const codeTip = branch.status === "fulfilled" ? branch.value : (reportError(branch.reason, `issue ${id} branch`), null);
  const titleVal = title.status === "fulfilled" ? title.value : (reportError(title.reason, `issue ${id} title`), null);
  return { codeTip, title: titleVal };
}

async function deriveOne(repo: string, r: RefInfo): Promise<IssueDerived> {
  const id = r.name.slice(PREFIX.length);
  const [events, meta] = await Promise.allSettled([loadIssueEvents(repo, id), loadIssueMeta(repo, id)]);
  if (events.status === "rejected") throw events.reason;
  const m: IssueMeta = meta.status === "fulfilled" ? meta.value : { codeTip: null, title: null };
  if (meta.status === "rejected") reportError(meta.reason, `issue ${id} metadata`);
  return deriveIssue(id, events.value.commits, events.value.more, { codeTip: m.codeTip, title: m.title ?? undefined });
}

/** One ref page → derived rows. One failed issue (404/5xx) drops that row and
 * reports it; it never rejects the whole page. `failed` lets the caller tell
 * "no issues" from "every row failed to load". */
export async function loadIssuePage(
  repo: string,
  after?: string,
  n = 50,
): Promise<{ rows: IssueDerived[]; refMore: boolean; after?: string; failed: number }> {
  const page = await loadIssueRefPage(repo, after, n);
  const settled = await Promise.allSettled(page.refs.map((r) => deriveOne(repo, r)));
  const rows: IssueDerived[] = [];
  let failed = 0;
  settled.forEach((s, i) => {
    if (s.status === "fulfilled") rows.push(s.value);
    else {
      failed += 1;
      reportError(s.reason, `issue ${page.refs[i]?.name ?? "?"}`);
    }
  });
  return { rows, refMore: page.more, after: page.refs.at(-1)?.name, failed };
}

/** The record page's first load: events and optional meta fetched in parallel
 * (one suspense point, one round-trip). */
export async function loadIssueRecord(
  repo: string,
  id: string,
  n = 100,
): Promise<{ commits: Commit[]; more: boolean; meta: IssueMeta }> {
  const [page, meta] = await Promise.all([loadIssueEvents(repo, id, n, 0), loadIssueMeta(repo, id)]);
  return { ...page, meta };
}

/** The ref page of issues, name-sorted; the list pages over it with `after`. */
export function loadIssueRefPage(repo: string, after?: string, n = 50): Promise<RefPage> {
  return api.refsAll(repo, { prefix: "refs/issues", n, after });
}

/** One inbox's loaded messages, used to build the index feed rows. */
export interface InboxRow {
  name: string;
  agent: string;
  count: number;
  more: boolean;
  /** Newest-first, at most INBOX_PAGE messages. */
  messages: InboxMessage[];
}

/** The refs/inboxes/* names (one page) and the principals they address. */
export interface InboxRefs {
  refs: RefInfo[];
  agents: string[];
  /** The ref page itself was truncated (> 1000 inboxes). */
  more: boolean;
}

/** One commits page per inbox, reused for both the count and the feed. Cost:
 * O(inboxes) requests, ≤ 100 commits (and bodies) kept per inbox. */
export const INBOX_PAGE = 100;

/** Index feed page size. A global "older" cursor would need one cursor per
 * inbox (the commits API pages a single ref), so the feed is bounded and the
 * page says it shows the latest N. */
export const FEED_PAGE = 50;

/** A feed message plus the principal whose inbox it came from. */
export interface FeedMessage extends InboxMessage {
  agent: string;
}

/** Newest-first merge of the messages already loaded for each inbox. Sort by
 * the parsed instant, not the text: commit_date keeps each commit's own UTC
 * offset, so lexicographic order is wrong across offsets. */
export function mergeInboxMessages(rows: InboxRow[], limit = FEED_PAGE): { messages: FeedMessage[]; total: number } {
  const all: FeedMessage[] = [];
  for (const row of rows) for (const m of row.messages) all.push({ ...m, agent: row.agent });
  all.sort(
    (a, b) =>
      Date.parse(b.commit.commit_date) - Date.parse(a.commit.commit_date) ||
      a.commit.sha.localeCompare(b.commit.sha),
  );
  return { messages: all.slice(0, limit), total: all.length };
}

/** Keep only refs in the exact refs/inboxes/ namespace: excludes the legacy
 * refs/agent-<name>/inbox shape and lookalikes such as refs/inboxes-other/*. */
export function inboxRefs(refs: RefInfo[]): RefInfo[] {
  return refs.filter((r) => r.name.startsWith("refs/inboxes/"));
}

/** Exact namespace count for the tab badge and page heroes (one refs page). */
export interface NamespaceCount {
  count: number;
  more: boolean;
}

export async function loadNamespaceCount(repo: string, kind: "issues" | "inbox"): Promise<NamespaceCount> {
  const page = await api.refsAll(repo, { prefix: kind === "issues" ? "refs/issues" : "refs/inboxes", n: 1000 });
  return { count: (kind === "issues" ? page.refs : inboxRefs(page.refs)).length, more: page.more };
}

/** One cheap request for the namespace: enough to paint names and the inbox
 * count before any per-inbox messages are loaded. */
export async function loadInboxRefs(repo: string): Promise<InboxRefs> {
  // The server trims a trailing "/" from prefix= and appends one, so
  // "refs/inboxes" becomes the segment prefix "refs/inboxes/".
  const page = await api.refsAll(repo, { prefix: "refs/inboxes", n: 1000 });
  const refs = inboxRefs(page.refs);
  return { refs, agents: refs.map((r) => r.name.slice("refs/inboxes/".length)), more: page.more };
}

/** One principal's messages (newest first), bounded. */
export async function loadMessages(repo: string, agent: string, n = 100, skip = 0): Promise<{ messages: InboxMessage[]; more: boolean }> {
  const page = await api.commits(repo, `refs/inboxes/${agent}`, "", skip, n);
  return { messages: page.commits.map(messageOf), more: page.more };
}

/** One inbox's newest messages; the index's progressive loader calls this. */
export function loadInboxMessages(repo: string, agent: string, n = INBOX_PAGE): Promise<{ messages: InboxMessage[]; more: boolean }> {
  return loadMessages(repo, agent, n, 0);
}
