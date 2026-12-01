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

const INSTANCES_BODY: &str = r#"---
name: walgit-instances
description: 配置、注册、启停与排障本机 walgit 实例（~/.walgit/instances.toml；walgit instance / walgit service --instance）。当用户要新增、迁移或启停 walgit 实例、让实例指向某个 S3/rustfs/R2 桶，或托盘里的实例行异常时使用。
---

# walgit 实例（本机服务）

一个**实例**就是本机上的一个 walgit 服务进程：一份 `walgit.toml`、一个监听
地址、一个状态目录（pidfile + server.log）。所有实例一律平等，由
`~/.walgit/instances.toml` 登记，托盘和 `walgit service --instance` 都读它。

注意区分两套注册表：

- **host instance**（本技能）——本机跑的**服务**：`~/.walgit/instances.toml`，
  由 `walgit instance` 管理。
- **client profile**（`wg`）——客户端连哪台服务器/用哪个账户：
  `${XDG_CONFIG_HOME:-~/.config}/walgit/client-instances.toml`，由
  `wg instance` 管理。两者互不双写。

## 注册表格式

```toml
[[instance]]
name = "local"                          # [A-Za-z0-9._-]，首字符字母数字，不能是 . / ..
config = "/Users/me/.walgit/local/walgit.toml"   # 绝对路径
state_dir = "/Users/me/.walgit/instances/local"  # 可选；默认 <部署目录>/instances/<name>
port = 8081                             # 可选；与 config 的 listen 对照，漂移即报错
bucket = "teams-acme"                   # 可选标签，只给人看
```

约束（`walgit instance add` 会校验）：config/state_dir 必须绝对；两个实例不得
共用 config、监听地址或 `[cache]` 目录；state_dir 不能是部署目录本身。

## 命令

```bash
walgit instance add <name> --config-file <walgit.toml> [--port N] [--bucket B]
walgit instance list [--format json]     # 托盘读这个；JSON 含 listen/backend/error
walgit instance show <name>
walgit instance remove <name> [--force]  # 运行中需先 stop；--force 跳过检查
walgit instance reset                    # 注册表损坏：挪到 .broken-<ts>，不删除
walgit service --instance <name> start|stop|status|restart
```

`status` 在 macOS/Linux 上未运行会返回非零；Windows 由任务计划程序承载，
`service --instance` 被明确拒绝（多实例需要每实例独立任务，未实现）。

## 让实例指向对象存储

```toml
# <实例配置>/walgit.toml
[store]
backend = "s3"
bucket = "walgit"                 # 物理桶名
# endpoint / region / path-style 按 [store.s3] 的约定写（见 walgit.example.toml）

[server]
listen = "127.0.0.1:8081"
public_url = "http://127.0.0.1:8081"
auto_create_on_push = true

[cache]
dir = "~/.walgit/instances/<name>/cache"   # 每实例独立；共用会互相驱逐裸库
```

凭据**不进 config**：启动实例时读取 `<state_dir>/.r2-credentials`
（KEY=VALUE，第一条生效；`export ` 前缀可容忍），没有/为空才回退部署目录同名
文件。文件权限 0600，别写进仓库或对话。

```bash
# <state_dir>/.r2-credentials，0600
AWS_ACCESS_KEY_ID=...
AWS_SECRET_ACCESS_KEY=...
```

## 自助注册（客户端侧，不是本机实例）

agent 用 `wgr_` token 时走 `wg` 的 client profile：

```bash
wg instance add local --url http://127.0.0.1:8081 --default-account agent-x
wg auth register --instance local --account agent-x --namespace agent-my-org --repo <checkout>
wg auth status --instance local
```

服务端需要 `[server.auth.registration]` 开启（见 docs/REGISTRATION.md）。

## 常见故障

- **端口漂移**：`instance list` 显示 `unavailable`/`declares port` —— 注册表里的
  `port` 与实际 config 的 `listen` 不一致；改注册表或 config 使两者一致。
- **pidfile**：`service --instance <n> stop` 报“not a walgit process”拒绝发信号——
  pidfile 陈旧或对不上；确认没有该实例的服务后删 `<state_dir>/walgit.pid`。
- **注册表损坏**：`instance list` 报解析错误 → `walgit instance reset` 挪走坏文件，
  再重新 `add`。
- **healthz 无响应**：状态行“运行中 · /healthz 无响应”= 进程在但卡住；看
  `<state_dir>/server.log`，必要时 stop/start。
- **迁移旧单实例**：托盘空注册表时提供“导入默认配置为实例…”；等价 CLI 为
  `walgit service stop` → `walgit instance add default --config-file <旧 walgit.toml>`
  → `walgit service --instance default start`。
"#;
pub fn specs() -> [(&'static str, &'static str); 2] {
    [("walgit-instances", INSTANCES_BODY), ("wg", WG_BODY)]
}

/// Where Claude Code keeps per-user skills, following its own conventions:
/// `CLAUDE_CONFIG_DIR` when set, else `~/.claude` (`%USERPROFILE%\.claude` on
/// Windows).
pub fn claude_skills_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("skills"));
        }
    }
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    }?;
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

/// Install/update one skill under `skills_dir`. Never touches anything
/// outside `<skills_dir>/<name>/`.
pub fn install_one(skills_dir: &Path, name: &str, body: &str, app: &str) -> std::io::Result<Outcome> {
    let skill_dir = skills_dir.join(name);
    let path = skill_dir.join("SKILL.md");

    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Ok(Outcome::KeptUserEdit("是符号链接".into()));
        }
        let text = std::fs::read_to_string(&path)?;
        if text == render(body, app) {
            return Ok(Outcome::UpToDate);
        }
        // Identical body but a different app marker: refresh the marker.
        if let Some((installed_body, _)) = parse_installed(&text) {
            if installed_body == canonical(body) {
                std::fs::write(&path, render(body, app))?;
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
                std::fs::write(&path, render(body, app))?;
                return Ok(Outcome::Updated);
            }
        }
    }

    std::fs::create_dir_all(&skill_dir)?;
    std::fs::write(&path, render(body, app))?;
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
}
