import { Link, useParams } from "react-router-dom";
import { api } from "../api";
import { useData } from "../data";
import { Box } from "../components/Layout";
import { RefHistory } from "../components/RefHistory";
import { useRepo } from "./RepoLayout";
import { useI18n } from "../i18n";

const PREFIX = "refs/issues/";

export function IssuesPage() {
  const { full } = useRepo();
  const rest = (useParams()["*"] ?? "").replace(/^\/+|\/+$/g, "");
  return rest ? <IssueDetail repo={full} id={rest} /> : <IssueList repo={full} />;
}

function IssueList({ repo }: { repo: string }) {
  const { t } = useI18n();
  const page = useData(`issues:${repo}`, () => api.refsAll(repo, { prefix: "refs/issues", n: 100 }));
  return (
    <>
      <h2 className="page-title">{t("tab.issues")}</h2>
      <Box title={<code>refs/issues/*</code>}>
        {page.refs.length === 0 ? (
          <div className="pad muted">{t("commits.empty")}</div>
        ) : (
          <ul className="list compact">
            {page.refs.map((r) => (
              <IssueRow key={r.name} repo={repo} name={r.name} />
            ))}
          </ul>
        )}
      </Box>
    </>
  );
}

function IssueRow({ repo, name }: { repo: string; name: string }) {
  const id = name.slice(PREFIX.length);
  const summary = useData(`issue-summary:${repo}:${name}`, () => api.commits(repo, name, "", 0), 30_000);
  const c = summary.commits[0];
  return (
    <li className="row wrap gap">
      <Link to={`/${repo}/issues/${id}`} className="strong">
        {c?.subject || id}
      </Link>
      <span className="spacer" />
      <code className="muted small">{id}</code>
      {c && <span className="muted small">{c.author}</span>}
      {c && <span className="muted small">{c.commit_date.slice(0, 10)}</span>}
    </li>
  );
}

function IssueDetail({ repo, id }: { repo: string; id: string }) {
  const { t } = useI18n();
  const refName = `${PREFIX}${id}`;
  return (
    <>
      <div className="row wrap gap">
        <Link className="btn small" to={`/${repo}/issues`}>
          ← {t("tab.issues")}
        </Link>
        <h2 className="page-title" style={{ margin: 0 }}>{id}</h2>
        <span className="spacer" />
        <code className="muted small">{refName}</code>
      </div>
      <div style={{ height: 12 }} />
      <RefHistory repo={repo} refName={refName} />
    </>
  );
}
