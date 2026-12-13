import { describe, expect, it } from "vitest";
import { messageTime, stripMessagePrefix } from "./format";

/** Local-time construction keeps the assertions timezone-independent. */
const iso = (y: number, m: number, d: number, h: number, min: number) => new Date(y, m - 1, d, h, min).toISOString();
const nowAt = (y: number, m: number, d: number, h: number, min: number) => new Date(y, m - 1, d, h, min).getTime();

describe("messageTime", () => {
  it("shows HH:MM for today", () => {
    const { label } = messageTime(iso(2026, 12, 13, 8, 5), "en", nowAt(2026, 12, 13, 23, 0));
    expect(label).toBe("08:05");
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
  });
});

describe("stripMessagePrefix", () => {
  it("strips only the generated message: prefix", () => {
    expect(stripMessagePrefix("message: Reviewed final tip")).toBe("Reviewed final tip");
    expect(stripMessagePrefix("Message subject without the prefix")).toBe("Message subject without the prefix");
  });
});
