#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::dbg_macro
)]
//! Self-service registration against a live server and real git
//! (docs/REGISTRATION.md): register with no credential → push to a repository
//! that does not exist → revoke → the same process rejects the old token.
//! Plus the multi-instance/shared-bucket and restart invariants.

mod harness;

type TestResult = anyhow::Result<()>;

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, ensure};
use harness::{Server, TestRepo, git_in};
use reqwest::StatusCode;
use serde_json::{Value, json};
use walgit_config::{AuthMode, Config, StaticToken};
use walgit_store::memory::MemoryStore;

const ADMIN_TOKEN: &str = "admin-static-secret";

fn registration_cfg(cfg: &mut Config, enabled: bool, cache_ttl: Duration) {
    cfg.server.auth.mode = AuthMode::Token;
    cfg.server.auth.anonymous_read = true;
    cfg.server.auth.tokens = vec![StaticToken {
        principal: "admin".into(),
        token: ADMIN_TOKEN.into(),
        token_env: None,
        write: true,
        admin: true,
    }];
    cfg.server.auth.registration.enabled = enabled;
    cfg.server.auth.registration.namespace_prefix = "agent-".into();
    cfg.server.auth.registration.cache_ttl = cache_ttl;
    cfg.server.auth.registration.max_per_ip_per_hour = 50;
    cfg.server.auto_create_on_push = true;
}

fn tweak(cfg: &mut Config) {
    registration_cfg(cfg, true, Duration::from_secs(0));
}

async fn request(
    base: &str,
    method: reqwest::Method,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> anyhow::Result<(StatusCode, Value)> {
    let mut req = reqwest::Client::new()
        .request(method, format!("{base}{path}"))
        .header("accept", "application/json");
    if let Some(token) = bearer {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    if let Some(body) = body {
        req = req.json(&body);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    let value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    Ok((status, value))
}

async fn register(base: &str, body: Value) -> anyhow::Result<(StatusCode, Value)> {
    request(
        base,
        reqwest::Method::POST,
        "/_auth/register",
        None,
        Some(body),
    )
    .await
}

async fn me(base: &str, token: &str) -> anyhow::Result<(StatusCode, Value)> {
    request(base, reqwest::Method::GET, "/api/v1/me", Some(token), None).await
}

async fn admin_put_policy(base: &str, body: Value) -> anyhow::Result<(StatusCode, Value)> {
    request(
        base,
        reqwest::Method::PUT,
        "/api/v1/registration",
        Some(ADMIN_TOKEN),
        Some(body),
    )
    .await
}

async fn admin_list_tokens(base: &str) -> anyhow::Result<Value> {
    let (status, body) = request(
        base,
        reqwest::Method::GET,
        "/api/v1/registration/tokens",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    ensure!(status.is_success(), "list tokens -> {status}: {body}");
    Ok(body)
}

/// Push `src`'s HEAD to `url` with the userinfo credential git only sends after
/// the server's Basic challenge (issue #79's shape).
fn push(src: &TestRepo, url: &str) -> std::process::Output {
    Command::new("git")
        .current_dir(&src.dir)
        .args(["-c", "credential.helper=", "push", "-q", url, "HEAD:main"])
        .output()
        .context("run git push")
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn register_push_revoke_without_restart() -> TestResult {
    let server = Server::start_with_tweak(tweak).await?;

    // No credential at all: the registration endpoint is open.
    let (status, issued) = register(&server.base_url, json!({})).await?;
    ensure!(
        status == StatusCode::CREATED,
        "register -> {status}: {issued}"
    );
    let token = issued["token"].as_str().context("token")?.to_string();
    let namespace = issued["namespace"]
        .as_str()
        .context("namespace")?
        .to_string();
    ensure!(token.starts_with("wgr_"), "token shape: {token}");
    ensure!(namespace.starts_with("agent-"), "namespace: {namespace}");

    // The token authenticates and carries its write scope.
    let (status, who) = me(&server.base_url, &token).await?;
    ensure!(status.is_success(), "me -> {status}: {who}");
    ensure!(who["principal"] == namespace.as_str(), "principal: {who}");
    ensure!(who["write"] == true, "write: {who}");

    // Push to a repository that does not exist yet: auto_create_on_push builds it.
    let src = TestRepo::synthetic(2, 1)?;
    let url = server.repo_url_with_userinfo(&namespace, "hello", "agent", &token);
    let out = push(&src, &url);
    ensure!(
        out.status.success(),
        "token push failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // v0 advertisement lists the refs (v2 answers capabilities only).
    let ads = server
        .get_text(
            &format!("/{namespace}/hello.git/info/refs?service=git-upload-pack"),
            &[],
        )
        .await?;
    ensure!(
        ads.contains("refs/heads/main"),
        "the new repository did not advertise main"
    );

    // Anonymous stays read-only: the same push without a credential fails.
    let anon = Command::new("git")
        .current_dir(&src.dir)
        .args([
            "-c",
            "credential.helper=",
            "push",
            "-q",
            &server.repo_url(&namespace, "anon"),
            "HEAD:main",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    ensure!(!anon.status.success(), "an anonymous push must fail");
    ensure!(
        server
            .get_status(&format!(
                "/{namespace}/anon.git/info/refs?service=git-upload-pack"
            ))
            .await?
            == StatusCode::NOT_FOUND,
        "an anonymous push created a repository"
    );

    // A registered principal is confined to its namespace: no push into another owner.
    let foreign = test_repo_with_commit()?;
    let out = push(
        &foreign,
        &server.repo_url_with_userinfo("someone-else", "taken", "agent", &token),
    );
    ensure!(
        !out.status.success(),
        "a registered token must not write outside its namespace"
    );

    // Revoke by id via the admin surface — no restart, no config edit.
    let listed = admin_list_tokens(&server.base_url).await?;
    let id = listed["tokens"]
        .as_array()
        .context("tokens")?
        .iter()
        .find(|t| t["principal"] == namespace.as_str())
        .and_then(|t| t["id"].as_str())
        .context("issued token in the admin list")?
        .to_string();
    let (status, body) = request(
        &server.base_url,
        reqwest::Method::DELETE,
        &format!("/api/v1/registration/tokens/{id}"),
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    ensure!(status.is_success(), "revoke -> {status}: {body}");

    // Immediately rejected on the same process (the writer invalidated its cache).
    let (status, _) = me(&server.base_url, &token).await?;
    ensure!(
        status == StatusCode::UNAUTHORIZED,
        "revoked token still authenticates: {status}"
    );
    let out = push(&src, &url);
    ensure!(!out.status.success(), "revoked token still pushes");
    Ok(())
}

fn test_repo_with_commit() -> anyhow::Result<TestRepo> {
    let src = TestRepo::synthetic(1, 1)?;
    git_in(&src.dir, &["commit", "--allow-empty", "-m", "x"])?;
    Ok(src)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multi_instance_shared_bucket_and_restart() -> TestResult {
    let store = MemoryStore::shared();
    let cache_ttl = Duration::from_secs(1);
    let cfg = move |c: &mut Config| registration_cfg(c, true, cache_ttl);
    let a = Server::start_with_store_and_tweak(store.clone(), cfg).await?;
    let b = a.start_sibling_with(cfg).await?;

    let (status, issued) = register(&a.base_url, json!({})).await?;
    ensure!(
        status == StatusCode::CREATED,
        "register -> {status}: {issued}"
    );
    let token = issued["token"].as_str().context("token")?.to_string();
    let namespace = issued["namespace"]
        .as_str()
        .context("namespace")?
        .to_string();

    // B never saw the write: it reads the registration from the shared bucket.
    let (status, who) = me(&b.base_url, &token).await?;
    ensure!(
        status.is_success(),
        "the sibling instance rejected a fresh token: {status}: {who}"
    );
    let src = TestRepo::synthetic(1, 1)?;
    let out = push(
        &src,
        &b.repo_url_with_userinfo(&namespace, "shared", "agent", &token),
    );
    ensure!(
        out.status.success(),
        "push through the sibling failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let listed = admin_list_tokens(&a.base_url).await?;
    let id = listed["tokens"]
        .as_array()
        .context("tokens")?
        .iter()
        .find(|t| t["principal"] == namespace.as_str())
        .and_then(|t| t["id"].as_str())
        .context("issued token")?
        .to_string();
    let (status, _) = request(
        &a.base_url,
        reqwest::Method::DELETE,
        &format!("/api/v1/registration/tokens/{id}"),
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    ensure!(status.is_success(), "revoke -> {status}");

    // Immediate on the revoking instance; bounded by cache_ttl elsewhere.
    let (status, _) = me(&a.base_url, &token).await?;
    ensure!(
        status == StatusCode::UNAUTHORIZED,
        "revoke was not immediate: {status}"
    );
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let (status, _) = me(&b.base_url, &token).await?;
    ensure!(
        status == StatusCode::UNAUTHORIZED,
        "the sibling still accepts a revoked token after the declared window: {status}"
    );

    // A restart keeps both the registration and its revocation.
    let (status, issued) = register(&a.base_url, json!({})).await?;
    ensure!(
        status == StatusCode::CREATED,
        "register -> {status}: {issued}"
    );
    let kept = issued["token"].as_str().context("token")?.to_string();
    drop(a);
    let c = Server::start_with_store_and_tweak(store.clone(), cfg).await?;
    let (status, who) = me(&c.base_url, &kept).await?;
    ensure!(
        status.is_success(),
        "a live registration did not survive restart: {status}: {who}"
    );
    let (status, _) = me(&c.base_url, &token).await?;
    ensure!(
        status == StatusCode::UNAUTHORIZED,
        "a revoked token came back after restart: {status}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_admin_can_revoke_or_clean_up() -> TestResult {
    let server = Server::start_with_tweak(tweak).await?;
    let (status, issued) = register(&server.base_url, json!({})).await?;
    ensure!(
        status == StatusCode::CREATED,
        "register -> {status}: {issued}"
    );
    let token = issued["token"].as_str().context("token")?.to_string();
    let listed = admin_list_tokens(&server.base_url).await?;
    let record_id = listed["tokens"]
        .as_array()
        .context("tokens")?
        .first()
        .and_then(|t| t["id"].as_str())
        .context("id")?
        .to_string();

    // A self-service principal (write, not admin) cannot revoke — itself included.
    let (status, body) = request(
        &server.base_url,
        reqwest::Method::DELETE,
        &format!("/api/v1/registration/tokens/{record_id}"),
        Some(&token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "non-admin revoke -> {status}: {body}"
    );

    // Nor can it clean up.
    let (status, body) = request(
        &server.base_url,
        reqwest::Method::POST,
        "/api/v1/registration/cleanup",
        Some(&token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "non-admin cleanup -> {status}: {body}"
    );

    // A missing credential is a challenge, not a leak.
    let (status, _) = request(
        &server.base_url,
        reqwest::Method::DELETE,
        &format!("/api/v1/registration/tokens/{record_id}"),
        None,
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::UNAUTHORIZED,
        "credential-less revoke -> {status}"
    );

    // The admin credential still works.
    let (status, _) = request(
        &server.base_url,
        reqwest::Method::DELETE,
        &format!("/api/v1/registration/tokens/{record_id}"),
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    ensure!(status.is_success(), "admin revoke -> {status}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn policy_changes_take_effect_without_restart() -> TestResult {
    let server = Server::start_with_tweak(|c| registration_cfg(c, false, Duration::ZERO)).await?;

    let (status, _) = register(&server.base_url, json!({})).await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "closed host answered {status}"
    );

    // Open it, with an invite code, at runtime.
    let (status, policy) = admin_put_policy(
        &server.base_url,
        json!({ "enabled": true, "invite_codes": ["open-sesame"] }),
    )
    .await?;
    ensure!(status.is_success(), "policy put -> {status}: {policy}");
    ensure!(policy["enabled"] == true, "policy: {policy}");
    ensure!(policy["invite_required"] == true, "policy: {policy}");

    // The invite is enforced immediately; a wrong/missing one is the same refusal.
    let (status, _) = register(&server.base_url, json!({})).await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "missing invite -> {status}"
    );
    let (status, _) = register(&server.base_url, json!({"invite_code":"wrong"})).await?;
    ensure!(status == StatusCode::FORBIDDEN, "wrong invite -> {status}");
    let (status, issued) = register(&server.base_url, json!({"invite_code":"open-sesame"})).await?;
    ensure!(
        status == StatusCode::CREATED,
        "right invite -> {status}: {issued}"
    );
    let token = issued["token"].as_str().context("token")?.to_string();

    // Closing the policy revokes the live token immediately on this instance.
    let (status, policy) = admin_put_policy(&server.base_url, json!({ "enabled": false })).await?;
    ensure!(status.is_success(), "policy put -> {status}: {policy}");
    let (status, _) = me(&server.base_url, &token).await?;
    ensure!(
        status == StatusCode::UNAUTHORIZED,
        "closed policy still accepts tokens: {status}"
    );

    // Invalid edits are rejected before anything is written.
    let (status, body) =
        admin_put_policy(&server.base_url, json!({"cache_ttl_secs": 9999})).await?;
    ensure!(
        status == StatusCode::BAD_REQUEST,
        "invalid policy -> {status}: {body}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rate_limit_answers_429_with_retry_after() -> TestResult {
    let server = Server::start_with_tweak(|c| {
        registration_cfg(c, true, Duration::ZERO);
        c.server.auth.registration.max_per_ip_per_hour = 1;
    })
    .await?;
    let (status, _) = register(&server.base_url, json!({})).await?;
    ensure!(status == StatusCode::CREATED, "first register -> {status}");
    let resp = reqwest::Client::new()
        .post(format!("{}/_auth/register", server.base_url))
        .json(&json!({}))
        .send()
        .await?;
    ensure!(
        resp.status() == StatusCode::TOO_MANY_REQUESTS,
        "second register -> {}",
        resp.status()
    );
    ensure!(
        resp.headers().contains_key("retry-after"),
        "429 must carry Retry-After"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn registered_token_cannot_start_mutating_ops_on_another_owner() -> TestResult {
    let server = Server::start_with_tweak(tweak).await?;
    let (status, issued) = register(&server.base_url, json!({})).await?;
    ensure!(status == StatusCode::CREATED, "register -> {status}: {issued}");
    let token = issued["token"].as_str().context("token")?.to_string();

    // A repository owned by somebody else, created by the admin.
    let create = reqwest::Client::new()
        .put(format!("{}/other/target", server.base_url))
        .bearer_auth(ADMIN_TOKEN)
        .send()
        .await?;
    ensure!(create.status().is_success(), "admin create -> {}", create.status());

    // The registered token may not run gc/compact/repair/follow on it.
    let (status, body) = request(
        &server.base_url,
        reqwest::Method::POST,
        "/other/target/api-browser/ops/gc",
        Some(&token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "registered token started a mutating op on another owner: {status}: {body}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn registered_token_reads_only_its_namespace() -> TestResult {
    let server = Server::start_with_tweak(|c| {
        crate::registration_cfg(c, true, Duration::ZERO);
        c.server.auth.anonymous_read = false; // private host: reads need a credential
    })
    .await?;
    let (status, issued) = register(&server.base_url, json!({})).await?;
    ensure!(status == StatusCode::CREATED, "register -> {status}: {issued}");
    let token = issued["token"].as_str().context("token")?.to_string();
    let namespace = issued["namespace"].as_str().context("namespace")?.to_string();

    // Another owner's private repository, created by the admin.
    let create = reqwest::Client::new()
        .put(format!("{}/other/private", server.base_url))
        .bearer_auth(ADMIN_TOKEN)
        .send()
        .await?;
    ensure!(create.status().is_success(), "admin create -> {}", create.status());

    // Read (smart HTTP and JSON API) outside the namespace is refused.
    let (status, body) = request(
        &server.base_url,
        reqwest::Method::GET,
        "/other/private.git/info/refs?service=git-upload-pack",
        Some(&token),
        None,
    )
    .await?;
    ensure!(status == StatusCode::FORBIDDEN, "foreign smart read -> {status}: {body}");
    let (status, _) = request(
        &server.base_url,
        reqwest::Method::GET,
        "/other/private/api-browser/refs",
        Some(&token),
        None,
    )
    .await?;
    ensure!(status == StatusCode::FORBIDDEN, "foreign API read -> {status}");

    // Own namespace: push auto-creates, clone reads.
    let src = TestRepo::synthetic(1, 1)?;
    let out = push(
        &src,
        &server.repo_url_with_userinfo(&namespace, "mine", "agent", &token),
    );
    ensure!(
        out.status.success(),
        "own-namespace push failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (status, _) = request(
        &server.base_url,
        reqwest::Method::GET,
        &format!("/{namespace}/mine.git/info/refs?service=git-upload-pack"),
        Some(&token),
        None,
    )
    .await?;
    ensure!(status == StatusCode::OK, "own-namespace read -> {status}");

    // The owner listing is filtered too.
    let (status, owners) = request(
        &server.base_url,
        reqwest::Method::GET,
        "/api/v1/owners",
        Some(&token),
        None,
    )
    .await?;
    ensure!(status == StatusCode::OK, "owners -> {status}: {owners}");
    let owners = owners.as_array().context("owners array")?;
    ensure!(
        owners.iter().any(|o| o == namespace.as_str()),
        "own owner missing from {owners:?}"
    );
    ensure!(
        !owners.iter().any(|o| o == "other"),
        "another owner leaked into the listing: {owners:?}"
    );

    // Anonymous reads stay closed on this host.
    let (status, _) = request(
        &server.base_url,
        reqwest::Method::GET,
        &format!("/{namespace}/mine.git/info/refs?service=git-upload-pack"),
        None,
        None,
    )
    .await?;
    ensure!(status == StatusCode::UNAUTHORIZED, "anonymous read -> {status}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn registration_rate_limit_works_behind_in_process_tls() -> TestResult {
    // The harness serves the router over plain TCP. This test drives the real
    // `walgit_server::serve` entrypoint with `tls.mode = self_signed`, which is
    // the branch that used to drop ConnectInfo (and therefore the rate limiter).
    let mut cfg = Config::default();
    cfg.store.backend = walgit_config::StoreBackend::Memory;
    cfg.store.memory_backend_intentional = true;
    cfg.store.bucket = "test".into();
    let cache = tempfile::tempdir()?;
    cfg.cache.dir = cache.path().to_path_buf();
    let port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0")?;
        probe.local_addr()?.port()
    };
    cfg.server.listen = format!("127.0.0.1:{port}").parse()?;
    cfg.server.public_url = Some(format!("https://127.0.0.1:{port}"));
    cfg.server.tls.mode = walgit_config::TlsMode::SelfSigned;
    cfg.server.auth.mode = AuthMode::Token;
    cfg.server.auth.anonymous_read = true;
    cfg.server.auth.tokens = vec![StaticToken {
        principal: "admin".into(),
        token: ADMIN_TOKEN.into(),
        token_env: None,
        write: true,
        admin: true,
    }];
    cfg.server.auth.registration.enabled = true;
    cfg.server.auth.registration.namespace_prefix = "agent-".into();
    cfg.server.auth.registration.max_per_ip_per_hour = 1;
    cfg.server.auth.registration.cache_ttl = Duration::ZERO;
    cfg.validate()?;

    let store: walgit_store::DynStore = MemoryStore::shared();
    let state = walgit_server::AppState::new(Arc::new(cfg), store).await?;
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let server_task = tokio::spawn(async move {
        let _ = walgit_server::serve(state, async move {
            let _ = shutdown_rx.await;
        })
        .await;
    });

    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()?;
    let base = format!("https://127.0.0.1:{port}");
    let mut ready = false;
    for _ in 0..100 {
        if client
            .get(format!("{base}/healthz"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ensure!(ready, "the TLS server did not become ready");

    let first = client
        .post(format!("{base}/_auth/register"))
        .json(&json!({}))
        .send()
        .await?;
    ensure!(
        first.status() == StatusCode::CREATED,
        "tls first register -> {}",
        first.status()
    );
    let second = client
        .post(format!("{base}/_auth/register"))
        .json(&json!({}))
        .send()
        .await?;
    ensure!(
        second.status() == StatusCode::TOO_MANY_REQUESTS,
        "TLS requests lost their peer address (rate limit skipped): second -> {}",
        second.status()
    );
    ensure!(
        second.headers().contains_key("retry-after"),
        "429 must carry Retry-After"
    );
    // Abort rather than send the shutdown signal: `serve`'s graceful path
    // flips process-global `walgit_wal::tasks` shutdown flags, which would make
    // every push in the other parallel tests answer 503. Aborting drops the
    // serve future without running that path; the sender is kept alive so the
    // shutdown future never resolves.
    server_task.abort();
    std::mem::forget(shutdown_tx);
    Ok(())
}
