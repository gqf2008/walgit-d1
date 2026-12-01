//! `walgit repo` HTTP reads (issue #61): the typed host-backed commands run
//! against a live harness server — no bucket credentials on the caller side.
//! The commands print to stdout; the contract asserted here is the round
//! trip (URL building, auth header, status handling) — response shapes are
//! the server suite's own subject.

mod harness;

use std::sync::Arc;

use anyhow::Result;
use harness::{Server, TestRepo, git_in};
use walgit_cli::repo::run;
use walgit_cli::{Conn, RepoAction};

fn conn(server: &Server) -> Conn {
    Conn {
        url: Some(server.base_url.clone()),
        token: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repo_http_reads_round_trip() -> Result<()> {
    let server = Server::start().await?;
    server.put_repo("t", "cli").await?;
    let src = TestRepo::synthetic(2, 1)?;
    git_in(
        &src,
        &["remote", "add", "origin", &server.repo_url("t", "cli")],
    )?;
    git_in(&src, &["push", "-q", "origin", "main"])?;
    let conn = conn(&server);
    let cfg = Arc::new(walgit_config::Config::default());

    // refs — the cheap discovery read.
    run(
        RepoAction::Refs {
            repo: "t/cli".into(),
            kind: None,
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;

    // resolve main → feeds commit/commits; a bogus rev must error.
    run(
        RepoAction::Resolve {
            repo: "t/cli".into(),
            rev: "main".into(),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    assert!(
        run(
            RepoAction::Resolve {
                repo: "t/cli".into(),
                rev: "no-such-branch".into(),
                conn: conn.clone(),
            },
            &cfg,
        )
        .await
        .is_err(),
        "resolving a nonexistent rev is an error"
    );

    // tree / blob (JSON envelope and --raw bytes).
    run(
        RepoAction::Tree {
            repo: "t/cli".into(),
            rev: "main".into(),
            path: String::new(),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Blob {
            repo: "t/cli".into(),
            rev: "main".into(),
            path: "f0_0.txt".into(),
            raw: false,
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Blob {
            repo: "t/cli".into(),
            rev: "main".into(),
            path: "f0_0.txt".into(),
            raw: true,
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;

    // commits / commit / merge-base / diff / blame / ref-by-name / archive /
    // ops / owners — the rest of the repo-scoped read surface.
    run(
        RepoAction::Commits {
            repo: "t/cli".into(),
            ref_: Some("main".into()),
            n: Some(5),
            skip: None,
            path: None,
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    let sha = git_in(&src, &["rev-parse", "main"])?.trim().to_string();
    run(
        RepoAction::Commit {
            repo: "t/cli".into(),
            sha: sha.clone(),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::MergeBase {
            repo: "t/cli".into(),
            from: "main".into(),
            to: "main".into(),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Diff {
            repo: "t/cli".into(),
            from: sha.clone(),
            to: "main".into(),
            format: None,
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Blame {
            repo: "t/cli".into(),
            rev: "main".into(),
            path: "f0_0.txt".into(),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Ref {
            repo: "t/cli".into(),
            name: "refs/heads/main".into(),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    let archive = tempfile::tempdir()?;
    let archive_file = archive.path().join("a.tar.gz");
    run(
        RepoAction::Archive {
            repo: "t/cli".into(),
            rev: "main".into(),
            format: None,
            out: Some(archive_file.clone()),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    assert!(
        std::fs::metadata(&archive_file)?.len() > 0,
        "the archive carries bytes"
    );
    run(
        RepoAction::Overview {
            repo: "t/cli".into(),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Ops {
            repo: "t/cli".into(),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Owners {
            owner: None,
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Owners {
            owner: Some("t".into()),
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;
    run(
        RepoAction::Tasks {
            repo: "t/cli".into(),
            follow: None,
            conn: conn.clone(),
        },
        &cfg,
    )
    .await?;

    // A nonexistent repository surfaces the HTTP status, not a hang.
    assert!(
        run(
            RepoAction::Refs {
                repo: "t/ghost".into(),
                kind: None,
                conn,
            },
            &cfg,
        )
        .await
        .is_err(),
        "reading a nonexistent repository is an error"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repo_http_reads_carry_the_bearer_and_surface_401() -> Result<()> {
    let server = Server::start_with_tweak(|cfg| {
        cfg.server.auth.mode = walgit_config::AuthMode::Token;
        // The strict shape: anonymous reads off, so a bare request meets 401.
        cfg.server.auth.anonymous_read = false;
        cfg.server.auth.tokens = vec![walgit_config::StaticToken {
            principal: "t".into(),
            token: "s3cret".into(),
            token_env: None,
            write: true,
            admin: false,
        }];
    })
    .await?;
    // put_repo carries no credential; token mode needs the bearer on create.
    let status = reqwest::Client::new()
        .put(format!("{}/t/tok", server.base_url))
        .bearer_auth("s3cret")
        .send()
        .await?
        .status();
    assert!(status.is_success(), "repo create with bearer: {status}");
    let cfg = Arc::new(walgit_config::Config::default());

    // No credential: the server's 401 surfaces as a diagnostic error.
    let bare = conn(&server);
    let result = run(
        RepoAction::Refs {
            repo: "t/tok".into(),
            kind: None,
            conn: bare,
        },
        &cfg,
    )
    .await;
    assert!(result.is_err(), "a token-mode host refuses bare reads");

    // With the bearer: the same read succeeds.
    let authed = Conn {
        url: Some(server.base_url.clone()),
        token: Some("s3cret".into()),
    };
    run(
        RepoAction::Refs {
            repo: "t/tok".into(),
            kind: None,
            conn: authed,
        },
        &cfg,
    )
    .await?;
    Ok(())
}

fn token_conn(server: &Server, token: &str) -> Conn {
    Conn {
        url: Some(server.base_url.clone()),
        token: Some(token.into()),
    }
}

fn token_mode_cfg(cfg: &mut walgit_config::Config) {
    cfg.server.auth.mode = walgit_config::AuthMode::Token;
    cfg.server.auth.anonymous_read = true;
    cfg.server.auth.tokens = vec![
        walgit_config::StaticToken {
            principal: "admin".into(),
            token: "admin-secret".into(),
            token_env: None,
            write: true,
            admin: true,
        },
        walgit_config::StaticToken {
            principal: "writer".into(),
            token: "writer-secret".into(),
            token_env: None,
            write: true,
            admin: false,
        },
    ];
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repo_delete_is_admin_only_and_needs_yes() -> Result<()> {
    let server = Server::start_with_tweak(token_mode_cfg).await?;
    let cfg = Arc::new(walgit_config::Config::default());
    let admin = token_conn(&server, "admin-secret");
    let writer = token_conn(&server, "writer-secret");

    let status = reqwest::Client::new()
        .put(format!("{}/t/del", server.base_url))
        .bearer_auth("admin-secret")
        .send()
        .await?
        .status();
    assert!(status.is_success(), "create -> {status}");

    // The confirmation gate refuses before any request.
    assert!(
        run(
            RepoAction::Delete {
                repo: "t/del".into(),
                conn: admin.clone(),
                yes: false,
            },
            &cfg,
        )
        .await
        .is_err(),
        "delete without --yes must refuse"
    );

    // A non-admin token is refused by the server (403), and the repo survives.
    assert!(
        run(
            RepoAction::Delete {
                repo: "t/del".into(),
                conn: writer.clone(),
                yes: true,
            },
            &cfg,
        )
        .await
        .is_err(),
        "a non-admin token must not delete"
    );
    assert!(
        run(
            RepoAction::Refs {
                repo: "t/del".into(),
                kind: None,
                conn: admin.clone(),
            },
            &cfg,
        )
        .await
        .is_ok(),
        "the repository must still exist after the refused delete"
    );

    // Admin + --yes deletes; the subsequent read is a 404.
    run(
        RepoAction::Delete {
            repo: "t/del".into(),
            conn: admin.clone(),
            yes: true,
        },
        &cfg,
    )
    .await?;
    assert!(
        run(
            RepoAction::Refs {
                repo: "t/del".into(),
                kind: None,
                conn: admin.clone(),
            },
            &cfg,
        )
        .await
        .is_err(),
        "the deleted repository must answer 404"
    );
    // Deleting it again is an explicit 404 error.
    assert!(
        run(
            RepoAction::Delete {
                repo: "t/del".into(),
                conn: admin,
                yes: true,
            },
            &cfg,
        )
        .await
        .is_err(),
        "deleting a missing repository is an error"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn registration_cli_is_admin_only() -> Result<()> {
    let server = Server::start_with_tweak(|cfg| {
        token_mode_cfg(cfg);
        cfg.server.auth.registration.enabled = true;
        cfg.server.auth.registration.cache_ttl = std::time::Duration::from_secs(1);
        cfg.server.auth.registration.max_per_ip_per_hour = 50;
    })
    .await?;
    let admin = token_conn(&server, "admin-secret");
    let writer = token_conn(&server, "writer-secret");

    // Issue a token through the public endpoint.
    let issued: serde_json::Value = reqwest::Client::new()
        .post(format!("{}/_auth/register", server.base_url))
        .json(&serde_json::json!({}))
        .send()
        .await?
        .json()
        .await?;
    let id = {
        let tokens: serde_json::Value = reqwest::Client::new()
            .get(format!("{}/api/v1/registration/tokens", server.base_url))
            .bearer_auth("admin-secret")
            .send()
            .await?
            .json()
            .await?;
        tokens["tokens"][0]["id"]
            .as_str()
            .expect("an issued token")
            .to_string()
    };
    assert!(
        issued["token"]
            .as_str()
            .is_some_and(|t| t.starts_with("wgr_")),
        "issue shape: {issued}"
    );

    // list / revoke / cleanup are admin-only at the server (specific 403).
    for (what, err) in [
        (
            "list",
            walgit_cli::registration_cmd::run(walgit_cli::RegistrationAction::List {
                conn: writer.clone(),
            })
            .await
            .unwrap_err()
            .to_string(),
        ),
        (
            "revoke",
            walgit_cli::registration_cmd::run(walgit_cli::RegistrationAction::Revoke {
                id: id.clone(),
                conn: writer.clone(),
            })
            .await
            .unwrap_err()
            .to_string(),
        ),
        (
            "cleanup",
            walgit_cli::registration_cmd::run(walgit_cli::RegistrationAction::Cleanup {
                conn: writer,
            })
            .await
            .unwrap_err()
            .to_string(),
        ),
    ] {
        assert!(
            err.contains("403"),
            "a writer token must be refused with 403 on {what}: {err}"
        );
    }

    walgit_cli::registration_cmd::run(walgit_cli::RegistrationAction::List {
        conn: admin.clone(),
    })
    .await?;
    walgit_cli::registration_cmd::run(walgit_cli::RegistrationAction::Revoke {
        id,
        conn: admin.clone(),
    })
    .await?;
    walgit_cli::registration_cmd::run(walgit_cli::RegistrationAction::Cleanup { conn: admin })
        .await?;
    Ok(())
}
