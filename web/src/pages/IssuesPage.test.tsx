import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { IssuesPage } from "./IssuesPage";
import type { IssueDerived } from "../workflow";

const issue = (id: string, title: string, updated: string): IssueDerived => ({
  id,
  title,
  author: "alice",
  updated,
  events: [],
  count: 1,
  more: false,
  merged: false,
  decision: { state: "awaiting" },
  ci: null,
  codeBranch: null,
  stage: null,
  review: null,
});

const fixture = vi.hoisted(() => ({
  first: { rows: [] as unknown[], refMore: true, after: "refs/issues/w-02" },
  second: { rows: [] as unknown[], refMore: false, after: "refs/issues/w-03" },
  calls: [] as (string | undefined)[],
  keys: [] as string[],
  tabCount: { count: 3, more: false },
}));

vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r" }) }));
vi.mock("../data", () => ({
  // The hero count comes from the tab's refs count, not the loaded rows.
  useData: (key: string) => {
    fixture.keys.push(key);
    return key.startsWith("tabcount:issues") ? fixture.tabCount : fixture.first;
  },
}));
vi.mock("../issue-data", () => ({
  loadNamespaceCount: () => Promise.resolve({ count: 3, more: false }),
  loadIssuePage: (_repo: string, after?: string) => {
    fixture.calls.push(after);
    return Promise.resolve(after ? fixture.second : fixture.first);
  },
}));
// Interpolate the count param so the hero count is assertable.
vi.mock("../i18n", () => ({
  useI18n: () => ({
    t: (k: string, p?: Record<string, string | number>) => (p && p.n !== undefined ? `${k}:${p.n}` : k),
  }),
}));

afterEach(() => {
  cleanup();
  fixture.calls = [];
  fixture.keys = [];
  fixture.tabCount = { count: 3, more: false };
});

function renderPage() {
  render(
    <MemoryRouter initialEntries={["/"]}>
      <Routes>
        <Route path="*" element={<IssuesPage />} />
      </Routes>
    </MemoryRouter>,
  );
}

describe("IssuesPage", () => {
  it("lists the derived work items, links to the record, and shows the status chips", () => {
    fixture.first.rows = [
      {
        ...issue("w-01", "make the release reproducible", "2026-12-11T12:04:00Z"),
        merged: true,
        decision: { state: "confirmed", merge: { commit: { commit_date: "2026-12-11T12:04:00Z" } } },
        codeBranch: "feat/w-01",
      },
      {
        ...issue("w-02", "bound archive streaming", "2026-12-11T11:18:00Z"),
        decision: { state: "advice", verdict: "request-changes" },
        review: { reviewer: "bob", verdict: "request-changes", target: "a".repeat(40), findings: null, current: false },
        codeBranch: "feat/w-02",
      },
      {
        ...issue("w-03", "a review of an unknown target", "2026-12-11T09:00:00Z"),
        decision: { state: "advice", verdict: "approve" },
        review: { reviewer: "bob", verdict: "approve", target: "c".repeat(40), findings: null, current: null },
        codeBranch: "feat/w-03",
      },
    ];
    renderPage();
    expect(screen.getByText("make the release reproducible")).toBeTruthy();
    expect(screen.getByText("bound archive streaming")).toBeTruthy();
    expect(screen.getByText("make the release reproducible").closest("a")?.getAttribute("href")).toBe("/o/r/issues/w-01");
    expect(screen.getByText("wf.issues.leaderConfirmed")).toBeTruthy();
    // stale advice and unknown targets are never presented as current approvals
    expect(screen.getByText("wf.issues.reviewStale")).toBeTruthy();
    expect(screen.getByText("wf.issues.reviewUnknown")).toBeTruthy();
    expect(screen.queryByText("wf.issues.reviewApprove")).toBeNull();
    expect(screen.getByText("git for-each-ref refs/issues")).toBeTruthy();
  });

  it("reports the exact ref count, with + when the ref page is truncated", () => {
    fixture.tabCount = { count: 157, more: true };
    renderPage();
    expect(screen.getByText("wf.issues.count:157+")).toBeTruthy();
    // The hero reads the same cache key as the repository tab count.
    expect(fixture.keys).toContain("tabcount:issues:o/r");
  });

  it("appends the older page without duplicating or skipping rows", async () => {
    fixture.first.rows = [issue("w-01", "first title", "2026-12-11T12:04:00Z"), issue("w-02", "second title", "2026-12-11T11:00:00Z")];
    fixture.second.rows = [issue("w-03", "third title", "2026-12-11T10:00:00Z")];
    fixture.first.refMore = true;
    fixture.second.refMore = false;
    renderPage();
    // Two loaded rows, but the hero reports the exact refs count (3).
    expect(screen.getByText("wf.issues.count:3")).toBeTruthy();
    fireEvent.click(screen.getByText("commits.older"));
    expect(await screen.findByText("third title")).toBeTruthy();
    // each row exactly once: the first page is not re-prepended
    for (const title of ["first title", "second title", "third title"]) {
      expect(screen.getAllByText(title)).toHaveLength(1);
    }
    expect(fixture.calls).toEqual(["refs/issues/w-02"]);
    expect(screen.getByText("wf.issues.count:3")).toBeTruthy();
    expect(screen.queryByText("commits.older")).toBeNull();
  });

  it("shows the empty state when there are no issue refs", () => {
    fixture.first.rows = [];
    fixture.first.refMore = false;
    renderPage();
    expect(screen.getByText("issues.empty")).toBeTruthy();
  });
});
