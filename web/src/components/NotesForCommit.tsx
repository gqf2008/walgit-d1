import { Link } from "react-router-dom";
import { api, type Blob } from "../api";
import { useData } from "../data";
import { Box } from "./Layout";
import { RouteBoundary } from "./Loading";
import { useI18n } from "../i18n";

type Note = { refName: string; path: string; blob: Blob };

/** Read refs/notes/* and show every note attached to this object sha.
 * A notes ref is a tree whose paths are the annotated object shas; git notes
 * fans out to <2 hex>/<rest> once the tree grows, so both layouts are checked. */
export function NotesForCommit({ repo, sha }: { repo: string; sha: string }) {
  const { t } = useI18n();
  // Keep notes out of the route boundary: an optional annotation panel must
  // never blank the commit page.
  return (
    <RouteBoundary fallback={<Box title={t("notes.title")}><div className="pad muted">{t("notes.loading")}</div></Box>}>
      <NotesBody repo={repo} sha={sha} />
    </RouteBoundary>
  );
}

function NotesBody({ repo, sha }: { repo: string; sha: string }) {
  const { t } = useI18n();
  const notes = useData(`notes-for:${repo}:${sha}`, () => loadNotes(repo, sha), 30_000);
  return (
    <Box title={<span>{t("notes.title")}{" "}<Link className="small" to={`/${repo}/notes`}>{t("notes.all")}</Link></span>}>
      {notes.length === 0 ? (
        <div className="pad muted">{t("notes.empty")}</div>
      ) : (
        notes.map((n) => (
          <div key={`${n.refName}:${n.path}`} className="pad" style={{ borderTop: "1px solid var(--border)" }}>
            <div className="row wrap gap small muted" style={{ marginBottom: 6 }}>
              <code>{n.refName}</code>
              <span className="spacer" />
              <span>{n.path}</span>
            </div>
            {n.blob.contents ? (
              <pre className="commit-body-full" style={{ margin: 0 }}>{n.blob.contents}</pre>
            ) : (
              <span className="muted small">{n.blob.too_large ? t("notes.tooLarge") : n.blob.binary ? t("notes.binary") : t("notes.blank")}</span>
            )}
          </div>
        ))
      )}
      {notes.length > 0 && (
        <div className="pad muted small" style={{ borderTop: "1px solid var(--border)" }}>{t("notes.mutable")}</div>
      )}
    </Box>
  );
}

async function loadNotes(repo: string, sha: string): Promise<Note[]> {
  const refs = await api.refsAll(repo, { prefix: "refs/notes", n: 100 });
  const found = await Promise.all(
    refs.refs.map(async (ref): Promise<Note | null> => {
      const path = await notePath(repo, ref.name, sha);
      return path ? { refName: ref.name, path, blob: await api.blob(repo, ref.name, path) } : null;
    }),
  );
  return found.filter((n): n is Note => n !== null);
}

async function notePath(repo: string, refName: string, sha: string): Promise<string | null> {
  const tree = await api.tree(repo, refName, "");
  if (tree.entries.some((e) => e.name === sha && e.type === "blob")) return sha;
  const dir = sha.slice(0, 2);
  const rest = sha.slice(2);
  if (rest && tree.entries.some((e) => e.name === dir && e.type === "tree")) {
    const sub = await api.tree(repo, refName, dir);
    if (sub.entries.some((e) => e.name === rest && e.type === "blob")) return `${dir}/${rest}`;
  }
  return null;
}
