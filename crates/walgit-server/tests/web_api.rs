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
//! web/API.md §6 conformance for the read-only JSON API.

mod harness;

use harness::{Server, git_in, push_repo};
use serde_json::Value;
use walgit_store::fault::FaultPlan;
use walgit_store::memory::MemoryStore;

type TestResult = anyhow::Result<()>;

async fn get(
    server: &Server,
    path: &str,
) -> anyhow::Result<(reqwest::StatusCode, String, Option<String>)> {
    let resp = reqwest::Client::new()
        .get(format!("{}{path}", server.base_url))
        .header("Accept", "application/json")
        .send()
        .await?;
    let status = resp.status();
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(std::string::ToString::to_string);
    let text = resp.text().await?;
    Ok((status, text, ct))
}

async fn get_h(
    server: &Server,
    path: &str,
    extra: &[(&str, &str)],
) -> anyhow::Result<(reqwest::StatusCode, String, reqwest::header::HeaderMap)> {
    let mut req = reqwest::Client::new()
        .get(format!("{}{path}", server.base_url))
        .header("Accept", "application/json");
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let text = resp.text().await?;
    Ok((status, text, headers))
}

fn hdr(h: &reqwest::header::HeaderMap, k: &str) -> String {
    h.get(k)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

async fn json(server: &Server, path: &str) -> anyhow::Result<Value> {
    let (status, text, ct) = get(server, path).await?;
    anyhow::ensure!(status.is_success(), "GET {path} -> {status}: {text}");
    anyhow::ensure!(
        ct.as_deref().unwrap_or("").starts_with("application/json"),
        "content-type {ct:?}"
    );
    Ok(serde_json::from_str(&text)?)
}

/// Build a source repo with the shapes the UI cares about and push it.
fn fixture(server: &Server) -> anyhow::Result<std::path::PathBuf> {
    let dir = tempfile::tempdir()?.keep(); // TODO(hermetic): keep TempDir in fixture
    git_in(&dir, &["init", "-q", "-b", "main"])?;
    git_in(&dir, &["config", "user.email", "t@t"])?;
    git_in(&dir, &["config", "user.name", "Tester"])?;
    std::fs::write(dir.join("README.md"), "# Title\n\nhello\n")?;
    std::fs::create_dir_all(dir.join("src/inner"))?;
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n")?;
    std::fs::write(dir.join("src/inner/x.txt"), "x\n")?;
    std::fs::write(dir.join("bin.dat"), [0u8, 159, 146, 150, 0, 1, 2])?;
    std::fs::write(dir.join("page.html"), "<script>alert(1)</script>")?;
    std::fs::write(dir.join("big.txt"), vec![b'a'; 2 * 1024 * 1024 + 1])?;
    git_in(&dir, &["add", "."])?;
    git_in(&dir, &["commit", "-q", "-m", "initial\n\nbody line"])?;
    // feature/x branch with a nested dir named after a path segment, plus rename.
    git_in(&dir, &["checkout", "-q", "-b", "feature/x"])?;
    std::fs::create_dir_all(dir.join("dir"))?;
    std::fs::write(dir.join("dir/f.txt"), "f\n")?;
    git_in(&dir, &["mv", "src/main.rs", "src/app.rs"])?;
    git_in(&dir, &["add", "."])?;
    git_in(&dir, &["commit", "-q", "-m", "feature work"])?;
    git_in(&dir, &["checkout", "-q", "main"])?;
    std::fs::write(dir.join("src/inner/x.txt"), "xx\n")?;
    git_in(&dir, &["commit", "-qam", "second on main"])?;
    git_in(
        &dir,
        &["merge", "-q", "--no-ff", "-m", "merge feature", "feature/x"],
    )?;
    git_in(&dir, &["tag", "-a", "v1.0", "-m", "release"])?;
    git_in(
        &dir,
        &[
            "-c",
            "tag.forceSignAnnotated=false",
            "-c",
            "tag.gpgsign=false",
            "tag",
            "light",
        ],
    )?;
    for _ in 0..40 {
        git_in(&dir, &["commit", "-q", "--allow-empty", "-m", "filler"])?;
    }
    // Arbitrary custom refs must be hostable and listable by the generic
    // endpoints (the git-native inbox and issue namespaces need no dedicated
    // route).
    git_in(&dir, &["update-ref", "refs/inboxes/alice", "HEAD"])?;
    git_in(&dir, &["update-ref", "refs/issues/w-01", "HEAD"])?;
    git_in(
        &dir,
        &["push", "-q", "--mirror", &server.repo_url("o", "r")],
    )?;
    Ok(dir)
}

/// `?raw` is the byte channel the blob viewers depend on: real content types,
/// ranges for media seeking, and a CSP that keeps repository HTML inert. It used
/// to answer only for text — every binary file came back as JSON `{binary:true}`,
/// so an image or a PDF could not be rendered at all.
// Same flavor as every other test that drives git: `fixture()` pushes with a
// *blocking* `git` child, and a current-thread runtime would starve the
// in-process server on its only thread — the push then hangs forever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn raw_serves_bytes_types_ranges_and_inert_html() -> TestResult {
    let server = Server::start().await?;
    server.put_repo("o", "r").await?; // the fixture only pushes; the repo must exist
    fixture(&server)?;
    let c = reqwest::Client::new();
    let url = |p: &str| format!("{}{p}", server.base_url);

    // Bytes reach the client, with the type the viewer needs.
    let r = c.get(url("/o/r/api-browser/blob/main/bin.dat?raw")).send().await?;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "application/octet-stream");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    assert_eq!(
        r.bytes().await?.as_ref(),
        [0_u8, 159, 146, 150, 0, 1, 2],
        "the raw endpoint must not mangle binary"
    );

    // A single range is what `<video>`/`<audio>` seek with, and what a PDF uses
    // to load partially. "bytes 0-5/15" for a 15-byte README.
    let r = c
        .get(url("/o/r/api-browser/blob/main/README.md?raw"))
        .header("range", "bytes=0-5")
        .send()
        .await?;
    assert_eq!(r.status(), 206);
    assert_eq!(r.headers()["content-range"], "bytes 0-5/15");
    assert_eq!(r.headers()["accept-ranges"], "bytes");
    assert_eq!(r.text().await?, "# Titl");

    // Repository HTML must never run on the app's origin.
    let r = c.get(url("/o/r/api-browser/blob/main/page.html?raw")).send().await?;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/html; charset=utf-8");
    let csp = r.headers()["content-security-policy"].to_str()?;
    assert!(csp.contains("sandbox"), "active content needs a sandbox CSP: {csp}");
    // The word alone proves nothing: a policy that re-enabled scripts would
    // still contain it. Pin the two clauses that make it inert.
    assert!(!csp.contains("allow-scripts"), "scripts must stay disabled: {csp}");
    assert!(csp.contains("default-src 'none'"), "nothing may be loaded: {csp}");

    // The JSON lane is unchanged: the viewer still learns it is binary.
    let v: Value = c
        .get(url("/o/r/api-browser/blob/main/bin.dat"))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(v["binary"], true);
    assert!(v.get("contents").is_none());

    // The JSON lane's 2 MiB cap must not leak into the byte channel: `big.txt`
    // is 2 MiB + 1, which the JSON lane refuses and `?raw` must still serve.
    let r = c.get(url("/o/r/api-browser/blob/main/big.txt?raw")).send().await?;
    assert_eq!(r.status(), 200, "the raw cap is its own budget");
    assert_eq!(r.bytes().await?.len(), 2 * 1024 * 1024 + 1);

    // A browser's Accept-Encoding must not turn the byte channel into a
    // compressed response (which would also drop Content-Length/Accept-Ranges).
    // `big.txt` (2 MiB + 1) is above the compression layer's size threshold, so
    // this fails if the byte channel is ever compressed — a 7-byte body would
    // pass regardless.
    let r = c
        .get(url("/o/r/api-browser/blob/main/big.txt?raw"))
        .header("accept-encoding", "gzip, br")
        .send()
        .await?;
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.headers().get("content-encoding").and_then(|v| v.to_str().ok()),
        Some("identity"),
        "raw bytes must not be re-encoded"
    );
    assert_eq!(r.bytes().await?.len(), 2 * 1024 * 1024 + 1);

    // A strong validator, and revalidation is a 304.
    let r = c.get(url("/o/r/api-browser/blob/main/README.md?raw")).send().await?;
    let etag = r.headers()["etag"].to_str()?.to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"'), "{etag}");
    let r = c
        .get(url("/o/r/api-browser/blob/main/README.md?raw"))
        .header("if-none-match", etag)
        .send()
        .await?;
    assert_eq!(r.status(), 304);
    Ok(())
}

/// web/API.md §6 against one server (called for the local-packs instance and
/// for a sibling that serves the same repo remotely).
async fn conformance(
    server: &Server,
    src: &std::path::Path,
    head: &str,
    feature: &str,
    v1_peeled: &str,
) -> TestResult {
    // owners
    assert_eq!(
        json(server, "/services/api/owners").await?,
        serde_json::json!(["o"])
    );
    assert_eq!(
        json(server, "/services/api/owners/o").await?,
        serde_json::json!(["r"])
    );

    // refs: O(1) head only, ETag + 304
    let (st, text, hdrs) = get_h(server, "/o/r/api-browser/refs", &[]).await?;
    assert_eq!(st, 200);
    let refs: Value = serde_json::from_str(&text)?;
    assert_eq!(refs["head"]["name"], "main");
    assert_eq!(refs["head"]["sha"], head);
    let etag = hdr(&hdrs, "etag");
    assert_eq!(etag, format!("\"{head}\""));
    assert!(hdr(&hdrs, "cache-control").contains("stale-while-revalidate"));
    let (st, _, _) = get_h(server, "/o/r/api-browser/refs", &[("If-None-Match", &etag)]).await?;
    assert_eq!(st, 304);
    // ref lists: paged, sorted, filtered
    let pg = json(server, "/o/r/api-browser/refs/branches?n=1").await?;
    assert_eq!(pg["refs"][0]["name"], "feature/x");
    assert_eq!(pg["more"], true);
    let pg = json(server, "/o/r/api-browser/refs/branches?after=feature/x&n=5").await?;
    assert_eq!(pg["refs"][0]["name"], "main");
    assert_eq!(pg["refs"][0]["sha"], head);
    assert_eq!(pg["more"], false);
    let pg = json(server, "/o/r/api-browser/refs/branches?q=AIN").await?;
    assert_eq!(pg["refs"].as_array().unwrap().len(), 1);
    let pg = json(server, "/o/r/api-browser/refs/branches?prefix=feature").await?;
    assert_eq!(pg["refs"][0]["name"], "feature/x");
    let pg = json(server, "/o/r/api-browser/refs/tags").await?;
    let tags = pg["refs"].as_array().unwrap();
    assert_eq!(tags.len(), 2);
    let v1 = tags.iter().find(|tag| tag["name"] == "v1.0").unwrap();
    assert_eq!(v1["sha"], v1_peeled, "annotated tag sha must be peeled");
    assert_eq!(get(server, "/o/r/api-browser/refs/nope").await?.0, 404);
    // SSE form
    let (st, body, hdrs) = get_h(
        server,
        "/o/r/api-browser/refs/tags",
        &[("Accept", "text/event-stream")],
    )
    .await?;
    assert_eq!(st, 200);
    assert!(hdr(&hdrs, "content-type").starts_with("text/event-stream"));
    assert!(body.contains("event: ref\n") && body.contains("event: done\ndata: {\"more\":false}"));

    // custom refs: full-name listing, prefix filter, exact lookup, pagination, SSE
    let pg = json(server, "/o/r/api-browser/refs/all").await?;
    let names: Vec<String> = pg["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_string())
        .collect();
    for expect in [
        "refs/heads/main",
        "refs/heads/feature/x",
        "refs/tags/v1.0",
        "refs/inboxes/alice",
        "refs/issues/w-01",
    ] {
        assert!(
            names.contains(&expect.to_string()),
            "refs/all missing {expect}: {names:?}"
        );
    }
    assert!(
        names.windows(2).all(|pair| pair[0] < pair[1]),
        "refs/all must be byte-sorted: {names:?}"
    );
    let pg = json(server, "/o/r/api-browser/refs/all?prefix=refs/inboxes").await?;
    assert_eq!(pg["refs"].as_array().unwrap().len(), 1);
    let pg = json(server, "/o/r/api-browser/refs/all?q=refs/inboxes").await?;
    assert_eq!(pg["refs"][0]["name"], "refs/inboxes/alice");
    let pg = json(server, "/o/r/api-browser/refs/all?n=2").await?;
    assert_eq!(pg["refs"].as_array().unwrap().len(), 2);
    assert_eq!(pg["more"], true);
    let row = json(server, "/o/r/api-browser/refs/name/refs/inboxes/alice").await?;
    assert_eq!(row["name"], "refs/inboxes/alice");
    assert_eq!(row["sha"], head);
    let row = json(server, "/o/r/api-browser/refs/name/refs/heads/main").await?;
    assert_eq!(row["sha"], head);
    assert_eq!(get(server, "/o/r/api-browser/refs/name/refs/nope").await?.0, 404);
    // Custom refs resolve through the same page route, with kind "ref".
    let row = json(server, "/o/r/api-browser/resolve/refs/inboxes/alice").await?;
    assert_eq!(row["ref"], "refs/inboxes/alice");
    assert_eq!(row["sha"], head);
    assert_eq!(row["path"], "");
    assert_eq!(row["kind"], "ref");
    let tree = json(server, "/o/r/api-browser/tree/refs/issues/w-01").await?;
    assert_eq!(tree["ref"], "refs/issues/w-01");
    assert_eq!(tree["sha"], head);
    let commits = json(server, "/o/r/api-browser/commits?ref=refs/issues/w-01").await?;
    assert_eq!(commits["sha"], head);
    let blob = json(server, "/o/r/api-browser/blob/refs/issues/w-01/src/app.rs").await?;
    assert_eq!(blob["path"], "src/app.rs");
    assert_eq!(get(server, "/o/r/api-browser/resolve/refs/inboxes/nobody").await?.0, 404);
    let (st, body, hdrs) = get_h(
        server,
        "/o/r/api-browser/refs/all",
        &[("Accept", "text/event-stream")],
    )
    .await?;
    assert_eq!(st, 200);
    assert!(hdr(&hdrs, "content-type").starts_with("text/event-stream"));
    assert!(body.contains("event: ref\n") && body.contains("event: done\n"));

    // merge-base (review primitive): local git and remote reader agree
    let expected_base = git_in(src, &["merge-base", "main", "feature/x"])?
        .trim()
        .to_string();
    let mb = json(server, "/o/r/api-browser/merge-base?from=main&to=feature/x").await?;
    assert_eq!(
        mb["from"].as_str().unwrap().len(),
        40,
        "from resolved to a sha"
    );
    assert_eq!(mb["to"].as_str().unwrap().len(), 40, "to resolved to a sha");
    assert_eq!(mb["merge_base"], expected_base);
    let mb = json(server, "/o/r/api-browser/merge-base?from=main&to=main").await?;
    assert_eq!(mb["merge_base"], mb["from"], "same revision -> itself");
    assert_eq!(
        get(server, "/o/r/api-browser/merge-base?from=nope&to=main")
            .await?
            .0,
        404
    );

    // diff (D1 review primitive): name-status / stat / patch, local + remote
    let diff = json(
        server,
        "/o/r/api-browser/diff?from=feature/x&to=main&format=name-status",
    )
    .await?;
    assert_eq!(diff["format"], "name-status");
    assert_eq!(diff["from"].as_str().unwrap().len(), 40);
    assert_eq!(diff["to"].as_str().unwrap().len(), 40);
    let ch = diff["changes"].as_array().unwrap();
    assert!(
        ch.iter()
            .any(|change| change["status"] == "M" && change["path"] == "src/inner/x.txt"),
        "second on main modified x.txt: {ch:?}"
    );
    let st = json(server, "/o/r/api-browser/diff?from=feature/x&to=main&format=stat").await?;
    assert_eq!(st["format"], "stat");
    assert!(
        st["stats"]
            .as_array()
            .unwrap()
            .iter()
            .any(|srow| srow["path"] == "src/inner/x.txt"),
        "stat lists x.txt"
    );
    let pg = json(server, "/o/r/api-browser/diff?from=feature/x&to=main").await?;
    assert_eq!(pg["format"], "patch", "default format is patch");
    assert!(pg["patch"].as_str().unwrap().contains("diff --git"));
    let same = json(server, "/o/r/api-browser/diff?from=main&to=main&format=name-status").await?;
    assert_eq!(same["changes"].as_array().unwrap().len(), 0);
    assert_eq!(
        get(server, "/o/r/api-browser/diff?from=main&to=main&format=bogus")
            .await?
            .0,
        404
    );
    assert_eq!(get(server, "/o/r/api-browser/diff?from=nope&to=main").await?.0, 404);

    // blame (D1 review primitive): porcelain parsed, local + remote agree
    let bl = json(server, "/o/r/api-browser/blame/main/src/inner/x.txt").await?;
    assert_eq!(bl["path"], "src/inner/x.txt");
    assert_eq!(bl["sha"].as_str().unwrap().len(), 40);
    let lines = bl["blame"].as_array().unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["line"], 1);
    assert_eq!(lines[0]["text"], "xx", "main's x.txt content");
    assert!(
        !lines[0]["author"].as_str().unwrap().is_empty(),
        "author present"
    );
    assert!(
        lines[0]["summary"]
            .as_str()
            .unwrap()
            .contains("second on main"),
        "main's line attributed to second on main: {lines:?}"
    );
    let b2 = json(server, "/o/r/api-browser/blame/feature/x/src/inner/x.txt").await?;
    let l2 = &b2["blame"][0];
    assert!(
        l2["summary"].as_str().unwrap().contains("initial"),
        "feature/x's x.txt came from initial: {l2:?}"
    );
    assert_eq!(get(server, "/o/r/api-browser/blame/main/nope.txt").await?.0, 404);
    // the rename (src/main.rs -> src/app.rs on feature/x, merged to main):
    // followed on BOTH local and remote (issue #13) — the line keeps its
    // "initial" attribution through the rename, on this instance whichever
    // way it holds the packs.
    let br = json(server, "/o/r/api-browser/blame/main/src/app.rs").await?;
    let rlines = br["blame"].as_array().unwrap();
    assert_eq!(rlines.len(), 1, "one line: {rlines:?}");
    assert!(
        rlines[0]["summary"].as_str().unwrap().contains("initial"),
        "rename followed to the original commit: {rlines:?}"
    );

    // archive (D1 review primitive): binary download, gzip/zip magic
    let resp = reqwest::Client::new()
        .get(format!("{}/o/r/api-browser/archive/main", server.base_url))
        .send()
        .await?;
    assert_eq!(resp.status(), 200);
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|hv| hv.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ct.starts_with("application/gzip"), "ct: {ct}");
    let bytes = resp.bytes().await?;
    assert!(bytes.len() > 100, "archive is non-trivial: {}", bytes.len());
    assert!(
        bytes.starts_with(b"\x1f\x8b"),
        "gzip magic: {:02x?}",
        &bytes[..2]
    );
    let resp = reqwest::Client::new()
        .get(format!(
            "{}/o/r/api-browser/archive/main?format=zip",
            server.base_url
        ))
        .send()
        .await?;
    assert_eq!(resp.status(), 200);
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|hv| hv.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ct.starts_with("application/zip"), "ct: {ct}");
    let bytes = resp.bytes().await?;
    assert!(bytes.starts_with(b"PK"), "zip magic: {:02x?}", &bytes[..2]);
    assert_eq!(
        get(server, "/o/r/api-browser/archive/main?format=bogus").await?.0,
        404
    );
    assert_eq!(get(server, "/o/r/api-browser/archive/nope").await?.0, 404);

    // resolve
    let (st, text, hdrs) = get_h(server, "/o/r/api-browser/resolve/feature/x/dir", &[]).await?;
    assert_eq!(st, 200);
    let row: Value = serde_json::from_str(&text)?;
    assert_eq!(row["ref"], "feature/x");
    assert_eq!(row["sha"], feature);
    assert_eq!(row["path"], "dir");
    assert_eq!(row["kind"], "branch");
    assert_eq!(hdr(&hdrs, "etag"), format!("\"{feature}\""));
    let row = json(server, "/o/r/api-browser/resolve/v1.0").await?;
    assert_eq!(row["kind"], "tag");
    assert_eq!(row["sha"], v1_peeled);
    let row = json(server, "/o/r/api-browser/resolve/refs/tags/v1.0").await?;
    assert_eq!(row["kind"], "tag");
    assert_eq!(row["sha"], v1_peeled);
    let row = json(server, "/o/r/api-browser/resolve/refs/heads/feature/x/dir").await?;
    assert_eq!(row["kind"], "branch");
    assert_eq!(row["sha"], feature);
    assert_eq!(row["path"], "dir");
    let row = json(server, "/o/r/api-browser/commits?ref=refs/tags/v1.0").await?;
    assert_eq!(row["sha"], v1_peeled);
    let row = json(server, &format!("/o/r/api-browser/resolve/{}/src", &head[..8])).await?;
    assert_eq!(row["kind"], "commit");
    assert_eq!(row["sha"], head);
    assert_eq!(row["path"], "src");
    let row = json(server, "/o/r/api-browser/resolve/").await?;
    assert_eq!(row["ref"], "main");
    let (st, _, ct) = get(server, "/o/r/api-browser/resolve/nope/x").await?;
    assert_eq!(st, 404);
    assert!(!ct.unwrap_or_default().contains("json"));

    // tree root
    let (st, text, hdrs) = get_h(server, "/o/r/api-browser/tree/main", &[]).await?;
    assert_eq!(st, 200);
    let tree: Value = serde_json::from_str(&text)?;
    assert_eq!(tree["ref"], "main");
    assert_eq!(tree["sha"], head);
    assert_eq!(tree["path"], "");
    assert!(hdr(&hdrs, "cache-control").contains("stale-while-revalidate"));
    assert_eq!(hdr(&hdrs, "etag"), format!("\"{head}\""));
    let names: Vec<&str> = tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|ent| ent["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["dir", "src", "README.md", "big.txt", "bin.dat", "page.html"],
        "dirs first, then byte order"
    );
    let src_entry = &tree["entries"][1];
    assert_eq!(src_entry["type"], "tree");
    assert_eq!(src_entry["mode"], "040000");
    assert_eq!(src_entry["size"], -1);
    let readme_entry = &tree["entries"][2];
    assert_eq!(readme_entry["type"], "blob");
    assert_eq!(readme_entry["mode"], "100644");
    assert_eq!(readme_entry["size"], "# Title\n\nhello\n".len());
    assert_eq!(tree["readme"]["name"], "README.md");
    assert!(
        tree["readme"]["contents"]
            .as_str()
            .unwrap()
            .starts_with("# Title")
    );
    assert_eq!(tree["commit"]["sha"].as_str().unwrap().len(), 40);

    // longest-ref rule: feature/x + path dir
    let treev = json(server, "/o/r/api-browser/tree/feature/x/dir").await?;
    assert_eq!(treev["ref"], "feature/x");
    assert_eq!(treev["path"], "dir");
    assert_eq!(treev["entries"][0]["name"], "f.txt");
    // subtree commit = newest commit touching the path
    let treev = json(server, "/o/r/api-browser/tree/main/src/inner").await?;
    assert_eq!(treev["entries"][0]["name"], "x.txt");
    assert_eq!(treev["commit"]["subject"], "second on main");
    // blob path as tree -> 404 plain text
    let (st, body, ct) = get(server, "/o/r/api-browser/tree/main/README.md").await?;
    assert_eq!(st, 404);
    assert!(
        !ct.unwrap_or_default().contains("json"),
        "404 must be plain text: {body}"
    );
    // sha as ref -> immutable
    let (st, text, hdrs) = get_h(server, &format!("/o/r/api-browser/tree/{feature}"), &[]).await?;
    assert_eq!(st, 200);
    let treev: Value = serde_json::from_str(&text)?;
    assert_eq!(treev["ref"], feature);
    assert_eq!(treev["sha"], feature);
    assert!(hdr(&hdrs, "cache-control").contains("immutable"));
    // second hit served from the immutable LRU
    let (st, text2, _) = get_h(server, &format!("/o/r/api-browser/tree/{feature}"), &[]).await?;
    assert_eq!(st, 200);
    assert_eq!(text, text2);

    // blob
    let bl = json(server, "/o/r/api-browser/blob/main/README.md").await?;
    assert_eq!(bl["name"], "README.md");
    assert_eq!(bl["path"], "README.md");
    assert_eq!(bl["contents"], "# Title\n\nhello\n");
    let (st, raw, ct) = get(server, "/o/r/api-browser/blob/main/README.md?raw").await?;
    assert_eq!(st, 200);
    assert!(ct.unwrap_or_default().starts_with("text/plain"));
    assert_eq!(raw, "# Title\n\nhello\n");
    let bl = json(server, "/o/r/api-browser/blob/main/bin.dat").await?;
    assert_eq!(bl["binary"], true);
    assert!(bl.get("contents").is_none());
    let bl = json(server, "/o/r/api-browser/blob/main/big.txt").await?;
    assert_eq!(bl["too_large"], true);
    assert_eq!(bl["size"], 2 * 1024 * 1024 + 1);
    assert_eq!(get(server, "/o/r/api-browser/blob/main/nope.txt").await?.0, 404);

    // commits + pagination
    let cl = json(server, "/o/r/api-browser/commits?ref=main&path=&skip=0").await?;
    assert_eq!(cl["ref"], "main");
    assert_eq!(cl["sha"], head);
    let (_, _, hdrs) = get_h(
        server,
        &format!("/o/r/api-browser/commits?ref={head}&path=&skip=0"),
        &[],
    )
    .await?;
    assert!(hdr(&hdrs, "cache-control").contains("immutable"));
    let commits = cl["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 35);
    assert_eq!(cl["more"], true);
    assert_eq!(commits[0]["sha"], head);
    assert!(commits[0]["parents"].is_array());
    let c2 = json(server, "/o/r/api-browser/commits?ref=main&skip=35&n=50").await?;
    assert_eq!(c2["more"], false);
    let total = 35 + c2["commits"].as_array().unwrap().len();
    let expected: usize = git_in(src, &["rev-list", "--count", "main"])?
        .trim()
        .parse()?;
    assert_eq!(total, expected);
    let cl = json(server, "/o/r/api-browser/commits?ref=main&path=src/inner/x.txt").await?;
    let subjects: Vec<&str> = cl["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|subj| subj["subject"].as_str().unwrap())
        .collect();
    assert_eq!(subjects, vec!["second on main", "initial"]);
    let first = &cl["commits"][1];
    assert_eq!(first["body"], "body line");
    assert_eq!(first["parents"], serde_json::json!([]));
    assert!(first["author_date"].as_str().unwrap().contains('T'));
    assert_eq!(get(server, "/o/r/api-browser/commits?ref=nope").await?.0, 404);

    // commit detail: rename + merge (first-parent)
    let cmt = json(server, &format!("/o/r/api-browser/commit/{feature}")).await?;
    assert_eq!(cmt["commit"]["sha"], feature);
    let paths: Vec<&str> = cmt["stats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|srow| srow["path"].as_str().unwrap())
        .collect();
    assert!(
        paths.contains(&"src/app.rs"),
        "renamed file appears once with new path: {paths:?}"
    );
    assert!(!paths.contains(&"src/main.rs"));
    assert!(cmt["patch"].as_str().unwrap().contains("diff --git a/"));
    let mg = json(server, &format!("/o/r/api-browser/commit/{head}")).await?;
    // HEAD is a filler empty commit; find the merge commit instead.
    assert_eq!(mg["stats"], serde_json::json!([]));
    let merge = git_in(src, &["rev-parse", "main~40"])?.trim().to_string();
    let mg = json(server, &format!("/o/r/api-browser/commit/{merge}")).await?;
    assert_eq!(mg["commit"]["parents"].as_array().unwrap().len(), 2);
    assert!(
        !mg["stats"].as_array().unwrap().is_empty(),
        "merge diffed against first parent must have stats"
    );
    assert!(mg["patch"].as_str().unwrap().contains("diff --git"));
    assert!(!mg["patch"].as_str().unwrap().contains("diff --cc"));
    // short sha and 404
    let cmt = json(server, &format!("/o/r/api-browser/commit/{}", &feature[..10])).await?;
    assert_eq!(cmt["commit"]["sha"], feature);
    let (_, _, hdrs) = get_h(server, &format!("/o/r/api-browser/commit/{}", &feature[..10]), &[]).await?;
    assert_eq!(hdr(&hdrs, "etag"), format!("\"{feature}\""));
    let (_, _, hdrs) = get_h(server, &format!("/o/r/api-browser/commit/{feature}"), &[]).await?;
    assert!(hdr(&hdrs, "cache-control").contains("immutable"));
    let (st, _, ct) = get(server, "/o/r/api-browser/commit/deadbeef").await?;
    assert_eq!(st, 404);
    assert!(!ct.unwrap_or_default().contains("json"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn api_md_conformance() -> TestResult {
    let server = Server::start().await?;
    // Empty instance.
    assert_eq!(
        json(&server, "/services/api/owners").await?,
        serde_json::json!([])
    );
    assert_eq!(
        json(&server, "/services/api/owners/nobody").await?,
        serde_json::json!([])
    );

    server.put_repo("o", "r").await?;
    let src = fixture(&server)?;
    let head = git_in(&src, &["rev-parse", "HEAD"])?.trim().to_string();
    let feature = git_in(&src, &["rev-parse", "feature/x"])?
        .trim()
        .to_string();
    let v1_peeled = git_in(&src, &["rev-list", "-1", "v1.0"])?
        .trim()
        .to_string();
    conformance(&server, &src, &head, &feature, &v1_peeled).await?;

    // unknown repo
    assert_eq!(get(&server, "/o/nope/api-browser/refs").await?.0, 404);
    // page route -> index.html
    let (st, html, ct) = get(&server, "/o/r/tree/main/anything").await?;
    assert_eq!(st, 200);
    assert!(ct.unwrap_or_default().starts_with("text/html"));
    assert!(html.contains("<html"));
    // SPA collab pages serve index.html on a direct hit / refresh (#34).
    for path in [
        "/o/r/collab",
        "/o/r/collab/board",
        "/o/r/collab/guide",
        "/o/r/collab/thread/w1",
    ] {
        let (st, html, _) = get(&server, path).await?;
        assert_eq!(st, 200, "{path}");
        assert!(html.contains("<html"), "{path}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn empty_repo_refs() -> TestResult {
    let server = Server::start().await?;
    server.put_repo("o", "empty").await?;
    let refs = json(&server, "/o/empty/api-browser/refs").await?;
    assert!(refs["head"].is_null());
    let p = json(&server, "/o/empty/api-browser/refs/branches").await?;
    assert_eq!(p["refs"], serde_json::json!([]));
    assert_eq!(p["more"], false);
    assert_eq!(get(&server, "/o/empty/api-browser/resolve/").await?.0, 404);
    Ok(())
}

/// The same contract on an instance whose `cache.max_bytes` is too small for
/// the repo's packs: objects are read from the store by range (indexes local),
/// nothing is materialized, and long answers stream the SSE envelope.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_objects_conformance() -> TestResult {
    let big = Server::start().await?;
    big.put_repo("o", "r").await?;
    let src = fixture(&big)?;
    let head = git_in(&src, &["rev-parse", "HEAD"])?.trim().to_string();
    let feature = git_in(&src, &["rev-parse", "feature/x"])?
        .trim()
        .to_string();
    let v1_peeled = git_in(&src, &["rev-list", "-1", "v1.0"])?
        .trim()
        .to_string();

    let small = big
        .start_sibling_with(|cfg| {
            cfg.cache.max_bytes = bytesize::ByteSize::b(1);
        })
        .await?;

    // First object request with SSE accept: envelope with task/notice packets and a result.
    let resp = reqwest::Client::new()
        .get(format!("{}/o/r/api-browser/tree/{head}", small.base_url))
        .header("Accept", "application/json, text/event-stream")
        .send()
        .await?;
    assert_eq!(resp.status(), 200);
    assert!(
        hdr(resp.headers(), "content-type").starts_with("text/event-stream"),
        "first remote render streams"
    );
    let text = resp.text().await?;
    assert!(
        text.contains("event: notice\n"),
        "narrates what it does: {text}"
    );
    assert!(
        text.contains("event: task\n"),
        "remote-index task announced: {text}"
    );

    let result_line = text
        .split("\n\n")
        .find(|p| p.starts_with("event: result"))
        .expect("result packet");
    let body: Value =
        serde_json::from_str(result_line.trim_start_matches("event: result\ndata: "))?;
    assert_eq!(body["sha"], head);
    assert!(body["entries"].as_array().unwrap().len() >= 5);

    // A blob above the JSON lane's 2 MiB cap must still come back through the
    // byte channel on a *remote-serving* host (the object is faulted from the
    // pack set: `cache.max_bytes = 1` guarantees the remote reader). This used to
    // answer 404 — the read was skipped on the JSON cap while `?raw` allowed 32
    // MiB, which broke exactly the 2–32 MiB images/PDFs/audio the channel exists
    // for.
    let resp = reqwest::Client::new()
        .get(format!("{}/o/r/api-browser/blob/main/big.txt?raw", small.base_url))
        .send()
        .await?;
    assert_eq!(
        resp.status(),
        200,
        "remote raw must be bounded by the byte channel's own cap"
    );
    assert_eq!(resp.bytes().await?.len(), 2 * 1024 * 1024 + 1);

    // Second time: served from the immutable cache as plain JSON even with SSE accept.
    let resp = reqwest::Client::new()
        .get(format!("{}/o/r/api-browser/tree/{head}", small.base_url))
        .header("Accept", "application/json, text/event-stream")
        .send()
        .await?;
    assert!(hdr(resp.headers(), "content-type").starts_with("application/json"));
    assert!(hdr(resp.headers(), "cache-control").contains("immutable"));

    // Full contract, plain JSON.
    conformance(&small, &src, &head, &feature, &v1_peeled).await?;
    assert!(
        !small.registry_has_packs("o", "r").await,
        "small front must not materialize packs"
    );

    // Tasks are discoverable: the remote-index task ran here and finished ok.
    let t = json(&small, "/o/r/api-browser/tasks").await?;
    let recent = t["recent"].as_array().unwrap();
    let ri = recent
        .iter()
        .find(|r| r["kind"] == "remote-index")
        .expect("remote-index task");
    assert_eq!(ri["ok"], true);
    assert_eq!(t["running"].as_array().unwrap().len(), 0);
    // Attach to the finished task: replay + result.
    let (st, text, h) = get_h(
        &small,
        &format!("/o/r/api-browser/tasks/{}", ri["id"].as_str().unwrap()),
        &[("Accept", "text/event-stream")],
    )
    .await?;
    assert_eq!(st, 200);
    assert!(hdr(&h, "content-type").starts_with("text/event-stream"));
    assert!(text.contains("event: result\n"), "{text}");

    // Overview (WAL tab) renders without packs and says so.
    let o = json(&small, "/o/r/api-browser/overview").await?;
    assert_eq!(o["local"]["objects"], "remote");
    assert!(
        o["health"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i.as_str().unwrap().contains("exceeds"))
    );
    Ok(())
}

/// D15/D27: the repo-scoped API is `/{owner}/{repo}/api-browser/…` (and `…/api-browser/…`);
/// the pre-D15 `/services/api/{owner}/{repo}/…` shape is gone (no aliases —
/// AGENTS banner).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn legacy_api_prefix_is_gone() -> TestResult {
    let server = Server::start().await?;
    server.put_repo("o", "r").await?;
    let src = fixture(&server)?;
    let _ = git_in(&src, &["rev-parse", "HEAD"])?;
    for path in ["refs", "resolve/main", "tree/main", "tasks", "overview"] {
        let (sa, a, _) = get_h(&server, &format!("/o/r/api-browser/{path}"), &[]).await?;
        assert_eq!(sa, 200, "{path}: {a}");
        let (sb, _, _) = get_h(&server, &format!("/o/r/api-browser/{path}"), &[]).await?;
        assert_eq!(sb, 200, "{path} on the browser lane");
        let (sc, _, _) = get_h(&server, &format!("/services/api/o/r/{path}"), &[]).await?;
        assert_eq!(sc, 404, "{path}: /services/api/o/r must be gone");
    }
    Ok(())
}

/// Pushes are `/<area>/<repository>.git` only — no `.git` is a pkt-line ERR.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_requires_area_repository_git() -> TestResult {
    let server = Server::start().await?;
    server.put_repo("area", "repository").await?;
    let (st, body, _) = get_h(
        &server,
        "/area/repository/info/refs?service=git-receive-pack",
        &[],
    )
    .await?;
    assert_eq!(st, 200, "{body}");
    assert!(
        body.contains("<area>/<repository>.git"),
        "refusal must name the required URL shape: {body:?}"
    );
    let (ok, ad, _) = get_h(
        &server,
        "/area/repository.git/info/refs?service=git-receive-pack",
        &[],
    )
    .await?;
    assert_eq!(ok, 200, "{ad}");
    assert!(!ad.contains("push URL must be"), "{ad:?}");
    Ok(())
}

/// A browser on localhost is sent to walgit.localhost (same port). Git is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_localhost_redirects_to_walgit_localhost() -> TestResult {
    let server = Server::start().await?;
    let url = format!("{}/", server.base_url);
    let resp = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .get(&url)
        .header("Accept", "text/html")
        .send()
        .await?;
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::FOUND,
        "{}",
        resp.status()
    );
    let loc = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        loc.contains("walgit.localhost"),
        "browser should be sent to walgit.localhost, got {loc}"
    );
    let git = reqwest::Client::new()
        .get(format!(
            "{}/area/repository.git/info/refs?service=git-upload-pack",
            server.base_url
        ))
        .header("User-Agent", "git/2.46.0")
        .send()
        .await?;
    assert_ne!(git.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn merge_base_unrelated_histories() -> TestResult {
    let server = Server::start().await?;
    server.put_repo("o", "r2").await?;
    let dir = tempfile::tempdir()?.keep();
    git_in(&dir, &["init", "-q", "-b", "main"])?;
    git_in(&dir, &["config", "user.email", "t@t"])?;
    git_in(&dir, &["config", "user.name", "Tester"])?;
    std::fs::write(dir.join("a.txt"), "a\n")?;
    git_in(&dir, &["add", "."])?;
    git_in(&dir, &["commit", "-q", "-m", "a"])?;
    git_in(&dir, &["checkout", "-q", "--orphan", "other"])?;
    std::fs::write(dir.join("b.txt"), "b\n")?;
    git_in(&dir, &["add", "."])?;
    git_in(&dir, &["commit", "-q", "-m", "b"])?;
    git_in(
        &dir,
        &["push", "-q", "--mirror", &server.repo_url("o", "r2")],
    )?;
    let mb = json(&server, "/o/r2/api-browser/merge-base?from=main&to=other").await?;
    assert_eq!(mb["merge_base"], Value::Null, "unrelated histories -> null");
    Ok(())
}

/// `remote_blame_rename_boundary_over_tree_budget_is_503` shrinks
/// `WALGIT_TEST_BLAME_TREE_BUDGET` through the process-global env, and
/// `remote_blame_follows_exact_renames`'s concurrent request reads that same
/// knob; a rename-tree fault landing inside the knob's window would spuriously
/// 503. Serialize the two on this lock: the knob test holds it from
/// `set_var` to `remove_var`, the rename test for its whole run.
///
/// The guard is deliberately held across awaits — this is a test-serialization
/// barrier, not a resource lock, so `clippy::await_holding_lock` is allowed on
/// the two tests below.
static BLAME_ENV_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Remote blame follows renames (issue #13): git blame's rename detection
/// reads the old path's tree in the parent, so the walk faults the boundary
/// parent's whole tree skeleton and continues along the exact content
/// predecessor. Local and remote must then agree byte-for-byte.
#[allow(clippy::await_holding_lock)] // serialization barrier, see BLAME_ENV_LOCK
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_blame_follows_exact_renames() -> TestResult {
    // Held across every await so the sibling knob test cannot interleave.
    let _env_lock = BLAME_ENV_LOCK.lock();
    let big = Server::start().await?;
    big.put_repo("o", "r").await?;
    fixture(&big)?;
    let small = big
        .start_sibling_with(|cfg| {
            cfg.cache.max_bytes = bytesize::ByteSize::b(1);
        })
        .await?;
    // Local blame follows the rename (src/main.rs -> src/app.rs) and works.
    let b = json(&big, "/o/r/api-browser/blame/main/src/app.rs").await?;
    assert_eq!(b["path"], "src/app.rs");
    assert!(
        !b["blame"].as_array().unwrap().is_empty(),
        "local blame works"
    );
    // Remote follows the same rename and answers identically.
    let rb = json(&small, "/o/r/api-browser/blame/main/src/app.rs").await?;
    assert_eq!(rb, b, "remote blame matches local through the rename");
    Ok(())
}

/// A rename boundary whose parent tree exceeds the skeleton budget is a
/// defined 503, not a 404 or a wrong answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
// The knob is environment-read at request time (the WALGIT_TEST_* pattern),
// and `std::env::set_var` is unsafe in this edition; contained to this test.
#[allow(unsafe_code)]
#[allow(clippy::await_holding_lock)] // serialization barrier, see BLAME_ENV_LOCK
async fn remote_blame_rename_boundary_over_tree_budget_is_503() -> TestResult {
    // Held from before `set_var` until after `remove_var` so the sibling
    // rename-following test never reads the shrunk knob mid-request.
    let _env_lock = BLAME_ENV_LOCK.lock();
    let big = Server::start().await?;
    big.put_repo("o", "r").await?;
    fixture(&big)?;
    let small = big
        .start_sibling_with(|cfg| {
            cfg.cache.max_bytes = bytesize::ByteSize::b(1);
        })
        .await?;
    // SAFETY: the knob's only readers in this process are the two blame tests,
    // serialized on BLAME_ENV_LOCK; other env access is the WALGIT_TEST_* norm.
    unsafe { std::env::set_var("WALGIT_TEST_BLAME_TREE_BUDGET", "1") };
    let (st, body, _) = get(&small, "/o/r/api-browser/blame/main/src/app.rs").await?;
    // SAFETY: restoring under the same lock, before the guard drops.
    unsafe { std::env::remove_var("WALGIT_TEST_BLAME_TREE_BUDGET") };
    assert_eq!(
        st, 503,
        "boundary tree over budget must be 503, got: {body}"
    );
    assert!(
        body.contains("rename boundary"),
        "503 names the boundary: {body}"
    );
    Ok(())
}

/// Regression (PR #9 review C1): the remote merge-base walk must not busy-spin
/// when one frontier exhausts before the other. Two unrelated roots on a
/// 1-byte-cache sibling must answer `null`, not hang.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_merge_base_unrelated_histories_is_null() -> TestResult {
    let big = Server::start().await?;
    big.put_repo("o", "r").await?;
    let dir = tempfile::tempdir()?.keep();
    git_in(&dir, &["init", "-q", "-b", "main"])?;
    git_in(&dir, &["config", "user.email", "t@t"])?;
    git_in(&dir, &["config", "user.name", "Tester"])?;
    std::fs::write(dir.join("a.txt"), "a\n")?;
    git_in(&dir, &["add", "."])?;
    git_in(&dir, &["commit", "-q", "-m", "a"])?;
    git_in(&dir, &["checkout", "-q", "--orphan", "other"])?;
    std::fs::write(dir.join("b.txt"), "b\n")?;
    git_in(&dir, &["add", "."])?;
    git_in(&dir, &["commit", "-q", "-m", "b"])?;
    git_in(&dir, &["push", "-q", "--mirror", &big.repo_url("o", "r")])?;
    let small = big
        .start_sibling_with(|cfg| {
            cfg.cache.max_bytes = bytesize::ByteSize::b(1);
        })
        .await?;
    let mb = json(&small, "/o/r/api-browser/merge-base?from=main&to=other").await?;
    assert_eq!(mb["merge_base"], Value::Null, "remote unrelated -> null");
    Ok(())
}

/// Regression (PR #9 review C1): a feature forked from DEEP main — the walk
/// must meet at the branch point even though one side's frontier empties
/// first, and the remote answer must equal local git's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_merge_base_deep_fork() -> TestResult {
    let big = Server::start().await?;
    big.put_repo("o", "r").await?;
    let dir = tempfile::tempdir()?.keep();
    git_in(&dir, &["init", "-q", "-b", "main"])?;
    git_in(&dir, &["config", "user.email", "t@t"])?;
    git_in(&dir, &["config", "user.name", "Tester"])?;
    std::fs::write(dir.join("a.txt"), "a\n")?;
    git_in(&dir, &["add", "."])?;
    git_in(&dir, &["commit", "-q", "-m", "c1"])?;
    for i in 2..=10 {
        git_in(
            &dir,
            &["commit", "-q", "--allow-empty", "-m", &format!("m{i}")],
        )?;
    }
    // Feature forks from main~2 (deep in main's history) and adds two commits.
    git_in(&dir, &["checkout", "-q", "-b", "feature", "HEAD~2"])?;
    git_in(&dir, &["commit", "-q", "--allow-empty", "-m", "f1"])?;
    git_in(&dir, &["commit", "-q", "--allow-empty", "-m", "f2"])?;
    git_in(&dir, &["checkout", "-q", "main"])?;
    let expected = git_in(&dir, &["merge-base", "main", "feature"])?
        .trim()
        .to_string();
    git_in(&dir, &["push", "-q", "--mirror", &big.repo_url("o", "r")])?;
    let small = big
        .start_sibling_with(|cfg| {
            cfg.cache.max_bytes = bytesize::ByteSize::b(1);
        })
        .await?;
    let mb = json(&small, "/o/r/api-browser/merge-base?from=main&to=feature").await?;
    assert_eq!(
        mb["merge_base"], expected,
        "remote deep fork base matches git"
    );
    Ok(())
}

/// §1.3 / #93: an anonymous (credential-less) call to an admin surface
/// (settings, policy) is a challenge — 401, Bearer-only (web lane) — not a
/// 403 the client cannot act on; an authenticated non-admin identity keeps
/// its real 403 (a retry cannot help).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn admin_surfaces_challenge_anonymous_and_forbid_non_admin() -> TestResult {
    let server = Server::start_with_tweak(|c| {
        c.server.auth.mode = walgit_config::AuthMode::Token;
        c.server.auth.anonymous_read = false;
        c.server.auth.tokens = vec![
            walgit_config::StaticToken {
                principal: "adm@example.com".into(),
                token: "adm".into(),
                token_env: None,
                write: true,
                admin: true,
            },
            walgit_config::StaticToken {
                principal: "dev@example.com".into(),
                token: "dev".into(),
                token_env: None,
                write: true,
                admin: false,
            },
        ];
    })
    .await?;
    let client = reqwest::Client::new();
    let resp = client
        .put(format!("{}/t/adm", server.base_url))
        .bearer_auth("adm")
        .send()
        .await?;
    assert!(
        resp.status().is_success() || resp.status() == reqwest::StatusCode::CONFLICT,
        "create repo: {}",
        resp.status()
    );
    let policy_body = r#"{"version":1,"groups":[],"rules":[]}"#;

    // Anonymous (no credential) on both admin surfaces: 401, Bearer-only.
    for (url, body) in [
        (
            format!("{}/t/adm/api-browser/settings?message=x", server.base_url),
            "[bundles]\n".to_string(),
        ),
        (
            format!("{}/t/adm/api-browser/policy", server.base_url),
            policy_body.to_string(),
        ),
    ] {
        let resp = client.put(&url).body(body).send().await?;
        assert_eq!(resp.status(), 401, "{url}: {}", resp.status());
        let www = resp
            .headers()
            .get("www-authenticate")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        assert!(
            www.starts_with("bearer") && !www.contains("basic"),
            "{url}: admin surface challenges Bearer-only, got {www}"
        );
    }

    // Authenticated non-admin: a real 403 on both.
    for url in [
        format!("{}/t/adm/api-browser/settings?message=x", server.base_url),
        format!("{}/t/adm/api-browser/policy", server.base_url),
    ] {
        let resp = client
            .put(&url)
            .bearer_auth("dev")
            .body("[bundles]\n")
            .send()
            .await?;
        assert_eq!(resp.status(), 403, "{url}: {}", resp.status());
    }

    // Admin: through.
    let resp = client
        .put(format!("{}/t/adm/api-browser/settings?message=x", server.base_url))
        .bearer_auth("adm")
        .body("[bundles]\n")
        .send()
        .await?;
    assert_eq!(resp.status(), 200, "{}", resp.text().await?);
    let resp = client
        .put(format!("{}/t/adm/api-browser/policy", server.base_url))
        .bearer_auth("adm")
        .body(policy_body)
        .send()
        .await?;
    assert!(
        resp.status() == 200 || resp.status() == 204,
        "{}",
        resp.status()
    );
    Ok(())
}

/// D68: the repository JSON API is not a public HTTP lane any more.
///
/// The bundled UI and the SDK use `/{owner}/{repo}/api-browser`; agents read
/// repository data with plain git (D72). `/{owner}/{repo}/api` is not a route,
/// so a caller that never moved gets a plain 404 instead of a second contract
/// that slowly drifts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_repository_api_lane_is_not_served() -> TestResult {
    let server = Server::start().await?;

    // A repository that certainly exists, created through the form that stays.
    let created = reqwest::Client::new()
        .put(format!("{}/t/lane", server.base_url))
        .send()
        .await?;
    assert_eq!(created.status(), 201, "create /t/lane");

    for gone in [
        "/t/lane/api",
        "/t/lane/api/",
        "/t/lane/api/refs",
        "/t/lane/api/collab/board",
        "/t/lane.git/api/refs",
    ] {
        let (status, _, _) = get(&server, gone).await?;
        assert_eq!(status, 404, "`{gone}` must not be served");
    }

    for live in ["/t/lane/api-browser", "/t/lane/api-browser/refs"] {
        let (status, text, _) = get(&server, live).await?;
        assert_eq!(status, 200, "`{live}` answers: {text}");
    }
    // The non-repo lanes are unaffected: discovery, and the page route that
    // documents the API (`/api` with no repository prefix) is the SPA shell.
    let (status, _, _) = get(&server, "/api/v1/me").await?;
    assert_eq!(status, 200, "/api/v1 stays");

    Ok(())
}

/// D72: this host serves no MCP endpoint any more. Every method a pre-D72
/// client might send is a plain 404, CORS does not treat the path as an API
/// surface, and the discovery index does not advertise one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_removed_host_mcp_endpoint_is_gone() -> TestResult {
    let server = Server::start_with_tweak(|cfg| {
        cfg.server.cors_origins = vec!["https://app.example".into()];
    })
    .await?;
    // The one deliberate literal: this is the removed path the tombstone
    // answers (D72); the test sends exactly what a pre-D72 client sends.
    let removed = "/mcp";

    for method in [
        reqwest::Method::GET,
        reqwest::Method::POST,
        reqwest::Method::DELETE,
    ] {
        let resp = reqwest::Client::new()
            .request(method.clone(), format!("{}{removed}", server.base_url))
            .header("Origin", "https://app.example")
            .header("Accept", "application/json, text/event-stream")
            .send()
            .await?;
        assert_eq!(resp.status(), 404, "{method} {removed} must be gone");
        assert_eq!(
            hdr(resp.headers(), "access-control-allow-origin"),
            "",
            "{method} {removed} must not be a CORS surface"
        );
    }

    // The preflight is not answered as CORS either.
    let preflight = reqwest::Client::new()
        .request(
            reqwest::Method::OPTIONS,
            format!("{}{removed}", server.base_url),
        )
        .header("Origin", "https://app.example")
        .header("Access-Control-Request-Method", "POST")
        .send()
        .await?;
    assert_eq!(
        hdr(preflight.headers(), "access-control-allow-origin"),
        "",
        "a preflight for {removed} must not be allowed"
    );

    // The API index used to carry a row pointing agents at the endpoint.
    let (_, disco, _) = get(&server, "/api/v1").await?;
    assert!(
        !disco.to_ascii_lowercase().contains("mcp"),
        "discovery must not advertise an MCP surface: {disco}"
    );
    Ok(())
}

/// A manifest read that fails as `Retryable` (the shape a transport error,
/// timeout, upstream 5xx or throttle takes).
fn manifest_outage() -> FaultPlan {
    FaultPlan {
        p_err_before: 1.0,
        only_keys: Some(vec!["manifest".into()]),
        ..Default::default()
    }
}

/// cc-ai-store-503: the `api-browser` read lane must classify a retryable
/// manifest failure as `503 + Retry-After: 15`, like the git lane. The cold
/// instance exercises `registry.open` (the path that used to become a 500).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_api_browser_read_classifies_a_manifest_outage() -> TestResult {
    let mem = MemoryStore::shared();
    let (seed, _) = Server::start_with_link(mem.clone(), |_| {}).await?;
    seed.put_repo("t", "outage").await?;
    push_repo(&seed, "t", "outage", 1)?;

    let (cold, cold_link) = Server::start_with_link(mem, |_| {}).await?;
    cold_link.set(manifest_outage());

    let resp = reqwest::Client::new()
        .get(format!(
            "{}/t/outage/api-browser/refs?kind=branches",
            cold.base_url
        ))
        .send()
        .await?;
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        "api-browser read"
    );
    assert_eq!(
        resp.headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("15")
    );
    Ok(())
}

/// A policy read can fail on `policy.json` alone (the repo handle is warm and
/// the manifest read succeeds): `policy::store_err` must classify it as 503,
/// which the `policy` HTTP handler answers (cc-ai-store-503 review finding 1).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_policy_read_classifies_a_policy_store_outage() -> TestResult {
    let (server, link) = Server::start_with_link(MemoryStore::shared(), |_| {}).await?;
    server.put_repo("t", "pol").await?;
    push_repo(&server, "t", "pol", 1)?;
    link.set(FaultPlan {
        p_err_before: 1.0,
        only_keys: Some(vec!["policy.json".into()]),
        ..Default::default()
    });

    let resp = reqwest::Client::new()
        .get(format!("{}/t/pol/api-browser/policy", server.base_url))
        .send()
        .await?;
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        "policy read"
    );
    assert_eq!(
        resp.headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("15")
    );
    Ok(())
}

/// Task records and their SSE stream are client-visible: a store error that
/// quotes a presigned URL must reach both with the query string (and fragment)
/// redacted, keeping scheme+host+path (cc-ai-err-redact follow-up).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_task_redacts_signed_urls_on_the_record_and_sse() -> TestResult {
    const SIGNED: &str = "https://bucket.example/repos/t/redact/bundles/list.pb?X-Amz-Signature=deadbeef&x-id=GetObject";
    let server = Server::start().await?;
    let clean = |text: &str| {
        assert!(!text.contains("X-Amz-"), "signed parameter leaked: {text}");
        assert!(!text.contains("x-id="), "signed parameter leaked: {text}");
        assert!(
            text.contains("https://bucket.example/repos/t/redact/bundles/list.pb"),
            "scheme+host+path must survive: {text}"
        );
    };

    let tasks = server.state.registry.tasks();
    let walgit_wal::tasks::Begin::Started(handle) =
        tasks.begin("t/redact", "fsck", std::collections::HashMap::new(), None)
    else {
        anyhow::bail!("a fresh task kind must start");
    };
    let id = handle.id();
    handle.notice(format!("download failed: {SIGNED}"));
    let _ = handle.finish_err(503, format!("store failed: {SIGNED}"));

    // The JSON task list carries the record (summary + log tail).
    let (status, text, _) = get(&server, "/t/redact/api-browser/tasks").await?;
    anyhow::ensure!(status.is_success(), "task list: {status} {text}");
    clean(&text);

    // The SSE stream replays the notice and sends the terminal error packet.
    let (status, text, _) = get_h(
        &server,
        &format!("/t/redact/api-browser/tasks/{id}"),
        &[("Accept", "text/event-stream")],
    )
    .await?;
    anyhow::ensure!(status.is_success(), "task SSE: {status} {text}");
    anyhow::ensure!(
        text.contains("event: error"),
        "the terminal packet must be the error: {text}"
    );
    clean(&text);
    Ok(())
}

/// cc-ai-store-503 follow-up: rendering the bundle list is a store read
/// underneath (`ops::read_list`), so a retryable failure there must be the same
/// `503 + Retry-After: 15` class as every other lane — the old private helper
/// turned it into a bare 500. The fault is a truncated `get` body: the `head`
/// probe that decides the list version still succeeds, so the failing call is
/// exactly the render's `read_list`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bundle_list_render_classifies_a_store_outage() -> TestResult {
    let (server, link) = Server::start_with_link(MemoryStore::shared(), |_| {}).await?;
    server.put_repo("t", "bundles").await?;
    push_repo(&server, "t", "bundles", 1)?;
    server.build_bundle("t", "bundles", "weekly").await?;

    link.set(FaultPlan {
        p_truncate: 1.0,
        only_keys: Some(vec!["bundles/list.pb".into()]),
        ..Default::default()
    });

    let resp = reqwest::Client::new()
        .get(format!("{}/t/bundles.git/bundles/list", server.base_url))
        .send()
        .await?;
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        "bundle list read"
    );
    assert_eq!(
        resp.headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("15")
    );
    Ok(())
}

/// The effective-settings handler syncs the manifest before answering; a
/// retryable manifest failure must stay the same 503 class (cc-ai-store-503
/// review findings 1 and 2).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settings_read_classifies_a_manifest_outage() -> TestResult {
    let mem = MemoryStore::shared();
    let (seed, _) = Server::start_with_link(mem.clone(), |_| {}).await?;
    seed.put_repo("t", "settings-outage").await?;
    push_repo(&seed, "t", "settings-outage", 1)?;

    let (cold, cold_link) = Server::start_with_link(mem, |_| {}).await?;
    cold_link.set(manifest_outage());

    let resp = reqwest::Client::new()
        .get(format!(
            "{}/t/settings-outage/api-browser/settings/effective",
            cold.base_url
        ))
        .send()
        .await?;
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        "settings read"
    );
    assert_eq!(
        resp.headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("15")
    );
    Ok(())
}
