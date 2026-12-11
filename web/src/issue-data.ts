import { api, type Commit, type RefPage } from "./api";
import { messageOf, deriveIssue, type InboxMessage, type IssueDerived } from "./workflow";

/**
 * Data plumbing for the git-native workflow pages: bounded, parallel loads
 * through the read API, cached by `useData` keys. The issues list is
 * O(work items × commits) remote reads — every issue ref costs one commits
 * page (≤ 100 commits); that cost is inherent to deriving state from refs
 * (design §9) and is explained on the page's "How a human reads it" card.
 */

/** branch name → tip sha (for `feat/<id>` presence and the final-tip check). */
export async function loadBranchTips(repo: string, n = 200): Promise<Record<string, string>> {
  const page = await api.refList(repo, "branches", { n });
  const tips: Record<string, string> = {};
  for (const r of page.refs) tips[r.name] = r.sha;
  return tips;
}

/** One issue's events (newest first), bounded by `n` (≤ 100 per the brief). */
export async function loadIssueEvents(repo: string, id: string, n = 100): Promise<{ commits: Commit[]; more: boolean }> {
  const page = await api.commits(repo, `refs/issues/${id}`, "", 0, n);
  return { commits: page.commits, more: page.more };
}

/** The work-item title lives in the card artifact: its first Markdown
 * heading, with an id prefix ("# w-01 — …") stripped. Absent when the record
 * has no card.md; callers fall back to the seed subject. */
export async function loadIssueTitle(repo: string, id: string): Promise<string | null> {
  try {
    const blob = await api.blob(repo, `refs/issues/${id}`, "card.md");
    if (!blob.contents) return null;
    const m = /^#\s+(.+)$/m.exec(blob.contents);
    if (!m) return null;
    return m[1]!.replace(/^[a-z0-9][a-z0-9-]{0,63}\s*[—–-]\s*/i, "").trim() || null;
  } catch {
    return null;
  }
}

/** One issue fully derived (events, title and branch tips in parallel). */
export async function loadIssue(repo: string, id: string): Promise<IssueDerived> {
  const [{ commits, more }, branchTips, title] = await Promise.all([
    loadIssueEvents(repo, id),
    loadBranchTips(repo),
    loadIssueTitle(repo, id),
  ]);
  return deriveIssue(id, commits, more, { branchTips, title: title ?? undefined });
}

/** The ref page of issues, name-sorted; the list pages over it with `after`. */
export function loadIssueRefPage(repo: string, after?: string, n = 50): Promise<RefPage> {
  return api.refsAll(repo, { prefix: "refs/issues", n, after });
}

/** Inbox index: agents with bounded message counts (one commits page each). */
export interface InboxRow {
  name: string;
  agent: string;
  count: number;
  more: boolean;
}

export async function loadInboxIndex(repo: string): Promise<InboxRow[]> {
  // prefix= is a segment prefix and the server appends "/" — use q instead.
  const page = await api.refsAll(repo, { q: "refs/agent-", n: 1000 });
  return Promise.all(
    page.refs
      .filter((r) => r.name.startsWith("refs/agent-") && r.name.endsWith("/inbox"))
      .map(async (r) => {
        const agent = r.name.slice("refs/agent-".length, -"/inbox".length);
        const inbox = await api.commits(repo, r.name, "", 0, 100);
        return { name: r.name, agent, count: inbox.commits.length, more: inbox.more };
      }),
  );
}

/** One agent's messages (newest first), bounded. */
export async function loadMessages(repo: string, agent: string, n = 100, skip = 0): Promise<{ messages: InboxMessage[]; more: boolean }> {
  const page = await api.commits(repo, `refs/agent-${agent}/inbox`, "", skip, n);
  return { messages: page.commits.map(messageOf), more: page.more };
}
