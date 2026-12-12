import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { InboxPage } from "./InboxPage";

const fixture = vi.hoisted(() => ({
  index: {
    rows: [
      { name: "refs/inboxes/alice", agent: "alice", count: 3, more: false },
      { name: "refs/inboxes/bob", agent: "bob", count: 2, more: false },
      { name: "refs/inboxes/svc-w01", agent: "svc-w01", count: 1, more: false },
    ],
    failed: 0,
  },
  page1: {
    messages: [
      {
        commit: { sha: "a".repeat(40), subject: "Reviewed final tip M", author: "bob", author_email: "b@x", author_date: "2026-12-11T12:01:00Z", committer: "bob", commit_date: "2026-12-11T12:01:00Z", parents: [], body: "Looks good.", trailers: [] },
        from: "bob <bob@example.invalid>",
        to: "alice <alice@example.invalid>",
        messageId: "m-1",
        replyTo: null,
        body: "Looks good.",
      },
      {
        commit: { sha: "b".repeat(40), subject: "Review request", author: "alice", author_email: "a@x", author_date: "2026-12-11T11:38:00Z", committer: "alice", commit_date: "2026-12-11T11:38:00Z", parents: [], body: "Please review.", trailers: [] },
        from: "alice <alice@example.invalid>",
        to: "bob <bob@example.invalid>",
        messageId: "m-2",
        replyTo: null,
        body: "Please review.",
      },
    ],
    more: true,
  },
  page2: {
    messages: [
      {
        commit: { sha: "c".repeat(40), subject: "Backup verified", author: "carol", author_email: "c@x", author_date: "2026-12-11T09:00:00Z", committer: "carol", commit_date: "2026-12-11T09:00:00Z", parents: [], body: "Mirror is good.", trailers: [] },
        from: "carol <carol@example.invalid>",
        to: "alice <alice@example.invalid>",
        messageId: "m-3",
        replyTo: null,
        body: "Mirror is good.",
      },
    ],
    more: false,
  },
  calls: [] as number[],
}));

vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r" }) }));
vi.mock("../data", () => ({
  useData: (key: string) => (key.startsWith("inbox-index") ? fixture.index : fixture.page1),
}));
vi.mock("../issue-data", () => ({
  loadInboxIndex: () => Promise.resolve(fixture.index),
  loadMessages: (_repo: string, _agent: string, _n: number, skip = 0) => {
    fixture.calls.push(skip);
    return Promise.resolve(skip ? fixture.page2 : fixture.page1);
  },
}));
vi.mock("../i18n", () => ({
  useI18n: () => ({
    t: (k: string, p?: Record<string, string | number>) => (p && p.n !== undefined ? `${k}:${p.n}` : k),
  }),
}));

afterEach(() => {
  cleanup();
  fixture.calls = [];
});

function renderAt(path: string) {
  render(
    <MemoryRouter initialEntries={[path]}>
      <Routes>
        <Route path="*" element={<InboxPage />} />
      </Routes>
    </MemoryRouter>,
  );
}

describe("InboxPage", () => {
  it("lists refs/inboxes/<principal> with their message counts", () => {
    renderAt("/");
    expect(screen.getAllByText("alice").length).toBeGreaterThan(0);
    expect(screen.getByText("refs/inboxes/alice")).toBeTruthy();
    // The principal is the leaf verbatim, with no agent- prefix or /inbox suffix.
    expect(screen.getByText("refs/inboxes/svc-w01")).toBeTruthy();
    expect(screen.getAllByText("svc-w01").length).toBeGreaterThan(0);
    expect(screen.getAllByText("wf.inbox.messages:3")).toHaveLength(1);
    expect(screen.getAllByText("wf.inbox.messages:2")).toHaveLength(1);
    expect(screen.getAllByText("wf.inbox.messages:1")).toHaveLength(1);
  });

  it("renders an agent's messages with the envelope chips", () => {
    renderAt("/alice");
    expect(screen.getByText("Reviewed final tip M")).toBeTruthy();
    expect(screen.getAllByText(/From:/).length).toBe(2);
    expect(screen.getByText(/Message-ID: m-1/)).toBeTruthy();
    expect(screen.getByText("Looks good.")).toBeTruthy();
    expect(screen.getAllByText(/\(wf\.claim\)/).length).toBe(2);
  });

  it("appends the older page starting after every shown message", async () => {
    renderAt("/alice");
    expect(screen.getByText("wf.inbox.messagesMore:2")).toBeTruthy();
    fireEvent.click(screen.getByText("commits.older"));
    expect(await screen.findByText("Backup verified")).toBeTruthy();
    for (const subject of ["Reviewed final tip M", "Review request", "Backup verified"]) {
      expect(screen.getAllByText(subject)).toHaveLength(1);
    }
    // second page starts at skip 2 — the first page is not reloaded or skipped
    expect(fixture.calls).toEqual([2]);
    expect(screen.getByText("wf.inbox.messages:3")).toBeTruthy();
    expect(screen.queryByText("commits.older")).toBeNull();
  });
});
