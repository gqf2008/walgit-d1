import { describe, expect, it, vi } from "vitest";

const shas = Array.from({ length: 150 }, (_, i) => i.toString(16).padStart(40, "0"));
const fanoutRoot = [{ name: "ab", type: "tree", mode: "040000", size: -1, sha: "t".repeat(40) }];

vi.mock("./api", () => ({
  api: {
    refsAll: vi.fn(async () => ({ refs: [{ name: "refs/notes/review", sha: "1".repeat(40) }], more: false })),
    tree: vi.fn(async (repo: string, ref: string, path: string) => {
      if (ref === "refs/notes/broken") throw new Error("unreadable ref");
      if (ref === "refs/notes/missing") return { entries: [] };
      // preferredNoteRef's tests: a small ref that holds two notes
      if (repo.startsWith("pref") && ref === "refs/notes/review") {
        return { entries: shas.slice(0, 2).map((sha) => ({ name: sha, type: "blob", mode: "100644", size: 10, sha: "b".repeat(40) })) };
      }
      if (path === "ab") {
        const n = repo === "fan-small/repo" ? 2 : 3;
        return {
          entries: Array.from({ length: n }, (_, i) => ({ name: `${i}`.padStart(38, "0"), type: "blob", mode: "100644", size: 10, sha: "b".repeat(40) })),
        };
      }
      const flat = shas.map((sha) => ({ name: sha, type: "blob", mode: "100644", size: 10, sha: "b".repeat(40) }));
      if (repo === "flat/repo") return { entries: flat };
      if (repo === "fan-small/repo") return { entries: [fanoutRoot[0]] };
      return { entries: [...flat, ...fanoutRoot] };
    }),
  },
  ApiError: class ApiError extends Error {
    status: number;
    constructor(status: number, message: string) {
      super(message);
      this.status = status;
    }
  },
}));

import { loadNoteEntries, preferredNoteRef } from "./notes";

describe("loadNoteEntries", () => {
  it("knows a flat ref's exact total even when the page is capped", async () => {
    const { entries, total } = await loadNoteEntries("flat/repo", "refs/notes/review", 100);
    expect(entries).toHaveLength(100);
    expect(total).toBe(150);
  });

  it("does not claim an exact total for a fanout it did not fully enumerate", async () => {
    // a separate repo name so the per-ref index memo does not leak between tests
    const { entries, total } = await loadNoteEntries("fan/repo", "refs/notes/review", 100);
    expect(entries).toHaveLength(100);
    expect(total).toBeNull();
  });

  it("reports an exact total when a fanout was fully read below the page size", async () => {
    const { entries, total } = await loadNoteEntries("fan-small/repo", "refs/notes/review", 100);
    expect(entries).toHaveLength(2);
    expect(total).toBe(2);
  });
});

describe("preferredNoteRef", () => {
  it("prefers refs/notes/review when it holds notes", async () => {
    expect(await preferredNoteRef("pref/repo", ["refs/notes/other", "refs/notes/review"])).toBe("refs/notes/review");
  });

  it("survives an unreadable ref and falls back to one that holds notes", async () => {
    expect(await preferredNoteRef("pref2/repo", ["refs/notes/broken", "refs/notes/review"])).toBe("refs/notes/review");
  });

  it("falls back to the first ref when no index is readable", async () => {
    expect(await preferredNoteRef("pref3/repo", ["refs/notes/broken", "refs/notes/missing"])).toBe("refs/notes/broken");
  });
});
