import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";

const fixture = vi.hoisted(() => ({
  record: { commits: [] as unknown[], more: false, meta: { codeTip: null as string | null, title: null as string | null } },
  keys: [] as string[],
}));

vi.mock("@pierre/diffs", () => ({ parsePatchFiles: () => [] }));
vi.mock("@pierre/diffs/react", () => ({ FileDiff: () => null }));
vi.mock("../data", () => ({
  useData: (key: string) => {
    fixture.keys.push(key);
    return fixture.record;
  },
}));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

import { RelatedCi } from "./CommitPage";

const sha = "a".repeat(40);
const ci = (commit: string, conclusion: string) => ({
  sha: "c".repeat(40),
  parents: [] as string[],
  author: "runner",
  author_email: "r@x",
  author_date: "2026-12-11T12:00:00Z",
  committer: "runner",
  commit_date: "2026-12-11T12:00:00Z",
  subject: "ci(w-01): release gates",
  body: "",
  trailers: [
    { key: "Commit", value: commit },
    { key: "Conclusion", value: conclusion },
  ],
});

afterEach(() => {
  cleanup();
  fixture.keys = [];
  fixture.record.commits = [];
});

describe("RelatedCi", () => {
  it("shares the issue-record entry and shows a matching CI conclusion", () => {
    fixture.record.commits = [ci(sha.slice(0, 7), "success")];
    render(<RelatedCi repo="o/r" id="w-01" sha={sha} />);
    expect(fixture.keys).toContain("issue-record:o/r:w-01");
    expect(screen.getByText("wf.commit.ci")).toBeTruthy();
    expect(screen.getByText("success")).toBeTruthy();
  });

  it("omits the row when the CI event targets another commit", () => {
    fixture.record.commits = [ci("b".repeat(7), "success")];
    const { container } = render(<RelatedCi repo="o/r" id="w-01" sha={sha} />);
    expect(container.textContent).toBe("");
  });
});
