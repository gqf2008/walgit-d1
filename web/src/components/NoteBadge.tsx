import { Suspense } from "react";
import { Link } from "react-router-dom";
import { useData } from "../data";
import { loadNotes, loadNotesRefIndex } from "../notes";
import { KvRow, WfBadge } from "./wf";
import { useI18n } from "../i18n";

/**
 * The note badge/excerpt on commit rows (commits page, issue timeline) —
 * design §9: commit rows show a note badge for the same target the commit
 * page shows. One implementation (notes.ts) and one cache entry per commit
 * (`notes-for:<repo>:<sha>` — the same key the commit page reads).
 */
function NoteBadgeBody({ repo, sha }: { repo: string; sha: string }) {
  const { t } = useI18n();
  const notes = useData(`notes-for:${repo}:${sha}`, () => loadNotes(repo, sha), 30_000);
  const first = notes[0];
  if (!first) return null;
  const text = first.blob.contents ? (first.blob.contents.trim().split("\n")[0] ?? "").slice(0, 140) : t("notes.blank");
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

/** Suspense-isolated so a slow note lookup never holds the row. */
export function NoteBadge({ repo, sha }: { repo: string; sha: string }) {
  return (
    <Suspense fallback={null}>
      <NoteBadgeBody repo={repo} sha={sha} />
    </Suspense>
  );
}

/** Per-ref note count; a flat tree counts exactly, a fanout shows "N+". */
export function NoteRefCount({ repo, name }: { repo: string; name: string }) {
  const idx = useData(`notes-index:${repo}:${name}`, () => loadNotesRefIndex(repo, name), 30_000);
  return <KvRow label={name}>{idx.flat.size + (idx.dirs.size > 0 ? "+" : "")}</KvRow>;
}
