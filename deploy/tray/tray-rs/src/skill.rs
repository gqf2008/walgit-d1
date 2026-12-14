//! The tray-managed Claude Code skills.
//!
//! On startup (unless opted out) the tray installs one global skill into the
//! user's Claude config directory so agents know how to drive a walgit host:
//!
//! * `walgit-instances` — host instances: registry, `walgit instance`, service
//!   control, S3/R2 configuration, troubleshooting.
//!
//! It owns exactly `<skills>/<name>/SKILL.md` for that name and nothing else.
//! Upgrades clean up the retired `wg` skill (D1 client, removed in v0.18,
//! D78) only when the installed copy is still pristine. Update rules:
//!
//! * missing → write it;
//! * identical body → leave it alone;
//! * older pristine copy (its body still hashes to the marker) → replace it;
//! * anything else (user edit, foreign file, symlink) → never overwrite; the
//!   tray says so in its menu.
//!
//! The marker records the body's SHA-256 and the app version that wrote it:
//! `<!-- walgit-tray-skill: sha256=…; app=… -->`.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub const SKILLS: [&str; 1] = ["walgit-instances"];

/// Skills an older tray installed and this release no longer ships. A pristine
/// copy is removed on upgrade; a user-edited or foreign copy is kept.
pub const LEGACY_SKILLS: [&str; 1] = ["wg"];

const MARKER_PREFIX: &str = "<!-- walgit-tray-skill: sha256=";

const INSTANCES_BODY: &str = include_str!("../../../../skills/walgit-instances/SKILL.md");
pub fn specs() -> [(&'static str, &'static str); 1] {
    [("walgit-instances", INSTANCES_BODY)]
}

/// Where Claude Code keeps per-user skills, following its own conventions:
/// `CLAUDE_CONFIG_DIR` when set, else `~/.claude` (`%USERPROFILE%\.claude` on
/// Windows).
pub fn claude_skills_dir() -> Option<PathBuf> {
    let config = std::env::var_os("CLAUDE_CONFIG_DIR");
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    };
    skills_dir_from(config.as_deref(), home.as_deref())
}

/// Pure form of the lookup (tests pin the absolute/relative rules).
fn skills_dir_from(
    config: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = config {
        let dir = PathBuf::from(dir);
        // A relative value depends on the CWD (a GUI launch has `/`); it is
        // ignored rather than writing somewhere surprising.
        if !dir.as_os_str().is_empty() && dir.is_absolute() {
            return Some(dir.join("skills"));
        }
    }
    let home = home?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".claude").join("skills"))
}

/// The shared, cross-agent skill root (`~/.agents/skills`): the single source
/// of truth. `AGENTS_HOME` (absolute) overrides the root, mirroring Claude's
/// own config-dir rule.
pub fn agents_skills_dir() -> Option<PathBuf> {
    let shared = std::env::var_os("AGENTS_HOME");
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    };
    agents_skills_dir_from(shared.as_deref(), home.as_deref())
}

fn agents_skills_dir_from(
    shared: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = shared {
        let dir = PathBuf::from(dir);
        if !dir.as_os_str().is_empty() && dir.is_absolute() {
            return Some(dir.join("skills"));
        }
    }
    let home = home?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".agents").join("skills"))
}

/// What one skill's install pass did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    Updated,
    UpToDate,
    Migrated,
    /// The file on disk is not what we wrote (user edit, foreign file, or a
    /// symlink). Left untouched; the reason goes to the menu/log.
    KeptUserEdit(String),
}

impl Outcome {
    pub fn label(&self) -> String {
        match self {
            Outcome::Installed => "已安装".to_string(),
            Outcome::Updated => "已更新".to_string(),
            Outcome::UpToDate => "已是最新".to_string(),
            Outcome::Migrated => "已迁移到共享层".to_string(),
            Outcome::KeptUserEdit(why) => format!("保留用户版（{why}）"),
        }
    }

    pub fn is_conflict(&self) -> bool {
        matches!(self, Outcome::KeptUserEdit(_))
    }
}

/// The body exactly as it is hashed and stored: trailing newlines removed so
/// the marker and the file agree on one canonical form.
fn canonical(body: &str) -> &str {
    body.trim_end_matches('\n')
}

/// What happened at the `~/.claude/skills/<name>` discovery entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkOutcome {
    /// The symlink was created (fresh install or after the migration).
    Created,
    /// It already pointed at the shared directory.
    Ok,
    /// A symlink could not be created (Windows without the privilege): a copy
    /// of the shared SKILL.md was written instead.
    Copied,
    /// Something that is not ours lives there; left untouched.
    KeptUserEdit(String),
}

impl LinkOutcome {
    pub fn label(&self) -> String {
        match self {
            LinkOutcome::Created => "已链接".to_string(),
            LinkOutcome::Ok => "链接正常".to_string(),
            LinkOutcome::Copied => "副本(软链不可用)".to_string(),
            LinkOutcome::KeptUserEdit(why) => format!("保留原样（{why}）"),
        }
    }

    pub fn is_conflict(&self) -> bool {
        matches!(self, LinkOutcome::KeptUserEdit(_))
    }
}

/// One skill's whole result: the shared file and the Claude-side entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillResult {
    pub name: &'static str,
    pub file: Result<Outcome, String>,
    pub link: Result<LinkOutcome, String>,
}

impl SkillResult {
    pub fn is_conflict(&self) -> bool {
        matches!(&self.file, Ok(o) if o.is_conflict())
            || matches!(&self.link, Ok(l) if l.is_conflict())
    }

    pub fn label(&self) -> String {
        let file = match &self.file {
            Ok(o) => o.label(),
            Err(e) => format!("失败（{e}）"),
        };
        let link = match &self.link {
            Ok(l) => l.label(),
            Err(e) => format!("链接失败（{e}）"),
        };
        format!("{}: {file} / {link}", self.name)
    }
}

fn render(body: &str, app: &str) -> String {
    let body = canonical(body);
    let digest = hex_sha256(body.as_bytes());
    // The marker is the LAST line (frontmatter must stay first for Claude
    // Code); its hash covers everything above it, so an edit anywhere in the
    // body — or a line appended below the marker — changes what we read.
    format!("{body}\n{MARKER_PREFIX}{digest}; app={app} -->\n")
}

fn hex_sha256(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Split an installed file into (body, recorded body hash). The marker must
/// be the final line: anything after it counts as a user edit, not as our
/// file (`parse_installed` then returns None and the tray keeps it).
fn parse_installed(text: &str) -> Option<(&str, String)> {
    let trimmed = text.trim_end_matches('\n');
    let (body, marker) = trimmed.rsplit_once('\n')?;
    let marker = marker.trim();
    let rest = marker.strip_prefix(MARKER_PREFIX)?;
    let sha = rest.split(';').next()?.trim().to_string();
    Some((body, sha))
}

/// Write `content` so a crash leaves either the old file or the new one —
/// never a truncated file whose marker no longer parses (which would look like
/// a user edit forever after).
fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let tmp = path.with_file_name(format!(
        "SKILL.md.tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    if let Err(e) = std::fs::write(&tmp, content) {
        // ENOSPC/EIO must not leave a half file behind next to the real one.
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Install/update one skill under `skills_dir`. Never touches anything
/// outside `<skills_dir>/<name>/` — a `SKILL.md` **or a skill directory** that
/// is a symlink is refused, because `create_dir_all` would follow it and the
/// write would land outside the skills tree.
pub fn install_one(skills_dir: &Path, name: &str, body: &str, app: &str) -> std::io::Result<Outcome> {
    let skill_dir = skills_dir.join(name);
    let path = skill_dir.join("SKILL.md");

    if let Ok(meta) = std::fs::symlink_metadata(&skill_dir) {
        if meta.file_type().is_symlink() {
            return Ok(Outcome::KeptUserEdit("技能目录是符号链接".into()));
        }
        if !meta.is_dir() {
            return Ok(Outcome::KeptUserEdit("技能目录不是普通目录".into()));
        }
    }

    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Ok(Outcome::KeptUserEdit("是符号链接".into()));
        }
        // A FIFO/device would block `read_to_string` on the tray's startup
        // thread; only a regular file is something we ever wrote.
        if !meta.file_type().is_file() {
            return Ok(Outcome::KeptUserEdit("不是普通文件".into()));
        }
        let text = std::fs::read_to_string(&path)?;
        // Same bytes apart from trailing blank lines: nothing to change.
        if text.trim_end() == render(body, app).trim_end() {
            return Ok(Outcome::UpToDate);
        }
        // Identical body but a different app marker: refresh the marker.
        if let Some((installed_body, _)) = parse_installed(&text) {
            if installed_body == canonical(body) {
                write_atomic(&path, &render(body, app))?;
                return Ok(Outcome::Updated);
            }
        }
        match parse_installed(&text) {
            None => {
                let why = if text.contains(MARKER_PREFIX) {
                    "内容已被修改"
                } else {
                    "没有版本标记"
                };
                return Ok(Outcome::KeptUserEdit(why.into()));
            }
            Some((installed_body, recorded)) => {
                if hex_sha256(installed_body.as_bytes()) != recorded {
                    return Ok(Outcome::KeptUserEdit("内容已被修改".into()));
                }
                write_atomic(&path, &render(body, app))?;
                return Ok(Outcome::Updated);
            }
        }
    }

    std::fs::create_dir_all(&skill_dir)?;
    // Defense in depth against a symlinked parent component racing the check
    // above: the created directory must really be under the skills tree.
    if let (Ok(real_dir), Ok(real_root)) = (
        std::fs::canonicalize(&skill_dir),
        std::fs::canonicalize(skills_dir),
    ) {
        if !real_dir.starts_with(&real_root) {
            return Ok(Outcome::KeptUserEdit("技能目录越出 skills 根".into()));
        }
    }
    write_atomic(&path, &render(body, app))?;
    Ok(Outcome::Installed)
}

/// Is this file one we wrote (marker present, body hashes to the recorded
/// value)? Used only to decide whether a legacy real directory in the Claude
/// tree may be migrated.
fn file_is_pristine(path: &Path, _body: &str) -> bool {
    // Only a regular file may be read: a FIFO/device/symlink would block the
    // caller (migration runs on the tray's startup path) or read somewhere
    // else. Mirrors the guard in `install_one`.
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {}
        _ => return false,
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    match parse_installed(&text) {
        Some((body, recorded)) => hex_sha256(body.as_bytes()) == recorded,
        None => false,
    }
}

/// The relative path from `from_dir` to `to` (both absolute), or `None` when
/// they do not share a root.
fn relative_path(from_dir: &Path, to: &Path) -> Option<PathBuf> {
    if !from_dir.is_absolute() || !to.is_absolute() {
        return None;
    }
    let from: Vec<_> = from_dir.components().collect();
    let target: Vec<_> = to.components().collect();
    // Different roots/drives cannot be expressed relatively (Windows: two
    // drives; both are `Prefix` components that never compare equal).
    if let (
        Some(std::path::Component::Prefix(a)),
        Some(std::path::Component::Prefix(b)),
    ) = (from.first(), target.first())
    {
        if a != b {
            return None;
        }
    }
    let mut common = 0;
    while common < from.len() && common < target.len() && from[common] == target[common] {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for c in &target[common..] {
        out.push(c.as_os_str());
    }
    Some(out)
}

fn make_link(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "symlinks unavailable",
        ))
    }
}

/// Put a discovery entry at `<claude>/<name>` pointing at `<agents>/<name>`.
fn ensure_link(
    claude_skills: &Path,
    agents_skills: &Path,
    name: &str,
    body: &str,
    app: &str,
) -> std::io::Result<LinkOutcome> {
    ensure_link_with(claude_skills, agents_skills, name, body, app, &make_link)
}

/// `make` is a seam: the tests inject a failing symlink to exercise the
/// copy-only fallback on platforms where symlinks always work.
fn ensure_link_with(
    claude_skills: &Path,
    agents_skills: &Path,
    name: &str,
    body: &str,
    app: &str,
    make: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<LinkOutcome> {
    let link = claude_skills.join(name);
    let shared = agents_skills.join(name);
    match std::fs::symlink_metadata(&link) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(claude_skills)?;
            // The relative form keeps the two trees movable together. Both are
            // under the home dir in the normal layout; a custom CLAUDE_CONFIG_DIR
            // elsewhere still gets a correct (longer) relative link.
            let target = relative_path(claude_skills, &shared).unwrap_or_else(|| shared.clone());
            match make(&target, &link) {
                Ok(()) => Ok(LinkOutcome::Created),
                Err(_) => {
                    // Windows without the privilege: a copy of the shared file
                    // is the next best thing; the shared layer stays the source.
                    std::fs::create_dir_all(&link)?;
                    write_atomic(&link.join("SKILL.md"), &render(body, app))?;
                    Ok(LinkOutcome::Copied)
                }
            }
        }
        Ok(meta) if meta.file_type().is_symlink() => {
            let dest = std::fs::read_link(&link)?;
            let resolved = if dest.is_absolute() {
                dest
            } else {
                claude_skills.join(dest)
            };
            let same = match (std::fs::canonicalize(&resolved), std::fs::canonicalize(&shared)) {
                (Ok(a), Ok(b)) => a == b,
                _ => resolved == shared,
            };
            if same {
                Ok(LinkOutcome::Ok)
            } else {
                Ok(LinkOutcome::KeptUserEdit("软链指向别处".into()))
            }
        }
        Ok(meta) if meta.is_dir() => {
            // A *pristine copy of ours* (the Windows-no-symlink fallback from
            // an earlier run, or a directory the migration could not move)
            // must be kept in sync rather than reported as a user edit.
            let skill_md = link.join("SKILL.md");
            let only_skill = std::fs::read_dir(&link)
                .map(|mut it| {
                    let mut n = 0usize;
                    let mut named_skill = false;
                    for e in it.by_ref().flatten() {
                        n += 1;
                        named_skill = e.file_name() == "SKILL.md";
                    }
                    n == 1 && named_skill
                })
                .unwrap_or(false);
            if only_skill
                && file_is_pristine(&skill_md, body)
                && shared.join("SKILL.md").exists()
            {
                // Create the replacement link under a temp name FIRST: the
                // pristine copy is only removed once a working link exists, so
                // a failed shared-layer write or a failed rename cannot lose a
                // usable copy.
                let target = relative_path(claude_skills, &shared).unwrap_or_else(|| shared.clone());
                let tmp_link = link.with_file_name(format!(
                    "{name}.link-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_nanos())
                ));
                match make(&target, &tmp_link) {
                    Ok(()) => {
                        let replaced = std::fs::remove_dir_all(&link).is_ok()
                            && std::fs::rename(&tmp_link, &link).is_ok();
                        if replaced {
                            return Ok(LinkOutcome::Created);
                        }
                        let _ = std::fs::remove_file(&tmp_link);
                        Ok(LinkOutcome::KeptUserEdit("替换副本失败".into()))
                    }
                    Err(_) => {
                        // Still no symlink privilege: refresh the copy (the
                        // directory stays until the atomic write succeeds).
                        write_atomic(&skill_md, &render(body, app))?;
                        Ok(LinkOutcome::Copied)
                    }
                }
            } else {
                Ok(LinkOutcome::KeptUserEdit("是真实目录".into()))
            }
        }
        Ok(_) => Ok(LinkOutcome::KeptUserEdit("不是目录".into())),
        Err(e) => Err(e),
    }
}

/// True when `dir` contains exactly one regular, pristine `SKILL.md` (the
/// shape our installer writes) and nothing else.
fn dir_is_only_pristine_skill(dir: &Path) -> bool {
    let mut entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return false,
    };
    let mut count = 0usize;
    let mut named_skill = false;
    for entry in entries.by_ref().flatten() {
        count += 1;
        if entry.file_name() == "SKILL.md" {
            named_skill = true;
        } else {
            return false;
        }
    }
    count == 1 && named_skill && file_is_pristine(&dir.join("SKILL.md"), "")
}

/// Remove a skill this tray used to install but no longer ships (`wg`, D78).
///
/// Only a pristine copy is touched: the shared directory must contain nothing
/// but a `SKILL.md` whose marker hashes to its body, and the Claude-side entry
/// must be a symlink into that shared directory or the same pristine copy. A
/// user-edited or foreign entry is kept (and logged). Returns log lines for the
/// tray log; the caller decides where to print them.
pub fn remove_legacy_skill(agents_skills: &Path, claude_skills: &Path, name: &str) -> Vec<String> {
    let mut log = Vec::new();
    let shared = agents_skills.join(name);
    let claude = claude_skills.join(name);

    match std::fs::symlink_metadata(&shared) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return log,
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            log.push(format!("legacy skill {name}: shared entry is not our directory; kept"));
            return log;
        }
        Err(e) => {
            log.push(format!("legacy skill {name}: cannot inspect {shared:?}: {e}"));
            return log;
        }
        Ok(_) => {}
    }
    if !dir_is_only_pristine_skill(&shared) {
        log.push(format!("legacy skill {name}: shared copy is edited; kept"));
        return log;
    }

    // Remove the Claude-side entry while the shared target still exists, so a
    // relative symlink can be resolved and compared.
    match std::fs::symlink_metadata(&claude) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(meta) if meta.file_type().is_symlink() => {
            let dest = std::fs::read_link(&claude)
                .map(|dest| {
                    if dest.is_absolute() {
                        dest
                    } else {
                        claude_skills.join(dest)
                    }
                })
                .ok();
            let ours = dest.map_or(false, |resolved| {
                match (
                    std::fs::canonicalize(&resolved),
                    std::fs::canonicalize(&shared),
                ) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => resolved == shared,
                }
            });
            if ours {
                let removed = remove_link(&claude);
                if removed {
                    log.push(format!("legacy skill {name}: removed Claude link"));
                } else {
                    log.push(format!("legacy skill {name}: could not remove Claude link"));
                }
            } else {
                log.push(format!("legacy skill {name}: link points elsewhere; kept"));
            }
        }
        Ok(meta) if meta.is_dir() => {
            if dir_is_only_pristine_skill(&claude) {
                if std::fs::remove_dir_all(&claude).is_ok() {
                    log.push(format!("legacy skill {name}: removed Claude copy"));
                } else {
                    log.push(format!("legacy skill {name}: could not remove Claude copy"));
                }
            } else {
                log.push(format!("legacy skill {name}: Claude entry is edited; kept"));
            }
        }
        Ok(_) => log.push(format!("legacy skill {name}: Claude entry is not ours; kept")),
        Err(e) => log.push(format!("legacy skill {name}: cannot inspect {claude:?}: {e}")),
    }

    match std::fs::remove_dir_all(&shared) {
        Ok(()) => log.push(format!("legacy skill {name}: removed shared copy")),
        Err(e) => log.push(format!("legacy skill {name}: could not remove shared copy: {e}")),
    }
    log
}

/// Remove a symlink to a directory (`remove_file` is not portable for that on
/// Windows).
fn remove_link(link: &Path) -> bool {
    #[cfg(windows)]
    {
        std::fs::remove_dir(link).is_ok()
    }
    #[cfg(not(windows))]
    {
        std::fs::remove_file(link).is_ok()
    }
}

/// Install everything the tray ships: the shared copy under `agents_skills`
/// (the source of truth) and a discovery symlink under `claude_skills`.
/// A legacy **pristine** real directory in the Claude tree is migrated into
/// the shared layer; anything else there is kept and reported.
pub fn install_all(agents_skills: &Path, claude_skills: &Path, app: &str) -> Vec<SkillResult> {
    for name in LEGACY_SKILLS {
        for line in remove_legacy_skill(agents_skills, claude_skills, name) {
            log_line_skill(&line);
        }
    }
    specs()
        .into_iter()
        .map(|(name, body)| {
            let mut migrated = false;
            let shared_file = agents_skills.join(name).join("SKILL.md");
            let claude_entry = claude_skills.join(name);
            if !shared_file.exists() {
                if let Ok(meta) = std::fs::symlink_metadata(&claude_entry) {
                    if meta.is_dir() && !meta.file_type().is_symlink() {
                        let legacy = claude_entry.join("SKILL.md");
                        if file_is_pristine(&legacy, body) {
                            match std::fs::create_dir_all(agents_skills).and_then(|()| {
                                std::fs::rename(&claude_entry, agents_skills.join(name))
                            }) {
                                Ok(()) => migrated = true,
                                Err(e) => {
                                    log_line_skill(&format!(
                                        "skill {name}: migration failed: {e}"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            let file = install_one(agents_skills, name, body, app)
                .map_err(|e| format!("{name}: {e}"))
                .map(|o| {
                    if migrated && !o.is_conflict() {
                        Outcome::Migrated
                    } else {
                        o
                    }
                });
            let link = ensure_link(claude_skills, agents_skills, name, body, app)
                .map_err(|e| format!("{name}: {e}"));
            SkillResult { name, file, link }
        })
        .collect()
}

fn log_line_skill(msg: &str) {
    // The tray's own logger lives in main; the library keeps this diagnostic
    // on stderr so it reaches tray.log either way.
    eprintln!("walgit-tray: {msg}");
}

/// One menu line for a whole pass.
pub fn summary(results: &[SkillResult]) -> String {
    results
        .iter()
        .map(SkillResult::label)
        .collect::<Vec<_>>()
        .join("；")
}

/// Auto-install is opt-out via a marker file in the tray's state dir.
pub fn auto_install_enabled(flag: &Path) -> bool {
    !flag.is_file()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn tmp() -> PathBuf {
        // Tests run in parallel: pid + nanos alone can collide.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "walgit-skill-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// (shared agents skills dir, claude discovery dir)
    fn pair() -> (PathBuf, PathBuf) {
        let root = tmp();
        (root.join("agents/skills"), root.join("claude/skills"))
    }

    fn find(results: &[SkillResult], name: &str) -> SkillResult {
        results.iter().find(|r| r.name == name).unwrap().clone()
    }

    fn shared_path(dir: &Path, name: &str) -> PathBuf {
        dir.join(name).join("SKILL.md")
    }

    #[test]
    fn installs_into_the_shared_layer_and_links_into_claude() {
        let (agents, claude) = pair();
        let results = install_all(&agents, &claude, "test-app");
        assert_eq!(results.len(), 1);
        for name in SKILLS {
            let r = find(&results, name);
            assert_eq!(r.file.as_ref().unwrap(), &Outcome::Installed, "{name}");
            assert!(
                matches!(r.link.as_ref().unwrap(), LinkOutcome::Created),
                "{name}: {:?}",
                r.link
            );
            let text = std::fs::read_to_string(shared_path(&agents, name)).unwrap();
            assert!(text.contains("app=test-app"), "{name}");
        }
        assert!(std::fs::read_to_string(shared_path(&agents, "walgit-instances"))
            .unwrap()
            .contains("walgit instance add"));
        assert!(std::fs::read_to_string(shared_path(&agents, "walgit-instances"))
            .unwrap()
            .contains("walgit instance add"));

        // The Claude entry is a relative symlink to the shared directory.
        let link = claude.join("walgit-instances");
        let meta = std::fs::symlink_metadata(&link).unwrap();
        assert!(meta.file_type().is_symlink(), "claude entry is not a symlink");
        let target = std::fs::read_link(&link).unwrap();
        assert!(target.is_relative(), "{target:?}");
        assert_eq!(
            std::fs::canonicalize(&link).unwrap(),
            std::fs::canonicalize(agents.join("walgit-instances")).unwrap()
        );

        // Second run: nothing to do.
        for r in install_all(&agents, &claude, "test-app") {
            assert_eq!(r.file.as_ref().unwrap(), &Outcome::UpToDate, "{}", r.name);
            assert_eq!(r.link.as_ref().unwrap(), &LinkOutcome::Ok, "{}", r.name);
        }
    }

    #[test]
    fn migrates_a_pristine_real_directory_into_the_shared_layer() {
        let (agents, claude) = pair();
        std::fs::create_dir_all(claude.join("walgit-instances")).unwrap();
        // What the first tray version wrote: a pristine file in the real dir.
        std::fs::write(
            claude.join("walgit-instances").join("SKILL.md"),
            render(INSTANCES_BODY, "previous-app"),
        )
        .unwrap();

        let r = find(&install_all(&agents, &claude, "test-app"), "walgit-instances");
        assert_eq!(r.file.as_ref().unwrap(), &Outcome::Migrated);
        assert!(shared_path(&agents, "walgit-instances").exists());
        let meta = std::fs::symlink_metadata(claude.join("walgit-instances")).unwrap();
        assert!(meta.file_type().is_symlink());
        assert_eq!(
            std::fs::canonicalize(claude.join("walgit-instances")).unwrap(),
            std::fs::canonicalize(agents.join("walgit-instances")).unwrap()
        );
    }

    #[test]
    fn a_real_directory_that_is_not_ours_is_kept() {
        let (agents, claude) = pair();
        std::fs::create_dir_all(claude.join("walgit-instances")).unwrap();
        std::fs::write(claude.join("walgit-instances").join("SKILL.md"), "hand written").unwrap();
        let r = find(&install_all(&agents, &claude, "test-app"), "walgit-instances");
        assert!(r.link.as_ref().unwrap().is_conflict(), "{:?}", r.link);
        assert_eq!(
            std::fs::read_to_string(claude.join("walgit-instances").join("SKILL.md")).unwrap(),
            "hand written"
        );
        // The shared layer is still installed for other clients.
        assert!(shared_path(&agents, "walgit-instances").exists());
    }

    #[test]
    fn a_symlink_pointing_elsewhere_is_kept() {
        let (agents, claude) = pair();
        std::fs::create_dir_all(&claude).unwrap();
        #[cfg(unix)]
        let elsewhere = tmp();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, claude.join("walgit-instances")).unwrap();
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(claude.join("walgit-instances")).unwrap();
            std::fs::write(claude.join("walgit-instances").join("SKILL.md"), "hand written").unwrap();
        }
        let r = find(&install_all(&agents, &claude, "test-app"), "walgit-instances");
        assert!(r.link.as_ref().unwrap().is_conflict(), "{:?}", r.link);
    }

    #[test]
    fn updates_an_older_pristine_shared_copy() {
        for name in SKILLS {
            let (agents, _claude) = pair();
            std::fs::create_dir_all(agents.join(name)).unwrap();
            let old_body = "old body";
            let old = format!(
                "{old_body}\n{MARKER_PREFIX}{}; app=0.0.1 -->\n",
                hex_sha256(old_body.as_bytes())
            );
            std::fs::write(shared_path(&agents, name), &old).unwrap();
            let out = install_one(&agents, name, body_of(name), "test-app").unwrap();
            assert_eq!(out, Outcome::Updated, "{name}");
        }
    }

    fn body_of(_name: &str) -> &'static str {
        INSTANCES_BODY
    }

    #[test]
    fn never_overwrites_user_edits_or_foreign_files() {
        for name in SKILLS {
            let (agents, _claude) = pair();
            std::fs::create_dir_all(agents.join(name)).unwrap();
            let edited_body = "my own notes";
            let edited = format!(
                "{edited_body}\n{MARKER_PREFIX}{}; app=0.0.1 -->\n",
                hex_sha256(b"the body we shipped earlier")
            );
            std::fs::write(shared_path(&agents, name), &edited).unwrap();
            let out = install_one(&agents, name, body_of(name), "test-app").unwrap();
            assert!(out.is_conflict(), "{name}: {out:?}");
            assert_eq!(std::fs::read_to_string(shared_path(&agents, name)).unwrap(), edited);

            let (agents2, _c2) = pair();
            std::fs::create_dir_all(agents2.join(name)).unwrap();
            std::fs::write(shared_path(&agents2, name), "hand written\n").unwrap();
            assert!(install_one(&agents2, name, body_of(name), "test-app")
                .unwrap()
                .is_conflict());
        }
    }

    #[test]
    fn trailing_blank_lines_are_not_a_user_edit() {
        let (agents, _claude) = pair();
        install_all(&agents, &_claude, "test-app");
        let p = shared_path(&agents, "walgit-instances");
        let mut text = std::fs::read_to_string(&p).unwrap();
        text.push_str("\n\n");
        std::fs::write(&p, &text).unwrap();
        assert_eq!(
            install_one(&agents, "walgit-instances", INSTANCES_BODY, "test-app").unwrap(),
            Outcome::UpToDate
        );
    }

    #[test]
    fn a_new_app_marker_refreshes_without_touching_the_body() {
        let (agents, _claude) = pair();
        install_all(&agents, &_claude, "test-app");
        assert_eq!(
            install_one(&agents, "walgit-instances", INSTANCES_BODY, "next-app").unwrap(),
            Outcome::Updated
        );
        assert!(std::fs::read_to_string(shared_path(&agents, "walgit-instances"))
            .unwrap()
            .contains("app=next-app"));
    }

    #[test]
    fn a_non_utf8_file_is_reported_not_overwritten() {
        let (agents, _claude) = pair();
        std::fs::create_dir_all(agents.join("walgit-instances")).unwrap();
        std::fs::write(shared_path(&agents, "walgit-instances"), [0xff, 0xfe, 0x00]).unwrap();
        assert!(install_one(&agents, "walgit-instances", INSTANCES_BODY, "test-app").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_shared_directory_is_never_followed() {
        for name in SKILLS {
            let (agents, _claude) = pair();
            let outside = tmp();
            std::fs::create_dir_all(&agents).unwrap();
            std::os::unix::fs::symlink(&outside, agents.join(name)).unwrap();
            let out = install_one(&agents, name, body_of(name), "test-app").unwrap();
            assert!(out.is_conflict(), "{name}: {out:?}");
            assert!(!outside.join("SKILL.md").exists(), "{name}: write escaped");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_shared_file_is_never_followed() {
        let (agents, _claude) = pair();
        std::fs::create_dir_all(agents.join("walgit-instances")).unwrap();
        let target = tmp().join("elsewhere.md");
        std::fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, shared_path(&agents, "walgit-instances")).unwrap();
        assert!(install_one(&agents, "walgit-instances", INSTANCES_BODY, "test-app")
            .unwrap()
            .is_conflict());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }

    #[test]
    fn touches_nothing_else_and_respects_the_opt_out_flag() {
        let (agents, claude) = pair();
        std::fs::create_dir_all(agents.join("other-skill")).unwrap();
        std::fs::write(agents.join("other-skill").join("SKILL.md"), "keep me").unwrap();
        install_all(&agents, &claude, "test-app");
        assert_eq!(
            std::fs::read_to_string(agents.join("other-skill").join("SKILL.md")).unwrap(),
            "keep me"
        );
        let flag = tmp().join("skill-autoupdate-off");
        assert!(auto_install_enabled(&flag));
        std::fs::write(&flag, "").unwrap();
        assert!(!auto_install_enabled(&flag));
    }

    #[test]
    fn the_summary_names_each_skill_and_both_layers() {
        let (agents, claude) = pair();
        let text = summary(&install_all(&agents, &claude, "test-app"));
        assert!(text.contains("walgit-instances"));
        assert!(text.contains("walgit-instances"));
        assert!(text.contains("已链接"));
    }

    #[cfg(unix)]
    #[test]
    fn migration_never_reads_a_fifo_in_the_claude_tree() {
        let (agents, claude) = pair();
        std::fs::create_dir_all(claude.join("walgit-instances")).unwrap();
        let fifo = claude.join("walgit-instances").join("SKILL.md");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        let r = find(&install_all(&agents, &claude, "test-app"), "walgit-instances");
        // The FIFO is left alone; the shared layer is still installed.
        assert!(r.link.as_ref().unwrap().is_conflict(), "{:?}", r.link);
        assert!(shared_path(&agents, "walgit-instances").exists());
        let _ = std::fs::remove_file(&fifo);
    }

    #[test]
    fn a_pristine_copy_directory_is_updated_not_reported() {
        let (agents, claude) = pair();
        // A copy-only directory, as the Windows fallback leaves behind.
        std::fs::create_dir_all(claude.join("walgit-instances")).unwrap();
        std::fs::write(
            claude.join("walgit-instances").join("SKILL.md"),
            render(INSTANCES_BODY, "previous-app"),
        )
        .unwrap();
        // Shared layer already exists, so no migration path applies.
        std::fs::create_dir_all(agents.join("walgit-instances")).unwrap();
        std::fs::write(shared_path(&agents, "walgit-instances"), render(INSTANCES_BODY, "old")).unwrap();
        let r = find(&install_all(&agents, &claude, "test-app"), "walgit-instances");
        assert!(!r.link.as_ref().unwrap().is_conflict(), "{:?}", r.link);
        // On unix the symlink replaces the copy; a copy-only platform would
        // refresh it (Copied) — either way it is not a user conflict.
        let link_text = std::fs::read_to_string(claude.join("walgit-instances").join("SKILL.md")).ok();
        if let Some(text) = link_text {
            assert!(text.contains("app=test-app"), "{text}");
        }
    }

    #[test]
    fn a_failing_symlink_falls_back_to_an_updatable_copy() {
        let (agents, claude) = pair();
        std::fs::create_dir_all(&claude).unwrap();
        // The shared layer is installed first (as in install_all), so the
        // copy may later be replaced.
        install_one(&agents, "walgit-instances", INSTANCES_BODY, "test-app").unwrap();
        let failing = |_t: &Path, _l: &Path| -> std::io::Result<()> {
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "no symlink"))
        };
        let out = ensure_link_with(&claude, &agents, "walgit-instances", INSTANCES_BODY, "test-app", &failing).unwrap();
        assert_eq!(out, LinkOutcome::Copied);
        let copy = claude.join("walgit-instances").join("SKILL.md");
        assert!(std::fs::read_to_string(&copy).unwrap().contains("app=test-app"));
        // A second pass with the same failing seam refreshes, never conflicts.
        let out = ensure_link_with(&claude, &agents, "walgit-instances", INSTANCES_BODY, "next-app", &failing).unwrap();
        assert_eq!(out, LinkOutcome::Copied);
        assert!(std::fs::read_to_string(&copy).unwrap().contains("app=next-app"));
    }

    // Unix path semantics; the Windows drive case is asserted in the block.
    #[cfg(not(windows))]
    #[test]
    fn the_relative_link_matches_the_documented_shape() {
        let from = PathBuf::from("/home/me/.claude/skills");
        let to = PathBuf::from("/home/me/.agents/skills");
        assert_eq!(
            relative_path(&from, &to).unwrap(),
            PathBuf::from("../../.agents/skills")
        );
        // A custom config dir elsewhere still gets a correct relative path.
        let from = PathBuf::from("/opt/cfg/skills");
        let to = PathBuf::from("/home/me/.agents/skills");
        assert_eq!(
            relative_path(&from, &to).unwrap(),
            PathBuf::from("../../../home/me/.agents/skills")
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_relative_link_rejects_different_windows_drives() {
        let from = PathBuf::from(r"C:\Users\me\.claude\skills");
        let to = PathBuf::from(r"D:\agents\skills");
        assert!(relative_path(&from, &to).is_none(), "different drives");
    }

    // `/tmp/...` and `/home/...` are Unix shapes; Windows resolves rooted
    // paths against the current drive and joins with backslashes.
    #[cfg(not(windows))]
    #[test]
    fn the_shared_and_config_dirs_follow_absolute_overrides_only() {
        use std::ffi::OsStr;
        let abs = skills_dir_from(
            Some(OsStr::new("/tmp/claude-config")),
            Some(OsStr::new("/home/me")),
        )
        .unwrap();
        assert_eq!(abs, PathBuf::from("/tmp/claude-config").join("skills"));
        let rel = skills_dir_from(
            Some(OsStr::new("relative/config")),
            Some(OsStr::new("/home/me")),
        )
        .unwrap();
        assert_eq!(rel, PathBuf::from("/home/me").join(".claude").join("skills"));

        let shared = agents_skills_dir_from(
            Some(OsStr::new("/tmp/agents-home")),
            Some(OsStr::new("/home/me")),
        )
        .unwrap();
        assert_eq!(shared, PathBuf::from("/tmp/agents-home").join("skills"));
        let shared = agents_skills_dir_from(None, Some(OsStr::new("/home/me"))).unwrap();
        assert_eq!(shared, PathBuf::from("/home/me").join(".agents").join("skills"));
        assert!(agents_skills_dir_from(None, None).is_none());
    }

    /// The tray used to ship a `wg` skill. A pristine installed copy must be
    /// removed on upgrade, from both the shared and the Claude layer.
    #[test]
    fn removes_a_pristine_legacy_wg_skill() {
        let (agents, claude) = pair();
        let legacy = "# wg skill\nold body\n";
        std::fs::create_dir_all(agents.join("wg")).unwrap();
        std::fs::write(shared_path(&agents, "wg"), render(legacy, "previous-app")).unwrap();
        std::fs::create_dir_all(&claude).unwrap();
        #[cfg(unix)]
        {
            let target = format!("../../agents/skills/{}", "wg");
            std::os::unix::fs::symlink(target, claude.join("wg")).unwrap();
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(claude.join("wg")).unwrap();
            std::fs::write(claude.join("wg").join("SKILL.md"), render(legacy, "previous-app"))
                .unwrap();
        }

        let log = remove_legacy_skill(&agents, &claude, "wg");
        assert!(!agents.join("wg").exists(), "{log:?}");
        assert!(std::fs::symlink_metadata(claude.join("wg")).is_err(), "{log:?}");
    }

    /// A user edit or a foreign file in either layer is never deleted.
    #[test]
    fn keeps_a_user_edited_legacy_wg_skill() {
        let (agents, claude) = pair();
        std::fs::create_dir_all(agents.join("wg")).unwrap();
        std::fs::write(shared_path(&agents, "wg"), "my own wg notes\n").unwrap();
        let log = remove_legacy_skill(&agents, &claude, "wg");
        assert!(agents.join("wg").exists(), "{log:?}");
        assert_eq!(
            std::fs::read_to_string(shared_path(&agents, "wg")).unwrap(),
            "my own wg notes\n"
        );
    }

    /// A pristine shared copy with a user-edited Claude directory keeps both.
    #[test]
    fn keeps_a_foreign_claude_entry_when_removing_the_shared_legacy_copy() {
        let (agents, claude) = pair();
        let legacy = "# wg skill\n";
        std::fs::create_dir_all(agents.join("wg")).unwrap();
        std::fs::write(shared_path(&agents, "wg"), render(legacy, "previous-app")).unwrap();
        std::fs::create_dir_all(claude.join("wg")).unwrap();
        std::fs::write(claude.join("wg").join("SKILL.md"), "hand written").unwrap();

        let log = remove_legacy_skill(&agents, &claude, "wg");
        assert!(!agents.join("wg").exists(), "{log:?}");
        assert_eq!(
            std::fs::read_to_string(claude.join("wg").join("SKILL.md")).unwrap(),
            "hand written"
        );
    }

    /// `install_all` performs the cleanup as part of the normal upgrade pass.
    #[test]
    fn an_upgrade_removes_the_legacy_wg_skill() {
        let (agents, claude) = pair();
        std::fs::create_dir_all(agents.join("wg")).unwrap();
        std::fs::write(shared_path(&agents, "wg"), render("# wg\n", "previous-app")).unwrap();
        let results = install_all(&agents, &claude, "test-app");
        assert_eq!(results.len(), 1);
        assert!(!agents.join("wg").exists());
        assert!(shared_path(&agents, "walgit-instances").exists());
    }
}
