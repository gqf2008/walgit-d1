/** Human-readable formatting helpers (shared by pages and components). */

export function relTime(iso: string): string {
  let v = Math.round((Date.now() - new Date(iso).getTime()) / 1000);
  const steps: [number, string][] = [
    [60, "second"],
    [60, "minute"],
    [24, "hour"],
    [30, "day"],
    [12, "month"],
    [Infinity, "year"],
  ];
  for (const [div, name] of steps) {
    if (Math.abs(v) < div) return `${v} ${name}${Math.abs(v) === 1 ? "" : "s"} ago`;
    v = Math.round(v / div);
  }
  return iso;
}

export function fmtSize(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

/** Absolute, localized time for a message card: today = HH:MM; earlier this
 * year = short month/day + HH:MM; older = date. `title` keeps the full
 * timestamp for the tooltip. */
export function messageTime(iso: string, lang: string, now = Date.now()): { label: string; title: string } {
  const d = new Date(iso);
  const n = new Date(now);
  if (Number.isNaN(d.getTime())) return { label: iso, title: iso };
  const title = new Intl.DateTimeFormat(lang, { dateStyle: "medium", timeStyle: "short" }).format(d);
  if (d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate()) {
    const label = new Intl.DateTimeFormat(lang, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(d);
    return { label, title };
  }
  if (d.getFullYear() === n.getFullYear()) {
    const label = new Intl.DateTimeFormat(lang, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    }).format(d);
    return { label, title };
  }
  const label = new Intl.DateTimeFormat(lang, { year: "numeric", month: "short", day: "numeric" }).format(d);
  return { label, title };
}

/** The inbox message subject is generated with a `message: ` prefix; strip it
 * for display only (the commit page keeps the full subject). */
export function stripMessagePrefix(subject: string): string {
  return subject.replace(/^message:\s*/i, "");
}
