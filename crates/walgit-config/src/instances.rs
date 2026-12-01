//! The multi-instance registry (`~/.walgit/instances.toml`).
//!
//! The tray and `walgit service` share one list of instances: each entry names
//! an instance, the `walgit.toml` it runs from, its state directory (pidfile +
//! log), its declared port and the bucket it serves. The registry only points
//! at configuration — it never carries or rewrites the configuration content
//! (the tray's hard rule).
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
    /// Registry name: `[A-Za-z0-9._-]`, 1..=64 chars, no leading dot.
    pub name: String,
    /// The `walgit.toml` this instance runs from.
    pub config: PathBuf,
    /// Pidfile + log directory. Defaults to `<deploy home>/instances/<name>`.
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

    /// The address the instance's config binds, cross-checked against the
    /// declared `port`.
    pub fn listen(&self) -> Result<SocketAddr> {
        let cfg = Config::load(&self.config)
            .with_context(|| format!("loading {}", self.config.display()))?;
        let listen = cfg.server.listen;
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

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    /// Fail closed on anything that would make two instances collide or one
    /// unaddressable.
    pub fn validate(&self) -> Result<()> {
        let mut names = std::collections::HashSet::new();
        let mut ports = std::collections::HashSet::new();
        let mut dirs = std::collections::HashSet::new();
        for inst in &self.instances {
            if registry_segment(&inst.name) != inst.name {
                bail!(
                    "instance name {:?} must be [A-Za-z0-9._-], 1..=64 chars, not starting with '.'",
                    inst.name
                );
            }
            if inst.config.as_os_str().is_empty() {
                bail!("instance {:?} has no config path", inst.name);
            }
            if !names.insert(inst.name.as_str()) {
                bail!("instance {:?} is listed twice", inst.name);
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

    pub fn find(&self, name: &str) -> Option<&InstanceSpec> {
        self.instances.iter().find(|i| i.name == name)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.instances.len();
        self.instances.retain(|i| i.name != name);
        self.instances.len() != before
    }
}

/// Where the registry lives: `WALGIT_INSTANCES_FILE` (tests, unusual layouts)
/// or `<deploy home>/instances.toml`.
pub fn registry_path() -> PathBuf {
    match std::env::var_os("WALGIT_INSTANCES_FILE") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => InstanceRegistry::default_path(),
    }
}

/// A registry-safe path segment (also used for the default state directory).
pub fn registry_segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        let ok = b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-';
        out.push(if ok { b as char } else { '-' });
    }
    out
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

    #[test]
    fn parses_two_instances_with_defaults() {
        let dir = TempDir::new();
        let path = write(
            dir.path(),
            r#"
[[instance]]
name = "local"
config = "/tmp/local/walgit.toml"

[[instance]]
name = "prod"
config = "/tmp/prod/walgit.toml"
port = 8443
bucket = "teams-acme"
"#,
        );
        let reg = InstanceRegistry::load(&path).unwrap();
        assert_eq!(reg.instances.len(), 2);
        assert_eq!(reg.find("prod").unwrap().port, Some(8443));
        assert_eq!(reg.find("prod").unwrap().bucket.as_deref(), Some("teams-acme"));
        assert!(reg.find("local").unwrap().state_dir().ends_with("instances/local"));
        assert!(reg.find("local").unwrap().pid_path().ends_with("walgit.pid"));
    }

    #[test]
    fn a_missing_file_is_an_empty_registry() {
        let dir = TempDir::new();
        let reg = InstanceRegistry::load(&dir.path().join("none.toml")).unwrap();
        assert_eq!(reg.instances.len(), 0);
    }

    #[test]
    fn duplicate_names_ports_and_state_dirs_are_refused() {
        let dup = |a: InstanceSpec, b: InstanceSpec| {
            InstanceRegistry { instances: vec![a, b] }.validate()
        };
        let base = InstanceSpec {
            name: "a".into(),
            config: "/tmp/a.toml".into(),
            state_dir: None,
            port: None,
            bucket: None,
        };
        assert!(dup(base.clone(), base.clone()).is_err());
        let b_port = InstanceSpec {
            name: "b".into(),
            port: Some(8080),
            ..base.clone()
        };
        let a_port = InstanceSpec {
            name: "a".into(),
            port: Some(8080),
            ..base.clone()
        };
        assert!(dup(a_port, b_port).is_err());
        let b_dir = InstanceSpec {
            name: "b".into(),
            state_dir: Some("/tmp/shared".into()),
            ..base.clone()
        };
        let a_dir = InstanceSpec {
            name: "a".into(),
            state_dir: Some("/tmp/shared".into()),
            ..base.clone()
        };
        assert!(dup(a_dir, b_dir).is_err());
    }

    #[test]
    fn an_unknown_key_fails_closed() {
        let dir = TempDir::new();
        let path = write(
            dir.path(),
            r#"
[[instance]]
name = "local"
config = "/tmp/local/walgit.toml"
location = "mars"
"#,
        );
        assert!(InstanceRegistry::load(&path).is_err());
    }

    #[test]
    fn save_round_trips() {
        let dir = TempDir::new();
        let path = dir.path().join("instances.toml");
        let reg = InstanceRegistry {
            instances: vec![InstanceSpec {
                name: "local".into(),
                config: "/tmp/local/walgit.toml".into(),
                state_dir: None,
                port: Some(8080),
                bucket: Some("b1".into()),
            }],
        };
        reg.save(&path).unwrap();
        let back = InstanceRegistry::load(&path).unwrap();
        assert_eq!(back.instances, reg.instances);
    }
}
