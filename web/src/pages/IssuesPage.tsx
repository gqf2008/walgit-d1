import { useState, useTransition } from "react";
import { Link, useParams } from "react-router-dom";
import { api, ApiError, type Commit } from "../api";
import { useData } from "../data";
import { Box } from "../components/Layout";
import { RefHistory } from "../components/RefHistory";
import { useRepo } from "./RepoLayout";
import { useI18n } from "../i18n";

const PREFIX = "refs/issues/";
const PAGE = 50;

type Issue = { name: string; id: string; commit?: Commit };
type IssuePageData = { rows: Issue[]; more: boolean };

export function IssuesPage() {
  const { full } = useRepo();
  const rest = (useParams()["*"] ?? "").replace(/^\/+|\/+$/g, "");
  return rest ? <IssueDetail repo={full} id={rest} /> : <IssueList key={full} repo={full} />;
}

function IssueList({ repo }: { repo: string }) {
  const { t } = useI18n();
  const first = useData(`issues:${repo}`, () => loadIssues(repo), 30_000);
  const [extra, setExtra] = useState<IssuePageData | null>(null);
  const [isPending, startTransition] = useTransition();
  const rows = extra ? [...first.rows, ...extra.rows] : first.rows;
  const more = extra ? extra.more : first.more;
  const loadMore = () =>
    startTransition(async () => {
      const next = await loadIssues(repo, rows.at(-1)?.name);
      setExtra((prev) => ({ rows: [...(prev?.rows ?? []), ...next.rows], more: next.more }));
    });
  return (
    <>
      <h2 className="page-title">{t("tab.issues")}</h2>
      <Box title={<code>refs/issues/*</code>}>
        {rows.length === 0 ? (
          <div className="pad muted">{t("issues.empty")}</div>
        ) : (
          <ul className="list compact">
            {rows.map((issue) => (
              <li key={issue.name} className="row wrap gap">
                <Link to={`/${repo}/issues/${encodeURIComponent(issue.id)}`} className="strong">
                  {issue.commit?.subject || issue.id}
                </Link>
                <span className="spacer" />
                <code className="muted small">{issue.id}</code>
                {issue.commit && <span className="muted small">{issue.commit.author}</span>}
                {issue.commit && <span className="muted small">{issue.commit.commit_date.slice(0, 10)}</span>}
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

async function loadIssues(repo: string, after?: string): Promise<IssuePageData> {
  const page = await api.refsAll(repo, { prefix: "refs/issues", n: PAGE, after });
  const rows = await Promise.all(
    page.refs.map(async (r) => {
      const id = r.name.slice(PREFIX.length);
      try {
        const c = await api.commits(repo, r.name, "", 0, 1);
        return { name: r.name, id, commit: c.commits[0] };
      } catch (e) {
        // A non-commit ref has no subject; auth/server failures must surface.
        if (e instanceof ApiError && e.status === 404) return { name: r.name, id };
        throw e;
      }
    }),
  );
  return { rows, more: page.more };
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
      <RefHistory key={`${repo}:${refName}`} repo={repo} refName={refName} />
    </>
  );
}
