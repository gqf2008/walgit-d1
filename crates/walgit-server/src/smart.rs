//! Git smart HTTP protocol (v0/v2): info/refs, upload-pack, receive-pack.
//!
//! References:
//! * <https://git-scm.com/docs/http-protocol>
//! * <https://git-scm.com/docs/protocol-v2>

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::error::ApiError;
use crate::pktline;
use crate::repo::RepoRoute;
use crate::stream::{VecWriter, body_to_async_read, maybe_gunzip, write_body_pipe};
use tracing::Instrument;

/// Cache-control headers for smart endpoints (info/refs and pkt responses).
fn no_cache_headers() -> [(axum::http::HeaderName, &'static str); 3] {
    [
        (
            axum::http::header::CACHE_CONTROL,
            "no-cache, max-age=0, must-revalidate",
        ),
        (axum::http::header::EXPIRES, "Fri, 01 Jan 1980 00:00:00 GMT"),
        (axum::http::header::PRAGMA, "no-cache"),
    ]
}
/// `GET /{owner}/{repo}[.git]/info/refs?service=git-upload-pack|git-receive-pack`
pub async fn info_refs(
    st: &AppState,
    route: &RepoRoute,
    headers: &HeaderMap,
    query: &str,
) -> Result<Response, ApiError> {
    let service_param = parse_query(query, "service").unwrap_or_default();
    // Auth: read for upload-pack, write for receive-pack advertisement.
    let is_receive = service_param == "git-receive-pack";
    let auth_result = if is_receive {
        st.auth.require_write_repo(headers, route.id.owner()).await
    } else {
        st.auth
            .require_read_repo(headers, route.id.owner())
            .await
    };
    if let Err(e) = auth_result {
        // Git clients do not display 401/403 bodies, but they do print a pkt-line `ERR` message
        // ("fatal: remote error: ..."). Tell humans how to authenticate instead of leaving them
        // with "error 401" — but ONLY where a retry cannot help (the account is not allowed, the
        // verifier is down). A credential that is merely invalid/expired MUST be a real 401: that is
        // what makes git `erase` it from its credential helpers (the in-memory cache the installer
        // puts in front of ours), ask them again (gcloud refreshes an expired token) and retry. The
        // 200 + ERR answer made git keep — and re-`store` — a dead cached token for the cache's
        // whole lifetime (rig, 2026-08-22: every clone failed for 50 minutes).
        let has_creds = headers.contains_key(axum::http::header::AUTHORIZATION);
        let retry_cannot_help = matches!(
            e,
            crate::auth::AuthError::Forbidden | crate::auth::AuthError::Unavailable
        );
        if is_git_client(headers) && !service_param.is_empty() && has_creds && retry_cannot_help {
            return Ok(git_err_response(
                &service_param,
                &auth_help_message(st, headers, e),
            ));
        }
        return Err(ApiError::from(e).git_lane());
    }
    if is_receive && let Some(msg) = push_url_must_be_git(st, route, headers) {
        return Ok(git_err_response("git-receive-pack", &msg));
    }

    let service = match service_param.as_str() {
        "git-upload-pack" => walgit_git::Service::UploadPack,
        "git-receive-pack" => walgit_git::Service::ReceivePack,
        other => return Err(ApiError::BadRequest(format!("unknown service: {other}"))),
    };

    let handle = open_repo(st, &route.id, is_receive).await?;
    // Advertisements need refs only: never wait for (or require) the pack set.
    let _guard = handle.sync_refs().await.map_err(|e| wal_err(&e))?;

    let protocol = walgit_git::pkt::Protocol::from_git_protocol_header(
        headers.get("git-protocol").and_then(|v| v.to_str().ok()),
    );

    // Build the response: service header + flush, then advertisement.
    let mut buf = Vec::with_capacity(2048);
    let svc_line = format!("# service={service_param}\n");
    pktline::encode_text(&mut buf, &svc_line);
    pktline::encode_flush(&mut buf);

    let mut v0_served_from_cache = false;
    // The manifest version the v0 advertisement is keyed on (None when the
    // branch was the v2 capability advert); DIAG uses it to tell a legal serve
    // of an older version from a genuine advert/view divergence.
    let mut v0_keyed: Option<walgit_store::Version> = None;
    if let (walgit_git::pkt::Protocol::V2, walgit_git::Service::UploadPack) = (protocol, service) {
        v2_capability_advert(st, &route.id, &handle, &mut buf).await?;
    } else {
        // v0 (and receive-pack always).
        let repo_key = route.id.to_string();
        let ver = handle.manifest_version();
        v0_keyed.clone_from(&ver);
        if let Some(cached) = st
            .caches
            .ref_advert
            .get_v0(&repo_key, ver.as_ref(), service)
        {
            v0_served_from_cache = true;
            buf.extend_from_slice(&cached);
        } else {
            let start = buf.len();
            handle
                .local()
                .advertise_refs_v0(service, &mut buf)
                .map_err(|e| git_err(&e))?;
            // `start` was buf.len() and advertise_refs_v0 only appends, so
            // split_at cannot panic and the tail is exactly the advertisement.
            let (_, advert) = buf.split_at(start);
            let advert_bytes = advert.to_vec();
            st.caches
                .ref_advert
                .insert_v0(&repo_key, ver.as_ref(), service, advert_bytes);
        }
    }
    // Issue #4 reverse-direction instrumentation (WALGIT_TEST_REFS_DIAG): one
    // observation line per v0 advertisement (the `git ls-remote` reader of
    // the reads_after e2e speaks v0 — the v2-only DIAG-ADVERT of PR #82 never
    // saw it) plus the deep dump when a cache-served tip disagrees with the
    // local ref_view under the same keyed manifest version.
    if !matches!(
        (protocol, service),
        (
            walgit_git::pkt::Protocol::V2,
            walgit_git::Service::UploadPack
        )
    ) && std::env::var("WALGIT_TEST_REFS_DIAG").is_ok()
    {
        let (heads, main_tip) = v0_advert_heads(&buf);
        refs_diag_advert_observe(
            &handle,
            "v0",
            v0_served_from_cache,
            v0_keyed,
            main_tip,
            heads,
        )
        .await;
    }

    let ct = format!("application/x-{service_param}-advertisement");
    Ok(build_response(StatusCode::OK, &ct, no_cache_headers(), buf))
}

/// (DIAG-only, `WALGIT_TEST_REFS_DIAG`) The `refs/heads/*` refs rendered in a
/// v0 advertisement buffer (pkt-line frames after the `# service` header),
/// plus the tip of `refs/heads/main`. A v0 `ls-remote` reader (the
/// `reads_after` e2e's spin loop) consumes exactly these bytes.
fn v0_advert_heads(buf: &[u8]) -> (Vec<String>, Option<String>) {
    let mut heads = Vec::new();
    let mut main_tip = None;
    let mut i = 0usize;
    while i + 4 <= buf.len() {
        let Some(len_hex) = buf.get(i..i + 4).and_then(|b| std::str::from_utf8(b).ok()) else {
            break;
        };
        let Ok(len) = usize::from_str_radix(len_hex, 16) else {
            break;
        };
        // Flush/delim/response-end frames (length field 0000/0001/0002) sit
        // between the `# service` header and the advertisement (and close
        // it): skip them, never stop the scan.
        if len < 4 {
            i += 4;
            continue;
        }
        if i + len > buf.len() {
            break;
        }
        let Some(payload) = buf.get(i + 4..i + len) else {
            break;
        };
        let line = std::str::from_utf8(payload).unwrap_or_default().trim_end();
        let mut it = line.split_whitespace();
        if let (Some(oid), Some(name)) = (it.next(), it.next()) {
            let hex_ok =
                oid.bytes().all(|b| b.is_ascii_hexdigit()) && (oid.len() == 40 || oid.len() == 64);
            // The first ref line carries the NUL + capability list
            // appended to its ref name; strip it.
            let name = name.split('\0').next().unwrap_or(name);
            if hex_ok && name.starts_with("refs/heads/") {
                heads.push(format!("{oid} {name}"));
                if name == "refs/heads/main" {
                    main_tip = Some(oid.to_string());
                }
            }
        }
        i += len;
    }
    (heads, main_tip)
}

/// Issue #4 reverse-direction instrumentation (`WALGIT_TEST_REFS_DIAG`): one
/// observation line per advertisement — the tip actually served vs the local
/// `ref_view`/disk tip under the manifest version the advert was keyed on,
/// plus the handle's head/applied state and refs-cache freshness — and, when
/// the served tip diverges from the local view, the deep dump (the manifest's
/// named log segments probed against the bucket, the head+1 slot, the applied
/// state, the refs cache). Env-gated: prod pays nothing, and the store probes
/// run only when a genuine divergence is observed.
///
/// `keyed` is the manifest version the served advertisement was built under
/// (the handler captured it right before the cache lookup / generation). The
/// deep dump is restricted to the case where that version is still current:
/// when the version has advanced since the advert was keyed, a commit landed
/// mid-request and the serve is legal at its linearization point — printing a
/// divergence would be a false positive. A *freshly generated* advert is built
/// from the same refs snapshot this function re-reads, so any difference there
/// can only be a concurrent mid-request commit; only a *cached* advert can
/// genuinely disagree with the current view under the same keyed version (the
/// view moved — or the cache is stale — without the version), which is the
/// divergence under study.
async fn refs_diag_advert_observe(
    handle: &Arc<walgit_wal::RepoHandle>,
    proto: &str,
    cached: bool,
    keyed: Option<walgit_store::Version>,
    advert_main: Option<String>,
    advert_heads: Vec<String>,
) {
    if std::env::var("WALGIT_TEST_REFS_DIAG").is_err() {
        return;
    }
    let current = handle.manifest_version();
    let view_main = handle
        .local()
        .ref_view()
        .ok()
        .and_then(|v| v.get("refs/heads/main"))
        .unwrap_or_default();
    let d = handle.local().refs_diag("refs/heads/main");
    let disk_main = if d.loose_oid.is_empty() {
        d.packed_oid
    } else {
        d.loose_oid
    };
    let (cache_key_gen, cache_current) = d
        .cache
        .as_ref()
        .map_or((0, false), |c| (c.key_generation, c.current));
    let m = handle.manifest();
    eprintln!(
        "DIAG-ADVERT proto={proto} repo={} keyed={} ver={} cached={cached} adv_main={} view_main={view_main} disk_main={disk_main} head={} applied={} rev={} gen={} cache_key_gen={cache_key_gen} cache_current={cache_current} heads=[{}]",
        handle.id(),
        keyed.as_ref().map_or("none", walgit_store::Version::as_str),
        current
            .as_ref()
            .map_or("none", walgit_store::Version::as_str),
        advert_main.as_deref().unwrap_or("none"),
        m.head_seq,
        handle.applied_seq(),
        m.revision,
        d.generation,
        advert_heads.join(" | ")
    );
    // `keyed != current` = a commit landed between the keyed snapshot and now:
    // the advert was legal for the version it was keyed on — no dump. Fresh
    // adverts come from the same snapshot re-read here — no dump. Only a cache
    // hit at a still-current version that disagrees with the view is a real
    // divergence (stale cache / view moved without the version).
    if cached
        && keyed == current
        && advert_main.is_some()
        && !view_main.is_empty()
        && advert_main != Some(view_main.clone())
    {
        handle
            .refs_diag_read_dump(
                &format!("advert-{proto}-mismatch"),
                &format!("advert shows {advert_main:?}, ref_view shows {view_main:?}"),
            )
            .await;
    }
}

fn parse_query(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return Some(v.to_string());
        }
    }
    None
}

/// Build the protocol v2 capability advertisement for upload-pack.
async fn v2_capability_advert(
    st: &AppState,
    id: &walgit_git::RepoId,
    handle: &Arc<walgit_wal::RepoHandle>,
    buf: &mut Vec<u8>,
) -> Result<(), ApiError> {
    let ver = env!("CARGO_PKG_VERSION");
    pktline::encode_text(buf, "version 2\n");
    pktline::encode_text(buf, &format!("agent=walgit/{ver}\n"));
    pktline::encode_text(buf, "ls-refs=unborn\n");
    let mut fetch = String::from("fetch=shallow wait-for-done");
    if st.cfg.git.allow_filter {
        fetch.push_str(" filter");
    }
    // With sideband-all every response line is sideband-framed, which lets us
    // narrate what the server is doing (band 2 → "remote: * …") *before* the
    // packfile section: auth, WAL sync, materialization progress, bundle-uri
    // facts. Both engines frame their sections that way.
    fetch.push_str(" sideband-all");
    pktline::encode_text(buf, &format!("{fetch}\n"));
    pktline::encode_text(buf, "server-option\n");
    let fmt = match handle.local().object_format() {
        walgit_git::ObjectFormat::Sha1 => "sha1",
        walgit_git::ObjectFormat::Sha256 => "sha256",
    };
    pktline::encode_text(buf, &format!("object-format={fmt}\n"));
    if st.cfg.bundles.advertise
        && let Ok(Some(_list)) = st.bundles.list(id).await
    {
        pktline::encode_text(buf, "bundle-uri\n");
    }
    pktline::encode_flush(buf);
    Ok(())
}

/// `POST /{owner}/{repo}[.git]/git-upload-pack`
pub async fn upload_pack(
    st: &AppState,
    route: &RepoRoute,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    st.auth
        .require_read_repo(headers, route.id.owner())
        .await
        .map_err(|e| ApiError::from(e).git_lane())?;

    let handle = open_repo(st, &route.id, false).await?;

    let protocol = walgit_git::pkt::Protocol::from_git_protocol_header(
        headers.get("git-protocol").and_then(|v| v.to_str().ok()),
    );

    let enc = headers
        .get(axum::http::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let reader = maybe_gunzip(enc, body_to_async_read(body));

    // sync() is deferred to each handler path so the ReadGuard lives for the
    // entire streaming response (packs must not be removed mid-clone).
    match protocol {
        walgit_git::pkt::Protocol::V2 => upload_pack_v2(st, route, headers, &handle, reader).await,
        walgit_git::pkt::Protocol::V0 => upload_pack_v0(st, route, headers, &handle, reader).await,
    }
}

async fn upload_pack_v2(
    st: &AppState,
    route: &RepoRoute,
    headers: &HeaderMap,
    handle: &Arc<walgit_wal::RepoHandle>,
    reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
) -> Result<Response, ApiError> {
    let (cmd, reader) = walgit_git::pkt::read_command(reader)
        .await
        .map_err(|e| git_err(&e))?;
    match cmd.name.as_str() {
        "ls-refs" => {
            let _guard = handle.sync_refs().await.map_err(|e| wal_err(&e))?;
            let req = walgit_git::pkt::parse_ls_refs(&cmd);
            let req = walgit_git::pkt::read_ls_refs_args(reader, req)
                .await
                .map_err(|e| git_err(&e))?;
            let args = walgit_git::LsRefsArgs {
                ref_prefixes: req.prefixes,
                symrefs: req.symrefs,
                peel: req.peel,
                unborn: req.unborn,
            };
            let repo_key = route.id.to_string();
            let version = handle.manifest_version();
            let mut v2_served_from_cache = false;
            let lines = if let Some(lines) =
                st.caches
                    .ref_advert
                    .get_v2_ls_refs(&repo_key, version.as_ref(), &args)
            {
                v2_served_from_cache = true;
                lines
            } else {
                let lines = handle.local().ls_refs(&args).map_err(|e| git_err(&e))?;
                st.caches.ref_advert.insert_v2_ls_refs(
                    &repo_key,
                    version.as_ref(),
                    &args,
                    lines.clone(),
                );
                lines
            };
            // Issue #4 P1 instrumentation: what this ls-refs answer shows vs
            // the manifest version it was keyed on — and, when the served tip
            // diverges from the local view, the deep read-side dump. Readers'
            // DIAG seen[] + these lines = the full read picture of a red.
            if std::env::var("WALGIT_TEST_REFS_DIAG").is_ok() {
                let heads: Vec<String> = lines
                    .iter()
                    .filter(|l| l.render(&args).contains("refs/heads/"))
                    .map(|l| l.render(&args))
                    .collect();
                let main_tip = heads.iter().find_map(|h| {
                    let mut it = h.split_whitespace();
                    let oid = it.next()?;
                    let name = it.next()?;
                    if name == "refs/heads/main" {
                        Some(oid.to_string())
                    } else {
                        None
                    }
                });
                refs_diag_advert_observe(
                    handle,
                    "v2-lsrefs",
                    v2_served_from_cache,
                    version,
                    main_tip,
                    heads,
                )
                .await;
            }
            let mut buf = Vec::with_capacity(1024);
            for line in &lines {
                pktline::encode_text(&mut buf, &line.render(&args));
            }
            pktline::encode_flush(&mut buf);
            Ok(text_response(
                "application/x-git-upload-pack-result",
                no_cache_headers(),
                buf,
            ))
        }
        "fetch" => {
            if let Some(r) = not_served_here(st, &route.id, "git-upload-pack").await {
                return Ok(r);
            }
            let req = parse_fetch_request(reader).await?;
            // A want list far beyond any honest request is a blobless clone checking out HEAD without
            // `--sparse`/`--no-checkout` (git lazily asks for every blob of the tree in one fetch, with
            // `no-progress`, so nothing we narrate there is ever seen): refuse it with the fix before
            // any sync or pack work. `git.max_wants = 0` disables the bound.
            if st.cfg.git.max_wants > 0 && req.wants.len() > st.cfg.git.max_wants {
                let msg = too_many_wants_message(st, headers, route, req.wants.len());
                tracing::warn!(repo = %route.id, wants = req.wants.len(), max = st.cfg.git.max_wants, "fetch refused: too many wants");
                metrics::counter!("walgit_fetch_too_many_wants_total", "repo" => route.id.to_string()).increment(1);
                return Ok(if req.sideband_all {
                    let mut buf = sideband_pkt(3, &msg);
                    pktline::encode_flush(&mut buf);
                    text_response(
                        "application/x-git-upload-pack-result",
                        no_cache_headers(),
                        buf,
                    )
                } else {
                    git_err_response("git-upload-pack", &msg)
                });
            }
            // Policy: listed repos hand clone bytes out as static bundles. A
            // fetch with zero haves is a clone that skipped bundle-uri —
            // refuse it with the fix before any sync or pack work.
            // D17: only an *unbounded* zero-have fetch (no deepen, no filter)
            // is refused — that is a full clone and belongs to bundle-uri.
            // `--depth`/`--filter` zero-have fetches are the CI workload and
            // go to upload-pack.
            let mut fallback_warning: Option<String> = None;
            if req.haves.is_empty()
                && req.deepen.is_none()
                && req.deepen_since.is_none()
                && req.deepen_not.is_empty()
                && req.filter.is_none()
                && st.cfg.bundles_required(route.id.owner(), route.id.name())
            {
                // D17 amendment (2026-08-21): a principal that fetched the bundle
                // list within the hour TRIED bundle-uri — its zero-have fetch is a
                // bundle download that failed (git never retries one). Let that
                // clone succeed through upload-pack, once per 6 h, loudly.
                if let Some(who) = bundle_fallback_allowed(st, headers, route).await {
                    tracing::warn!(repo = %route.id, principal = %who, "bundles.require: one-shot upload-pack fallback for a client whose bundle download failed");
                    metrics::counter!("walgit_bundle_fallback_total", "repo" => route.id.to_string()).increment(1);
                    fallback_warning = Some(format!(
                        "walgit: WARNING — your git fetched the bundle list but could not apply the bundles \
                         (a bundle download failed or was cut; see the warnings above). Serving this clone's \
                         full history through upload-pack ONCE (≈ 32 GB for acme/monorepo, minutes of server \
                         time); the next such clone within 6 h is refused. Faster next time: retry the clone \
                         (bundle downloads are cached at the edge), or the blobless form: \
                         git clone --filter=blob:none --bundle-uri={base}/{repo}.git/bundles/list?filter=blob:none {base}/{repo}.git",
                        base = request_base_url(st, headers),
                        repo = route.id
                    ));
                } else {
                    let msg = bundles_required_message(st, headers, route);
                    return Ok(if req.sideband_all {
                        let mut buf = sideband_pkt(3, &msg);
                        pktline::encode_flush(&mut buf);
                        text_response(
                            "application/x-git-upload-pack-result",
                            no_cache_headers(),
                            buf,
                        )
                    } else {
                        git_err_response("git-upload-pack", &msg)
                    });
                }
            }
            // Narrated fetch: the client accepted sideband-all and wants
            // progress → stream immediately and say what we are doing while
            // the local copy syncs, then hand over to upload-pack.
            if req.sideband_all && !req.no_progress {
                return Ok(narrated_fetch(st, route, headers, handle, req, fallback_warning).await);
            }
            // Objects are needed from here on. Surface "too big for this
            // instance" as a pkt-line ERR git prints verbatim (with the fix),
            // before any pack bytes start streaming.
            if let Err(e) = handle.sync().await {
                return Ok(match e {
                    walgit_wal::WalError::TooLarge { .. } => git_err_response(
                        "git-upload-pack",
                        &too_large_message(st, headers, route, &e),
                    ),
                    e => return Err(wal_err(&e)),
                });
            }
            let (writer, body) = write_body_pipe(256 * 1024);
            // Move the Arc<RepoHandle> into the spawned task so the ReadGuard
            // from sync() lives for the entire streaming response — packs must
            // not be removed mid-clone.
            let handle = handle.clone();
            let engine = st.cfg.git.upload_pack_engine;
            tokio::spawn(async move {
                let guard = match handle.sync().await {
                    Ok(g) => g,
                    Err(e) => {
                        tracing::warn!(
                            error = %crate::error::redact_url_queries(&format!("{e:?}")),
                            "upload_pack v2 sync failed"
                        );
                        return;
                    }
                };
                // guard is held until the task ends (after streaming completes).
                if let Err(e) = run_fetch(&handle, engine, req, writer, None).await {
                    tracing::warn!(
                        error = %crate::error::redact_url_queries(&format!("{e:?}")),
                        "upload_pack v2 fetch failed"
                    );
                }
                drop(guard);
            });
            Ok(stream_response(
                "application/x-git-upload-pack-result",
                no_cache_headers(),
                body,
            ))
        }
        "object-info" => {
            let _guard = handle.sync().await.map_err(|e| wal_err(&e))?;
            let req = walgit_git::pkt::parse_object_info(&cmd);
            let mut sizes_buf = Vec::with_capacity(256);
            let repo = handle.local().gix();
            for hex in &req.oids {
                let size = gix_hash::ObjectId::from_hex(hex.as_bytes())
                    .ok()
                    .and_then(|oid| repo.find_object(oid).ok())
                    // -1 = unknown (git's object-info semantics); a real object
                    // is far below i64::MAX, so the cast can never wrap.
                    .map_or(-1, |o| i64::try_from(o.data.len()).unwrap_or(i64::MAX));
                pktline::encode_text(&mut sizes_buf, &format!("size {size}\n"));
            }
            pktline::encode_flush(&mut sizes_buf);
            Ok(text_response(
                "application/x-git-upload-pack-result",
                no_cache_headers(),
                sizes_buf,
            ))
        }
        "bundle-uri" => {
            let _guard = handle.sync_refs().await.map_err(|e| wal_err(&e))?;
            let () = walgit_git::pkt::parse_bundle_uri(&cmd);
            let base = request_base_url(st, headers);
            let lines = st
                .bundles
                .protocol_v2_lines(&route.id, &base)
                .await
                .map_err(|e| bundle_err(&e))?;
            let mut buf = Vec::with_capacity(256);
            for l in lines {
                pktline::encode_text(&mut buf, &l);
            }
            pktline::encode_flush(&mut buf);
            Ok(text_response(
                "application/x-git-upload-pack-result",
                no_cache_headers(),
                buf,
            ))
        }
        other => Err(ApiError::BadRequest(format!("unknown v2 command: {other}"))),
    }
}

/// One sideband packet (`band` 1 = data, 2 = progress, 3 = error).
fn sideband_pkt(band: u8, text: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(text.len() + 8);
    let mut data = Vec::with_capacity(text.len() + 2);
    data.push(band);
    data.extend_from_slice(text.as_bytes());
    if !text.ends_with('\n') {
        data.push(b'\n');
    }
    for chunk in data.chunks(pktline::MAX_DATA_LEN) {
        pktline::encode_line(&mut buf, chunk);
    }
    buf
}

/// `git clone` shows band-2 lines as `remote: …`; prefix with `* ` so they read
/// as a narration of what the server is doing.
async fn say<W: tokio::io::AsyncWrite + Unpin>(w: &mut W, text: &str) -> bool {
    use tokio::io::AsyncWriteExt;
    let pkt = sideband_pkt(2, &format!("* {text}"));
    w.write_all(&pkt).await.is_ok() && w.flush().await.is_ok()
}

/// Band-2 lines about bundles, from the client's point of view. A `have` equal to a listed bundle's
/// tip means git applied that bundle (fresh clone or catch-up); the rest of the list is summarized
/// per strategy so the reader knows the shape without an inventory.
fn bundle_narration(
    list: &walgit_proto::v1::BundleList,
    haves: &[gix_hash::ObjectId],
) -> Vec<String> {
    let have: std::collections::HashSet<String> =
        haves.iter().map(|h| h.to_hex().to_string()).collect();
    let mut applied: Vec<&walgit_proto::v1::BundleEntry> = list
        .bundles
        .iter()
        .filter(|b| b.tips.iter().any(|t| have.contains(&t.oid)))
        .collect();
    applied.sort_by_key(|b| b.creation_token);
    // Per strategy: count and bytes, in list order of first appearance.
    let mut per: Vec<(String, usize, u64)> = Vec::new();
    for b in &list.bundles {
        match per.iter_mut().find(|(s, _, _)| *s == b.strategy) {
            Some(e) => {
                e.1 += 1;
                e.2 += b.size;
            }
            None => per.push((b.strategy.clone(), 1, b.size)),
        }
    }
    let shape: Vec<String> = per
        .iter()
        .map(|(s, n, bytes)| format!("{n} {s} ({})", human(*bytes)))
        .collect();
    let mut out = vec![format!(
        "bundle-uri: {} listed — {}; git takes the newest full and every incremental above it, this server sends only the rest",
        list.bundles.len(),
        shape.join(", ")
    )];
    if applied.is_empty() {
        out.push("bundle-uri: none of your haves is a bundle tip — your git did not use the bundles (clone with the recipe from the Clone menu, or check transfer.bundleURI)".into());
    } else {
        let bytes: u64 = applied.iter().map(|b| b.size).sum();
        let newest = applied.last().map_or(0, |b| b.creation_token);
        // creation_token is a calendar-slot epoch — far below i64::MAX.
        let when = chrono::DateTime::from_timestamp(i64::try_from(newest).unwrap_or(i64::MAX), 0)
            .map(|d| d.format("%Y-%m-%d %H:%MZ").to_string())
            .unwrap_or_default();
        let names: Vec<String> = applied.iter().map(|b| b.strategy.clone()).collect();
        out.push(format!(
            "bundle-uri: your git applied {} bundle(s) = {} ({}) — history as of {when}; what follows is everything since",
            applied.len(),
            human(bytes),
            names.join(" → ")
        ));
    }
    out
}

fn human(n: u64) -> String {
    walgit_wal::remote::human_bytes(n)
}

/// Run a v2 fetch on the synced local copy with the configured engine. When
/// this instance serves the repo's base pack(s) remotely (no store mount, set
/// does not fit — `RepoHandle::remote_served`), stock git cannot read them, so
/// the gix engine runs regardless of config with the remote-reader faulter:
/// history from the commit-graph chain, base objects by range read.
async fn run_fetch<W: tokio::io::AsyncWrite + Unpin + Send>(
    handle: &Arc<walgit_wal::RepoHandle>,
    engine: walgit_config::UploadPackEngine,
    req: walgit_git::UploadPackRequest,
    writer: W,
    _progress: Option<()>,
) -> Result<(), walgit_git::GitError> {
    let local = handle.local().clone();
    if !handle.remote_served().is_empty() {
        let reader = handle
            .remote_reader()
            .await
            .map_err(|e| walgit_git::GitError::Protocol(format!("remote reader: {e}")))?;
        let faulter = walgit_wal::remote::Faulter::new(reader, local.clone());
        let t0 = std::time::Instant::now();
        let stats = local
            .upload_pack_gix_with(req, writer, Some(&faulter))
            .await?;
        let (faulted, rounds) = faulter.stats();
        tracing::info!(
            repo = %handle.id(),
            objects = stats.objects,
            bytes = stats.bytes,
            faulted,
            rounds,
            ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX),
            "gix fetch over remote-served base"
        );
        return Ok(());
    }
    // Per-request choice (`git.upload_pack_engine = "auto"`): the gix engine
    // for commit fetches/clones (tree-diff enumeration, streaming — a large repository
    // benchmark 7 s vs 12 s warm), stock git when the wants are blobs (a
    // partial clone's lazy checkout: 15 k blob wants; git reuses the base's
    // deltas — 43 s vs 78 s).
    // `auto` (D2 amendment 2026-08-21): stock git wherever git can read the
    // packs — local copies and mount-linked bases alike. The gix engine is kept
    // for what git cannot do: a remote-served base (handled above, with the
    // faulter), and an explicit `engine = "gix"`. Why: on a large repository's remainder
    // fetches gix (a) copied one entry under another object's id at 05:4xZ
    // (client: "The same object … appears twice in the pack") and (b) on a
    // controlled replay — 113,683 objects / 1,990 commits, no churn — was
    // OOM-killed at 178 GB anon RSS on a 173 GB box. Stock git did the same
    // fetches in 5–12 s.
    let engine = match engine {
        walgit_config::UploadPackEngine::Auto => walgit_config::UploadPackEngine::Git,
        e => e,
    };
    match engine {
        walgit_config::UploadPackEngine::Gix | walgit_config::UploadPackEngine::Auto => local
            .upload_pack_gix_with(req, writer, None)
            .await
            .map(|_| ()),
        walgit_config::UploadPackEngine::Git => {
            let body = walgit_git::build_v2_fetch_request(&req);
            local
                .upload_pack_raw(walgit_git::pkt::Protocol::V2, &body[..], writer)
                .await
        }
    }
}

/// `handle.sync()` while narrating on band 2: the repo's progress packets
/// (notices, bars, task changes) as they happen, and a heartbeat every 5 s so
/// the connection never goes silent (a serverless host's frontend cut a push that
/// sent nothing for ~100 s while the broker materialized a large repository's side-files).
async fn sync_narrated<'h, W: tokio::io::AsyncWrite + Unpin>(
    handle: &'h Arc<walgit_wal::RepoHandle>,
    writer: &mut W,
    t0: std::time::Instant,
) -> Result<walgit_wal::ReadGuard<'h>, walgit_wal::WalError> {
    let mut rx = handle.subscribe_progress();
    if !handle.packs_ready() {
        let _ = say(
            writer,
            "local copy is missing packs on this instance; materializing from the WAL…",
        )
        .await;
    }
    let sync = handle.sync();
    tokio::pin!(sync);
    // Last progress bar update, 1 s ago (or now, right after boot when the
    // clock is younger than that).
    let mut last_bar = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap_or_else(std::time::Instant::now);
    loop {
        tokio::select! {
            biased;
            r = &mut sync => break r,
            p = rx.recv() => match p {
                Ok(walgit_wal::Progress::Notice { text }) => { let _ = say(writer, &text).await; }
                Ok(walgit_wal::Progress::Progress { label, done, total, unit, percent }) => {
                    if last_bar.elapsed() >= std::time::Duration::from_secs(1) || total.is_some_and(|t| done >= t) {
                        last_bar = std::time::Instant::now();
                        let line = match (total, percent) {
                            (Some(t), Some(pc)) if unit == "bytes" => format!("{label}: {pc:.0}% ({} / {})", human(done), human(t)),
                            (Some(t), Some(pc)) => format!("{label}: {pc:.0}% ({done} / {t} {unit})"),
                            _ if unit == "bytes" => format!("{label}: {}", human(done)),
                            _ => format!("{label}: {done} {unit}"),
                        };
                        let _ = say(writer, &line).await;
                    }
                }
                Ok(walgit_wal::Progress::Task { task }) => {
                    if task.ok.is_some() {
                        let _ = say(writer, &format!("task {} finished: {}", task.kind, task.summary)).await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => {
                    // Channel closed: just await the sync.
                    break (&mut sync).await;
                }
            },
            () = tokio::time::sleep(std::time::Duration::from_secs(5)) => {
                let _ = say(writer, &format!("still syncing ({}s)…", t0.elapsed().as_secs())).await;
            }
        }
    }
}

/// v2 `fetch` with narration: stream progress lines while the repo syncs
/// (materialize on a cold instance, WAL catch-up), then run `git upload-pack`
/// which continues in the same sideband framing. Errors after the stream has
/// started go out on band 3 (`remote error: …`).
async fn narrated_fetch(
    st: &AppState,
    route: &RepoRoute,
    headers: &HeaderMap,
    handle: &Arc<walgit_wal::RepoHandle>,
    req: walgit_git::UploadPackRequest,
    fallback_warning: Option<String>,
) -> Response {
    let (mut writer, body) = write_body_pipe(256 * 1024);
    let handle = handle.clone();
    let repo = route.id.to_string();
    let who = st
        .auth
        .require_read_repo(headers, route.id.owner())
        .await
        .ok()
        .map_or_else(|| "anonymous".into(), |p| p.name);
    // Nothing that can wait (store reads, syncs) happens before the stream
    // is open and the first band-2 line is out: the bundle facts are read
    // inside the task, after the greeting.
    let advertise_bundles = st.cfg.bundles.advertise;
    let bundles_svc = st.bundles.clone();
    let route_id = route.id.clone();
    let base = request_base_url(st, headers);
    let cache_max = st.cfg.cache_budget_bytes();
    let engine = st.cfg.git.upload_pack_engine;
    let max_wants = st.cfg.git.max_wants;
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let t0 = std::time::Instant::now();
        if !say(
            &mut writer,
            &format!("walgit: {repo} — authenticated as {who}"),
        )
        .await
        {
            return;
        }
        if let Some(w) = &fallback_warning
            && !say(&mut writer, w).await
        {
            return;
        }
        let applied = handle.applied_seq();
        // What the bundles did for THIS client, not the inventory: by the time git sends `fetch` it
        // has applied the bundles it downloaded, and its `have`s are exactly their tips — so name
        // them, sum their bytes, and say what the rest of the list was (the bundle-uri *command*
        // is a plain pkt response and cannot narrate; the fetch does it right after the greeting).
        let bundle_lines: Vec<String> = if advertise_bundles {
            match bundles_svc.list(&route_id).await {
                Ok(Some(l)) if !l.bundles.is_empty() => bundle_narration(&l, &req.haves),
                Ok(_) => vec!["bundle-uri: no bundles published yet — this clone's history comes through upload-pack".into()],
                Err(e) => vec![crate::error::redact_url_queries(&format!(
                    "bundle-uri: list unavailable ({e})"
                ))],
            }
        } else {
            Vec::new()
        };
        let _ = say(
            &mut writer,
            &format!(
                "refs from the WAL at seq {applied}; you sent {} want(s), {} have(s){}",
                req.wants.len(),
                req.haves.len(),
                if req.haves.is_empty() {
                    " (full clone)"
                } else {
                    ""
                }
            ),
        )
        .await;
        for l in &bundle_lines {
            let _ = say(&mut writer, l).await;
        }
        // The initial fetch of a blobless clone is the one moment the user can still be told: the
        // lazy blob fetch that follows a checkout carries `no-progress`, so nothing said there is seen.
        if req.haves.is_empty()
            && req
                .filter
                .as_deref()
                .is_some_and(|f| f.starts_with("blob:none"))
            && req.deepen.is_none()
        {
            let _ = say(
                &mut writer,
                &format!(
                    "blobless clone: without --sparse or --no-checkout, checking out HEAD fetches every blob of its tree in \
                     one request next{}; `git sparse-checkout add <dir>` pulls only what you need",
                    if max_wants > 0 { format!(" (this host refuses requests above {max_wants} objects)") } else { String::new() }
                ),
            )
            .await;
        }
        // Sync with narration: forward the repo's progress packets while it runs.
        let guard = sync_narrated(&handle, &mut writer, t0).await;
        let guard = match guard {
            Ok(g) => g,
            Err(e) => {
                let msg = match &e {
                    walgit_wal::WalError::TooLarge { bytes, max } => format!(
                        "walgit: this repository's pack set is {} — larger than this instance's cache ({}); clone it with bundle-uri:\n  git config --global transfer.bundleURI true\n  git clone {base}/{repo}.git\n(bundle list: {base}/{repo}.git/bundles/list)",
                        human(*bytes),
                        human(if *max == 0 { cache_max } else { *max })
                    ),
                    e => sideband_failure_message(e, "fetch"),
                };
                // The sideband is already open (HTTP 200): classify the cause
                // in the sentence, and never quote a presigned URL (a store
                // transport error does).
                let msg = crate::error::redact_url_queries(&msg);
                // git dies on the first band-3 packet: send the whole
                // message (with its fix) in one.
                let _ = writer.write_all(&sideband_pkt(3, &msg)).await;
                let mut f = Vec::new();
                pktline::encode_flush(&mut f);
                let _ = writer.write_all(&f).await;
                let _ = writer.flush().await;
                return;
            }
        };
        let local = guard.local().clone();
        let packs = local.packs().map_or(0, |p| p.len());
        let remote = handle.remote_served();
        let _ = say(
            &mut writer,
            &format!(
                "local copy ready ({packs} pack(s){}, {:.1}s); computing what you are missing and packing it…",
                if remote.is_empty() { String::new() } else { format!(" + {} base pack(s) read from the bucket by range", remote.len()) },
                t0.elapsed().as_secs_f64()
            ),
        )
        .await;
        if let Err(e) = run_fetch(&handle, engine, req, writer, None).await {
            tracing::warn!(
                error = %crate::error::redact_url_queries(&format!("{e:?}")),
                "narrated upload_pack v2 fetch failed"
            );
        }
        drop(guard);
    });
    stream_response(
        "application/x-git-upload-pack-result",
        no_cache_headers(),
        body,
    )
}

async fn upload_pack_v0(
    st: &AppState,
    route: &RepoRoute,
    headers: &HeaderMap,
    handle: &Arc<walgit_wal::RepoHandle>,
    mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
) -> Result<Response, ApiError> {
    if let Some(r) = not_served_here(st, &route.id, "git-upload-pack").await {
        return Ok(r);
    }
    // bundles.require (see the v2 path): a v0 request lists its haves in the
    // body; buffer it (negotiation bodies are small) to look.
    if st.cfg.bundles_required(route.id.owner(), route.id.name()) {
        use tokio::io::AsyncReadExt;
        const MAX: usize = 16 * 1024 * 1024;
        let mut buf = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let n = reader
                .read(&mut chunk)
                .await
                .map_err(|e| ApiError::BadRequest(format!("body read: {e}")))?;
            if n == 0 {
                break;
            }
            // `n` ≤ chunk.len() by the AsyncRead contract (a read fills at
            // most the buffer it was given), so the split cannot panic.
            let (used, _) = chunk.split_at(n);
            buf.extend_from_slice(used);
            if buf.len() > MAX {
                return Err(ApiError::BadRequest("upload-pack request too large".into()));
            }
        }
        // Walk the pkt-lines: haves, and the bounding lines (`deepen*`,
        // `filter`) — capability words on the first want line also say
        // "deepen-since", so look at line starts, not substrings.
        // The length is parsed straight from the bytes so a multi-byte UTF-8
        // sequence can never fall on a non-char-boundary str slice.
        let (mut has_have, mut bounded, mut pos) = (false, false, 0usize);
        while pos + 4 <= buf.len() {
            let Some(hex) = buf.get(pos..pos + 4) else {
                break; // `pos + 4 <= buf.len()` in the while condition
            };
            let mut len = 0usize;
            let mut ok = true;
            for &b in hex {
                let d = match b {
                    b'0'..=b'9' => b - b'0',
                    b'a'..=b'f' => b - b'a' + 10,
                    b'A'..=b'F' => b - b'A' + 10,
                    _ => {
                        ok = false;
                        break;
                    }
                };
                len = len * 16 + usize::from(d);
            }
            if !ok {
                break;
            }
            if len < 4 {
                pos += 4; // flush / delim
                continue;
            }
            // len ≥ 4 here and pos + 4 ≤ buf.len(), so start ≤ end; the min()
            // clamps a corrupt client's over-long length to the buffer end.
            let Some(line) = buf.get((pos + 4).min(buf.len())..(pos + len).min(buf.len())) else {
                break;
            };
            if line.starts_with(b"have ") {
                has_have = true;
            }
            if line.starts_with(b"deepen") || line.starts_with(b"filter ") {
                bounded = true;
            }
            if line.starts_with(b"done") {
                break;
            }
            pos += len;
        }
        if !has_have && !bounded {
            return Ok(git_err_response(
                "git-upload-pack",
                &bundles_required_message(st, headers, route),
            ));
        }
        reader = Box::new(std::io::Cursor::new(buf));
    }
    if let Err(e) = handle.sync().await {
        return Ok(match e {
            walgit_wal::WalError::TooLarge { .. } => git_err_response(
                "git-upload-pack",
                &too_large_message(st, headers, route, &e),
            ),
            e => return Err(wal_err(&e)),
        });
    }
    if !handle.remote_served().is_empty() {
        // The v0 fetch runs stock git, which cannot read a remotely served
        // base; protocol v2 (git ≥ 2.26 default) uses the gix engine instead.
        return Ok(git_err_response(
            "git-upload-pack",
            "walgit: this repository's base pack is read from the bucket on this instance; fetch with protocol v2 (git -c protocol.version=2 …, the default since git 2.26)",
        ));
    }
    let (writer, body) = write_body_pipe(256 * 1024);
    // Move the Arc<RepoHandle> into the spawned task so the ReadGuard from
    // sync() lives for the entire streaming response.
    let handle = handle.clone();
    tokio::spawn(async move {
        let guard = match handle.sync().await {
            Ok(g) => g,
            Err(e) => {
                tracing::warn!(
                    error = %crate::error::redact_url_queries(&e.to_string()),
                    "upload_pack v0 sync failed"
                );
                return;
            }
        };
        let local = guard.local().clone();
        // guard held until task ends (after streaming completes).
        if let Err(e) = local
            .upload_pack_raw(walgit_git::pkt::Protocol::V0, reader, writer)
            .await
        {
            tracing::warn!(
                error = %crate::error::redact_url_queries(&format!("{e:?}")),
                "upload_pack v0 failed"
            );
        }
        drop(guard);
    });
    Ok(stream_response(
        "application/x-git-upload-pack-result",
        no_cache_headers(),
        body,
    ))
}

/// Push URLs are `/<area>/<repository>.git` only (the `.git` suffix is required).
fn push_url_must_be_git(st: &AppState, route: &RepoRoute, headers: &HeaderMap) -> Option<String> {
    if route.had_git_suffix {
        return None;
    }
    Some(format!(
        "walgit: push URL must be {}/<area>/<repository>.git",
        request_base_url(st, headers)
    ))
}

/// `POST /{owner}/{repo}.git/git-receive-pack`
pub async fn receive_pack(
    st: &Arc<AppState>,
    route: &RepoRoute,
    headers: &HeaderMap,
    mut body: Body,
) -> Result<Response, ApiError> {
    let principal = st
        .auth
        .require_write_repo(headers, route.id.owner())
        .await
        .map_err(|e| ApiError::from(e).git_lane())?;
    if let Some(msg) = push_url_must_be_git(st, route, headers) {
        return refuse_push(body, headers, msg).await;
    }

    // Draining after SIGTERM: a push that starts now could not finish its
    // publish inside the grace; refuse it with Retry-After (git: rerun).
    if walgit_wal::tasks::shutting_down() {
        metrics::counter!("walgit_push_refused_total", "reason" => "draining").increment(1);
        return refuse_push(
            body,
            headers,
            "walgit: this host is restarting; retry in a few seconds".into(),
        )
        .await
        .map(|r| with_retry_after(r, StatusCode::SERVICE_UNAVAILABLE));
    }
    // Placement (D29/D30): object work for a repository this host does not
    // serve is refused before any forward, sync or pack read — 503 +
    // Retry-After so the edge's fallback never hangs a client, and the report
    // names the host that does serve it.
    if !st.cfg.placement.serves(route.id.owner(), route.id.name()) {
        let host = maintainer_of(st, &route.id)
            .await
            .unwrap_or_else(|| "another host".into());
        metrics::counter!("walgit_push_refused_total", "reason" => "not_served_here").increment(1);
        tracing::info!(repo = %route.id, %host, "push refused: repository is not served by this host");
        return refuse_push(
            body,
            headers,
            format!("walgit: {} is served by {host}; retry shortly", route.id),
        )
        .await
        .map(|r| with_retry_after(r, StatusCode::SERVICE_UNAVAILABLE));
    }
    // D28: the host that maintains a repository is its writer. A maintainer
    // that does not maintain this repository (the serverless host broker for
    // acme/monorepo) refuses at once, naming the writer.
    if st.cfg.has_role(walgit_config::Role::Maintain)
        && !st
            .cfg
            .placement
            .maintains(route.id.owner(), route.id.name())
    {
        let writer = maintainer_of(st, &route.id)
            .await
            .unwrap_or_else(|| "its maintainer".into());
        let url = format!(
            "{}/{}.git",
            crate::smart::request_base_url(st, headers),
            route.id
        );
        metrics::counter!("walgit_push_refused_total", "reason" => "not_assigned").increment(1);
        tracing::info!(repo = %route.id, %writer, "push refused: repository is written by another host");
        return refuse_push(
            body,
            headers,
            format!("walgit: {} is written by {writer}; push to {url}", route.id),
        )
        .await;
    }

    // Buffering preserves a body, not permission to replay it. Only proven
    // pre-delivery failure permits local fallback; ambiguous delivery never
    // does. Larger (or unknown-length) requests stay fully streaming.
    let already_forwarded = headers
        .get("x-walgit-forwarded")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim() == "1");
    if let Some(broker_url) = st
        .cfg
        .wal
        .push_broker_url
        .as_deref()
        .filter(|url| !url.trim().is_empty())
        && !already_forwarded
    {
        let content_len = headers
            .get(axum::http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        let replayable =
            content_len.is_some_and(|len| len <= st.cfg.wal.push_broker_buffer_bytes.as_u64());
        let fallback_bytes = if replayable {
            let max =
                usize::try_from(st.cfg.wal.push_broker_buffer_bytes.as_u64()).unwrap_or(usize::MAX);
            let bytes = to_bytes(body, max)
                .await
                .map_err(|e| ApiError::BadRequest(format!("body read: {e}")))?;
            body = Body::from(bytes.clone());
            Some(bytes)
        } else {
            None
        };
        let forward_body = if let Some(bytes) = &fallback_bytes {
            Body::from(bytes.clone())
        } else {
            body
        };
        match crate::forward::receive_pack(
            broker_url,
            route,
            headers,
            forward_body,
            &principal,
            st.cfg.wal.push_broker_token.as_deref(),
        )
        .await
        {
            crate::forward::ForwardOutcome::Response(response) => return Ok(response),
            crate::forward::ForwardOutcome::Ambiguous => {
                metrics::counter!("walgit_push_forwarded_total", "outcome" => "ambiguous")
                    .increment(1);
                return Ok((
                    StatusCode::BAD_GATEWAY,
                    "push broker response lost; outcome unknown; inspect remote refs before retrying",
                )
                    .into_response());
            }
            crate::forward::ForwardOutcome::Fallback => {
                if let Some(bytes) = fallback_bytes {
                    metrics::counter!("walgit_push_forwarded_total", "outcome" => "fallback")
                        .increment(1);
                    body = Body::from(bytes);
                } else {
                    metrics::counter!("walgit_push_forwarded_total", "outcome" => "error")
                        .increment(1);
                    return Ok((
                        StatusCode::SERVICE_UNAVAILABLE,
                        "push broker unavailable; retry the push",
                    )
                        .into_response());
                }
            }
        }
    }

    let handle = open_repo(st, &route.id, true).await?;

    let enc = headers
        .get(axum::http::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let reader = maybe_gunzip(enc, body_to_async_read(body));

    // Parse commands + capabilities first (they need no objects); pack bytes
    // follow in `pack_reader`. Knowing the capabilities before the sync lets
    // us narrate the sync on band 2 when the client speaks side-band-64k.
    let (txn, caps, pack_reader) = walgit_git::receive::parse(reader)
        .await
        .map_err(|e| git_err(&e))?;
    let pack_reader: Box<dyn tokio::io::AsyncRead + Unpin + Send> = Box::new(pack_reader);
    // Wal's verify_txn treats empty string as the zero oid (create/delete).
    // receive::parse emits the 40-zero hex; normalize to empty for both ends.
    let mut txn = txn;
    for u in &mut txn.updates {
        if is_zero_oid(&u.old_oid) {
            u.old_oid.clear();
        }
        if is_zero_oid(&u.new_oid) {
            u.new_oid.clear();
        }
    }

    // The same predicate the maintainer's plan uses for `wrong-host`: a push
    // needs the serving copy; if it cannot fit here, say so instead of starting
    // a download that never completes (the broker spent minutes on a large repository).
    if !handle.serve_fits() {
        let url = format!(
            "{}/{}.git",
            crate::smart::request_base_url(st, headers),
            route.id
        );
        metrics::counter!("walgit_push_refused_total", "reason" => "wrong_host").increment(1);
        tracing::warn!(repo = %route.id, "push refused: serving copy does not fit this host");
        let msg = format!(
            "walgit: this host cannot hold {}'s serving copy; push to {url}",
            route.id
        );
        let report = refusal_report(&caps, &txn, &msg).await;
        return Ok(receive_response(report));
    }

    // Correlates the pushed work with the user-visible request; the front
    // forwards it to the broker.
    let request_id = headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty())
        .map(std::string::ToString::to_string);

    if !caps.side_band_64k {
        // No sideband: the response is the report alone, after the work.
        let guard = handle.sync().await.map_err(|e| wal_err(&e))?;
        let report = receive_pack_process(
            st,
            &handle,
            guard,
            txn,
            caps,
            pack_reader,
            &principal,
            request_id,
        )
        .await?;
        return Ok(receive_response(report));
    }

    // Streaming: the report comes at the end; everything before it is band-2
    // narration (sync/materialize progress, heartbeat), so the connection is
    // never silent while the broker brings a big repository's side-files in.
    let (mut writer, body) = write_body_pipe(64 * 1024);
    let handle = handle.clone();
    let st_arc = st.clone();
    let repo = route.id.to_string();
    let who = principal.clone();
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let t0 = std::time::Instant::now();
        let _ = say(
            &mut writer,
            &format!("walgit: {repo} — push by {}", who.name),
        )
        .await;
        let guard = match sync_narrated(&handle, &mut writer, t0).await {
            Ok(g) => g,
            Err(e) => {
                // The 200 stream is already open (side-band-64k was
                // advertised), so a transient failure cannot be a 503 here:
                // say so on the sideband and let the client retry the push.
                let msg = sideband_failure_message(&e, "push");
                tracing::warn!(repo = %repo, error = %msg, "receive-pack: sync failed");
                let report = refusal_report(&caps, &txn, &msg).await;
                let _ = writer.write_all(&report).await;
                let _ = writer.flush().await;
                return;
            }
        };
        if t0.elapsed().as_secs() >= 2 {
            let _ = say(
                &mut writer,
                &format!(
                    "local copy ready ({:.1}s); unpacking and checking your objects…",
                    t0.elapsed().as_secs_f64()
                ),
            )
            .await;
        }
        let txn_for_report = walgit_proto::v1::RefTransaction {
            updates: txn.updates.clone(),
            ..Default::default()
        };
        let report = match receive_pack_process(
            &st_arc,
            &handle,
            guard,
            txn,
            caps.clone(),
            pack_reader,
            &who,
            request_id,
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(repo = %repo, error = %e.message(), "receive-pack failed");
                refusal_report(&caps, &txn_for_report, &format!("walgit: {}", e.message())).await
            }
        };
        let _ = writer.write_all(&report).await;
        let _ = writer.flush().await;
    });
    Ok(stream_response(
        "application/x-git-receive-pack-result",
        no_cache_headers(),
        body,
    ))
}

/// Everything after the sync: unpack, connectivity, policy, publish → the
/// report-status bytes (already sideband-framed when the client asked).
// Parameters are distinct pipeline stages (sync guard, ref txn, protocol
// caps, byte stream, identity); the guard must outlive unpack/connectivity
// and be dropped before publish, so folding them into one context struct
// would obscure that ordering for no gain.
#[allow(
    clippy::too_many_arguments,
    reason = "receive-pack pipeline stages; the sync guard's drop-before-publish ordering argues against a context struct"
)]
async fn receive_pack_process(
    st: &AppState,
    handle: &Arc<walgit_wal::RepoHandle>,
    guard: walgit_wal::ReadGuard<'_>,
    txn: walgit_proto::v1::RefTransaction,
    caps: walgit_git::receive::ReceiveCaps,
    pack_reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    principal: &crate::auth::Principal,
    request_id: Option<String>,
) -> Result<Vec<u8>, ApiError> {
    let route_id = handle.id().clone();
    let max_bytes = Some(st.cfg.server.max_push_bytes.as_u64());
    let opts = walgit_git::IngestOptions {
        fsck: st.cfg.wal.fsck_objects,
        max_bytes,
        thin: true,
    };
    let local = handle.local().clone();
    // Hold the prune lock across ingest → publish: the pack is visible under
    // its final name before the manifest CAS, so a concurrent prune must not
    // run in this window (issue #148 review).
    let _prune_guard = handle.prune_guard().await;
    let ingest = local
        .ingest_pack(pack_reader, opts)
        .instrument(tracing::info_span!("receive.ingest"))
        .await;

    let unpack_err: Option<String> = match &ingest {
        Ok(_) => None,
        Err(e) => Some(format!("unpack failed: {e}")),
    };

    // Every pushed tip must exist before anything is published, pack or no
    // pack: a ref-only push carries a zero-object pack (`ingest` is `Ok(None)`)
    // and this block used to be skipped for it, so a ref could be published
    // pointing at an object nobody has (#37). With `wal.check_connectivity`
    // the walk covers the tips and everything new under them; without it the
    // tips themselves are still looked up.
    if unpack_err.is_none() {
        let tips: Vec<gix_hash::ObjectId> = txn
            .updates
            .iter()
            .filter(|u| !u.new_oid.is_empty() && !is_zero_oid(&u.new_oid))
            .filter_map(|u| gix_hash::ObjectId::from_hex(u.new_oid.as_bytes()).ok())
            .collect();
        if !tips.is_empty() {
            let verdict: Result<(), String> = if st.cfg.wal.check_connectivity {
                local
                    .check_connectivity_async(&tips, true)
                    .instrument(tracing::info_span!(
                        "receive.connectivity",
                        tips = tips.len()
                    ))
                    .await
                    .map_err(|e| format!("connectivity: {e}"))
            } else {
                let repo = local.clone();
                let tips = tips.clone();
                tokio::task::spawn_blocking(move || {
                    tips.iter()
                        .find(|t| !repo.has_object(t))
                        .map_or(Ok(()), |t| Err(format!("missing object {t}")))
                })
                .await
                .map_err(|e| ApiError::Internal(format!("tip check: {e}")))?
            };
            if let Err(msg) = verdict {
                // Every refusal names the reason on each ref: `unpack ng`
                // alone makes git print "remote failed to report status".
                tracing::warn!(repo = %route_id, error = %msg, "receive-pack: tip check failed");
                metrics::counter!("walgit_push_refused_total", "reason" => "connectivity")
                    .increment(1);
                return Ok(refusal_report(&caps, &txn, &msg).await);
            }
        }
    }

    // On unpack failure, report and abort (nothing was published).
    if let Some(msg) = unpack_err {
        tracing::warn!(repo = %route_id, error = %msg, "receive-pack: unpack failed");
        metrics::counter!("walgit_push_refused_total", "reason" => "unpack").increment(1);
        return Ok(refusal_report(&caps, &txn, &msg).await);
    }

    // The ingested pack is already visible under its final name, but it is
    // not in the manifest until publish/CAS succeeds. Protect it from a
    // concurrent reconcile for the whole window; the guard also covers every
    // early return below and is dropped on cancellation (issue #148 review).
    let _staged_pack = match &ingest {
        Ok(Some(p)) => handle.stage_pack_guard(&p.checksum.to_string()),
        _ => None,
    };

    let unpack_result: Result<(), String> = Ok(());

    let policy = match crate::policy::load(&st.store, &route_id).await {
        Ok(policy) => policy,
        Err(walgit_store::StoreError::InvalidArgument(msg)) => {
            // A stored policy that no longer validates is a configuration
            // error: fail the push closed and name it on the sideband so git
            // prints the reason instead of a bare 500.
            tracing::warn!(repo = %route_id, error = %msg, "receive-pack: policy.json is invalid");
            metrics::counter!("walgit_push_refused_total", "reason" => "policy").increment(1);
            // parse_bytes already prefixes its message with `policy.json: `.
            let msg = msg.strip_prefix("policy.json: ").unwrap_or(msg.as_str());
            return Ok(refusal_report(&caps, &txn, &format!("policy.json: {msg}")).await);
        }
        Err(e) => return Err(ApiError::from(e)),
    };
    let mut forces = std::collections::HashSet::<String>::new();
    if policy.has_protect() {
        for u in &txn.updates {
            if crate::policy::classify(&u.old_oid, &u.new_oid) == crate::policy::RefOp::Update {
                match local.is_ancestor(&u.old_oid, &u.new_oid).await {
                    Ok(true) => {}
                    Ok(false) | Err(_) => {
                        forces.insert(u.name.clone());
                    }
                }
            }
        }
    }
    let ev = crate::policy::evaluate(&policy, &principal.name, &txn, |u| forces.contains(&u.name));
    if !ev.any_allowed() {
        let report = build_report(&caps, unpack_result, &ev.per_ref).await;
        return Ok(report);
    }
    let mut txn = ev.publish;
    let mut per_ref_policy = ev.per_ref;

    // Release the sync read guard before publishing. `publish_push_synced`
    // reuses this request's freshness check while still syncing after CAS
    // conflicts.
    drop(guard);

    // Writer-side peel: replicas advertise annotated tags without objects.
    local.fill_peeled(&mut txn);
    let meta = push_meta(&caps, principal, &txn, request_id.as_deref());
    let pack_ref = match ingest {
        Ok(Some(p)) => Some(p),
        _ => None,
    };
    let publish = handle
        .publish_push_synced(pack_ref, txn, meta)
        .instrument(tracing::info_span!("receive.publish"))
        .await;
    let (seq, per_ref_pub) = match publish {
        Ok(r) => (
            r.seq,
            r.per_ref
                .into_iter()
                .map(|(n, r)| (n, r.map_err(|e| e.to_string())))
                .collect::<Vec<_>>(),
        ),
        Err(e) => {
            tracing::error!(
                error = %crate::error::redact_url_queries(&e.to_string()),
                "receive-pack publish failed"
            );
            // A store that went away mid-publish is transient: answer 503 so
            // the client retries, not the 500 that got the incident's pushes
            // stuck (cc-ai-store-503).
            return Err(if e.is_retryable() {
                ApiError::ServiceUnavailable(format!("publish failed: {e}"))
            } else {
                ApiError::Internal(format!("publish failed: {e}"))
            });
        }
    };
    for (name, res) in per_ref_pub {
        if let Some(slot) = per_ref_policy.iter_mut().find(|(n, _)| *n == name) {
            slot.1 = res;
        } else {
            per_ref_policy.push((name, res));
        }
    }
    let per_ref = per_ref_policy;
    tracing::info!(seq, refs = per_ref.len(), "receive-pack published");

    let report = build_report(&caps, unpack_result, &per_ref).await;
    Ok(report)
}

async fn build_report(
    caps: &walgit_git::receive::ReceiveCaps,
    unpack: Result<(), String>,
    per_ref: &[(String, Result<(), String>)],
) -> Vec<u8> {
    // These strings are printed by the git client itself ("remote: …"), so
    // they are a client-visible surface too: never carry a signed URL out on
    // the sideband (the receive-pack error lane through `ApiError::message`
    // already redacts; this covers the per-ref/publish lane that formats a
    // RefError directly).
    let unpack = unpack.map_err(|m| crate::error::redact_url_queries(&m));
    let per_ref: Vec<(String, Result<(), String>)> = per_ref
        .iter()
        .map(|(name, result)| {
            let result = match result {
                Ok(()) => Ok(()),
                Err(m) => Err(crate::error::redact_url_queries(m)),
            };
            (name.clone(), result)
        })
        .collect();
    let mut w = VecWriter::new();
    let _ = walgit_git::receive::report_status(caps, unpack, &per_ref, &mut w).await;
    w.into_inner()
}

/// The report for a push refused before any work: `unpack ng <msg>`, `ng` on
/// every ref; with side-band the message goes out on band 2 first (`remote:
/// …`). Not band 3: git treats it as a fatal transport error ("the remote end
/// hung up unexpectedly") and never shows the per-ref `[remote rejected]`.
async fn refusal_report(
    caps: &walgit_git::receive::ReceiveCaps,
    txn: &walgit_proto::v1::RefTransaction,
    msg: &str,
) -> Vec<u8> {
    // Shown by `git` verbatim ("remote: …"): redact before it leaves.
    let msg = crate::error::redact_url_queries(msg);
    let per_ref: Vec<(String, Result<(), String>)> = txn
        .updates
        .iter()
        .map(|u| (u.name.clone(), Err(msg.clone())))
        .collect();
    let mut out = Vec::new();
    if caps.side_band_64k {
        out.extend_from_slice(&sideband_pkt(2, &format!("{msg}\n")));
    }
    out.extend(build_report(caps, Err(msg), &per_ref).await);
    out
}

/// Refuse a push whose commands have not been parsed yet: read the command
/// section only (no pack bytes), answer the refusal, drop the rest of the body.
async fn refuse_push(body: Body, headers: &HeaderMap, msg: String) -> Result<Response, ApiError> {
    let enc = headers
        .get(axum::http::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let reader = maybe_gunzip(enc, body_to_async_read(body));
    let (txn, caps, _pack) = walgit_git::receive::parse(reader)
        .await
        .map_err(|e| git_err(&e))?;
    Ok(receive_response(refusal_report(&caps, &txn, &msg).await))
}

/// Which alive maintainer owns `id` (heartbeats; the refusal path only).
async fn maintainer_of(st: &AppState, id: &walgit_git::RepoId) -> Option<String> {
    let hbs = crate::maintain::heartbeats(st).await.ok()?;
    hbs.into_iter()
        .find(|h| {
            walgit_config::repo_listed(&h.repos, id.owner(), id.name())
                && !walgit_config::repo_listed(&h.exclude, id.owner(), id.name())
        })
        .map(|h| h.host)
}

/// Turn a refusal into a 503 the edge and scripts can act on (`Retry-After`),
/// keeping the git report body so git itself still prints the reason.
fn with_retry_after(mut resp: Response, status: StatusCode) -> Response {
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        axum::http::header::RETRY_AFTER,
        HeaderValue::from_static("15"),
    );
    resp
}

fn receive_response(report: Vec<u8>) -> Response {
    let mut resp = (StatusCode::OK, report).into_response();
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/x-git-receive-pack-result"),
    );
    resp
}

fn push_meta(
    caps: &walgit_git::receive::ReceiveCaps,
    principal: &crate::auth::Principal,
    txn: &walgit_proto::v1::RefTransaction,
    request_id: Option<&str>,
) -> HashMap<String, String> {
    let mut m = HashMap::new();
    m.insert("agent".to_string(), caps.agent.clone().unwrap_or_default());
    m.insert("principal".to_string(), principal.name.clone());
    m.insert("push_options".to_string(), txn.push_options.join("\n"));
    if let Some(rid) = request_id {
        m.insert("request_id".to_string(), rid.to_string());
    }
    m
}

fn is_zero_oid(hex: &str) -> bool {
    hex.chars().all(|c| c == '0') && !hex.is_empty()
}

/// Parse the v2 `fetch` command body (want/have/done/...) into [`UploadPackRequest`].
/// Reads pkt-lines until a flush (stateless) or `done` + flush.
async fn parse_fetch_request(
    mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
) -> Result<walgit_git::UploadPackRequest, ApiError> {
    let mut req = walgit_git::UploadPackRequest {
        wants: Vec::new(),
        haves: Vec::new(),
        done: false,
        thin_pack: false,
        no_progress: false,
        include_tag: false,
        ofs_delta: false,
        sideband_all: false,
        wait_for_done: false,
        filter: None,
        deepen: None,
        deepen_since: None,
        deepen_not: Vec::new(),
        shallow: Vec::new(),
        want_refs: Vec::new(),
        packfile_uris_protocols: Vec::new(),
    };
    loop {
        let line = walgit_git::pkt::read_pkt_line(&mut reader)
            .await
            .map_err(|e| git_err(&e))?;
        match line {
            None
            | Some(
                walgit_git::pkt::PktLine::Flush
                | walgit_git::pkt::PktLine::Delim
                | walgit_git::pkt::PktLine::ResponseEnd,
            ) => break,
            Some(walgit_git::pkt::PktLine::Data(b)) => {
                let s = String::from_utf8_lossy(&b);
                let s = s.trim_end_matches('\n');
                if let Some(hex) = s.strip_prefix("want ") {
                    if let Ok(oid) = gix_hash::ObjectId::from_hex(hex.as_bytes()) {
                        req.wants.push(oid);
                    }
                } else if let Some(hex) = s.strip_prefix("have ") {
                    if let Ok(oid) = gix_hash::ObjectId::from_hex(hex.as_bytes()) {
                        req.haves.push(oid);
                    }
                } else if s == "done" {
                    req.done = true;
                } else if s == "thin-pack" {
                    req.thin_pack = true;
                } else if s == "no-progress" {
                    req.no_progress = true;
                } else if s == "include-tag" {
                    req.include_tag = true;
                } else if s == "ofs-delta" {
                    req.ofs_delta = true;
                } else if s == "sideband-all" {
                    req.sideband_all = true;
                } else if s == "wait-for-done" {
                    req.wait_for_done = true;
                } else if let Some(spec) = s.strip_prefix("filter ") {
                    req.filter = Some(spec.to_string());
                } else if let Some(n) = s.strip_prefix("deepen ") {
                    req.deepen = n.parse().ok();
                } else if let Some(t) = s.strip_prefix("deepen-since ") {
                    req.deepen_since = t.parse().ok();
                } else if let Some(r) = s.strip_prefix("deepen-not ") {
                    req.deepen_not.push(r.to_string());
                } else if let Some(hex) = s.strip_prefix("shallow ") {
                    if let Ok(oid) = gix_hash::ObjectId::from_hex(hex.as_bytes()) {
                        req.shallow.push(oid);
                    }
                } else if let Some(r) = s.strip_prefix("want-ref ") {
                    req.want_refs.push(r.to_string());
                } else if let Some(p) = s.strip_prefix("packfile-uris ") {
                    req.packfile_uris_protocols = p.split(' ').map(String::from).collect();
                }
            }
        }
    }
    Ok(req)
}

// ---- helpers ----

pub(crate) async fn open_repo(
    st: &AppState,
    id: &walgit_git::RepoId,
    write: bool,
) -> Result<Arc<walgit_wal::RepoHandle>, ApiError> {
    if write && st.cfg.server.auto_create_on_push {
        let format = walgit_git::ObjectFormat::from(st.cfg.git.object_format);
        Ok(st
            .registry
            .open_or_create(id, format)
            .await
            .map_err(|e| wal_err(&e))?)
    } else {
        match st.registry.open(id).await {
            Ok(h) => Ok(h),
            Err(walgit_wal::WalError::NotFound) => Err(ApiError::NotFound(id.to_string())),
            Err(e) => Err(wal_err(&e)),
        }
    }
}

fn text_response(
    ct: &str,
    headers: [(axum::http::HeaderName, &'static str); 3],
    body: Vec<u8>,
) -> Response {
    build_response(StatusCode::OK, ct, headers, body)
}

fn stream_response(
    ct: &str,
    headers: [(axum::http::HeaderName, &'static str); 3],
    body: Body,
) -> Response {
    build_response(StatusCode::OK, ct, headers, body)
}

pub(crate) fn build_response<B: axum::response::IntoResponse>(
    status: StatusCode,
    ct: &str,
    extra: [(axum::http::HeaderName, &'static str); 3],
    body: B,
) -> Response {
    let mut resp = (status, body).into_response();
    let h = resp.headers_mut();
    // Every `ct` reaching this fn is a literal or one of the two fixed service
    // strings (`info_refs` rejected unknown services with a 400 before
    // formatting `application/x-<service>-advertisement`), and every `extra`
    // value is a `&'static str` literal from no_cache_headers() — all of them
    // valid header values, so the parse cannot fail.
    #[allow(
        clippy::unwrap_used,
        reason = "content types are fixed internal strings and extra values are &'static str literals"
    )]
    h.insert(axum::http::header::CONTENT_TYPE, ct.parse().unwrap());
    for (k, v) in extra {
        #[allow(
            clippy::unwrap_used,
            reason = "extra values are &'static str literals, valid header values by construction"
        )]
        h.insert(k, v.parse().unwrap());
    }
    resp
}

fn is_git_client(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ua| {
            ua.starts_with("git/") || ua.starts_with("JGit/") || ua.contains("git-lfs")
        })
}

/// Public base URL (`scheme://host`, no trailing slash) for links we hand to
/// clients: `server.public_url` if configured, else reconstructed from the
/// request (`X-Forwarded-Proto`/`X-Forwarded-Host`/`Host`), else the listen port.
pub(crate) fn request_base_url(st: &AppState, headers: &HeaderMap) -> String {
    if let Some(u) = &st.cfg.server.public_url {
        return u.trim_end_matches('/').to_string();
    }
    // `Host` / `X-Forwarded-Host` are attacker-influenced, and the base URL is embedded
    // verbatim in shell scripts (both installers), HTML and error text. A `Host:
    // evil"; cmd; #` must not reach those: keep only a shell/URL-safe authority
    // (`is_safe_host`), else fall back to the configured listen address. The multi-value
    // `X-Forwarded-Host: a, b` form uses its first (client-most) element. An edge in front
    // must overwrite the header; the operator can instead pin `server.public_url`, which
    // is trusted and short-circuits this path entirely.
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(axum::http::header::HOST))
        .and_then(|v| v.to_str().ok())
        .map(|h| h.split(',').next().unwrap_or("").trim().to_string())
        .filter(|h| is_safe_host(h));
    match host {
        Some(h) => {
            let scheme = headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.split(',').next().unwrap_or("").trim().to_string())
                .filter(|s| s == "http" || s == "https")
                .unwrap_or_else(|| {
                    if st.cfg.tls_enabled() {
                        "https".into()
                    } else if h.starts_with("localhost")
                        || h.starts_with("127.")
                        || h.starts_with("[::1]")
                    {
                        "http".into()
                    } else {
                        "https".into()
                    }
                });
            format!("{scheme}://{h}")
        }
        None => crate::listen_url(&st.cfg),
    }
}

/// May `host` be interpolated into a URL, a shell script or HTML? A **character-safety
/// whitelist**, not a full authority parser: it admits the characters that can appear in a
/// DNS name, IPv4 literal, bracketed IPv6 literal or port, and rejects everything that could
/// break out of a quoted shell word or a URL (whitespace, quotes, `$`, backtick, `;`, `#`,
/// `/`, `@`, `%`). At least one alphanumeric must appear, so `":"` / `"[]"` fail; the length
/// bound stops a giant header from leaking into responses. Odd-but-harmless shapes
/// (`a:80:90`) may still pass — they only produce a broken URL, never an injection.
fn is_safe_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && host.chars().any(|c| c.is_ascii_alphanumeric())
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
}

/// One-time client setup text for `base_url` (web UI overview + auth errors).
pub(crate) fn client_setup(st: &AppState, base_url: &str) -> String {
    crate::setup::recipes(&st.cfg, base_url, None).setup_text
}

/// Human-readable instructions for authenticating a git client against this host.
pub(crate) fn auth_help_message(
    st: &AppState,
    headers: &HeaderMap,
    e: crate::auth::AuthError,
) -> String {
    let base = request_base_url(st, headers);
    let host = base
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .to_string();
    let why = match e {
        crate::auth::AuthError::Forbidden => "your identity is not allowed to access this host",
        crate::auth::AuthError::Unavailable => {
            "the token verifier is temporarily unavailable; retry"
        }
        _ => "a valid bearer token is required; refresh or replace an expired token",
    };
    format!(
        "walgit: authentication failed: {why}.\n\
         To authenticate git for {host} (Google Identity-Aware Proxy):\n\
         \n{}",
        client_setup(st, &base)
    )
}

/// Message for a repository whose pack set cannot live on this instance.
fn too_large_message(
    st: &AppState,
    headers: &HeaderMap,
    route: &RepoRoute,
    e: &walgit_wal::WalError,
) -> String {
    let base = request_base_url(st, headers);
    format!(
        "walgit: {e}.\n\
         This repository is served from static bundles; clone it with bundle-uri enabled:\n\
         \n\
           git config --global transfer.bundleURI true\n\
           git clone {base}/{}.git\n\
         \n\
         (bundle list: {base}/{}.git/bundles/list)\n",
        route.id, route.id
    )
}

/// How often one principal may fall back to an upload-pack full clone of a
/// `bundles.require` repository.
const FALLBACK_EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
/// How recent the principal's `bundles/list` fetch must be to count as "tried".
const ATTEMPT_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);

/// D17 amendment: `Some(principal)` when this zero-have full fetch may go to
/// upload-pack — the principal fetched the repo's bundle list within the hour
/// (it tried bundle-uri; git does not retry a failed bundle download) and has
/// not used the fallback in the last `FALLBACK_EVERY`. Records the use.
async fn bundle_fallback_allowed(
    st: &AppState,
    headers: &HeaderMap,
    route: &RepoRoute,
) -> Option<String> {
    let who = st
        .auth
        .require_read_repo(headers, route.id.owner())
        .await
        .ok()?
        .name;
    if who.is_empty() || who == "anonymous" {
        return None;
    }
    let key = format!("{}\0{}", route.id, who);
    let tried = st.caches.bundle_attempts.get(&key)?;
    if tried.elapsed() > ATTEMPT_WINDOW {
        return None;
    }
    let fkey = format!("{key}\0fallback");
    if st
        .caches
        .bundle_attempts
        .get(&fkey)
        .is_some_and(|t| t.elapsed() < FALLBACK_EVERY)
    {
        return None;
    }
    st.caches
        .bundle_attempts
        .insert(fkey, std::time::Instant::now());
    Some(who)
}

/// `bundles.require`: what a zero-have fetch is told when it may not fall back:
/// either it never tried bundle-uri, or it already used its one fallback.
fn bundles_required_message(st: &AppState, headers: &HeaderMap, route: &RepoRoute) -> String {
    let base = request_base_url(st, headers);
    format!(
        "walgit: {repo} is served from static bundles; a full clone fetches its history through bundle-uri \
         (this request had no haves, no depth and no filter).\n\
         \n\
         If git printed 'failed to download bundle' above: a bundle download failed or was cut and git does not \
         retry it. Retry the clone (downloads are cached at the edge) — one clone per 6 h may fall back to \
         upload-pack after a failed attempt; you may have used it.\n\
         Otherwise turn bundle-uri on:\n\
         \n\
           git config --global transfer.bundleURI true\n\
           git clone {base}/{repo}.git\n\
         \n\
         Blobless (developer shape): git clone --filter=blob:none --bundle-uri={base}/{repo}.git/bundles/list?filter=blob:none {base}/{repo}.git\n\
         CI / shallow: git clone --depth=1 … (never refused). Already cloned? `git fetch` works as usual.\n\
         Bundle list: {base}/{repo}.git/bundles/list\n",
        repo = route.id,
    )
}

/// Placement (D29/D30): object work for a repository this host does not serve
/// is refused before any sync — 503 + `Retry-After` (the edge/scripts act on
/// it) with a pkt-line `ERR` naming the host that does serve it.
pub(crate) async fn not_served_here(
    st: &AppState,
    id: &walgit_git::RepoId,
    service: &str,
) -> Option<Response> {
    if walgit_wal::tasks::shutting_down() {
        metrics::counter!("walgit_not_served_here_total", "service" => "draining").increment(1);
        return Some(with_retry_after(
            git_err_response(
                service,
                "walgit: this host is restarting; retry in a few seconds",
            ),
            StatusCode::SERVICE_UNAVAILABLE,
        ));
    }
    if st.cfg.placement.serves(id.owner(), id.name()) {
        return None;
    }
    let host = maintainer_of(st, id)
        .await
        .unwrap_or_else(|| "another host".into());
    metrics::counter!("walgit_not_served_here_total", "service" => service.to_string())
        .increment(1);
    tracing::info!(repo = %id, %host, service, "refused: repository is not served by this host");
    Some(with_retry_after(
        git_err_response(
            service,
            &format!("walgit: {id} is served by {host}; retry shortly"),
        ),
        StatusCode::SERVICE_UNAVAILABLE,
    ))
}

/// A 200 response carrying a pkt-line `ERR <msg>` so git prints it verbatim.
/// The refusal for a fetch whose want list exceeds `git.max_wants`, with the fix.
fn too_many_wants_message(
    st: &AppState,
    headers: &HeaderMap,
    route: &RepoRoute,
    wants: usize,
) -> String {
    let base = request_base_url(st, headers);
    let repo = &route.id;
    format!(
        "walgit: this fetch asks for {wants} objects at once (this host's bound is {max}). That is what a \
         `git clone --filter=blob:none` does right after cloning when it checks out HEAD: every blob of the tree \
         in one request. Clone blobless with a sparse or no checkout instead, then fetch blobs as you need them:\n  \
         git clone --filter=blob:none --sparse --bundle-uri={base}/{repo}.git/bundles/list?filter=blob:none {base}/{repo}.git\n  \
         git sparse-checkout add <dir>…\nor, for the whole tree, a full clone through bundles: \
         git clone -c fetch.bundleURI={base}/{repo}.git/bundles/catchup {base}/{repo}.git",
        max = st.cfg.git.max_wants,
    )
}

fn git_err_response(service: &str, msg: &str) -> Response {
    let mut buf = Vec::with_capacity(msg.len() + 64);
    pktline::encode_text(&mut buf, &format!("ERR {msg}"));
    pktline::encode_flush(&mut buf);
    text_response(
        match service {
            "git-receive-pack" => "application/x-git-receive-pack-advertisement",
            _ => "application/x-git-upload-pack-advertisement",
        },
        no_cache_headers(),
        buf,
    )
}
fn git_err(e: &walgit_git::GitError) -> ApiError {
    ApiError::Internal(format!("git: {e}"))
}
pub(crate) fn wal_err(e: &walgit_wal::WalError) -> ApiError {
    ApiError::from(e)
}

/// The sentence a fetch/push sideband carries when sync fails *after* the HTTP
/// status is already committed (200). Transient failures say "service
/// unavailable — retry", non-transient ones keep the sync-failed wording, and
/// the store's own text is redacted (it may quote a presigned URL).
pub(crate) fn sideband_failure_message(e: &walgit_wal::WalError, verb: &str) -> String {
    let err = crate::error::redact_url_queries(&e.to_string());
    if e.is_retryable() {
        format!("walgit: service unavailable — retry the {verb}: {err}")
    } else {
        format!("walgit: sync failed: {err}")
    }
}
fn bundle_err(e: &walgit_bundle::BundleError) -> ApiError {
    ApiError::from(e)
}

#[cfg(test)]
mod sideband_tests {
    use super::sideband_failure_message;

    /// The band-2/band-3 sentence is client-visible (`remote: …`): it must name
    /// the transient class AND never carry the presigned URL a store error
    /// quotes (cc-ai-store-503 review, finding 3).
    #[test]
    fn failure_message_classifies_and_redacts_a_signed_url() {
        let signed = "https://acct.r2.cloudflarestorage.com/b/repos/o/r/manifest.pb\
                      ?X-Amz-Algorithm=AWS4-HMAC-SHA256\
                      &X-Amz-Credential=AKIAEXAMPLE%2F20261107\
                      &X-Amz-Signature=deadbeef\
                      &x-id=GetObject";
        let e = walgit_wal::WalError::Store(walgit_store::StoreError::retryable(anyhow::anyhow!(
            "s3 get http: error sending request for url ({signed})"
        )));
        let msg = sideband_failure_message(&e, "fetch");
        assert!(msg.contains("service unavailable"), "{msg}");
        assert!(msg.contains("retry the fetch"), "{msg}");
        assert!(!msg.contains("X-Amz-"), "leaked signing params: {msg}");
        assert!(!msg.contains("x-id="), "leaked request params: {msg}");
        assert!(
            msg.contains("https://acct.r2.cloudflarestorage.com/b/repos/o/r/manifest.pb"),
            "scheme+host+path must survive: {msg}"
        );

        let e =
            walgit_wal::WalError::Store(walgit_store::StoreError::other(anyhow::anyhow!("denied")));
        let msg = sideband_failure_message(&e, "push");
        assert!(msg.contains("sync failed"), "{msg}");
        assert!(!msg.contains("service unavailable"), "{msg}");
    }
}

#[cfg(test)]
mod issue4_diag_tests {
    // The v0 advertisement the parser must read: `# service` header + flush,
    // then `<oid> <name>[\0caps]` data frames and a closing flush.
    fn pkt(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let total = data.len() + 4;
        out.extend_from_slice(format!("{total:04x}").as_bytes());
        out.extend_from_slice(data);
        out
    }
    #[test]
    fn v0_advert_heads_reads_frames_past_the_header_flush() {
        let mut buf = pkt(b"# service=git-upload-pack\n");
        buf.extend_from_slice(b"0000");
        buf.extend_from_slice(&pkt(
            b"1111111111111111111111111111111111111111 refs/heads/main\0multi_ack thin-pack\n",
        ));
        buf.extend_from_slice(&pkt(
            b"2222222222222222222222222222222222222222 refs/heads/dev\n",
        ));
        buf.extend_from_slice(b"0000");
        let (heads, main_tip) = super::v0_advert_heads(&buf);
        assert_eq!(
            main_tip.as_deref(),
            Some("1111111111111111111111111111111111111111")
        );
        assert_eq!(heads.len(), 2);
    }

    // The base URL built from `Host` / `X-Forwarded-Host` is interpolated into both
    // shell installers: a metacharacter in the header would be a command-injection
    // primitive (`Host: evil"; cmd; #`). Only a `host[:port]` authority survives.
    #[test]
    fn host_guard_admits_only_safe_authorities() {
        for ok in [
            "git.example.com",
            "git.example.com:8080",
            "127.0.0.1:8081",
            "[::1]:8080",
            "localhost",
        ] {
            assert!(super::is_safe_host(ok), "should accept {ok:?}");
        }
        for bad in [
            "evil\"; printf PWNED; #",
            "a b",
            "a/b",
            "a\nb",
            "a`b`",
            "a$b",
            "a@b",
            "a?b",
            ":",
            "[]",
            "",
        ] {
            assert!(!super::is_safe_host(bad), "should reject {bad:?}");
        }
    }
}
