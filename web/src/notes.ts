import { api, type Blob } from "./api";
import { noteExcerpt } from "./workflow";

/**
 * Notes (refs/notes/*) are mutable annotations keyed by the annotated object's
 * sha; a notes ref is a tree of those shas. git notes fans out to
 * `<2 hex>/<rest>` once the tree grows, so both layouts are handled here —
 * one implementation shared by the commit page, the row badges and the audit
 * page, one cache entry per question (index per ref, lookup per sha).
 */

export interface Note {
  refName: string;
  /** Tree path of the note inside the notes ref (`<sha>` or `<2>/<38>`). */
  path: string;
  blob: Blob;
}

/** Classify one notes ref's root tree: flat sha names or a `<2 hex>` fanout. */
export interface NotesRefIndex {
  refName: string;
  /** Shas present as flat blob names (tree order). */
  flat: Set<string>;
  /** Blob sizes for the flat names. */
  sizes: Map<string, number>;
  /** Two-character prefixes present as fanout directories. */
  dirs: Set<string>;
}

// The ref list and per-ref index are shared by every row badge on a page, so
// they get a small module-level memo (name-addressed: short TTL). The per-sha
// answers stay in the `useData` cache (`notes-for:<repo>:<sha>`) — one entry
// per commit, shared by rows and the commit page.
const memo = new Map<string, { at: number; p: Promise<unknown> }>();
const INDEX_TTL = 15_000;
function cached<T>(key: string, fn: () => Promise<T>): Promise<T> {
  const hit = memo.get(key);
  if (hit && Date.now() - hit.at < INDEX_TTL) return hit.p as Promise<T>;
  const p = fn().catch((e: unknown) => {
    memo.delete(key);
    throw e;
  });
  memo.set(key, { at: Date.now(), p });
  return p;
}

/** The notes refs of a repository, name-sorted by the server. */
export function loadNotesRefs(repo: string): Promise<string[]> {
  return cached(`notes-refs:${repo}`, async () => {
    const page = await api.refsAll(repo, { prefix: "refs/notes", n: 100 });
    return page.refs.map((r) => r.name);
  });
}

export function loadNotesRefIndex(repo: string, refName: string): Promise<NotesRefIndex> {
  return cached(`notes-index:${repo}:${refName}`, async () => {
    const tree = await api.tree(repo, refName, "");
    const idx: NotesRefIndex = { refName, flat: new Set(), sizes: new Map(), dirs: new Set() };
    for (const e of tree.entries) {
      if (e.type === "blob") {
        idx.flat.add(e.name);
        idx.sizes.set(e.name, e.size);
      } else if (e.type === "tree") idx.dirs.add(e.name);
    }
    return idx;
  });
}

async function hasFanoutEntry(repo: string, refName: string, sha: string): Promise<boolean> {
  const dir = sha.slice(0, 2);
  const rest = sha.slice(2);
  if (!rest) return false;
  const sub = await api.tree(repo, refName, dir);
  return sub.entries.some((e) => e.name === rest && e.type === "blob");
}

/** The tree path that holds `sha`'s note in `refName`, or null. */
export async function notePathFor(repo: string, refName: string, sha: string, index?: NotesRefIndex): Promise<string | null> {
  const idx = index ?? (await loadNotesRefIndex(repo, refName));
  if (idx.flat.has(sha)) return sha;
  if (idx.dirs.has(sha.slice(0, 2)) && (await hasFanoutEntry(repo, refName, sha))) return `${sha.slice(0, 2)}/${sha.slice(2)}`;
  return null;
}

/** Every note attached to one object sha, across refs/notes/*. */
export async function loadNotes(repo: string, sha: string): Promise<Note[]> {
  const refNames = await loadNotesRefs(repo);
  const indexes = await Promise.all(refNames.map(async (name) => ({ name, idx: await loadNotesRefIndex(repo, name) })));
  const found = await Promise.all(
    indexes.map(async ({ name, idx }): Promise<Note | null> => {
      const path = await notePathFor(repo, name, sha, idx);
      return path ? { refName: name, path, blob: await api.blob(repo, name, path) } : null;
    }),
  );
  return found.filter((n): n is Note => n !== null);
}

/** Which of the given shas carry at least one note (batched through the cached index). */
export async function loadAnnotatedShas(repo: string, shas: string[]): Promise<Set<string>> {
  const refNames = await loadNotesRefs(repo);
  const indexes = await Promise.all(refNames.map(async (name) => ({ name, idx: await loadNotesRefIndex(repo, name) })));
  const hits = await Promise.all(
    shas.map(async (sha) => {
      const inRef = await Promise.all(
        indexes.map(async ({ name, idx }) => idx.flat.has(sha) || (idx.dirs.has(sha.slice(0, 2)) && (await hasFanoutEntry(repo, name, sha)))),
      );
      return inRef.some(Boolean) ? sha : null;
    }),
  );
  return new Set(hits.filter((s): s is string => s !== null));
}

/** Short excerpt for a row badge (falls back honestly when not displayable). */
export function noteBadgeText(blob: Blob): { text: string; muted: boolean } {
  if (blob.contents) return { text: noteExcerpt(blob.contents), muted: false };
  return { text: blob.too_large ? "…" : blob.binary ? "…" : "", muted: true };
}

/** Every annotated target of one notes ref (audit page), capped by the page size. */
export interface NoteEntry {
  path: string;
  target: string;
  size: number;
}

export async function loadNoteEntries(repo: string, refName: string): Promise<NoteEntry[]> {
  const idx = await loadNotesRefIndex(repo, refName);
  const parts = await Promise.all([
    ...[...idx.flat].map((sha) => ({ path: sha, target: sha, size: idx.sizes.get(sha) ?? 0 })),
    ...[...idx.dirs].map(async (dir) => {
      const sub = await api.tree(repo, refName, dir);
      return sub.entries
        .filter((e) => e.type === "blob")
        .map((e) => ({ path: `${dir}/${e.name}`, target: `${dir}${e.name}`, size: e.size }));
    }),
  ]);
  return parts.flat().toSorted((a, b) => a.target.localeCompare(b.target));
}

/** The audit page's notes, each with its blob text (bounded to `max` entries). */
export interface NoteContent {
  target: string;
  path: string;
  blob: Blob;
}

export async function loadNoteContents(repo: string, refName: string, max = 100): Promise<NoteContent[]> {
  const entries = (await loadNoteEntries(repo, refName)).slice(0, max);
  return Promise.all(
    entries.map(async (e) => ({ target: e.target, path: e.path, blob: await api.blob(repo, refName, e.path) })),
  );
}
