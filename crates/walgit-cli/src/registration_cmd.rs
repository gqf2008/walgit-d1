//! `walgit registration list|revoke|cleanup` — admin-only administration of
//! self-service tokens (`docs/REGISTRATION.md`).
//!
//! These commands talk to a running host over HTTP with the same
//! `--url`/`$WALGIT_URL` and `--token`/`$WALGIT_TOKEN` contract as the other
//! host-backed commands: no new credential channel, and the server's
//! `require_admin` is the authority (a self-service token gets 403 here).

use anyhow::{Result, bail};

use crate::{Conn, RegistrationAction};

const DEFAULT_URL: &str = "http://127.0.0.1:8080";

fn base(conn: &Conn) -> String {
    conn.url
        .clone()
        .or_else(|| std::env::var("WALGIT_URL").ok())
        .unwrap_or_else(|| DEFAULT_URL.to_string())
        .trim_end_matches('/')
        .to_string()
}

fn admin_token(conn: &Conn) -> Result<&str> {
    conn.token.as_deref().ok_or_else(|| {
        anyhow::anyhow!(
            "this is an admin-only command: pass --token or set WALGIT_TOKEN (a self-service token is not admin)"
        )
    })
}

async fn send(
    method: reqwest::Method,
    url: &str,
    token: &str,
    json: Option<serde_json::Value>,
) -> Result<reqwest::Response> {
    let mut req = reqwest::Client::new()
        .request(method, url)
        .bearer_auth(token)
        .header("accept", "application/json");
    if let Some(body) = json {
        req = req.json(&body);
    }
    let resp = req.send().await?;
    match resp.status().as_u16() {
        401 => bail!("HTTP 401 from {url} — an admin credential is required"),
        403 => bail!("HTTP 403 from {url} — the token authenticated but is not an admin principal"),
        _ => Ok(resp),
    }
}

async fn print_json(resp: reqwest::Response, url: &str) -> Result<()> {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("HTTP {status} from {url}\n{body}");
    }
    if body.trim().is_empty() {
        return Ok(());
    }
    let v: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| anyhow::anyhow!("{url} returned non-JSON: {e}\n{body}"))?;
    println!("{}", serde_json::to_string_pretty(&v)?);
    Ok(())
}

pub async fn run(action: RegistrationAction) -> Result<()> {
    match action {
        RegistrationAction::List { conn } => {
            let token = admin_token(&conn)?;
            let url = format!("{}/api/v1/registration/tokens", base(&conn));
            let resp = send(reqwest::Method::GET, &url, token, None).await?;
            print_json(resp, &url).await
        }
        RegistrationAction::Revoke { id, conn } => {
            if !(id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())) {
                bail!(
                    "registration id must be 64 hex characters (the `id` from `walgit registration list`)"
                );
            }
            let token = admin_token(&conn)?;
            let url = format!("{}/api/v1/registration/tokens/{id}", base(&conn));
            let resp = send(reqwest::Method::DELETE, &url, token, None).await?;
            if resp.status().as_u16() == 404 {
                bail!("no registration {id} (already revoked or expired)");
            }
            print_json(resp, &url).await
        }
        RegistrationAction::Cleanup { conn } => {
            let token = admin_token(&conn)?;
            let url = format!("{}/api/v1/registration/cleanup", base(&conn));
            let resp = send(
                reqwest::Method::POST,
                &url,
                token,
                Some(serde_json::json!({})),
            )
            .await?;
            print_json(resp, &url).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_trims_the_trailing_slash_and_defaults() {
        let conn = Conn {
            url: Some("http://example.test:8081/".into()),
            token: None,
        };
        assert_eq!(base(&conn), "http://example.test:8081");
    }

    #[test]
    fn admin_token_is_not_optional() {
        let conn = Conn {
            url: None,
            token: None,
        };
        assert!(admin_token(&conn).is_err());
    }
}
