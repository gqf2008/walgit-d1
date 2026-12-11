import { useState, useTransition } from "react";
import { Link, useParams } from "react-router-dom";
import { api } from "../api";
import { useData } from "../data";
import { Box } from "../components/Layout";
import { RefHistory } from "../components/RefHistory";
import { useRepo } from "./RepoLayout";
import { useI18n } from "../i18n";

const PREFIX = "refs/agent-";
const SUFFIX = "/inbox";
const PAGE = 50;

type Agent = { name: string; agent: string };
type InboxPageData = { rows: Agent[]; more: boolean };

export function InboxPage() {
  const { full } = useRepo();
  const rest = (useParams()["*"] ?? "").replace(/^\/+|\/+$/g, "");
  return rest ? <InboxDetail repo={full} agent={rest} /> : <InboxList key={full} repo={full} />;
}

function InboxList({ repo }: { repo: string }) {
  const { t } = useI18n();
  const first = useData(`inboxes:${repo}`, () => loadInboxes(repo, "refs/agent"), 30_000);
  const [extra, setExtra] = useState<InboxPageData | null>(null);
  const [isPending, startTransition] = useTransition();
  const rows = extra ? [...first.rows, ...extra.rows] : first.rows;
  const more = extra ? extra.more : first.more;
  const loadMore = () =>
    startTransition(async () => {
      const next = await loadInboxes(repo, rows.at(-1)?.name);
      setExtra((prev) => ({ rows: [...(prev?.rows ?? []), ...next.rows], more: next.more }));
    });
  return (
    <>
      <h2 className="page-title">{t("tab.inbox")}</h2>
      <Box title={<code>refs/agent-*/inbox</code>}>
        {rows.length === 0 ? (
          <div className="pad muted">{t("inbox.empty")}</div>
        ) : (
          <ul className="list compact">
            {rows.map((a) => (
              <li key={a.name} className="row wrap gap">
                <Link to={`/${repo}/inbox/${encodeURIComponent(a.agent)}`} className="strong">
                  {a.agent}
                </Link>
                <span className="spacer" />
                <code className="muted small">{a.name}</code>
              </li>
            ))}
          </ul>
        )}
      </Box>
      {more && (
        <div className="center pad">
          <button className="btn" disabled={isPending} aria-busy={isPending} onClick={loadMore}>
            {isPending ? t("commits.loading") : t("commits.older")}
          </button>
        </div>
      )}
    </>
  );
}

async function loadInboxes(repo: string, after?: string): Promise<InboxPageData> {
  // prefix= is a segment prefix and the server appends "/" — use q instead.
  const page = await api.refsAll(repo, { q: "refs/agent-", n: PAGE, after });
  const rows = page.refs
    .filter((r) => r.name.startsWith(PREFIX) && r.name.endsWith(SUFFIX))
    .map((r) => ({ name: r.name, agent: r.name.slice(PREFIX.length, -SUFFIX.length) }));
  return { rows, more: page.more };
}

function InboxDetail({ repo, agent }: { repo: string; agent: string }) {
  const { t } = useI18n();
  const refName = `${PREFIX}${agent}${SUFFIX}`;
  return (
    <>
      <div className="row wrap gap">
        <Link className="btn small" to={`/${repo}/inbox`}>
          ← {t("tab.inbox")}
        </Link>
        <h2 className="page-title" style={{ margin: 0 }}>{agent}</h2>
        <span className="spacer" />
        <code className="muted small">{refName}</code>
      </div>
      <div style={{ height: 12 }} />
      <RefHistory key={`${repo}:${refName}`} repo={repo} refName={refName} />
    </>
  );
}
