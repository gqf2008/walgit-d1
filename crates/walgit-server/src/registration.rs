//! Self-service token registration (`POST /_auth/register`, `docs/REGISTRATION.md`).
//!
//! The bucket is the source of truth:
//!
//! * `host/auth/registration.json` — the live policy (admin-writable at runtime);
//! * `host/auth/registrations/<sha256(token)>` — one immutable record per token;
//! * `host/auth/audit/<ms>-<rand>.json` — successful registrations, revocations,
//!   cleanup and policy changes.
//!
//! Reads are direct `GET`s by key (never a prefix LIST on the auth path) with two
//! bounded in-process caches:
//!
//! * the policy for [`POLICY_CACHE_TTL`] — so an admin change converges on other
//!   instances within seconds;
//! * a token record for the policy's `cache_ttl_secs` (default 30 s) — the
//!   declared cross-instance revocation window. The instance that processes a
//!   revoke invalidates its own entry, so it takes effect immediately there.
//!
//! A registration is `PutMode::Create` on a fresh random key: concurrent
//! registrations cannot overwrite each other. A revoke is a version-guarded
//! delete of an immutable record: concurrent revokes cannot corrupt it.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use dashmap::DashMap;
use futures::StreamExt;
use moka::sync::Cache;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walgit_store::{DynStore, ObjectStoreExt, PutMode, StoreError};

/// Prefix of a self-service token. Recognisable in logs and secret scanners,
/// distinct from walgit access tokens (`wgt_`) and OIDC ID tokens (a JWT).
pub const TOKEN_PREFIX: &str = "wgr_";
/// The admin-writable policy object.
pub const POLICY_KEY: &str = "host/auth/registration.json";
/// One immutable record per issued token, keyed by the token's SHA-256.
pub const RECORD_PREFIX: &str = "host/auth/registrations/";
/// Append-only audit objects (successful actions; failures go to the log).
pub const AUDIT_PREFIX: &str = "host/auth/audit/";
/// One reservation per registered namespace. A `Create` on this key wins the
/// namespace atomically, closing the window in which two callers both pass the
/// repository/principal probe for the same name and both receive a token.
pub const NAMESPACE_PREFIX: &str = "host/auth/namespaces/";
/// Policy cache lifetime. Admin writes invalidate the writer's entry; other
/// instances observe a policy change within this bound.
pub const POLICY_CACHE_TTL: Duration = Duration::from_secs(10);
/// Rate-limit windows are per IP, per instance, one hour wide.
const RATE_WINDOW: Duration = Duration::from_secs(3600);
/// Audit objects older than this are reclaimed by the admin cleanup. The
/// endpoint still lists the retained window; rotation is time-based because
/// audit keys are `<millis>-<rand>.json`.
const AUDIT_RETENTION_MS: u128 = 30 * 24 * 60 * 60 * 1000;
/// Bound on the in-memory rate-limit map before stale windows are swept.
const RATE_SWEEP_AT: usize = 50_000;
/// Names that can never be claimed by a self-service namespace.
const RESERVED_NAMESPACES: [&str; 4] = ["anonymous", "anon", "root", "admin"];
/// Uncached `wgr_` lookups allowed per second per instance. Unknown tokens are
/// attacker-suppliable and every miss is one bucket GET, so a flood must not
/// turn the auth path into a bucket amplifier (and must not flush the token
/// cache). Valid tokens normally hit the cache. Excess lookups answer
/// "suppressed" — a 503, never a 401: the token may still be good, and a 401
/// would make git erase it.
const REGISTRATION_LOOKUPS_PER_SEC: u32 = 500;
/// Capacity of the negative-answer cache. Kept separate from (and smaller
/// than) the live-token cache so a flood of unknown tokens cannot evict the
/// records that real clients depend on.
const NEGATIVE_CACHE_CAPACITY: u64 = 10_000;
/// A claim whose record is missing is only reclaimed once it is older than
/// this: `register` writes the claim and the record in two PUTs, so a claim
/// without a record is normal for a moment. An hour is far beyond any slow
/// PUT and still heals a crash between the two writes.
const NAMESPACE_ORPHAN_GRACE_SECS: u64 = 3600;

pub fn is_registration_token(token: &str) -> bool {
    token.starts_with(TOKEN_PREFIX) && token.len() <= 256
}

pub fn token_id(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn sha256_hex(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// The live registration policy. `invite_code_hashes` never holds plaintext.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RegistrationPolicy {
    pub version: u32,
    pub enabled: bool,
    pub invite_code_hashes: Vec<String>,
    pub opens_at: u64,
    pub closes_at: u64,
    pub token_ttl_secs: u64,
    pub namespace_prefix: String,
    pub max_per_ip_per_hour: u32,
    pub cache_ttl_secs: u64,
}

impl Default for RegistrationPolicy {
    fn default() -> Self {
        Self::from_config(&walgit_config::RegistrationConfig::default())
    }
}

impl RegistrationPolicy {
    pub fn from_config(cfg: &walgit_config::RegistrationConfig) -> Self {
        Self {
            version: 1,
            enabled: cfg.enabled,
            invite_code_hashes: cfg
                .invite_codes
                .iter()
                .map(|c| sha256_hex(c.trim()))
                .collect(),
            opens_at: cfg.opens_at,
            closes_at: cfg.closes_at,
            token_ttl_secs: cfg.token_ttl.as_secs(),
            namespace_prefix: cfg.namespace_prefix.clone(),
            max_per_ip_per_hour: cfg.max_per_ip_per_hour,
            cache_ttl_secs: cfg.cache_ttl.as_secs(),
        }
    }

    /// Same bounds as `Config::validate`, applied to a policy that arrived over
    /// HTTP (the config path is validated at startup).
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!("unsupported policy version {}", self.version));
        }
        if !(60..=2160 * 3600).contains(&self.token_ttl_secs) {
            return Err("token_ttl_secs must be between 60s and 90d".into());
        }
        if !(1..=300).contains(&self.cache_ttl_secs) {
            return Err("cache_ttl_secs must be between 1s and 300s".into());
        }
        if self.max_per_ip_per_hour < 1 {
            return Err("max_per_ip_per_hour must be >= 1".into());
        }
        if self.opens_at != 0 && self.closes_at != 0 && self.opens_at >= self.closes_at {
            return Err("opens_at must be before closes_at".into());
        }
        if !self.namespace_prefix.is_empty() {
            let p = &self.namespace_prefix;
            if p.len() > 100
                || p.starts_with('.')
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
            {
                return Err(
                    "namespace_prefix must be empty or a valid owner prefix ([A-Za-z0-9._-], not leading '.')"
                        .into(),
                );
            }
        }
        if self.invite_code_hashes.iter().any(|h| h.len() != 64) {
            return Err("invite_code_hashes entries must be SHA-256 hex".into());
        }
        let empty_hash = sha256_hex("");
        if self.invite_code_hashes.iter().any(|h| h == &empty_hash) {
            return Err("invite_codes must not contain an empty code".into());
        }
        Ok(())
    }

    fn invite_required(&self) -> bool {
        !self.invite_code_hashes.is_empty()
    }

    fn invite_matches(&self, code: Option<&str>) -> bool {
        if !self.invite_required() {
            return true;
        }
        let Some(code) = code else { return false };
        let presented = sha256_hex(code.trim());
        // Visit every hash: a timing signal must not narrow the code.
        let mut diff = 0u8;
        for expected in &self.invite_code_hashes {
            diff |= u8::from(expected != &presented);
        }
        diff == 0
    }

    fn window_open(&self, now: u64) -> bool {
        (self.opens_at == 0 || now >= self.opens_at)
            && (self.closes_at == 0 || now < self.closes_at)
    }

    /// What the public `GET /_auth/register` and the admin view may say: no
    /// hashes, just whether an invite is needed and how many are live.
    pub fn public_view(&self, source: &'static str) -> serde_json::Value {
        serde_json::json!({
            "enabled": self.enabled,
            "invite_required": self.invite_required(),
            "invite_code_count": self.invite_code_hashes.len(),
            "opens_at": self.opens_at,
            "closes_at": self.closes_at,
            "token_ttl_secs": self.token_ttl_secs,
            "namespace_prefix": self.namespace_prefix,
            "max_per_ip_per_hour": self.max_per_ip_per_hour,
            "cache_ttl_secs": self.cache_ttl_secs,
            "source": source,
        })
    }
}

/// One issued token. The plaintext token is never stored — the object key is
/// its SHA-256 and `id` repeats that hash for the admin API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrationRecord {
    pub version: u32,
    pub id: String,
    pub principal: String,
    pub namespace: String,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_fingerprint: Option<String>,
}

impl RegistrationRecord {
    pub fn expired(&self, now: u64) -> bool {
        self.expires_at <= now
    }
}

/// The claim a registration record holds on its namespace. Released by revoke
/// and by cleanup once expired, so a dead registration never pins a name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamespaceReservation {
    pub version: u32,
    pub namespace: String,
    pub token_id: String,
    pub created_at: u64,
    pub expires_at: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RegisterRequest {
    pub invite_code: Option<String>,
    pub namespace: Option<String>,
}

/// An admin policy edit. `None` keeps the current value; `invite_codes:
/// Some([])` clears them, `Some([...])` replaces them with fresh hashes.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PolicyEdit {
    pub enabled: Option<bool>,
    pub invite_codes: Option<Vec<String>>,
    pub opens_at: Option<u64>,
    pub closes_at: Option<u64>,
    pub token_ttl_secs: Option<u64>,
    pub namespace_prefix: Option<String>,
    pub max_per_ip_per_hour: Option<u32>,
    pub cache_ttl_secs: Option<u64>,
}

impl PolicyEdit {
    pub fn apply(&self, policy: &mut RegistrationPolicy) -> Result<(), String> {
        if let Some(v) = self.enabled {
            policy.enabled = v;
        }
        if let Some(codes) = &self.invite_codes {
            if codes.iter().any(|c| c.trim().is_empty()) {
                return Err("invite_codes entries must not be empty or whitespace".into());
            }
            policy.invite_code_hashes = codes.iter().map(|c| sha256_hex(c.trim())).collect();
        }
        if let Some(v) = self.opens_at {
            policy.opens_at = v;
        }
        if let Some(v) = self.closes_at {
            policy.closes_at = v;
        }
        if let Some(v) = self.token_ttl_secs {
            policy.token_ttl_secs = v;
        }
        if let Some(v) = &self.namespace_prefix {
            policy.namespace_prefix.clone_from(v);
        }
        if let Some(v) = self.max_per_ip_per_hour {
            policy.max_per_ip_per_hour = v;
        }
        if let Some(v) = self.cache_ttl_secs {
            policy.cache_ttl_secs = v;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum RegistrationError {
    /// Registration is off, outside its window, or the invite was rejected.
    /// Deliberately one shape: a caller must not learn which gate it failed.
    Closed(&'static str),
    BadRequest(String),
    /// Retry after `retry_after` seconds.
    RateLimited {
        retry_after: u64,
    },
    Store(StoreError),
    Internal(String),
}

impl From<StoreError> for RegistrationError {
    fn from(e: StoreError) -> Self {
        RegistrationError::Store(e)
    }
}

/// Outcome of verifying a presented `wgr_` token.
#[derive(Debug, Clone)]
pub enum TokenLookup {
    /// A live record.
    Found(RegistrationRecord),
    /// Unknown, expired, revoked, or registration is disabled.
    Unknown,
    /// The per-instance lookup budget is spent and the answer is not known.
    /// Callers answer 503 (retryable), never 401 (which would erase a
    /// credential that may still be valid).
    Suppressed,
}

#[derive(Debug)]
pub struct IssuedToken {
    pub token: String,
    pub record: RegistrationRecord,
}

/// Structured audit object written to the bucket for successful actions.
#[derive(Debug, Serialize)]
struct AuditEntry<'a> {
    version: u32,
    at: u64,
    action: &'a str,
    actor: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    principal: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    namespace: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_id: Option<&'a str>,
    result: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invite_fingerprint: Option<&'a str>,
}

#[derive(Clone)]
struct Cached<T> {
    value: T,
    at: Instant,
}

struct RateWindow {
    started: Instant,
    count: u32,
}

pub struct RegistrationService {
    store: DynStore,
    bootstrap: RegistrationPolicy,
    policy_cache: Cache<(), Cached<(Arc<RegistrationPolicy>, &'static str)>>,
    /// Live records only; unknown answers live in `negative_cache`.
    token_cache: Cache<String, Cached<RegistrationRecord>>,
    negative_cache: Cache<String, Instant>,
    rate: DashMap<IpAddr, RateWindow>,
    reserved: Vec<String>,
    /// Lookup-budget limit and window (see [`REGISTRATION_LOOKUPS_PER_SEC`]).
    lookup_max: u32,
    lookup_window: AtomicU64,
    lookup_count: AtomicU32,
    /// Bucket GETs actually issued for token records (tests/metrics).
    store_lookups: AtomicU64,
}

impl RegistrationService {
    pub fn new(store: DynStore, cfg: &walgit_config::Config) -> Self {
        let mut reserved: Vec<String> = RESERVED_NAMESPACES
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        reserved.extend(
            cfg.server
                .auth
                .tokens
                .iter()
                .map(|t| t.principal.to_ascii_lowercase()),
        );
        // A trusted forwarder authenticates as its own principal and then
        // stamps `X-Walgit-Principal`; a self-service namespace that shadows it
        // would confuse that trust decision.
        reserved.extend(
            cfg.server
                .auth
                .trusted_forwarders
                .iter()
                .map(|v| v.to_ascii_lowercase()),
        );
        Self {
            store,
            bootstrap: RegistrationPolicy::from_config(&cfg.server.auth.registration),
            policy_cache: Cache::builder().max_capacity(1).build(),
            token_cache: Cache::builder().max_capacity(100_000).build(),
            negative_cache: Cache::builder()
                .max_capacity(NEGATIVE_CACHE_CAPACITY)
                .build(),
            rate: DashMap::new(),
            reserved,
            lookup_max: REGISTRATION_LOOKUPS_PER_SEC,
            lookup_window: AtomicU64::new(0),
            lookup_count: AtomicU32::new(0),
            store_lookups: AtomicU64::new(0),
        }
    }

    /// The effective policy: the bucket object when present, else the bootstrap
    /// block from the config. Cached for [`POLICY_CACHE_TTL`]. A corrupt bucket
    /// object fails **closed** (a disabled policy, `source = "bucket(corrupt)"`):
    /// treating it as absent could re-enable registration from the bootstrap.
    pub async fn policy(&self) -> Result<Arc<RegistrationPolicy>, StoreError> {
        Ok(self.policy_with_source().await?.0)
    }

    /// The effective policy plus where it came from (`"bucket"` or `"config"`),
    /// for the admin/public views.
    pub async fn policy_with_source(
        &self,
    ) -> Result<(Arc<RegistrationPolicy>, &'static str), StoreError> {
        if let Some(cached) = self.policy_cache.get(&())
            && cached.at.elapsed() < POLICY_CACHE_TTL
        {
            return Ok(cached.value);
        }
        let value = match self.store.get_bytes(POLICY_KEY).await? {
            Some((_, bytes)) => match serde_json::from_slice::<RegistrationPolicy>(&bytes) {
                // A syntactically valid object can still carry an out-of-range
                // value (an older writer, a hand edit); validate before trust.
                Ok(p) => match p.validate() {
                    Ok(()) => (Arc::new(p), "bucket"),
                    Err(e) => {
                        tracing::error!(
                            error = %e,
                            "registration policy object is invalid; failing closed (registration disabled until an admin fixes it)"
                        );
                        (Arc::new(RegistrationPolicy::default()), "bucket(corrupt)")
                    }
                },
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        "registration policy object is corrupt; failing closed (registration disabled until an admin fixes it)"
                    );
                    (Arc::new(RegistrationPolicy::default()), "bucket(corrupt)")
                }
            },
            None => (Arc::new(self.bootstrap.clone()), "config"),
        };
        self.policy_cache.insert(
            (),
            Cached {
                value: value.clone(),
                at: Instant::now(),
            },
        );
        tracing::debug!(
            source = value.1,
            enabled = value.0.enabled,
            "registration policy loaded"
        );
        Ok(value)
    }

    /// One uncached token lookup may cost a bucket GET; keep that rate bounded.
    fn allow_lookup(&self, now: u64) -> bool {
        let window = self.lookup_window.load(Ordering::Relaxed);
        if window != now
            && self
                .lookup_window
                .compare_exchange(window, now, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            self.lookup_count.store(0, Ordering::Relaxed);
        }
        self.lookup_count.fetch_add(1, Ordering::Relaxed) < self.lookup_max
    }

    /// Test-only: make the next uncached lookup answer `Suppressed`, so the
    /// 503-vs-401 distinction can be exercised without 500 real misses.
    #[cfg(test)]
    pub(crate) fn spend_lookup_budget(&mut self) {
        self.lookup_max = 0;
    }

    fn invalidate_policy(&self) {
        self.policy_cache.invalidate(&());
    }

    fn invalidate_token(&self, id: &str) {
        self.token_cache.invalidate(id);
        self.negative_cache.invalidate(id);
    }

    /// Verify a presented `wgr_` token. `Unknown` = unknown/expired/disabled;
    /// `Suppressed` = the lookup budget is spent (caller must answer 503).
    pub async fn lookup(&self, token: &str) -> Result<TokenLookup, StoreError> {
        let policy = self.policy().await?;
        if !policy.enabled {
            return Ok(TokenLookup::Unknown);
        }
        let id = token_id(token);
        let ttl = Duration::from_secs(policy.cache_ttl_secs.max(1));
        if let Some(cached) = self.token_cache.get(&id) {
            if cached.at.elapsed() < ttl {
                return Ok(if cached.value.expired(now_secs()) {
                    TokenLookup::Unknown
                } else {
                    TokenLookup::Found(cached.value)
                });
            }
            self.token_cache.invalidate(&id);
        }
        if self
            .negative_cache
            .get(&id)
            .is_some_and(|at| at.elapsed() < ttl)
        {
            return Ok(TokenLookup::Unknown);
        }
        let now = now_secs();
        if !self.allow_lookup(now) {
            metrics::counter!("walgit_registration_lookup_suppressed_total").increment(1);
            return Ok(TokenLookup::Suppressed);
        }
        self.store_lookups.fetch_add(1, Ordering::Relaxed);
        let key = format!("{RECORD_PREFIX}{id}");
        let value = match self.store.get_bytes(&key).await? {
            Some((_, bytes)) => match serde_json::from_slice::<RegistrationRecord>(&bytes) {
                Ok(rec) if rec.id == id && !rec.expired(now_secs()) => Some(rec),
                Ok(_) => None,
                Err(e) => {
                    tracing::error!(key = %key, error = %e, "registration record is not valid JSON");
                    None
                }
            },
            None => None,
        };
        if let Some(rec) = value {
            self.token_cache.insert(
                id,
                Cached {
                    value: rec.clone(),
                    at: Instant::now(),
                },
            );
            Ok(TokenLookup::Found(rec))
        } else {
            // Negative answers have their own bounded cache; inserting one
            // never evicts a live record.
            self.negative_cache.insert(id, Instant::now());
            Ok(TokenLookup::Unknown)
        }
    }

    /// Issue a token. The record write is `Create` on a fresh random key, so
    /// concurrent registrations are independent; a key collision retries with a
    /// new token rather than overwriting.
    pub async fn register(
        &self,
        req: RegisterRequest,
        peer: Option<IpAddr>,
    ) -> Result<IssuedToken, RegistrationError> {
        let policy = self.policy().await?;
        let now = now_secs();
        if !policy.enabled || !policy.window_open(now) {
            Self::log_rejected(peer, "closed", None);
            return Err(RegistrationError::Closed(
                "self-service registration is closed on this host",
            ));
        }
        // Count every attempt, including a wrong invite: otherwise an invite
        // code could be brute-forced without ever touching the limit.
        if let Some(ip) = peer {
            self.rate_limit(ip, policy.max_per_ip_per_hour)?;
        }
        // Syntax only before the invite check: an invalid, out-of-prefix or
        // reserved name is a 400 whatever the invite, and no bucket probe runs
        // yet — a caller that lacks the invite must not learn whether an owner
        // exists (the existence probe is the oracle this ordering removes).
        let requested =
            Self::requested_namespace(req.namespace.as_deref(), &policy, &self.reserved)?;
        if !policy.invite_matches(req.invite_code.as_deref()) {
            Self::log_rejected(peer, "invite", requested.as_deref());
            return Err(RegistrationError::Closed(
                "self-service registration is closed on this host",
            ));
        }
        let invite_fingerprint = req.invite_code.as_deref().map(|c| {
            let mut fingerprint = sha256_hex(c.trim());
            fingerprint.truncate(16);
            fingerprint
        });

        let (_namespace, token, record) = self
            .issue_namespace_and_token(requested, &policy, now, invite_fingerprint)
            .await?;
        // Prime the writer's cache: the token is usable on this instance
        // immediately, without a store round trip on the first push.
        self.token_cache.insert(
            record.id.clone(),
            Cached {
                value: record.clone(),
                at: Instant::now(),
            },
        );
        tracing::info!(
            principal = %record.principal,
            namespace = %record.namespace,
            expires_at = record.expires_at,
            source_ip = ?peer,
            "self-service registration issued"
        );
        self.audit(AuditEntry {
            version: 1,
            at: now,
            action: "register",
            actor: "self",
            principal: Some(&record.principal),
            namespace: Some(&record.namespace),
            token_id: Some(&record.id),
            result: "ok",
            source_ip: peer.map(|ip| ip.to_string()),
            invite_fingerprint: record.invite_fingerprint.as_deref(),
        })
        .await;
        Ok(IssuedToken { token, record })
    }

    /// A requested namespace after syntax checks only. No store I/O: the
    /// existence probe must stay behind the invite gate (see `register`).
    fn requested_namespace(
        requested: Option<&str>,
        policy: &RegistrationPolicy,
        reserved: &[String],
    ) -> Result<Option<String>, RegistrationError> {
        let Some(ns) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        validate_namespace(ns).map_err(|e| RegistrationError::BadRequest(e.to_string()))?;
        if !policy.namespace_prefix.is_empty() && !ns.starts_with(policy.namespace_prefix.as_str())
        {
            return Err(RegistrationError::BadRequest(format!(
                "namespace must start with {:?}",
                policy.namespace_prefix
            )));
        }
        if reserved.iter().any(|r| r.eq_ignore_ascii_case(ns)) {
            return Err(RegistrationError::BadRequest(
                "namespace is reserved".into(),
            ));
        }
        Ok(Some(ns.to_string()))
    }

    /// Existence probe, atomic reservation and record write, in that order.
    /// A requested name fails loudly when taken; a generated one re-rolls. The
    /// reservation (`Create` on [`NAMESPACE_PREFIX`]) names the token id, so
    /// revoke and expiry free exactly this claim.
    async fn issue_namespace_and_token(
        &self,
        requested: Option<String>,
        policy: &RegistrationPolicy,
        now: u64,
        invite_fingerprint: Option<String>,
    ) -> Result<(String, String, RegistrationRecord), RegistrationError> {
        let expires_at = now.saturating_add(policy.token_ttl_secs);
        for _ in 0..4 {
            let namespace = if let Some(ns) = &requested {
                if self.owner_exists(ns).await? {
                    return Err(RegistrationError::BadRequest(
                        "namespace is already in use; omit namespace for a generated one".into(),
                    ));
                }
                ns.clone()
            } else {
                let mut generated = None;
                for _ in 0..4 {
                    let ns = format!(
                        "{}{}",
                        if policy.namespace_prefix.is_empty() {
                            "agent-"
                        } else {
                            policy.namespace_prefix.as_str()
                        },
                        hex::encode(rand::random::<[u8; 8]>())
                    );
                    validate_namespace(&ns)
                        .map_err(|e| RegistrationError::BadRequest(e.to_string()))?;
                    if !self.owner_exists(&ns).await? {
                        generated = Some(ns);
                        break;
                    }
                }
                generated.ok_or_else(|| {
                    RegistrationError::Internal(
                        "could not allocate an unused generated namespace".into(),
                    )
                })?
            };
            let candidate = format!(
                "{TOKEN_PREFIX}{}",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
            );
            let id = token_id(&candidate);
            if !self
                .reserve_namespace(&namespace, &id, now, expires_at)
                .await?
            {
                if requested.is_some() {
                    return Err(RegistrationError::BadRequest(
                        "namespace is already in use; omit namespace for a generated one".into(),
                    ));
                }
                continue;
            }
            let rec = RegistrationRecord {
                version: 1,
                id: id.clone(),
                principal: namespace.clone(),
                namespace: namespace.clone(),
                created_at: now,
                expires_at,
                invite_fingerprint: invite_fingerprint.clone(),
            };
            let body =
                serde_json::to_vec(&rec).map_err(|e| RegistrationError::Internal(e.to_string()))?;
            match self
                .store
                .put_bytes(&format!("{RECORD_PREFIX}{id}"), body, PutMode::Create)
                .await
            {
                Ok(_) => return Ok((namespace, candidate, rec)),
                // The token id collided with an existing record; free the
                // reservation that names it and roll a fresh one.
                Err(StoreError::PreconditionFailed { .. }) => {
                    self.release_namespace(&namespace, &id).await;
                }
                Err(e) => {
                    self.release_namespace(&namespace, &id).await;
                    return Err(RegistrationError::Store(e));
                }
            }
        }
        Err(RegistrationError::Internal(
            "could not allocate a unique registration token".into(),
        ))
    }

    /// Does this owner already exist — as a live namespace reservation, a
    /// repository namespace, or a registered host principal? One object HEAD,
    /// one prefix probe, one object HEAD; registration only. A corrupt
    /// reservation fails closed (treated as taken).
    async fn owner_exists(&self, namespace: &str) -> Result<bool, RegistrationError> {
        let key = format!("{NAMESPACE_PREFIX}{namespace}");
        if let Some((meta, bytes)) = self.store.get_bytes(&key).await? {
            match serde_json::from_slice::<NamespaceReservation>(&bytes) {
                Ok(res) if res.expires_at > now_secs() => return Ok(true),
                // Expired claim: reclaim it and keep probing.
                Ok(_) => {
                    let _ = self.store.delete(&key, Some(meta.version)).await;
                }
                Err(e) => {
                    tracing::error!(key = %key, error = %e, "namespace reservation is not valid JSON; treating the name as taken");
                    return Ok(true);
                }
            }
        }
        let repo_prefix = format!("repos/{namespace}/");
        let mut keys = self.store.list_keys(&repo_prefix, None);
        if keys.next().await.transpose()?.is_some() {
            return Ok(true);
        }
        Ok(self
            .store
            .exists(&format!("host/principals/{namespace}"))
            .await?)
    }

    /// Claim `namespace` for `token_id`. `false` = someone else holds a live
    /// claim. An expired reservation is reclaimed with a version-guarded
    /// delete, so a crashed registration does not pin the name forever.
    async fn reserve_namespace(
        &self,
        namespace: &str,
        token_id: &str,
        now: u64,
        expires_at: u64,
    ) -> Result<bool, RegistrationError> {
        let key = format!("{NAMESPACE_PREFIX}{namespace}");
        let body = serde_json::to_vec(&NamespaceReservation {
            version: 1,
            namespace: namespace.to_string(),
            token_id: token_id.to_string(),
            created_at: now,
            expires_at,
        })
        .map_err(|e| RegistrationError::Internal(e.to_string()))?;
        match self
            .store
            .put_bytes(&key, body.clone(), PutMode::Create)
            .await
        {
            Ok(_) => Ok(true),
            Err(StoreError::PreconditionFailed { .. }) => {
                let Some((meta, bytes)) = self.store.get_bytes(&key).await? else {
                    // Released between the Create and this GET: retry once.
                    return match self.store.put_bytes(&key, body, PutMode::Create).await {
                        Ok(_) => Ok(true),
                        Err(StoreError::PreconditionFailed { .. }) => Ok(false),
                        Err(e) => Err(RegistrationError::Store(e)),
                    };
                };
                match serde_json::from_slice::<NamespaceReservation>(&bytes) {
                    Ok(old) if old.expires_at <= now => {
                        match self.store.delete(&key, Some(meta.version)).await {
                            Ok(()) | Err(StoreError::NotFound { .. }) => {}
                            Err(StoreError::PreconditionFailed { .. }) => return Ok(false),
                            Err(e) => return Err(RegistrationError::Store(e)),
                        }
                        match self.store.put_bytes(&key, body, PutMode::Create).await {
                            Ok(_) => Ok(true),
                            Err(StoreError::PreconditionFailed { .. }) => Ok(false),
                            Err(e) => Err(RegistrationError::Store(e)),
                        }
                    }
                    Ok(_) => Ok(false),
                    // Fail closed: never overwrite a claim we cannot read.
                    Err(e) => {
                        tracing::error!(key = %key, error = %e, "namespace reservation is corrupt; refusing to claim");
                        Ok(false)
                    }
                }
            }
            Err(e) => Err(RegistrationError::Store(e)),
        }
    }

    /// Best-effort release of a reservation this token owns. A failure is
    /// logged: cleanup's sweep reclaims it once expired.
    async fn release_namespace(&self, namespace: &str, token_id: &str) {
        let key = format!("{NAMESPACE_PREFIX}{namespace}");
        let Ok(Some((meta, bytes))) = self.store.get_bytes(&key).await else {
            return;
        };
        let Ok(res) = serde_json::from_slice::<NamespaceReservation>(&bytes) else {
            return;
        };
        if res.token_id != token_id {
            return;
        }
        if let Err(e) = self.store.delete(&key, Some(meta.version)).await
            && !matches!(e, StoreError::NotFound { .. })
        {
            tracing::warn!(key = %key, error = %e, "could not release namespace reservation");
        }
    }

    /// Revoke by record id (the SHA-256 of the token). Version-guarded delete of
    /// an immutable record; `Ok(None)` = already absent.
    pub async fn revoke(
        &self,
        id: &str,
        actor: &str,
    ) -> Result<Option<RegistrationRecord>, RegistrationError> {
        if !is_token_id(id) {
            return Err(RegistrationError::BadRequest(
                "registration id must be 64 hex characters".into(),
            ));
        }
        // Record keys are lowercase SHA-256; accept either case from the caller.
        let id = &id.to_ascii_lowercase();
        let key = format!("{RECORD_PREFIX}{id}");
        let mut record = None;
        for _ in 0..4 {
            let Some((meta, bytes)) = self.store.get_bytes(&key).await? else {
                self.invalidate_token(id);
                return Ok(None);
            };
            let rec = serde_json::from_slice::<RegistrationRecord>(&bytes)
                .map_err(|e| RegistrationError::Internal(format!("record {id}: {e}")))?;
            match self.store.delete(&key, Some(meta.version)).await {
                Ok(()) => {
                    record = Some(rec);
                    break;
                }
                Err(StoreError::PreconditionFailed { .. }) => {}
                // Conditional delete of an absent object is NotFound: a
                // concurrent revoke won the race and the caller's intent holds.
                Err(StoreError::NotFound { .. }) => {
                    self.invalidate_token(id);
                    return Ok(None);
                }
                Err(e) => return Err(RegistrationError::Store(e)),
            }
        }
        let Some(record) = record else {
            return Err(RegistrationError::Internal(
                "registration record kept changing during revoke".into(),
            ));
        };
        self.invalidate_token(id);
        // Free the namespace for reuse, but only if this token still owns the
        // claim (a later registration may have taken it after expiry).
        self.release_namespace(&record.namespace, &record.id).await;
        tracing::info!(
            id = %id,
            principal = %record.principal,
            actor = %actor,
            "registration revoked"
        );
        self.audit(AuditEntry {
            version: 1,
            at: now_secs(),
            action: "revoke",
            actor,
            principal: Some(&record.principal),
            namespace: Some(&record.namespace),
            token_id: Some(&record.id),
            result: "ok",
            source_ip: None,
            invite_fingerprint: None,
        })
        .await;
        Ok(Some(record))
    }

    /// Every record, newest first. Admin listing is an explicit, rare action —
    /// the auth hot path never lists.
    pub async fn list(&self) -> Result<Vec<RegistrationRecord>, StoreError> {
        let mut out = Vec::new();
        let mut stream = self.store.list_keys(RECORD_PREFIX, None);
        while let Some(item) = stream.next().await {
            let key = item?;
            let Some(id) = key.strip_prefix(RECORD_PREFIX) else {
                continue;
            };
            if !is_token_id(id) {
                continue;
            }
            if let Some((_, bytes)) = self.store.get_bytes(&key).await? {
                match serde_json::from_slice::<RegistrationRecord>(&bytes) {
                    Ok(rec) => out.push(rec),
                    Err(e) => {
                        tracing::warn!(key = %key, error = %e, "skipping malformed registration record");
                    }
                }
            }
        }
        out.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        Ok(out)
    }

    /// Delete every expired record. Admin-only at the HTTP layer; the records
    /// are already rejected by `lookup` once expired, so this only reclaims
    /// space. Returns how many objects were removed.
    pub async fn cleanup_expired(&self, actor: &str) -> Result<usize, StoreError> {
        let now = now_secs();
        let mut removed = 0;
        let mut stream = self.store.list_keys(RECORD_PREFIX, None);
        while let Some(item) = stream.next().await {
            let key = item?;
            let Some(id) = key.strip_prefix(RECORD_PREFIX) else {
                continue;
            };
            if !is_token_id(id) {
                continue;
            }
            let Some((meta, bytes)) = self.store.get_bytes(&key).await? else {
                continue;
            };
            let Ok(rec) = serde_json::from_slice::<RegistrationRecord>(&bytes) else {
                continue;
            };
            if !rec.expired(now) {
                continue;
            }
            match self.store.delete(&key, Some(meta.version)).await {
                Ok(()) | Err(StoreError::NotFound { .. }) => {
                    self.invalidate_token(id);
                    self.release_namespace(&rec.namespace, &rec.id).await;
                    removed += 1;
                }
                Err(StoreError::PreconditionFailed { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        // A claim is reclaimed once expired, or once it has been without its
        // record for longer than the orphan grace. It must never be reclaimed
        // merely because the record is missing *now*: `register` writes the
        // claim and the record in two PUTs, so during that window a live
        // in-flight claim looks exactly like a dead one, and deleting it would
        // let a second registration take the name while the first finishes —
        // two live tokens on one namespace. Expiry equals the record's, so a
        // crashed claim also frees itself on its own.
        let mut ns_stream = self.store.list_keys(NAMESPACE_PREFIX, None);
        while let Some(item) = ns_stream.next().await {
            let key = item?;
            let Some((meta, bytes)) = self.store.get_bytes(&key).await? else {
                continue;
            };
            let Ok(res) = serde_json::from_slice::<NamespaceReservation>(&bytes) else {
                tracing::warn!(key = %key, "skipping malformed namespace reservation");
                continue;
            };
            let orphan_old = res
                .created_at
                .saturating_add(NAMESPACE_ORPHAN_GRACE_SECS)
                <= now
                && !self
                    .store
                    .exists(&format!("{RECORD_PREFIX}{}", res.token_id))
                    .await?;
            if res.expires_at > now && !orphan_old {
                continue;
            }
            match self.store.delete(&key, Some(meta.version)).await {
                Ok(()) | Err(StoreError::NotFound { .. }) => removed += 1,
                Err(StoreError::PreconditionFailed { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        // Time-based audit rotation: the endpoint lists a bounded window and
        // the operator's cleanup reclaims older objects.
        let cutoff = now_millis().saturating_sub(AUDIT_RETENTION_MS);
        let mut audit_stream = self.store.list_keys(AUDIT_PREFIX, None);
        while let Some(item) = audit_stream.next().await {
            let key = item?;
            let Some(name) = key.strip_prefix(AUDIT_PREFIX) else {
                continue;
            };
            let Some((millis, _)) = name.split_once('-') else {
                continue;
            };
            let Ok(at) = millis.parse::<u128>() else {
                continue;
            };
            if at >= cutoff {
                continue;
            }
            match self.store.delete(&key, None).await {
                Ok(()) | Err(StoreError::NotFound { .. }) => removed += 1,
                Err(e) => return Err(e),
            }
        }
        if removed > 0 {
            tracing::info!(removed, actor = %actor, "expired registrations and old audit objects cleaned up");
            self.audit(AuditEntry {
                version: 1,
                at: now,
                action: "cleanup",
                actor,
                principal: None,
                namespace: None,
                token_id: None,
                result: "ok",
                source_ip: None,
                invite_fingerprint: None,
            })
            .await;
        }
        Ok(removed)
    }

    /// Merge `edit` onto the current effective policy and write the bucket
    /// object with a compare-and-swap; a concurrent admin write is retried
    /// against the fresh value, so neither edit is silently lost.
    pub async fn update_policy(
        &self,
        edit: &PolicyEdit,
        actor: &str,
    ) -> Result<Arc<RegistrationPolicy>, RegistrationError> {
        for _ in 0..4 {
            // Read the bytes and the version in ONE GET. Using the cached
            // policy here would overwrite a concurrent edit from another
            // instance with stale content.
            let (mut next, version) = match self.store.get_bytes(POLICY_KEY).await? {
                Some((meta, bytes)) => match serde_json::from_slice::<RegistrationPolicy>(&bytes) {
                    Ok(p) => (p, Some(meta.version)),
                    Err(e) => {
                        return Err(RegistrationError::Internal(format!(
                            "registration policy object is corrupt ({e}); fix or delete it before editing"
                        )));
                    }
                },
                None => (self.bootstrap.clone(), None),
            };
            edit.apply(&mut next)
                .map_err(RegistrationError::BadRequest)?;
            next.validate().map_err(RegistrationError::BadRequest)?;
            let body = serde_json::to_vec(&next)
                .map_err(|e| RegistrationError::Internal(e.to_string()))?;
            let mode = match version {
                Some(v) => PutMode::Update(v),
                None => PutMode::Create,
            };
            match self.store.put_bytes(POLICY_KEY, body, mode).await {
                Ok(_) => {
                    self.invalidate_policy();
                    tracing::info!(
                        actor = %actor,
                        enabled = next.enabled,
                        invite_codes = next.invite_code_hashes.len(),
                        "registration policy updated"
                    );
                    self.audit(AuditEntry {
                        version: 1,
                        at: now_secs(),
                        action: "policy",
                        actor,
                        principal: None,
                        namespace: None,
                        token_id: None,
                        result: "ok",
                        source_ip: None,
                        invite_fingerprint: None,
                    })
                    .await;
                    let next = Arc::new(next);
                    self.policy_cache.insert(
                        (),
                        Cached {
                            value: (next.clone(), "bucket"),
                            at: Instant::now(),
                        },
                    );
                    return Ok(next);
                }
                Err(StoreError::PreconditionFailed { .. }) => {
                    // Another instance wrote first: re-read instead of merging
                    // onto the stale cached copy.
                    self.invalidate_policy();
                }
                Err(e) => return Err(RegistrationError::Store(e)),
            }
        }
        Err(RegistrationError::Internal(
            "registration policy kept changing during update".into(),
        ))
    }

    /// Remove the bucket override; the config bootstrap applies again. The
    /// delete is version-guarded, so a concurrent admin write is not silently
    /// discarded: the caller's reset either removes the observed version or
    /// retries against the new one.
    pub async fn reset_policy(&self, actor: &str) -> Result<(), RegistrationError> {
        let mut removed = false;
        for _ in 0..4 {
            let Some((meta, _)) = self.store.get_bytes(POLICY_KEY).await? else {
                removed = true;
                break;
            };
            match self.store.delete(POLICY_KEY, Some(meta.version)).await {
                Ok(()) | Err(StoreError::NotFound { .. }) => {
                    removed = true;
                    break;
                }
                Err(StoreError::PreconditionFailed { .. }) => {
                    self.invalidate_policy();
                }
                Err(e) => return Err(RegistrationError::Store(e)),
            }
        }
        if !removed {
            return Err(RegistrationError::Internal(
                "registration policy kept changing during reset".into(),
            ));
        }
        self.invalidate_policy();
        tracing::info!(actor = %actor, "registration policy reset to config defaults");
        self.audit(AuditEntry {
            version: 1,
            at: now_secs(),
            action: "policy-reset",
            actor,
            principal: None,
            namespace: None,
            token_id: None,
            result: "ok",
            source_ip: None,
            invite_fingerprint: None,
        })
        .await;
        Ok(())
    }

    fn rate_limit(&self, ip: IpAddr, max: u32) -> Result<(), RegistrationError> {
        // IPv6 has 2^64 addresses per /64 on a single link; keying by the
        // exact address makes the limit trivially bypassable. Aggregate a /64.
        let ip = rate_key(ip);
        let now = Instant::now();
        if self.rate.len() > RATE_SWEEP_AT {
            self.rate
                .retain(|_, w| now.duration_since(w.started) < RATE_WINDOW);
        }
        let mut entry = self.rate.entry(ip).or_insert(RateWindow {
            started: now,
            count: 0,
        });
        if now.duration_since(entry.started) >= RATE_WINDOW {
            entry.started = now;
            entry.count = 0;
        }
        if entry.count >= max {
            let elapsed = now.duration_since(entry.started).as_secs();
            let retry_after = RATE_WINDOW.as_secs().saturating_sub(elapsed).max(1);
            tracing::warn!(%ip, retry_after, "registration rate limit hit");
            return Err(RegistrationError::RateLimited { retry_after });
        }
        entry.count += 1;
        Ok(())
    }

    fn log_rejected(peer: Option<IpAddr>, reason: &str, namespace: Option<&str>) {
        tracing::warn!(source_ip = ?peer, reason, namespace = ?namespace, "registration refused");
    }

    async fn audit(&self, entry: AuditEntry<'_>) {
        let key = format!(
            "{AUDIT_PREFIX}{:013}-{:016x}.json",
            now_millis(),
            rand::random::<u64>()
        );
        let Ok(body) = serde_json::to_vec(&entry) else {
            tracing::error!("audit entry could not be serialized");
            return;
        };
        if let Err(e) = self.store.put_bytes(&key, body, PutMode::Create).await {
            // The action itself already happened; the structured log line stays
            // as the second copy. Never fail a registration over the audit tail.
            tracing::error!(key = %key, error = %e, "audit write failed");
        }
    }
}

/// Rate-limit key: IPv4 as-is, IPv6 aggregated to its /64 prefix (and an
/// IPv4-mapped IPv6 address treated as the IPv4 it carries).
fn rate_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return IpAddr::V4(v4);
            }
            let high = u128::from(v6) & !u128::from(u64::MAX);
            IpAddr::V6(std::net::Ipv6Addr::from(high))
        }
    }
}

fn is_token_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A namespace becomes a repository owner, so it follows `RepoId`'s owner rule:
/// 1..=100 ASCII `[A-Za-z0-9._-]`, not `.`-leading, not `..`.
fn validate_namespace(ns: &str) -> Result<(), &'static str> {
    if ns.is_empty() || ns.len() > 100 {
        return Err("namespace must be 1..=100 characters");
    }
    if ns == ".." || ns.starts_with('.') {
        return Err("namespace may not start with '.'");
    }
    if !ns
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
    {
        return Err("namespace must be ASCII [A-Za-z0-9._-]");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use walgit_store::memory::MemoryStore;

    fn service(reg: walgit_config::RegistrationConfig) -> RegistrationService {
        let mut cfg = walgit_config::Config::default();
        cfg.server.auth.registration = reg;
        RegistrationService::new(MemoryStore::shared(), &cfg)
    }

    /// The live record a lookup returned, if it was a positive answer.
    fn live_record(lookup: TokenLookup) -> Option<RegistrationRecord> {
        match lookup {
            TokenLookup::Found(record) => Some(record),
            TokenLookup::Unknown | TokenLookup::Suppressed => None,
        }
    }

    fn enabled() -> walgit_config::RegistrationConfig {
        walgit_config::RegistrationConfig {
            enabled: true,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn issues_a_token_that_looks_up_and_expires() {
        let svc = service(enabled());
        let issued = svc
            .register(RegisterRequest::default(), None)
            .await
            .expect("register");
        assert!(issued.token.starts_with(TOKEN_PREFIX));
        assert!(issued.record.namespace.starts_with("agent-"));
        let found = live_record(svc.lookup(&issued.token).await.unwrap()).expect("found");
        assert_eq!(found.principal, issued.record.principal);
        // The stored object key is the token hash, never the token.
        assert!(
            svc.store
                .exists(&format!("{RECORD_PREFIX}{}", token_id(&issued.token)))
                .await
                .unwrap()
        );
        // An expired record is rejected even when its cache entry is fresh.
        let mut expired = issued.record.clone();
        expired.expires_at = now_secs().saturating_sub(1);
        svc.token_cache.insert(
            expired.id.clone(),
            Cached {
                value: expired,
                at: Instant::now(),
            },
        );
        assert!(live_record(svc.lookup(&issued.token).await.unwrap()).is_none());
    }

    #[tokio::test]
    async fn disabled_and_bad_invites_are_the_same_refusal() {
        let svc = service(walgit_config::RegistrationConfig::default());
        assert!(matches!(
            svc.register(RegisterRequest::default(), None).await,
            Err(RegistrationError::Closed(_))
        ));
        let svc = service(walgit_config::RegistrationConfig {
            invite_codes: vec!["open-sesame".into()],
            ..enabled()
        });
        assert!(matches!(
            svc.register(RegisterRequest::default(), None).await,
            Err(RegistrationError::Closed(_))
        ));
        assert!(matches!(
            svc.register(
                RegisterRequest {
                    invite_code: Some("wrong".into()),
                    namespace: None,
                },
                None,
            )
            .await,
            Err(RegistrationError::Closed(_))
        ));
        let ok = svc
            .register(
                RegisterRequest {
                    invite_code: Some("open-sesame".into()),
                    namespace: None,
                },
                None,
            )
            .await
            .expect("right invite");
        assert!(ok.record.invite_fingerprint.is_some());
    }

    #[tokio::test]
    async fn namespace_prefix_and_reserved_names_hold() {
        let svc = service(enabled());
        assert!(matches!(
            svc.register(
                RegisterRequest {
                    namespace: Some("other-org".into()),
                    ..Default::default()
                },
                None,
            )
            .await,
            Err(RegistrationError::BadRequest(_))
        ));
        assert!(
            svc.register(
                RegisterRequest {
                    namespace: Some("agent-root".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .is_ok()
        );
        // A prefix-only public namespace still cannot be a static principal.
        let mut cfg = walgit_config::Config::default();
        cfg.server.auth.registration = enabled();
        cfg.server.auth.tokens = vec![walgit_config::StaticToken {
            principal: "agent-fixed".into(),
            token: "x".into(),
            token_env: None,
            write: true,
            admin: false,
        }];
        let svc = RegistrationService::new(MemoryStore::shared(), &cfg);
        assert!(matches!(
            svc.register(
                RegisterRequest {
                    namespace: Some("agent-fixed".into()),
                    ..Default::default()
                },
                None,
            )
            .await,
            Err(RegistrationError::BadRequest(_))
        ));
    }

    #[tokio::test]
    async fn a_requested_namespace_cannot_take_over_an_existing_owner() {
        let svc = service(enabled());
        svc.store
            .put_bytes("repos/victim/app/manifest.pb", "m", PutMode::Create)
            .await
            .unwrap();
        let err = svc
            .register(
                RegisterRequest {
                    namespace: Some("victim".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RegistrationError::BadRequest(_)), "{err:?}");

        let svc = service(enabled());
        svc.store
            .put_bytes("host/principals/alice", "{}", PutMode::Create)
            .await
            .unwrap();
        let err = svc
            .register(
                RegisterRequest {
                    namespace: Some("alice".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RegistrationError::BadRequest(_)), "{err:?}");

        // A fresh name is still claimable, and an omitted namespace still
        // generates a random one.
        assert!(
            svc.register(
                RegisterRequest {
                    namespace: Some("agent-fresh".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .is_ok()
        );
        assert!(svc.register(RegisterRequest::default(), None).await.is_ok());
    }

    #[tokio::test]
    async fn a_live_registration_reserves_its_namespace() {
        let svc = service(enabled());
        let first = svc
            .register(
                RegisterRequest {
                    namespace: Some("agent-dup".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap();
        // No repository and no principal exist yet: the reservation alone
        // refuses the second caller (the pre-reservation takeover race).
        let err = svc
            .register(
                RegisterRequest {
                    namespace: Some("agent-dup".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RegistrationError::BadRequest(_)), "{err:?}");

        let key = format!("{NAMESPACE_PREFIX}agent-dup");
        let (_, bytes) = svc
            .store
            .get_bytes(&key)
            .await
            .unwrap()
            .expect("reservation exists");
        let res: NamespaceReservation = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(res.token_id, token_id(&first.token));

        // Revoking frees the name for the next registration.
        svc.revoke(&first.record.id, "admin").await.unwrap();
        assert!(svc.store.get_bytes(&key).await.unwrap().is_none());
        svc.register(
            RegisterRequest {
                namespace: Some("agent-dup".into()),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn an_expired_reservation_is_reclaimed() {
        let svc = service(enabled());
        let stale = NamespaceReservation {
            version: 1,
            namespace: "agent-stale".into(),
            token_id: "0".repeat(64),
            created_at: 0,
            expires_at: 1,
        };
        svc.store
            .put_bytes(
                &format!("{NAMESPACE_PREFIX}agent-stale"),
                serde_json::to_vec(&stale).unwrap(),
                PutMode::Create,
            )
            .await
            .unwrap();
        // A dead claim must not pin the name: the probe reclaims it.
        svc.register(
            RegisterRequest {
                namespace: Some("agent-stale".into()),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_corrupt_reservation_fails_closed() {
        let svc = service(enabled());
        svc.store
            .put_bytes(
                &format!("{NAMESPACE_PREFIX}agent-broken"),
                "not json",
                PutMode::Create,
            )
            .await
            .unwrap();
        let err = svc
            .register(
                RegisterRequest {
                    namespace: Some("agent-broken".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RegistrationError::BadRequest(_)), "{err:?}");
    }

    #[tokio::test]
    async fn the_owner_probe_runs_only_after_the_invite() {
        // A caller without the invite must learn nothing about the bucket: a
        // taken name and a free name are the same Closed refusal.
        let mut reg = enabled();
        reg.invite_codes = vec!["letmein".into()];
        let svc = service(reg);
        svc.store
            .put_bytes("repos/agent-taken/app/manifest.pb", "m", PutMode::Create)
            .await
            .unwrap();
        for ns in ["agent-taken", "agent-free"] {
            let err = svc
                .register(
                    RegisterRequest {
                        namespace: Some(ns.into()),
                        invite_code: None,
                    },
                    None,
                )
                .await
                .unwrap_err();
            assert!(matches!(err, RegistrationError::Closed(_)), "{ns}: {err:?}");
        }
    }

    #[tokio::test]
    async fn trusted_forwarders_are_reserved_namespaces() {
        let mut cfg = walgit_config::Config::default();
        cfg.server.auth.registration = enabled();
        cfg.server.auth.trusted_forwarders = vec!["Front".into()];
        let svc = RegistrationService::new(MemoryStore::shared(), &cfg);
        let err = svc
            .register(
                RegisterRequest {
                    namespace: Some("front".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RegistrationError::BadRequest(_)), "{err:?}");
    }

    #[tokio::test]
    async fn ipv6_rate_limit_aggregates_a_64() {
        let svc = service(enabled());
        let a: IpAddr = "2001:db8::1".parse().unwrap();
        let b: IpAddr = "2001:db8::2".parse().unwrap();
        assert!(svc.rate_limit(a, 1).is_ok());
        assert!(matches!(
            svc.rate_limit(b, 1),
            Err(RegistrationError::RateLimited { .. })
        ));
        // A different /64 is a different bucket.
        let c: IpAddr = "2001:db8:0:1::1".parse().unwrap();
        assert!(svc.rate_limit(c, 1).is_ok());
    }

    #[tokio::test]
    async fn invalid_namespace_is_not_an_invite_oracle() {
        let cfg = walgit_config::RegistrationConfig {
            invite_codes: vec!["right".into()],
            ..enabled()
        };
        let svc = service(cfg);
        for code in [None, Some("wrong"), Some("right")] {
            let err = svc
                .register(
                    RegisterRequest {
                        invite_code: code.map(str::to_string),
                        namespace: Some("not/valid".into()),
                    },
                    None,
                )
                .await
                .unwrap_err();
            assert!(
                matches!(err, RegistrationError::BadRequest(_)),
                "code {code:?} leaked the gate: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn revoke_is_immediate_on_this_instance_and_guarded() {
        let svc = service(enabled());
        let issued = svc
            .register(RegisterRequest::default(), None)
            .await
            .unwrap();
        assert!(live_record(svc.lookup(&issued.token).await.unwrap()).is_some());
        let revoked = svc.revoke(&issued.record.id, "admin").await.unwrap();
        assert_eq!(revoked.unwrap().principal, issued.record.principal);
        assert!(live_record(svc.lookup(&issued.token).await.unwrap()).is_none());
        // A second revoke is a clean "already gone", not an error.
        assert!(
            svc.revoke(&issued.record.id, "admin")
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            svc.revoke("not-a-hash", "admin").await,
            Err(RegistrationError::BadRequest(_))
        ));
    }

    #[tokio::test]
    async fn policy_writes_are_validated_and_reset_to_bootstrap() {
        let svc = service(walgit_config::RegistrationConfig::default());
        assert!(matches!(
            svc.update_policy(
                &PolicyEdit {
                    enabled: Some(true),
                    cache_ttl_secs: Some(9999),
                    ..Default::default()
                },
                "admin",
            )
            .await,
            Err(RegistrationError::BadRequest(_))
        ));
        let p = svc
            .update_policy(
                &PolicyEdit {
                    enabled: Some(true),
                    invite_codes: Some(vec!["code".into()]),
                    token_ttl_secs: Some(3600),
                    ..Default::default()
                },
                "admin",
            )
            .await
            .expect("policy");
        assert!(p.enabled && p.invite_required());
        // A fresh service sees the bucket policy.
        let mut cfg = walgit_config::Config::default();
        cfg.server.auth.registration = walgit_config::RegistrationConfig::default();
        let other = RegistrationService::new(svc.store.clone(), &cfg);
        assert!(other.policy().await.unwrap().enabled);
        svc.reset_policy("admin").await.unwrap();
        let other = RegistrationService::new(svc.store.clone(), &cfg);
        assert!(!other.policy().await.unwrap().enabled);
    }

    #[tokio::test]
    async fn two_instances_do_not_lose_each_others_policy_edits() {
        let s1 = service(walgit_config::RegistrationConfig::default());
        let s2 = RegistrationService::new(s1.store.clone(), &{
            let mut cfg = walgit_config::Config::default();
            cfg.server.auth.registration = walgit_config::RegistrationConfig::default();
            cfg
        });
        // s2 primes its policy cache from the (disabled) bootstrap.
        assert!(!s2.policy().await.unwrap().enabled);
        s1.update_policy(
            &PolicyEdit {
                enabled: Some(true),
                ..Default::default()
            },
            "a",
        )
        .await
        .unwrap();
        // s2's cached policy is stale; the CAS read must still see s1's write.
        s2.update_policy(
            &PolicyEdit {
                token_ttl_secs: Some(7200),
                ..Default::default()
            },
            "b",
        )
        .await
        .unwrap();
        let (_, bytes) = s1.store.get_bytes(POLICY_KEY).await.unwrap().unwrap();
        let policy: RegistrationPolicy = serde_json::from_slice(&bytes).unwrap();
        assert!(policy.enabled, "s2's edit dropped s1's enable");
        assert_eq!(policy.token_ttl_secs, 7200);
    }

    #[tokio::test]
    async fn a_corrupt_policy_fails_closed() {
        let svc = service(enabled());
        let issued = svc
            .register(RegisterRequest::default(), None)
            .await
            .unwrap();
        svc.store
            .put_bytes(POLICY_KEY, "{not json", PutMode::Overwrite)
            .await
            .unwrap();
        // An external write is observed when the policy cache expires; the
        // test skips the wait.
        svc.invalidate_policy();
        let (policy, source) = svc.policy_with_source().await.unwrap();
        assert!(!policy.enabled, "corrupt policy must disable registration");
        assert_eq!(source, "bucket(corrupt)");
        assert!(live_record(svc.lookup(&issued.token).await.unwrap()).is_none());
    }

    #[tokio::test]
    async fn cleanup_never_deletes_a_live_claim_without_its_record() {
        // The in-flight window between `reserve_namespace` and the record PUT
        // looks exactly like an orphan. Cleanup must not delete it: a second
        // registration would then take the name while the first is finishing.
        let svc = service(enabled());
        let live = NamespaceReservation {
            version: 1,
            namespace: "agent-inflight".into(),
            token_id: "1".repeat(64),
            created_at: now_secs(),
            expires_at: now_secs() + 600,
        };
        let key = format!("{NAMESPACE_PREFIX}agent-inflight");
        svc.store
            .put_bytes(&key, serde_json::to_vec(&live).unwrap(), PutMode::Create)
            .await
            .unwrap();
        assert_eq!(svc.cleanup_expired("admin").await.unwrap(), 0);
        assert!(svc.store.exists(&key).await.unwrap());
        let err = svc
            .register(
                RegisterRequest {
                    namespace: Some("agent-inflight".into()),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RegistrationError::BadRequest(_)), "{err:?}");

        // A claim with no record is not deleted while it is young.
        // (The in-flight window is seconds; this claim is minutes old.)

        // Expiry is the only reclaim path for a young claim: then it frees.
        let mut expired = live.clone();
        expired.expires_at = now_secs().saturating_sub(1);
        svc.store
            .put_bytes(&key, serde_json::to_vec(&expired).unwrap(), PutMode::Overwrite)
            .await
            .unwrap();
        assert!(svc.cleanup_expired("admin").await.unwrap() >= 1);
        svc.register(
            RegisterRequest {
                namespace: Some("agent-inflight".into()),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();

        // A claim older than the orphan grace with no record is a crash
        // leftover, not an in-flight registration: reclaim it.
        let mut stale_orphan = live.clone();
        stale_orphan.created_at = now_secs().saturating_sub(NAMESPACE_ORPHAN_GRACE_SECS + 1);
        stale_orphan.expires_at = now_secs() + 600;
        svc.store
            .put_bytes(
                &key,
                serde_json::to_vec(&stale_orphan).unwrap(),
                PutMode::Overwrite,
            )
            .await
            .unwrap();
        assert!(svc.cleanup_expired("admin").await.unwrap() >= 1);
        assert!(!svc.store.exists(&key).await.unwrap());
    }

    #[tokio::test]
    async fn a_parseable_but_invalid_policy_fails_closed() {
        // Syntactically fine, out of range: an older writer or a hand edit must
        // not be trusted just because it deserializes.
        let svc = service(walgit_config::RegistrationConfig::default());
        let bad = RegistrationPolicy {
            enabled: true,
            cache_ttl_secs: 0,
            ..Default::default()
        };
        svc.store
            .put_bytes(
                POLICY_KEY,
                serde_json::to_vec(&bad).unwrap(),
                PutMode::Create,
            )
            .await
            .unwrap();
        let (policy, source) = svc.policy_with_source().await.unwrap();
        assert_eq!(source, "bucket(corrupt)");
        assert!(!policy.enabled);
    }

    #[tokio::test]
    async fn empty_invite_codes_are_rejected_at_runtime() {
        let svc = service(enabled());
        for bad in [vec![String::new()], vec!["   ".to_string()]] {
            let err = svc
                .update_policy(
                    &PolicyEdit {
                        invite_codes: Some(bad),
                        ..Default::default()
                    },
                    "admin",
                )
                .await
                .unwrap_err();
            assert!(matches!(err, RegistrationError::BadRequest(_)), "{err:?}");
        }
        let policy = RegistrationPolicy {
            invite_code_hashes: vec![sha256_hex("")],
            ..Default::default()
        };
        assert!(policy.validate().is_err());
    }

    #[tokio::test]
    async fn uncached_token_lookups_are_budgeted() {
        let mut svc = service(enabled());
        svc.lookup_max = 2;
        let t = 1_000_000_u64;
        svc.lookup_window.store(t, Ordering::Relaxed);
        svc.lookup_count.store(0, Ordering::Relaxed);
        assert!(svc.allow_lookup(t));
        assert!(svc.allow_lookup(t));
        assert!(!svc.allow_lookup(t));
        assert!(svc.allow_lookup(t + 1), "a new second resets the budget");

        // The lookup path must not issue a bucket GET once the budget is gone.
        let mut svc = service(enabled());
        svc.lookup_max = 1;
        let now = now_secs();
        svc.lookup_window.store(now, Ordering::Relaxed);
        svc.lookup_count.store(0, Ordering::Relaxed);
        let first = svc
            .lookup("wgr_firstRandomTokenForTheBudgetTest")
            .await
            .unwrap();
        assert!(
            matches!(first, TokenLookup::Unknown),
            "an unknown token is Unknown, not Suppressed"
        );
        // The negative answer is cached in its own cache, never in the
        // live-token cache (a flood must not evict real records).
        assert!(
            svc.token_cache
                .get(&token_id("wgr_firstRandomTokenForTheBudgetTest"))
                .is_none()
        );
        assert!(
            svc.negative_cache
                .get(&token_id("wgr_firstRandomTokenForTheBudgetTest"))
                .is_some()
        );
        let second = svc
            .lookup("wgr_secondRandomTokenForTheBudgetTest")
            .await
            .unwrap();
        assert!(
            matches!(second, TokenLookup::Suppressed),
            "a spent budget must be distinguishable from an unknown token (503, not 401)"
        );
        assert_eq!(
            svc.store_lookups.load(Ordering::Relaxed),
            1,
            "the second uncached lookup must be suppressed without a bucket GET"
        );
    }

    #[tokio::test]
    async fn cleanup_removes_only_expired_records() {
        let svc = service(enabled());
        let live = svc
            .register(RegisterRequest::default(), None)
            .await
            .unwrap();
        let doomed = svc
            .register(RegisterRequest::default(), None)
            .await
            .unwrap();
        let mut rec = doomed.record.clone();
        rec.expires_at = now_secs().saturating_sub(1);
        svc.store
            .put_bytes(
                &format!("{RECORD_PREFIX}{}", rec.id),
                serde_json::to_vec(&rec).unwrap(),
                PutMode::Overwrite,
            )
            .await
            .unwrap();
        // Audit objects older than the retention window are reclaimed too;
        // recent ones (and the live token) stay.
        svc.store
            .put_bytes(
                &format!("{AUDIT_PREFIX}1-0000000000000000.json"),
                "{}",
                PutMode::Create,
            )
            .await
            .unwrap();
        // One timestamp for creation and assertion: a millisecond tick between
        // them would make the test assert on a different key.
        let now_ms = now_millis();
        svc.store
            .put_bytes(
                &format!("{AUDIT_PREFIX}{now_ms}-0000000000000001.json"),
                "{}",
                PutMode::Create,
            )
            .await
            .unwrap();
        assert_eq!(svc.cleanup_expired("admin").await.unwrap(), 2);
        assert!(live_record(svc.lookup(&live.token).await.unwrap()).is_some());
        assert!(
            !svc.store
                .exists(&format!("{AUDIT_PREFIX}1-0000000000000000.json"))
                .await
                .unwrap(),
            "an old audit object survived cleanup"
        );
        assert!(
            svc.store
                .exists(&format!("{AUDIT_PREFIX}{now_ms}-0000000000000001.json"))
                .await
                .unwrap(),
            "a recent audit object was deleted"
        );
    }
}
