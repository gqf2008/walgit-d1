import { Link } from "react-router-dom";
import { api } from "../api";
import { useData } from "../data";
import { Box } from "./Layout";
import { useI18n } from "../i18n";

/** Read refs/notes/* and show every note attached to this object sha.
 * A notes ref is a tree whose paths are the annotated object shas. */
export function NotesForCommit({ repo, sha }: { repo: string; sha: string }) {
  const { t } = useI18n();
  const refs = useData(`note-refs:${repo}`, () => api.refsAll(repo, { prefix: "refs/notes", n: 100 }), 30_000);
  return (
    <Box title={<span>{t("notes.title")}{" "}<Link className="small" to={`/${repo}/notes`}>{t("notes.all")}</Link></span>}>
      {refs.refs.length === 0 ? (
        <div className="pad muted">{t("notes.empty")}</div>
      ) : (
        refs.refs.map((ref) => <NoteOnRef key={ref.name} repo={repo} refName={ref.name} sha={sha} />)
      )}
    </Box>
  );
}

function NoteOnRef({ repo, refName, sha }: { repo: string; refName: string; sha: string }) {
  const tree = useData(`note-tree:${repo}:${refName}`, () => api.tree(repo, refName, ""), 30_000);
  const hit = tree.entries.find((e) => e.name === sha);
  return hit ? <NoteBlob repo={repo} refName={refName} sha={sha} /> : null;
}

function NoteBlob({ repo, refName, sha }: { repo: string; refName: string; sha: string }) {
  const note = useData(`note-blob:${repo}:${refName}:${sha}`, () => api.blob(repo, refName, sha), Infinity);
  return (
    <div className="pad" style={{ borderTop: "1px solid var(--border)" }}>
      <div className="row wrap gap small muted" style={{ marginBottom: 6 }}>
        <code>{refName}</code>
        <span className="spacer" />
        <span>{note.name}</span>
      </div>
      {note.contents ? (
        <pre className="commit-body-full" style={{ margin: 0 }}>{note.contents}</pre>
      ) : (
        <span className="muted small">{note.binary ? "binary note" : "empty note"}</span>
      )}
    </div>
  );
}
