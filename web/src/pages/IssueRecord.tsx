import { useState, useTransition } from "react";
import { Link } from "react-router-dom";
import { useData } from "../data";
import { useRepo } from "./RepoLayout";
import { loadIssueEvents, loadIssueRecord } from "../issue-data";
import { capText, deriveIssue, trailerOf, type IssueEvent } from "../workflow";
import { loadNotes } from "../notes";
import { ClaimName, GitCommands, KindPill, KvRow, RefChip, SectionHead, Sep, SideCard, WfBadge, WfHero } from "../components/wf";
import { Linkified } from "../components/CommitMessage";
import { OptionalBoundary } from "../components/Loading";
import { messageTime, relTime } from "../format";
import { useI18n } from "../i18n";

const PAGE = 100;

const NODE_LETTER: Record<string, string> = {
  card: "i",
  design: "d",
  verify: "v",
  accept: "a",
  review: "r",
  ci: "c",
  artifact: "f",
};

/** Values that name an artifact of the record tree (e.g. a Findings path)
 * become links into the existing blob route for the issue ref. */
const PATH_RE = /^[\w][\w./-]*$/;
const SHA_RE = /^[0-9a-f]{7,40}$/;

function ArtifactValue({ repo, id, value }: { repo: string; id: string; value: string }) {
  if (SHA_RE.test(value)) {
    return (
      <Link className="sha" to={`/${repo}/commit/${value}`}>
        {value.slice(0, 7)}
      </Link>
    );
  }
  if (PATH_RE.test(value) && (value.includes("/") || value.endsWith(".md"))) {
    return (
      <Link to={`/${repo}/blob/refs/issues/${encodeURIComponent(id)}/${value}`} title={value}>
        {capText(value, 300)}
      </Link>
    );
  }
  // Keep every href complete: linkify the full value and cap only plain labels.
  return /https?:\/\//.test(value) ? <Linkified text={value} /> : <>{capText(value, 300)}</>;
}

/** One typed event of the record (newest last): node, subject, meta, body,
 * trailer chips with artifact/commit links, and the inline note excerpt. */
function TimelineEvent({ repo, id, ev }: { repo: string; id: string; ev: IssueEvent }) {
  const { t } = useI18n();
  const c = ev.commit;
  const letter = NODE_LETTER[ev.kind] ?? "·";
  const cls = ev.kind === "review" ? "wf-event review" : ev.kind === "accept" ? "wf-event merge" : "wf-event";
  const entries: [string, string][] = Object.entries(ev.trailers);
  let verdict: string | null = null;
  if (ev.kind === "review") verdict = trailerOf(ev, "Decision") ?? null;
  if (ev.kind === "ci") verdict = trailerOf(ev, "Conclusion") ?? null;
  if (ev.kind === "accept") verdict = t("wf.record.mergedBadge");
  const badge = verdict ?? (ev.kind === "plain" ? null : ev.kind);
  const tone =
    ev.kind === "accept"
      ? "ok"
      : verdict && /approve|success/i.test(verdict)
        ? "ok"
        : verdict && /request.changes|failure/i.test(verdict)
          ? "warn"
          : "plain";
  return (
    <article className={cls}>
      <div className="wf-node" aria-hidden>
        {letter}
      </div>
      <div className="eventbody">
        <div className="wf-eventtop">
          <span className="wf-subject">{capText(c.subject, 300)}</span>
          {badge && <WfBadge tone={tone as "ok" | "warn" | "plain"}>{capText(badge, 120)}</WfBadge>}
        </div>
        <div className="wf-meta">
          <b>
            <ClaimName name={c.author} />
          </b>{" "}
          · {relTime(c.commit_date)} ·{" "}
          <Link className="wf-sha" to={`/${repo}/commit/${c.sha}`}>
            {c.sha.slice(0, 7)}
          </Link>
        </div>
        {c.body && (
          <p className="wf-body">
            <Linkified text={capText(c.body)} />
          </p>
        )}
        <div className="wf-trailers">
          {entries.map(([k, v]) => (
            <span key={k} className="wf-trailer">
              {capText(k, 40)}: <ArtifactValue repo={repo} id={id} value={v} />
            </span>
          ))}
        </div>
        <OptionalBoundary loading={null} error={null}>
          <EventNote repo={repo} sha={c.sha} />
        </OptionalBoundary>
      </div>
    </article>
  );
}

/** Inline note excerpt for an annotated commit (shared cache with the commit page). */
function EventNote({ repo, sha }: { repo: string; sha: string }) {
  const { t } = useI18n();
  const notes = useData(`notes-for:${repo}:${sha}`, () => loadNotes(repo, sha), 30_000);
  const first = notes[0];
  if (!first) return null;
  const text = first.blob.contents
    ? (first.blob.contents.trim().split("\n")[0] ?? "").slice(0, 160)
    : first.blob.too_large
      ? t("notes.tooLarge")
      : first.blob.binary
        ? t("notes.binary")
        : t("notes.blank");
  return (
    <div className="wf-note-inline">
      <WfBadge tone="ref">{t("wf.commit.noteBadge")}</WfBadge>
      <b>{first.refName}</b>
      <span>{text}</span>
      <Link to={`/${repo}/commit/${sha}`}>{t("wf.record.openCommit")}</Link>
    </div>
  );
}

export function IssueRecord({ repo, id }: { repo: string; id: string }) {
  const { t, lang } = useI18n();
  const { refs } = useRepo();
  // Events and optional metadata load in parallel behind one suspense point.
  const first = useData(`issue-record:${repo}:${id}`, () => loadIssueRecord(repo, id, PAGE), 15_000);
  const meta = first.meta;
  // Appended (older) pages only — the first page is prepended exactly once.
  const [extra, setExtra] = useState<{ commits: typeof first.commits; more: boolean } | null>(null);
  const [isPending, startTransition] = useTransition();
  const commits = [...first.commits, ...(extra?.commits ?? [])];
  const more = extra ? extra.more : first.more;
  const loadMore = () =>
    startTransition(async () => {
      const skip = first.commits.length + (extra?.commits.length ?? 0);
      const next = await loadIssueEvents(repo, id, PAGE, skip);
      setExtra((prev) => ({ commits: [...(prev?.commits ?? []), ...next.commits], more: next.more }));
    });
  const d = deriveIssue(id, commits, more, { codeTip: meta.codeTip, title: meta.title ?? undefined });
  const base = refs.head;

  const decisionLabel =
    d.decision.state === "confirmed"
      ? t("wf.issues.leaderConfirmed")
      : d.decision.state === "advice"
        ? t("wf.issues.awaitingMerge")
        : t("wf.issues.awaitingReview");
  const review = d.review;
  const ciOk = !!d.ci && d.ci.onFinalTip && d.ci.conclusion.toLowerCase() === "success";
  const mergeWhen = d.decision.state === "confirmed" ? messageTime(d.decision.merge.commit.commit_date, lang) : null;
  // A missing/invalid merge date must not render a green "Confirmed —".
  const confirmed = mergeWhen !== null && mergeWhen.label !== "—";

  return (
    <>
      <WfHero eyebrow={t("wf.record.eyebrow", { id })} title={capText(d.title, 300)}>
        <KindPill>{t("refbar.kind.ref")}</KindPill>
        <RefChip value={`refs/issues/${id}`} />
        {d.codeBranch && (
          <>
            <Sep />
            <span>{t("wf.record.codeBranch")}</span>
            <RefChip value={d.codeBranch} />
          </>
        )}
        {base && (
          <>
            <Sep />
            <span>
              {t("wf.record.base")} <code>{`${base.name}@${base.sha.slice(0, 7)}`}</code>
            </span>
          </>
        )}
      </WfHero>

      <div className="wf-layout">
        <main className="wf-main">
          <div className="wf-summary">
            <div>
              <span className="label">{t("wf.record.summaryDecision")}</span>
              <strong className={d.merged ? "ok" : ""}>{decisionLabel}</strong>
              <div className="sub">{d.merged ? t("wf.record.mergeRecorded") : d.decision.state === "advice" ? t("wf.record.adviceSub") : t("wf.record.awaitingSub")}</div>
            </div>
            <div>
              <span className="label">{t("wf.record.summaryReview")}</span>
              {review ? (
                <>
                  <strong>
                    <ClaimName name={review.reviewer} />
                  </strong>
                  <div className="sub">
                    {review.verdict && (
                      <WfBadge
                        tone={review.current === false ? "warn" : review.current === null ? "plain" : /approve/i.test(review.verdict) ? "ok" : "warn"}
                      >
                        {review.current === null ? t("wf.record.reviewUnknown") : review.verdict}
                      </WfBadge>
                    )}{" "}
                    {review.current === false
                      ? t("wf.record.reviewStale")
                      : review.current === null
                        ? t("wf.record.reviewUnknown")
                        : t("wf.record.latestVerdict")}
                  </div>
                </>
              ) : (
                <>
                  <strong>{t("wf.issues.awaitingReview")}</strong>
                  <div className="sub">{t("wf.record.noReviewSub")}</div>
                </>
              )}
            </div>
            <div>
              <span className="label">{t("wf.record.summaryCi")}</span>
              {d.ci ? (
                <>
                  <strong className={ciOk ? "ok" : "warn"}>{d.ci.conclusion || t("wf.record.noConclusion")}</strong>
                  <div className="sub">{d.ci.onFinalTip ? t("wf.record.onFinalTip") : t("wf.record.ciStale")}</div>
                </>
              ) : (
                <>
                  <strong>{t("wf.issues.ciNotRun")}</strong>
                  <div className="sub">{t("wf.record.noCiSub")}</div>
                </>
              )}
            </div>
          </div>

          <SectionHead title={t("wf.record.events")} hint={t("wf.record.newestLast")} />
          <div className="wf-timeline">
            {d.events.toReversed().map((ev) => (
              <TimelineEvent key={ev.commit.sha} repo={repo} id={id} ev={ev} />
            ))}
            {d.events.length === 0 && <div className="pad muted">{t("commits.empty")}</div>}
          </div>
          {more && (
            <div className="center pad">
              <button className="btn" disabled={isPending} aria-busy={isPending} onClick={loadMore}>
                {isPending ? t("commits.loading") : t("commits.older")}
              </button>
            </div>
          )}

          <GitCommands
            title={t("wf.record.howRead")}
            hint={t("wf.issues.ordinaryGit")}
            rows={[
              [t("wf.record.cmdHistory"), `git log refs/issues/${id}`],
              [t("wf.record.cmdArtifact"), `git show refs/issues/${id}:design.md`],
              [t("wf.record.cmdCode"), `git log feat/${id}`],
            ]}
            note={t("wf.record.pageNote")}
          />
        </main>

        <aside className="wf-side" aria-label={t("wf.record.sideAria")}>
          <SideCard title={t("wf.record.leaderDecision")}>
            <div className="wf-decision">
              <span className={confirmed ? "wf-check" : "wf-check wf-check-muted"} aria-hidden="true">
                {confirmed ? "✓" : "—"}
              </span>
              <div>
                {confirmed && mergeWhen ? (
                  <strong title={mergeWhen.title}>{t("wf.record.confirmedAt", { time: mergeWhen.label })}</strong>
                ) : d.decision.state === "confirmed" ? (
                  <span className="muted small">{t("wf.record.confirmedNoDate")}</span>
                ) : (
                  <span className="muted small">{t("wf.record.notConfirmed")}</span>
                )}
                <p>{t("wf.record.leaderBody")}</p>
              </div>
            </div>
          </SideCard>

          <SideCard title={t("wf.record.refsCard")}>
            <KvRow label={t("wf.record.issue")}>refs/issues/{id}</KvRow>
            <KvRow label={t("wf.record.code")}>{d.codeBranch ?? "—"}</KvRow>
            <KvRow label={t("wf.record.baseKv")}>{base ? `${base.name}@${base.sha.slice(0, 7)}` : "—"}</KvRow>
            <KvRow label={t("wf.record.kind")}>{t("wf.record.kindRef")}</KvRow>
          </SideCard>

          <SideCard title={t("wf.record.reviewCard")}>
            {review ? (
              <>
                <KvRow label={t("wf.record.reviewer")}>
                  <ClaimName name={review.reviewer} />
                </KvRow>
                <KvRow label={t("wf.record.verdict")}>{review.verdict ?? "—"}</KvRow>
                <KvRow label={t("wf.record.target")}>{review.target?.slice(0, 7) ?? "—"}</KvRow>
                <KvRow label={t("wf.record.findings")}>{review.findings ?? "—"}</KvRow>
              </>
            ) : (
              <span className="muted small">{t("wf.issues.awaitingReview")}</span>
            )}
          </SideCard>

          <SideCard title={t("wf.record.retention")} note={t("wf.record.retentionNote")}>
            <KvRow label={t("wf.record.retentionBackup")}>{t("wf.record.retentionUnknown")}</KvRow>
            <KvRow label={t("wf.record.retentionCovers")}>{t("wf.record.retentionCoversValue")}</KvRow>
          </SideCard>
        </aside>
      </div>
    </>
  );
}
