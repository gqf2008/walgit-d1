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
    registration_cfg(cfg, true, Duration::from_secs(1));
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
    let server =
        Server::start_with_tweak(|c| registration_cfg(c, false, Duration::from_secs(1))).await?;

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
        registration_cfg(c, true, Duration::from_secs(1));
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
    ensure!(
        status == StatusCode::CREATED,
        "register -> {status}: {issued}"
    );
    let token = issued["token"].as_str().context("token")?.to_string();

    // A repository owned by somebody else, created by the admin.
    let create = reqwest::Client::new()
        .put(format!("{}/other/target", server.base_url))
        .bearer_auth(ADMIN_TOKEN)
        .send()
        .await?;
    ensure!(
        create.status().is_success(),
        "admin create -> {}",
        create.status()
    );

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
        crate::registration_cfg(c, true, Duration::from_secs(1));
        c.server.auth.anonymous_read = false; // private host: reads need a credential
    })
    .await?;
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

    // Another owner's private repository, created by the admin.
    let create = reqwest::Client::new()
        .put(format!("{}/other/private", server.base_url))
        .bearer_auth(ADMIN_TOKEN)
        .send()
        .await?;
    ensure!(
        create.status().is_success(),
        "admin create -> {}",
        create.status()
    );

    // Read (smart HTTP and JSON API) outside the namespace is refused.
    let (status, body) = request(
        &server.base_url,
        reqwest::Method::GET,
        "/other/private.git/info/refs?service=git-upload-pack",
        Some(&token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "foreign smart read -> {status}: {body}"
    );
    let (status, _) = request(
        &server.base_url,
        reqwest::Method::GET,
        "/other/private/api-browser/refs",
        Some(&token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "foreign API read -> {status}"
    );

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
    ensure!(
        status == StatusCode::UNAUTHORIZED,
        "anonymous read -> {status}"
    );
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
    cfg.server.auth.registration.cache_ttl = Duration::from_secs(1);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_namespace_claim_blocks_and_revoke_frees_it() -> TestResult {
    let server = Server::start_with_tweak(tweak).await?;
    let body = json!({ "namespace": "agent-claimed" });
    let (status, first) = register(&server.base_url, body.clone()).await?;
    ensure!(
        status == StatusCode::CREATED,
        "first register -> {status}: {first}"
    );

    // No repository and no principal exist yet: the reservation alone refuses
    // a second caller (the pre-reservation takeover race).
    let (status, second) = register(&server.base_url, body.clone()).await?;
    ensure!(
        status == StatusCode::BAD_REQUEST,
        "second claim of a live namespace -> {status}: {second}"
    );

    // Admin revoke frees the namespace for the next registration.
    let listed = admin_list_tokens(&server.base_url).await?;
    let id = listed["tokens"]
        .as_array()
        .context("tokens array")?
        .iter()
        .find(|t| t["namespace"] == "agent-claimed")
        .and_then(|t| t["id"].as_str())
        .context("claiming token in list")?
        .to_string();
    let (status, revoked) = request(
        &server.base_url,
        reqwest::Method::DELETE,
        &format!("/api/v1/registration/tokens/{id}"),
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    ensure!(status.is_success(), "revoke -> {status}: {revoked}");

    let (status, third) = register(&server.base_url, body).await?;
    ensure!(
        status == StatusCode::CREATED,
        "register after revoke -> {status}: {third}"
    );
    Ok(())
}

/// Every repo-scoped lane refuses a registered token outside its namespace and
/// serves its own. Run for both `anonymous_read` settings: isolation is about
/// the credential, not about whether anonymous readers exist.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_repo_route_in_the_matrix_isolates_a_registered_namespace() -> TestResult {
    for anonymous_read in [false, true] {
        lane_matrix(anonymous_read).await?;
    }
    Ok(())
}

async fn lane_matrix(anonymous_read: bool) -> TestResult {
    use base64::Engine as _;
    use ed25519_dalek::SigningKey;
    use sha2::{Digest, Sha256};
    use walgit_wal::collab::{Entry, sign_entry};

    let server = Server::start_with_tweak(move |c| {
        crate::registration_cfg(c, true, Duration::from_secs(1));
        c.server.auth.anonymous_read = anonymous_read;
    })
    .await?;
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

    // Own repo: pushed with the registered token (auto-create).
    let own_src = TestRepo::synthetic(2, 2)?;
    let out = push(
        &own_src,
        &server.repo_url_with_userinfo(&namespace, "mine", "agent", &token),
    );
    ensure!(
        out.status.success(),
        "own push failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Foreign repo: created and pushed by the admin, so it exists with content.
    let other_src = TestRepo::synthetic(3, 3)?;
    let out = push(
        &other_src,
        &server.repo_url_with_userinfo("other", "private", "admin", ADMIN_TOKEN),
    );
    ensure!(
        out.status.success(),
        "admin push failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // A registered token cannot write another owner's repo either.
    let denied = push(
        &own_src,
        &server.repo_url_with_userinfo("other", "private", "agent", &token),
    );
    ensure!(
        !denied.status.success(),
        "registered token pushed to another owner's repo"
    );

    let base = &server.base_url;
    let own = |sub: &str| format!("/{namespace}/mine{sub}");
    let foreign = |sub: &str| format!("/other/private{sub}");

    // Read lanes: own 2xx, foreign 403 — identical under both anonymous_read
    // settings (a presented credential is never downgraded to anonymous).
    let read_lanes = [
        (
            "smart read",
            own(".git/info/refs?service=git-upload-pack"),
            foreign(".git/info/refs?service=git-upload-pack"),
        ),
        (
            "api refs",
            own("/api-browser/refs"),
            foreign("/api-browser/refs"),
        ),
        (
            "repo settings",
            own("/api-browser/settings"),
            foreign("/api-browser/settings"),
        ),
        (
            "policy",
            own("/api-browser/policy"),
            foreign("/api-browser/policy"),
        ),
        ("bundles", own("/bundles/list"), foreign("/bundles/list")),
        (
            "tasks",
            own("/api-browser/tasks"),
            foreign("/api-browser/tasks"),
        ),
        (
            "ops list",
            own("/api-browser/ops"),
            foreign("/api-browser/ops"),
        ),
    ];
    for (lane, own_path, foreign_path) in read_lanes {
        let (status, body) =
            request(base, reqwest::Method::GET, &own_path, Some(&token), None).await?;
        // `bundles` answers 404 on a repo with no bundle objects: the handler
        // ran, which is what isolation is about.
        let own_ok = status.is_success() || (lane == "bundles" && status == StatusCode::NOT_FOUND);
        ensure!(own_ok, "{lane}: own read -> {status}: {body}");
        let (status, body) = request(
            base,
            reqwest::Method::GET,
            &foreign_path,
            Some(&token),
            None,
        )
        .await?;
        ensure!(
            status == StatusCode::FORBIDDEN,
            "{lane}: foreign read -> {status}: {body}"
        );
    }

    // LFS: upload under own, read back, batch; foreign upload and GET refused.
    let lfs_bytes = b"registered-lane lfs object";
    let oid = hex::encode(Sha256::digest(lfs_bytes));
    let client = reqwest::Client::new();
    let put = client
        .put(format!(
            "{base}{}",
            own(&format!(".git/info/lfs/objects/{oid}"))
        ))
        .bearer_auth(&token)
        .body(lfs_bytes.to_vec())
        .send()
        .await?;
    ensure!(put.status().is_success(), "own LFS put -> {}", put.status());
    let get = client
        .get(format!(
            "{base}{}",
            own(&format!(".git/info/lfs/objects/{oid}"))
        ))
        .bearer_auth(&token)
        .send()
        .await?;
    ensure!(get.status().is_success(), "own LFS get -> {}", get.status());
    let put_foreign = client
        .put(format!(
            "{base}{}",
            foreign(&format!(".git/info/lfs/objects/{oid}"))
        ))
        .bearer_auth(&token)
        .body(lfs_bytes.to_vec())
        .send()
        .await?;
    ensure!(
        put_foreign.status() == StatusCode::FORBIDDEN,
        "foreign LFS put -> {}",
        put_foreign.status()
    );
    let (status, body) = request(
        base,
        reqwest::Method::GET,
        &foreign(&format!(".git/info/lfs/objects/{oid}")),
        Some(&token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "foreign LFS get -> {status}: {body}"
    );
    let batch = json!({
        "operation": "download",
        "transfers": ["basic"],
        "objects": [{ "oid": oid, "size": lfs_bytes.len() }],
    });
    let (status, body) = request(
        base,
        reqwest::Method::POST,
        &own(".git/info/lfs/objects/batch"),
        Some(&token),
        Some(batch.clone()),
    )
    .await?;
    ensure!(status.is_success(), "own LFS batch -> {status}: {body}");
    let (status, body) = request(
        base,
        reqwest::Method::POST,
        &foreign(".git/info/lfs/objects/batch"),
        Some(&token),
        Some(batch),
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "foreign LFS batch -> {status}: {body}"
    );

    // Repo create: own namespace succeeds, another owner is refused.
    let (status, body) = request(
        base,
        reqwest::Method::PUT,
        &format!("/{namespace}/fresh"),
        Some(&token),
        None,
    )
    .await?;
    ensure!(status.is_success(), "own repo create -> {status}: {body}");
    let (status, body) = request(
        base,
        reqwest::Method::PUT,
        "/other/fresh",
        Some(&token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "foreign repo create -> {status}: {body}"
    );

    // Collab write: a signed entry is accepted in the own namespace and
    // refused (before the body matters) in the foreign one.
    let key = SigningKey::from_bytes(&[9u8; 32]);
    let public_key =
        base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes());
    let (status, body) = request(
        base,
        reqwest::Method::POST,
        &own("/api-browser/collab/principal"),
        Some(&token),
        Some(json!({ "principal": namespace, "public_key": public_key })),
    )
    .await?;
    ensure!(
        status.is_success(),
        "own collab principal -> {status}: {body}"
    );
    let mut entry = Entry {
        version: 1,
        kind: "issue".into(),
        id: "lane-card".into(),
        actor: namespace.clone(),
        ts: 1_760_000_000,
        parent: String::new(),
        refs: None,
        body: json!({ "title": "lane" }),
        sig: String::new(),
    };
    entry.sig = sign_entry(&mut entry, &key);
    let (status, body) = request(
        base,
        reqwest::Method::POST,
        &own("/api-browser/collab/entries"),
        Some(&token),
        Some(json!({ "entry": entry })),
    )
    .await?;
    ensure!(status.is_success(), "own collab entry -> {status}: {body}");
    let (status, body) = request(
        base,
        reqwest::Method::POST,
        &foreign("/api-browser/collab/entries"),
        Some(&token),
        Some(json!({ "entry": "not even an entry" })),
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "foreign collab write -> {status}: {body}"
    );

    // The owner listing is filtered to the token's namespace.
    let (status, owners) = request(
        base,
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

    // Anonymous reads follow the host setting; a presented foreign credential
    // is always refused above, whatever this switch says.
    let (status, _) = request(
        base,
        reqwest::Method::GET,
        &own(".git/info/refs?service=git-upload-pack"),
        None,
        None,
    )
    .await?;
    if anonymous_read {
        ensure!(status == StatusCode::OK, "anonymous read -> {status}");
    } else {
        ensure!(
            status == StatusCode::UNAUTHORIZED,
            "anonymous read -> {status}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auth_mode_none_refuses_a_policy_that_enables_registration() -> TestResult {
    // `Config::validate` refuses `registration.enabled` under mode `none`
    // (every caller is already admin there). The runtime policy object must
    // not be a way around that rule.
    let server = Server::start_with_tweak(|c| {
        c.server.auth.mode = AuthMode::None;
        c.server.auth.anonymous_read = true;
    })
    .await?;
    let (status, body) = request(
        &server.base_url,
        reqwest::Method::PUT,
        "/api/v1/registration",
        None,
        Some(json!({ "enabled": true })),
    )
    .await?;
    ensure!(
        status == StatusCode::BAD_REQUEST,
        "enabling registration under mode none -> {status}: {body}"
    );

    // A policy edit that does not enable it is still accepted.
    let (status, body) = request(
        &server.base_url,
        reqwest::Method::PUT,
        "/api/v1/registration",
        None,
        Some(json!({ "max_per_ip_per_hour": 9 })),
    )
    .await?;
    ensure!(status.is_success(), "non-enabling edit -> {status}: {body}");
    ensure!(
        body["max_per_ip_per_hour"] == 9,
        "policy edit did not land: {body}"
    );

    // Even if a policy object somehow carries enabled = true, the endpoint
    // refuses under mode none (it cannot be set through the API above).
    let (status, body) = register(&server.base_url, json!({})).await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "register under mode none -> {status}: {body}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn metrics_are_admin_only() -> TestResult {
    // The rendered exposition names repositories in its labels; a registered
    // token (or an anonymous caller on a read-open host) must not scrape it.
    let server = Server::start_with_tweak(tweak).await?;
    let (status, issued) = register(&server.base_url, json!({})).await?;
    ensure!(
        status == StatusCode::CREATED,
        "register -> {status}: {issued}"
    );
    let token = issued["token"].as_str().context("token")?.to_string();

    let (status, body) = request(
        &server.base_url,
        reqwest::Method::GET,
        "/metrics",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::OK,
        "admin metrics -> {status}: {body}"
    );
    let text = body["raw"].as_str().unwrap_or_default();
    ensure!(text.contains("walgit_"), "metrics body looks empty");

    let (status, body) = request(
        &server.base_url,
        reqwest::Method::GET,
        "/metrics",
        Some(&token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "registered token scraped metrics -> {status}: {body}"
    );

    let (status, _) = request(
        &server.base_url,
        reqwest::Method::GET,
        "/metrics",
        None,
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::UNAUTHORIZED,
        "anonymous scrape -> {status}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_bound_namespace_is_freed_by_an_admin_principal_delete() -> TestResult {
    // `wg auth register --repo` binds the checkout key as host/principals/<ns>.
    // Revoke/cleanup drop the namespace claim but not that principal, so the
    // name stays taken until an admin deletes the principal.
    let server = Server::start_with_tweak(tweak).await?;
    let body = json!({ "namespace": "agent-bound" });
    let (status, issued) = register(&server.base_url, body.clone()).await?;
    ensure!(
        status == StatusCode::CREATED,
        "register -> {status}: {issued}"
    );
    let token = issued["token"].as_str().context("token")?.to_string();
    let (status, resp) = request(
        &server.base_url,
        reqwest::Method::PUT,
        "/api/v1/principals/agent-bound",
        Some(&token),
        Some(json!({ "public_key": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=" })),
    )
    .await?;
    ensure!(status.is_success(), "principal put -> {status}: {resp}");

    let listed = admin_list_tokens(&server.base_url).await?;
    let id = listed["tokens"]
        .as_array()
        .context("tokens array")?
        .iter()
        .find(|t| t["namespace"] == "agent-bound")
        .and_then(|t| t["id"].as_str())
        .context("bound token in list")?
        .to_string();
    let (status, revoked) = request(
        &server.base_url,
        reqwest::Method::DELETE,
        &format!("/api/v1/registration/tokens/{id}"),
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    ensure!(status.is_success(), "revoke -> {status}: {revoked}");

    // The claim is gone but the principal still pins the name.
    let (status, resp) = register(&server.base_url, body.clone()).await?;
    ensure!(
        status == StatusCode::BAD_REQUEST,
        "a key-bound namespace was re-registered after revoke -> {status}: {resp}"
    );

    // An admin can delete any principal; the name is then free again.
    let (status, resp) = request(
        &server.base_url,
        reqwest::Method::DELETE,
        "/api/v1/principals/agent-bound",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    ensure!(
        status.is_success(),
        "admin principal delete -> {status}: {resp}"
    );
    let (status, resp) = register(&server.base_url, body).await?;
    ensure!(
        status == StatusCode::CREATED,
        "register after the principal delete -> {status}: {resp}"
    );

    // The admin relaxation is admin-only: a self-service token still cannot
    // delete someone else's principal.
    let (_, fresh) = register(&server.base_url, json!({ "namespace": "agent-other" })).await?;
    let fresh_token = fresh["token"].as_str().context("fresh token")?.to_string();
    let (status, resp) = request(
        &server.base_url,
        reqwest::Method::DELETE,
        "/api/v1/principals/agent-bound",
        Some(&fresh_token),
        None,
    )
    .await?;
    ensure!(
        status == StatusCode::FORBIDDEN,
        "a self-service token deleted another principal -> {status}: {resp}"
    );
    Ok(())
}
