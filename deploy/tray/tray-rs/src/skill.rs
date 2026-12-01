//! The tray-managed Claude Code skills.
//!
//! On startup (unless opted out) the tray installs two global skills into the
//! user's Claude config directory so agents know how to drive a walgit host:
//!
//! * `walgit-instances` — host instances: registry, `walgit instance`, service
//!   control, S3/R2 configuration, troubleshooting;
//! * `wg` — the collaboration client, embedded verbatim from the repo's
//!   `skills/wg/SKILL.md` at build time (no second copy to drift, no runtime
//!   dependency on the checkout).
//!
//! It owns exactly `<skills>/<name>/SKILL.md` for those two names and nothing
//! else. Update rules:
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

pub const SKILLS: [&str; 2] = ["walgit-instances", "wg"];

const MARKER_PREFIX: &str = "<!-- walgit-tray-skill: sha256=";

/// The collaboration skill ships with the repository and is bundled at build
/// time; the app never reads a checkout at runtime.
const WG_BODY: &str = include_str!("../../../../skills/wg/SKILL.md");

const INSTANCES_BODY: &str = include_str!("../../../../skills/walgit-instances/SKILL.md");
pub fn specs() -> [(&'static str, &'static str); 2] {
    [("walgit-instances", INSTANCES_BODY), ("wg", WG_BODY)]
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

/// What one skill's install pass did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    Updated,
    UpToDate,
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

/// Install everything the tray ships. Returns one outcome per skill, in
/// `specs()` order; a failure in one does not abort the other.
pub fn install_all(
    skills_dir: &Path,
    app: &str,
) -> Vec<(&'static str, Result<Outcome, String>)> {
    specs()
        .into_iter()
        .map(|(name, body)| {
            (
                name,
                install_one(skills_dir, name, body, app).map_err(|e| format!("{name}: {e}")),
            )
        })
        .collect()
}

/// One menu line for a whole pass.
pub fn summary(results: &[(&str, Result<Outcome, String>)]) -> String {
    results
        .iter()
        .map(|(name, r)| match r {
            Ok(o) => format!("{name}: {}", o.label()),
            Err(e) => format!("{name}: 失败（{e}）"),
        })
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

    fn tmp() -> std::path::PathBuf {
        // Tests run in parallel: pid + nanos alone can collide, which made the
        // "user edit" test flaky once.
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

    fn path_of(dir: &Path, name: &str) -> PathBuf {
        dir.join(name).join("SKILL.md")
    }

    fn install_both(dir: &Path) -> Vec<(&'static str, Result<Outcome, String>)> {
        install_all(dir, "test-app")
    }

    #[test]
    fn installs_both_skills_when_missing_and_is_idempotent() {
        let dir = tmp();
        let first = install_both(&dir);
        assert_eq!(first.len(), 2);
        for (name, r) in &first {
            assert_eq!(r.as_ref().unwrap(), &Outcome::Installed, "{name}");
        }
        let instances = std::fs::read_to_string(path_of(&dir, "walgit-instances")).unwrap();
        assert!(instances.contains("walgit instance add"));
        assert!(instances.contains("app=test-app"));
        let wg = std::fs::read_to_string(path_of(&dir, "wg")).unwrap();
        assert!(wg.contains("name: wg"), "the repo's wg skill is embedded verbatim");
        assert!(wg.contains("wg collab"));
        for (name, r) in install_both(&dir) {
            assert_eq!(r.unwrap(), Outcome::UpToDate, "{name}");
        }
    }

    #[test]
    fn updates_an_older_pristine_copy_of_each_skill() {
        for name in SKILLS {
            let dir = tmp();
            std::fs::create_dir_all(dir.join(name)).unwrap();
            let old_body = "old body";
            let old = format!("{old_body}\n{MARKER_PREFIX}{}; app=0.0.1 -->\n", hex_sha256(old_body.as_bytes()));
            std::fs::write(path_of(&dir, name), &old).unwrap();
            let results = install_both(&dir);
            let out = results
                .iter()
                .find(|(n, _)| *n == name)
                .unwrap()
                .1
                .clone()
                .unwrap();
            assert_eq!(out, Outcome::Updated, "{name}");
        }
    }

    #[test]
    fn never_overwrites_user_edits_or_foreign_files() {
        for name in SKILLS {
            let dir = tmp();
            std::fs::create_dir_all(dir.join(name)).unwrap();
            let edited_body = "my own notes";
            // The marker records what we wrote; the body no longer matches it.
            let edited = format!(
                "{edited_body}\n{MARKER_PREFIX}{}; app=0.0.1 -->\n",
                hex_sha256(b"the body we shipped earlier")
            );
            std::fs::write(path_of(&dir, name), &edited).unwrap();
            let out = install_all(&dir, "test-app")
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap()
                .1
                .unwrap();
            assert!(out.is_conflict(), "{name}: {out:?}");
            assert_eq!(std::fs::read_to_string(path_of(&dir, name)).unwrap(), edited);

            // An edit appended *after* the marker is not ours either.
            let dir3 = tmp();
            std::fs::create_dir_all(dir3.join(name)).unwrap();
            let pristine = std::fs::read_to_string(path_of(&dir, name)).unwrap();
            std::fs::write(
                path_of(&dir3, name),
                format!("{pristine}\nappended by the user\n"),
            )
            .unwrap();
            let out = install_all(&dir3, "test-app")
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap()
                .1
                .unwrap();
            assert!(out.is_conflict(), "{name}: {out:?}");
            let kept = std::fs::read_to_string(path_of(&dir3, name)).unwrap();
            assert!(kept.ends_with("appended by the user\n"));

            let dir2 = tmp();
            std::fs::create_dir_all(dir2.join(name)).unwrap();
            std::fs::write(path_of(&dir2, name), "hand written\n").unwrap();
            let out = install_all(&dir2, "test-app")
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap()
                .1
                .unwrap();
            assert!(out.is_conflict(), "{name}: {out:?}");
        }
    }

    #[test]
    fn touches_nothing_else_and_respects_the_opt_out_flag() {
        let dir = tmp();
        std::fs::create_dir_all(dir.join("other-skill")).unwrap();
        std::fs::write(dir.join("other-skill").join("SKILL.md"), "keep me").unwrap();
        install_both(&dir);
        assert_eq!(
            std::fs::read_to_string(dir.join("other-skill").join("SKILL.md")).unwrap(),
            "keep me"
        );

        let flag = dir.join("skill-autoupdate-off");
        assert!(auto_install_enabled(&flag));
        std::fs::write(&flag, "").unwrap();
        assert!(!auto_install_enabled(&flag));
    }

    #[test]
    fn the_summary_names_each_skill() {
        let results = install_both(&tmp());
        let text = summary(&results);
        assert!(text.contains("walgit-instances"));
        assert!(text.contains("wg"));
    }

    #[test]
    fn a_symlinked_skill_directory_is_never_followed() {
        for name in SKILLS {
            let root = tmp();
            let outside = tmp();
            let dir = root.join("skills");
            std::fs::create_dir_all(&dir).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&outside, dir.join(name)).unwrap();
            #[cfg(not(unix))]
            return;
            let out = install_all(&dir, "test-app")
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap()
                .1
                .unwrap();
            assert!(out.is_conflict(), "{name}: {out:?}");
            assert!(
                !outside.join("SKILL.md").exists(),
                "{name}: write escaped through the symlink"
            );
        }
    }

    #[test]
    fn a_symlinked_skill_file_is_never_followed() {
        let dir = tmp();
        std::fs::create_dir_all(dir.join("wg")).unwrap();
        let target = tmp().join("elsewhere.md");
        std::fs::write(&target, "keep").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dir.join("wg").join("SKILL.md")).unwrap();
        #[cfg(not(unix))]
        return;
        let out = install_one(&dir, "wg", WG_BODY, "test-app").unwrap();
        assert!(out.is_conflict(), "{out:?}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }

    #[test]
    fn a_new_app_marker_refreshes_without_touching_the_body() {
        let dir = tmp();
        install_both(&dir);
        let out = install_one(&dir, "walgit-instances", INSTANCES_BODY, "next-app").unwrap();
        assert_eq!(out, Outcome::Updated);
        let text = std::fs::read_to_string(path_of(&dir, "walgit-instances")).unwrap();
        assert!(text.contains("app=next-app"));
    }

    #[test]
    fn trailing_blank_lines_are_not_a_user_edit() {
        let dir = tmp();
        install_both(&dir);
        let p = path_of(&dir, "wg");
        let mut text = std::fs::read_to_string(&p).unwrap();
        text.push_str("\n\n");
        std::fs::write(&p, &text).unwrap();
        let out = install_one(&dir, "wg", WG_BODY, "test-app").unwrap();
        assert_eq!(out, Outcome::UpToDate);
    }

    #[test]
    fn a_non_utf8_file_is_reported_not_overwritten() {
        let dir = tmp();
        std::fs::create_dir_all(dir.join("wg")).unwrap();
        std::fs::write(path_of(&dir, "wg"), [0xff, 0xfe, 0x00]).unwrap();
        let out = install_one(&dir, "wg", WG_BODY, "test-app");
        assert!(out.is_err(), "non-UTF-8 must surface as an error");
    }

    #[test]
    fn the_skills_dir_follows_absolute_config_dir_only() {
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
        assert_eq!(
            rel,
            PathBuf::from("/home/me").join(".claude").join("skills")
        );
        let home = skills_dir_from(None, Some(OsStr::new("/home/me"))).unwrap();
        assert_eq!(
            home,
            PathBuf::from("/home/me").join(".claude").join("skills")
        );
        assert!(skills_dir_from(None, None).is_none());
    }
}
