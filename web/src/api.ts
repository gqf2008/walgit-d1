/**
 * The SPA's data layer = the public SDK (`web/sdk/repos.ts`, served as
 * `/repos.js`) bound to this origin (same-origin lane, session cookie). The
 * dogfood rule (D20): the UI never re-implements the API client; when the SDK
 * cannot support a screen, the SDK is what gets fixed. This file only adapts
 * it to the UI's loading/activity plumbing and keeps the old names.
 */
import { createClient, ReposError, type Progress } from "../sdk/repos";
import { setActivity, track } from "./data";

export type {
  RefInfo,
  Refs,
  RefPage,
  Resolved,
  Commit,
  CommitTrailer,
  TreeEntry,
  Tree,
  Blob,
  FileStat,
  CommitDetail,
  TaskProgress,
  TaskRecord,
  Tasks as TasksResponse,
  OpSpec,
  OpRecord,
  OpEvent,
  RepoSummary,
  Me,
  CollabReport,
  CollabThread,
  CollabEntryRef,
  CollabPr,
  CollabMergeEval,
  CollabBoard,
  CollabBoardColumn,
  CollabBoardCard,
} from "../sdk/repos";
import type { RefInfo, OpEvent, OpSpec, OpRecord, Tasks } from "../sdk/repos";
export type { SettingsDescribe, SettingsValidation, SettingsHistory, StrategyInfo, SettingsField, Policy, PolicyValidation, PolicyDryRun, RepoSettings } from "../sdk/repos";
export type { StoreSettings, StoreEdit, StoreTestResult, StoreSaveResult } from "../sdk/repos";
import type { StoreEdit } from "../sdk/repos";

/** Kept for callers: the SDK's error class under the UI's historical name. */
export const ApiError = ReposError;
export type ApiError = ReposError;

let redirecting = false;
if (window.location.search.includes("walgit_retry=1")) {
  const u = new URL(window.location.href);
  u.searchParams.delete("walgit_retry");
  window.history.replaceState(null, "", u.pathname + (u.search || "") + u.hash);
}

/** Envelope packets → the top-bar activity line (API.md §2b). */
function onProgress(p: Progress) {
  switch (p.kind) {
    case "notice":
      setActivity(p.url, { text: p.text });
      break;
    case "progress":
      setActivity(p.url, { text: p.label, done: p.done, total: p.total, percent: p.percent });
      break;
    case "task":
      if (p.task?.summary) setActivity(p.url, { text: p.task.summary });
      break;
    case "done":
      setActivity(p.url, null);
      break;
  }
}

/**
 * #127 follow-up: an admin token the operator pasted into the UI. A
 * `token`-mode instance has no browser sign-in (only oidc does), so the bundled
 * UI carries the same static token / `wgt_…` credential git uses. Kept in
 * `sessionStorage` (dies with the tab), never `localStorage`.
 */
const ADMIN_TOKEN_KEY = "walgit.admin_token";
const savedAdminToken = (): string | undefined => {
  try {
    return sessionStorage.getItem(ADMIN_TOKEN_KEY) ?? undefined;
  } catch {
    return undefined;
  }
};
const initialAdminToken = savedAdminToken();

/**
 * The SDK client for this origin. Same-origin lane by default (`/api/v1`,
 * session cookie); an operator-supplied admin token switches it to the bearer
 * lane, the only way to reach admin surfaces in `token` mode.
 */
export const client = createClient({
  base: window.location.origin,
  lane: initialAdminToken ? "bearer" : "same-origin",
  token: initialAdminToken,
  onProgress,
  interactive: false,
});

/**
 * 401 = the session lapsed (fetches are not redirected): reload so the sign-in
 * redirect runs again. Reads only — writes pass `{ write: true }` and rethrow
 * instead: a reload here would silently drop what the user just typed (#93).
 */
async function authRedirect<T>(p: Promise<T>, opts: { write?: boolean } = {}): Promise<T> {
  try {
    return await track(p);
  } catch (e) {
    if (e instanceof ReposError && e.status === 401 && !redirecting && !opts.write) {
      redirecting = true;
      window.location.reload();
      await new Promise(() => {}); // never resolves; the page is reloading
    }
    throw e;
  }
}

/** Base of one repository's JSON API. */
/** D26/D68: a repository's API lives under its own prefix, on the one HTTP lane. */
export const repoApi = (repo: string) => `/${enc(repo)}/api-browser`;

const enc = (s: string) => s.split("/").map(encodeURIComponent).join("/");

export const api = {
  owners: () => authRedirect(client.owners.list()),
  repos: (owner: string) => authRedirect(client.owners.repos(owner)),
  refs: (repo: string) => authRedirect(client.repo(repo).refs()),
  refList: (repo: string, kind: "branches" | "tags", q: { q?: string; prefix?: string; after?: string; n?: number } = {}) =>
    authRedirect(kind === "branches" ? client.repo(repo).branches(q) : client.repo(repo).tags(q)),
  /** Every full ref, paged (`refs/issues/<id>`, `refs/inboxes/<principal>`, `refs/notes/<name>`). */
  refsAll: (repo: string, q: { q?: string; prefix?: string; after?: string; n?: number } = {}) =>
    authRedirect(client.repo(repo).refsAll(q)),
  resolve: (repo: string, rest: string) => authRedirect(client.repo(repo).resolve(rest)),
  /** One full ref by name (`refs/heads/feat/w-01`), 404 when it does not exist. */
  refByName: (repo: string, name: string) => authRedirect(client.repo(repo).refByName(name)),
  tree: (repo: string, sha: string, path: string) => authRedirect(client.repo(repo).tree(sha, path)),
  blob: (repo: string, sha: string, path: string) => authRedirect(client.repo(repo).blob(sha, path)),
  commits: (repo: string, sha: string, path: string, skip: number, n?: number) => authRedirect(client.repo(repo).commits({ ref: sha, path, skip, n })),
  commit: (repo: string, sha: string) => authRedirect(client.repo(repo).commit(sha)),
  overview: (repo: string) => authRedirect(client.repo(repo).overview() as unknown as Promise<Overview>),
  /** Who am I (principal + write + admin + anonymous) — D1 collab identity. */
  me: () => authRedirect(client.me()),
  /**
   * #127: the admin storage surface. **No authRedirect**: a 401 here is an
   * expected answer (not-an-admin / not-signed-in visitor opening `/setup`),
   * and reload-on-401 in that spot would loop the page. Callers render the
   * refusal.
   */
  store: {
    get: () => track(client.store.get()),
    test: (edit: StoreEdit) => track(client.store.test(edit)),
    save: (edit: StoreEdit) => track(client.store.save(edit)),
  },
  /**
   * #127 follow-up: carry an operator-supplied admin credential in this tab.
   * A `token`-mode instance has no browser sign-in, so without this the admin
   * storage editor (and every admin surface) is unreachable from the UI.
   * `null` clears it and returns to the same-origin session lane.
   */
  setAdminToken: (token: string | null) => {
    try {
      if (token) sessionStorage.setItem(ADMIN_TOKEN_KEY, token);
      else sessionStorage.removeItem(ADMIN_TOKEN_KEY);
    } catch {
      /* private mode: the client still carries it for this page's lifetime */
    }
    if (token) client.configure({ token, lane: "bearer" });
    else client.configure({ token: undefined, lane: "same-origin" });
  },
  /** Unified/stat/name-status diff between two revisions (D1 PR review). */
  diff: (repo: string, from: string, to: string, format: "patch" | "stat" | "name-status" = "patch") =>
    authRedirect(client.repo(repo).diff({ from, to, format })),
  /** What is happening to this repo on the instance that answers (API.md §2c). Never cached. */
  tasks: (repo: string): Promise<Tasks> => client.repo(repo).tasks(),
  /** D24 settings + policy (Settings tab). Writes are never cached. */
  settings: (repo: string) => client.repo(repo).settings,
  policy: (repo: string) => client.repo(repo).policy,
  /** D1 collaboration layer: aggregation read views + the thin-API write. */
  collab: (repo: string) => ({
    report: () => authRedirect(client.repo(repo).collab.report()),
    thread: (id: string) => authRedirect(client.repo(repo).collab.thread(id)),
    board: () => authRedirect(client.repo(repo).collab.board()),
    post: (entry: Record<string, unknown>) => authRedirect(client.repo(repo).collab.post(entry), { write: true }),
    registerPrincipal: (principal: string, publicKey: string) =>
      authRedirect(client.repo(repo).collab.registerPrincipal({ principal, publicKey }), { write: true }),
  }),
  /** Build a signed collab entry (SDK canonical form + caller's Ed25519 sign)
      ready for `collab.post` — the browser write path. */
  collabBuildEntry: (repo: string, input: {
    principal: string;
    kind: "issue" | "comment" | "patch" | "review" | "status" | "merge_result";
    id: string;
    actor: string;
    parent: string;
    refs?: { base?: string; head?: string };
    body: Record<string, unknown>;
    sign: (canonical: string) => Promise<string>;
  }) => client.repo(repo).collab.buildEntry(input),
  /** Clone/setup recipes rendered by the server (`setup::Recipes`) — one source of truth. */
  setupRecipes: async (repo?: string): Promise<SetupRecipes> => {
    const u = repo ? `/services/setup.json?repo=${enc(repo)}` : "/services/setup.json";
    const r = await track(fetch(u, { headers: { Accept: "application/json" } }));
    if (!r.ok) throw new Error(`setup.json: HTTP ${r.status}`);
    return r.json();
  },
  /** The installer script text (`/services/public/*` — open, no credential). */
  installScript: async (repo?: string): Promise<string> => {
    const u = repo ? `/services/public/install.sh?repo=${enc(repo)}` : "/services/public/install.sh";
    const r = await track(fetch(u, { headers: { Accept: "text/x-shellscript, text/plain" } }));
    if (!r.ok) throw new Error(`install.sh: HTTP ${r.status}`);
    return r.text();
  },
};

/** Mirror of crates/walgit-server/src/setup.rs `Recipes`. */
export interface SetupRecipes {
  base_url: string;
  host: string;
  /** Where a signed-in browser mints an access token (null when tokens come from the server's config / no auth). */
  token_url: string | null;
  install: string;
  install_url: string;
  manual_clone: string;
  /** Token in the URL (`https://token:<token>@…`); null when the host needs no credential. */
  url_clone: string | null;
  plain_clone: string;
  /** Blobless + sparse from the blobless bundle family, fetches on it too (`fetch.bundleURI`). */
  blobless_clone: string;
  /** The repository's unfiltered bundle list URL. */
  bundle_list: string;
  setup_text: string;
  /** Self-signed TLS: the CA to pin and the one-liner that does it (null behind a public certificate). */
  ca_url: string | null;
  trust: string | null;
}

export interface BundleInfo {
  sha: string;
  size: number;
  at_seq: number;
  created: string;
  creator: string;
  uri: string;
  /** Chain facts (empty on the checkpoint bundle). */
  strategy: string;
  kind: string;
  /** The bundle whose tips are this one's prerequisites ("" for a full). */
  base_id: string;
  creation_token: number;
  filter: string;
  tips: [string, string][];
}
export interface Overview {
  repo: string;
  instance: { kind: string; name: string; revision: string; instance: string; version: string; roles: string[]; disk: string; shape: string; cpus: number; memory_bytes: number };
  clone_url: string;
  setup: string;
  hostname: string;
  health: {
    status: "ok" | "degraded" | "error";
    issues: string[];
    deep: string;
    suggestions: { op: string; params?: string; reason: string; auto?: string }[];
  };
  ops: { available: OpSpec[]; recent: OpRecord[]; bundle_strategies: string[] };
  /** `sh -c "$(curl -fsSL …/services/public/install.sh)"` (open route; stdin stays the terminal for the token prompt). */
  install: string;
  /** Absolute URL of the installer. */
  install_url: string;
  clone: { manual: string; plain: string };
  manifest: {
    version: string;
    next_seq: number;
    min_seq: number;
    segments: { key: string; first_seq: number; last_seq: number; size: number }[];
    tail_entries: number;
    entries: number;
    checkpoint?: BundleInfo;
    packset?: { at_seq: number; packs: number; bytes: number; created: string; creator: string };
    advertised_bundle_uri?: string;
    last_push?: string;
  };
  local: { version: string; next_seq: number; bootstrap: number; reconciled: boolean; size_bytes: number };
  packs: { live: number; live_bytes: number; pushes: number };
  bundles: BundleInfo[];
  bundle_plan: {
    slots: { strategy: string; kind: string; slot: number; status: "built" | "missing" | "pending" | "blocked" | "unavailable" | "too-small" | "skipped" | "wrong-host"; detail: string; bundle_id: string | null }[];
    upcoming: { strategy: string; kind: string; slot: number; unit: string; host: string | null }[];
    maintainers: { host: string; disk: string; max_pack_bytes: number; last_pass_age_secs: number | null; alive: boolean; passes: number; last_unit: string }[];
    orphaned: boolean;
  };
  compactions: {
    seq: number;
    level: number;
    first_seq: number;
    last_seq: number;
    pack_size: number;
    superseded_packs: number;
    superseded_bytes: number;
    at: string;
    primary: string;
  }[];
  node: Record<string, number>;
}

// ---- maintenance ops (WAL tab) ----------------------------------------------

/** POST …/ops/{op}?params and stream SSE events until done/error. */
export function runOp(
  repo: string,
  op: string,
  params: Record<string, string>,
  onEvent: (ev: OpEvent) => void,
  signal?: AbortSignal,
): Promise<void> {
  return client.repo(repo).ops.run(op, params, onEvent, { signal });
}

/**
 * Streaming form of `refList` (API.md §refs: `Accept: text/event-stream` →
 * `event: ref` per match, `event: done` with `{more}`): the picker paints
 * matches as the server finds them instead of waiting for the whole page.
 * `collab` streams the D1 namespace — the board page reopens it as its live
 * change signal (refs-level reads are cheap, docs/D1_PROTOCOL.md §11).
 */
export function refListStream(
  repo: string,
  kind: "branches" | "tags" | "collab",
  q: { q?: string; prefix?: string; after?: string; n?: number },
  onRef: (r: RefInfo) => void,
  signal?: AbortSignal,
): Promise<{ more: boolean }> {
  return client.repo(repo).refStream(kind, q, onRef, { signal });
}
