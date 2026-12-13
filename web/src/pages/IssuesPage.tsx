import { useState, useTransition, type ReactNode } from "react";
import { Link, useParams } from "react-router-dom";
import { useData } from "../data";
import { useRepo } from "./RepoLayout";
import { loadIssuePage, loadNamespaceCount } from "../issue-data";
import { capText, filterIssues, issueDot, sortIssuesNewestFirst, type IssueDerived } from "../workflow";
import { OptionalBoundary } from "../components/Loading";
import { ClaimName, GitCommands, KindPill, RefChip, Seg, SectionHead, Sep, WfBadge, WfHero } from "../components/wf";
import { relTime } from "../format";
import { IssueRecord } from "./IssueRecord";
import { useI18n, type TFunc } from "../i18n";

export function IssuesPage() {
  const { full } = useRepo();
  const rest = (useParams()["*"] ?? "").replace(/^\/+|\/+$/g, "");
  return rest ? <IssueRecord key={rest} repo={full} id={rest} /> : <IssueList key={full} repo={full} />;
}

/** Verdict label/tone, or the "earlier tip" warning when the advice does not
 * target the current code tip (never present stale advice as current). */
function verdictLabel(t: TFunc, verdict: string, current: boolean | null): { label: string; tone: "ok" | "warn" | "plain" } {
  if (current === false) return { label: t("wf.issues.reviewStale"), tone: "warn" };
  // Unknown target (truncated record / artifact not on this page): neutral, never green.
  if (current === null) return { label: t("wf.issues.reviewUnknown"), tone: "plain" };
  const v = verdict.toLowerCase();
  if (v === "approve") return { label: t("wf.issues.reviewApprove"), tone: "ok" };
  if (v === "request-changes" || v === "request_changes" || v === "request changes") return { label: t("wf.issues.changesRequested"), tone: "warn" };
  return { label: verdict, tone: "plain" };
}

function RowBadges({ d }: { d: IssueDerived }) {
  const { t } = useI18n();
  const badges: ReactNode[] = [];
  if (d.merged) {
    badges.push(
      <WfBadge key="dec" tone="ok">
        {t("wf.issues.leaderConfirmed")}
      </WfBadge>,
    );
    if (d.review?.verdict) {
      const v = verdictLabel(t, d.review.verdict, d.review.current);
      badges.push(
        <WfBadge key="adv" tone={v.tone}>
          {v.label}
        </WfBadge>,
      );
    }
  } else if (d.decision.state === "advice") {
    const v = verdictLabel(t, d.decision.verdict, d.review?.current ?? null);
    badges.push(
      <WfBadge key="dec" tone={v.tone}>
        {v.label}
      </WfBadge>,
    );
  } else if (d.stage) {
    badges.push(
      <WfBadge key="dec">{t("wf.issues.draft")}</WfBadge>,
      <WfBadge key="stg">{d.stage}</WfBadge>,
    );
  } else {
    badges.push(
      <WfBadge key="dec">{t("wf.issues.draft")}</WfBadge>,
    );
  }
  if (d.ci) {
    // Green only when the run is bound to the final tip AND concluded success;
    // stale runs and an unrecognized conclusion never read as success.
    const conclusion = d.ci.conclusion.toLowerCase();
    const tone = d.ci.onFinalTip && conclusion === "success" ? "ok" : "warn";
    const label = !d.ci.onFinalTip
      ? t("wf.issues.ciStale")
      : conclusion === "success"
        ? t("wf.issues.ciSuccess")
        : conclusion === "failure"
          ? t("wf.issues.ciFailure")
          : t("wf.issues.ciUnknown");
    badges.push(
      <WfBadge key="ci" tone={tone}>
        {label}
      </WfBadge>,
    );
  } else if (!d.merged && d.decision.state !== "awaiting") {
    // A draft has not asked for review yet; the mockup shows only the draft
    // chip there. "CI not run" appears once there is a verdict to weigh.
    badges.push(
      <WfBadge key="ci">{t("wf.issues.ciNotRun")}</WfBadge>,
    );
  }
  return <div className="wf-issue-badges">{badges}</div>;
}

function IssueRow({ d, repo }: { d: IssueDerived; repo: string }) {
  const { t } = useI18n();
  const dot = issueDot(d);
  const aria = dot === "merged" ? t("wf.issues.stateMerged") : dot === "review" ? t("wf.issues.stateReview") : t("wf.issues.stateDraft");
  const n = d.more ? `${d.count}+` : String(d.count);
  return (
    <div className="wf-issue-row">
      <span className={`wf-issue-state ${dot}`} role="img" aria-label={aria} />
      <div>
        <div className="wf-issue-title">
          <Link to={`/${repo}/issues/${encodeURIComponent(d.id)}`}>{capText(d.title, 300)}</Link>
        </div>
        <div className="wf-issue-meta">
          <b>{d.id}</b> · {d.author ? <ClaimName name={d.author} /> : t("wf.issues.unknownAuthor")} ·{" "}
          {t("wf.issues.updated", { time: relTime(d.updated) })} ·{" "}
          {d.codeBranch ? (
            <>
              {t("wf.issues.branch")} <code>{d.codeBranch}</code>
            </>
          ) : (
            t("wf.issues.noBranch")
          )}
        </div>
        <RowBadges d={d} />
      </div>
      <div className="wf-issue-stats">
        <span className="mono">refs/issues/{d.id}</span>
        <span>{t("wf.issues.events", { n })}</span>
      </div>
    </div>
  );
}

/** The tab's exact refs count, not the loaded page size. */
function IssueCount({ repo }: { repo: string }) {
  const { t } = useI18n();
  const n = useData(`tabcount:issues:${repo}`, () => loadNamespaceCount(repo, "issues"), 15_000);
  return <span>{t("wf.issues.count", { n: n.more ? `${n.count}+` : n.count })}</span>;
}

function IssueList({ repo }: { repo: string }) {
  const { t } = useI18n();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<"all" | "open" | "merged">("all");
  const first = useData(`issues:${repo}`, () => loadIssuePage(repo), 30_000);
  // Appended pages only — `first` is prepended exactly once at render time.
  const [extra, setExtra] = useState<{ rows: IssueDerived[]; refMore: boolean; after?: string; failed: number } | null>(null);
  const [isPending, startTransition] = useTransition();
  const rowsAll = extra ? [...first.rows, ...extra.rows] : first.rows;
  const refMore = extra ? extra.refMore : first.refMore;
  const after = extra ? extra.after : first.after;
  const failedAll = first.failed + (extra?.failed ?? 0);
  const loadMore = () =>
    startTransition(async () => {
      const next = await loadIssuePage(repo, after);
      setExtra((prev) => ({ rows: [...(prev?.rows ?? []), ...next.rows], refMore: next.refMore, after: next.after, failed: (prev?.failed ?? 0) + next.failed }));
    });
  const filtered = filterIssues(rowsAll, query).filter((d) =>
    filter === "all" ? true : filter === "merged" ? d.merged : !d.merged,
  );
  const rows = sortIssuesNewestFirst(filtered);
  return (
    <>
      <WfHero eyebrow={t("wf.issues.eyebrow")} title={t("wf.issues.title")}>
        <KindPill>{t("refbar.kind.ref")}</KindPill>
        <RefChip value="refs/issues/*" />
        <Sep />
        <OptionalBoundary loading={<span>…</span>} error={<span>—</span>}>
          <IssueCount repo={repo} />
        </OptionalBoundary>
        <Sep />
        <span>{t("wf.issues.tagline")}</span>
      </WfHero>
      <div className="wf-filterbar">
        <input
          type="search"
          value={query}
          placeholder={t("wf.issues.filter")}
          aria-label={t("wf.issues.filter")}
          onChange={(e) => setQuery(e.target.value)}
        />
        <Seg
          ariaLabel={t("wf.issues.filter")}
          options={[
            { value: "all", label: t("wf.issues.all") },
            { value: "open", label: t("wf.issues.open") },
            { value: "merged", label: t("wf.issues.merged") },
          ]}
          value={filter}
          onChange={(v) => setFilter(v as "all" | "open" | "merged")}
        />
      </div>
      <SectionHead title={t("wf.issues.list")} hint={t("wf.issues.newestFirst")} />
      <div className="wf-listbox">
        {rows.length === 0 ? (
          <div className="pad muted">{rowsAll.length === 0 && failedAll > 0 ? t("wf.issues.loadFailed") : rowsAll.length === 0 ? t("issues.empty") : t("wf.issues.none")}</div>
        ) : (
          rows.map((d) => <IssueRow key={d.id} d={d} repo={repo} />)
        )}
      </div>
      {refMore && (
        <div className="center pad">
          <button className="btn" disabled={isPending} aria-busy={isPending} onClick={loadMore}>
            {isPending ? t("commits.loading") : t("commits.older")}
          </button>
        </div>
      )}
      <GitCommands
        title={t("wf.issues.howRead")}
        hint={t("wf.issues.ordinaryGit")}
        rows={[
          [t("wf.issues.cmdList"), "git for-each-ref refs/issues"],
          [t("wf.issues.cmdOne"), "git log refs/issues/<id>"],
          [t("wf.issues.cmdArtifact"), "git show refs/issues/<id>:design.md"],
        ]}
        note={t("wf.issues.listNote")}
      />
    </>
  );
}
