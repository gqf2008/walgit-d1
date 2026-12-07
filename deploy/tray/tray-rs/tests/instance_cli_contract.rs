//! The tray's instance view comes from `walgit instance list --format json`:
//! the CLI writes it, the tray parser reads it. This test drives the real
//! binary (add → list → show → remove) and feeds its JSON to the exact parser
//! the tray uses, so the two cannot drift (QA F5).
//!
//! Skipped (with a message) when no `walgit` binary is available — set
//! `WALGIT_BIN` or build the workspace first.

use std::path::{Path, PathBuf};
use std::process::Command;

fn walgit_bin() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WALGIT_BIN") {
        if !p.is_empty() && Path::new(&p).is_file() {
            return Some(PathBuf::from(p));
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3)?;
    for rel in ["target/debug/walgit", "target/release/walgit"] {
        let p = root.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

struct TempHome(PathBuf);

impl TempHome {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("walgit-tray-cli-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(path.join("home")).unwrap();
        Self(path)
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn free_port() -> u16 {
    let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    s.local_addr().unwrap().port()
}

fn write_config(dir: &Path, name: &str, port: u16, cache: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("{name}.toml"));
    std::fs::write(
        &path,
        format!(
            "[store]\nbackend = \"memory\"\nmemory_backend_intentional = true\nbucket = \"b\"\n\
             [server]\nlisten = \"127.0.0.1:{port}\"\n[cache]\ndir = \"{}\"\n",
            cache.display()
        ),
    )
    .unwrap();
    path
}

fn walgit(home: &Path, bin: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(bin)
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .output()
        .expect("run walgit");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn instance_cli_round_trips_and_feeds_the_tray_parser() {
    let Some(bin) = walgit_bin() else {
        // The macOS CI lane builds the binary and sets WALGIT_BIN; a missing
        // one there is a broken lane, not a reason to silently skip. Other CI
        // lanes only build the tray, so they skip.
        if std::env::var_os("GITHUB_ACTIONS").is_some() && cfg!(target_os = "macos") {
            panic!(
                "no walgit binary for the instance contract test on the macOS lane;                  build it (`cargo build --bin walgit`) and set WALGIT_BIN"
            );
        }
        eprintln!("skipping instance CLI contract test: no walgit binary (set WALGIT_BIN)");
        return;
    };
    // An explicitly named binary must exist and be usable — never a silent
    // skip onto a stale checkout's build.
    if let Ok(path) = std::env::var("WALGIT_BIN") {
        if !path.is_empty() {
            let out = Command::new(&path).arg("--help").output().expect("run WALGIT_BIN");
            assert!(
                out.status.success(),
                "WALGIT_BIN={path} is not a usable walgit binary: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let tmp = TempHome::new();
    let home = tmp.0.join("home");
    let port_a = free_port();
    let port_b = free_port();
    let cfg_a = write_config(&tmp.0.join("a"), "a", port_a, &tmp.0.join("cache-a"));
    let cfg_b = write_config(&tmp.0.join("b"), "b", port_b, &tmp.0.join("cache-b"));

    let (ok, _, err) = walgit(
        &home,
        &bin,
        &["instance", "add", "a", "--config-file", cfg_a.to_str().unwrap(), "--port", &port_a.to_string()],
    );
    assert!(ok, "instance add a: {err}");
    let (ok, _, err) = walgit(
        &home,
        &bin,
        &["instance", "add", "b", "--config-file", cfg_b.to_str().unwrap()],
    );
    assert!(ok, "instance add b: {err}");

    let (ok, out, err) = walgit(&home, &bin, &["instance", "list", "--format", "json"]);
    assert!(ok, "instance list: {err}");
    let rows = walgit_tray::instances::parse_rows(&out).expect("the tray parser accepts real CLI JSON");
    assert_eq!(rows.len(), 2, "{out}");
    let a = rows.iter().find(|r| r.name == "a").expect("row a");
    assert_eq!(a.listen.as_deref(), Some(format!("127.0.0.1:{port_a}").as_str()));
    assert!(a.error.is_none(), "{:?}", a.error);
    assert!(a.state_dir.ends_with("instances/a"), "{}", a.state_dir);
    // `backend` is newer than the field's first release: assert it when the
    // binary under test emits it, so an old WALGIT_BIN does not fail here.
    let has_backend = serde_json::from_str::<serde_json::Value>(&out)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .is_some_and(|rows| rows.iter().any(|r| r.get("backend").is_some()));
    if has_backend {
        assert_eq!(a.backend.as_deref(), Some("memory"), "{out}");
    }

    let (ok, out, err) = walgit(&home, &bin, &["instance", "show", "a"]);
    assert!(ok, "instance show: {err}");
    assert!(out.contains("bucket:"), "{out}");

    // Removing one leaves the other, and the parser sees the update.
    let (ok, _, err) = walgit(&home, &bin, &["instance", "remove", "a"]);
    assert!(ok, "instance remove: {err}");
    let (ok, out, err) = walgit(&home, &bin, &["instance", "list", "--format", "json"]);
    assert!(ok, "instance list after remove: {err}");
    let rows = walgit_tray::instances::parse_rows(&out).expect("parser");
    assert_eq!(rows.len(), 1, "{out}");
    assert_eq!(rows[0].name, "b");
}
