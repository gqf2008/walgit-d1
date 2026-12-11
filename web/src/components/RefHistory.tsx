import { useState, useTransition } from "react";
import { api, type Commit } from "../api";
import { useData } from "../data";
import { Box } from "./Layout";
import { CommitRow } from "./CommitRow";
import { useI18n } from "../i18n";

/** Commit history for any full ref name, including refs/issues/<id> and
 * refs/agent-<name>/inbox. It renders the same CommitRow as the branch pages. */
export function RefHistory({ repo, refName }: { repo: string; refName: string }) {
  const { t } = useI18n();
  const first = useData(`refhistory:${repo}:${refName}:0`, () => api.commits(repo, refName, "", 0), Infinity);
  const [extra, setExtra] = useState<{ commits: Commit[]; more: boolean }>({ commits: [], more: first.more });
  const [isPending, startTransition] = useTransition();
  const loadMore = () =>
    startTransition(async () => {
      const skip = first.commits.length + extra.commits.length;
      const page = await api.commits(repo, refName, "", skip);
      startTransition(() => setExtra((e) => ({ commits: [...e.commits, ...page.commits], more: page.more })));
    });
  const commits = [...first.commits, ...extra.commits];
  return (
    <>
      <div className="commit-timeline">
      <Box>
        {commits.length === 0 ? (
          <div className="pad muted">{t("commits.empty")}</div>
        ) : (
          <div className="list">
            {commits.map((c) => (
              <CommitRow key={c.sha} repo={repo} commit={c} />
            ))}
          </div>
        )}
      </Box>
      </div>
      {extra.more && (
        <div className="center pad">
          <button className="btn" disabled={isPending} aria-busy={isPending} onClick={loadMore}>
            {isPending ? t("commits.loading") : t("commits.older")}
          </button>
        </div>
      )}
    </>
  );
}
