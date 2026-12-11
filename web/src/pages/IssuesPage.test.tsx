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
}));

vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r" }) }));
vi.mock("../data", () => ({ useData: () => fixture.first }));
vi.mock("../issue-data", () => ({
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
        review: { reviewer: "bob", verdict: "request-changes", target: "a".repeat(40), findings: null, onCurrentTip: false },
        codeBranch: "feat/w-02",
      },
    ];
    renderPage();
    expect(screen.getByText("make the release reproducible")).toBeTruthy();
    expect(screen.getByText("bound archive streaming")).toBeTruthy();
    expect(screen.getByText("make the release reproducible").closest("a")?.getAttribute("href")).toBe("/o/r/issues/w-01");
    expect(screen.getByText("wf.issues.leaderConfirmed")).toBeTruthy();
    // advice for an earlier tip is never presented as a current approval
    expect(screen.getByText("wf.issues.reviewStale")).toBeTruthy();
    expect(screen.getByText("git for-each-ref refs/issues")).toBeTruthy();
  });

  it("appends the older page without duplicating or skipping rows", async () => {
    fixture.first.rows = [issue("w-01", "first title", "2026-12-11T12:04:00Z"), issue("w-02", "second title", "2026-12-11T11:00:00Z")];
    fixture.second.rows = [issue("w-03", "third title", "2026-12-11T10:00:00Z")];
    fixture.first.refMore = true;
    fixture.second.refMore = false;
    renderPage();
    expect(screen.getByText("wf.issues.count:2")).toBeTruthy();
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
