import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { HomeBody } from "./Home";

vi.mock("../i18n", () => ({
  useI18n: () => ({ t: (k: string) => k, lang: "en" }),
}));


afterEach(cleanup);

describe("Home (2026-10-23 redesign)", () => {
  it("states what walgit is in one sentence and leads into SKILL.md", () => {
    render(<HomeBody live={null} />);
    expect(screen.getByText("home.oneline")).toBeTruthy();
    const skill = screen.getByText("SKILL.md");
    expect(skill.closest("a")?.getAttribute("href")).toBe("/SKILL.md");
  });

  it("points at the git-native workflow manual", () => {
    render(<HomeBody live={null} />);
    expect(screen.getByText("skills/workflow/SKILL.md")).toBeTruthy();
  });

  it("renders the two role prompts with copyable bodies", () => {
    render(<HomeBody live={{ owner: "acme", repo: "r2demo" }} />);
    expect(screen.getByText("home.roles.t")).toBeTruthy();
    for (const role of ["leader", "dev"]) {
      expect(screen.getByText(`home.role.${role}.t`)).toBeTruthy();
      expect(screen.getByText(`home.role.${role}.body`)).toBeTruthy();
    }
    // The topology has exactly two roles (D59 amendment): no acceptance,
    // reviewer, tester or devops prompt may come back without this failing.
    for (const gone of ["reviewer", "tester", "devops", "acceptance"]) {
      expect(screen.queryByText(`home.role.${gone}.t`)).toBeNull();
    }
    // Live link to the first repo's work record (Issues) when the host has a repo.
    expect(screen.getByText("home.live").closest("a")?.getAttribute("href")).toBe(
      "/acme/r2demo/issues",
    );
  });
});
