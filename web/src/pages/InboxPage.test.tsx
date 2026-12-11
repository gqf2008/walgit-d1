import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { InboxPage } from "./InboxPage";
import type { Commit } from "../api";
import type { InboxMessage } from "../workflow";

const commit = (over: Partial<Commit> = {}): Commit => ({
  sha: "b".repeat(40),
  parents: [],
  author: "alice",
  author_email: "alice@example.invalid",
  author_date: "2026-12-11T11:38:00Z",
  committer: "alice",
  commit_date: "2026-12-11T11:38:00Z",
  subject: "Review request for w-01",
  body: "M is the final tip; CI is green.",
  trailers: [],
  ...over,
});

const message = (over: Partial<InboxMessage> = {}): InboxMessage => ({
  commit: commit(),
  from: "alice <alice@example.invalid>",
  to: "bob <bob@example.invalid>",
  messageId: "w-01-review-request",
  replyTo: null,
  body: "Please review the merged tree.",
  ...over,
});

const fixture = vi.hoisted(() => ({ byKey: {} as Record<string, unknown> }));
vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r" }) }));
vi.mock("../data", () => ({ useData: (key: string) => fixture.byKey[key] }));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

afterEach(() => {
  cleanup();
  fixture.byKey = {};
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
  it("lists agent inbox refs with their message counts", () => {
    fixture.byKey["inbox-index:o/r"] = [
      { name: "refs/agent-alice/inbox", agent: "alice", count: 3, more: false },
      { name: "refs/agent-bob/inbox", agent: "bob", count: 2, more: false },
    ];
    renderAt("/");
    expect(screen.getAllByText("alice").length).toBeGreaterThan(0);
    expect(screen.getByText("refs/agent-alice/inbox")).toBeTruthy();
    expect(screen.getAllByText("wf.inbox.messages").length).toBe(2);
  });

  it("renders an agent's messages with the envelope chips", () => {
    fixture.byKey["inbox-index:o/r"] = [{ name: "refs/agent-alice/inbox", agent: "alice", count: 1, more: false }];
    fixture.byKey["inbox:o/r:alice:0"] = { messages: [message()], more: false };
    renderAt("/alice");
    expect(screen.getByText("Review request for w-01")).toBeTruthy();
    expect(screen.getByText(/From:/)).toBeTruthy();
    expect(screen.getByText(/Message-ID: w-01-review-request/)).toBeTruthy();
    expect(screen.getByText("Please review the merged tree.")).toBeTruthy();
    // identity is a claim
    expect(screen.getByText(/\(wf\.claim\)/)).toBeTruthy();
  });
});
