import { Link, useParams } from "react-router-dom";
import { api } from "../api";
import { useData } from "../data";
import { Box } from "../components/Layout";
import { RefHistory } from "../components/RefHistory";
import { useRepo } from "./RepoLayout";
import { useI18n } from "../i18n";

const PREFIX = "refs/agent-";
const SUFFIX = "/inbox";

export function InboxPage() {
  const { full } = useRepo();
  const rest = (useParams()["*"] ?? "").replace(/^\/+|\/+$/g, "");
  return rest ? <InboxDetail repo={full} agent={rest} /> : <InboxList repo={full} />;
}

function InboxList({ repo }: { repo: string }) {
  const { t } = useI18n();
  const page = useData(`inboxes:${repo}`, () => api.refsAll(repo, { prefix: PREFIX, n: 100 }));
  const agents = page.refs
    .filter((r) => r.name.startsWith(PREFIX) && r.name.endsWith(SUFFIX))
    .map((r) => ({ name: r.name, agent: r.name.slice(PREFIX.length, -SUFFIX.length) }));
  return (
    <>
      <h2 className="page-title">{t("tab.inbox")}</h2>
      <Box title={<code>refs/agent-*/inbox</code>}>
        {agents.length === 0 ? (
          <div className="pad muted">{t("commits.empty")}</div>
        ) : (
          <ul className="list compact">
            {agents.map((a) => (
              <li key={a.name} className="row wrap gap">
                <Link to={`/${repo}/inbox/${a.agent}`} className="strong">
                  {a.agent}
                </Link>
                <span className="spacer" />
                <code className="muted small">{a.name}</code>
              </li>
            ))}
          </ul>
        )}
      </Box>
    </>
  );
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
      <RefHistory repo={repo} refName={refName} />
    </>
  );
}
