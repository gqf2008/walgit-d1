//! `walgit instance` — the multi-instance registry (`~/.walgit/instances.toml`).
//!
//! The tray consumes `walgit instance list --format json` (it never parses the
//! registry itself); `walgit service --instance <name>` resolves its config and
//! state directory from here. The registry only points at `walgit.toml` files —
//! it never holds or rewrites their content. `wg`'s `client-instances.toml` is
//! a different document (remote server profiles); these are local **host**
//! instances.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde_json::json;
use walgit_config::instances::{InstanceRegistry, InstanceSpec, registry_path};

#[derive(Subcommand)]
pub enum InstanceAction {
    /// Register a host instance (its config must already exist and parse).
    Add {
        name: String,
        /// The instance's `walgit.toml` (made absolute). Named differently from
        /// the global `--config` so the two can never shadow each other.
        #[arg(long = "config-file")]
        config_file: std::path::PathBuf,
        /// Pidfile + log directory (made absolute; default
        /// `<deploy home>/instances/<name>`).
        #[arg(long)]
        state_dir: Option<std::path::PathBuf>,
        /// The port the config is expected to bind (checked for drift).
        #[arg(long)]
        port: Option<u16>,
        /// Operator label, e.g. the bucket this instance serves.
        #[arg(long)]
        bucket: Option<String>,
    },
    /// List registered instances (`--format json` for the tray).
    List {
        #[arg(long, default_value = "text")]
        format: String,
    },
    /// Show one instance and its derived paths.
    Show { name: String },
    /// Remove an instance from the registry (config and state stay on disk).
    /// A running instance must be stopped first unless `--force` is given.
    Remove {
        name: String,
        #[arg(long)]
        force: bool,
    },
    /// A broken registry file: move it aside so a fresh one can be written.
    Reset,
}

pub fn run(action: &InstanceAction) -> Result<()> {
    let path = registry_path();
    match action {
        InstanceAction::Add {
            name,
            config_file,
            state_dir,
            port,
            bucket,
        } => {
            // The name becomes a path segment; refuse a bad one before any
            // other check can report something less direct.
            if !walgit_config::instances::valid_name(name) {
                bail!(
                    "instance name {name:?} must be 1..=64 of [A-Za-z0-9._-], start alphanumeric, and not be '.' or '..'"
                );
            }
            let config = absolutize(config_file)?;
            if !config.is_file() {
                bail!("{} does not exist; create the instance's walgit.toml first", config.display());
            }
            // Validate the file the same way `serve` would: a registry entry
            // that cannot start is a trap for the tray.
            let parsed = std::fs::read_to_string(&config)
                .with_context(|| format!("reading {}", config.display()))?;
            walgit_config::Config::parse_document(&parsed)
                .with_context(|| format!("loading {}", config.display()))?;
            let state_dir = state_dir.as_deref().map(absolutize).transpose()?;
            let mut reg = InstanceRegistry::load(&path)?;
            if reg.find(name).is_some() {
                bail!("instance {name:?} already exists in {}", path.display());
            }
            let spec = InstanceSpec {
                name: name.clone(),
                config,
                state_dir,
                port: *port,
                bucket: bucket.clone(),
            };
            spec.listen()?;
            reg.check_conflicts(&spec)?;
            reg.instances.push(spec);
            reg.validate()?;
            reg.save(&path)?;
            let Some(spec) = reg.find(name) else {
                bail!("instance {name:?} vanished while registering");
            };
            println!("instance {name}: registered ({})", spec.config.display());
            println!("state: {}  log: {}", spec.state_dir().display(), spec.log_path().display());
        }
        InstanceAction::List { format } => {
            let reg = load_or_hint(&path)?;
            match format.as_str() {
                "json" => print_json(&reg)?,
                "text" => {
                    for spec in &reg.instances {
                        let listen = spec.listen().map_or_else(
                            |e| format!("unavailable ({e:#})"),
                            |a| a.to_string(),
                        );
                        let bucket = spec.bucket.as_deref().unwrap_or("-");
                        println!(
                            "{}\t{}\t{}\t{}\t{}",
                            spec.name,
                            listen,
                            bucket,
                            spec.state_dir().display(),
                            spec.config.display()
                        );
                    }
                }
                other => bail!("unknown --format {other:?} (text|json)"),
            }
        }
        InstanceAction::Show { name } => {
            let reg = load_or_hint(&path)?;
            let spec = reg
                .find(name)
                .with_context(|| format!("no instance {name:?} in {}", path.display()))?;
            let listen = spec.listen()?;
            println!("name: {}", spec.name);
            println!("config: {}", spec.config.display());
            println!("listen: {listen}");
            println!("state: {}", spec.state_dir().display());
            println!("pid: {}", spec.pid_path().display());
            println!("log: {}", spec.log_path().display());
            println!("bucket: {}", spec.bucket.as_deref().unwrap_or("-"));
        }
        InstanceAction::Remove { name, force } => {
            let mut reg = load_or_hint(&path)?;
            let Some(spec) = reg.find(name).cloned() else {
                bail!("no instance {name:?} in {}", path.display());
            };
            if !force {
                // Removing a live entry would leave an orphan server with no
                // record of how to stop it.
                if let Ok(listen) = spec.listen()
                    && std::net::TcpStream::connect_timeout(&listen, std::time::Duration::from_millis(300)).is_ok()
                {
                    bail!(
                        "instance {name:?} is still serving on {listen}; `walgit service --instance {name} stop` first (or pass --force)"
                    );
                }
            }
            reg.remove(name);
            reg.save(&path)?;
            println!("instance {name}: removed from the registry");
            println!(
                "config and state left in place: {} / {}",
                spec.config.display(),
                spec.state_dir().display()
            );
        }
        InstanceAction::Reset => {
            if !path.exists() {
                println!("no registry at {}", path.display());
                return Ok(());
            }
            // Only a file that fails to parse warrants a reset; a valid
            // registry is never moved.
            if InstanceRegistry::load(&path).is_ok() {
                bail!("{} parses cleanly; nothing to reset", path.display());
            }
            let aside = InstanceRegistry::quarantine(&path)?;
            println!("moved the broken registry to {}", aside.display());
        }
    }
    Ok(())
}

fn load_or_hint(path: &std::path::Path) -> Result<InstanceRegistry> {
    InstanceRegistry::load(path).with_context(|| {
        format!(
            "{0} could not be read; repair it by hand or run `walgit instance reset` (moves it aside)",
            path.display()
        )
    })
}

/// `~` expansion plus `current_dir` — the registry never stores a path whose
/// meaning depends on where the command was run (I3).
fn absolutize(path: &std::path::Path) -> Result<std::path::PathBuf> {
    let expanded = walgit_config::expand_tilde(path);
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    let cwd = std::env::current_dir().context("current directory")?;
    let joined = cwd.join(expanded);
    // Canonicalise when the path exists (removes `..` and symlinks); otherwise
    // keep the lexical absolutisation, which is still CWD-independent.
    Ok(std::fs::canonicalize(&joined).unwrap_or(joined))
}

fn print_json(reg: &InstanceRegistry) -> Result<()> {
    let rows: Vec<serde_json::Value> = reg
        .instances
        .iter()
        .map(|spec| {
            let listen = spec.listen();
            let backend = std::fs::read_to_string(&spec.config)
                .ok()
                .and_then(|t| walgit_config::Config::parse_document(&t).ok())
                .map(|c| format!("{:?}", c.store.backend).to_lowercase());
            json!({
                "name": spec.name,
                "config": spec.config,
                "state_dir": spec.state_dir(),
                "pid": spec.pid_path(),
                "log": spec.log_path(),
                "port": spec.port,
                "listen": listen.as_ref().ok().map(ToString::to_string),
                "bucket": spec.bucket,
                "backend": backend,
                "error": listen.err().map(|e| format!("{e:#}")),
            })
        })
        .collect();
    println!("{}", serde_json::to_string(&rows)?);
    Ok(())
}
