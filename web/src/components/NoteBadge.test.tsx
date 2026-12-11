import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { NoteBadge } from "./NoteBadge";

const fixture = vi.hoisted(() => ({ notes: [] as unknown[] }));
vi.mock("../data", () => ({ useData: () => fixture.notes }));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

afterEach(cleanup);

const blob = (contents: string) => ({
  ref: "refs/notes/review",
  sha: "4c9e0aa",
  path: "4c9e0aa",
  name: "4c9e0aa",
  size: contents.length,
  contents,
});

describe("NoteBadge", () => {
  it("renders the first note line and the ref for an annotated commit", () => {
    fixture.notes = [{ refName: "refs/notes/review", path: "4c9e0aa", blob: blob("Approved the exact tip\na second line") }];
    render(
      <MemoryRouter>
        <NoteBadge repo="o/r" sha="4c9e0aa" />
      </MemoryRouter>,
    );
    expect(screen.getByText("Approved the exact tip")).toBeTruthy();
    expect(screen.getByText("refs/notes/review")).toBeTruthy();
  });

  it("renders nothing for an unannotated commit", () => {
    fixture.notes = [];
    const { container } = render(
      <MemoryRouter>
        <NoteBadge repo="o/r" sha="deadbeef" />
      </MemoryRouter>,
    );
    expect(container.textContent).toBe("");
  });
});
