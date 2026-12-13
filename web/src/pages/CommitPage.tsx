import { useMemo, useState } from "react";
import { Link, useParams } from "react-router-dom";
import { parsePatchFiles } from "@pierre/diffs";
import { FileDiff } from "@pierre/diffs/react";
import { api, ApiError } from "../api";
import { useData } from "../data";
import { useRepo } from "./RepoLayout";
import { loadBranchTip, loadIssueRecord } from "../issue-data";
import { loadNotesRefs } from "../notes";
import { capText, eventOf, parseSubject, sameOid } from "../workflow";
import { Box } from "../components/Layout";
import { Avatar } from "../components/CommitRow";
import { Linkified } from "../components/CommitMessage";
import { NotesForCommit } from "../components/NotesForCommit";
import { NoteRefCount } from "../components/NoteBadge";
import { OptionalBoundary } from "../components/Loading";
import { ClaimName, KvRow, SectionHead, Sep, SideCard, WfBadge, WfHero } from "../components/wf";
import { relTime } from "../format";
import { useI18n } from "../i18n";

export function CommitPage() {
  const { t } = useI18n();
  const { full } = useRepo();
  const { sha = "" } = useParams();
  const data = useData(`commit:${full}:${sha}`, () => api.commit(full, sha), Infinity);
  const [split, setSplit] = useState(false);
  const files = useMemo(() => {
    if (!data.patch) return [];
    try {
      return parsePatchFiles(data.patch, sha).flatMap((p) => p.files);
    } catch (e) {
      console.error(e);
      return [];
    }
  }, [data, sha]);
  const { commit: c, stats } = data;
  const add = stats.reduce((n, s) => n + Math.max(0, s.additions), 0);
  const del = stats.reduce((n, s) => n + Math.max(0, s.deletions), 0);
  const typed = parseSubject(c.subject);
  const short = c.sha.slice(0, 7);
  const committerDiffers = c.committer !== c.author || c.commit_date !== c.author_date;
  return (
    <>
      <WfHero className="wf-hero-commit" eyebrow={t("wf.commit.eyebrow", { sha: short })} title={capText(c.subject, 300)}>
        <span className="row wrap gap">
          <Avatar name={c.author} />
          <span>
            <ClaimName name={c.author} />{" "}
            {c.author_email && <code className="muted">&lt;{c.author_email}&gt;</code>}
          </span>
        </span>
        <Sep />
        <span>{relTime(c.commit_date)}</span>
        {committerDiffers && (
          <>
            <Sep />
            <span>
              {t("wf.commit.committerKv")} <ClaimName name={c.committer} /> {relTime(c.commit_date)}
            </span>
          </>
        )}
        {c.parents.length > 0 && (
          <>
            <Sep />
            <span>
              {c.parents.length === 1 ? t("commit.parent") : t("commit.parents")}{" "}
              {c.parents.map((p, i) => (
                <span key={p}>
                  {i > 0 && " + "}
                  <Link className="wf-sha" to={`/${full}/commit/${p}`}>
                    {p.slice(0, 7)}
                  </Link>
                </span>
              ))}
            </span>
          </>
        )}
        {(c.trailers ?? []).map((tr, i) => (
          <WfBadge key={`${tr.key}:${i}`}>
            {capText(tr.key, 40)}: {capText(tr.value, 200)}
          </WfBadge>
        ))}
        <Sep />
        <Link className="wf-sha" to={`/${full}/tree/${c.sha}`}>
          {t("commit.browseFiles")}
        </Link>
      </WfHero>

      <div className="wf-layout">
        <main className="wf-main">
          {c.body && (
            <p className="wf-body" style={{ marginBottom: 8 }}>
              <Linkified text={capText(c.body)} />
            </p>
          )}
          <NotesForCommit repo={full} sha={c.sha} />

          <SectionHead title={t("wf.commit.object")} hint={t("wf.commit.exactObject")} />
          <div className="wf-card">
            <div className="wf-card-body">
              <KvRow label={t("wf.commit.author")}>
                <ClaimName name={c.author} /> {c.author_email && `<${c.author_email}>`}
              </KvRow>
              <KvRow label={t("wf.commit.committed")}>{relTime(c.commit_date)}</KvRow>
              {committerDiffers && (
                <KvRow label={t("wf.commit.committerKv")}>
                  <ClaimName name={c.committer} /> · {relTime(c.commit_date)}
                </KvRow>
              )}
              <KvRow label={t("wf.commit.parentKv")}>
                {c.parents.length === 0 ? "—" : c.parents.map((p) => p.slice(0, 7)).join(" ")}
              </KvRow>
              <KvRow label={t("wf.commit.trailersKv")}>
                {capText(
                  (c.trailers ?? []).map((tr) => `${capText(tr.key, 40)}: ${capText(tr.value, 200)}`).join(" · "),
                  600,
                ) || "—"}
              </KvRow>
            </div>
            <div className="wf-card-note">{t("wf.commit.objectNote")}</div>
          </div>

          <SectionHead
            title={t("commit.filesChanged")}
            hint={`${stats.length} ${stats.length === 1 ? t("commit.diffstat.file") : t("commit.diffstat.files")}${t("commit.diffstat.additions", { n: add })}${t("commit.diffstat.deletions", { n: del })}`}
          />
          <div className="wf-card">
            <ul className="wf-filelist">
              {stats.map((s) => (
                <li key={s.path}>
                  <a href={`#d-${encodeURIComponent(s.path)}`}>{s.path}</a>
                  <span>
                    {s.additions < 0 ? (
                      <span className="muted small">{t("commit.binary")}</span>
                    ) : (
                      <span className="small">
                        <span className="add">+{s.additions}</span> <span className="del">−{s.deletions}</span>
                      </span>
                    )}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        </main>

        <aside className="wf-side" aria-label={t("wf.commit.sideAria")}>
          <OptionalBoundary
            loading={<SideCard title={t("wf.commit.noteRefs")}>…</SideCard>}
            error={<SideCard title={t("wf.commit.noteRefs")}>—</SideCard>}
          >
            <SideCard title={t("wf.commit.noteRefs")} note={t("wf.commit.noteRefsNote")}>
              <NoteRefs repo={full} />
            </SideCard>
          </OptionalBoundary>
          <OptionalBoundary
            loading={<SideCard title={t("wf.commit.related")}>…</SideCard>}
            error={<SideCard title={t("wf.commit.related")}>—</SideCard>}
          >
            <RelatedCard repo={full} id={typed.kind === "plain" ? null : typed.id} sha={c.sha} />
          </OptionalBoundary>
          <SideCard title={t("wf.commit.readGit")}>
            <KvRow label={t("wf.commit.cmdCommit")}>git show {short}</KvRow>
            <KvRow label={t("wf.commit.cmdNote")}>git notes --ref=&lt;name&gt; show {short}</KvRow>
            <KvRow label={t("wf.commit.cmdAllNotes")}>git log --show-notes</KvRow>
          </SideCard>
        </aside>
      </div>

      <div className="diffstat row wrap gap">
        <span className="spacer" />
        <span className="seg">
          <button className={split ? "" : "active"} onClick={() => setSplit(false)}>
            {t("commit.unified")}
          </button>
          <button className={split ? "active" : ""} onClick={() => setSplit(true)}>
            {t("commit.split")}
          </button>
        </span>
      </div>

      {files.map((f, i) => (
        <div key={f.name + i} id={`d-${encodeURIComponent(f.name)}`} className="diff-file">
          <FileDiff fileDiff={f} options={{ diffStyle: split ? "split" : "unified", themeType: "light", overflow: "scroll" }} />
        </div>
      ))}
      {files.length === 0 && stats.length > 0 && (
        <Box>
          <pre className="pad code-block">{data.patch}</pre>
        </Box>
      )}
    </>
  );
}

function NoteRefs({ repo }: { repo: string }) {
  const refs = useData(`notes-refs:${repo}`, () => loadNotesRefs(repo), 30_000);
  if (refs.length === 0) return <span className="muted small">—</span>;
  return (
    <>
      {refs.map((name) => (
        <NoteRefCount key={name} repo={repo} name={name} />
      ))}
    </>
  );
}

/** Related issue / code branch, derived from the typed subject prefix and
 * checked with per-ref lookups (no truncated branch list). */
function RelatedCard({ repo, id, sha }: { repo: string; id: string | null; sha: string }) {
  const { t } = useI18n();
  const issueRef = id ? `refs/issues/${id}` : null;
  const issue = useData(`issue-exists:${repo}:${id ?? ""}`, async () => {
    if (!issueRef) return false;
    try {
      await api.refByName(repo, issueRef);
      return true;
    } catch (e) {
      // Only "this ref does not exist" is "no related issue"; anything else
      // degrades to the boundary's "—" instead of silently hiding the card.
      if (e instanceof ApiError && e.status === 404) return false;
      throw e;
    }
  }, 30_000);
  const branch = useData(`branch-tip:${repo}:feat/${id ?? ""}`, () => (id ? loadBranchTip(repo, `feat/${id}`) : Promise.resolve(null)), 30_000);
  if (!issue && !branch) return <SideCard title={t("wf.commit.related")}>—</SideCard>;
  return (
    <SideCard title={t("wf.commit.related")}>
      {issue && (
        <KvRow label={t("wf.commit.issue")}>
          <Link to={`/${repo}/issues/${encodeURIComponent(id ?? "")}`}>{issueRef}</Link>
        </KvRow>
      )}
      {branch && <KvRow label={t("wf.commit.codeBranch")}>{`feat/${id}`}</KvRow>}
      {issue && (
        <OptionalBoundary loading={null} error={null}>
          <RelatedCi repo={repo} id={id ?? ""} sha={sha} />
        </OptionalBoundary>
      )}
    </SideCard>
  );
}

/** The issue ref's CI event for this exact commit, when one is recorded.
 * Reuses IssueRecord's exact cache key/loader so opening the record and the
 * commit costs one fetch. */
export function RelatedCi({ repo, id, sha }: { repo: string; id: string; sha: string }) {
  const { t } = useI18n();
  const record = useData(`issue-record:${repo}:${id}`, () => loadIssueRecord(repo, id, 100), 15_000);
  const ci = record.commits.map(eventOf).find((e) => {
    if (e.kind !== "ci") return false;
    return sameOid(sha, e.trailers.Commit);
  });
  if (!ci) return null;
  return <KvRow label={t("wf.commit.ci")}>{ci.trailers.Conclusion || ci.trailers.Status || "—"}</KvRow>;
}
