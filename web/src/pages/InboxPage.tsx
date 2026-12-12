import { useState, useTransition } from "react";
import { Link, useParams } from "react-router-dom";
import { useData } from "../data";
import { useRepo } from "./RepoLayout";
import { FEED_PAGE, INBOX_PAGE, loadInboxIndex, loadMessages, mergeInboxMessages, type InboxIndex, type InboxRow } from "../issue-data";
import { capText, type InboxMessage } from "../workflow";
import { ClaimName, GitCommands, KindPill, KvRow, RefChip, SectionHead, Sep, SideCard, WfHero } from "../components/wf";
import { Linkified } from "../components/CommitMessage";
import { OptionalBoundary } from "../components/Loading";
import { relTime } from "../format";
import { useI18n } from "../i18n";

const PREFIX = "refs/inboxes/";

export function InboxPage() {
  const { full } = useRepo();
  // Route params arrive decoded; keep the name as the ref spells it (a legal
  // ref/principal name may contain "%" — decoding again would throw).
  const rest = (useParams()["*"] ?? "").replace(/^\/+|\/+$/g, "");
  return rest ? <InboxDetail key={rest} repo={full} agent={rest} /> : <InboxIndex key={full} repo={full} />;
}

/** The inbox list shared by the index sidebar and the detail sidebar. */
function InboxLinks({ repo, rows, current }: { repo: string; rows: InboxRow[]; current?: string }) {
  const { t } = useI18n();
  if (rows.length === 0) return <span className="muted small">{t("inbox.empty")}</span>;
  return (
    <>
      {rows.map((r) => (
        <div key={r.name} className="wf-kvrow">
          <span>
            <Link to={`/${repo}/inbox/${encodeURIComponent(r.agent)}`} aria-current={r.agent === current ? "page" : undefined}>
              {r.agent}
            </Link>
          </span>
          <span className="wf-kvval">{r.more ? `${r.count}+` : r.count}</span>
        </div>
      ))}
    </>
  );
}

/** The principals' inbox card of the detail sidebar (optional data: a failed
 * index lookup degrades to "—", it never blanks the page). */
function AgentLinks({ repo, current }: { repo: string; current: string }) {
  const { t } = useI18n();
  const { rows } = useData(`inbox-index:${repo}`, () => loadInboxIndex(repo), 30_000);
  return (
    <SideCard title={t("wf.inbox.inboxes")} note={t("wf.inbox.onePerAgent")}>
      <InboxLinks repo={repo} rows={rows} current={current} />
    </SideCard>
  );
}

function InboxIndex({ repo }: { repo: string }) {
  const { t } = useI18n();
  const { rows, failed } = useData<InboxIndex>(`inbox-index:${repo}`, () => loadInboxIndex(repo), 30_000);
  const inboxTotal = rows.reduce((n, r) => n + r.count, 0);
  // The index already fetched up to INBOX_PAGE commits per inbox for the
  // counts; merge those messages instead of adding a second fetch per inbox.
  const { messages, total } = mergeInboxMessages(rows, FEED_PAGE);
  const empty = rows.length === 0 ? (failed > 0 ? t("wf.inbox.loadFailed") : t("inbox.empty")) : t("wf.inbox.feedEmpty");
  return (
    <>
      <WfHero eyebrow={t("wf.inbox.eyebrowIndex")} title={t("wf.inbox.indexTitle")}>
        <KindPill>{t("refbar.kind.ref")}</KindPill>
        <RefChip value="refs/inboxes/*" />
        <Sep />
        <span>{t("wf.inbox.agents", { n: rows.length })}</span>
        {rows.length > 0 && (
          <>
            <Sep />
            <span>{t("wf.inbox.messagesTotal", { n: inboxTotal })}</span>
          </>
        )}
      </WfHero>
      <div className="wf-layout">
        <main className="wf-main">
          <p className="wf-footnote">
            {t("wf.inbox.notApprovals")} <Link to={`/${repo}/issues`}>{t("wf.inbox.decisionsIn")}</Link>
          </p>
          <SectionHead title={t("wf.inbox.feedTitle")} hint={t("wf.inbox.feedHint")} />
          {failed > 0 && rows.length > 0 && <p className="wf-footnote">{t("wf.inbox.someFailed", { n: failed })}</p>}
          {messages.length === 0 ? (
            <div className="wf-empty">{empty}</div>
          ) : (
            <>
              <p className="wf-footnote">
                {t("wf.inbox.showingLatest", { n: messages.length, total })}{" "}
                {t("wf.inbox.feedCost")}
              </p>
              {messages.map((m) => (
                <MessageCard key={`${m.agent}:${m.commit.sha}`} repo={repo} m={m} principal={m.agent} bodyLimit={320} />
              ))}
            </>
          )}
        </main>
        <aside className="wf-side" aria-label={t("wf.inbox.sideAria")}>
          <SideCard title={t("wf.inbox.inboxes")} note={t("wf.inbox.onePerAgent")}>
            <InboxLinks repo={repo} rows={rows} />
          </SideCard>
        </aside>
      </div>
      <GitCommands
        title={t("wf.inbox.readGit")}
        hint={t("wf.issues.ordinaryGit")}
        rows={[
          [t("wf.inbox.cmdIndex"), "git for-each-ref 'refs/inboxes/*'"],
          [t("wf.inbox.cmdHistory"), "git log refs/inboxes/<principal>"],
        ]}
        note={t("wf.inbox.notApprovals")}
      />
    </>
  );
}

function MessageCard({ repo, m, principal, bodyLimit }: { repo: string; m: InboxMessage; principal?: string; bodyLimit?: number }) {
  const { t } = useI18n();
  const envelope: [string, string, boolean][] = [
    [t("wf.inbox.from"), m.from ?? "", true],
    [t("wf.inbox.to"), m.to ?? "", false],
    [t("wf.inbox.messageId"), m.messageId ?? "", false],
    [t("wf.inbox.replyTo"), m.replyTo ?? "", false],
  ];
  return (
    <article className="wf-msg">
      <div className="wf-msghead">
        <strong>{capText(m.commit.subject, 300)}</strong>
        <span className="wf-when">{relTime(m.commit.commit_date)}</span>
      </div>
      <div className="wf-envelope">
        {envelope
          .filter(([, v]) => v)
          .map(([k, v, claim]) => (
            <span key={k}>
              {k}: {claim ? <ClaimName name={v} /> : capText(v, 300)}
            </span>
          ))}
      </div>
      <p>
        <Linkified text={capText(m.body, bodyLimit)} />
      </p>
      <div className="wf-trailers">
        <span className="wf-trailer">
          <Link to={`/${repo}/commit/${m.commit.sha}`}>{t("wf.record.openCommit")}</Link>
        </span>
        {principal !== undefined && (
          <span className="wf-trailer">
            {t("wf.inbox.inboxKv")}: <Link to={`/${repo}/inbox/${encodeURIComponent(principal)}`}>{principal}</Link>
          </span>
        )}
      </div>
    </article>
  );
}

function InboxDetail({ repo, agent }: { repo: string; agent: string }) {
  const { t } = useI18n();
  const refName = `${PREFIX}${agent}`;
  const first = useData(`inbox:${repo}:${agent}:0`, () => loadMessages(repo, agent, INBOX_PAGE, 0), 30_000);
  // Appended pages only — `first` is prepended exactly once at render time.
  const [extra, setExtra] = useState<{ messages: InboxMessage[]; more: boolean } | null>(null);
  const [isPending, startTransition] = useTransition();
  const messages = [...first.messages, ...(extra?.messages ?? [])];
  const more = extra ? extra.more : first.more;
  const loadMore = () =>
    startTransition(async () => {
      // Next page starts after every message already shown.
      const next = await loadMessages(repo, agent, INBOX_PAGE, first.messages.length + (extra?.messages.length ?? 0));
      setExtra((prev) => ({ messages: [...(prev?.messages ?? []), ...next.messages], more: next.more }));
    });
  return (
    <>
      <WfHero eyebrow={t("wf.inbox.eyebrow")} title={t("wf.inbox.for", { agent })}>
        <KindPill>{t("refbar.kind.ref")}</KindPill>
        <RefChip value={refName} />
        <Sep />
        <span>{t("wf.inbox.appendOnly")}</span>
        <Sep />
        <span>{more ? t("wf.inbox.messagesMore", { n: messages.length }) : t("wf.inbox.messages", { n: messages.length })}</span>
      </WfHero>
      <div className="wf-layout">
        <main className="wf-main">
          <p className="wf-footnote">
            {t("wf.inbox.notApprovals")}{" "}
            <Link to={`/${repo}/issues`}>{t("wf.inbox.decisionsIn")}</Link>
          </p>
          {messages.length === 0 ? (
            <div className="wf-empty">
              {t("wf.inbox.emptyText")} <code>git log {refName}</code>
            </div>
          ) : (
            messages.map((m) => <MessageCard key={m.commit.sha} repo={repo} m={m} />)
          )}
          {more && (
            <div className="center pad">
              <button className="btn" disabled={isPending} aria-busy={isPending} onClick={loadMore}>
                {isPending ? t("commits.loading") : t("commits.older")}
              </button>
            </div>
          )}
        </main>
        <aside className="wf-side" aria-label={t("wf.inbox.sideAria")}>
          <OptionalBoundary loading={null} error={<SideCard title={t("wf.inbox.inboxes")}>—</SideCard>}>
            <AgentLinks repo={repo} current={agent} />
          </OptionalBoundary>
          <SideCard title={t("wf.inbox.agent")} note={t("wf.inbox.claimNote")}>
            <KvRow label={t("wf.inbox.name")}>{agent}</KvRow>
            <KvRow label={t("wf.inbox.identity")}>{t("wf.inbox.claim")}</KvRow>
            <KvRow label={t("wf.inbox.inboxKv")}>{refName}</KvRow>
          </SideCard>
          <SideCard title={t("wf.inbox.rules")}>
            <KvRow label={t("wf.inbox.storage")}>{t("wf.inbox.appendOnlyKv")}</KvRow>
            <KvRow label={t("wf.inbox.contents")}>{t("wf.inbox.messagesKv")}</KvRow>
            <KvRow label={t("wf.inbox.not")}>{t("wf.inbox.approvals")}</KvRow>
          </SideCard>
          <SideCard title={t("wf.inbox.readGit")}>
            <KvRow label={t("wf.inbox.cmdHistory")}>git log {refName}</KvRow>
            <KvRow label={t("wf.inbox.cmdOne")}>git show &lt;sha&gt;</KvRow>
          </SideCard>
        </aside>
      </div>
    </>
  );
}
