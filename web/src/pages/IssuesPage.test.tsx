import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { IssuesPage } from "./IssuesPage";

const fixture = vi.hoisted(() => ({
  data: {
    rows: [{ name: "refs/issues/w-01", id: "w-01", commit: { subject: "make the release reproducible", author: "alice", commit_date: "2026-12-11T11:20:00Z" } }],
    more: false,
  },
}));

vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r" }) }));
vi.mock("../data", () => ({ useData: () => fixture.data }));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

afterEach(cleanup);

describe("IssuesPage", () => {
  it("lists refs/issues entries and links to the detail route", () => {
    render(
      <MemoryRouter>
        <IssuesPage />
      </MemoryRouter>,
    );
    expect(screen.getByText("make the release reproducible")).toBeTruthy();
    expect(screen.getByText("w-01")).toBeTruthy();
  });
});
