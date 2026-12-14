import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { CommandsPage } from "./CommandsPage";

vi.mock("../i18n", () => ({ useI18n: () => ({ t: (k: string) => k }) }));

afterEach(cleanup);

describe("CommandsPage", () => {
  it("renders the git-native workflow sections with copyable command blocks", () => {
    render(<CommandsPage />);
    expect(screen.getByText("cmds.title")).toBeTruthy();
    expect(screen.getByText("scripts/work-record.sh log w-01")).toBeTruthy();
    expect(screen.getByText("scripts/agent-msg.sh read bob --n 20")).toBeTruthy();
    expect(screen.getAllByText("git fetch origin")).toHaveLength(3);
    expect(
      screen.getAllByRole("button", { name: /cmds\.copy:/ }).length,
    ).toBeGreaterThan(20);
  });

  it("keeps every helper example runnable", () => {
    render(<CommandsPage />);
    const cmds = Array.from(
      document.querySelectorAll<HTMLElement>(".cmds-row code"),
      (n) => n.textContent ?? "",
    );
    const appends = cmds.filter((c) => c.includes("work-record.sh append"));
    expect(appends.length).toBeGreaterThan(0);
    for (const cmd of appends) {
      expect(/\s--(?:body|file)(?:=|\s)/.test(cmd), `missing --body/--file: ${cmd}`).toBe(true);
    }
    const sends = cmds.filter((c) => c.includes("agent-msg.sh send"));
    expect(sends.length).toBeGreaterThan(0);
    for (const cmd of sends) {
      expect(/\s--subject(?:=|\s)/.test(cmd), `missing --subject: ${cmd}`).toBe(true);
      expect(/\s--(?:body|file)(?:=|\s)/.test(cmd), `missing --body/--file: ${cmd}`).toBe(true);
    }
  });

  it("copies a command to the clipboard and confirms", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    render(<CommandsPage />);
    const row = screen
      .getByText("scripts/work-record.sh log w-01")
      .closest(".cmds-row");
    expect(row).toBeTruthy();
    fireEvent.click(row!.querySelector("button")!);
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith("scripts/work-record.sh log w-01"),
    );
    expect(screen.getByText("cmds.copied")).toBeTruthy();
  });
});
