import { Fragment, useState, useTransition } from "react";
import { Link, useParams } from "react-router-dom";
import { api, type Commit, type Resolved } from "../api";
import { useRepo } from "./RepoLayout";
import { useData } from "../data";
import { loadBranchPage } from "../issue-data";
import { capText, commitChips, eventOf } from "../workflow";
import { loadAnnotatedShas, loadNotesRefs } from "../notes";
import { Avatar } from "../components/CommitRow";
import { NoteBadge, NoteRefCount } from "../components/NoteBadge";
import { RefBar } from "../components/RefBar";
import { OptionalBoundary } from "../components/Loading";
import { ClaimName, KindPill, KvRow, RefChip, Seg, Sep, SideCard, WfBadge, WfHero } from "../components/wf";
import { relTime } from "../format";
import { useI18n, type I18nKey, type Lang } from "../i18n";

export function CommitsPage() {
  const { full } = useRepo();
  const rest = useParams()["*"] ?? "";
  const r = useData(`resolve:${full}:${rest}`, () => api.resolve(full, rest));
  return <CommitList key={`${r.sha}:${r.path}`} full={full} r={r} />;
}

type HistoryFilter = "all" | "merges" | "notes";

const KIND_KEYS: Record<Resolved["kind"], I18nKey> = {
  branch: "refbar.kind.branch",
  tag: "refbar.kind.tag",
  commit: "refbar.kind.commit",
  ref: "refbar.kind.ref",
};

/** Route's language tag for date formatting (the grouping must follow the UI
 * language, not the browser locale). */
function dateLocale(lang: Lang): string {
  return lang === "zh-CN" ? "zh-CN" : lang === "zh-TW" ? "zh-TW" : "en";
}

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
            {capText(c.subject, 300)}
          </Link>
          <Link className="wf-sha" to={`/${repo}/commit/${c.sha}`}>
            {c.sha.slice(0, 7)}
          </Link>
          {chips.map((ch, i) => (
            <WfBadge key={`${ch.label}:${i}`} tone={ch.tone === "merge" ? "merge" : ch.tone === "ok" ? "ok" : ch.tone === "warn" ? "warn" : "plain"}>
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

/** Local calendar-day key (YYYY-MM-DD) for Today/Yesterday grouping. */
function dayKey(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

/** The day-grouped timeline rows (shared by the plain and the notes view).
 * "Today · …" / "Yesterday · …" follow the mockup; older days show the plain
 * localized date. */
function CommitGroups({ repo, commits }: { repo: string; commits: Commit[] }) {
  const { t, lang } = useI18n();
  const locale = dateLocale(lang);
  const today = dayKey(new Date());
  // Yesterday by calendar arithmetic (Date.now() - 24h mislabels across DST).
  const y = new Date();
  y.setDate(y.getDate() - 1);
  const yesterday = dayKey(y);
  const groups: { key: string; label: string; commits: Commit[] }[] = [];
  for (const c of commits) {
    const when = new Date(c.commit_date);
    const key = dayKey(when);
    const day = when.toLocaleDateString(locale, { month: "long", day: "numeric" });
    const label =
      key === today
        ? t("wf.commits.day.today", { day })
        : key === yesterday
          ? t("wf.commits.day.yesterday", { day })
          : when.toLocaleDateString(locale, { year: "numeric", month: "long", day: "numeric" });
    const g = groups[groups.length - 1];
    if (g && g.key === key) g.commits.push(c);
    else groups.push({ key, label, commits: [c] });
  }
  return (
    <div className="wf-timeline wf-commits">
      {groups.map((g) => (
        <Fragment key={g.key}>
          <div className="wf-day">{g.label}</div>
          {g.commits.map((c) => (
            <WfCommitRow key={c.sha} repo={repo} c={c} />
          ))}
        </Fragment>
      ))}
    </div>
  );
}

/** The "Notes" filter needs the annotated set; it is loaded lazily — only
 * when the filter is selected — and shared through the `notes-shas:` entry. */
function NotesHistory({ repo, refKey, commits, query }: { repo: string; refKey: string; commits: Commit[]; query: string }) {
  const { t } = useI18n();
  const annotated = useData(
    `notes-shas:${repo}:${refKey}:${commits.length}:${commits[0]?.sha ?? ""}`,
    () => loadAnnotatedShas(repo, commits.map((c) => c.sha)),
    15_000,
  );
  const needle = query.trim().toLowerCase();
  const rows = commits.filter(
    (c) => annotated.has(c.sha) && (!needle || `${c.subject}\n${c.author}\n${c.sha}`.toLowerCase().includes(needle)),
  );
  return rows.length === 0 ? <div className="pad muted">{t("wf.commits.none")}</div> : <CommitGroups repo={repo} commits={rows} />;
}

/** Sidebar "Branches": the picker lives in the RefBar; this is the summary. */
function BranchesCard({ repo }: { repo: string }) {
  const { t } = useI18n();
  const { refs } = useRepo();
  return (
    <OptionalBoundary
      loading={<SideCard title={t("wf.commits.branches")}>…</SideCard>}
      error={<SideCard title={t("wf.commits.branches")}>—</SideCard>}
    >
      <BranchesBody repo={repo} head={refs.head?.name} />
    </OptionalBoundary>
  );
}

function BranchesBody({ repo, head }: { repo: string; head?: string }) {
  const { t } = useI18n();
  const page = useData(`branchpage:${repo}:1000`, () => loadBranchPage(repo, 1000), 30_000);
  const branches = page.refs;
  // `head` is the repository default branch (pill: "default"), not necessarily
  // the viewed ref; the card sorts it first by design and says so.
  const ordered = head ? [...branches.filter((b) => b.name === head), ...branches.filter((b) => b.name !== head)] : branches;
  const shown = ordered.slice(0, 8);
  const hidden = Math.max(0, ordered.length - shown.length);
  // The refs page itself can be truncated; "N+" says so instead of claiming an exact count.
  const hiddenLabel = page.more ? `${hidden}+` : hidden;
  return (
    <SideCard title={t("wf.commits.branches")}>
      {shown.map((b) => (
        <KvRow key={b.name} label={<Link to={`/${repo}/commits/${b.name}`}>{b.name}</Link>}>
          {b.sha.slice(0, 7)}
          {head === b.name && <span className="pill default">{t("refbar.default")}</span>}
        </KvRow>
      ))}
      {hidden > 0 && <div className="muted small">{t("wf.commits.moreBranches", { n: hiddenLabel })}</div>}
    </SideCard>
  );
}

/** Sidebar "CI in this history": the newest ci(…) event of the loaded page.
 * Page-local by design — it does not claim to be the branch's latest CI. */
function LatestCi({ commits }: { commits: Commit[] }) {
  const { t } = useI18n();
  const ci = commits.map(eventOf).find((e) => e.kind === "ci");
  if (!ci) return <SideCard title={t("wf.commits.ciInHistory")}>{t("wf.commits.ciNone")}</SideCard>;
  const conclusion = ci.trailers.Conclusion ?? "";
  const ok = conclusion.toLowerCase() === "success";
  return (
    <SideCard title={t("wf.commits.ciInHistory")} note={t("wf.commits.selfReported")}>
      <div className="wf-kvrow">
        <span>
          <WfBadge tone={ok ? "ok" : "warn"}>
            {ok ? "✓" : "!"} {conclusion || t("wf.record.noConclusion")}
          </WfBadge>{" "}
          {ci.trailers.Commit?.slice(0, 7)}
        </span>
      </div>
      <KvRow label={t("wf.record.runner")}>
        <ClaimName name={ci.trailers.Runner ?? null} />
      </KvRow>
    </SideCard>
  );
}

/** Sidebar "Notes": annotated count for this page + per-ref bounds. */
function NotesSummary({ full, refKey, commits }: { full: string; refKey: string; commits: Commit[] }) {
  const { t } = useI18n();
  return (
    <OptionalBoundary
      loading={<SideCard title={t("wf.commits.notesCard")}>…</SideCard>}
      error={<SideCard title={t("wf.commits.notesCard")}>—</SideCard>}
    >
      <NotesSummaryBody full={full} refKey={refKey} commits={commits} />
    </OptionalBoundary>
  );
}

function NotesSummaryBody({ full, refKey, commits }: { full: string; refKey: string; commits: Commit[] }) {
  const { t } = useI18n();
  const annotated = useData(
    `notes-shas:${full}:${refKey}:${commits.length}:${commits[0]?.sha ?? ""}`,
    () => loadAnnotatedShas(full, commits.map((c) => c.sha)),
    15_000,
  );
  const refs = useData(`notes-refs:${full}`, () => loadNotesRefs(full), 30_000);
  return (
    <SideCard title={t("wf.commits.notesCard")} note={t("wf.commits.notesNote")}>
      <KvRow label={t("wf.commits.annotated")}>{annotated.size}</KvRow>
      {refs.map((name) => (
        <NoteRefCount key={name} repo={full} name={name} />
      ))}
      <KvRow label={t("notes.all")}>
        <Link to={`/${full}/notes`}>→</Link>
      </KvRow>
    </SideCard>
  );
}

/** History from a resolved sha: every page request is sha-addressed and
 * therefore immutable/cacheable. The first page suspends (route skeleton);
 * further pages are appended inside a transition, so the list never flashes. */
function CommitList({ full, r }: { full: string; r: Resolved }) {
  const { t } = useI18n();
  const [query, setQuery] = useState("");
  const [seg, setSeg] = useState<HistoryFilter>("all");
  const [isPending, startTransition] = useTransition();
  const first = useData(`commits:${full}:${r.sha}:${r.path}:0`, () => api.commits(full, r.sha, r.path, 0), Infinity);
  const [extra, setExtra] = useState<{ commits: Commit[]; more: boolean }>({ commits: [], more: first.more });
  const loadMore = () =>
    startTransition(async () => {
      // Next page starts after every commit already shown.
      const skip = first.commits.length + extra.commits.length;
      const page = await api.commits(full, r.sha, r.path, skip);
      startTransition(() => setExtra((e) => ({ commits: [...e.commits, ...page.commits], more: page.more })));
    });
  const commits = [...first.commits, ...extra.commits];
  const refKey = `${r.sha}:${r.path}`;

  const needle = query.trim().toLowerCase();
  const filtered = commits.filter((c) => {
    if (needle && !`${c.subject}\n${c.author}\n${c.sha}`.toLowerCase().includes(needle)) return false;
    if (seg === "merges") return c.parents.length > 1;
    return true;
  });

  return (
    <>
      <WfHero eyebrow={t("wf.commits.eyebrow", { ref: r.ref })} title={t("wf.commits.title")}>
        <KindPill>{t(KIND_KEYS[r.kind])}</KindPill>
        <RefChip value={r.ref} />
        <Sep />
        <span>
          {t("wf.commits.count", { n: commits.length })}
          {extra.more ? "+" : ""}
        </span>
      </WfHero>
      <div style={{ marginTop: 12 }}>
        <RefBar refname={r.ref} refKind={r.kind} path={r.path} page="commits" />
      </div>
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
          onChange={(v) => setSeg(v as HistoryFilter)}
        />
      </div>
      <div className="wf-layout">
        <main className="wf-main">
          {seg === "notes" ? (
            <OptionalBoundary
              loading={<div className="wf-timeline"><div className="pad muted">{t("commits.loading")}</div></div>}
              error={<div className="wf-empty">{t("wf.commits.notesError")}</div>}
            >
              <NotesHistory repo={full} refKey={refKey} commits={commits} query={query} />
            </OptionalBoundary>
          ) : filtered.length === 0 ? (
            <div className="wf-timeline">
              <div className="pad muted">{commits.length === 0 ? t("commits.empty") : t("wf.commits.none")}</div>
            </div>
          ) : (
            <CommitGroups repo={full} commits={filtered} />
          )}
          {extra.more && (
            <div className="center pad">
              <button className="btn" disabled={isPending} aria-busy={isPending} onClick={loadMore}>
                {isPending ? t("commits.loading") : t("commits.older")}
              </button>
            </div>
          )}
        </main>
        <aside className="wf-side" aria-label={t("wf.commits.sideAria")}>
          <BranchesCard repo={full} />
          <LatestCi commits={commits} />
          <NotesSummary full={full} refKey={refKey} commits={commits} />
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
