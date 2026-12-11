import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { RefHistory } from "./RefHistory";

const fixture = vi.hoisted(() => ({
  commits: [
    {
      sha: "4c9e0aa000000000000000000000000000000000",
      parents: [],
      author: "alice",
      author_email: "alice@example.com",
      author_date: "2026-12-11T11:20:00Z",
      committer: "alice",
      commit_date: "2026-12-11T11:20:00Z",
      subject: "implement(w-01): pin the manifest",
      body: "",
      trailers: [{ key: "Stage", value: "implement" }],
    },
  ],
}));

vi.mock("../data", () => ({ useData: () => ({ commits: fixture.commits, more: false }) }));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

afterEach(cleanup);

describe("RefHistory", () => {
  it("renders a custom-ref history through the ordinary commit row", () => {
    render(
      <MemoryRouter>
        <RefHistory repo="o/r" refName="refs/issues/w-01" />
      </MemoryRouter>,
    );
    expect(screen.getByText("implement(w-01): pin the manifest")).toBeTruthy();
  });
});
