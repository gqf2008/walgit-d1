import { useEffect, useRef, useState, useTransition } from "react";
import { Link, useParams } from "react-router-dom";
import { reportError, useData } from "../data";
import { useRepo } from "./RepoLayout";
import {
  FEED_PAGE,
  INBOX_PAGE,
  loadInboxMessages,
  loadInboxRefs,
  loadMessages,
  mergeInboxMessages,
  type InboxRow,
} from "../issue-data";
import { capText, type InboxMessage } from "../workflow";
import { ClaimName, KindPill, KvRow, RefChip, SectionHead, Sep, SideCard, WfHero } from "../components/wf";
import { Linkified } from "../components/CommitMessage";
import { OptionalBoundary } from "../components/Loading";
import { messageTime, stripMessagePrefix } from "../format";
import { useI18n } from "../i18n";

const PREFIX = "refs/inboxes/";
const INBOX_CONCURRENCY = 7;
/** About eight rows fit the 220px Inboxes scroll; `N more` is an affordance,
 * not a mock value. */
const VISIBLE_ROWS = 8;

export function InboxPage() {
  const { full } = useRepo();
  // Route params arrive decoded; keep the name as the ref spells it (a legal
  // ref/principal name may contain "%" — decoding again would throw).
  const rest = (useParams()["*"] ?? "").replace(/^\/+|\/+$/g, "");
  return rest ? <InboxDetail key={rest} repo={full} agent={rest} /> : <InboxIndex key={full} repo={full} />;
}

interface InboxResult {
  messages: InboxMessage[];
  more: boolean;
}

interface InboxLoadState {
  results: Record<string, InboxResult>;
  failed: string[];
  pending: number;
}

/** Load every inbox's newest messages with bounded concurrency, appending each
 * result as it arrives: names paint from the ref page immediately and the feed
 * grows instead of waiting for the slowest inbox. */
function useInboxMessages(repo: string, agents: string[]): InboxLoadState {
  const agentsKey = agents.join("\u0000");
  const [state, setState] = useState<InboxLoadState>({ results: {}, failed: [], pending: agents.length });
  useEffect(() => {
    const list = agentsKey === "" ? [] : agentsKey.split("\u0000");
    const results: Record<string, InboxResult> = {};
    const failed: string[] = [];
    let pending = list.length;
    let cancelled = false;
    setState({ results, failed, pending });
    const queue = [...list];
    // One self-rescheduling task per lane: bounded concurrency without awaiting
    // inside a loop.
    const worker = async (): Promise<void> => {
      const agent = queue.shift();
      if (agent === undefined) return;
      try {
        const page = await loadInboxMessages(repo, agent);
        if (cancelled) return;
        results[agent] = page;
      } catch (e) {
        if (cancelled) return;
        failed.push(agent);
        reportError(e, `inbox ${PREFIX}${agent}`);
      }
      pending -= 1;
      setState({ results: { ...results }, failed: [...failed], pending });
      if (!cancelled) void worker();
    };
    for (let i = 0; i < Math.min(INBOX_CONCURRENCY, queue.length); i += 1) void worker();
    return () => {
      cancelled = true;
    };
  }, [repo, agentsKey]);
  return state;
}

/** Counts fill in as the progressive loader finishes; undefined = still loading. */
interface InboxLinkRow {
  name: string;
  agent: string;
  count?: number;
  more?: boolean;
}

function InboxLinks({
  repo,
  rows,
  current,
  failed,
  pending = 0,
}: {
  repo: string;
  rows: InboxLinkRow[];
  current?: string;
  failed: string[];
  pending?: number;
}) {
  const { t } = useI18n();
  const scrollRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const box = scrollRef.current;
    const el = box?.querySelector('[aria-current="page"]');
    if (!box || !el) return;
    // Scroll only this card, never the page: scrollIntoView would also move
    // every scrollable ancestor (below 900px the sidebar follows the list).
    const boxRect = box.getBoundingClientRect();
    const elRect = el.getBoundingClientRect();
    if (elRect.top < boxRect.top || elRect.bottom > boxRect.bottom) {
      box.scrollTop += elRect.top - boxRect.top;
    }
  }, [current]);
  const hiddenRows = Math.max(0, rows.length - VISIBLE_ROWS - 1);
  if (rows.length === 0) {
    return <span className="muted small">{failed.length > 0 ? t("wf.inbox.loadFailed") : t("inbox.empty")}</span>;
  }
  return (
    <>
      <div className="wf-inbox-links-scroll" ref={scrollRef}>
        {rows.map((r) => (
          <div key={r.name} className="wf-kvrow">
            <span>
              <Link to={`/${repo}/inbox/${encodeURIComponent(r.agent)}`} aria-current={r.agent === current ? "page" : undefined}>
                {r.agent}
              </Link>
            </span>
            <span className="wf-kvval">
              {failed.includes(r.agent) ? "—" : r.count === undefined ? "…" : r.more ? `${r.count}+` : r.count}
            </span>
          </div>
        ))}
      </div>
      {hiddenRows > 0 && <div className="muted small">{t("wf.inbox.moreRows", { n: hiddenRows })}</div>}
      {failed.length > 0 && <div className="muted small">{t("wf.inbox.someFailed", { n: failed.length, total: rows.length })}</div>}
      {pending > 0 && <div className="muted small">{t("wf.inbox.loadingMore")}</div>}
    </>
  );
}

function linkRows(agents: string[], results: Record<string, InboxResult>): InboxLinkRow[] {
  return agents.map((agent) => {
    const r = results[agent];
    return { name: `${PREFIX}${agent}`, agent, count: r?.messages.length, more: r?.more };
  });
}

/** The principals' inbox card of the detail sidebar: names paint from the ref
 * page at once, counts fill in as their messages arrive. */
function AgentLinks({ repo, current }: { repo: string; current: string }) {
  const { t } = useI18n();
  const { agents } = useData(`inbox-refs:${repo}`, () => loadInboxRefs(repo), 30_000);
  const { results, failed, pending } = useInboxMessages(repo, agents);
  return (
    <SideCard title={t("wf.inbox.inboxes")} note={t("wf.inbox.onePerAgent")}>
      <InboxLinks repo={repo} rows={linkRows(agents, results)} current={current} failed={failed} pending={pending} />
    </SideCard>
  );
}

function InboxIndex({ repo }: { repo: string }) {
  const { t } = useI18n();
  const { agents, more: refsMore } = useData(`inbox-refs:${repo}`, () => loadInboxRefs(repo), 30_000);
  const { results, failed, pending } = useInboxMessages(repo, agents);
  const feedRows: InboxRow[] = agents.flatMap((agent) => {
    const r = results[agent];
    return r ? [{ name: `${PREFIX}${agent}`, agent, count: r.messages.length, more: r.more, messages: r.messages }] : [];
  });
  // Keep the full merged list here; `visible` (starting at FEED_PAGE) is the
  // display window the Show more control grows.
  const { messages, total: loadedTotal } = mergeInboxMessages(feedRows, Infinity);
  const [visible, setVisible] = useState(FEED_PAGE);
  const shown = messages.slice(0, visible);
  const now = Date.now();
  const done = pending === 0;
  // Exact only when every inbox finished, nothing failed and no page is
  // truncated; otherwise the sum is a lower bound, never a repo total.
  const exact = done && failed.length === 0 && !refsMore && feedRows.every((r) => !r.more);
  const allFailed = done && agents.length > 0 && failed.length === agents.length;
  const heroMessages = exact
    ? t("wf.inbox.messagesTotal", { n: loadedTotal })
    : done
      ? t("wf.inbox.messagesAtLeast", { n: loadedTotal })
      : t("wf.inbox.messagesLoaded", { n: loadedTotal });
  const feedLine =
    shown.length === 0
      ? null
      : exact
        ? shown.length === loadedTotal
          ? t("wf.inbox.showingAll", { n: loadedTotal })
          : t("wf.inbox.showingLatest", { n: shown.length, total: loadedTotal })
        : t("wf.inbox.showingLatestLoaded", { n: shown.length, total: loadedTotal });
  const empty =
    agents.length === 0
      ? t("inbox.empty")
      : allFailed
        ? t("wf.inbox.loadFailed")
        : done
          ? t("wf.inbox.feedEmpty")
          : t("wf.inbox.loadingMore");
  return (
    <div className="wf-inbox-page">
      <WfHero eyebrow={t("wf.inbox.eyebrowIndex")} title={t("wf.inbox.indexTitle")}>
        <KindPill>{t("refbar.kind.ref")}</KindPill>
        <RefChip value="refs/inboxes/*" />
        <Sep />
        <span>{t("wf.inbox.agents", { n: agents.length })}</span>
        {agents.length > 0 && (
          <>
            <Sep />
            <span>{heroMessages}</span>
          </>
        )}
      </WfHero>
      <div className="wf-layout wf-inbox-feed-layout">
        <main className="wf-main">
          <p className="wf-footnote">
            {t("wf.inbox.notApprovals")} <Link to={`/${repo}/issues`}>{t("wf.inbox.decisionsIn")}</Link>
          </p>
          <SectionHead title={t("wf.inbox.feedTitle")} hint={t("wf.inbox.feedHint")} />
          {done && failed.length > 0 && agents.length > 0 && (
            <p className="wf-footnote">{t("wf.inbox.someFailed", { n: failed.length, total: agents.length })}</p>
          )}
          {shown.length === 0 ? (
            <div className="wf-reading-hint">{empty}</div>
          ) : (
            <>
              <p className="wf-footnote">
                {feedLine} {t("wf.inbox.feedCost")}
              </p>
              {shown.map((m) => (
                <MessageCard key={`${m.agent}:${m.commit.sha}`} repo={repo} m={m} principal={m.agent} bodyLimit={320} now={now} />
              ))}
              {visible < messages.length && (
                <div className="center pad">
                  <button className="btn" onClick={() => setVisible((v) => v + FEED_PAGE)}>
                    {t("wf.inbox.showMore")}
                  </button>
                </div>
              )}
            </>
          )}
          {pending > 0 && shown.length > 0 && <p className="wf-footnote">{t("wf.inbox.loadingMore")}</p>}
        </main>
        <aside className="wf-side" aria-label={t("wf.inbox.sideAria")}>
          <SideCard title={t("wf.inbox.inboxes")} note={t("wf.inbox.onePerAgent")}>
            <InboxLinks repo={repo} rows={linkRows(agents, results)} failed={failed} pending={pending} />
          </SideCard>
          <SideCard title={t("wf.inbox.readGit")}>
            <KvRow label={t("wf.inbox.cmdIndex")}>
              <code>git for-each-ref 'refs/inboxes/*'</code>
            </KvRow>
            <KvRow label={t("wf.inbox.cmdHistory")}>
              <code>git log refs/inboxes/&lt;principal&gt;</code>
            </KvRow>
          </SideCard>
        </aside>
      </div>
    </div>
  );
}

function MessageCard({
  repo,
  m,
  principal,
  bodyLimit,
  isNew,
  now,
}: {
  repo: string;
  m: InboxMessage;
  principal?: string;
  bodyLimit?: number;
  isNew?: boolean;
  now: number;
}) {
  const { t, lang } = useI18n();
  const when = messageTime(m.commit.commit_date, lang, now);
  const subject = stripMessagePrefix(m.commit.subject);
  const envelope: [string, string, boolean][] = [
    [t("wf.inbox.from"), m.from ?? "", true],
    [t("wf.inbox.to"), m.to ?? "", false],
    [t("wf.inbox.messageId"), m.messageId ?? "", false],
    [t("wf.inbox.replyTo"), m.replyTo ?? "", false],
  ];
  return (
    <article className={isNew ? "wf-msg is-new" : "wf-msg"}>
      <div className="wf-msghead">
        <strong title={subject}>{subject}</strong>
        {isNew && <span className="wf-badge" title={t("wf.inbox.newest")}>{t("wf.inbox.new")}</span>}
        <span className="wf-when" title={when.title}>
          {when.label}
        </span>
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
  const now = Date.now();
  const loadMore = () =>
    startTransition(async () => {
      // Next page starts after every message already shown.
      const next = await loadMessages(repo, agent, INBOX_PAGE, first.messages.length + (extra?.messages.length ?? 0));
      setExtra((prev) => ({ messages: [...(prev?.messages ?? []), ...next.messages], more: next.more }));
    });
  return (
    <div className="wf-inbox-page">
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
          {messages.map((m, i) => (
            <MessageCard key={m.commit.sha} repo={repo} m={m} isNew={i === 0} now={now} />
          ))}
          <div className="wf-reading-hint">
            {messages.length === 0 && <>{t("wf.inbox.emptyText")} </>}
            {t("wf.inbox.readHint")} <code>git log {refName}</code>
            {t("wf.inbox.sendHint")}
          </div>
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
    </div>
  );
}
