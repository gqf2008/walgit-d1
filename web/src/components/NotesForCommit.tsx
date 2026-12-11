import { Link } from "react-router-dom";
import { useData } from "../data";
import { RouteBoundary } from "./Loading";
import { loadNotes } from "../notes";
import { capText, noteCommand } from "../workflow";
import { SectionHead, WfBadge } from "./wf";
import { useI18n } from "../i18n";

/** Read refs/notes/* and show every note attached to this object sha, in the
 * commit-page shape of the approved mockup: one timeline event per note ref,
 * the note text, and the `git notes` command that prints it. Kept out of the
 * route boundary: an optional annotation panel must never blank the page. */
export function NotesForCommit({ repo, sha }: { repo: string; sha: string }) {
  const { t } = useI18n();
  return (
    <RouteBoundary
      fallback={
        <>
          <SectionHead title={t("wf.commit.notesOn")} />
          <div className="wf-timeline">
            <div className="pad muted">{t("notes.loading")}</div>
          </div>
        </>
      }
    >
      <NotesBody repo={repo} sha={sha} />
    </RouteBoundary>
  );
}

function NotesBody({ repo, sha }: { repo: string; sha: string }) {
  const { t } = useI18n();
  // One cache entry per commit, shared with the row badges (`notes-for:` key).
  const notes = useData(`notes-for:${repo}:${sha}`, () => loadNotes(repo, sha), 30_000);
  return (
    <>
      <SectionHead
        title={t("wf.commit.notesOn")}
        hint={
          <>
            <Link to={`/${repo}/notes`}>{t("notes.all")}</Link> · {t("wf.commit.fromNotes")}
          </>
        }
      />
      <div className="wf-timeline">
        {notes.length === 0 ? (
          <div className="pad muted">{t("notes.empty")}</div>
        ) : (
          notes.map((n) => (
            <article key={`${n.refName}:${n.path}`} className="wf-event">
              <div className="wf-node" aria-hidden>
                n
              </div>
              <div>
                <div className="wf-eventtop">
                  <span className="wf-subject">{n.refName}</span>
                  <WfBadge tone="ref">{t("wf.commit.mutable")}</WfBadge>
                </div>
                {n.blob.contents ? (
                  <p className="wf-body">{capText(n.blob.contents)}</p>
                ) : (
                  <p className="wf-body">{n.blob.too_large ? t("notes.tooLarge") : n.blob.binary ? t("notes.binary") : t("notes.blank")}</p>
                )}
                <div className="wf-trailers">
                  <span className="wf-trailer">{noteCommand(n.refName, sha)}</span>
                </div>
              </div>
            </article>
          ))
        )}
      </div>
      {notes.length > 0 && <div className="muted small pad">{t("notes.mutable")}</div>}
    </>
  );
}
