import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { InboxPage } from "./InboxPage";

const fixture = vi.hoisted(() => {
  const AUTHOR = "alice";
  const EMAIL = "a@x";
  const commit = (sha: string, subject: string, date: string, body: string) => ({
    sha,
    parents: [] as string[],
    author: AUTHOR,
    author_email: EMAIL,
    author_date: date,
    committer: "alice",
    commit_date: date,
    subject,
    body,
    trailers: [] as { key: string; value: string }[],
  });
  const msg = (
    sha: string,
    subject: string,
    date: string,
    body: string,
    from: string,
    to: string,
    messageId: string,
    replyTo: string | null = null,
  ) => ({ commit: commit(sha, subject, date, body), from, to, messageId, replyTo, body });
  return {
    refs: {
      refs: [
        { name: "refs/inboxes/alice", sha: "1".repeat(40) },
        { name: "refs/inboxes/bob", sha: "2".repeat(40) },
        { name: "refs/inboxes/svc-w01", sha: "3".repeat(40) },
        { name: "refs/inboxes/svc.w_01@example%foo", sha: "4".repeat(40) },
      ],
      agents: ["alice", "bob", "svc-w01", "svc.w_01@example%foo"],
      more: false,
    },
    inboxes: {
      alice: {
        more: false,
        messages: [
          msg("1".repeat(40), "Alice newest", "2026-12-11T12:01:00Z", "Looks good.", "bob <bob@example.invalid>", "alice <alice@example.invalid>", "m-1", "m-0"),
          msg("2".repeat(40), "Alice older", "2026-12-11T11:00:00Z", "Older body.", "carol", "alice", "m-2"),
        ],
      },
      bob: {
        more: false,
        messages: [
          msg("3".repeat(40), "Bob newest", "2026-12-11T12:36:00Z", "Mirror is good.", "alice", "bob", "b-1"),
          msg("4".repeat(40), "Bob older", "2026-12-11T10:00:00Z", "Earlier.", "alice", "bob", "b-2"),
        ],
      },
      "svc-w01": {
        more: false,
        messages: [msg("5".repeat(40), "svc message", "2026-12-11T12:50:00Z", "Hello.", "alice", "svc-w01", "s-1")],
      },
      "svc.w_01@example%foo": {
        more: false,
        messages: [msg("6".repeat(40), "message: special message", "2026-12-11T12:45:00Z", "Special.", "alice", "svc.w_01@example%foo", "x-1")],
      },
    },
    longInbox: {
      more: false,
      messages: Array.from({ length: 60 }, (_, i) =>
        msg(
          String(i).padStart(40, "0"),
          `Long ${i}`,
          new Date(Date.UTC(2026, 11, 10, 0, i)).toISOString(),
          "Body.",
          "alice",
          "alice",
          `long-${i}`,
        ),
      ),
    },
    longMode: false,
    page1: {
      messages: [
        {
          commit: { sha: "a".repeat(40), subject: "message: Reviewed final tip M", author: "bob", author_email: "b@x", author_date: "2026-12-11T12:01:00Z", committer: "bob", commit_date: "2026-12-11T12:01:00Z", parents: [], body: "Looks good.", trailers: [] },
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
    failAgents: [] as string[],
    failAll: false,
  };
});

vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r" }) }));
vi.mock("../data", () => ({
  useData: (key: string) => (key.startsWith("inbox-refs") ? fixture.refs : fixture.page1),
  reportError: () => {},
}));
vi.mock("../issue-data", async (importOriginal) => {
  const actual = (await importOriginal()) as Record<string, unknown>;
  return {
    ...actual,
    loadInboxRefs: () => Promise.resolve(fixture.refs),
    loadInboxMessages: (_repo: string, agent: string) => {
      if (fixture.failAll || fixture.failAgents.includes(agent)) return Promise.reject(new Error("boom"));
      const inbox =
        fixture.longMode && agent === "alice"
          ? fixture.longInbox
          : (fixture.inboxes as Record<string, { messages: unknown[]; more: boolean }>)[agent];
      return inbox ? Promise.resolve(inbox) : Promise.reject(new Error("missing"));
    },
    loadMessages: (_repo: string, _agent: string, _n: number, skip = 0) => {
      fixture.calls.push(skip);
      return Promise.resolve(skip ? fixture.page2 : fixture.page1);
    },
  };
});
vi.mock("../i18n", () => ({
  useI18n: () => ({
    lang: "en",
    t: (k: string, p?: Record<string, string | number>) =>
      p && p.n !== undefined ? `${k}:${p.n}${p.total !== undefined ? `:${p.total}` : ""}` : k,
  }),
}));

afterEach(() => {
  cleanup();
  fixture.calls = [];
  fixture.failAgents = [];
  fixture.failAll = false;
  fixture.longMode = false;
  vi.restoreAllMocks();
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

function feedTitles(): (string | null)[] {
  return Array.from(document.querySelectorAll(".wf-msghead strong")).map((e) => e.textContent);
}

function rect(top: number, bottom: number): DOMRect {
  return { top, bottom, left: 0, right: 0, width: 0, height: bottom - top, x: 0, y: top, toJSON: () => ({}) } as DOMRect;
}

describe("InboxPage", () => {
  it("paints inbox names from the ref page before the feed arrives", () => {
    renderAt("/");
    expect(screen.getByText("wf.inbox.agents:4")).toBeTruthy();
    // The side card has every principal from the ref list, counts still pending.
    expect(document.querySelectorAll('a[href^="/o/r/inbox/"]').length).toBeGreaterThanOrEqual(4);
  });

  it("renders the cross-inbox feed newest-first with card fields and links", async () => {
    renderAt("/");
    await waitFor(() => expect(document.querySelectorAll(".wf-msg")).toHaveLength(6));
    expect(feedTitles()).toEqual(["svc message", "special message", "Bob newest", "Alice newest", "Alice older", "Bob older"]);
    // Card fields are localized; From renders through ClaimName.
    expect(screen.getAllByText(/wf\.inbox\.from: alice \(wf\.claim\)/)).toHaveLength(4);
    expect(screen.getByText("wf.inbox.to: svc-w01")).toBeTruthy();
    expect(screen.getByText("wf.inbox.messageId: m-1")).toBeTruthy();
    expect(screen.getByText("wf.inbox.replyTo: m-0")).toBeTruthy();
    expect(screen.getByText("Looks good.")).toBeTruthy();
    // Display strips the generated prefix; the tooltip keeps the display text.
    expect(screen.getByText("special message").getAttribute("title")).toBe("special message");
    // Complete fixture: "all 6", not "latest 6 of 6".
    expect(screen.getByText("wf.inbox.messagesTotal:6")).toBeTruthy();
    expect(screen.getByText(/wf\.inbox\.showingAll:6/)).toBeTruthy();
    // Card links: the commit, the principal's inbox, and percent-safe encoding.
    expect(document.querySelector(`a[href="/o/r/commit/${"3".repeat(40)}"]`)).toBeTruthy();
    expect(document.querySelector('a[href="/o/r/inbox/svc-w01"]')).toBeTruthy();
    expect(document.querySelector('a[href="/o/r/inbox/svc.w_01%40example%25foo"]')).toBeTruthy();
    expect(document.querySelectorAll('a[href="/o/r/inbox/alice"]')).toHaveLength(3);
    // The "new" badge is detail-only, as in the mock.
    expect(screen.queryByText("wf.inbox.new")).toBeNull();
    expect(document.querySelector(".wf-msg.is-new")).toBeNull();
  });

  it("reveals more loaded messages and drops the control at exhaustion", async () => {
    fixture.longMode = true;
    renderAt("/");
    await waitFor(() => expect(screen.getByText(/wf\.inbox\.showingLatest:50:64/)).toBeTruthy());
    expect(document.querySelectorAll(".wf-msg")).toHaveLength(50);
    fireEvent.click(screen.getByText("wf.inbox.showMore"));
    await waitFor(() => expect(document.querySelectorAll(".wf-msg")).toHaveLength(64));
    expect(screen.getByText(/wf\.inbox\.showingAll:64/)).toBeTruthy();
    expect(screen.queryByText("wf.inbox.showMore")).toBeNull();
  });

  it("keeps the loaded messages and names failed inboxes when one fails", async () => {
    fixture.failAgents = ["bob"];
    renderAt("/");
    await waitFor(() => expect(document.querySelectorAll(".wf-msg")).toHaveLength(4));
    expect(screen.getAllByText("wf.inbox.someFailed:1:4").length).toBeGreaterThan(0);
    expect(screen.getByText("wf.inbox.messagesAtLeast:4")).toBeTruthy();
    expect(screen.getByText(/wf\.inbox\.showingLatestLoaded:4:4/)).toBeTruthy();
    expect(feedTitles()).not.toContain("Bob newest");
  });

  it("shows loadFailed when every inbox fails", async () => {
    fixture.failAll = true;
    renderAt("/");
    expect(await screen.findByText("wf.inbox.loadFailed")).toBeTruthy();
    expect(screen.queryByText(/wf\.inbox\.showingAll/)).toBeNull();
  });

  it("renders an agent's messages with the envelope chips", () => {
    renderAt("/alice");
    expect(screen.getByText("Reviewed final tip M")).toBeTruthy();
    expect(screen.getAllByText(/wf\.inbox\.from:/).length).toBe(2);
    expect(screen.getByText(/wf\.inbox\.messageId: m-1/)).toBeTruthy();
    expect(screen.getByText("Looks good.")).toBeTruthy();
    expect(screen.getAllByText(/\(wf\.claim\)/).length).toBe(2);
    // The newest message alone carries the mock's badge and left accent.
    expect(screen.getByText("wf.inbox.new").getAttribute("title")).toBe("wf.inbox.newest");
    expect(document.querySelectorAll(".wf-msg.is-new")).toHaveLength(1);
    // Absolute time with a full-timestamp tooltip, and the reading hint below.
    expect(document.querySelector(".wf-when")?.getAttribute("title")).toBeTruthy();
    expect(document.querySelector(".wf-reading-hint")?.textContent).toContain("git log refs/inboxes/alice");
  });

  it("scrolls only the inbox card to the current principal", () => {
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.classList?.contains("wf-inbox-links-scroll")) return rect(0, 220);
      if (this.matches?.('[aria-current="page"]')) return rect(400, 420);
      return rect(0, 0);
    });
    renderAt("/alice");
    const box = document.querySelector(".wf-inbox-links-scroll") as HTMLElement;
    // Only the card's own scrollTop moves; the page/viewport is untouched.
    expect(box.scrollTop).toBe(400);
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
