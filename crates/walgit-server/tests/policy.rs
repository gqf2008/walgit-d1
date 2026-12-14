#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::dbg_macro
)]
// Tests may panic freely (the intent recorded in clippy.toml); helpers outside
// #[test] fns are not covered by allow-*-in-tests, so each test target opts out.
//! Per-repo push policy: HTTP get/put/delete and receive-pack enforcement.
mod harness;

type TestResult = anyhow::Result<()>;
use anyhow::Context;
use harness::{Server, TestRepo, git_in};
use std::process::Command;

const PROTECT_MAIN: &str = r#"{
  "version": 1,
  "rules": [
    {
      "name": "lock-main",
      "match": { "refs": ["refs/heads/main"] },
      "effect": {
        "protect": { "restricts": ["delete", "force-push"] }
      }
    }
  ]
}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn policy_http_roundtrip() -> TestResult {
    let server = Server::start().await?;
    server.put_repo("t", "r").await?;

    let client = reqwest::Client::new();
    let url = format!("{}/t/r/policy", server.base_url);

    let empty = client.get(&url).send().await?;
    assert_eq!(empty.status(), 200);
    let body: serde_json::Value = empty.json().await?;
    assert_eq!(body["rules"].as_array().unwrap().len(), 0);

    let put = client
        .put(&url)
        .header("content-type", "application/json")
        .body(PROTECT_MAIN)
        .send()
        .await?;
    assert_eq!(
        put.status(),
        204,
        "{}",
        put.text().await.unwrap_or_default()
    );

    let got = client.get(&url).send().await?;
    let body: serde_json::Value = got.json().await?;
    assert_eq!(body["rules"][0]["name"], "lock-main");
    assert_eq!(body["rules"][0]["match"]["refs"][0], "refs/heads/main");

    let del = client.delete(&url).send().await?;
    assert_eq!(del.status(), 204);
    let empty = client.get(&url).send().await?;
    let body: serde_json::Value = empty.json().await?;
    assert_eq!(body["rules"].as_array().unwrap().len(), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn policy_missing_repo_is_404() -> TestResult {
    let server = Server::start().await?;
    let status = reqwest::Client::new()
        .get(format!("{}/no/such/policy", server.base_url))
        .send()
        .await?
        .status();
    assert_eq!(status, 404);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn protected_main_rejects_force_and_delete() -> TestResult {
    let server = Server::start().await?;
    server.put_repo("t", "r").await?;
    let put = reqwest::Client::new()
        .put(format!("{}/t/r/policy", server.base_url))
        .header("content-type", "application/json")
        .body(PROTECT_MAIN)
        .send()
        .await?;
    assert_eq!(put.status(), 204);

    let src = TestRepo::synthetic(1, 1)?;
    git_in(&src, &["commit", "--allow-empty", "-m", "a"])?;
    git_in(&src, &["branch", "-M", "main"])?;
    git_in(
        &src,
        &["remote", "add", "origin", &server.repo_url("t", "r")],
    )?;
    git_in(&src, &["push", "origin", "main"])?;

    // Unrelated history + --force: policy, not CAS, must reject.
    git_in(&src, &["checkout", "--orphan", "other"])?;
    git_in(&src, &["commit", "--allow-empty", "-m", "other"])?;
    let force = Command::new("git")
        .current_dir(&*src)
        .args(["push", "--force", "origin", "other:main"])
        .output()?;
    let stderr = String::from_utf8_lossy(&force.stderr);
    assert!(
        !force.status.success(),
        "force-push of protected main succeeded: {stderr}"
    );
    assert!(
        stderr.contains("lock-main") || stderr.contains("rejected by rule"),
        "stderr should name the rule: {stderr}"
    );

    let del = Command::new("git")
        .current_dir(&*src)
        .args(["push", "origin", ":refs/heads/main"])
        .output()?;
    let stderr = String::from_utf8_lossy(&del.stderr);
    assert!(!del.status.success(), "delete of protected main succeeded");
    assert!(
        stderr.contains("lock-main") || stderr.contains("rejected by rule"),
        "stderr should name the rule: {stderr}"
    );

    // Unprotected branch may be force-pushed (orphan onto a new name).
    git_in(&src, &["checkout", "--orphan", "topic"])?;
    git_in(&src, &["commit", "--allow-empty", "-m", "topic"])?;
    git_in(&src, &["push", "origin", "topic"])?;
    git_in(&src, &["checkout", "--orphan", "topic2"])?;
    git_in(&src, &["commit", "--allow-empty", "-m", "topic-other"])?;
    git_in(&src, &["push", "--force", "origin", "topic2:topic"])
        .context("force-push of unprotected topic")?;

    // After clearing policy, force-push of main is allowed.
    let cleared = reqwest::Client::new()
        .delete(format!("{}/t/r/policy", server.base_url))
        .send()
        .await?;
    assert_eq!(cleared.status(), 204);
    git_in(&src, &["push", "--force", "origin", "other:main"])?;
    Ok(())
}

/// A full `policy.json` envelope (the shape in `skills/workflow/SKILL.md` §9), enforced
/// through the real receive path: a non-bypass agent may create/update
/// `refs/heads/feat/**` but not rewrite or delete it, and cannot create,
/// rewrite or delete the record/inbox/notes namespaces; only the leader seeds
/// `refs/issues/**`.
const FULL_ENVELOPE: &str = r#"{
  "version": 1,
  "groups": [
    { "name": "leaders", "members": ["alice"] },
    { "name": "agents",  "members": ["bob"] }
  ],
  "rules": [
    {
      "name": "lock-main",
      "match": { "refs": ["refs/heads/main"] },
      "effect": { "protect": { "restricts": ["create", "update", "delete", "force-push"], "bypass": ["group:leaders"] } }
    },
    {
      "name": "work-code-no-rewrite",
      "match": { "refs": ["refs/heads/feat/**"] },
      "effect": { "protect": { "restricts": ["delete", "force-push"], "bypass": ["group:leaders"] } }
    },
    {
      "name": "issue-record-create-and-no-rewrite",
      "match": { "refs": ["refs/issues/**"] },
      "effect": { "protect": { "restricts": ["create", "delete", "force-push"], "bypass": ["group:leaders"] } }
    },
    {
      "name": "agent-inbox-append-only",
      "match": { "refs": ["refs/agent-*/inbox"] },
      "effect": { "protect": { "restricts": ["delete", "force-push"], "bypass": ["group:leaders"] } }
    },
    {
      "name": "notes-annotations",
      "match": { "refs": ["refs/notes/**"] },
      "effect": { "protect": { "restricts": ["delete", "force-push"], "bypass": ["group:leaders"] } }
    }
  ]
}"#;

async fn start_leader_and_agent() -> anyhow::Result<Server> {
    Server::start_with_tweak(|cfg| {
        cfg.server.auth.mode = walgit_config::AuthMode::Token;
        cfg.server.auth.anonymous_read = false;
        cfg.server.auth.tokens = vec![
            walgit_config::StaticToken {
                principal: "alice".into(),
                token: "alice-s3cret".into(),
                token_env: None,
                write: true,
                admin: true,
            },
            walgit_config::StaticToken {
                principal: "bob".into(),
                token: "bob-s3cret".into(),
                token_env: None,
                write: true,
                admin: false,
            },
        ];
    })
    .await
}

/// Push `refspec` from `src` with the transport identity of `token`. Returns
/// success and the server's stderr.
fn push_ref(
    src: &TestRepo,
    server: &Server,
    token: &str,
    refspec: &str,
    force: bool,
) -> (bool, String) {
    let url = server.repo_url_with_userinfo("t", "r", "git", token);
    let mut args: Vec<String> = vec!["push".into()];
    if force {
        args.push("--force".into());
    }
    args.push(url);
    args.push(refspec.into());
    match Command::new("git").current_dir(&src.dir).args(&args).output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stderr).to_string()),
        Err(e) => (false, e.to_string()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_envelope_protects_git_native_refs() -> TestResult {
    let server = start_leader_and_agent().await?;
    let status = reqwest::Client::new()
        .put(format!("{}/t/r", server.base_url))
        .bearer_auth("alice-s3cret")
        .send()
        .await?
        .status();
    assert!(status.is_success(), "repo create with bearer: {status}");

    let put = reqwest::Client::new()
        .put(format!("{}/t/r/policy", server.base_url))
        .bearer_auth("alice-s3cret")
        .header("content-type", "application/json")
        .body(FULL_ENVELOPE)
        .send()
        .await?;
    assert_eq!(put.status(), 204, "{}", put.text().await?);

    let src = TestRepo::synthetic(1, 1)?;

    // Leader seeds main; the agent creates and fast-forwards a work branch.
    let (ok, err) = push_ref(&src, &server, "alice-s3cret", "main:refs/heads/main", false);
    assert!(ok, "leader seeding main failed: {err}");
    let (ok, err) = push_ref(&src, &server, "bob-s3cret", "main:refs/heads/feat/w-01", false);
    assert!(ok, "agent creating feat/w-01 failed: {err}");
    git_in(&src, &["checkout", "-q", "-B", "feat/w-01"])?;
    git_in(&src, &["commit", "-q", "--allow-empty", "-m", "feat two"])?;
    let (ok, err) = push_ref(
        &src,
        &server,
        "bob-s3cret",
        "feat/w-01:refs/heads/feat/w-01",
        false,
    );
    assert!(ok, "agent fast-forwarding feat/w-01 failed: {err}");

    // A disjoint history for force-push attempts.
    git_in(&src, &["checkout", "-q", "--orphan", "other"])?;
    git_in(&src, &["commit", "-q", "--allow-empty", "-m", "other"])?;

    // main: force-push and delete denied for the agent.
    let (ok, err) = push_ref(&src, &server, "bob-s3cret", "other:refs/heads/main", true);
    assert!(
        !ok,
        "agent force-push of main must be rejected; stderr: {err}"
    );
    assert!(
        err.contains("lock-main"),
        "stderr should name lock-main: {err}"
    );
    let (ok, err) = push_ref(&src, &server, "bob-s3cret", ":refs/heads/main", false);
    assert!(!ok, "agent delete of main must be rejected; stderr: {err}");

    // feat/**: force-push and delete denied (the fast-forward above was allowed).
    let (ok, err) = push_ref(
        &src,
        &server,
        "bob-s3cret",
        "other:refs/heads/feat/w-01",
        true,
    );
    assert!(
        !ok,
        "agent force-push of feat/** must be rejected; stderr: {err}"
    );
    assert!(
        err.contains("work-code-no-rewrite"),
        "stderr should name work-code-no-rewrite: {err}"
    );
    let (ok, _) = push_ref(&src, &server, "bob-s3cret", ":refs/heads/feat/w-01", false);
    assert!(!ok, "agent delete of feat/** must be rejected");

    // refs/issues/**: only the leader may seed, and the agent cannot rewrite or delete.
    let (ok, err) = push_ref(&src, &server, "bob-s3cret", "main:refs/issues/w-01", false);
    assert!(
        !ok,
        "agent create of refs/issues/** must be rejected; stderr: {err}"
    );
    assert!(
        err.contains("issue-record-create-and-no-rewrite"),
        "stderr should name the issue rule: {err}"
    );
    let (ok, err) = push_ref(&src, &server, "alice-s3cret", "main:refs/issues/w-01", false);
    assert!(ok, "leader seeding refs/issues/w-01 failed: {err}");
    // Ordinary agents may append (fast-forward update) to a seeded record ref.
    let (ok, err) = push_ref(
        &src,
        &server,
        "bob-s3cret",
        "feat/w-01:refs/issues/w-01",
        false,
    );
    assert!(
        ok,
        "agent fast-forward append on refs/issues/** failed: {err}"
    );
    let (ok, _) = push_ref(&src, &server, "bob-s3cret", "other:refs/issues/w-01", true);
    assert!(!ok, "agent force-push of refs/issues/** must be rejected");
    let (ok, _) = push_ref(&src, &server, "bob-s3cret", ":refs/issues/w-01", false);
    assert!(!ok, "agent delete of refs/issues/** must be rejected");

    // `**` covers nested refs too; refusing the D/F collision itself is a
    // separate host card, but the policy must already deny the agent's create.
    let (ok, _) = push_ref(
        &src,
        &server,
        "bob-s3cret",
        "main:refs/issues/w-99/evil",
        false,
    );
    assert!(
        !ok,
        "agent create of a nested refs/issues/** ref must be rejected"
    );

    // refs/agent-*/inbox: append-only (create is allowed, rewrite/delete are not).
    let (ok, err) = push_ref(&src, &server, "bob-s3cret", "main:refs/agent-bob/inbox", false);
    assert!(ok, "agent create of its inbox failed: {err}");
    let (ok, _) = push_ref(&src, &server, "bob-s3cret", "other:refs/agent-bob/inbox", true);
    assert!(!ok, "agent force-push of refs/agent-*/inbox must be rejected");
    let (ok, _) = push_ref(&src, &server, "bob-s3cret", ":refs/agent-bob/inbox", false);
    assert!(!ok, "agent delete of refs/agent-*/inbox must be rejected");

    // refs/notes/**: same append-only shape.
    let (ok, err) = push_ref(&src, &server, "bob-s3cret", "main:refs/notes/commits", false);
    assert!(ok, "agent create of refs/notes/** failed: {err}");
    let (ok, _) = push_ref(&src, &server, "bob-s3cret", "other:refs/notes/commits", true);
    assert!(!ok, "agent force-push of refs/notes/** must be rejected");
    let (ok, _) = push_ref(&src, &server, "bob-s3cret", ":refs/notes/commits", false);
    assert!(!ok, "agent delete of refs/notes/** must be rejected");

    Ok(())
}

/// A stored document that no longer validates (e.g. an `@tag` left by an
/// older host) must fail pushes **closed** and name the problem, while staying
/// readable so an admin can repair it: `GET /policy` returns the stored bytes
/// with `x-walgit-policy-valid: false`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stored_invalid_policy_fails_closed_and_stays_readable() -> TestResult {
    use walgit_store::{PutBody, PutMode};

    let server = Server::start().await?;
    server.put_repo("t", "r").await?;

    let src = TestRepo::synthetic(1, 1)?;
    git_in(
        &src,
        &["remote", "add", "origin", &server.repo_url("t", "r")],
    )?;
    git_in(&src, &["push", "origin", "main"])?;

    // Write a document the current loader refuses (an unbound @tag). PUT would
    // reject it; this simulates one stored by an older host or a direct write.
    let key = walgit_proto::keys::policy_key("t", "r");
    let bad = br#"{"version":1,"groups":[{"name":"g","members":["@okta:sre"]}],"rules":[]}"#;
    let store: walgit_store::DynStore = server.store.clone();
    store
        .put(
            &key,
            PutBody::from(bad.to_vec()),
            PutMode::Overwrite.into(),
        )
        .await?;

    let resp = reqwest::Client::new()
        .get(format!("{}/t/r/policy", server.base_url))
        .send()
        .await?;
    assert_eq!(resp.status(), 200, "GET must return the offending document");
    assert_eq!(
        resp.headers()
            .get("x-walgit-policy-valid")
            .and_then(|v| v.to_str().ok()),
        Some("false"),
        "the validity header must flag the stored document"
    );
    let body = resp.text().await?;
    assert_eq!(
        body.as_bytes(),
        bad.as_slice(),
        "GET must return the bytes verbatim"
    );

    // The push lane fails closed and prints the policy problem on the sideband.
    git_in(&src, &["checkout", "-q", "--orphan", "other"])?;
    git_in(&src, &["commit", "-q", "--allow-empty", "-m", "other"])?;
    let out = Command::new("git")
        .current_dir(&src.dir)
        .args(["push", "--force", "origin", "other:refs/heads/main"])
        .output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "a push with an invalid stored policy must fail; stderr: {stderr}"
    );
    assert!(
        stderr.contains("policy.json"),
        "stderr should name policy.json: {stderr}"
    );
    assert!(
        !stderr.contains("policy.json: policy.json"),
        "the refusal must not double the policy.json prefix: {stderr}"
    );
    Ok(())
}
