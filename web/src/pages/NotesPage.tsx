import { Link } from "react-router-dom";
import { api } from "../api";
import { useData } from "../data";
import { Box } from "../components/Layout";
import { useRepo } from "./RepoLayout";
import { useI18n } from "../i18n";

/** Audit view for refs/notes/*: every annotated object, without a top-level
 * navigation tab. Reached from the commit page's "All notes" link. */
export function NotesPage() {
  const { t } = useI18n();
  const { full } = useRepo();
  const refs = useData(`notes-index:${full}`, () => api.refsAll(full, { prefix: "refs/notes", n: 100 }), 30_000);
  return (
    <>
      <h2 className="page-title">{t("notes.all")}</h2>
      {refs.refs.length === 0 ? (
        <Box><div className="pad muted">{t("notes.empty")}</div></Box>
      ) : (
        refs.refs.map((r) => <NoteRefList key={r.name} repo={full} refName={r.name} />)
      )}
    </>
  );
}

function NoteRefList({ repo, refName }: { repo: string; refName: string }) {
  const tree = useData(`notes-index-tree:${repo}:${refName}`, () => api.tree(repo, refName, ""), 30_000);
  return (
    <Box title={<code>{refName}</code>}>
      {tree.entries.length === 0 ? (
        <div className="pad muted">{`empty note ref`}</div>
      ) : (
        <ul className="list compact">
          {tree.entries.map((e) => (
            <li key={e.name} className="row wrap gap">
              <Link to={`/${repo}/commit/${e.name}`} className="sha">{e.name}</Link>
              <span className="spacer" />
              <span className="muted small">{e.size} bytes</span>
            </li>
          ))}
        </ul>
      )}
    </Box>
  );
}
