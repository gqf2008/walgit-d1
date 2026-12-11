import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { RepoLayout } from "./RepoLayout";

const fixture = vi.hoisted(() => ({ byKey: {} as Record<string, unknown> }));
vi.mock("../data", () => ({
  useData: (key: string) => {
    const v = fixture.byKey[key];
    if (v === "THROW") throw new Error("boom");
    return v;
  },
}));
vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }), LangSwitch: () => null }));
vi.mock("../components/TasksOverlay", () => ({ TasksOverlay: () => null }));
vi.mock("../components/CloneSetup", () => ({ CloneSetup: () => null }));
vi.mock("../components/Loading", async (importOriginal) => {
  const actual = (await importOriginal()) as Record<string, unknown>;
  return { ...actual, Skeleton: () => null };
});

afterEach(() => {
  cleanup();
  fixture.byKey = {};
});

function renderRepo(path = "/o/r", overrides: Record<string, unknown> = {}) {
  fixture.byKey["refs:o/r"] = { head: { name: "main", sha: "a".repeat(40) } };
  fixture.byKey["tabcount:issues:o/r"] = { count: 4, more: false };
  fixture.byKey["tabcount:inbox:o/r"] = { count: 3, more: false };
  Object.assign(fixture.byKey, overrides);
  render(
    <MemoryRouter initialEntries={[path]}>
      <Routes>
        <Route path="/:owner/:repo" element={<RepoLayout />}>
          <Route path="*" element={<div>page</div>} />
        </Route>
      </Routes>
    </MemoryRouter>,
  );
}

describe("RepoLayout", () => {
  it("replaces the Collab tab with Issues and badges Issues/Inbox counts", () => {
    renderRepo();
    for (const label of ["tab.code", "tab.commits", "tab.issues", "tab.inbox", "tab.settings"]) {
      expect(screen.getByText(label)).toBeTruthy();
    }
    // The Collab tab is gone (the route itself stays reachable by URL).
    expect(screen.queryByText("tab.collab")).toBeNull();
    expect(screen.getByText("tab.issues").closest("a")?.getAttribute("href")).toBe("/o/r/issues");
    expect(screen.getByText("tab.inbox").closest("a")?.getAttribute("href")).toBe("/o/r/inbox");
    // count badges
    expect(screen.getByText("4")).toBeTruthy();
    expect(screen.getByText("3")).toBeTruthy();
    // breadcrumb + read-only badge
    expect(screen.getByText("wf.readonly")).toBeTruthy();
    expect(screen.getByText("o").closest("a")?.getAttribute("href")).toBe("/o");
  });

  it("degrades a failing tab counter to — without blanking the shell", () => {
    renderRepo("/o/r", { "tabcount:issues:o/r": "THROW" });
    expect(screen.getByText("tab.issues")).toBeTruthy();
    expect(screen.getByText("tab.inbox")).toBeTruthy();
    expect(screen.getByText("—")).toBeTruthy();
  });

  it("names the section in the breadcrumb", () => {
    renderRepo("/o/r/issues");
    expect(screen.getByText("wf.crumb.issues")).toBeTruthy();
  });
});
