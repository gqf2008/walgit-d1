import { useState, useTransition, type ReactNode } from "react";
import { Link, useParams } from "react-router-dom";
import { type RefInfo } from "../api";
import { useData } from "../data";
import { useRepo } from "./RepoLayout";
import { loadBranchTips, loadIssueEvents, loadIssueRefPage, loadIssueTitle } from "../issue-data";
import { deriveIssue, filterIssues, issueDot, sortIssuesNewestFirst, type IssueDerived } from "../workflow";
import { ClaimName, GitCommands, KindPill, RefChip, Seg, SectionHead, Sep, WfBadge, WfHero } from "../components/wf";
import { relTime } from "../format";
import { IssueRecord } from "./IssueRecord";
import { useI18n, type TFunc } from "../i18n";

const PREFIX = "refs/issues/";
const PAGE = 50;

export function IssuesPage() {
  const { full } = useRepo();
  const rest = (useParams()["*"] ?? "").replace(/^\/+|\/+$/g, "");
  return rest ? <IssueRecord key={rest} repo={full} id={rest} /> : <IssueList key={full} repo={full} />;
}

async function deriveOne(repo: string, r: RefInfo, branchTips: Record<string, string>): Promise<IssueDerived> {
  const id = r.name.slice(PREFIX.length);
  const [{ commits, more }, title] = await Promise.all([loadIssueEvents(repo, id), loadIssueTitle(repo, id)]);
  return deriveIssue(id, commits, more, { branchTips, title: title ?? undefined });
}

/** One refs/issues page → derived rows. The commits page per issue is the
 * O(work items × commits) remote-read cost the brief notes. */
async function loadIssuePage(repo: string, after?: string): Promise<{ rows: IssueDerived[]; refMore: boolean; after?: string }> {
  const [page, branchTips] = await Promise.all([loadIssueRefPage(repo, after, PAGE), loadBranchTips(repo)]);
  const rows = await Promise.all(page.refs.map((r) => deriveOne(repo, r, branchTips)));
  return { rows, refMore: page.more, after: page.refs.at(-1)?.name };
}

function verdictLabel(t: TFunc, verdict: string): { label: string; tone: "ok" | "warn" | "plain" } {
  const v = verdict.toLowerCase();
  if (v === "approve") return { label: t("wf.issues.reviewApprove"), tone: "ok" };
  if (v === "request-changes" || v === "request_changes" || v === "request changes") return { label: t("wf.issues.changesRequested"), tone: "warn" };
  return { label: t("wf.issues.awaitingReview"), tone: "plain" };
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
      const v = verdictLabel(t, d.review.verdict);
      badges.push(
        <WfBadge key="adv" tone={v.tone}>
          {v.label}
        </WfBadge>,
      );
    }
  } else if (d.decision.state === "advice") {
    const v = verdictLabel(t, d.decision.verdict);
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
  if (d.ci?.conclusion) {
    const ok = d.ci.conclusion.toLowerCase() === "success";
    badges.push(
      <WfBadge key="ci" tone={ok ? "ok" : "warn"}>
        {ok ? t("wf.issues.ciSuccess") : t("wf.issues.ciFailure")}
      </WfBadge>,
    );
  } else if (!d.merged) {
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
          <Link to={`/${repo}/issues/${encodeURIComponent(d.id)}`}>{d.title}</Link>
        </div>
        <div className="wf-issue-meta">
          <b>{d.id}</b> · <ClaimName name={d.author} /> · {t("wf.issues.updated", { time: relTime(d.updated) })} ·{" "}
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

function IssueList({ repo }: { repo: string }) {
  const { t } = useI18n();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<"all" | "open" | "merged">("all");
  const first = useData(`issues:${repo}`, () => loadIssuePage(repo), 30_000);
  const [extra, setExtra] = useState<{ rows: IssueDerived[]; refMore: boolean; after?: string } | null>(null);
  const [isPending, startTransition] = useTransition();
  const rowsAll = extra ? [...first.rows, ...extra.rows] : first.rows;
  const refMore = extra ? extra.refMore : first.refMore;
  const after = extra ? extra.after : first.after;
  const loadMore = () =>
    startTransition(async () => {
      const next = await loadIssuePage(repo, after);
      setExtra((prev) => ({ rows: [...(prev?.rows ?? first.rows), ...next.rows], refMore: next.refMore, after: next.after }));
    });
  const filtered = filterIssues(rowsAll, query).filter((d) =>
    filter === "all" ? true : filter === "merged" ? d.merged : !d.merged,
  );
  const rows = sortIssuesNewestFirst(filtered);
  return (
    <>
      <WfHero eyebrow={t("wf.issues.eyebrow")} title={t("wf.issues.title")}>
        <KindPill>ref</KindPill>
        <RefChip value="refs/issues/*" />
        <Sep />
        <span>{t("wf.issues.count", { n: rowsAll.length })}</span>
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
          <div className="pad muted">{rowsAll.length === 0 ? t("issues.empty") : t("wf.issues.none")}</div>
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
