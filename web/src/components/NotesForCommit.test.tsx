import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { NotesForCommit } from "./NotesForCommit";

const fixture = vi.hoisted(() => ({
  notes: [
    {
      refName: "refs/notes/review",
      path: "4c9e0aa",
      blob: { ref: "refs/notes/review", sha: "4c9e0aa", path: "4c9e0aa", name: "4c9e0aa", size: 12, contents: "reviewed by bob" },
    },
  ],
}));

vi.mock("../data", () => ({ useData: () => fixture.notes }));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

afterEach(cleanup);

describe("NotesForCommit", () => {
  it("renders notes attached to the commit", () => {
    render(
      <MemoryRouter>
        <NotesForCommit repo="o/r" sha="4c9e0aa" />
      </MemoryRouter>,
    );
    expect(screen.getByText("reviewed by bob")).toBeTruthy();
  });
});
