import { api, type Blob } from "./api";

/**
 * Notes (refs/notes/*) are mutable annotations keyed by the annotated object's
 * sha; a notes ref is a tree of those shas. git notes fans out to
 * `<2 hex>/<rest>` once the tree grows, so both layouts are handled here —
 * one implementation shared by the commit page, the row badges and the audit
 * page. Every subtree read and per-sha lookup is memoized, so a page of rows
 * costs one index per notes ref plus one blob per annotated commit.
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
  /** Two-character prefixes present as fanout directories. */
  dirs: Set<string>;
}

// One short-lived memo for name-addressed answers (ref list, per-ref index,
// fanout subtrees). The per-sha `notes-for:<repo>:<sha>` entries stay in the
// `useData` cache and are shared by rows and the commit page.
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

/**
 * The hero chip's ref: `refs/notes/review` when it holds notes, else the first
 * ref with notes, else the first ref. Optional data — every index read is
 * isolated, so one unreadable ref cannot blank the audit page.
 */
export async function preferredNoteRef(repo: string, refs: string[]): Promise<string | null> {
  const indexes = await Promise.allSettled(refs.map((r) => loadNotesRefIndex(repo, r)));
  const holdsNotes = (i: number): boolean => {
    const s = indexes[i];
    return !!s && s.status === "fulfilled" && (s.value.flat.size > 0 || s.value.dirs.size > 0);
  };
  const preferred = refs.indexOf("refs/notes/review");
  if (preferred >= 0 && holdsNotes(preferred)) return refs[preferred]!;
  const hit = refs.findIndex((_, i) => holdsNotes(i));
  return hit >= 0 ? refs[hit]! : (refs[0] ?? null);
}

export function loadNotesRefIndex(repo: string, refName: string): Promise<NotesRefIndex> {
  return cached(`notes-index:${repo}:${refName}`, async () => {
    const tree = await api.tree(repo, refName, "");
    const idx: NotesRefIndex = { refName, flat: new Set(), dirs: new Set() };
    for (const e of tree.entries) {
      if (e.type === "blob") idx.flat.add(e.name);
      else if (e.type === "tree") idx.dirs.add(e.name);
    }
    return idx;
  });
}

/** Blob names under one fanout directory, memoized by (repo, ref, dir). */
function loadFanoutDir(repo: string, refName: string, dir: string): Promise<Set<string>> {
  return cached(`notes-fanout:${repo}:${refName}:${dir}`, async () => {
    const tree = await api.tree(repo, refName, dir);
    return new Set(tree.entries.filter((e) => e.type === "blob").map((e) => e.name));
  });
}

async function hasFanoutEntry(repo: string, refName: string, sha: string): Promise<boolean> {
  const dir = sha.slice(0, 2);
  const rest = sha.slice(2);
  if (!rest) return false;
  return (await loadFanoutDir(repo, refName, dir)).has(rest);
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

/** A bounded page of one notes ref, with an honest total when it is cheap to
 * know (flat trees) and null when the ref fans out (the fanout is not
 * enumerated past the page). */
export interface NoteEntry {
  path: string;
  target: string;
}

export interface NoteEntryPage {
  entries: NoteEntry[];
  /** Exact number of entries when known; null when the ref fans out. */
  total: number | null;
}

export async function loadNoteEntries(repo: string, refName: string, max = 100): Promise<NoteEntryPage> {
  const idx = await loadNotesRefIndex(repo, refName);
  const entries: NoteEntry[] = [...idx.flat]
    .toSorted()
    .slice(0, max)
    .map((sha) => ({ path: sha, target: sha }));
  // Flat trees know their exact size even when the page is capped.
  if (idx.dirs.size === 0) return { entries, total: idx.flat.size };
  // Fanout: the flat part is complete; read directories only until the page is
  // full, and never claim an exact total we did not enumerate.
  let truncated = entries.length >= max;
  for (const dir of [...idx.dirs].toSorted()) {
    if (entries.length >= max) {
      truncated = true;
      break;
    }
    // oxlint-disable-next-line no-await-in-loop -- bounded: stop at the page size
    const names = [...(await loadFanoutDir(repo, refName, dir))].toSorted();
    for (const name of names) {
      if (entries.length >= max) {
        truncated = true;
        break;
      }
      entries.push({ path: `${dir}/${name}`, target: `${dir}${name}` });
    }
  }
  entries.sort((a, b) => a.target.localeCompare(b.target));
  // Every directory was read and the page was not filled: the total is exact.
  return { entries, total: truncated ? null : entries.length };
}

/** The audit page's notes, each with its blob text (bounded to `max` entries). */
export interface NoteContent {
  target: string;
  path: string;
  blob: Blob;
}

export interface NoteContentPage {
  notes: NoteContent[];
  total: number | null;
  capped: boolean;
}

export async function loadNoteContents(repo: string, refName: string, max = 100): Promise<NoteContentPage> {
  const { entries, total } = await loadNoteEntries(repo, refName, max);
  const notes = await Promise.all(
    entries.map(async (e) => ({ target: e.target, path: e.path, blob: await api.blob(repo, refName, e.path) })),
  );
  return { notes, total, capped: total === null || total > notes.length };
}
