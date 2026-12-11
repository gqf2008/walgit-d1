import { useState, type ReactNode } from "react";
import { capText } from "../workflow";
import { useI18n } from "../i18n";

/**
 * Small presentational pieces shared by the git-native workflow pages
 * (Issues, Inbox, notes, commits). They carry no data fetching — pages own
 * that — and every user-facing string arrives already translated.
 */

export type BadgeTone = "plain" | "ok" | "warn" | "ref" | "merge";

export function WfBadge({ tone = "plain", children }: { tone?: BadgeTone; children: ReactNode }) {
  return <span className={`wf-badge ${tone === "plain" ? "" : tone}`}>{children}</span>;
}

/** The tiny copy button inside a ref chip (mockup: "copy"). */
function ChipCopy({ text, label }: { text: string; label: string }) {
  const { t } = useI18n();
  const [state, setState] = useState(false);
  return (
    <button
      type="button"
      className="wf-copy"
      aria-label={label || t("copy.title")}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
          setState(true);
        } catch {
          setState(false);
        }
        setTimeout(() => setState(false), 1400);
      }}
    >
      {state ? t("copy.copied") : t("wf.copy")}
    </button>
  );
}

/** Mono chip naming a ref/branch plus its copy button. */
export function RefChip({ value, label }: { value: string; label?: string }) {
  const { t } = useI18n();
  return (
    <span className="wf-refchip">
      <span>{value}</span>
      <ChipCopy text={value} label={label ?? t("copy.title")} />
    </span>
  );
}

/** The uppercase kind pill of the hero ref row (REF / BRANCH / …). */
export function KindPill({ children }: { children: ReactNode }) {
  return <span className="wf-kind">{children}</span>;
}

export function Sep() {
  return (
    <span className="wf-sep" aria-hidden>
      ·
    </span>
  );
}

/** Section heading with the small mono hint on the right. */
export function SectionHead({ title, hint }: { title: ReactNode; hint?: ReactNode }) {
  return (
    <div className="wf-sectionhead">
      <h2>{title}</h2>
      {hint && <span>{hint}</span>}
    </div>
  );
}

export function SideCard({ title, children, note }: { title: ReactNode; children: ReactNode; note?: ReactNode }) {
  return (
    <section className="wf-card">
      <h3>{title}</h3>
      <div className="wf-card-body">{children}</div>
      {note && <div className="wf-card-note">{note}</div>}
    </section>
  );
}

export function KvRow({ label, children }: { label: ReactNode; children: ReactNode }) {
  return (
    <div className="wf-kvrow">
      <span>{label}</span>
      <span className="wf-kvval">{children}</span>
    </div>
  );
}

/** Hero: eyebrow + page title + the ref row (pills, counts, hints). */
export function WfHero({ eyebrow, title, children }: { eyebrow: ReactNode; title: ReactNode; children?: ReactNode }) {
  return (
    <section className="wf-hero">
      <div className="eyebrow">{eyebrow}</div>
      <h1>{title}</h1>
      {children && (
        <div className="wf-refrow">{children}</div>
      )}
    </section>
  );
}

/** Segmented control (All / Open / Merged …). Buttons carry aria-pressed. */
export function Seg({
  options,
  value,
  onChange,
  ariaLabel,
}: {
  options: { value: string; label: string }[];
  value: string;
  onChange: (v: string) => void;
  ariaLabel: string;
}) {
  return (
    <span className="seg" role="group" aria-label={ariaLabel}>
      {options.map((o) => (
        <button key={o.value} type="button" className={o.value === value ? "active" : ""} aria-pressed={o.value === value} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </span>
  );
}

/** Trailer chips: `Key: value` pairs of one commit. */
export function TrailerChips({ entries }: { entries: [string, string][] }) {
  if (entries.length === 0) return null;
  return (
    <div className="wf-trailers">
      {entries.map(([k, v]) => (
        <span key={k} className="wf-trailer">
          {capText(k, 60)}: <b>{capText(v, 300)}</b>
        </span>
      ))}
    </div>
  );
}

/**
 * Identity is a claim, never verified (design §7/§10): names on these pages
 * render as "name (claim)" through this component.
 */
export function ClaimName({ name }: { name: string | null | undefined }) {
  const { t } = useI18n();
  if (!name) return null;
  return (
    <>
      {name} ({t("wf.claim")})
    </>
  );
}

/** The "How a human reads it" explainer: label + ordinary Git command rows. */
export function GitCommands({ rows, note, title, hint }: { rows: [ReactNode, ReactNode][]; note?: ReactNode; title: ReactNode; hint?: ReactNode }) {
  return (
    <>
      <SectionHead title={title} hint={hint} />
      <div className="wf-card wf-gitcmds">
        <div className="wf-card-body">
          {rows.map(([label, cmd], i) => (
            <div key={i} className="wf-kvrow">
              <span>{label}</span>
              <span className="wf-kvval">{cmd}</span>
            </div>
          ))}
        </div>
        {note && <div className="wf-card-note">{note}</div>}
      </div>
    </>
  );
}
