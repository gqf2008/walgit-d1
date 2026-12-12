import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { InboxPage } from "./InboxPage";

const fixture = vi.hoisted(() => ({
  index: {
    rows: [
      {
        name: "refs/inboxes/alice", agent: "alice", count: 2, more: false,
        messages: [
          { commit: { sha: "1".repeat(40), subject: "Alice newest", author: "bob", author_email: "b@x", author_date: "2026-12-11T12:01:00Z", committer: "bob", commit_date: "2026-12-11T12:01:00Z", parents: [], body: "Looks good.", trailers: [] }, from: "bob <bob@example.invalid>", to: "alice <alice@example.invalid>", messageId: "m-1", replyTo: "m-0", body: "Looks good." },
          { commit: { sha: "2".repeat(40), subject: "Alice older", author: "carol", author_email: "c@x", author_date: "2026-12-11T11:00:00Z", committer: "carol", commit_date: "2026-12-11T11:00:00Z", parents: [], body: "Older body.", trailers: [] }, from: "carol", to: "alice", messageId: "m-2", replyTo: null, body: "Older body." },
        ],
      },
      {
        name: "refs/inboxes/bob", agent: "bob", count: 2, more: false,
        messages: [
          { commit: { sha: "3".repeat(40), subject: "Bob newest", author: "alice", author_email: "a@x", author_date: "2026-12-11T12:36:00Z", committer: "alice", commit_date: "2026-12-11T12:36:00Z", parents: [], body: "Mirror is good.", trailers: [] }, from: "alice", to: "bob", messageId: "b-1", replyTo: null, body: "Mirror is good." },
          { commit: { sha: "4".repeat(40), subject: "Bob older", author: "alice", author_email: "a@x", author_date: "2026-12-11T10:00:00Z", committer: "alice", commit_date: "2026-12-11T10:00:00Z", parents: [], body: "Earlier.", trailers: [] }, from: "alice", to: "bob", messageId: "b-2", replyTo: null, body: "Earlier." },
        ],
      },
      {
        name: "refs/inboxes/svc-w01", agent: "svc-w01", count: 1, more: false,
        messages: [
          { commit: { sha: "5".repeat(40), subject: "svc message", author: "alice", author_email: "a@x", author_date: "2026-12-11T12:50:00Z", committer: "alice", commit_date: "2026-12-11T12:50:00Z", parents: [], body: "Hello.", trailers: [] }, from: "alice", to: "svc-w01", messageId: "s-1", replyTo: null, body: "Hello." },
        ],
      },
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
vi.mock("../issue-data", async (importOriginal) => {
  const actual = (await importOriginal()) as Record<string, unknown>;
  return {
    ...actual,
    loadInboxIndex: () => Promise.resolve(fixture.index),
    loadMessages: (_repo: string, _agent: string, _n: number, skip = 0) => {
      fixture.calls.push(skip);
      return Promise.resolve(skip ? fixture.page2 : fixture.page1);
    },
  };
});
vi.mock("../i18n", () => ({
  useI18n: () => ({
    t: (k: string, p?: Record<string, string | number>) => (p && p.n !== undefined ? `${k}:${p.n}` : k),
  }),
}));

afterEach(() => {
  cleanup();
  fixture.calls = [];
  fixture.index.failed = 0;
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
  it("renders the cross-inbox feed newest-first with card fields and links", () => {
    renderAt("/");
    const titles = Array.from(document.querySelectorAll(".wf-msghead strong")).map((e) => e.textContent);
    expect(titles).toEqual(["svc message", "Bob newest", "Alice newest", "Alice older", "Bob older"]);
    // Card fields are localized; From renders through ClaimName.
    expect(screen.getAllByText(/wf\.inbox\.from: alice \(wf\.claim\)/)).toHaveLength(3);
    expect(screen.getByText("wf.inbox.to: svc-w01")).toBeTruthy();
    expect(screen.getByText("wf.inbox.messageId: m-1")).toBeTruthy();
    expect(screen.getByText("wf.inbox.replyTo: m-0")).toBeTruthy();
    expect(screen.getByText("Looks good.")).toBeTruthy();
    // The feed is bounded and says so.
    expect(screen.getByText(/wf\.inbox\.showingLatest:5/)).toBeTruthy();
    // Card links: the commit and the principal's inbox (side card + cards).
    expect(document.querySelector(`a[href="/o/r/commit/${"3".repeat(40)}"]`)).toBeTruthy();
    expect(document.querySelector('a[href="/o/r/inbox/svc-w01"]')).toBeTruthy();
    expect(document.querySelectorAll('a[href="/o/r/inbox/alice"]')).toHaveLength(3);
    // The principal is the ref leaf verbatim; no agent- prefix or /inbox suffix.
    expect(screen.getAllByText("svc-w01").length).toBeGreaterThan(0);
  });

  it("keeps the loaded messages visible when an inbox fails", () => {
    fixture.index.failed = 1;
    renderAt("/");
    expect(screen.getByText("wf.inbox.someFailed:1")).toBeTruthy();
    expect(document.querySelectorAll(".wf-msg")).toHaveLength(5);
  });

  it("renders an agent's messages with the envelope chips", () => {
    renderAt("/alice");
    expect(screen.getByText("Reviewed final tip M")).toBeTruthy();
    expect(screen.getAllByText(/wf\.inbox\.from:/).length).toBe(2);
    expect(screen.getByText(/wf\.inbox\.messageId: m-1/)).toBeTruthy();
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
