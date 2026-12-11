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
    if (ref.includes("w-02") || ref.includes("agent-bob")) throw new Error("boom");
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
              { name: "refs/agent-alice/inbox", sha: "3".repeat(40) },
              { name: "refs/agent-bob/inbox", sha: "4".repeat(40) },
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

import { loadInboxIndex, loadIssuePage, loadIssueTitle } from "./issue-data";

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
    blob.mockRejectedValueOnce(new ApiError(404, "not found"));
    expect(await loadIssueTitle("o/r", "w-01")).toBeNull();
    blob.mockRejectedValueOnce(new Error("server error"));
    await expect(loadIssueTitle("o/r", "w-01")).rejects.toThrow("server error");
  });

  it("drops a failing inbox row instead of rejecting the index", async () => {
    const rows = await loadInboxIndex("o/r");
    expect(rows.map((r) => r.agent)).toEqual(["alice"]);
  });
});
