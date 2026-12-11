import { Link } from "react-router-dom";
import { useData } from "../data";
import { loadNotes, loadNotesRefIndex } from "../notes";
import { KvRow, WfBadge } from "./wf";
import { OptionalBoundary } from "./Loading";
import { useI18n } from "../i18n";

/**
 * The note badge/excerpt on commit rows (commits page, issue timeline) —
 * design §9: commit rows show a note badge for the same target the commit
 * page shows. One implementation (notes.ts) and one cache entry per commit
 * (`notes-for:<repo>:<sha>` — the same key the commit page reads). The badge
 * is optional data: a failed lookup renders nothing, never the page's error.
 */
function NoteBadgeBody({ repo, sha }: { repo: string; sha: string }) {
  const { t } = useI18n();
  const notes = useData(`notes-for:${repo}:${sha}`, () => loadNotes(repo, sha), 30_000);
  const first = notes[0];
  if (!first) return null;
  const text = first.blob.contents
    ? (first.blob.contents.trim().split("\n")[0] ?? "").slice(0, 140)
    : first.blob.too_large
      ? t("notes.tooLarge")
      : first.blob.binary
        ? t("notes.binary")
        : t("notes.blank");
  return (
    <div className="wf-note-inline">
      <WfBadge tone="ref">{t("wf.commit.noteBadge")}</WfBadge>
      {notes.length > 1 && <span>{t("wf.commit.noteCount", { n: notes.length })}</span>}
      <b>{first.refName}</b>
      <span>{text}</span>
      <Link to={`/${repo}/commit/${sha}`}>{t("wf.record.openCommit")}</Link>
    </div>
  );
}

/** Suspense + error isolated: a slow/failed note lookup never holds the row. */
export function NoteBadge({ repo, sha }: { repo: string; sha: string }) {
  return (
    <OptionalBoundary loading={null} error={null}>
      <NoteBadgeBody repo={repo} sha={sha} />
    </OptionalBoundary>
  );
}

function NoteRefCountValue({ repo, name }: { repo: string; name: string }) {
  const idx = useData(`notes-index:${repo}:${name}`, () => loadNotesRefIndex(repo, name), 30_000);
  // A fanout tree is not enumerated for a count: show an honest bound, never a
  // misleading "0+".
  const value = idx.dirs.size > 0 ? (idx.flat.size > 0 ? `${idx.flat.size}+` : "…") : String(idx.flat.size);
  return <KvRow label={name}>{value}</KvRow>;
}

/** Per-ref note count for the sidebars; optional and failure-isolated. */
export function NoteRefCount({ repo, name }: { repo: string; name: string }) {
  return (
    <OptionalBoundary loading={<KvRow label={name}>…</KvRow>} error={<KvRow label={name}>—</KvRow>}>
      <NoteRefCountValue repo={repo} name={name} />
    </OptionalBoundary>
  );
}
