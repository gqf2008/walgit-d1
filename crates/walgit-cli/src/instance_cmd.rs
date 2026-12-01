//! `walgit instance` — the multi-instance registry (`~/.walgit/instances.toml`).
//!
//! The tray consumes `walgit instance list --format json` (it never parses the
//! registry itself); `walgit service --instance <name>` resolves its config and
//! state directory from here. The registry only points at `walgit.toml` files —
//! it never holds or rewrites their content.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde_json::json;
use walgit_config::instances::{InstanceRegistry, InstanceSpec, registry_path};

#[derive(Subcommand)]
pub enum InstanceAction {
    /// Register an instance (its config must already exist).
    Add {
        name: String,
        /// The instance's `walgit.toml`.
        #[arg(long)]
        config: std::path::PathBuf,
        /// Pidfile + log directory (default: `<deploy home>/instances/<name>`).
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
    Remove { name: String },
}

pub fn run(action: &InstanceAction) -> Result<()> {
    let path = registry_path();
    match action {
        InstanceAction::Add {
            name,
            config,
            state_dir,
            port,
            bucket,
        } => {
            let config = walgit_config::expand_tilde(config);
            if !config.exists() {
                bail!("{} does not exist; create the instance's walgit.toml first", config.display());
            }
            // Validate the file the same way `serve` would: a registry entry
            // that cannot start is a trap for the tray.
            walgit_config::Config::load(&config)
                .with_context(|| format!("loading {}", config.display()))?;
            let mut reg = InstanceRegistry::load(&path)?;
            if reg.find(name).is_some() {
                bail!("instance {name:?} already exists in {}", path.display());
            }
            reg.instances.push(InstanceSpec {
                name: name.clone(),
                config,
                state_dir: state_dir.clone(),
                port: *port,
                bucket: bucket.clone(),
            });
            reg.validate()?;
            // Check the declared port against the config now, not at start time.
            let Some(spec) = reg.find(name) else {
                bail!("instance {name:?} vanished while registering");
            };
            spec.listen()?;
            reg.save(&path)?;
            println!("instance {name}: registered ({})", spec.config.display());
            println!("state: {}  log: {}", spec.state_dir().display(), spec.log_path().display());
        }
        InstanceAction::List { format } => {
            let reg = InstanceRegistry::load(&path)?;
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
            let reg = InstanceRegistry::load(&path)?;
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
        InstanceAction::Remove { name } => {
            let mut reg = InstanceRegistry::load(&path)?;
            let Some(spec) = reg.find(name).cloned() else {
                bail!("no instance {name:?} in {}", path.display());
            };
            reg.remove(name);
            reg.save(&path)?;
            println!("instance {name}: removed from the registry");
            println!(
                "config and state left in place: {} / {}",
                spec.config.display(),
                spec.state_dir().display()
            );
        }
    }
    Ok(())
}

fn print_json(reg: &InstanceRegistry) -> Result<()> {
    let rows: Vec<serde_json::Value> = reg
        .instances
        .iter()
        .map(|spec| {
            let listen = spec.listen();
            json!({
                "name": spec.name,
                "config": spec.config,
                "state_dir": spec.state_dir(),
                "pid": spec.pid_path(),
                "log": spec.log_path(),
                "port": spec.port,
                "listen": listen.as_ref().ok().map(ToString::to_string),
                "bucket": spec.bucket,
                "error": listen.err().map(|e| format!("{e:#}")),
            })
        })
        .collect();
    println!("{}", serde_json::to_string(&rows)?);
    Ok(())
}
