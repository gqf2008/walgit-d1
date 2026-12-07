//! The `maintain` role: a **permanent, self-healing priority loop**. Every
//! `maintenance.interval`, for each *assigned* repository (`[maintenance]
//! repos` minus `exclude` — placement by rule), it picks the most important
//! unit of work and does a bounded amount of it as a task (discoverable at
//! `…/tasks`, visible on the WAL page). Normally that is exactly one unit; a
//! unit that keeps failing hands the rest of the pass to the work below it
//! (`Backoff`, at most [`MAX_UNITS_PER_REPO_PER_PASS`] real units), so a
//! permanently failing high-priority unit cannot starve the loop:
//!
//! 1. checkpoint-if-due (refs-level; works for any repo on any host),
//! 2. the missing **weekly** slot (full bundle; compose for repos whose base is
//!    not a local copy here — or `wrong-host`),
//! 3. missing **daily** slots, oldest first (backfill),
//! 4. missing **hourly** slots, oldest first,
//! 5. geometric compaction when triggered.
//!
//! Slot content = the WAL state as of the slot (highest seq with
//! `created_at <= slot`); a slot before the repository's first WAL state is
//! `unavailable` (not an error); a unit this host cannot hold is `wrong-host`
//! and left to the host that can (`[maintenance] max_pack_bytes`, `disk`).
//! Each pass writes a heartbeat (`maintain/<host>.pb`) so the plan shows who
//! maintains a repository and whether that host is alive.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use prost::Message;
use tracing::{Instrument, info, warn};
use walgit_bundle::slots::{PlanContext, SlotStatus};
use walgit_git::RepoId;
use walgit_store::{PutBody, PutMode, PutOptions};

use crate::AppState;

/// Run forever: a pass every `maintenance.interval`.
pub async fn run_loop(state: Arc<AppState>) {
    let interval = state.cfg.maintenance.interval;
    let started = SystemTime::now();
    let host = host_name(&state);
    info!(interval = ?interval, host = %host, maintain = ?state.cfg.placement.maintain, exclude = ?state.cfg.placement.maintain_exclude, "maintenance loop started");
    let mut passes = 0u64;
    let mut last_unit = String::new();
    // Survives passes (and only passes): see [`Backoff`].
    let mut backoff = Backoff::default();
    loop {
        if walgit_wal::tasks::draining() {
            info!("maintenance loop: draining, no new pass");
            return;
        }
        passes += 1;
        let t0 = Instant::now();
        // `maintain.pass`: one close line per pass with the counts; every unit
        // (and its task.run) is a child, so a trace holds the whole pass.
        let span = tracing::info_span!("maintain.pass", host = %host, pass = passes, repos = tracing::field::Empty, units = tracing::field::Empty, skipped = tracing::field::Empty, outcome = tracing::field::Empty);
        // Heartbeat DURING the pass too: a long unit (Sunday's 25-min base
        // rebuild, a 1 h rev-index over a 32 GB pack) otherwise shows the host
        // STALE and `upcoming` as "no live maintainer" while it is working.
        let ticker = {
            let (state, host, last_unit) = (state.clone(), host.clone(), last_unit.clone());
            tokio::spawn(async move {
                let mut t = tokio::time::interval(std::time::Duration::from_secs(120));
                t.tick().await;
                loop {
                    t.tick().await;
                    if let Err(e) = heartbeat(&state, &host, started, passes, &last_unit).await {
                        warn!(error = %e, "maintenance heartbeat (mid-pass) failed");
                    }
                }
            })
        };
        let outcome = run_pass_with_backoff(&state, &mut backoff)
            .instrument(span.clone())
            .await;
        ticker.abort();
        match outcome {
            Ok(r) => {
                if let Some(u) = &r.last_unit {
                    last_unit.clone_from(u);
                }
                span.record("repos", r.repos);
                span.record("units", r.units);
                span.record("skipped", r.skipped);
                span.record("outcome", "ok");
                if r.units > 0 {
                    info!(
                        repos = r.repos,
                        units = r.units,
                        checkpoints = r.checkpoints,
                        bundles = r.bundles,
                        compactions = r.compactions,
                        "maintenance pass"
                    );
                }
            }
            Err(e) => {
                span.record("outcome", "error");
                warn!(error = %e, "maintenance pass failed");
            }
        }
        metrics::histogram!("walgit_maintain_pass_seconds", "host" => host.clone())
            .record(t0.elapsed().as_secs_f64());
        if let Err(e) = heartbeat(&state, &host, started, passes, &last_unit).await {
            warn!(error = %e, "maintenance heartbeat failed");
        }
        // `maintenance.interval` is the pause BETWEEN passes: sleeping at the top
        // made a freshly started maintainer idle one interval before its first
        // pass (and one that did not live that long never ran a pass at all).
        tokio::time::sleep(interval).await;
    }
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct PassReport {
    pub repos: usize,
    pub units: usize,
    pub checkpoints: usize,
    pub bundles: usize,
    pub compactions: usize,
    pub last_unit: Option<String>,
    /// Repos that had a unit this host could not run (wrong-host/too-small/blocked are not counted here; planning errors are).
    pub skipped: u64,
}

/// What this host would do for `id` right now (the first unit of the
/// priority order), or why nothing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum Unit {
    Checkpoint(String),
    /// `(strategy, slot)`
    BundleSlot(String, u64),
    Compact,
    /// fsck found missing objects and `upstream.git` can supply them.
    Repair(u64),
    /// A full (weekly) slot is missing and pushes landed since the tier-2 base:
    /// rebuild the base first (`compact --base`: repack -adb + history pack +
    /// bitmap + commit-graph, checkpoint) on this ssd host, then the slot
    /// composes it. `(strategy, slot)` of the full slot waiting on it.
    BaseRebuild(String, u64),
    /// An installed pack the manifest advertises without a `.rev` (written by
    /// git < 2.41, or imported without one): build it here, upload it as the
    /// side-file, CAS it into the manifest — every other host then downloads
    /// it on its next sync instead of rebuilding 60 M entries per fetch.
    RevIndex(String),
    /// Connectivity audit due (`maintenance.fsck_interval`): none recorded, older than the
    /// interval, or a repair landed since the last audit (re-verify).
    Fsck(String),
    /// Bucket GC due (`maintenance.gc_interval`): reclaim superseded packs older
    /// than `compaction.retention_superseded` (#175).
    Gc(String),
    /// The collab inbox outgrew `maintenance.collab_fold_refs`: fold it into
    /// `refs/collab/meta/snapshot` and prune the refs the snapshot carries
    /// (D66). Aggregation budgets by ref count, so an unfolded inbox is a board
    /// that silently stops updating.
    CollabFold(usize),
    /// Nothing to do.
    Idle,
    /// Not this host's repository (placement).
    NotAssigned,
}

/// Consecutive failures of a unit kind before the planner is asked to skip it
/// when lower-priority work is also due (#194).
pub const BACKOFF_AFTER_FAILURES: u32 = 3;

/// Every kind the planner can return (the labels [`unit_kind`] produces), so
/// backoff bookkeeping can enumerate "which kinds are being skipped".
pub const UNIT_KINDS: [&str; 9] = [
    "checkpoint",
    "repair",
    "base-rebuild",
    "bundle",
    "compact",
    "rev-index",
    "gc",
    "collab-fold",
    "fsck",
];

/// Units one repository may attempt in a single pass. The pass used to stop at
/// the first unit; a repeatedly failing high-priority unit now hands the pass to
/// the work below it, so the number of attempts has to stay bounded.
const MAX_UNITS_PER_REPO_PER_PASS: u32 = 3;

/// Consecutive failures per `(repo, unit kind)`.
///
/// This is *scheduling* state, not durable state: it lives in the maintainer
/// loop, is lost on restart (losing it only means an immediately retried unit),
/// and exists so a permanently failing high-priority unit cannot starve the
/// units below it — the failure mode that kept `gc` from ever running while
/// bundle composes failed every pass (#194). A kind that reaches
/// [`BACKOFF_AFTER_FAILURES`] is skipped *only* while another unit is due; when
/// it is the only work left it still runs (retrying is the point of a
/// self-healing loop). Success clears the counter.
#[derive(Debug, Default)]
pub struct Backoff {
    failures: std::collections::HashMap<(String, String), u32>,
    /// Per-repo round-robin cursor over the backed-off kinds. Without it a pass
    /// that can only fund [`MAX_UNITS_PER_REPO_PER_PASS`] attempts would retry
    /// the same top-priority failing kinds every pass and never reach the ones
    /// below them (#194 review).
    rotation: std::collections::HashMap<String, usize>,
}

impl Backoff {
    pub fn strikes(&self, repo: &RepoId, kind: &str) -> u32 {
        self.failures
            .get(&(repo.to_string(), kind.to_string()))
            .copied()
            .unwrap_or(0)
    }

    /// Record a failure; returns the new strike count.
    pub fn record_failure(&mut self, repo: &RepoId, kind: &str) -> u32 {
        let entry = self
            .failures
            .entry((repo.to_string(), kind.to_string()))
            .or_default();
        *entry = entry.saturating_add(1);
        *entry
    }

    pub fn clear(&mut self, repo: &RepoId, kind: &str) {
        self.failures.remove(&(repo.to_string(), kind.to_string()));
    }

    /// Skip this kind? Only once it has failed [`BACKOFF_AFTER_FAILURES`] times
    /// in a row.
    pub fn should_skip(&self, repo: &RepoId, kind: &str) -> bool {
        self.strikes(repo, kind) >= BACKOFF_AFTER_FAILURES
    }

    /// The kinds of this repo currently in backoff, in planner priority order.
    pub fn skipped_kinds(&self, repo: &RepoId) -> Vec<&'static str> {
        UNIT_KINDS
            .iter()
            .copied()
            .filter(|kind| self.should_skip(repo, kind))
            .collect()
    }

    /// Next backed-off kind to give a turn to, round-robin, advancing the cursor
    /// so the *next* pass starts one further along. A pass can fund only a few
    /// attempts, so this — not the per-pass `ran_kinds` — is what keeps more
    /// than [`MAX_UNITS_PER_REPO_PER_PASS`] backing-off kinds from starving.
    pub fn next_rotation(&mut self, repo: &RepoId) -> Option<&'static str> {
        let kinds = self.skipped_kinds(repo);
        if kinds.is_empty() {
            return None;
        }
        let key = repo.to_string();
        let cursor = self.rotation.entry(key).or_default();
        let candidate = *kinds.get(*cursor % kinds.len())?;
        *cursor = cursor.wrapping_add(1);
        Some(candidate)
    }
}

/// The label a unit is recorded under (backoff key, metrics, logs).
pub fn unit_kind(unit: &Unit) -> &'static str {
    match unit {
        Unit::Checkpoint(_) => "checkpoint",
        Unit::BundleSlot(..) => "bundle",
        Unit::Compact => "compact",
        Unit::Repair(_) => "repair",
        Unit::BaseRebuild(..) => "base-rebuild",
        Unit::RevIndex(_) => "rev-index",
        Unit::Fsck(_) => "fsck",
        Unit::Gc(_) => "gc",
        Unit::CollabFold(_) => "collab-fold",
        Unit::Idle | Unit::NotAssigned => "",
    }
}

/// Packs with at least this many objects get a `.rev` side-file (≈ 50 ns per
/// object per `pack-objects` without one: 60 M → 2.85 s, 250 k → 12 ms).
pub const REV_INDEX_MIN_OBJECTS: u64 = 250_000;

pub fn host_name(state: &AppState) -> String {
    state
        .cfg
        .maintenance
        .host
        .clone()
        .unwrap_or_else(|| walgit_store::coord::instance_id().to_string())
}

/// The planner's view of this host for `id`.
pub fn plan_context(state: &AppState, handle: &walgit_wal::RepoHandle) -> PlanContext {
    let cap = state.cfg.maintenance.max_pack_bytes.as_u64();
    let cap = if cap == 0 {
        state.cfg.cache_budget_bytes()
    } else {
        cap
    };
    let full_bytes: u64 = handle
        .manifest()
        .packs
        .iter()
        .map(|p| p.pack_size + p.idx_size)
        .sum();
    let ssd = state.cfg.maintenance.disk == walgit_config::MaintainerDisk::Ssd;
    // A full bundle is a compose of an existing base when one exists (any
    // host), else `git bundle create` on a complete local copy: the set must
    // fit this host's declared capacity (large-repository-sized sets only fit an ssd
    // host; a small repo is fine on tmpfs).
    let has_base = walgit_wal::base_pack(&handle.manifest()).is_some();
    // cap == 0 ⇒ unlimited (disk mode, D25).
    let can_full = has_base || ((cap == 0 || full_bytes <= cap) && (ssd || handle.packs_fit()));
    let can_incremental = handle.serve_fits();
    let first_state = handle.first_state_time();
    PlanContext {
        first_state,
        can_full,
        can_incremental,
        wrong_host_reason: if !can_incremental {
            Some("the serving copy does not fit this host's cache")
        } else if !can_full {
            Some("a full bundle needs the whole pack set on an ssd host")
        } else {
            None
        },
    }
}

/// Plan → span fields + `walgit_bundle_plan_slots{repo,strategy,state}` gauges.
fn record_plan(
    span: &tracing::Span,
    id: &RepoId,
    cfg: &walgit_config::BundlesConfig,
    rows: &[walgit_bundle::slots::SlotPlan],
) {
    let state_of = |s: &SlotStatus| -> &'static str {
        match s {
            SlotStatus::Built { .. } => "built",
            SlotStatus::Missing => "missing",
            SlotStatus::Pending => "pending",
            SlotStatus::Blocked(_) => "blocked",
            SlotStatus::TooSmall { .. } => "too-small",
            SlotStatus::Skipped { .. } => "skipped",
            SlotStatus::Unavailable => "unavailable",
            SlotStatus::WrongHost(_) => "wrong-host",
        }
    };
    let count = |st: &str| rows.iter().filter(|r| state_of(&r.status) == st).count() as u64;
    span.record("slots", rows.len() as u64);
    span.record("built", count("built"));
    span.record("missing", count("missing"));
    span.record("too_small", count("too-small"));
    span.record("wrong_host", count("wrong-host"));
    span.record("unavailable", count("unavailable"));
    for strat in &cfg.strategy {
        for st in [
            "built",
            "missing",
            "blocked",
            "too-small",
            "skipped",
            "unavailable",
            "wrong-host",
        ] {
            let n = rows
                .iter()
                .filter(|r| r.strategy == strat.name && state_of(&r.status) == st)
                .count();
            // f64 is the metrics-gauge contract; slot counts are ≪ 2^53.
            #[allow(clippy::cast_precision_loss, reason = "f64 is the metrics-gauge contract; slot counts ≪ 2^53")]
            metrics::gauge!("walgit_bundle_plan_slots", "repo" => id.to_string(), "strategy" => strat.name.clone(), "state" => st).set(n as f64);
        }
    }
}

/// The next unit for `id` on this host (pure w.r.t. side effects except a
/// refs sync and a bundle-list read).
pub async fn next_unit(state: &Arc<AppState>, id: &RepoId) -> anyhow::Result<Unit> {
    next_unit_at(state, id, SystemTime::now(), &[]).await
}

/// `next_unit` with an injected planner clock and an explicit skip list: kinds
/// in `skip` are passed over, so the caller can reach the work below them
/// (#194). The pass composes it from (a) the kinds this repo has failed
/// [`BACKOFF_AFTER_FAILURES`] times in a row and (b) the kinds it already ran in
/// this pass — which is what makes a multi-kind backoff rotate instead of
/// letting the highest-priority failing kind take every fallback turn.
/// Production passes `SystemTime::now()`; tests use one fixed instant for plan
/// and settle.
/// Whether the collab inbox has outgrown its fold threshold (D66). A pure
/// predicate because three of its four inputs are configuration: the unit runs
/// nowhere until an operator names the fold identity, and `0` turns it off, so
/// "nothing was planned" is the case worth pinning.
fn fold_due(maintenance: &walgit_config::MaintenanceConfig, inbox: usize) -> Option<usize> {
    let threshold = maintenance.collab_fold_refs;
    (threshold > 0
        && maintenance.collab_fold_principal.is_some()
        && maintenance.collab_fold_key.is_some()
        && inbox >= threshold)
        .then_some(inbox)
}

async fn next_unit_at(
    state: &Arc<AppState>,
    id: &RepoId,
    now: SystemTime,
    skip: &[&str],
) -> anyhow::Result<Unit> {
    let skip = |kind: &str| skip.contains(&kind);
    if !state.cfg.placement.maintains(id.owner(), id.name()) {
        return Ok(Unit::NotAssigned);
    }
    let handle = state.registry.open(id).await?;
    handle.sync_refs().await?;
    // D24: the repository's effective config (host ⊕ settings) decides what is
    // due; host-level facts (roles, assignment, capacity) stay the host's.
    let cfg = handle.effective_config();
    {
        // Checkpoint lag/age gauges: how far the fold is behind the head.
        let m = handle.manifest();
        let cp_seq = m.checkpoint.as_ref().map_or(0, |c| c.seq);
        // f64 is the metrics-gauge contract; checkpoint lag in entries is ≪ 2^53.
        #[allow(
            clippy::cast_precision_loss,
            reason = "f64 is the metrics-gauge contract; checkpoint lag in entries ≪ 2^53"
        )]
        metrics::gauge!("walgit_checkpoint_lag_entries", "repo" => id.to_string())
            .set(m.head_seq.saturating_sub(cp_seq) as f64);
        if let Some(t) = m
            .checkpoint
            .as_ref()
            .and_then(|c| c.created_at.as_ref())
            .map(walgit_proto::time::to_system)
        {
            metrics::gauge!("walgit_checkpoint_age_seconds", "repo" => id.to_string()).set(
                SystemTime::now()
                    .duration_since(t)
                    .unwrap_or_default()
                    .as_secs_f64(),
            );
        }
    }
    if !skip("checkpoint")
        && cfg.maintenance.checkpoints
        && let Some(trigger) = handle.checkpoint_due()
    {
        return Ok(Unit::Checkpoint(trigger.to_string()));
    }
    // Integrity before everything else that builds on the object set.
    let fsck = crate::ops::read_fsck(&handle).await.ok().flatten();
    let gc = crate::ops::read_gc(&handle).await.ok().flatten();
    if let Some(f) = &fsck {
        // f64 is the metrics-gauge contract; missing-object counts are ≪ 2^53.
        #[allow(
            clippy::cast_precision_loss,
            reason = "f64 is the metrics-gauge contract; missing-object counts ≪ 2^53"
        )]
        metrics::gauge!("walgit_repo_missing_objects", "repo" => id.to_string()).set(
            if f.repaired_seq > 0 {
                0.0
            } else {
                f.missing_total as f64
            },
        );
        if !skip("repair")
            && !f.missing.is_empty()
            && f.repaired_seq == 0
            && cfg.upstream.git.is_some()
        {
            return Ok(Unit::Repair(f.missing_total));
        }
    }
    if cfg.bundles.enabled && state.cfg.has_role(walgit_config::Role::Bundle) {
        let ctx = plan_context(state, &handle);
        let span = tracing::info_span!("bundle.plan", repo = %id, slots = tracing::field::Empty, missing = tracing::field::Empty, too_small = tracing::field::Empty, wrong_host = tracing::field::Empty, unavailable = tracing::field::Empty, built = tracing::field::Empty);
        // Settle closed slots first (refs-level, no unit): the plan below then
        // shows them `skipped` and the first missing slot is real work.
        // Retention is a pure function of (config, list): apply it every pass so a list that
        // grew under an older rule — or an idle repository that publishes nothing — shrinks too.
        match state.bundles.apply_retention(id).await {
            Ok(n) if n > 0 => tracing::info!(repo = %id, pruned = n, "bundle retention applied"),
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(repo = %id, error = %e, "bundle retention failed; the next publish applies it");
            }
        }
        match state.bundles.settle_closed_slots(id, now).await {
            Ok(n) if n > 0 => {
                tracing::info!(repo = %id, settled = n, "closed bundle slots settled");
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(repo = %id, error = %e, "settling closed slots failed; units will measure them");
            }
        }
        let rows = state
            .bundles
            .plan(id, now, ctx)
            .instrument(span.clone())
            .await?;
        record_plan(&span, id, &cfg.bundles, &rows);
        // Strategies in config order = priority (weekly, daily, hourly); slots
        // oldest first inside a strategy.
        for strat in &cfg.bundles.strategy {
            if let Some(r) = rows
                .iter()
                .filter(|r| r.strategy == strat.name && r.status == SlotStatus::Missing)
                .min_by_key(|r| r.slot)
            {
                // The weekly slot is when the base is rebuilt (AGENTS §2.5): so the full bundle
                // carries the week and the chain below it restarts small. On any host whose
                // declared capacity holds the whole pack set (an SSD host for a large repository; a tmpfs host
                // for the long tail), when: there is no bitmap'd base yet (a repo that only ever
                // saw pushes and folds — Health used to ask a human to run `compact base=1`),
                // several tier-2 packs exist (an imported set; the compose needs exactly one), or
                // the base predates the slot's window (pushes landed since it).
                // A base rebuild is compaction: `[compaction] enabled = false` (a large repository, 2026-08-22) stops it too.
                if strat.kind == walgit_config::BundleKind::Full
                    && cfg.compaction.enabled
                    && state.cfg.has_role(walgit_config::Role::Compact)
                    && handle.packs_fit()
                {
                    let m = handle.manifest();
                    let live_bytes: u64 = m.packs.iter().map(|p| p.pack_size + p.idx_size).sum();
                    let cap = state.cfg.maintenance.max_pack_bytes.as_u64();
                    let ssd = state.cfg.maintenance.disk == walgit_config::MaintainerDisk::Ssd;
                    let cap = if cap == 0 {
                        state.cfg.cache_budget_bytes()
                    } else {
                        cap
                    };
                    let holds = ssd || cap == 0 || live_bytes <= cap;
                    let bases = walgit_wal::base_packs(&m);
                    let due = match walgit_wal::base_pack(&m).cloned() {
                        None => !m.packs.is_empty(),
                        Some(base) => {
                            base_rebuild_due(
                                bases.len() > 1,
                                base.has_bitmap,
                                base_predates_window(&handle, strat, r.slot, base.seq).await,
                                !base_lacks_witness(&handle, base.seq).await,
                            )
                        }
                    };
                    if !skip("base-rebuild") && holds && due {
                        return Ok(Unit::BaseRebuild(strat.name.clone(), r.slot));
                    }
                }
                if !skip("bundle") {
                    return Ok(Unit::BundleSlot(strat.name.clone(), r.slot));
                }
            }
        }
    }
    if !skip("compact")
        && cfg.compaction.enabled
        && state.cfg.has_role(walgit_config::Role::Compact)
        && handle.packs_fit()
        && crate::ops::compaction_triggered(&handle, &cfg)
    {
        return Ok(Unit::Compact);
    }
    // A big pack without its `.rev` side-file, where the pack is local (tmpfs
    // hosts link tier-2 bases from the mount: the maintainer with the disk does
    // it). Push packs (gix ingest, no .rev) stay as they are: git's in-memory
    // reverse index costs ~50 ns/object per pack-objects, nothing below the
    // threshold; a side-file per push would be manifest churn for no gain.
    if !skip("rev-index") && handle.packs_fit() && state.cfg.has_role(walgit_config::Role::Compact)
    {
        let m = handle.manifest();
        if let Some(p) = m
            .packs
            .iter()
            .filter(|p| !p.has_rev && p.object_count >= REV_INDEX_MIN_OBJECTS)
            .min_by_key(|p| p.seq)
            && let Ok(oid) = gix_hash::ObjectId::from_hex(p.checksum.as_bytes())
            && handle.local().pack_path(&oid).exists()
        {
            return Ok(Unit::RevIndex(p.checksum.clone()));
        }
    }
    // Bucket GC: refs-level (never reads pack data), so it runs anywhere the
    // repo is assigned. Time-triggered so the planner stays LIST-free.
    let gc_interval = cfg.maintenance.gc_interval;
    if !skip("gc") && !gc_interval.is_zero() {
        let due = match &gc {
            None => Some("never collected".to_string()),
            Some(g) => {
                let at =
                    g.at.as_ref()
                        .map_or(SystemTime::UNIX_EPOCH, walgit_proto::time::to_system);
                let age = SystemTime::now().duration_since(at).unwrap_or_default();
                (age >= gc_interval).then(|| format!("last GC {}h ago", age.as_secs() / 3600))
            }
        };
        if let Some(why) = due {
            return Ok(Unit::Gc(why));
        }
    }
    // Fold the collab inbox (D66). Refs-level, so it runs wherever the repo is
    // assigned — and the trigger is the inbox's **ref count**, not a clock:
    // aggregation reads snapshot ∪ inbox under a ref budget, so an inbox that
    // only grows is a board that silently stops updating. Cheap (one batch blob
    // read, one CAS publish), which is why it sits below compaction.
    if !skip("collab-fold")
        && let Some(inbox) = fold_due(&cfg.maintenance, crate::collab_fold::inbox_refs(&handle))
    {
        return Ok(Unit::CollabFold(inbox));
    }
    // Lowest priority: the audit itself. Only where the whole pack set is local
    // (fsck over a linked/remote base would read 32 GB through the mount).
    let interval = cfg.maintenance.fsck_interval;
    if !skip("fsck") && !interval.is_zero() && handle.packs_fit() {
        let due = match &fsck {
            None => Some("never audited".to_string()),
            Some(f) if f.repaired_seq > 0 && handle.manifest().head_seq >= f.repaired_seq => {
                Some(format!("re-verify after repair at seq {}", f.repaired_seq))
            }
            Some(f) => {
                let at =
                    f.at.as_ref()
                        .map_or(SystemTime::UNIX_EPOCH, walgit_proto::time::to_system);
                let age = SystemTime::now().duration_since(at).unwrap_or_default();
                (age >= interval).then(|| format!("last audit {}h ago", age.as_secs() / 3600))
            }
        };
        if let Some(why) = due {
            return Ok(Unit::Fsck(why));
        }
    }
    Ok(Unit::Idle)
}

/// Stale bundle slots skipped through within one pass before the loop yields.
const SKIP_THROUGH_MAX: u32 = 48;

/// Whether the tier-2 base at `base_seq` was built before the window the full
/// slot `slot` covers: the window starts at the previous slot (or the
/// repository's first state); the WAL seq as of that instant is the bar.
/// `base_seq ≤ bar` ⇒ rebuild. Pushes that land *during* a rebuild do not
/// re-trigger one (the new base's seq is above the bar); next week's slot does.
async fn base_predates_window(
    handle: &walgit_wal::RepoHandle,
    strat: &walgit_config::BundleStrategy,
    slot: u64,
    base_seq: u64,
) -> bool {
    let prev = walgit_bundle::slots::last_slot_at_or_before(
        strat,
        walgit_bundle::slots::from_epoch(slot.saturating_sub(1)),
    )
    .ok()
    .flatten();
    let mut window_start = prev.map(walgit_bundle::slots::from_epoch);
    if let Some(first) = handle.first_state_time() {
        window_start = Some(window_start.map_or(first, |w| w.max(first)));
    }
    let Some(ws) = window_start else { return false };
    match handle.refs_as_of(ws).await {
        Ok((_, bar)) => base_seq <= bar.max(1),
        Err(_) => false,
    }
}

/// Decide whether the full-bundle slot must rebuild the tier-2 base before it
/// can compose. `replayable` is the base's exact `refs_at_seq` witness:
/// without it the compose fails forever, so the maintainer must rebuild instead
/// of retrying the same bundle slot (the 2026-09-16 vox-seat production case).
#[allow(
    clippy::fn_params_excessive_bools,
    reason = "the four booleans are the decision inputs; the call sites read like the predicate"
)]
fn base_rebuild_due(
    many_bases: bool,
    has_bitmap: bool,
    predates_window: bool,
    replayable: bool,
) -> bool {
    many_bases || !has_bitmap || predates_window || !replayable
}

/// A missing witness is the one replay error worth rebuilding for. Store or
/// other transient errors must not trigger the expensive base rebuild.
async fn base_lacks_witness(handle: &walgit_wal::RepoHandle, base_seq: u64) -> bool {
    matches!(
        handle.refs_at_seq(base_seq).await,
        Err(walgit_wal::WalError::Corrupt(_))
    )
}

/// What the next slot of each strategy will run — so Sunday's base rebuild is
/// visible in the plan before it happens. Host = the live maintainer that can
/// run it (ssd for a base rebuild). Wall-time estimate for a rebuild scales
/// the 2026-08-21 prod rebuild (32.4 GB base → 31 min end to end incl. the
/// 10-min history pack ≈ 1 min/GB).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Upcoming {
    pub strategy: String,
    pub kind: String,
    /// Next slot epoch (after now).
    pub slot: u64,
    /// e.g. `base rebuild (~25 min on the ssd host) + compose`
    pub unit: String,
    pub host: Option<String>,
}

pub async fn upcoming(
    handle: &walgit_wal::RepoHandle,
    cfg: &walgit_config::Config,
    heartbeats: &[walgit_proto::v1::MaintainerHeartbeat],
    now: SystemTime,
) -> Vec<Upcoming> {
    let id = handle.id();
    let live: Vec<&walgit_proto::v1::MaintainerHeartbeat> = heartbeats
        .iter()
        .filter(|h| {
            walgit_config::repo_listed(&h.repos, id.owner(), id.name())
                && !walgit_config::repo_listed(&h.exclude, id.owner(), id.name())
        })
        .filter(|h| {
            h.last_pass_at
                .as_ref()
                .map(walgit_proto::time::to_system)
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|d| d.as_secs() < 600)
        })
        .collect();
    let ssd = live
        .iter()
        .find(|h| h.disk == "ssd")
        .map(|h| h.host.clone());
    let any = live.first().map(|h| h.host.clone());
    let m = handle.manifest();
    let many = walgit_wal::base_packs(&m).len() > 1;
    let base = walgit_wal::base_pack(&m).cloned();
    let mut out = Vec::new();
    for strat in &cfg.bundles.strategy {
        let Ok(sched) = walgit_bundle::schedule::parse_schedule(&strat.schedule) else {
            continue;
        };
        let Some(next) = walgit_bundle::schedule::next_fire_after(&sched, now) else {
            continue;
        };
        let slot = next
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let (unit, host) = match strat.kind {
            walgit_config::BundleKind::Full => match &base {
                Some(b)
                    if base_rebuild_due(
                        many,
                        b.has_bitmap,
                        base_predates_window(handle, strat, slot, b.seq).await,
                        !base_lacks_witness(handle, b.seq).await,
                    ) =>
                {
                    // Display-only: the label rounds to tenths of a GiB and whole
                    // minutes; exact byte counts are not the point of a status string.
                    #[allow(
                        clippy::cast_precision_loss,
                        reason = "display-only size label in tenths of a GiB"
                    )]
                    let gib = b.pack_size as f64 / (1u64 << 30) as f64;
                    // A tier-2 base is ≥ 1 GiB in practice, and even a 2^64-byte pack
                    // is only ~2^34 GiB: rounded and floored at 1, never negative and
                    // never truncated by the cast.
                    #[allow(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "GiB count after round().max(1.0) is ≥ 1 and < 2^53"
                    )]
                    let mins = gib.max(1.0).round() as u64;
                    match &ssd {
                        Some(h) => (format!("base rebuild (repack {gib:.1} GiB, ~{mins} min on {h}) + compose"), Some(h.clone())),
                        None => ("base rebuild needed — NO ssd maintainer alive; the slot would compose the stale base".to_string(), None),
                    }
                }
                Some(b) => (
                    // Pack checksums are ASCII hex: byte 12 is a char boundary.
                    format!(
                        "compose header ∘ base pack-{} (no push since it)",
                        b.checksum.split_at(12).0
                    ),
                    any.clone(),
                ),
                None => (
                    "full bundle (pack-objects of the history)".to_string(),
                    any.clone(),
                ),
            },
            walgit_config::BundleKind::Incremental => (
                if strat.chain {
                    format!(
                        "incremental on the previous {} (chained; on {}'s newest after a new one) (unless unchanged / under min_commits)",
                        strat.name,
                        strat.base.as_deref().unwrap_or("?")
                    )
                } else {
                    format!(
                        "incremental on {}'s newest (unless unchanged / under min_commits)",
                        strat.base.as_deref().unwrap_or("?")
                    )
                },
                any.clone(),
            ),
        };
        out.push(Upcoming {
            strategy: strat.name.clone(),
            kind: format!("{:?}", strat.kind).to_lowercase(),
            slot,
            unit,
            host,
        });
    }
    out
}

/// One pass per assigned repository: normally one unit, and at most
/// [`MAX_UNITS_PER_REPO_PER_PASS`] real units when a repeatedly failing one
/// hands the rest of the pass to the work below it ([`Backoff`]). Callers that want the
/// backoff to persist across passes (the maintainer loop) use
/// [`run_pass_with_backoff`]; this entry point starts from a fresh one.
pub async fn run_pass(state: &Arc<AppState>) -> anyhow::Result<PassReport> {
    run_pass_with_backoff(state, &mut Backoff::default()).await
}

/// `run_pass` with an injected scheduler clock. Tests use this to keep
/// planner/settle decisions on the same instant as their assertions.
pub async fn run_pass_at(state: &Arc<AppState>, now: SystemTime) -> anyhow::Result<PassReport> {
    run_pass_inner(state, Some(now), &mut Backoff::default()).await
}

/// `run_pass` carrying [`Backoff`] across passes.
pub async fn run_pass_with_backoff(
    state: &Arc<AppState>,
    backoff: &mut Backoff,
) -> anyhow::Result<PassReport> {
    run_pass_inner(state, None, backoff).await
}

async fn run_pass_inner(
    state: &Arc<AppState>,
    fixed_now: Option<SystemTime>,
    backoff: &mut Backoff,
) -> anyhow::Result<PassReport> {
    let mut report = PassReport::default();
    let repos = state.registry.list().await?;
    for id in repos {
        if !state.cfg.placement.maintains(id.owner(), id.name()) {
            continue;
        }
        if walgit_wal::tasks::draining() {
            break;
        }
        report.repos += 1;
        // A bounded amount of real work per repository per pass — one unit, or
        // up to MAX_UNITS_PER_REPO_PER_PASS when a failing kind hands off. A bundle slot
        // that turns out to have nothing to cut (too small, no state as of the
        // slot) is not work: re-plan at once instead of spending a whole pass
        // per stale slot (a large repository after the 08-21 restart: ~30 such slots stood
        // between the loop and the 05:00 hourly).
        // Two separate budgets, because they bound two different things:
        //  * `stale_slots` — bundle slots that turn out to have nothing to cut
        //    (`NoNewObjects`/`NoRefs`): not work, so they must not eat the
        //    handoff budget below (a large repository after a restart had ~30 of
        //    them queued in front of the 05:00 hourly);
        //  * `unit_attempts` — real units, including the handoff to lower
        //    priority work after a repeatedly failing kind (#194).
        let mut stale_slots = 0u32;
        let mut unit_attempts = 0u32;
        // Kinds already attempted in this pass. Two jobs: a kind that ran (and
        // failed) is not re-entered through the "only work left" fallback, and
        // when *several* kinds are in backoff the fallback rotates through them
        // instead of letting the highest-priority failing kind take every turn.
        let mut ran_kinds: Vec<&'static str> = Vec::new();
        loop {
            // Per iteration: set only by the unit that just ran.
            let mut handoff = false;
            let before_bundles = report.bundles;
            // Production keeps the original per-planning-call clock; only the
            // test entry point freezes it for a synthetic scenario.
            let planner_now = fixed_now.unwrap_or_else(SystemTime::now);
            // Normal planning skips only the backing-off kinds: the stale
            // bundle skip-through (`ran_kinds` covers `bundle`) must keep its own
            // 48-slot budget, exactly as before this change.
            let backed_off = backoff.skipped_kinds(&id);
            let planned = match next_unit_at(state, &id, planner_now, &backed_off).await {
                Ok(u) => u,
                Err(e) => {
                    warn!(repo = %id, error = %e, "maintenance: planning failed");
                    report.skipped += 1;
                    break;
                }
            };
            // Nothing left once those are skipped: the backing-off kinds are the
            // only due work, so give them a turn — `ran_kinds` keeps it rotating
            // (each iteration the next backed-off kind gets its chance) and the
            // unit budget keeps the pass bounded.
            let unit = if matches!(planned, Unit::Idle) && !backed_off.is_empty() {
                // The backing-off kinds are the only work left. Give the *next*
                // one a turn (round-robin across passes), never one this pass
                // already ran — a single kind cannot eat every pass.
                match backoff.next_rotation(&id) {
                    Some(candidate) if !ran_kinds.contains(&candidate) => {
                        let only: Vec<&str> = UNIT_KINDS
                            .iter()
                            .copied()
                            .filter(|k| *k != candidate)
                            .collect();
                        match next_unit_at(state, &id, planner_now, &only).await {
                            Ok(u) if unit_kind(&u) == candidate => u,
                            Ok(_) => Unit::Idle,
                            Err(e) => {
                                warn!(repo = %id, error = %e, "maintenance: planning failed");
                                report.skipped += 1;
                                break;
                            }
                        }
                    }
                    _ => Unit::Idle,
                }
            } else {
                planned
            };
            if matches!(unit, Unit::Idle | Unit::NotAssigned) {
                break;
            }
            let (kind, strategy, slot) = match &unit {
                Unit::Checkpoint(_) => ("checkpoint", None, None),
                Unit::BundleSlot(s, slot) => ("bundle", Some(s.clone()), Some(*slot)),
                Unit::Compact => ("compact", None, None),
                Unit::Repair(_) => ("repair", None, None),
                Unit::BaseRebuild(s, slot) => ("base-rebuild", Some(s.clone()), Some(*slot)),
                Unit::RevIndex(_) => ("rev-index", None, None),
                Unit::Fsck(_) => ("fsck", None, None),
                Unit::Gc(_) => ("gc", None, None),
                Unit::CollabFold(_) => ("collab-fold", None, None),
                Unit::Idle | Unit::NotAssigned => unreachable!(),
            };
            ran_kinds.push(kind);
            let unit_span = tracing::info_span!("maintain.unit", repo = %id, kind, strategy = strategy.as_deref().unwrap_or(""), slot = slot.unwrap_or(0), outcome = tracing::field::Empty);
            let t_unit = Instant::now();
            let done = async {
                match &unit {
                    Unit::Checkpoint(trigger) => {
                        let mut params = HashMap::new();
                        params.insert("trigger".to_string(), trigger.clone());
                        let ok = run_op(state, &id, "checkpoint", params).await;
                        if ok {
                            report.checkpoints += 1;
                        }
                        ok
                    }
                    Unit::BundleSlot(strategy, slot) => {
                        let mut params = HashMap::new();
                        params.insert("strategy".to_string(), strategy.clone());
                        params.insert("slot".to_string(), slot.to_string());
                        let value = run_op_value(state, &id, "bundle", params).await;
                        // `bundles` counts bundles that exist now, not slots visited
                        // (a visited slot with nothing to cut is re-planned at once).
                        if value
                            .as_ref()
                            .and_then(|v| v.get("built"))
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false)
                        {
                            report.bundles += 1;
                        }
                        value.is_some()
                    }
                    Unit::Compact => {
                        let ok = run_op(state, &id, "compact", HashMap::new()).await;
                        if ok {
                            report.compactions += 1;
                        }
                        ok
                    }
                    Unit::Repair(_) => run_op(state, &id, "repair", HashMap::new()).await,
                    Unit::BaseRebuild(..) => {
                        let mut params = HashMap::new();
                        params.insert("base".to_string(), "1".to_string());
                        params.insert("force".to_string(), "1".to_string());
                        let ok = run_op(state, &id, "compact", params).await;
                        if ok {
                            report.compactions += 1;
                        }
                        ok
                    }
                    Unit::RevIndex(checksum) => {
                        let mut params = HashMap::new();
                        params.insert("pack".to_string(), checksum.clone());
                        run_op(state, &id, "rev-index", params).await
                    }
                    Unit::Gc(_) => run_op(state, &id, "gc", HashMap::new()).await,
                    Unit::CollabFold(_) => {
                        run_op(state, &id, "collab-fold", HashMap::new()).await
                    }
                    Unit::Fsck(why) => {
                        let mut params = HashMap::new();
                        params.insert("connectivity".to_string(), "1".to_string());
                        params.insert("why".to_string(), why.clone());
                        run_op(state, &id, "fsck", params).await
                    }
                    Unit::Idle | Unit::NotAssigned => false,
                }
            }
            .instrument(unit_span.clone())
            .await;
            let outcome = if done { "ok" } else { "failed" };
            unit_span.record("outcome", outcome);
            metrics::counter!("walgit_maintain_units_total", "host" => host_name(state), "kind" => kind, "outcome" => outcome).increment(1);
            metrics::histogram!("walgit_maintain_unit_seconds", "kind" => kind)
                .record(t_unit.elapsed().as_secs_f64());
            if done {
                backoff.clear(&id, kind);
                report.units += 1;
                report.last_unit = Some(format!("{id} {unit:?}"));
            } else {
                report.skipped += 1;
                let strikes = backoff.record_failure(&id, kind);
                handoff = strikes >= BACKOFF_AFTER_FAILURES;
                if handoff {
                    // Stop paying the whole pass for a unit that keeps failing:
                    // the next planning call skips this kind, so the work below
                    // it runs (this pass, not in a week when the slot closes).
                    metrics::counter!(
                        "walgit_maintain_backoff_total",
                        "host" => host_name(state),
                        "kind" => kind,
                    )
                    .increment(1);
                    warn!(
                        repo = %id,
                        kind,
                        strikes,
                        "maintenance: unit keeps failing — handing the pass to lower-priority work"
                    );
                }
            }
            let was_bundle = matches!(unit, Unit::BundleSlot(..));
            let stale_bundle = done && was_bundle && report.bundles == before_bundles;
            if stale_bundle {
                stale_slots += 1;
                if stale_slots < SKIP_THROUGH_MAX {
                    continue;
                }
                break;
            }
            unit_attempts += 1;
            // A unit that keeps failing hands the pass to the work below it —
            // bounded by the unit budget, so one repo cannot hold the loop.
            if handoff && unit_attempts < MAX_UNITS_PER_REPO_PER_PASS {
                continue;
            }
            break;
        }
    }
    Ok(report)
}

/// Heartbeats older than this are a departed host, not a stale one.
const HEARTBEAT_EXPIRY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Every maintainer heartbeat in the bucket (expired ones purged).
pub async fn heartbeats(
    state: &AppState,
) -> anyhow::Result<Vec<walgit_proto::v1::MaintainerHeartbeat>> {
    use futures::StreamExt;
    use walgit_store::ObjectStoreExt;
    let mut out = Vec::new();
    let mut keys = state.store.list_keys(walgit_proto::keys::MAINTAIN_DIR, None);
    while let Some(key) = keys.next().await {
        let key = key?;
        if let Some((meta, bytes)) = state.store.get_bytes(&key).await?
            && let Ok(hb) = walgit_proto::v1::MaintainerHeartbeat::decode(bytes.as_ref())
        {
            // A host that has not passed for a day is gone: purge its
            // heartbeat so the plan shows only live maintainers.
            let age = hb
                .last_pass_at
                .as_ref()
                .map(walgit_proto::time::to_system)
                .and_then(|t| SystemTime::now().duration_since(t).ok());
            if age.is_some_and(|a| a > HEARTBEAT_EXPIRY) {
                if state.cfg.has_role(walgit_config::Role::Maintain) {
                    info!(host = %hb.host, age_secs = age.map_or(0, |a| a.as_secs()), "maintenance: purging expired heartbeat");
                    let _ = state.store.delete(&key, Some(meta.version)).await;
                }
                continue;
            }
            out.push(hb);
        }
    }
    Ok(out)
}

async fn heartbeat(
    state: &Arc<AppState>,
    host: &str,
    started: SystemTime,
    passes: u64,
    last_unit: &str,
) -> anyhow::Result<()> {
    metrics::gauge!("walgit_maintainer_heartbeat_timestamp", "host" => host.to_string()).set(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64(),
    );
    let hb = walgit_proto::v1::MaintainerHeartbeat {
        host: host.to_string(),
        repos: state.cfg.placement.maintain.clone(),
        exclude: state.cfg.placement.maintain_exclude.clone(),
        max_pack_bytes: {
            let c = state.cfg.maintenance.max_pack_bytes.as_u64();
            if c == 0 {
                state.cfg.cache_budget_bytes()
            } else {
                c
            }
        },
        disk: format!("{:?}", state.cfg.maintenance.disk).to_lowercase(),
        started_at: Some(walgit_proto::time::from_system(started)),
        last_pass_at: Some(walgit_proto::time::now()),
        last_unit: last_unit.to_string(),
        passes,
    };
    state
        .store
        .put(
            &walgit_proto::keys::maintainer_key(host),
            PutBody::Bytes(hb.encode_to_vec().into()),
            PutOptions::from(PutMode::Overwrite),
        )
        .await?;
    Ok(())
}

/// Start `op` as a task and wait for it. Returns true when it finished ok.
/// The unit dispatcher (also used by tests that drive one unit directly).
#[allow(
    clippy::implicit_hasher,
    reason = "test-facing dispatcher; production callers all pass the default HashMap"
)]
pub async fn run_op(
    state: &Arc<AppState>,
    id: &RepoId,
    op: &str,
    params: HashMap<String, String>,
) -> bool {
    run_op_value(state, id, op, params).await.is_some()
}

/// Like [`run_op`], returning the op's result value (`None` = failed / still running).
async fn run_op_value(
    state: &Arc<AppState>,
    id: &RepoId,
    op: &str,
    params: HashMap<String, String>,
) -> Option<serde_json::Value> {
    let started = Instant::now();
    let task = match crate::ops::start(state.clone(), id.clone(), op, params).await {
        Ok(t) | Err(crate::ops::StartError::AlreadyRunning(t)) => t,
        Err(crate::ops::StartError::UnknownOp) => {
            warn!(repo = %id, op, "maintenance: cannot start op");
            return None;
        }
    };
    // Bounded: a maintenance op that runs longer than an hour is reported and
    // left running (it stays discoverable at …/tasks); the pass moves on.
    if !task.wait_done(std::time::Duration::from_secs(3600)).await {
        warn!(repo = %id, op, "maintenance: op still running after 1h; moving on");
        return None;
    }
    match task.outcome() {
        Some(Ok(o)) => {
            info!(repo = %id, op, ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX), "maintenance: done");
            Some(o.value.unwrap_or(serde_json::Value::Null))
        }
        Some(Err((_, msg))) => {
            warn!(repo = %id, op, error = %msg, "maintenance: failed");
            None
        }
        None => None,
    }
}

#[cfg(test)]
mod backoff_tests {
    use super::{BACKOFF_AFTER_FAILURES, Backoff, base_rebuild_due};
    use walgit_git::RepoId;

    fn repo() -> RepoId {
        RepoId::new("o", "r").expect("repo id")
    }

    #[test]
    fn base_rebuild_due_includes_a_missing_witness() {
        assert!(
            base_rebuild_due(false, true, false, false),
            "an unreplayable base must rebuild even with one bitmap'd base and no new refs"
        );
        assert!(!base_rebuild_due(false, true, false, true));
        assert!(base_rebuild_due(true, true, false, true));
        assert!(base_rebuild_due(false, false, false, true));
        assert!(base_rebuild_due(false, true, true, true));
    }

    #[test]
    fn strikes_cross_the_threshold_and_clear_on_success() {
        let mut b = Backoff::default();
        let id = repo();
        assert!(!b.should_skip(&id, "bundle"), "fresh backoff skips nothing");
        for n in 1..BACKOFF_AFTER_FAILURES {
            assert_eq!(b.record_failure(&id, "bundle"), n);
            assert!(
                !b.should_skip(&id, "bundle"),
                "below the threshold the unit is still first in line"
            );
        }
        assert_eq!(b.record_failure(&id, "bundle"), BACKOFF_AFTER_FAILURES);
        assert!(
            b.should_skip(&id, "bundle"),
            "at the threshold the planner is asked to look below this kind"
        );
        // Another kind of the same repo, and another repo, are unaffected.
        assert!(!b.should_skip(&id, "gc"));
        assert!(!b.should_skip(&RepoId::new("o", "other").expect("id"), "bundle"));

        b.clear(&id, "bundle");
        assert_eq!(b.strikes(&id, "bundle"), 0);
        assert!(!b.should_skip(&id, "bundle"), "success clears the strikes");
    }

    #[test]
    fn rotation_advances_across_passes_so_more_kinds_than_the_unit_budget_still_get_turns() {
        // 4 backed-off kinds, but a pass can fund only MAX_UNITS_PER_REPO_PER_PASS
        // attempts: the cursor (not the per-pass `ran_kinds`) must advance, or
        // the 4th kind would never be reached.
        let mut b = Backoff::default();
        let id = repo();
        for kind in ["repair", "base-rebuild", "bundle", "gc"] {
            for _ in 0..BACKOFF_AFTER_FAILURES {
                b.record_failure(&id, kind);
            }
        }
        assert_eq!(
            b.skipped_kinds(&id),
            vec!["repair", "base-rebuild", "bundle", "gc"],
            "all four are in backoff, in planner priority order"
        );
        let seen: Vec<&str> = (0..4).filter_map(|_| b.next_rotation(&id)).collect();
        assert_eq!(
            seen,
            vec!["repair", "base-rebuild", "bundle", "gc"],
            "each pass starts one further along, so every kind gets a turn"
        );
        // …and it wraps around rather than running off the end.
        assert_eq!(b.next_rotation(&id), Some("repair"));
    }

    #[test]
    fn a_backed_off_kind_is_still_the_only_work_when_nothing_else_is_due() {
        let mut b = Backoff::default();
        let id = repo();
        for _ in 0..BACKOFF_AFTER_FAILURES {
            b.record_failure(&id, "bundle");
        }
        assert!(b.should_skip(&id, "bundle"));
        // `skipped_kinds` is what the pass loop composes its fallback from when
        // skipping the backing-off kinds leaves nothing due.
        assert_eq!(
            b.skipped_kinds(&id),
            vec!["bundle"],
            "the pass can tell which kinds are being skipped"
        );
        assert!(
            b.skipped_kinds(&RepoId::new("o", "other").expect("id"))
                .is_empty(),
            "per repo, not global"
        );
    }
}

#[cfg(test)]
mod fold_due_tests {
    use super::fold_due;
    use walgit_config::MaintenanceConfig;

    fn configured() -> MaintenanceConfig {
        MaintenanceConfig {
            collab_fold_refs: 100,
            collab_fold_principal: Some("fold-bot".into()),
            collab_fold_key: Some("/run/secrets/fold.ed25519".into()),
            ..MaintenanceConfig::default()
        }
    }

    #[test]
    fn the_fold_is_due_only_when_configured_and_the_inbox_is_big() {
        assert_eq!(fold_due(&configured(), 99), None, "below the threshold");
        assert_eq!(fold_due(&configured(), 100), Some(100), "at the threshold");
        assert_eq!(fold_due(&configured(), 5_000), Some(5_000));

        let mut no_key = configured();
        no_key.collab_fold_key = None;
        assert_eq!(fold_due(&no_key, 5_000), None, "no identity ⇒ no fold");

        let mut no_principal = configured();
        no_principal.collab_fold_principal = None;
        assert_eq!(fold_due(&no_principal, 5_000), None, "no principal ⇒ no fold");

        let mut off = configured();
        off.collab_fold_refs = 0;
        assert_eq!(fold_due(&off, 5_000), None, "0 disables the unit");
        assert_eq!(fold_due(&off, 0), None);
    }
}
