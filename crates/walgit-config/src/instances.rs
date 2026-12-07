//! The multi-instance registry (`~/.walgit/instances.toml`) — **host**
//! instances (the servers this machine runs), not `wg` client profiles.
//!
//! Each entry names an instance, the `walgit.toml` it runs from, its state
//! directory (pidfile + log), its declared port and the bucket it serves. The
//! registry only points at configuration — it never carries or rewrites the
//! configuration content (the tray's hard rule). `wg`'s `client-instances.toml`
//! describes remote servers from the client side; the two are separate
//! documents and never double-written.
//!
//! ```toml
//! [[instance]]
//! name = "local"
//! config = "/Users/me/.walgit/local/walgit.toml"
//! state_dir = "/Users/me/.walgit/instances/local"   # optional
//! port = 8080                                        # optional declaration
//! bucket = "walgit-local"                            # optional label
//! ```

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::Config;

/// One managed instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceSpec {
    /// Registry name: 1..=64 of `[A-Za-z0-9._-]`, first char alphanumeric,
    /// not `.`/`..`. The name becomes a path segment under `instances/`.
    pub name: String,
    /// The `walgit.toml` this instance runs from (absolute).
    pub config: PathBuf,
    /// Pidfile + log directory (absolute). Defaults to
    /// `<deploy home>/instances/<name>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_dir: Option<PathBuf>,
    /// The port the instance is expected to listen on (checked against the
    /// config when the instance is listed or started, so drift is loud).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// An operator label (the bucket this instance serves); never read by the
    /// server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
}

impl InstanceSpec {
    pub fn state_dir(&self) -> PathBuf {
        self.state_dir.clone().unwrap_or_else(|| {
            crate::deploy_home()
                .join("instances")
                .join(registry_segment(&self.name))
        })
    }

    pub fn pid_path(&self) -> PathBuf {
        self.state_dir().join("walgit.pid")
    }

    pub fn log_path(&self) -> PathBuf {
        self.state_dir().join("server.log")
    }

    /// The config **document**, deliberately without `WALGIT__*` environment
    /// overrides: what an instance will bind is its file, not whatever the
    /// caller's shell exported (I2).
    fn document(&self) -> Result<Config> {
        let text = std::fs::read_to_string(&self.config)
            .with_context(|| format!("reading {}", self.config.display()))?;
        Config::parse_document(&text)
            .with_context(|| format!("parsing {}", self.config.display()))
    }

    /// The address the instance's config binds, cross-checked against the
    /// declared `port`.
    pub fn listen(&self) -> Result<SocketAddr> {
        let listen = self.document()?.server.listen;
        if let Some(port) = self.port
            && port != listen.port()
        {
            bail!(
                "instance {:?} declares port {port} but {} listens on {}",
                self.name,
                self.config.display(),
                listen
            );
        }
        Ok(listen)
    }

    /// The cache directory the config uses (one bare repo per repo id lives
    /// there; two instances sharing it would evict each other's state).
    pub fn cache_dir(&self) -> Result<PathBuf> {
        Ok(crate::expand_tilde(&self.document()?.cache.dir))
    }
}

/// The whole registry file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceRegistry {
    #[serde(default, rename = "instance")]
    pub instances: Vec<InstanceSpec>,
}

impl InstanceRegistry {
    pub fn default_path() -> PathBuf {
        crate::deploy_home().join("instances.toml")
    }

    /// Load the registry; a missing file is an empty registry (the legacy
    /// single-instance deployment has none).
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let reg: Self = toml::from_str(&text)
            .with_context(|| format!("parsing {} (one [[instance]] table per instance)", path.display()))?;
        reg.validate()?;
        Ok(reg)
    }

    /// Write the registry. A lock file makes a concurrent `instance add` fail
    /// instead of silently losing one edit; the lock is removed on drop.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let _lock = RegistryLock::acquire(path)?;
        let text = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    /// Move a broken registry aside (nothing is deleted), so a fresh one can
    /// be written without hand-editing.
    pub fn quarantine(path: &Path) -> Result<PathBuf> {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let aside = path.with_extension(format!("toml.broken-{ts}"));
        std::fs::rename(path, &aside)
            .with_context(|| format!("moving {} to {}", path.display(), aside.display()))?;
        Ok(aside)
    }

    /// Fail closed on anything that would make two instances collide, escape
    /// the intended paths, or unaddressable one of them.
    pub fn validate(&self) -> Result<()> {
        let home = crate::deploy_home();
        let mut names = std::collections::HashSet::new();
        let mut ports = std::collections::HashSet::new();
        let mut dirs = std::collections::HashSet::new();
        let mut configs = std::collections::HashSet::new();
        for inst in &self.instances {
            if !valid_name(&inst.name) {
                bail!(
                    "instance name {:?} must be 1..=64 of [A-Za-z0-9._-], start alphanumeric, and not be '.' or '..'",
                    inst.name
                );
            }
            if !inst.config.is_absolute() {
                bail!("instance {:?} config path must be absolute", inst.name);
            }
            match &inst.state_dir {
                Some(d) if !d.is_absolute() => {
                    bail!("instance {:?} state_dir must be absolute", inst.name);
                }
                Some(d) if *d == home => {
                    bail!("instance {:?} state_dir must not be the deploy home itself", inst.name);
                }
                _ => {}
            }
            if inst.pid_path() == home.join("walgit.pid") {
                bail!("instance {:?} pidfile collides with the single-instance pidfile", inst.name);
            }
            if inst.log_path() == home.join("server.log") {
                bail!("instance {:?} log collides with the single-instance log", inst.name);
            }
            if !names.insert(inst.name.as_str()) {
                bail!("instance {:?} is listed twice", inst.name);
            }
            if !configs.insert(inst.config.clone()) {
                bail!("two instances share the config {}", inst.config.display());
            }
            if let Some(port) = inst.port
                && !ports.insert(port)
            {
                bail!("two instances declare port {port}");
            }
            if !dirs.insert(inst.state_dir()) {
                bail!("two instances share the state directory {}", inst.state_dir().display());
            }
        }
        Ok(())
    }

    /// Runtime collisions the file cannot show: two configs binding the same
    /// address, or caching into the same directory (same bare repos, mutual
    /// eviction). Configs are parsed as documents, so a stray env var cannot
    /// make two instances look distinct.
    pub fn check_conflicts(&self, candidate: &InstanceSpec) -> Result<()> {
        let listen = candidate.listen()?;
        let cache = candidate.cache_dir()?;
        for other in &self.instances {
            if other.name == candidate.name {
                continue;
            }
            if other.config == candidate.config {
                bail!("instance {:?} already uses {}", other.name, other.config.display());
            }
            let other_listen = other.listen().with_context(|| {
                format!("checking instance {:?}; fix or remove it first", other.name)
            })?;
            if other_listen == listen {
                bail!(
                    "instance {:?} already listens on {other_listen}",
                    other.name
                );
            }
            let other_cache = other.cache_dir().with_context(|| {
                format!("checking instance {:?}; fix or remove it first", other.name)
            })?;
            if other_cache == cache {
                bail!(
                    "instance {:?} already caches into {} (two servers on one cache directory \
                     evict each other's bare repos); give each instance its own [cache] dir",
                    other.name,
                    cache.display()
                );
            }
        }
        Ok(())
    }

    pub fn find(&self, name: &str) -> Option<&InstanceSpec> {
        self.instances.iter().find(|i| i.name == name)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.instances.len();
        self.instances.retain(|i| i.name != name);
        self.instances.len() != before
    }
}

/// A registry-safe path segment.
pub fn registry_segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        let ok = b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-';
        out.push(if ok { b as char } else { '-' });
    }
    out
}

/// Instance names become path segments (`instances/<name>/walgit.pid`), so a
/// name that escapes the tree would put a pidfile next to the single-instance
/// one and let one `service stop` signal an unrelated process (C2).
pub fn valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 || name == "." || name == ".." {
        return false;
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

/// Where the registry lives: `WALGIT_INSTANCES_FILE` (**tests and unusual
/// layouts only** — not a user-facing knob) or `<deploy home>/instances.toml`.
pub fn registry_path() -> PathBuf {
    match std::env::var_os("WALGIT_INSTANCES_FILE") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => InstanceRegistry::default_path(),
    }
}

struct RegistryLock {
    path: PathBuf,
}

impl RegistryLock {
    fn acquire(path: &Path) -> Result<Self> {
        let lock = path.with_extension("toml.lock");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock)
            {
                Ok(_) => return Ok(Self { path: lock }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if std::time::Instant::now() > deadline {
                        bail!(
                            "{} is locked by another `walgit instance` (remove the file if no \
                             other command is running)",
                            lock.display()
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("locking {}", lock.display()));
                }
            }
        }
    }
}

impl Drop for RegistryLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::io::Write;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("walgit-instances-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write(dir: &Path, text: &str) -> PathBuf {
        let path = dir.join("instances.toml");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(text.as_bytes()).unwrap();
        path
    }

    /// Encode a path as a legal TOML basic string. The production writer uses
    /// `toml::to_string_pretty`; test fixtures need the same escaping because
    /// Windows paths contain backslashes (`C:\Users\...`) that TOML would
    /// otherwise read as escapes.
    fn toml_string(value: &str) -> String {
        toml::Value::String(value.to_string()).to_string()
    }

    fn write_config(dir: &Path, name: &str, port: u16, cache: &Path) -> PathBuf {
        let path = dir.join(format!("{name}.toml"));
        let cache = toml_string(&cache.display().to_string());
        let text = format!(
            "[store]\nbackend = \"memory\"\nmemory_backend_intentional = true\nbucket = \"b\"\n\
             [server]\nlisten = \"127.0.0.1:{port}\"\n[cache]\ndir = {cache}\n"
        );
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn windows_paths_are_serialized_as_legal_toml_strings() {
        let raw = r"C:\Users\RUNNER~1\AppData\Local\Temp\walgit-instances\local.toml";
        let encoded = toml_string(raw);
        let parsed: toml::Value = toml::from_str(&format!("config = {encoded}\n")).unwrap();
        assert_eq!(parsed.get("config").and_then(toml::Value::as_str), Some(raw));

        // The production writer takes the same path through toml serde.
        let registry = InstanceRegistry {
            instances: vec![InstanceSpec {
                name: "win".into(),
                config: PathBuf::from(raw),
                state_dir: None,
                port: None,
                bucket: None,
            }],
        };
        let written = toml::to_string_pretty(&registry).unwrap();
        let parsed: toml::Value = toml::from_str(&written).unwrap();
        let config = parsed
            .get("instance")
            .and_then(toml::Value::as_array)
            .and_then(|instances| instances.first())
            .and_then(|instance| instance.get("config"))
            .and_then(toml::Value::as_str);
        assert_eq!(config, Some(raw));
    }

    #[test]
    fn parses_two_instances_with_defaults() {
        let dir = TempDir::new();
        let cfg = write_config(dir.path(), "local", 8080, &dir.path().join("cache-a"));
        let local = toml_string(&cfg.display().to_string());
        let prod_cfg = write_config(dir.path(), "prod", 8443, &dir.path().join("cache-b"));
        let prod = toml_string(&prod_cfg.display().to_string());
        let path = write(
            dir.path(),
            &format!(
                "[[instance]]\nname = \"local\"\nconfig = {local}\n\n\
                 [[instance]]\nname = \"prod\"\nconfig = {prod}\nport = 8443\nbucket = \"teams-acme\"\n"
            ),
        );
        let reg = InstanceRegistry::load(&path).unwrap();
        assert_eq!(reg.instances.len(), 2);
        assert_eq!(reg.find("prod").unwrap().port, Some(8443));
        assert_eq!(reg.find("prod").unwrap().bucket.as_deref(), Some("teams-acme"));
        assert!(reg.find("local").unwrap().state_dir().ends_with("instances/local"));
    }

    #[test]
    fn a_missing_file_is_an_empty_registry() {
        let dir = TempDir::new();
        let reg = InstanceRegistry::load(&dir.path().join("none.toml")).unwrap();
        assert_eq!(reg.instances.len(), 0);
    }

    #[test]
    fn names_cannot_escape_the_instances_tree() {
        for bad in ["", ".", "..", "../x", "a/b", "-x", ".hidden", "a b", &"x".repeat(65)] {
            assert!(!valid_name(bad), "{bad:?} accepted");
        }
        for good in ["local", "a-b_c", "x1"] {
            assert!(valid_name(good), "{good:?} refused");
        }
    }

    #[test]
    fn traversal_names_and_home_state_dirs_are_refused() {
        let home = crate::deploy_home();
        let base = InstanceSpec {
            name: "..".into(),
            config: home.join("walgit.toml"),
            state_dir: None,
            port: None,
            bucket: None,
        };
        assert!(InstanceRegistry { instances: vec![base.clone()] }.validate().is_err());
        let mut into_home = base.clone();
        into_home.name = "ok".into();
        into_home.state_dir = Some(home.clone());
        assert!(InstanceRegistry { instances: vec![into_home] }.validate().is_err());
        let mut relative = base;
        relative.name = "ok".into();
        relative.config = PathBuf::from("walgit.toml");
        assert!(InstanceRegistry { instances: vec![relative] }.validate().is_err());
    }

    #[test]
    fn duplicate_names_ports_state_dirs_and_configs_are_refused() {
        let dir = TempDir::new();
        let cfg = write_config(dir.path(), "a", 8080, &dir.path().join("cache-a"));
        let mk = |name: &str, port: Option<u16>, state: Option<PathBuf>, config: PathBuf| InstanceSpec {
            name: name.into(),
            config,
            state_dir: state,
            port,
            bucket: None,
        };
        let a = mk("a", Some(8080), None, cfg.clone());
        assert!(InstanceRegistry { instances: vec![a.clone(), a.clone()] }.validate().is_err());
        let b_port = mk("b", Some(8080), None, cfg.clone());
        assert!(InstanceRegistry { instances: vec![a.clone(), b_port] }.validate().is_err());
        let b_same_cfg = mk("b", None, None, cfg.clone());
        assert!(InstanceRegistry { instances: vec![a.clone(), b_same_cfg] }.validate().is_err());
        let shared = dir.path().join("shared-state");
        let b_state = mk("b", None, Some(shared.clone()), cfg.clone());
        let a_state = mk("a", None, Some(shared), cfg.clone());
        assert!(InstanceRegistry { instances: vec![a_state, b_state] }.validate().is_err());
    }

    #[test]
    fn conflicting_listen_or_cache_is_refused_at_add_time() {
        let dir = TempDir::new();
        let a_cfg = write_config(dir.path(), "a", 8080, &dir.path().join("cache-a"));
        let b_same_port = write_config(dir.path(), "b", 8080, &dir.path().join("cache-b"));
        let b_same_cache = write_config(dir.path(), "c", 8081, &dir.path().join("cache-a"));
        let reg = InstanceRegistry {
            instances: vec![InstanceSpec {
                name: "a".into(),
                config: a_cfg.clone(),
                state_dir: None,
                port: None,
                bucket: None,
            }],
        };
        let candidate = InstanceSpec {
            name: "b".into(),
            config: b_same_port,
            state_dir: None,
            port: None,
            bucket: None,
        };
        assert!(reg.check_conflicts(&candidate).is_err());
        let candidate = InstanceSpec {
            name: "c".into(),
            config: b_same_cache,
            state_dir: None,
            port: None,
            bucket: None,
        };
        assert!(reg.check_conflicts(&candidate).is_err());
    }

    #[test]
    fn an_unknown_key_fails_closed() {
        let dir = TempDir::new();
        let path = write(
            dir.path(),
            "[[instance]]\nname = \"local\"\nconfig = \"/tmp/local/walgit.toml\"\nlocation = \"mars\"\n",
        );
        assert!(InstanceRegistry::load(&path).is_err());
    }

    #[test]
    fn quarantine_moves_a_broken_file_aside() {
        let dir = TempDir::new();
        let path = write(dir.path(), "not toml [[[");
        let aside = InstanceRegistry::quarantine(&path).unwrap();
        assert!(!path.exists());
        assert!(aside.exists());
    }
}
