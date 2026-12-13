import { Link } from "react-router-dom";
import { useData } from "../data";
import { useRepo } from "./RepoLayout";
import { loadNoteContents, loadNotesRefs, preferredNoteRef } from "../notes";
import { OptionalBoundary } from "../components/Loading";
import { capText, noteCommand } from "../workflow";
import { NoteRefCount } from "../components/NoteBadge";
import { GitCommands, KindPill, KvRow, RefChip, SectionHead, Sep, SideCard, WfBadge, WfHero } from "../components/wf";
import { useI18n } from "../i18n";

/** Audit view for refs/notes/*: every annotated object, without a top-level
 * navigation tab (design §9 — reached from the commit page's All notes link).
 * Notes are mutable annotations; the page shows the latest value and never
 * claims an ordering the API cannot prove. */
export function NotesPage() {
  const { t } = useI18n();
  const { full } = useRepo();
  const refs = useData(`notes-refs:${full}`, () => loadNotesRefs(full), 30_000);
  return (
    <>
      <WfHero eyebrow={t("wf.notes.eyebrow")} title={t("wf.notes.title")}>
        <KindPill>{t("refbar.kind.ref")}</KindPill>
        <OptionalBoundary
          loading={<RefChip value={refs[0] ?? "refs/notes/*"} />}
          error={<RefChip value={refs[0] ?? "refs/notes/*"} />}
        >
          <HeroRef repo={full} refs={refs} />
        </OptionalBoundary>
        <Sep />
        <span>{t("wf.notes.mutableTagline")}</span>
      </WfHero>
      <div className="wf-layout">
        <main className="wf-main">
          <SectionHead title={t("wf.notes.onCommits")} />
          {refs.length === 0 ? (
            <div className="wf-empty">{t("notes.noRefs")}</div>
          ) : (
            <div className="wf-timeline">
              {refs.map((name) => (
                <OptionalBoundary key={name} loading={null} error={<div className="pad muted">—</div>}>
                  <NoteRefEntries repo={full} refName={name} />
                </OptionalBoundary>
              ))}
            </div>
          )}
          <GitCommands
            title={t("wf.notes.readUpdate")}
            hint={t("wf.issues.ordinaryGit")}
            rows={[
              [t("wf.notes.cmdRead"), "git notes --ref=<name> show <sha>"],
              [t("wf.notes.cmdLog"), "git log --show-notes=<name>"],
              [t("wf.notes.cmdUpdate"), "git notes --ref=<name> edit <sha>"],
              [t("wf.notes.cmdFetch"), "git fetch origin 'refs/notes/*:refs/notes/*'"],
            ]}
            note={t("wf.notes.mutableNote")}
          />
        </main>
        <aside className="wf-side" aria-label={t("wf.notes.sideAria")}>
          <SideCard title={t("wf.notes.noteRefs")} note={t("wf.notes.layersNote")}>
            {refs.map((name) => (
              <NoteRefCount key={name} repo={full} name={name} />
            ))}
            {refs.length === 0 && <span className="muted small">{t("notes.noRefs")}</span>}
          </SideCard>
          <SideCard title={t("wf.notes.semantics")} note={t("wf.notes.semanticsNote")}>
            <KvRow label={t("wf.notes.mutable")}>{t("ov.yes")}</KvRow>
            <KvRow label={t("wf.notes.approval")}>{t("wf.notes.no")}</KvRow>
            <KvRow label={t("wf.notes.source")}>{t("wf.notes.issues")}</KvRow>
          </SideCard>
          <SideCard title={t("wf.notes.visibility")}>
            <KvRow label={t("wf.notes.defaultClone")}>{t("wf.notes.needsRefspec")}</KvRow>
            <KvRow label={t("wf.notes.webui")}>{t("wf.notes.thisPage")}</KvRow>
            <KvRow label={t("wf.notes.githubMirror")}>{t("wf.notes.no")}</KvRow>
          </SideCard>
        </aside>
      </div>
    </>
  );
}

/** Hero chip ref: optional data with its own boundary (see preferredNoteRef). */
function HeroRef({ repo, refs }: { repo: string; refs: string[] }) {
  const first = useData(`notes-preferred:${repo}`, () => preferredNoteRef(repo, refs), 30_000);
  return <RefChip value={first ?? refs[0] ?? "refs/notes/*"} />;
}

/** One note ref's annotated objects, oldest-by-sha order (no time claim). */
function NoteRefEntries({ repo, refName }: { repo: string; refName: string }) {
  const { t } = useI18n();
  const page = useData(`notes-contents:${repo}:${refName}`, () => loadNoteContents(repo, refName), 30_000);
  const notes = page.notes;
  const short = refName.replace(/^refs\/notes\//, "");
  if (notes.length === 0) {
    return (
      <article className="wf-event">
        <div className="wf-node" aria-hidden>
          n
        </div>
        <div>
          <div className="wf-eventtop">
            <span className="wf-subject">{refName}</span>
            <WfBadge tone="ref">{short}</WfBadge>
          </div>
          <p className="wf-body">{t("notes.blank")}</p>
        </div>
      </article>
    );
  }
  return (
    <>
      {notes.map((n) => (
        <article key={n.path} className="wf-event">
          <div className="wf-node" aria-hidden>
            n
          </div>
          <div>
            <div className="wf-eventtop">
              <span className="wf-subject">
                {t("wf.notes.noteOn", { sha: n.target.slice(0, 7) })}
              </span>
              <WfBadge tone="ref">{refName}</WfBadge>
            </div>
            <p className="wf-body">
              {n.blob.contents
                ? capText(n.blob.contents)
                : n.blob.too_large
                  ? t("notes.tooLarge")
                  : n.blob.binary
                    ? t("notes.binary")
                    : t("notes.blank")}
            </p>
            <div className="wf-trailers">
              <span className="wf-trailer">
                {t("wf.notes.target")}:{" "}
                <Link className="sha" to={`/${repo}/commit/${n.target}`}>
                  {n.target.slice(0, 7)}
                </Link>
              </span>
              <span className="wf-trailer">{noteCommand(refName, n.target)}</span>
            </div>
          </div>
        </article>
      ))}
      {page.capped && (
        <div className="pad muted small">
          {page.total !== null ? t("wf.notes.showingOf", { n: notes.length, m: page.total }) : t("wf.notes.showingFirst", { n: notes.length })}
        </div>
      )}
    </>
  );
}

