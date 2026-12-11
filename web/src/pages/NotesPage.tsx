import { Link } from "react-router-dom";
import { api } from "../api";
import { useData } from "../data";
import { Box } from "../components/Layout";
import { useRepo } from "./RepoLayout";
import { useI18n } from "../i18n";

type NoteEntry = { path: string; target: string; size: number };

/** Audit view for refs/notes/*: every annotated object, without a top-level
 * navigation tab. Reached from the commit page's "All notes" link. */
export function NotesPage() {
  const { t } = useI18n();
  const { full } = useRepo();
  const refs = useData(`notes-index:${full}`, () => api.refsAll(full, { prefix: "refs/notes", n: 100 }), 30_000);
  return (
    <>
      <div className="row wrap gap">
        <h2 className="page-title" style={{ margin: 0 }}>{t("notes.all")}</h2>
        <span className="spacer" />
        <Link className="btn small" to={`/${full}/commits`}>← {t("tab.commits")}</Link>
      </div>
      <div style={{ height: 12 }} />
      {refs.refs.length === 0 ? (
        <Box><div className="pad muted">{t("notes.noRefs")}</div></Box>
      ) : (
        <>
          {refs.refs.map((r) => <NoteRefList key={r.name} repo={full} refName={r.name} />)}
          <div className="muted small pad">{t("notes.mutable")}</div>
        </>
      )}
    </>
  );
}

function NoteRefList({ repo, refName }: { repo: string; refName: string }) {
  const { t } = useI18n();
  const entries = useData(`notes-index-tree:${repo}:${refName}`, () => loadEntries(repo, refName), 30_000);
  return (
    <Box title={<code>{refName}</code>}>
      {entries.length === 0 ? (
        <div className="pad muted">{t("notes.blank")}</div>
      ) : (
        <ul className="list compact">
          {entries.map((e) => (
            <li key={e.path} className="row wrap gap">
              <Link to={`/${repo}/commit/${e.target}`} className="sha">{e.target}</Link>
              <span className="muted small">{e.path}</span>
              <span className="spacer" />
              <span className="muted small">{t("notes.bytes", { n: e.size })}</span>
            </li>
          ))}
        </ul>
      )}
    </Box>
  );
}

async function loadEntries(repo: string, refName: string): Promise<NoteEntry[]> {
  const root = await api.tree(repo, refName, "");
  const parts = await Promise.all(
    root.entries.map(async (e): Promise<NoteEntry[]> => {
      if (e.type === "blob") return [{ path: e.name, target: e.name, size: e.size }];
      if (e.type !== "tree") return [];
      // git notes fans out as <2 hex>/<rest-of-sha> once the tree grows.
      const sub = await api.tree(repo, refName, e.name);
      return sub.entries
        .filter((child) => child.type === "blob")
        .map((child) => ({ path: `${e.name}/${child.name}`, target: `${e.name}${child.name}`, size: child.size }));
    }),
  );
  return parts.flat();
}
