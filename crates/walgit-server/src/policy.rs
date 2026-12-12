//! Per-repo push policy. Language: `docs/POLICY.md`.
//!
//! Stored at `repos/<owner>/<repo>/policy.json` (not on the WAL). Missing file
//! = empty rules = allow-all. Receive-pack evaluates after ingest so
//! force-push can use `merge-base --is-ancestor`.

use std::collections::{HashMap, HashSet};

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use walgit_git::RepoId;
use walgit_proto::keys;
use walgit_proto::v1::{RefTransaction, RefUpdate};
use walgit_store::{DynStore, GetOptions, PutBody, PutMode, StoreError};

// ---------------------------------------------------------------------------
// Document
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoPolicy {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// Ignored. Operators write novels.
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
}

fn default_version() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    #[serde(default)]
    #[serde(rename = "match")]
    pub match_: Match,
    pub effect: Effect,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Match {
    #[serde(default)]
    pub refs: Vec<String>,
    #[serde(default)]
    pub principals: Vec<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
}

/// Tagged union: exactly one key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    #[serde(default)]
    pub protect: Option<ProtectEffect>,
    #[serde(default)]
    pub history: Option<HistoryEffect>,
    #[serde(default)]
    pub size: Option<SizeEffect>,
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtectEffect {
    /// Absent = all four ops. `null` / `[]` = parse error.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_restricts"
    )]
    pub restricts: Option<Vec<Restrict>>,
    #[serde(default)]
    pub bypass: Vec<String>,
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Restrict {
    Create,
    Update,
    Delete,
    ForcePush,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryEffect {
    #[serde(default)]
    pub allowed_forwards: Option<u64>,
    #[serde(default)]
    pub allow_unrelated: Option<bool>,
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeEffect {
    #[serde(default)]
    pub blob_bytes: Option<u64>,
    #[serde(default)]
    pub push_bytes: Option<u64>,
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
}

fn deserialize_restricts<'de, D>(d: D) -> Result<Option<Vec<Restrict>>, D::Error>
where
    D: Deserializer<'de>,
{
    let v: Option<Vec<Restrict>> = Option::deserialize(d)?;
    match v {
        None => Err(de::Error::custom(
            "restricts: null is a parse error (omit the key for all four ops)",
        )),
        Some(list) if list.is_empty() => Err(de::Error::custom(
            "restricts: [] is a parse error (omit the key for all four ops)",
        )),
        Some(list) => Ok(Some(list)),
    }
}

impl RepoPolicy {
    pub fn empty() -> Self {
        Self {
            version: 1,
            groups: Vec::new(),
            rules: Vec::new(),
            comment: None,
        }
    }

    pub fn has_protect(&self) -> bool {
        self.rules.iter().any(|r| r.effect.protect.is_some())
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!("unsupported policy version {}", self.version));
        }
        let mut group_names = HashSet::new();
        for g in &self.groups {
            if !valid_name(&g.name) {
                return Err(format!("groups: bad name {:?}", g.name));
            }
            if !group_names.insert(&g.name) {
                return Err(format!("groups: duplicate name {:?}", g.name));
            }
            check_actor_specs(&format!("group {:?}", g.name), &g.members, false)?;
        }
        let mut rule_names = HashSet::new();
        for r in &self.rules {
            if !valid_name(&r.name) {
                return Err(format!("rules: bad name {:?}", r.name));
            }
            if !rule_names.insert(&r.name) {
                return Err(format!("rules: duplicate name {:?}", r.name));
            }
            let label = format!("rule {:?}", r.name);
            check_actor_specs(&label, &r.match_.principals, false)?;
            if let Some(protect) = &r.effect.protect {
                check_actor_specs(&label, &protect.bypass, true)?;
                if protect.bypass.iter().any(|b| b == "{principal}")
                    && !r
                        .match_
                        .refs
                        .iter()
                        .any(|p| !p.starts_with('^') && p.contains("{principal}"))
                {
                    return Err(format!(
                        "rule {:?}: bypass [\"{{principal}}\"] needs a {{principal}} capture in match.refs, otherwise nobody can be exempted",
                        r.name
                    ));
                }
            }
            check_ref_placeholders(
                &label,
                &r.match_.refs,
                &r.match_.paths,
                r.effect.protect.is_some(),
            )?;
            let n = u8::from(r.effect.protect.is_some())
                + u8::from(r.effect.history.is_some())
                + u8::from(r.effect.size.is_some());
            if n != 1 {
                return Err(format!(
                    "rule {:?}: effect must have exactly one of protect, history, size",
                    r.name
                ));
            }
            if let Some(m) = &r.mode
                && m != "enforce"
                && m != "audit"
            {
                return Err(format!("rule {:?}: mode must be enforce|audit", r.name));
            }
            // ^ exclusions forbidden on first-match (union-like) families.
            if r.effect.history.is_some() || r.effect.size.is_some() {
                for pats in [&r.match_.refs, &r.match_.principals, &r.match_.paths] {
                    if pats.iter().any(|p| p.starts_with('^')) {
                        return Err(format!(
                            "rule {:?}: ^ exclusions are illegal on history/size (first-match)",
                            r.name
                        ));
                    }
                }
            }
        }
        check_overlap_bypass(self)?;
        Ok(())
    }
}

fn valid_name(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=63).contains(&b.len())
        && b.first().is_some_and(u8::is_ascii_lowercase)
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn has_braces(s: &str) -> bool {
    s.contains('{') || s.contains('}')
}

/// Actor specs are exact principals, `group:<name>` rosters, or `@tags`.
/// Two spellings can never match and would silently disable a rule, so they
/// are load errors: an `@tag` (this host has no tag source) and a
/// `{principal}` placeholder outside `protect.bypass`'s whole-entry form.
fn check_actor_specs(
    label: &str,
    specs: &[String],
    allow_principal_entry: bool,
) -> Result<(), String> {
    for spec in specs {
        // The evaluator strips exactly one leading `^` and never trims, so a
        // raw spec that needs more normalization is one it can never match.
        // Worse, `"^^alice"` is evaluated as an exclusion of the literal
        // `"^alice"`: a pure-exclusion list then matches everyone and exempts
        // the whole world from the protect rule.
        if spec != spec.trim() {
            return Err(format!(
                "{label}: actor spec {spec:?} has leading/trailing whitespace"
            ));
        }
        let body = spec.strip_prefix('^').unwrap_or(spec);
        if body != body.trim() {
            return Err(format!(
                "{label}: actor spec {spec:?} has whitespace after the exclusion marker"
            ));
        }
        if body.is_empty() {
            return Err(format!("{label}: empty actor spec {spec:?}"));
        }
        if body.starts_with('^') {
            return Err(format!(
                "{label}: actor spec {spec:?} has more than one leading ^"
            ));
        }
        if body.starts_with('@') {
            return Err(format!(
                "{label}: tag actor {spec:?} is not supported (no tag source is configured on this host)"
            ));
        }
        // Actor specs are exact names or rosters, never globs: `*`/`?` are
        // compared literally and would silently never match.
        if body.contains('*') || body.contains('?') {
            return Err(format!(
                "{label}: actor spec {spec:?} contains glob metacharacters; actor specs are exact"
            ));
        }
        if has_braces(body) && !(allow_principal_entry && spec == "{principal}") {
            return Err(format!(
                "{label}: {{principal}} is not honoured here ({spec:?}); it is only a whole entry of protect.bypass"
            ));
        }
    }
    Ok(())
}

/// Characters (and component shapes) Git forbids in a ref name. A literal
/// `{principal}` prefix containing one could never match a real ref.
fn impossible_ref_prefix(prefix: &str) -> bool {
    prefix.chars().any(|c| {
        c.is_control() || matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) || prefix.contains("..")
        || prefix.contains("@{")
        || prefix
            .split('/')
            // Byte comparison: git's `.lock` rule is case-sensitive, and the
            // lint for file-extension comparisons does not apply.
            .any(|seg| seg.ends_with('.') || seg.as_bytes().ends_with(b".lock"))
}

/// `{principal}` is a capture segment honoured only in an inclusion pattern of
/// `match.refs` on a `protect` rule, as one whole segment, and only with a
/// literal prefix: the prefix is matched with `strip_prefix`, so a glob there
/// (`refs/agent-*/{principal}/**`) could never match. Everywhere else the
/// placeholder is a silent no-op and is refused at load.
fn check_ref_placeholders(
    label: &str,
    refs: &[String],
    paths: &[String],
    allow_ref_capture: bool,
) -> Result<(), String> {
    for p in refs {
        let exclusion = p.starts_with('^');
        let body = p.strip_prefix('^').unwrap_or(p);
        let count = body.matches("{principal}").count();
        if count == 0 {
            if has_braces(body) {
                return Err(format!(
                    "{label}: unknown placeholder in ref pattern {p:?} (expected {{principal}})"
                ));
            }
            continue;
        }
        if exclusion {
            return Err(format!(
                "{label}: {{principal}} is not honoured in a ^ exclusion ({p:?})"
            ));
        }
        if !allow_ref_capture {
            return Err(format!(
                "{label}: {{principal}} in a ref pattern is honoured only on protect rules ({p:?})"
            ));
        }
        if count > 1 {
            return Err(format!(
                "{label}: at most one {{principal}} placeholder per pattern"
            ));
        }
        let Some((prefix, suffix)) = body.split_once("{principal}") else {
            continue;
        };
        if has_braces(prefix) || has_braces(suffix) {
            return Err(format!(
                "{label}: unknown placeholder beside {{principal}} in {p:?}"
            ));
        }
        if (!prefix.is_empty() && !prefix.ends_with('/'))
            || (!suffix.is_empty() && !suffix.starts_with('/'))
        {
            return Err(format!(
                "{label}: {{principal}} must be a whole ref segment (…/{{principal}}/…)"
            ));
        }
        if prefix.contains('*') || prefix.contains('?') {
            return Err(format!(
                "{label}: the literal prefix before {{principal}} must not contain globs ({p:?})"
            ));
        }
        if impossible_ref_prefix(prefix) {
            return Err(format!(
                "{label}: the literal prefix before {{principal}} contains characters no ref name can contain ({p:?})"
            ));
        }
    }
    for p in paths {
        let bare = p.strip_prefix('^').unwrap_or(p);
        if has_braces(bare) {
            return Err(format!(
                "{label}: {{principal}} is not honoured in match.paths ({p:?})"
            ));
        }
    }
    Ok(())
}

/// Two overlapping protect rules with non-empty, disjoint bypass lists cannot
/// both be satisfied. AND would lock out the intended bot.
fn check_overlap_bypass(p: &RepoPolicy) -> Result<(), String> {
    let protect: Vec<&Rule> = p
        .rules
        .iter()
        .filter(|r| r.effect.protect.is_some())
        .collect();
    for (i, a) in protect.iter().enumerate() {
        for b in protect.iter().skip(i + 1) {
            let (Some(pa), Some(pb)) = (a.effect.protect.as_ref(), b.effect.protect.as_ref())
            else {
                continue; // both were filtered as Some above; unreachable
            };
            if !ref_patterns_may_overlap(&a.match_.refs, &b.match_.refs) {
                continue;
            }
            let ra = restrict_set(pa);
            let rb = restrict_set(pb);
            if ra.is_disjoint(&rb) {
                continue;
            }
            let ba = &pa.bypass;
            let bb = &pb.bypass;
            if ba.is_empty() || bb.is_empty() {
                continue;
            }
            let set_a: HashSet<&str> = ba.iter().map(std::string::String::as_str).collect();
            let set_b: HashSet<&str> = bb.iter().map(std::string::String::as_str).collect();
            if set_a.is_disjoint(&set_b) {
                return Err(format!(
                    "protect rules {:?} and {:?} overlap with disjoint bypass lists",
                    a.name, b.name
                ));
            }
        }
    }
    Ok(())
}

fn restrict_set(p: &ProtectEffect) -> HashSet<Restrict> {
    match &p.restricts {
        None => HashSet::from([
            Restrict::Create,
            Restrict::Update,
            Restrict::Delete,
            Restrict::ForcePush,
        ]),
        Some(v) => v.iter().copied().collect(),
    }
}

/// Conservative: empty (match-all) overlaps everything; otherwise any pair of
/// non-exclusion patterns that share a prefix might overlap.
fn ref_patterns_may_overlap(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return true;
    }
    let inc = |pats: &[String]| {
        pats.iter()
            .filter(|p| !p.starts_with('^'))
            .cloned()
            .collect::<Vec<_>>()
    };
    let ia = inc(a);
    let ib = inc(b);
    if ia.is_empty() || ib.is_empty() {
        return true;
    }
    for x in &ia {
        for y in &ib {
            if glob_may_overlap(x, y) {
                return true;
            }
        }
    }
    false
}

fn glob_may_overlap(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    // Either pattern matches the other's literal stem, or either is a ** catch.
    glob_match(a, b.trim_end_matches('*').trim_end_matches('/'))
        || glob_match(b, a.trim_end_matches('*').trim_end_matches('/'))
        || a.contains("**")
        || b.contains("**")
}

// ---------------------------------------------------------------------------
// Globs
// ---------------------------------------------------------------------------

/// Doublestar: `*` / `?` stop at `/`; `**` crosses. `HEAD` is exact.
pub fn glob_match(pat: &str, text: &str) -> bool {
    if pat == "HEAD" {
        return text == "HEAD";
    }
    glob_bytes(pat.as_bytes(), text.as_bytes())
}

fn glob_bytes(pat: &[u8], text: &[u8]) -> bool {
    // Bounds note: every `.get` below sits behind the pi/ti guards of the
    // original index arithmetic (pi < pat.len() at the loop head, ti ≤
    // text.len() by the increments), so the unwrap_or_default fallbacks are
    // unreachable — they only exist to keep the slice accesses lint-clean.
    let mut pi = 0;
    let mut ti = 0;
    while let Some(pc) = pat.get(pi).copied() {
        if pc == b'*' && pat.get(pi + 1) == Some(&b'*') {
            // `**/` matches zero or more WHOLE path segments: the remainder may
            // start here or just after a `/`, never mid-segment. (Resuming at
            // every byte made `a/**/b` match `a/xb`, which also made a
            // `^a/**/b` exclusion over-exclude.)
            let after = pat.get(pi + 2..).unwrap_or_default(); // pi+2 ≤ pat.len(): pi+1 was checked
            if let Some(rest) = after.strip_prefix(&b"/"[..]) {
                if rest.is_empty() || glob_bytes(rest, text.get(ti..).unwrap_or_default()) {
                    return true;
                }
                let mut i = ti;
                while let Some(off) = text
                    .get(i..)
                    .and_then(|tail| tail.iter().position(|&b| b == b'/'))
                {
                    i += off + 1;
                    if glob_bytes(rest, text.get(i..).unwrap_or_default()) {
                        return true;
                    }
                }
                return false;
            }
            if after.is_empty() {
                return true;
            }
            // `**` not followed by `/` still crosses segments: try every offset.
            let mut i = ti;
            loop {
                if glob_bytes(after, text.get(i..).unwrap_or_default()) {
                    return true;
                }
                if i >= text.len() {
                    return false;
                }
                i += 1;
            }
        } else if pc == b'*' {
            let rest = pat.get(pi + 1..).unwrap_or_default(); // pi < pat.len()
            if glob_bytes(rest, text.get(ti..).unwrap_or_default()) {
                return true;
            }
            while ti < text.len() && text.get(ti) != Some(&b'/') {
                ti += 1;
                if glob_bytes(rest, text.get(ti..).unwrap_or_default()) {
                    return true;
                }
            }
            return false;
        } else if pc == b'?' {
            if ti >= text.len() || text.get(ti) == Some(&b'/') {
                return false;
            }
            ti += 1;
            pi += 1;
        } else {
            if ti >= text.len() || text.get(ti) != Some(&pc) {
                return false;
            }
            ti += 1;
            pi += 1;
        }
    }
    ti == text.len()
}

/// Inclusion OR, then minus any `^` exclusion. Empty inclusion list = match all.
pub fn pattern_list_matches(patterns: &[String], text: &str) -> bool {
    let mut any_inc = false;
    let mut inc = false;
    let mut exc = false;
    for p in patterns {
        if let Some(rest) = p.strip_prefix('^') {
            if glob_match(rest, text) {
                exc = true;
            }
        } else {
            any_inc = true;
            if glob_match(p, text) {
                inc = true;
            }
        }
    }
    (inc || !any_inc) && !exc
}

// ---------------------------------------------------------------------------
// Actors / groups
// ---------------------------------------------------------------------------

/// Three-valued actor match. A group roster or a tag can be *indeterminate*
/// (missing group, cycle, or no tag source); docs/POLICY.md: an unresolvable
/// include does not admit, and an unresolvable exclude still excludes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrincipalMatch {
    No,
    Yes,
    Indeterminate,
}

fn merge_verdict(a: PrincipalMatch, b: PrincipalMatch) -> PrincipalMatch {
    match (a, b) {
        (PrincipalMatch::Yes, _) | (_, PrincipalMatch::Yes) => PrincipalMatch::Yes,
        (PrincipalMatch::Indeterminate, _) | (_, PrincipalMatch::Indeterminate) => {
            PrincipalMatch::Indeterminate
        }
        (PrincipalMatch::No, PrincipalMatch::No) => PrincipalMatch::No,
    }
}

fn principal_matches(
    spec: &str,
    principal: &str,
    groups: &HashMap<&str, &Group>,
    seen: &mut HashSet<String>,
) -> PrincipalMatch {
    if let Some(name) = spec.strip_prefix("group:") {
        if seen.contains(name) {
            return PrincipalMatch::Indeterminate; // cycle: not a "no"
        }
        let Some(g) = groups.get(name) else {
            return PrincipalMatch::Indeterminate; // missing roster
        };
        seen.insert(name.to_string());
        let mut out = PrincipalMatch::No;
        for m in &g.members {
            match principal_matches(m, principal, groups, seen) {
                PrincipalMatch::Yes => {
                    seen.remove(name);
                    return PrincipalMatch::Yes;
                }
                PrincipalMatch::Indeterminate => out = PrincipalMatch::Indeterminate,
                PrincipalMatch::No => {}
            }
        }
        seen.remove(name);
        return out;
    }
    if spec.starts_with('@') {
        // Tags are bound by the edge; this host has no tag source, so a tag is
        // indeterminate. `validate` refuses tags outright so a protect rule
        // that names one cannot silently never match.
        return PrincipalMatch::Indeterminate;
    }
    if spec.eq_ignore_ascii_case(principal) {
        PrincipalMatch::Yes
    } else {
        PrincipalMatch::No
    }
}

/// Inclusion OR minus `^` exclusions, in three values. An absent include list
/// matches everything; a definite exclusion or definite non-inclusion is `No`,
/// and any unresolved roster/tag that could change the answer is
/// `Indeterminate`.
fn actor_list_verdict(
    patterns: &[String],
    principal: &str,
    groups: &HashMap<&str, &Group>,
) -> PrincipalMatch {
    let mut any_inc = false;
    let mut inc = PrincipalMatch::No;
    let mut exc = PrincipalMatch::No;
    for p in patterns {
        if let Some(rest) = p.strip_prefix('^') {
            let mut seen = HashSet::new();
            exc = merge_verdict(exc, principal_matches(rest, principal, groups, &mut seen));
        } else {
            any_inc = true;
            let mut seen = HashSet::new();
            inc = merge_verdict(inc, principal_matches(p, principal, groups, &mut seen));
        }
    }
    if !any_inc {
        inc = PrincipalMatch::Yes;
    }
    match (inc, exc) {
        (_, PrincipalMatch::Yes) | (PrincipalMatch::No, _) => PrincipalMatch::No,
        (PrincipalMatch::Yes, PrincipalMatch::No) => PrincipalMatch::Yes,
        _ => PrincipalMatch::Indeterminate,
    }
}

/// `protect.bypass`: only a definite membership exempts. An unresolvable
/// roster or tag never becomes a bypass (fail closed).
fn actor_list_matches(
    patterns: &[String],
    principal: &str,
    groups: &HashMap<&str, &Group>,
) -> bool {
    actor_list_verdict(patterns, principal, groups) == PrincipalMatch::Yes
}

/// `match.principals`: a protect rule is a restriction, so an indeterminate
/// selector must make the rule apply, not silently disappear. Only a definite
/// "not selected" skips the rule (conservative).
fn actor_list_selects(
    patterns: &[String],
    principal: &str,
    groups: &HashMap<&str, &Group>,
) -> bool {
    actor_list_verdict(patterns, principal, groups) != PrincipalMatch::No
}

// ---------------------------------------------------------------------------
// Eval
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefOp {
    NoOp,
    Create,
    Delete,
    Update,
}

pub fn classify(old: &str, new: &str) -> RefOp {
    match (old.is_empty(), new.is_empty()) {
        (true, true) => RefOp::NoOp,
        (true, false) => RefOp::Create,
        (false, true) => RefOp::Delete,
        (false, false) if old == new => RefOp::NoOp,
        (false, false) => RefOp::Update,
    }
}

#[derive(Debug, Clone)]
pub struct Eval {
    pub publish: RefTransaction,
    pub per_ref: Vec<(String, Result<(), String>)>,
}

impl Eval {
    pub fn any_denied(&self) -> bool {
        self.per_ref.iter().any(|(_, r)| r.is_err())
    }
    pub fn any_allowed(&self) -> bool {
        !self.publish.updates.is_empty()
    }
}

/// `is_force` is true when `new` is not a descendant of `old` (after ingest).
/// Tag retargets are treated as force regardless.
pub fn evaluate(
    policy: &RepoPolicy,
    principal: &str,
    txn: &RefTransaction,
    is_force: impl Fn(&RefUpdate) -> bool,
) -> Eval {
    let groups: HashMap<&str, &Group> =
        policy.groups.iter().map(|g| (g.name.as_str(), g)).collect();
    let mut per_ref = Vec::with_capacity(txn.updates.len());
    let mut allowed = Vec::new();
    for u in &txn.updates {
        match deny_reason(policy, &groups, principal, u, &is_force) {
            None => {
                per_ref.push((u.name.clone(), Ok(())));
                allowed.push(u.clone());
            }
            Some(msg) => per_ref.push((u.name.clone(), Err(msg))),
        }
    }
    if txn.atomic && per_ref.iter().any(|(_, r)| r.is_err()) {
        return Eval {
            publish: RefTransaction {
                updates: Vec::new(),
                push_options: txn.push_options.clone(),
                atomic: true,
            },
            per_ref,
        };
    }
    Eval {
        publish: RefTransaction {
            updates: allowed,
            push_options: txn.push_options.clone(),
            atomic: txn.atomic,
        },
        per_ref,
    }
}

fn deny_reason(
    policy: &RepoPolicy,
    groups: &HashMap<&str, &Group>,
    principal: &str,
    u: &RefUpdate,
    is_force: &impl Fn(&RefUpdate) -> bool,
) -> Option<String> {
    let op = classify(&u.old_oid, &u.new_oid);
    if op == RefOp::NoOp {
        return None;
    }
    let force = is_force(u) || u.name.starts_with("refs/tags/");
    for rule in &policy.rules {
        let Some(protect) = &rule.effect.protect else {
            continue; // history/size: specified, not enforced
        };
        let Some(captured) = rule_matches(&rule.match_, &u.name, principal, groups) else {
            continue;
        };
        if bypasses(protect, principal, groups, captured.as_deref()) {
            continue;
        }
        let set = restrict_set(protect);
        let hit = match op {
            RefOp::Create => set.contains(&Restrict::Create),
            RefOp::Delete => set.contains(&Restrict::Delete),
            RefOp::Update if force => {
                set.contains(&Restrict::ForcePush) || set.contains(&Restrict::Update)
            }
            RefOp::Update => set.contains(&Restrict::Update),
            RefOp::NoOp => false,
        };
        if hit {
            return Some(format!("rejected by rule '{}'", rule.name));
        }
    }
    None
}

/// Match one ref pattern that may carry the `{principal}` capture segment.
/// Returns `Some(captured)` when the pattern matched (`captured` is `Some` when
/// the placeholder matched a segment); `None` when it did not.
///
/// `{principal}` matches exactly one non-empty path segment between the
/// pattern's prefix and suffix, e.g. `refs/collab/inbox/{principal}/**` on
/// `refs/collab/inbox/alice/123` captures `alice`. That is what lets one rule
/// say "every inbox, bypass its own owner" (`bypass: ["{principal}"]`).
#[allow(
    clippy::option_option,
    reason = "outer Option = pattern matched; inner Option = it captured a principal"
)]
pub fn ref_pattern_capture(pattern: &str, text: &str) -> Option<Option<String>> {
    let Some((prefix, suffix)) = pattern.split_once("{principal}") else {
        return glob_match(pattern, text).then_some(None);
    };
    // The placeholder must be a whole segment: the capture is unambiguous.
    if !prefix.is_empty() && !prefix.ends_with('/') {
        return None;
    }
    if !suffix.is_empty() && !suffix.starts_with('/') {
        return None;
    }
    let rest = text.strip_prefix(prefix)?;
    let (captured, tail) = match rest.split_once('/') {
        Some((head, _)) if !head.is_empty() => (head, rest.get(head.len()..).unwrap_or_default()),
        None if !rest.is_empty() && suffix.is_empty() => (rest, ""),
        _ => return None,
    };
    if suffix.is_empty() {
        return tail.is_empty().then(|| Some(captured.to_string()));
    }
    glob_match(suffix, tail).then(|| Some(captured.to_string()))
}

#[allow(
    clippy::option_option,
    reason = "outer Option = rule matched; inner Option = it captured a principal"
)]
fn rule_matches(
    m: &Match,
    ref_name: &str,
    principal: &str,
    groups: &HashMap<&str, &Group>,
) -> Option<Option<String>> {
    let mut captured: Option<String> = None;
    if !m.refs.is_empty() {
        let mut any_inc = false;
        let mut inc = false;
        let mut exc = false;
        for p in &m.refs {
            if let Some(rest) = p.strip_prefix('^') {
                if glob_match(rest, ref_name) {
                    exc = true;
                }
                continue;
            }
            any_inc = true;
            if let Some(cap) = ref_pattern_capture(p, ref_name) {
                inc = true;
                if cap.is_some() {
                    captured = cap;
                }
            }
        }
        if !((inc || !any_inc) && !exc) {
            return None;
        }
    }
    if !m.principals.is_empty() && !actor_list_selects(&m.principals, principal, groups) {
        return None;
    }
    // paths ignored on protect (see docs/POLICY.md)
    Some(captured)
}

fn bypasses(
    p: &ProtectEffect,
    principal: &str,
    groups: &HashMap<&str, &Group>,
    captured: Option<&str>,
) -> bool {
    if p.bypass.is_empty() {
        return false;
    }
    // `{principal}` means the segment captured by the ref pattern. Expand it
    // in place and evaluate the whole list once: the entry must intersect with
    // its siblings, so `["{principal}", "^alice"]` still denies alice.
    let expanded: Vec<String> = p
        .bypass
        .iter()
        .map(|b| match captured {
            Some(c) if b == "{principal}" => c.to_string(),
            _ => b.clone(),
        })
        .collect();
    actor_list_matches(&expanded, principal, groups)
}

// ---------------------------------------------------------------------------
// Store / HTTP
// ---------------------------------------------------------------------------

pub fn store_key(id: &RepoId) -> String {
    keys::policy_key(id.owner(), id.name())
}

pub async fn load(store: &DynStore, id: &RepoId) -> Result<RepoPolicy, StoreError> {
    let key = store_key(id);
    match store.get(&key, GetOptions::default()).await {
        Ok(got) => {
            let Some((_, bytes)) = got.bytes().await? else {
                return Ok(RepoPolicy::empty());
            };
            parse_bytes(&bytes)
        }
        Err(StoreError::NotFound { .. }) => Ok(RepoPolicy::empty()),
        Err(e) => Err(e),
    }
}

/// Parse + validate a policy document (Settings tab validate / dry-run).
pub fn parse_document(bytes: &[u8]) -> Result<RepoPolicy, StoreError> {
    parse_bytes(bytes)
}

fn parse_bytes(bytes: &[u8]) -> Result<RepoPolicy, StoreError> {
    let policy: RepoPolicy = serde_json::from_slice(bytes)
        .map_err(|e| StoreError::InvalidArgument(format!("policy.json: {e}")))?;
    policy
        .validate()
        .map_err(|e| StoreError::InvalidArgument(format!("policy.json: {e}")))?;
    Ok(policy)
}

pub async fn save(store: &DynStore, id: &RepoId, policy: &RepoPolicy) -> Result<(), StoreError> {
    policy.validate().map_err(StoreError::InvalidArgument)?;
    let key = store_key(id);
    let body = serde_json::to_vec_pretty(policy)
        .map_err(|e| StoreError::InvalidArgument(format!("encode policy: {e}")))?;
    store
        .put(&key, PutBody::from(body), PutMode::Overwrite.into())
        .await?;
    Ok(())
}

pub async fn clear(store: &DynStore, id: &RepoId) -> Result<(), StoreError> {
    let key = store_key(id);
    match store.delete(&key, None).await {
        Ok(()) | Err(StoreError::NotFound { .. }) => Ok(()),
        Err(e) => Err(e),
    }
}

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::error::ApiError;
use crate::repo::RepoRoute;

pub async fn http_get(
    st: &AppState,
    route: &RepoRoute,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let _ = st
        .auth
        .require_read_repo(headers, route.id.owner())
        .await
        .map_err(ApiError::from)?;
    ensure_repo(st, route).await?;
    let key = store_key(&route.id);
    let stored = match st.store.get(&key, GetOptions::default()).await {
        Ok(got) => got.bytes().await.map_err(store_err)?,
        Err(StoreError::NotFound { .. }) => None,
        Err(e) => return Err(store_err(e)),
    };
    let Some((_, bytes)) = stored else {
        return policy_json(&RepoPolicy::empty());
    };
    match parse_bytes(&bytes) {
        Ok(policy) => policy_json(&policy),
        // A stored document that no longer validates must stay readable so an
        // admin can see and repair it. The push lane fails closed and names the
        // problem; this lane returns the bytes verbatim with a validity header.
        Err(StoreError::InvalidArgument(msg)) => {
            tracing::warn!(repo = %route.id, error = %msg, "policy.json: stored document is invalid");
            Ok((
                StatusCode::OK,
                [
                    (
                        axum::http::header::CONTENT_TYPE,
                        "application/json; charset=utf-8",
                    ),
                    (
                        axum::http::header::HeaderName::from_static("x-walgit-policy-valid"),
                        "false",
                    ),
                ],
                bytes.to_vec(),
            )
                .into_response())
        }
        Err(e) => Err(store_err(e)),
    }
}

fn policy_json(policy: &RepoPolicy) -> Result<Response, ApiError> {
    let body = serde_json::to_vec_pretty(policy)
        .map_err(|e| ApiError::Internal(format!("encode policy: {e}")))?;
    Ok((
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        body,
    )
        .into_response())
}

pub async fn http_put(
    st: &AppState,
    route: &RepoRoute,
    headers: &HeaderMap,
    body: axum::body::Body,
) -> Result<Response, ApiError> {
    let _ = st
        .auth
        .require_admin(headers)
        .await
        .map_err(ApiError::from)?;
    ensure_repo(st, route).await?;
    let bytes = crate::collect_body(body).await?;
    let policy = parse_bytes(&bytes).map_err(store_err)?;
    save(&st.store, &route.id, &policy)
        .await
        .map_err(store_err)?;
    Ok((StatusCode::NO_CONTENT, "").into_response())
}

pub async fn http_delete(
    st: &AppState,
    route: &RepoRoute,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let _ = st
        .auth
        .require_admin(headers)
        .await
        .map_err(ApiError::from)?;
    ensure_repo(st, route).await?;
    clear(&st.store, &route.id).await.map_err(store_err)?;
    Ok((StatusCode::NO_CONTENT, "").into_response())
}

async fn ensure_repo(st: &AppState, route: &RepoRoute) -> Result<(), ApiError> {
    st.registry.open(&route.id).await.map(|_| ()).map_err(|e| {
        if matches!(e, walgit_wal::WalError::NotFound) {
            ApiError::NotFound(format!("{}", route.id))
        } else {
            ApiError::from(&e)
        }
    })
}

pub(crate) fn store_err(e: StoreError) -> ApiError {
    match e {
        StoreError::InvalidArgument(msg) => ApiError::BadRequest(msg),
        StoreError::NotFound { key } => ApiError::NotFound(key),
        // A transient store failure on a policy read is the same 503 class as
        // every other lane (cc-ai-store-503); the tool `repo_policy` reads it.
        e if e.is_retryable() => ApiError::ServiceUnavailable(format!("store: {e}")),
        e => ApiError::Internal(format!("store: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_err_classifies_retryable_store_failures() {
        use walgit_store::StoreError;
        assert_eq!(
            store_err(StoreError::retryable(anyhow::anyhow!("io"))).status(),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            store_err(StoreError::other(anyhow::anyhow!("denied"))).status(),
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            store_err(StoreError::InvalidArgument("bad".into())).status(),
            axum::http::StatusCode::BAD_REQUEST
        );
        assert_eq!(
            store_err(StoreError::NotFound {
                key: "policy.json".into()
            })
            .status(),
            axum::http::StatusCode::NOT_FOUND
        );
    }

    fn upd(name: &str, old: &str, new: &str) -> RefUpdate {
        RefUpdate {
            name: name.into(),
            old_oid: old.into(),
            new_oid: new.into(),
            new_symbolic_target: String::new(),
            new_peeled: String::new(),
        }
    }

    fn txn(updates: Vec<RefUpdate>, atomic: bool) -> RefTransaction {
        RefTransaction {
            updates,
            push_options: Vec::new(),
            atomic,
        }
    }

    fn lock_main_json() -> &'static str {
        r#"{
          "version": 1,
          "groups": [
            { "name": "admins", "members": ["alice@example.com"] }
          ],
          "rules": [
            {
              "name": "lock-main",
              "match": { "refs": ["refs/heads/main"] },
              "effect": {
                "protect": {
                  "restricts": ["delete", "force-push"],
                  "bypass": ["group:admins"]
                }
              }
            }
          ]
        }"#
    }

    fn lock_main() -> RepoPolicy {
        parse_bytes(lock_main_json().as_bytes()).unwrap()
    }

    #[test]
    fn classify_shapes() {
        assert_eq!(classify("", ""), RefOp::NoOp);
        assert_eq!(classify("", "abc"), RefOp::Create);
        assert_eq!(classify("abc", ""), RefOp::Delete);
        assert_eq!(classify("abc", "abc"), RefOp::NoOp);
        assert_eq!(classify("abc", "def"), RefOp::Update);
    }

    #[test]
    fn doublestar_glob() {
        assert!(glob_match("refs/heads/main", "refs/heads/main"));
        assert!(glob_match("refs/heads/*", "refs/heads/main"));
        assert!(!glob_match("refs/heads/*", "refs/heads/foo/bar"));
        assert!(glob_match("refs/heads/**", "refs/heads/foo/bar"));
        assert!(glob_match("refs/tags/**", "refs/tags/v1.0"));
        assert!(glob_match("HEAD", "HEAD"));
        assert!(!glob_match("HEAD", "refs/heads/HEAD"));
        assert!(pattern_list_matches(
            &["refs/tags/**".into(), "^refs/tags/tmp/**".into()],
            "refs/tags/v1"
        ));
        assert!(!pattern_list_matches(
            &["refs/tags/**".into(), "^refs/tags/tmp/**".into()],
            "refs/tags/tmp/x"
        ));
    }

    #[test]
    fn principal_placeholder_captures_one_segment() {
        assert_eq!(
            ref_pattern_capture("refs/collab/inbox/{principal}/**", "refs/collab/inbox/alice/123"),
            Some(Some("alice".to_string()))
        );
        assert_eq!(
            ref_pattern_capture("refs/collab/inbox/{principal}/*", "refs/collab/inbox/bob/x"),
            Some(Some("bob".to_string()))
        );
        assert_eq!(
            ref_pattern_capture("refs/collab/inbox/{principal}/**", "refs/collab/inbox/"),
            None,
            "an empty segment is not a capture"
        );
        assert_eq!(
            ref_pattern_capture("refs/collab/inbox/{principal}/**", "refs/heads/main"),
            None
        );
        assert_eq!(
            ref_pattern_capture("refs/collab/inbox/x{principal}/**", "refs/collab/inbox/xalice/1"),
            None,
            "the placeholder must be a whole segment"
        );
        assert_eq!(
            ref_pattern_capture("refs/heads/*", "refs/heads/main"),
            Some(None)
        );
    }

    #[test]
    fn compact_inbox_policy_shards_per_principal() {
        let p = parse_bytes(
            br#"{
          "version": 1,
          "rules": [{
            "name": "inbox-owner-only",
            "match": { "refs": ["refs/collab/inbox/{principal}/**"] },
            "effect": { "protect": { "restricts": ["create", "update", "delete"], "bypass": ["{principal}"] } }
          }]
        }"#,
        )
        .unwrap();
        let own = txn(vec![upd("refs/collab/inbox/alice/x", "", "aaa")], false);
        assert!(
            evaluate(&p, "alice", &own, |_| false).per_ref[0].1.is_ok(),
            "the captured owner may write their inbox"
        );
        let foreign = txn(vec![upd("refs/collab/inbox/alice/y", "", "bbb")], false);
        assert!(
            evaluate(&p, "bob", &foreign, |_| false).per_ref[0].1.is_err(),
            "a principal other than the captured owner is denied"
        );
        let other = txn(vec![upd("refs/heads/topic", "", "ccc")], false);
        assert!(
            evaluate(&p, "bob", &other, |_| false).per_ref[0].1.is_ok(),
            "refs outside the pattern are unaffected"
        );
    }

    #[test]
    fn principal_placeholder_must_be_a_whole_segment() {
        let bad = [
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/collab/inbox/x{principal}/**"]},"effect":{"protect":{"bypass":["{principal}"]}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/collab/inbox/{principal}x/**"]},"effect":{"protect":{"bypass":["{principal}"]}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/collab/inbox/{principal}/{principal}/**"]},"effect":{"protect":{"bypass":["{principal}"]}}}]}"#,
        ];
        for doc in bad {
            assert!(parse_bytes(doc.as_bytes()).is_err(), "must reject: {doc}");
        }
        let ok = r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/collab/inbox/{principal}/**"]},"effect":{"protect":{"bypass":["{principal}"]}}}]}"#;
        assert!(parse_bytes(ok.as_bytes()).is_ok());
    }

    #[test]
    fn captured_owner_match_is_case_insensitive() {
        let p = parse_bytes(
            br#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/collab/inbox/{principal}/**"]},"effect":{"protect":{"restricts":["create"],"bypass":["{principal}"]}}}]}"#,
        )
        .unwrap();
        let t = txn(vec![upd("refs/collab/inbox/alice/x", "", "aaa")], false);
        assert!(
            evaluate(&p, "Alice", &t, |_| false).per_ref[0].1.is_ok(),
            "actor specs are case-insensitive; the captured-owner compare matches too"
        );
        assert!(evaluate(&p, "bob", &t, |_| false).per_ref[0].1.is_err());
    }

    #[test]
    fn empty_policy_allows_everything() {
        let p = RepoPolicy::empty();
        let t = txn(
            vec![
                upd("refs/heads/main", "aaa", "bbb"),
                upd("refs/heads/main", "aaa", ""),
            ],
            false,
        );
        let ev = evaluate(&p, "bob@example.com", &t, |_| true);
        assert!(ev.per_ref.iter().all(|(_, r)| r.is_ok()));
        assert_eq!(ev.publish.updates.len(), 2);
    }

    #[test]
    fn force_and_delete_denied_on_main() {
        let p = lock_main();
        let t = txn(
            vec![
                upd("refs/heads/main", "aaa", "bbb"),
                upd("refs/heads/dev", "aaa", "bbb"),
            ],
            false,
        );
        let ev = evaluate(&p, "bob@example.com", &t, |_| true);
        assert!(
            ev.per_ref[0]
                .1
                .as_ref()
                .unwrap_err()
                .contains("rejected by rule 'lock-main'")
        );
        assert!(ev.per_ref[1].1.is_ok());
        assert_eq!(ev.publish.updates.len(), 1);

        let del = txn(vec![upd("refs/heads/main", "aaa", "")], false);
        let ev = evaluate(&p, "bob@example.com", &del, |_| false);
        assert!(ev.per_ref[0].1.as_ref().unwrap_err().contains("lock-main"));
        assert!(!ev.any_allowed());
    }

    #[test]
    fn ff_update_allowed() {
        let p = lock_main();
        let t = txn(vec![upd("refs/heads/main", "aaa", "bbb")], false);
        let ev = evaluate(&p, "bob@example.com", &t, |_| false);
        assert!(ev.per_ref[0].1.is_ok());
    }

    #[test]
    fn group_bypass() {
        let p = lock_main();
        let t = txn(vec![upd("refs/heads/main", "aaa", "bbb")], false);
        let ev = evaluate(&p, "Alice@example.com", &t, |_| true);
        assert!(ev.per_ref[0].1.is_ok());
    }

    #[test]
    fn create_allowed_when_not_restricted() {
        let p = lock_main();
        let t = txn(vec![upd("refs/heads/main", "", "aaa")], false);
        let ev = evaluate(&p, "bob@example.com", &t, |_| true);
        assert!(ev.per_ref[0].1.is_ok());
    }

    #[test]
    fn atomic_denies_all() {
        let p = lock_main();
        let t = txn(
            vec![
                upd("refs/heads/main", "aaa", "bbb"),
                upd("refs/heads/dev", "aaa", "bbb"),
            ],
            true,
        );
        let ev = evaluate(&p, "bob@example.com", &t, |_| true);
        assert!(ev.any_denied());
        assert!(!ev.any_allowed());
        assert_eq!(ev.per_ref.len(), 2);
    }

    #[test]
    fn tag_retarget_is_force() {
        let json = r#"{
          "version": 1,
          "rules": [{
            "name": "tags-immutable",
            "match": { "refs": ["refs/tags/**"] },
            "effect": { "protect": { "restricts": ["force-push"] } }
          }]
        }"#;
        let p = parse_bytes(json.as_bytes()).unwrap();
        let t = txn(vec![upd("refs/tags/v1", "aaa", "bbb")], false);
        // even if merge-base would say ff
        let ev = evaluate(&p, "bob@example.com", &t, |_| false);
        assert!(ev.per_ref[0].1.is_err());
    }

    #[test]
    fn unknown_rule_key_is_parse_error() {
        let json = r#"{
          "version": 1,
          "rules": [{
            "name": "x",
            "bypass_actrs": ["a"],
            "match": {},
            "effect": { "protect": {} }
          }]
        }"#;
        assert!(parse_bytes(json.as_bytes()).is_err());
    }

    #[test]
    fn empty_restricts_is_parse_error() {
        let json = r#"{
          "version": 1,
          "rules": [{
            "name": "x",
            "match": {},
            "effect": { "protect": { "restricts": [] } }
          }]
        }"#;
        assert!(parse_bytes(json.as_bytes()).is_err());
    }

    #[test]
    fn bad_name_rejected() {
        let json = r#"{
          "version": 1,
          "rules": [{
            "name": "Lock_Main",
            "match": {},
            "effect": { "protect": {} }
          }]
        }"#;
        assert!(parse_bytes(json.as_bytes()).is_err());
    }

    #[test]
    fn disjoint_bypass_overlap_rejected() {
        let json = r#"{
          "version": 1,
          "rules": [
            {
              "name": "a",
              "match": { "refs": ["refs/heads/main"] },
              "effect": { "protect": { "bypass": ["alice@example.com"] } }
            },
            {
              "name": "b",
              "match": { "refs": ["refs/heads/main"] },
              "effect": { "protect": { "bypass": ["bob@example.com"] } }
            }
          ]
        }"#;
        assert!(parse_bytes(json.as_bytes()).is_err());
    }

    #[test]
    fn history_caret_refused() {
        let json = r#"{
          "version": 1,
          "rules": [{
            "name": "h",
            "match": { "refs": ["refs/**", "^refs/notes/**"] },
            "effect": { "history": { "allow_unrelated": false } }
          }]
        }"#;
        assert!(parse_bytes(json.as_bytes()).is_err());
    }

    #[test]
    fn unknown_envelope_key_ignored() {
        let json = r#"{
          "version": 1,
          "future_knob": true,
          "rules": []
        }"#;
        assert!(parse_bytes(json.as_bytes()).is_ok());
    }

    #[test]
    fn principal_relative_bypass_honours_sibling_exclusions() {
        let p = parse_bytes(
            br#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/collab/inbox/{principal}/**"]},"effect":{"protect":{"restricts":["create"],"bypass":["{principal}","^alice"]}}}]}"#,
        )
        .unwrap();
        // alice owns the captured segment, but the explicit `^alice` exclusion
        // still wins: `{principal}` must intersect with the rest of the list.
        let t = txn(vec![upd("refs/collab/inbox/alice/x", "", "aaa")], false);
        assert!(
            evaluate(&p, "alice", &t, |_| false).per_ref[0].1.is_err(),
            "{{principal}} must not short-circuit a sibling exclusion"
        );

        // No capture on a ref outside the pattern: `{principal}` admits nobody,
        // so an exact principal is not bypassed by it.
        let p2 = parse_bytes(
            br#"{"version":1,"rules":[{"name":"y","match":{"refs":["refs/collab/inbox/{principal}/**","refs/heads/main"]},"effect":{"protect":{"restricts":["update"],"bypass":["{principal}"]}}}]}"#,
        )
        .unwrap();
        let main = txn(vec![upd("refs/heads/main", "aaa", "bbb")], false);
        assert!(
            evaluate(&p2, "alice", &main, |_| false).per_ref[0].1.is_err(),
            "{{principal}} in bypass must not admit an exact principal when no ref segment was captured"
        );
    }

    #[test]
    fn unresolved_group_exclusions_are_fail_closed() {
        // Top-level missing group: already excluded (regression guard).
        let p = parse_bytes(
            br#"{"version":1,"groups":[],"rules":[{"name":"x","match":{"refs":["refs/heads/main"]},"effect":{"protect":{"restricts":["update"],"bypass":["^group:missing"]}}}]}"#,
        )
        .unwrap();
        let t = txn(vec![upd("refs/heads/main", "aaa", "bbb")], false);
        assert!(
            evaluate(&p, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "a top-level missing group in an exclusion must deny, not bypass"
        );

        // Nested missing group: outer -> group:missing. The exclusion is
        // indeterminate and must still exclude, leaving protection in force.
        let p = parse_bytes(
            br#"{"version":1,"groups":[{"name":"outer","members":["group:missing"]}],"rules":[{"name":"x","match":{"refs":["refs/heads/main"]},"effect":{"protect":{"restricts":["update"],"bypass":["^group:outer"]}}}]}"#,
        )
        .unwrap();
        assert!(
            evaluate(&p, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "a nested missing group in an exclusion must deny, not bypass"
        );

        // Cycle a -> b -> a: indeterminate too.
        let p = parse_bytes(
            br#"{"version":1,"groups":[{"name":"a","members":["group:b"]},{"name":"b","members":["group:a"]}],"rules":[{"name":"x","match":{"refs":["refs/heads/main"]},"effect":{"protect":{"restricts":["update"],"bypass":["^group:a"]}}}]}"#,
        )
        .unwrap();
        assert!(
            evaluate(&p, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "a cyclic group in an exclusion must deny, not bypass"
        );
    }

    #[test]
    fn tag_actor_specs_are_refused_without_a_tag_source() {
        let docs = [
            r#"{"version":1,"groups":[{"name":"g","members":["@okta:sre"]}],"rules":[]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":["@okta:sre"]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{},"effect":{"protect":{"bypass":["^@okta:sre"]}}}]}"#,
            // escaping the marker or padding it must not hide the tag
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":["^^@okta:sre"]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":[" @okta:sre"]},"effect":{"protect":{}}}]}"#,
        ];
        for doc in docs {
            let err = parse_bytes(doc.as_bytes())
                .expect_err("a tag actor must not silently load")
                .to_string();
            assert!(
                err.contains("actor"),
                "the error must explain the actor problem: {err}"
            );
        }
    }

    #[test]
    fn match_principals_indeterminate_selector_applies_rule() {
        // A protect rule whose actor selector is indeterminate must still
        // apply; otherwise an unresolvable roster silently disables it.
        let t = txn(vec![upd("refs/heads/main", "aaa", "bbb")], false);
        let cyclic = parse_bytes(
            br#"{"version":1,"groups":[{"name":"leads","members":["group:leads","alice@example.com"]}],"rules":[{"name":"lock-main","match":{"refs":["refs/heads/main"],"principals":["^group:leads"]},"effect":{"protect":{"restricts":["create","update","delete","force-push"]}}}]}"#,
        )
        .unwrap();
        assert!(
            evaluate(&cyclic, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "a cyclic group in a rule-selection exclusion must keep the rule applied"
        );

        // A definite exclusion still lets the named member through.
        let ok = parse_bytes(
            br#"{"version":1,"groups":[{"name":"leads","members":["alice@example.com"]}],"rules":[{"name":"lock-main","match":{"refs":["refs/heads/main"],"principals":["^group:leads"]},"effect":{"protect":{"restricts":["update"]}}}]}"#,
        )
        .unwrap();
        assert!(
            evaluate(&ok, "alice@example.com", &t, |_| false).per_ref[0].1.is_ok(),
            "a resolvable exclusion excludes its members from the rule"
        );
        assert!(
            evaluate(&ok, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "a non-member is still selected by a pure-exclusion rule"
        );

        // Nested missing group in a selection exclusion: indeterminate -> apply.
        let nested = parse_bytes(
            br#"{"version":1,"groups":[{"name":"outer","members":["group:missing"]}],"rules":[{"name":"lock-main","match":{"refs":["refs/heads/main"],"principals":["^group:outer"]},"effect":{"protect":{"restricts":["update"]}}}]}"#,
        )
        .unwrap();
        assert!(
            evaluate(&nested, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "a nested missing group in a selection exclusion must keep the rule applied"
        );

        // Cyclic include group: indeterminate -> the rule still applies.
        let cyc_inc = parse_bytes(
            br#"{"version":1,"groups":[{"name":"g","members":["group:g"]}],"rules":[{"name":"lock-main","match":{"refs":["refs/heads/main"],"principals":["group:g"]},"effect":{"protect":{"restricts":["update"]}}}]}"#,
        )
        .unwrap();
        assert!(
            evaluate(&cyc_inc, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "a cyclic include selector must keep the protect rule applied"
        );

        // Nested missing include group: indeterminate -> the rule still applies.
        let nested_inc = parse_bytes(
            br#"{"version":1,"groups":[{"name":"outer","members":["group:missing"]}],"rules":[{"name":"lock-main","match":{"refs":["refs/heads/main"],"principals":["group:outer"]},"effect":{"protect":{"restricts":["update"]}}}]}"#,
        )
        .unwrap();
        assert!(
            evaluate(&nested_inc, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "a nested missing group in an include selector must keep the protect rule applied"
        );

        // Missing include group: indeterminate -> the rule still applies.
        let missing = parse_bytes(
            br#"{"version":1,"rules":[{"name":"lock-main","match":{"refs":["refs/heads/main"],"principals":["group:typo"]},"effect":{"protect":{"restricts":["update"]}}}]}"#,
        )
        .unwrap();
        assert!(
            evaluate(&missing, "bob", &t, |_| false).per_ref[0].1.is_err(),
            "an unresolvable include selector must not disable the protect rule"
        );
    }

    #[test]
    fn principal_placeholder_positions_are_enforced() {
        let bad = [
            // A glob in the literal prefix can never match: strip_prefix is literal.
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/agent-*/{principal}/**"]},"effect":{"protect":{}}}]}"#,
            // An exclusion pattern is globbed and never captures.
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["^refs/agent/{principal}/**"]},"effect":{"protect":{}}}]}"#,
            // match.principals is an actor list, not a ref pattern.
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":["{principal}"]},"effect":{"protect":{}}}]}"#,
            // paths are globs, never captures.
            r#"{"version":1,"rules":[{"name":"x","match":{"paths":["{principal}/**"]},"effect":{"protect":{}}}]}"#,
            // bypass honours only the whole entry, not a negation or compound.
            r#"{"version":1,"rules":[{"name":"x","match":{},"effect":{"protect":{"bypass":["^{principal}"]}}}]}"#,
            // A group roster is an actor list.
            r#"{"version":1,"groups":[{"name":"g","members":["{principal}"]}],"rules":[]}"#,
            // Misspelt placeholder.
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/agent/{Principal}/**"]},"effect":{"protect":{}}}]}"#,
            // The capture is used by protect.bypass; history/size never match it.
            r#"{"version":1,"rules":[{"name":"h","match":{"refs":["refs/agent/{principal}/**"]},"effect":{"history":{"allow_unrelated":false}}}]}"#,
            // A bypass {principal} without a capture in match.refs exempts nobody.
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/heads/main"]},"effect":{"protect":{"bypass":["{principal}"]}}}]}"#,
            // Literal prefix characters/shapes no ref name can contain.
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/a b/{principal}/**"]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/a:b/{principal}/**"]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/a../{principal}/**"]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/a.lock/{principal}/**"]},"effect":{"protect":{}}}]}"#,
        ];
        for doc in bad {
            let err = parse_bytes(doc.as_bytes())
                .expect_err("a silent no-op {principal} must not load")
                .to_string();
            assert!(
                err.contains("principal") || err.contains("placeholder"),
                "the error must name the placeholder problem: {err}"
            );
        }
        let ok = r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/agent/{principal}/**"]},"effect":{"protect":{"bypass":["{principal}"]}}}]}"#;
        assert!(parse_bytes(ok.as_bytes()).is_ok());
    }

    #[test]
    fn doublestar_slash_stops_at_segment_boundaries() {
        assert!(glob_match("refs/a/**/b", "refs/a/b"));
        assert!(glob_match("refs/a/**/b", "refs/a/x/b"));
        assert!(glob_match("refs/a/**/b", "refs/a/x/y/b"));
        assert!(
            !glob_match("refs/a/**/b", "refs/a/xb"),
            "**/ must not resume mid-segment"
        );
        assert!(!glob_match("refs/a/**/b", "refs/ab"));
        assert!(glob_match("refs/**", "refs/x/y"));
        // The same boundary matters for a `^` exclusion: `a/xb` is not inside
        // `a/**/b`, so it must not be carved out of `a/**`.
        assert!(pattern_list_matches(
            &["refs/a/**".into(), "^refs/a/**/b".into()],
            "refs/a/xb"
        ));
        assert!(!pattern_list_matches(
            &["refs/a/**".into(), "^refs/a/**/b".into()],
            "refs/a/x/b"
        ));
    }

    #[test]
    fn actor_specs_are_exact_and_unambiguous() {
        let bad = [
            // Glob metacharacters are compared literally and never match.
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":["*@example.com"]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":["ali?ce"]},"effect":{"protect":{}}}]}"#,
            // The evaluator never trims and strips exactly one leading `^`.
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":[" alice@example.com"]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":["alice@example.com "]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":["^ alice@example.com"]},"effect":{"protect":{}}}]}"#,
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":["^^alice@example.com"]},"effect":{"protect":{}}}]}"#,
            // Empty actor.
            r#"{"version":1,"rules":[{"name":"x","match":{"principals":[""]},"effect":{"protect":{}}}]}"#,
        ];
        for doc in bad {
            let err = parse_bytes(doc.as_bytes())
                .expect_err("an actor spec the evaluator cannot match must not load")
                .to_string();
            assert!(
                err.contains("actor spec"),
                "the error must name the actor spec: {err}"
            );
        }

        // The severe bypass case: `^^alice` evaluates as an exclusion of the
        // literal `^alice`, which a pure-exclusion list treats as "everyone".
        let bypass = r#"{"version":1,"rules":[{"name":"x","match":{"refs":["refs/heads/main"]},"effect":{"protect":{"bypass":["^^alice"]}}}]}"#;
        let err = parse_bytes(bypass.as_bytes())
            .expect_err("^^alice in bypass must not load")
            .to_string();
        assert!(err.contains("actor spec"), "{err}");

        // Exact, negated-exact and roster spellings still load.
        let ok = r#"{"version":1,"groups":[{"name":"bots","members":["svc:ci"]}],"rules":[{"name":"x","match":{"principals":["alice@example.com","^alice@example.com","group:bots"]},"effect":{"protect":{}}}]}"#;
        assert!(
            parse_bytes(ok.as_bytes()).is_ok(),
            "exact actor specs must still load"
        );
    }
}
