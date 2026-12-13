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

/** Cached formatters: a page renders many cards and only needs a handful of
 * (lang, style) combinations. */
type TimeStyle = "time" | "monthDayTime" | "date" | "full";
const formatters = new Map<string, Intl.DateTimeFormat>();

function formatter(lang: string, style: TimeStyle): Intl.DateTimeFormat {
  const key = `${lang}\u0000${style}`;
  let f = formatters.get(key);
  if (!f) {
    const opts: Intl.DateTimeFormatOptions =
      style === "time"
        ? { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }
        : style === "monthDayTime"
          ? { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }
          : style === "date"
            ? { year: "numeric", month: "short", day: "numeric" }
            : {
                year: "numeric",
                month: "short",
                day: "numeric",
                hour: "2-digit",
                minute: "2-digit",
                second: "2-digit",
                hourCycle: "h23",
                timeZoneName: "shortOffset",
              };
    f = new Intl.DateTimeFormat(lang, opts);
    formatters.set(key, f);
  }
  return f;
}

/** Absolute, localized time for a message card: today = HH:MM; earlier this
 * year = short month/day + HH:MM; older = date. `title` carries the full
 * timestamp (seconds + UTC offset). An invalid/missing date shows "—" and
 * keeps the raw value in the tooltip. Pass one `now` per render so a page
 * cannot straddle midnight between cards. */
export function messageTime(iso: string, lang: string, now = Date.now()): { label: string; title: string } {
  const d = new Date(iso);
  if (!iso || Number.isNaN(d.getTime())) return { label: "—", title: iso };
  const title = formatter(lang, "full").format(d);
  const n = new Date(now);
  if (d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate()) {
    return { label: formatter(lang, "time").format(d), title };
  }
  if (d.getFullYear() === n.getFullYear()) {
    return { label: formatter(lang, "monthDayTime").format(d), title };
  }
  return { label: formatter(lang, "date").format(d), title };
}

/** Imported/pilot messages are generated with the exact `message: ` prefix;
 * strip that only (the commit page keeps the full subject). */
export function stripMessagePrefix(subject: string): string {
  const prefix = "message: ";
  return subject.startsWith(prefix) ? subject.slice(prefix.length) : subject;
}
