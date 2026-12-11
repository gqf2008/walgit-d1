import { describe, expect, it, vi } from "vitest";

const shas = Array.from({ length: 150 }, (_, i) => i.toString(16).padStart(40, "0"));
const fanoutRoot = [{ name: "ab", type: "tree", mode: "040000", size: -1, sha: "t".repeat(40) }];

vi.mock("./api", () => ({
  api: {
    refsAll: vi.fn(async () => ({ refs: [{ name: "refs/notes/review", sha: "1".repeat(40) }], more: false })),
    tree: vi.fn(async (repo: string, _ref: string, path: string) => {
      if (path === "ab") {
        return {
          entries: Array.from({ length: 3 }, (_, i) => ({ name: `${i}`.padStart(38, "0"), type: "blob", mode: "100644", size: 10, sha: "b".repeat(40) })),
        };
      }
      const flat = shas.map((sha) => ({ name: sha, type: "blob", mode: "100644", size: 10, sha: "b".repeat(40) }));
      return { entries: repo === "flat/repo" ? flat : [...flat, ...fanoutRoot] };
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

import { loadNoteEntries } from "./notes";

describe("loadNoteEntries", () => {
  it("knows a flat ref's exact total even when the page is capped", async () => {
    const { entries, total } = await loadNoteEntries("flat/repo", "refs/notes/review", 100);
    expect(entries).toHaveLength(100);
    expect(total).toBe(150);
  });

  it("does not claim an exact total for a fanout it did not enumerate", async () => {
    // a separate repo name so the per-ref index memo does not leak between tests
    const { entries, total } = await loadNoteEntries("fan/repo", "refs/notes/review", 100);
    expect(entries).toHaveLength(100);
    expect(total).toBeNull();
  });
});
