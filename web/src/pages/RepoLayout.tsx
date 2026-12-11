import { Suspense, createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import { Link, NavLink, Outlet, useLocation, useParams } from "react-router-dom";
import { api, type Refs } from "../api";
import { useData } from "../data";
import { OptionalBoundary, RouteBoundary, Skeleton } from "../components/Loading";
import { CloneSetup } from "../components/CloneSetup";
import { TasksOverlay } from "../components/TasksOverlay";
import { useI18n, type I18nKey } from "../i18n";
import "../clone.css";

/** "Clone" dropdown: recipes come from `/services/setup.json` (cached after the first open). */
function CloneMenu({ full }: { full: string }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onDoc);
    return () => document.removeEventListener("mousedown", onDoc);
  }, [open]);
  return (
    <div className="clone-menu" ref={ref}>
      <button type="button" className="btn btn-primary" onClick={() => setOpen((o) => !o)} aria-expanded={open}>
        {t("clone.button")}
      </button>
      {open && (
        <div className="clone-pop">
          <Suspense fallback={<Skeleton title={false} rows={4} />}>
            <CloneSetup repo={full} compact />
          </Suspense>
        </div>
      )}
    </div>
  );
}

export interface RepoCtx {
  owner: string;
  name: string;
  full: string; // owner/name
  refs: Refs;
}

const Ctx = createContext<RepoCtx | null>(null);

export function useRepo(): RepoCtx {
  const c = useContext(Ctx);
  if (!c) throw new Error("useRepo outside RepoLayout");
  return c;
}

/**
 * Tab counters (design §9: Issues / Inbox carry count badges). Names-only ref
 * pages, so one cheap request per namespace; painted through Suspense so the
 * tab bar never waits for it.
 */
function TabCount({ repo, kind }: { repo: string; kind: "issues" | "inbox" }) {
  // Optional data outside the body's route boundary: never let it blank the
  // shell — a failed lookup shows "—".
  return (
    <OptionalBoundary loading={null} error={<span className="counter">—</span>}>
      <TabCountValue repo={repo} kind={kind} />
    </OptionalBoundary>
  );
}

function TabCountValue({ repo, kind }: { repo: string; kind: "issues" | "inbox" }) {
  const n = useData(`tabcount:${kind}:${repo}`, async () => {
    const page =
      kind === "issues"
        ? await api.refsAll(repo, { prefix: "refs/issues", n: 1000 })
        : await api.refsAll(repo, { q: "refs/agent-", n: 1000 });
    const rows = kind === "issues" ? page.refs : page.refs.filter((r) => r.name.startsWith("refs/agent-") && r.name.endsWith("/inbox"));
    return { count: rows.length, more: page.more };
  }, 15_000);
  return (
    <span className="counter">
      {n.count}
      {n.more ? "+" : ""}
    </span>
  );
}

/** Decode a path segment without letting a stray "%" blank the route. */
function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** The breadcrumb section for the current path (owner / repo / section). */
function crumbFor(pathname: string, full: string): { section: string; sub?: string } {
  const rest = pathname.startsWith(`/${full}/`) ? pathname.slice(full.length + 2) : "";
  const segs = rest.split("/").filter(Boolean);
  const head = segs[0] ?? "";
  const sub = segs.slice(1).join("/");
  switch (head) {
    case "commits":
      return { section: head, sub: sub ? safeDecode(sub.split("/")[0] ?? "").slice(0, 24) : undefined };
    case "commit":
      return { section: head, sub: segs[1]?.slice(0, 7) };
    case "issues":
      return { section: head, sub: segs[1] };
    case "inbox":
      return { section: head, sub: segs[1] };
    case "notes":
    case "settings":
    case "wal":
    case "collab":
      return { section: head };
    default:
      return { section: "code" };
  }
}

/** Repo shell. The header (breadcrumb, Clone, tabs) is static and paints at
 * once; only the body waits (Suspense skeleton) for the `refs` request, and
 * page navigations inside the repo keep the shell while the next page loads.
 * Per the approved design (§9): Issues replaces the Collab tab, Issues and
 * Inbox carry count badges, the bar shows owner / repo / section and the
 * read-only badge. The /collab route itself stays reachable by URL. */
export function RepoLayout() {
  const { t } = useI18n();
  const { owner = "", repo = "" } = useParams();
  const full = `${owner}/${repo}`;
  const { pathname } = useLocation();
  useEffect(() => {
    document.title = `${full} · walgit`;
    return () => {
      document.title = "walgit";
    };
  }, [full]);

  const issuesActive = pathname === `/${full}/issues` || pathname.startsWith(`/${full}/issues/`);
  const inboxActive = pathname === `/${full}/inbox` || pathname.startsWith(`/${full}/inbox/`);
  const commitsActive = /\/commits?(\/|$)/.test(pathname) || /\/commit\//.test(pathname);
  const settingsActive = pathname.endsWith("/settings");
  const collabActive = pathname === `/${full}/collab` || pathname.startsWith(`/${full}/collab/`);
  const other = pathname.endsWith("/wal") || collabActive || pathname === `/${full}/notes`;
  const codeActive = !issuesActive && !inboxActive && !commitsActive && !settingsActive && !other;

  const { section, sub } = crumbFor(pathname, full);
  return (
    <>
      <div className="repo-head">
        <div className="repo-bar">
          <h1 className="repo-crumb" title={`${full} / ${section}${sub ? ` / ${sub}` : ""}`}>
            <Link to={`/${owner}`}>{owner}</Link>
            <span className="slash">/</span>
            <Link to={`/${full}`}>{repo}</Link>
            <span className="slash">/</span>
            <span className="crumb-section">
              {t(`wf.crumb.${section}` as I18nKey)}
              {sub && (
                <>
                  {" / "}
                  {sub}
                </>
              )}
            </span>
          </h1>
          <span className="spacer" />
          <span className="readonly-pill">
            <i aria-hidden />
            {t("wf.readonly")}
          </span>
          <CloneMenu full={full} />
        </div>
        <nav className="tabs">
          <NavLink to={`/${full}`} className={() => (codeActive ? "tab active" : "tab")} end>
            {t("tab.code")}
          </NavLink>
          <NavLink to={`/${full}/commits`} className={() => (commitsActive ? "tab active" : "tab")}>
            {t("tab.commits")}
          </NavLink>
          <NavLink to={`/${full}/issues`} className={() => (issuesActive ? "tab active" : "tab")}>
            {t("tab.issues")}
            <TabCount repo={full} kind="issues" />
          </NavLink>
          <NavLink to={`/${full}/inbox`} className={() => (inboxActive ? "tab active" : "tab")}>
            {t("tab.inbox")}
            <TabCount repo={full} kind="inbox" />
          </NavLink>
          <NavLink to={`/${full}/settings`} className={() => (settingsActive ? "tab active" : "tab")}>
            {t("tab.settings")}
          </NavLink>
          <TasksOverlay repo={full} />
        </nav>
      </div>
      <RouteBoundary fallback={<Skeleton title={false} rows={8} />}>
        <RepoBody owner={owner} repo={repo} full={full} />
      </RouteBoundary>
    </>
  );
}

function RepoBody({ owner, repo, full }: { owner: string; repo: string; full: string }) {
  const refs = useData(`refs:${full}`, () => api.refs(full));
  const ctx = useMemo(() => ({ owner, name: repo, full, refs }), [owner, repo, full, refs]);
  return (
    <Ctx.Provider value={ctx}>
      <Outlet />
    </Ctx.Provider>
  );
}
