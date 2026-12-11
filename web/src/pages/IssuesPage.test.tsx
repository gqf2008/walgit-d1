import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { IssuesPage } from "./IssuesPage";
import type { Commit } from "../api";
import type { IssueDerived, IssueEvent } from "../workflow";

const commit = (over: Partial<Commit> = {}): Commit => ({
  sha: "a".repeat(40),
  parents: [],
  author: "alice",
  author_email: "alice@example.invalid",
  author_date: "2026-12-11T10:00:00Z",
  committer: "alice",
  commit_date: "2026-12-11T10:00:00Z",
  subject: "design(w-01): x",
  body: "",
  trailers: [],
  ...over,
});

const event = (over: Partial<IssueEvent> = {}): IssueEvent => ({
  commit: commit(),
  kind: "merge_result",
  id: "w-01",
  trailers: {},
  ...over,
});

const issue = (over: Partial<IssueDerived>): IssueDerived => ({
  id: "w-01",
  title: "make the release reproducible",
  author: "alice",
  updated: "2026-12-11T12:04:00Z",
  events: [],
  count: 6,
  more: false,
  merged: true,
  decision: { state: "awaiting" },
  ci: null,
  codeBranch: "feat/w-01",
  stage: null,
  review: null,
  ...over,
});

const fixture = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r" }) }));
vi.mock("../data", () => ({ useData: () => ({ rows: fixture.rows, refMore: false, after: undefined }) }));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

afterEach(cleanup);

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
    fixture.rows = [
      issue({ decision: { state: "confirmed", merge: event() } }),
      issue({
        id: "w-02",
        title: "bound archive streaming",
        author: "carol",
        updated: "2026-12-11T11:18:00Z",
        merged: false,
        decision: { state: "advice", review: event({ kind: "review" }), verdict: "request-changes" },
        codeBranch: "feat/w-02",
      }),
    ];
    renderPage();
    expect(screen.getByText("make the release reproducible")).toBeTruthy();
    expect(screen.getByText("bound archive streaming")).toBeTruthy();
    expect(screen.getByText("make the release reproducible").closest("a")?.getAttribute("href")).toBe("/o/r/issues/w-01");
    expect(screen.getByText("wf.issues.leaderConfirmed")).toBeTruthy();
    expect(screen.getByText("wf.issues.changesRequested")).toBeTruthy();
    expect(screen.getByText("git for-each-ref refs/issues")).toBeTruthy();
  });

  it("shows the empty state when there are no issue refs", () => {
    fixture.rows = [];
    renderPage();
    expect(screen.getByText("issues.empty")).toBeTruthy();
  });
});
