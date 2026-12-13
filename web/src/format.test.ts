import { describe, expect, it } from "vitest";
import { messageTime, stripMessagePrefix } from "./format";

/** Local-time construction keeps the assertions timezone-independent. */
const iso = (y: number, m: number, d: number, h: number, min: number) => new Date(y, m - 1, d, h, min).toISOString();
const nowAt = (y: number, m: number, d: number, h: number, min: number) => new Date(y, m - 1, d, h, min).getTime();

describe("messageTime", () => {
  it("shows HH:MM for today", () => {
    const { label, title } = messageTime(iso(2026, 12, 13, 8, 5), "en", nowAt(2026, 12, 13, 23, 0));
    expect(label).toBe("08:05");
    // The tooltip shares the hour cycle and adds seconds + the UTC offset.
    expect(title).toMatch(/08:05:00/);
    expect(title).toMatch(/GMT|UTC/);
  });

  it("shows short month/day + HH:MM earlier in the same year", () => {
    const { label } = messageTime(iso(2026, 12, 11, 12, 1), "en", nowAt(2026, 12, 13, 9, 0));
    expect(label).toMatch(/Dec\s+11/);
    expect(label).toMatch(/12:01/);
  });

  it("shows a date for older years and keeps the full timestamp as title", () => {
    const { label, title } = messageTime(iso(2025, 1, 2, 3, 4), "en", nowAt(2026, 12, 13, 9, 0));
    expect(label).toMatch(/2025/);
    expect(label).not.toMatch(/03:04/);
    expect(title).toMatch(/2025/);
    expect(title).toMatch(/03:04:00/);
    expect(title).toMatch(/GMT|UTC/);
  });

  it("renders a dash for an invalid or missing date and keeps the raw value as title", () => {
    expect(messageTime("", "en", nowAt(2026, 12, 13, 9, 0))).toEqual({ label: "—", title: "" });
    expect(messageTime("not-a-date", "en", nowAt(2026, 12, 13, 9, 0))).toEqual({
      label: "—",
      title: "not-a-date",
    });
  });
});

describe("stripMessagePrefix", () => {
  it("strips only the exact generated `message: ` prefix", () => {
    expect(stripMessagePrefix("message: Reviewed final tip")).toBe("Reviewed final tip");
    expect(stripMessagePrefix("Message: Reviewed final tip")).toBe("Message: Reviewed final tip");
    expect(stripMessagePrefix("message:Reviewed")).toBe("message:Reviewed");
    // Exactly one space is the generated separator.
    expect(stripMessagePrefix("message:  two spaces")).toBe(" two spaces");
  });
});
