import { describe, expect, it, vi } from "vitest";

const reported = vi.hoisted(() => ({ calls: [] as string[] }));

vi.mock("./data", () => ({
  reportError: (err: unknown, ctx?: string) => {
    reported.calls.push(`${ctx ?? ""}: ${(err as Error).message}`);
  },
}));

vi.mock("./api", () => {
  class ApiError extends Error {
    status: number;
    constructor(status: number, message: string) {
      super(message);
      this.status = status;
    }
  }
  const commits = vi.fn(async (_repo: string, ref: string) => {
    if (ref.includes("w-02") || ref.includes("inboxes/bob")) throw new Error("boom");
    return {
      commits: [
        {
          sha: "1".repeat(40),
          parents: [],
          author: "alice",
          author_email: "a@x",
          author_date: "2026-12-11T10:00:00Z",
          committer: "alice",
          commit_date: "2026-12-11T10:00:00Z",
          subject: "design(w-01): release",
          body: "",
          trailers: [],
        },
      ],
      more: false,
    };
  });
  return {
    ApiError,
    api: {
      refsAll: vi.fn(async (_repo: string, q: { prefix?: string }) => ({
        refs: q.prefix === "refs/issues"
          ? [
              { name: "refs/issues/w-01", sha: "1".repeat(40) },
              { name: "refs/issues/w-02", sha: "2".repeat(40) },
            ]
          : [
              { name: "refs/inboxes/alice", sha: "3".repeat(40) },
              { name: "refs/inboxes/bob", sha: "4".repeat(40) },
              // Legacy namespace, must not match.
              { name: "refs/agent-bob/inbox", sha: "5".repeat(40) },
            ],
        more: false,
      })),
      commits,
      refByName: vi.fn(async (_repo: string, name: string) => {
        if (name.includes("w-02")) {
          throw new ApiError(500, "server error");
        }
        if (name.includes("feat/")) return { name, sha: "a".repeat(40) };
        return { name, sha: "b".repeat(40) };
      }),
      blob: vi.fn(async (_repo: string, _ref: string, path: string) => {
        if (path === "card.md") return { contents: "# w-01 — Make it reproducible", size: 1 };
        return { contents: "", size: 0 };
      }),
    },
  };
});

import { FEED_PAGE, inboxRefs, loadInboxRefs, loadIssuePage, loadIssueTitle, loadMessages, loadNamespaceCount, mergeInboxMessages, type InboxRow } from "./issue-data";

describe("issue-data failure isolation", () => {
  it("drops a failing issue row and keeps the rest of the page", async () => {
    const page = await loadIssuePage("o/r");
    expect(page.rows.map((r) => r.id)).toEqual(["w-01"]);
    expect(page.rows[0]?.title).toBe("Make it reproducible");
    expect(reported.calls.some((c) => c.includes("w-02"))).toBe(true);
  });

  it("keeps the 404 = absent vs other errors distinction for the title", async () => {
    expect(await loadIssueTitle("o/r", "w-01")).toBe("Make it reproducible");
    const { api, ApiError } = await import("./api");
    const blob = api.blob as unknown as { mockRejectedValueOnce: (e: unknown) => void };
    // distinct ids: the resolver memoizes per (repo, id)
    blob.mockRejectedValueOnce(new ApiError(404, "not found"));
    expect(await loadIssueTitle("o/r", "w-03")).toBeNull();
    blob.mockRejectedValueOnce(new Error("server error"));
    await expect(loadIssueTitle("o/r", "w-04")).rejects.toThrow("server error");
  });

  it("keeps the exact inbox namespace and excludes legacy refs", () => {
    const refs = [
      { name: "refs/inboxes/svc-w01", sha: "1".repeat(40) },
      { name: "refs/inboxes-other/y", sha: "2".repeat(40) },
      // Legacy namespace, must not match.
      { name: "refs/agent-x/inbox", sha: "3".repeat(40) },
      { name: "refs/issues/w-01", sha: "4".repeat(40) },
    ];
    expect(inboxRefs(refs).map((r) => r.name)).toEqual(["refs/inboxes/svc-w01"]);
  });

  it("counts a namespace page and reports truncation", async () => {
    const { api } = await import("./api");
    const refsAll = api.refsAll as unknown as { mockResolvedValueOnce: (v: unknown) => void };
    refsAll.mockResolvedValueOnce({
      refs: [
        { name: "refs/inboxes/a", sha: "1".repeat(40) },
        // Legacy namespace, must not match.
        { name: "refs/agent-x/inbox", sha: "2".repeat(40) },
      ],
      more: true,
    });
    await expect(loadNamespaceCount("o/r", "inbox")).resolves.toEqual({ count: 1, more: true });
    expect(api.refsAll).toHaveBeenCalledWith("o/r", { prefix: "refs/inboxes", n: 1000 });
    refsAll.mockResolvedValueOnce({ refs: [{ name: "refs/issues/w-01", sha: "3".repeat(40) }], more: false });
    await expect(loadNamespaceCount("o/r", "issues")).resolves.toEqual({ count: 1, more: false });
  });

  it("loads the ref page first and parses refs/inboxes/<principal>", async () => {
    const { api } = await import("./api");
    const refsAll = api.refsAll as unknown as { mockResolvedValueOnce: (v: unknown) => void };
    refsAll.mockResolvedValueOnce({
      refs: [
        { name: "refs/inboxes/svc-w01", sha: "5".repeat(40) },
        // Legacy namespace, must not match.
        { name: "refs/agent-x/inbox", sha: "6".repeat(40) },
      ],
      more: false,
    });
    const refs = await loadInboxRefs("o/r");
    expect(refs.agents).toEqual(["svc-w01"]);
    expect(refs.refs.map((r) => r.name)).toEqual(["refs/inboxes/svc-w01"]);
    expect(api.refsAll).toHaveBeenCalledWith("o/r", { prefix: "refs/inboxes", n: 1000 });
  });

  it("builds exactly refs/inboxes/<principal>, percent-safe", async () => {
    const { api } = await import("./api");
    const commits = api.commits as unknown as { mock: { calls: unknown[][] } };
    const before = commits.mock.calls.length;
    await loadMessages("o/r", "svc.w_01@example%2Fteam");
    expect(commits.mock.calls[before]?.[1]).toBe("refs/inboxes/svc.w_01@example%2Fteam");
  });

  it("reports that every issue row failed so the page can say so", async () => {
    const { api } = await import("./api");
    const commits = api.commits as unknown as { mockRejectedValue: (e: unknown) => void; mockImplementation: (fn: (repo: string, ref: string) => Promise<unknown>) => void };
    const refsAll = api.refsAll as unknown as { mockResolvedValueOnce: (v: unknown) => void };
    refsAll.mockResolvedValueOnce({
      refs: [
        { name: "refs/issues/w-01", sha: "1".repeat(40) },
        { name: "refs/issues/w-02", sha: "2".repeat(40) },
      ],
      more: false,
    });
    commits.mockRejectedValue(new Error("boom"));
    const page = await loadIssuePage("o/r");
    expect(page.rows).toEqual([]);
    expect(page.failed).toBe(2);
    // restore the default behaviour for later tests
    commits.mockImplementation(async (_repo: string, ref: string) => {
      if (ref.includes("w-02") || ref.includes("inboxes/bob")) throw new Error("boom");
      return {
        commits: [
          {
            sha: "1".repeat(40),
            parents: [],
            author: "alice",
            author_email: "a@x",
            author_date: "2026-12-11T10:00:00Z",
            committer: "alice",
            commit_date: "2026-12-11T10:00:00Z",
            subject: "design(w-01): release",
            body: "",
            trailers: [],
          },
        ],
        more: false,
      };
    });
  });
});

function feedRow(agent: string, dates: string[]): InboxRow {
  return {
    name: `refs/inboxes/${agent}`,
    agent,
    count: dates.length,
    more: false,
    messages: dates.map((date, i) => ({
      commit: {
        sha: `${agent}-${i}`.padEnd(40, "0").slice(0, 40),
        parents: [],
        author: "alice",
        author_email: "a@x",
        author_date: date,
        committer: "alice",
        commit_date: date,
        subject: `${agent} ${i}`,
        body: `body ${i}`,
        trailers: [],
      },
      from: `${agent}@example.invalid`,
      to: "team@example.invalid",
      messageId: `${agent}-${i}@example.invalid`,
      replyTo: null,
      body: `body ${i}`,
    })),
  };
}

const minute = (n: number) => new Date(Date.UTC(2026, 0, 1, 0, n)).toISOString();

describe("inbox feed", () => {
  it("merges several inboxes newest-first", () => {
    const rows = [feedRow("alice", [minute(0), minute(2), minute(4)]), feedRow("bob", [minute(1), minute(3), minute(5)])];
    const { messages, total } = mergeInboxMessages(rows, FEED_PAGE);
    expect(total).toBe(6);
    expect(messages.map((m) => m.commit.commit_date)).toEqual([
      minute(5),
      minute(4),
      minute(3),
      minute(2),
      minute(1),
      minute(0),
    ]);
    expect(messages.map((m) => m.agent)).toEqual(["bob", "alice", "bob", "alice", "bob", "alice"]);
  });

  it("orders mixed UTC offsets by instant, not by the text", () => {
    // 08:00Z, 09:00Z, 11:00Z — the old lexicographic sort put the 08:00Z
    // message first because "10:00:00+02:00" sorts above "09:00:00Z".
    const early = "2026-12-11T10:00:00+02:00";
    const middle = "2026-12-11T09:00:00Z";
    const newest = "2026-12-11T06:00:00-05:00";
    const { messages } = mergeInboxMessages([feedRow("alice", [early, middle]), feedRow("bob", [newest])], FEED_PAGE);
    expect(messages.map((m) => m.commit.commit_date)).toEqual([newest, middle, early]);
    expect(messages.map((m) => m.agent)).toEqual(["bob", "alice", "alice"]);
  });

  it("caps the feed page while keeping the full total", () => {
    const alice = Array.from({ length: 30 }, (_, i) => minute(i * 2));
    const bob = Array.from({ length: 30 }, (_, i) => minute(i * 2 + 1));
    const { messages, total } = mergeInboxMessages([feedRow("alice", alice), feedRow("bob", bob)], FEED_PAGE);
    expect(total).toBe(60);
    expect(messages).toHaveLength(FEED_PAGE);
    expect(messages[0]?.commit.commit_date).toBe(minute(59));
    expect(messages.at(-1)?.commit.commit_date).toBe(minute(10));
  });
});
