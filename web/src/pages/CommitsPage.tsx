import { Fragment, useState, useTransition } from "react";
import { Link, useParams } from "react-router-dom";
import { api, type Commit, type Resolved } from "../api";
import { useRepo } from "./RepoLayout";
import { useData } from "../data";
import { loadBranchTips } from "../issue-data";
import { commitChips, eventOf } from "../workflow";
import { loadAnnotatedShas, loadNotesRefs } from "../notes";
import { Avatar } from "../components/CommitRow";
import { NoteBadge, NoteRefCount } from "../components/NoteBadge";
import { ClaimName, KindPill, KvRow, RefChip, Seg, Sep, SideCard, WfBadge, WfHero } from "../components/wf";
import { relTime } from "../format";
import { useI18n } from "../i18n";

export function CommitsPage() {
  const { full } = useRepo();
  const rest = useParams()["*"] ?? "";
  const r = useData(`resolve:${full}:${rest}`, () => api.resolve(full, rest));
  return <CommitList key={`${r.sha}:${r.path}`} full={full} r={r} />;
}

type NoteFilter = "all" | "merges" | "notes";

/** One commit row of the workflow timeline: avatar, subject, sha chip, typed
 * chips, meta with the claimed author, and the note badge/excerpt. */
function WfCommitRow({ repo, c }: { repo: string; c: Commit }) {
  const { t } = useI18n();
  const chips = commitChips(c);
  return (
    <div className="wf-commit-row">
      <Avatar name={c.author} />
      <div className="commit-main">
        <div className="wf-commit-line">
          <Link to={`/${repo}/commit/${c.sha}`} className="commit-subject">
            {c.subject}
          </Link>
          <Link className="wf-sha" to={`/${repo}/commit/${c.sha}`}>
            {c.sha.slice(0, 7)}
          </Link>
          {chips.map((ch, i) => (
            <WfBadge key={i} tone={ch.tone === "merge" ? "merge" : ch.tone === "ok" ? "ok" : ch.tone === "warn" ? "warn" : "plain"}>
              {ch.label}
            </WfBadge>
          ))}
        </div>
        <div className="wf-commit-meta">
          <b>
            <ClaimName name={c.author} />
          </b>{" "}
          · {relTime(c.commit_date)}
          {c.parents.length > 1 && (
            <>
              {" "}
              · {t("commit.parents")} {c.parents.map((p) => p.slice(0, 7)).join(" ")}
            </>
          )}
        </div>
        <NoteBadge repo={repo} sha={c.sha} />
      </div>
    </div>
  );
}

/** Sidebar "Latest CI": the newest ci(…) event of the loaded page. */
function LatestCi({ commits }: { commits: Commit[] }) {
  const { t } = useI18n();
  const ci = commits.map(eventOf).find((e) => e.kind === "ci");
  if (!ci) return <SideCard title={t("wf.commits.latestCi")}>{t("wf.commits.ciNone")}</SideCard>;
  const conclusion = ci.trailers.Conclusion ?? "";
  const ok = conclusion.toLowerCase() === "success";
  return (
    <SideCard title={t("wf.commits.latestCi")} note={t("wf.commits.selfReported")}>
      <div className="wf-kvrow">
        <span>
          <WfBadge tone={ok ? "ok" : "warn"}>{ok ? "✓" : "!"} {conclusion || t("wf.record.noConclusion")}</WfBadge>{" "}
          {ci.trailers.Commit?.slice(0, 7)}
        </span>
      </div>
      <KvRow label={t("wf.record.runner")}>{ci.trailers.Runner ?? "—"}</KvRow>
    </SideCard>
  );
}

/** Sidebar "Notes": per-ref counts of what the index can see, honestly bounded. */
function NotesSummary({ full, annotatedCount }: { full: string; annotatedCount: number }) {
  const { t } = useI18n();
  const refs = useData(`notes-refs:${full}`, () => loadNotesRefs(full), 30_000);
  return (
    <SideCard title={t("wf.commits.notesCard")} note={t("wf.commits.notesNote")}>
      <KvRow label={t("wf.commits.annotated")}>{annotatedCount}</KvRow>
      {refs.map((name) => (
        <NoteRefCount key={name} repo={full} name={name} />
      ))}
      <KvRow label={t("notes.all")}>
        <Link to={`/${full}/notes`}>{t("wf.commit.allNotesLink")}</Link>
      </KvRow>
    </SideCard>
  );
}


/** History from a resolved sha: every page request is sha-addressed and
 * therefore immutable/cacheable. The first page suspends (route skeleton);
 * further pages are appended inside a transition, so the list never flashes. */
function CommitList({ full, r }: { full: string; r: Resolved }) {
  const { t } = useI18n();
  const { refs } = useRepo();
  const [query, setQuery] = useState("");
  const [seg, setSeg] = useState<NoteFilter>("all");
  const [isPending, startTransition] = useTransition();
  const first = useData(`commits:${full}:${r.sha}:${r.path}:0`, () => api.commits(full, r.sha, r.path, 0), Infinity);
  const [extra, setExtra] = useState<{ commits: Commit[]; more: boolean }>({ commits: [], more: first.more });
  const loadMore = () =>
    startTransition(async () => {
      const skip = first.commits.length + extra.commits.length;
      const page = await api.commits(full, r.sha, r.path, skip);
      startTransition(() => setExtra((e) => ({ commits: [...e.commits, ...page.commits], more: page.more })));
    });
  const commits = [...first.commits, ...extra.commits];

  const branches = useData(`branchtips:${full}`, () => loadBranchTips(full, 50), 30_000);
  const branchNames = Object.keys(branches).slice(0, 8);
  const annotated = useData(
    `notes-shas:${full}:${r.sha}:${commits.length}`,
    () => loadAnnotatedShas(full, commits.map((c) => c.sha)),
    15_000,
  );

  const needle = query.trim().toLowerCase();
  const filtered = commits.filter((c) => {
    if (needle && !`${c.subject}\n${c.author}\n${c.sha}`.toLowerCase().includes(needle)) return false;
    if (seg === "merges") return c.parents.length > 1;
    if (seg === "notes") return annotated.has(c.sha);
    return true;
  });

  // Group by committer day, GitHub style.
  const groups: { day: string; commits: Commit[] }[] = [];
  for (const c of filtered) {
    const day = new Date(c.commit_date).toLocaleDateString(undefined, { year: "numeric", month: "long", day: "numeric" });
    const g = groups[groups.length - 1];
    if (g && g.day === day) g.commits.push(c);
    else groups.push({ day, commits: [c] });
  }

  return (
    <>
      <WfHero eyebrow={t("wf.commits.eyebrow", { ref: r.ref })} title={t("wf.commits.title")}>
        <KindPill>{t(`refbar.kind.${r.kind}`)}</KindPill>
        <RefChip value={r.ref} />
        <Sep />
        <span>{t("wf.commits.count", { n: commits.length })}{extra.more ? "+" : ""}</span>
      </WfHero>
      <div className="wf-filterbar">
        <input
          type="search"
          value={query}
          placeholder={t("wf.commits.filter")}
          aria-label={t("wf.commits.filter")}
          onChange={(e) => setQuery(e.target.value)}
        />
        <Seg
          ariaLabel={t("wf.commits.filter")}
          options={[
            { value: "all", label: t("wf.commits.all") },
            { value: "merges", label: t("wf.commits.merges") },
            { value: "notes", label: t("wf.commits.notes") },
          ]}
          value={seg}
          onChange={(v) => setSeg(v as NoteFilter)}
        />
      </div>
      <div className="wf-layout">
        <main className="wf-main">
          <div className="wf-timeline">
            {groups.map((g) => (
              <Fragment key={g.day}>
                <div className="wf-day">{t("commits.onDay", { day: g.day })}</div>
                {g.commits.map((c) => (
                  <WfCommitRow key={c.sha} repo={full} c={c} />
                ))}
              </Fragment>
            ))}
            {filtered.length === 0 && <div className="pad muted">{commits.length === 0 ? t("commits.empty") : t("wf.issues.none")}</div>}
          </div>
          {extra.more && (
            <div className="center pad">
              <button className="btn" disabled={isPending} aria-busy={isPending} onClick={loadMore}>
                {isPending ? t("commits.loading") : t("commits.older")}
              </button>
            </div>
          )}
        </main>
        <aside className="wf-side" aria-label={t("wf.commits.sideAria")}>
          <SideCard title={t("wf.commits.branches")}>
            {branchNames.map((name) => (
              <KvRow key={name} label={<Link to={`/${full}/commits/${name}`}>{name}</Link>}>
                {(branches[name] ?? "").slice(0, 7)}
                {refs.head?.name === name && <span className="pill default">{t("refbar.default")}</span>}
              </KvRow>
            ))}
          </SideCard>
          <LatestCi commits={commits} />
          <NotesSummary full={full} annotatedCount={annotated.size} />
          <SideCard title={t("wf.commits.readGit")}>
            <KvRow label={t("wf.commits.cmdHistory")}>git log --graph {r.ref}</KvRow>
            <KvRow label={t("wf.commits.cmdOne")}>git show {commits[0]?.sha.slice(0, 7) ?? "<sha>"}</KvRow>
            <KvRow label={t("wf.commits.cmdNotes")}>git log --show-notes</KvRow>
          </SideCard>
        </aside>
      </div>
    </>
  );
}
