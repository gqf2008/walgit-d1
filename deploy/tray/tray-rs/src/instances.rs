//! Multi-instance rows for the tray.
//!
//! The tray never parses `~/.walgit/instances.toml` itself: `walgit instance
//! list --format json` is the one reader (the CLI validates the registry and
//! derives the listen address), and this module only shapes its rows and the
//! menu ids that address them.

use serde_json::Value;

/// One registered instance, as the tray shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// The `walgit.toml` path the registry entry names.
    pub config: String,
    /// `<host>:<port>` from the instance's config, when it loaded.
    pub listen: Option<String>,
    /// Where pidfile/log live (or would).
    pub state_dir: String,
    /// The server log, for the "打开日志" row.
    pub log: String,
    pub bucket: Option<String>,
    /// The store backend from the instance's config (`memory` gets the
    /// data-not-persisted warning back in the status line).
    pub backend: Option<String>,
    /// Why this row's config could not be read (the row stays, disabled).
    pub error: Option<String>,
}

impl Row {
    /// 运行中 / 已停止 (+ health) for the disabled status row. The submenu
    /// title carries the name and address, so this row does not repeat them.
    pub fn status_text(&self, open: bool, healthy: bool) -> String {
        let memory = if self.backend.as_deref() == Some("memory") {
            " · 内存后端(数据不落盘)"
        } else {
            ""
        };
        match (&self.listen, &self.error) {
            (_, Some(e)) => format!("配置不可用 — {e}"),
            (Some(a), None) if open && healthy => format!("运行中 · 健康 — {a}{memory}"),
            (Some(a), None) if open => format!("运行中 · /healthz 无响应 — {a}{memory}"),
            (Some(a), None) => format!("已停止 — {a}{memory}"),
            (None, None) => "地址未知".to_string(),
        }
    }
}

/// One live probe of an instance, produced off the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub name: String,
    pub open: bool,
    pub healthy: bool,
    pub version: String,
}

/// Parse `walgit instance list --format json`.
pub fn parse_rows(json: &str) -> Result<Vec<Row>, String> {
    let value: Value = serde_json::from_str(json).map_err(|e| format!("instance list: {e}"))?;
    let arr = value
        .as_array()
        .ok_or_else(|| "instance list: expected a JSON array".to_string())?;
    let mut rows = Vec::with_capacity(arr.len());
    for item in arr {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "instance list: row without a name".to_string())?
            .to_string();
        let s = |k: &str| item.get(k).and_then(Value::as_str).map(str::to_string);
        rows.push(Row {
            name,
            config: s("config").unwrap_or_default(),
            listen: s("listen"),
            state_dir: s("state_dir").unwrap_or_default(),
            log: s("log").unwrap_or_default(),
            bucket: s("bucket"),
            backend: s("backend"),
            error: s("error"),
        });
    }
    Ok(rows)
}

/// The menu id that addresses `verb` on `name`
/// (`toggle`/`start`/`stop`/`web`/`log`).
pub fn item_id(verb: &str, name: &str) -> String {
    format!("inst:{verb}:{name}")
}

/// `Some((verb, name))` for an instance menu id.
pub fn split_item_id(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("inst:")?;
    let (verb, name) = rest.split_once(':')?;
    match verb {
        "toggle" | "start" | "stop" | "web" | "log" if !name.is_empty() => Some((verb, name)),
        _ => None,
    }
}

/// Parse `host:port` from a listen string and turn it into something a tray
/// (same machine) can connect to: a wildcard bind is probed on loopback.
pub fn probe_target(listen: &str) -> Option<String> {
    let listen = listen.trim();
    let (host, port) = listen.rsplit_once(':')?;
    if port.is_empty() || host.is_empty() {
        return None;
    }
    let host = match host {
        "0.0.0.0" | "[::]" | "::" => "127.0.0.1",
        other => other,
    };
    Some(format!("{host}:{port}"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn rows_parse_including_a_broken_entry() {
        let json = r#"[
            {"name":"local","listen":"127.0.0.1:8080","state_dir":"/s/local","log":"/s/local/server.log","bucket":"b1","backend":"memory","port":8080},
            {"name":"prod","listen":null,"state_dir":"/s/prod","log":"/s/prod/server.log","bucket":null,"error":"loading /x: bad"}
        ]"#;
        let rows = parse_rows(json).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].listen.as_deref(), Some("127.0.0.1:8080"));
        assert_eq!(rows[0].backend.as_deref(), Some("memory"));
        assert_eq!(rows[1].listen, None);
        assert!(rows[1].error.as_deref().unwrap().contains("bad"));
        assert!(rows[1].status_text(false, false).contains("配置不可用"));
    }

    #[test]
    fn the_status_line_distinguishes_running_from_healthy() {
        let row = Row {
            name: "a".into(),
            config: "/tmp/a.toml".into(),
            listen: Some("127.0.0.1:8080".into()),
            state_dir: "/s".into(),
            log: "/s/server.log".into(),
            bucket: None,
            backend: None,
            error: None,
        };
        assert!(row.status_text(false, false).contains("已停止"));
        assert!(row.status_text(true, false).contains("/healthz 无响应"));
        assert!(row.status_text(true, true).contains("健康"));
        let broken = Row {
            error: Some("bad".into()),
            ..row.clone()
        };
        assert!(broken.status_text(true, true).contains("配置不可用"));
        let memory = Row {
            backend: Some("memory".into()),
            ..row
        };
        assert!(memory.status_text(true, true).contains("数据不落盘"));
    }

    #[test]
    fn item_ids_round_trip() {
        let id = item_id("start", "local");
        assert_eq!(id, "inst:start:local");
        assert_eq!(split_item_id(&id), Some(("start", "local")));
        assert_eq!(split_item_id("inst:toggle:local"), Some(("toggle", "local")));
        assert_eq!(split_item_id("inst:web:local"), Some(("web", "local")));
        assert_eq!(split_item_id("inst:stop:a-b_c"), Some(("stop", "a-b_c")));
        assert_eq!(split_item_id("inst:delete:x"), None);
        assert_eq!(split_item_id("inst:start:"), None);
        assert_eq!(split_item_id("toggle"), None);
    }

    #[test]
    fn probe_target_maps_wildcards_to_loopback() {
        assert_eq!(probe_target("0.0.0.0:8080").as_deref(), Some("127.0.0.1:8080"));
        assert_eq!(probe_target("[::]:8080").as_deref(), Some("127.0.0.1:8080"));
        assert_eq!(probe_target("127.0.0.1:8080").as_deref(), Some("127.0.0.1:8080"));
        assert_eq!(probe_target("nonsense"), None);
    }
}
