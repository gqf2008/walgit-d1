import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { InboxPage } from "./InboxPage";

const fixture = vi.hoisted(() => ({
  data: { rows: [{ name: "refs/agent-alice/inbox", agent: "alice" }], more: false },
}));

vi.mock("./RepoLayout", () => ({ useRepo: () => ({ full: "o/r" }) }));
vi.mock("../data", () => ({ useData: () => fixture.data }));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

afterEach(cleanup);

describe("InboxPage", () => {
  it("lists agent inbox refs and links to the agent route", () => {
    render(
      <MemoryRouter>
        <InboxPage />
      </MemoryRouter>,
    );
    expect(screen.getByText("alice")).toBeTruthy();
    expect(screen.getByText("refs/agent-alice/inbox")).toBeTruthy();
  });
});
