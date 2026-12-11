import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { IssueRecord } from "./IssueRecord";

const commit = (sha: string, subject: string, date: string) => ({
  sha,
  parents: [],
  author: "alice",
  author_email: "alice@example.invalid",
  author_date: date,
  committer: "alice",
  commit_date: date,
  subject,
  body: "",
  trailers: [],
});

const fixture = vi.hoisted(() => ({
  first: { commits: [] as unknown[], more: true, meta: { codeTip: null as string | null, title: null as string | null } },
  page2: { commits: [] as unknown[], more: false },
  calls: [] as number[],
  notesFail: false,
}));

vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r", refs: { head: null } }) }));
vi.mock("../data", () => ({
  useData: (key: string) => {
    if (key.startsWith("issue-record")) return fixture.first;
    if (key.startsWith("notes-for")) {
      if (fixture.notesFail) throw new Error("notes unavailable");
      return [];
    }
    return [];
  },
}));
vi.mock("../issue-data", () => ({
  loadIssueRecord: () => Promise.resolve(fixture.first),
  loadIssueEvents: (_repo: string, _id: string, _n: number, skip = 0) => {
    fixture.calls.push(skip);
    return Promise.resolve(skip ? fixture.page2 : fixture.first);
  },
}));
vi.mock("../i18n", () => ({
  useI18n: () => ({ t: (k: string, p?: Record<string, string | number>) => (p && p.n !== undefined ? `${k}:${p.n}` : k) }),
}));

afterEach(() => {
  cleanup();
  fixture.calls = [];
  fixture.notesFail = false;
});

function renderRecord() {
  render(
    <MemoryRouter>
      <IssueRecord repo="o/r" id="w-01" />
    </MemoryRouter>,
  );
}

describe("IssueRecord", () => {
  it("loads older events without duplicating or skipping the recorded pages", async () => {
    fixture.first.commits = [
      commit("1".repeat(40), "review(w-01): approve", "2026-12-11T12:00:00Z"),
      commit("2".repeat(40), "design(w-01): release", "2026-12-11T10:00:00Z"),
    ];
    fixture.page2.commits = [commit("3".repeat(40), "design(w-01): first pass", "2026-12-10T10:00:00Z")];
    renderRecord();
    expect(screen.getByText("design(w-01): release")).toBeTruthy();
    fireEvent.click(screen.getByText("commits.older"));
    expect(await screen.findByText("design(w-01): first pass")).toBeTruthy();
    for (const subject of ["review(w-01): approve", "design(w-01): release", "design(w-01): first pass"]) {
      expect(screen.getAllByText(subject)).toHaveLength(1);
    }
    expect(fixture.calls).toEqual([2]);
    expect(screen.queryByText("commits.older")).toBeNull();
  });

  it("keeps the record visible when a note lookup rejects (no error box)", () => {
    fixture.first.commits = [commit("1".repeat(40), "design(w-01): release", "2026-12-11T12:00:00Z")];
    fixture.first.more = false;
    fixture.notesFail = true;
    renderRecord();
    expect(screen.getByText("design(w-01): release")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });
});
