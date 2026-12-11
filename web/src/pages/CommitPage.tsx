import { Suspense, useMemo, useState } from "react";
import { Link, useParams } from "react-router-dom";
import { parsePatchFiles } from "@pierre/diffs";
import { FileDiff } from "@pierre/diffs/react";
import { api } from "../api";
import { useData } from "../data";
import { useRepo } from "./RepoLayout";
import { loadBranchTips } from "../issue-data";
import { loadNotesRefs } from "../notes";
import { parseSubject } from "../workflow";
import { Box } from "../components/Layout";
import { Avatar } from "../components/CommitRow";
import { Linkified } from "../components/CommitMessage";
import { NotesForCommit } from "../components/NotesForCommit";
import { NoteRefCount } from "../components/NoteBadge";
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
  return (
    <>
      <WfHero eyebrow={t("wf.commit.eyebrow", { sha: short })} title={c.subject}>
        <span className="row wrap gap">
          <Avatar name={c.author} />
          <span>
            <ClaimName name={c.author} />{" "}
            {c.author_email && <code className="muted">&lt;{c.author_email}&gt;</code>}
          </span>
        </span>
        <Sep />
        <span>{relTime(c.commit_date)}</span>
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
        {(c.trailers ?? []).map((tr) => (
          <WfBadge key={tr.key}>
            {tr.key}: {tr.value}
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
              <Linkified text={c.body} />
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
              <KvRow label={t("wf.commit.parentKv")}>
                {c.parents.length === 0 ? "—" : c.parents.map((p) => p.slice(0, 7)).join(" ")}
              </KvRow>
              <KvRow label={t("wf.commit.trailersKv")}>
                {(c.trailers ?? []).map((tr) => `${tr.key}: ${tr.value}`).join(" · ") || "—"}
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
          <SideCard title={t("wf.commit.noteRefs")} note={t("wf.commit.noteRefsNote")}>
            <NoteRefs repo={full} />
          </SideCard>
          <Suspense fallback={<SideCard title={t("wf.commit.related")}>…</SideCard>}>
            <RelatedCard repo={full} id={typed.kind === "plain" ? null : typed.id} />
          </Suspense>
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

/** Related issue / code branch, derived from the typed subject prefix. */
function RelatedCard({ repo, id }: { repo: string; id: string | null }) {
  const { t } = useI18n();
  const refs = useData(`issue-refs:${repo}`, () => api.refsAll(repo, { prefix: "refs/issues", n: 1000 }), 30_000);
  const branches = useData(`branchtips:${repo}`, () => loadBranchTips(repo, 200), 30_000);
  const issueRef = id ? `refs/issues/${id}` : null;
  const hasIssue = !!issueRef && refs.refs.some((r) => r.name === issueRef);
  const branch = id && `feat/${id}` in branches ? `feat/${id}` : null;
  if (!hasIssue && !branch) return <SideCard title={t("wf.commit.related")}>—</SideCard>;
  return (
    <SideCard title={t("wf.commit.related")}>
      {hasIssue && (
        <KvRow label={t("wf.commit.issue")}>
          <Link to={`/${repo}/issues/${encodeURIComponent(id ?? "")}`}>{issueRef}</Link>
        </KvRow>
      )}
      {branch && <KvRow label={t("wf.commit.codeBranch")}>{branch}</KvRow>}
    </SideCard>
  );
}
