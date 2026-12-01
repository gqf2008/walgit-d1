//! `wg auth` — self-service token registration (docs/REGISTRATION.md).
//!
//! `register` is the one-command bootstrap: mint a `wgr_` token at the host's
//! open `POST /_auth/register`, store it where git and wg both read it (the
//! per-host token file the installer's credential helper already uses), wire
//! that helper into git, and optionally register this checkout's ed25519
//! principal key. Re-running is idempotent: a stored token that the host still
//! accepts is reused instead of minting another.
//!
//! `status` reads the stored token; `list`, `revoke` and `cleanup` are the
//! **admin-only** maintenance surface (the server enforces admin; the CLI only
//! gives a convenient shape).

const std = @import("std");
const args = @import("args.zig");
const entry_mod = @import("d1/entry.zig");
const gitx = @import("gitx.zig");
const httpc = @import("httpc.zig");
const identity = @import("identity.zig");
const jsonio = @import("jsonio.zig");
const util = @import("util.zig");

const Io = std.Io;
const Ctx = @import("cmd_collab.zig").Ctx;
const Value = std.json.Value;

pub fn run(c: *Ctx, action: []const u8, p: *args.Parsed) !u8 {
    if (std.mem.eql(u8, action, "register")) return register(c, p);
    if (std.mem.eql(u8, action, "status")) return status(c, p);
    if (std.mem.eql(u8, action, "list")) return admin_list(c, p);
    if (std.mem.eql(u8, action, "revoke")) return admin_revoke(c, p);
    if (std.mem.eql(u8, action, "cleanup")) return admin_cleanup(c, p);
    std.debug.print(
        "wg: unknown auth action \"{s}\" (register|status|list|revoke|cleanup)\n",
        .{action},
    );
    return error.UnknownAction;
}

// ---- register ----------------------------------------------------------------------

fn register(c: *Ctx, p: *args.Parsed) !u8 {
    const base = try host_root(c, try p.required("url"));
    const invite = p.opt("invite-code") orelse trimmed_env(c, "WALGIT_INVITE_CODE");
    const namespace = p.opt("namespace");
    const force = p.boolean("force");

    // Idempotency: a stored token the host still accepts is the result this
    // command would produce; re-running must not mint a second credential.
    if (!force) {
        if (try read_token(c, base)) |stored| {
            if (try me_check(c, base, stored, p)) |who| {
                const same_scope = if (namespace) |want|
                    std.mem.eql(u8, who_namespace(who) orelse who_principal(who) orelse "", want)
                else
                    true;
                if (same_scope) {
                    try ensure_git(c, base);
                    if (who_principal(who)) |principal| {
                        maybe_register_key(c, base, stored, principal, p) catch |e| {
                            std.debug.print("wg: auth register: token is valid; registering the ed25519 key failed: {t}\n", .{e});
                        };
                        c.stdout_line(try std.fmt.allocPrint(
                            c.alloc,
                            "already registered as {s} (token at {s}); nothing to do",
                            .{ principal, try token_path(c, base) },
                        ));
                    }
                    return 0;
                }
            }
        }
    }

    var obj: std.json.ObjectMap = .{};
    if (invite) |v| jsonio.obj_put(&obj, c.alloc, "invite_code", .{ .string = v });
    if (namespace) |v| jsonio.obj_put(&obj, c.alloc, "namespace", .{ .string = v });
    const payload = jsonio.to_string(c.alloc, .{ .object = obj });

    const url = try std.fmt.allocPrint(c.alloc, "{s}/_auth/register", .{base});
    var headers: util.List(std.http.Header) = .init(c.alloc);
    defer headers.deinit();
    try headers.append(.{ .name = "accept", .value = "application/json" });
    const resp = try httpc.request_opts(c.alloc, c.io, .POST, url, payload, headers.items, try http_opts(c, p));
    if (resp.status != 201 and resp.status != 200) {
        fail_status("register", url, resp);
        if (resp.status == 429) std.debug.print("wg: registration rate limit reached; retry later\n", .{});
        return error.HttpFailed;
    }
    const v = std.json.parseFromSliceLeaky(Value, c.alloc, resp.body, .{}) catch return error.BadResponse;
    const token = json_str(v, "token") orelse return error.BadResponse;
    const principal = json_str(v, "principal") orelse return error.BadResponse;
    const ns = json_str(v, "namespace") orelse principal;
    const expires = json_u64(v, "expires_at");

    try write_token(c, base, token);
    try ensure_git(c, base);
    maybe_register_key(c, base, token, principal, p) catch |e| {
        std.debug.print("wg: auth register: token issued; registering the ed25519 key failed: {t}\n", .{e});
    };

    c.stdout_line(try std.fmt.allocPrint(
        c.alloc,
        "registered {s} (namespace {s}, expires {d})",
        .{ principal, ns, expires },
    ));
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "token stored at {s}", .{try token_path(c, base)}));
    c.stdout_line(try std.fmt.allocPrint(
        c.alloc,
        "push: git push {s}/{s}/<repo>.git",
        .{ base, ns },
    ));
    return 0;
}

fn status(c: *Ctx, p: *args.Parsed) !u8 {
    const base = try host_root(c, try p.required("url"));
    const token = (try read_token(c, base)) orelse {
        std.debug.print("wg: no stored token at {s}; run `wg auth register --url {s}`\n", .{ try token_path(c, base), base });
        return error.NoToken;
    };
    const url = try std.fmt.allocPrint(c.alloc, "{s}/api/v1/me", .{base});
    var headers: util.List(std.http.Header) = .init(c.alloc);
    defer headers.deinit();
    try headers.append(.{ .name = "accept", .value = "application/json" });
    try headers.append(.{ .name = "authorization", .value = try std.fmt.allocPrint(c.alloc, "Bearer {s}", .{token}) });
    const resp = try httpc.request_opts(c.alloc, c.io, .GET, url, null, headers.items, try http_opts(c, p));
    if (resp.status / 100 != 2) {
        fail_status("status", url, resp);
        return error.HttpFailed;
    }
    c.stdout(resp.body);
    if (resp.body.len == 0 or resp.body[resp.body.len - 1] != '\n') c.stdout("\n");
    return 0;
}

// ---- admin-only maintenance --------------------------------------------------------

fn admin_list(c: *Ctx, p: *args.Parsed) !u8 {
    const base = try host_root(c, try p.required("url"));
    const token = try admin_token(c, p);
    return simple_http(c, p, base, token, .GET, "/api/v1/registration/tokens", null);
}

fn admin_revoke(c: *Ctx, p: *args.Parsed) !u8 {
    const base = try host_root(c, try p.required("url"));
    const token = try admin_token(c, p);
    const id = try p.required("id");
    const path = try std.fmt.allocPrint(c.alloc, "/api/v1/registration/tokens/{s}", .{id});
    return simple_http(c, p, base, token, .DELETE, path, null);
}

fn admin_cleanup(c: *Ctx, p: *args.Parsed) !u8 {
    const base = try host_root(c, try p.required("url"));
    const token = try admin_token(c, p);
    return simple_http(c, p, base, token, .POST, "/api/v1/registration/cleanup", "{}");
}

fn simple_http(
    c: *Ctx,
    p: *args.Parsed,
    base: []const u8,
    token: []const u8,
    method: httpc.Method,
    path: []const u8,
    payload: ?[]const u8,
) !u8 {
    const url = try std.fmt.allocPrint(c.alloc, "{s}{s}", .{ base, path });
    var headers: util.List(std.http.Header) = .init(c.alloc);
    defer headers.deinit();
    try headers.append(.{ .name = "accept", .value = "application/json" });
    try headers.append(.{ .name = "authorization", .value = try std.fmt.allocPrint(c.alloc, "Bearer {s}", .{token}) });
    const resp = try httpc.request_opts(c.alloc, c.io, method, url, payload, headers.items, try http_opts(c, p));
    if (resp.status / 100 != 2) {
        fail_status(path, url, resp);
        return error.HttpFailed;
    }
    if (resp.body.len > 0) {
        c.stdout(resp.body);
        if (resp.body[resp.body.len - 1] != '\n') c.stdout("\n");
    }
    return 0;
}

fn admin_token(c: *Ctx, p: *args.Parsed) ![]const u8 {
    return c.token_opt(p.opt("token")) orelse {
        std.debug.print(
            "wg: auth: this is an admin-only command; pass --token or set WALGIT_TOKEN to an admin principal's credential (a self-service token is not admin)\n",
            .{},
        );
        return error.NoToken;
    };
}

// ---- identity key registration -----------------------------------------------------

fn maybe_register_key(c: *Ctx, base: []const u8, token: []const u8, principal: []const u8, p: *args.Parsed) !void {
    const repo = p.opt("repo");
    const key_flag = p.opt("key");
    if (repo == null and key_flag == null) return;

    var key: ?identity.SigningKey = null;
    if (key_flag) |path| {
        key = identity.read_signing_key(c.alloc, c.io, path) catch {
            std.debug.print("wg: auth register: --key {s}: cannot read a 32-byte hex seed\n", .{path});
            return;
        };
    } else if (repo) |r| {
        key = identity_for(c, r, principal) catch |e| {
            std.debug.print("wg: auth register: token is valid, but the checkout identity could not be prepared: {t}\n", .{e});
            return;
        };
    }
    const k = key orelse return;
    const public_key = entry_mod.public_key_b64(c.alloc, k);
    const url = try std.fmt.allocPrint(c.alloc, "{s}/api/v1/principals/{s}", .{ base, principal });
    var obj: std.json.ObjectMap = .{};
    jsonio.obj_put(&obj, c.alloc, "public_key", .{ .string = public_key });
    const payload = jsonio.to_string(c.alloc, .{ .object = obj });
    var headers: util.List(std.http.Header) = .init(c.alloc);
    defer headers.deinit();
    try headers.append(.{ .name = "authorization", .value = try std.fmt.allocPrint(c.alloc, "Bearer {s}", .{token}) });
    const resp = try httpc.request_opts(c.alloc, c.io, .PUT, url, payload, headers.items, try http_opts(c, p));
    if (resp.status / 100 != 2) {
        std.debug.print(
            "wg: auth register: token issued, but registering the ed25519 key for {s} failed: PUT {s} -> {d}: {s}\n",
            .{ principal, url, resp.status, resp.body },
        );
        return;
    }
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "principal key registered for {s}", .{principal}));
}

/// Use the checkout's existing identity when it names `principal`, otherwise
/// generate `<git-dir>/walgit/keys/<principal>.ed25519` and bind it. An
/// identity bound to a *different* principal is left untouched (silently
/// signing as the wrong principal is worse than skipping).
fn identity_for(c: *Ctx, repo: []const u8, principal: []const u8) !?identity.SigningKey {
    const dir = try identity.project_identity_dir(c.alloc, c.io, repo);
    const id_path = std.fs.path.join(c.alloc, &.{ dir, "identity" }) catch return error.OutOfMemory;
    const id_exists = (std.Io.Dir.cwd().access(c.io, id_path, .{}) catch error.FileNotFound) != error.FileNotFound;
    if (id_exists) {
        const id = identity.read_identity_at(c.alloc, c.io, dir) catch null;
        if (id) |bound| {
            if (!std.mem.eql(u8, bound.principal, principal)) {
                std.debug.print(
                    "wg: auth register: this checkout is bound to principal \"{s}\", not the registered namespace \"{s}\"; leaving its key alone (use --key to supply one explicitly)\n",
                    .{ bound.principal, principal },
                );
                return null;
            }
            const path = try identity.resolve_key_path(c.alloc, dir, principal, bound.key);
            if ((std.Io.Dir.cwd().access(c.io, path, .{}) catch error.FileNotFound) == error.FileNotFound) {
                return try generate_identity(c, dir, principal, path);
            }
            return identity.read_signing_key(c.alloc, c.io, path) catch null;
        }
    }
    const path = try identity.resolve_key_path(c.alloc, dir, principal, null);
    return try generate_identity(c, dir, principal, path);
}

fn generate_identity(c: *Ctx, dir: []const u8, principal: []const u8, key_path: []const u8) !identity.SigningKey {
    var seed: [32]u8 = undefined;
    c.io.random(&seed);
    const key = identity.SigningKey.generateDeterministic(seed) catch return error.BadSeed;
    const hex = util.to_hex(c.alloc, &seed);
    try identity.write_private_file(c.alloc, c.io, key_path, hex);
    const id_json = try std.fmt.allocPrint(
        c.alloc,
        "{{\"key\":\"{s}\",\"principal\":\"{s}\"}}\n",
        .{ key_path, principal },
    );
    const id_path = try std.fs.path.join(c.alloc, &.{ dir, "identity" });
    try identity.write_private_file(c.alloc, c.io, id_path, id_json);
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "generated ed25519 identity for {s} at {s}", .{ principal, key_path }));
    return key;
}

// ---- credential storage (what the installer's helper reads) -------------------------

fn host_root(c: *Ctx, url: []const u8) ![]u8 {
    const t = std.mem.trimEnd(u8, url, "/");
    const scheme_end = std.mem.indexOf(u8, t, "://") orelse return error.BadUrl;
    const host_start = scheme_end + 3;
    const host_end = std.mem.indexOfScalarPos(u8, t, host_start, '/') orelse t.len;
    return c.alloc.dupe(u8, t[0..host_end]) catch error.OutOfMemory;
}

fn host_of(base: []const u8) []const u8 {
    const scheme_end = (std.mem.indexOf(u8, base, "://") orelse 0) + 3;
    return base[scheme_end..];
}

fn slug(alloc: std.mem.Allocator, host: []const u8) []u8 {
    const out = alloc.alloc(u8, host.len) catch @panic("oom");
    for (host, 0..) |ch, i| {
        out[i] = if (std.ascii.isAlphanumeric(ch)) ch else '-';
    }
    return out;
}

/// `<config>/git/<slug>-token`, the file `install.sh`'s helper reads.
fn token_path(c: *Ctx, base: []const u8) ![]u8 {
    const dir = try git_config_dir(c);
    const name = try std.fmt.allocPrint(c.alloc, "{s}-token", .{slug(c.alloc, host_of(base))});
    return std.fs.path.join(c.alloc, &.{ dir, name });
}

fn git_config_dir(c: *Ctx) ![]u8 {
    return std.fs.path.join(c.alloc, &.{ try config_home(c), "git" });
}

fn config_home(c: *Ctx) ![]const u8 {
    if (c.env.get("XDG_CONFIG_HOME")) |v| {
        const t = std.mem.trim(u8, v, " \t");
        if (t.len > 0) return t;
    }
    // The installer's helper uses ${XDG_CONFIG_HOME:-$HOME/.config}; match it
    // exactly so both find the same token file.
    if (c.env.get("HOME")) |v| return std.fs.path.join(c.alloc, &.{ v, ".config" });
    if (c.env.get("USERPROFILE")) |v| return std.fs.path.join(c.alloc, &.{ v, ".config" });
    return error.NoHome;
}

fn read_token(c: *Ctx, base: []const u8) !?[]const u8 {
    const path = try token_path(c, base);
    var d = std.Io.Dir.cwd();
    const raw = d.readFileAlloc(c.io, path, c.alloc, .limited(1 << 20)) catch |e| switch (e) {
        error.FileNotFound => return null,
        else => return e,
    };
    const t = std.mem.trim(u8, raw, " \t\r\n");
    if (t.len == 0) return null;
    return t;
}

fn write_token(c: *Ctx, base: []const u8, token: []const u8) !void {
    try identity.write_private_file(c.alloc, c.io, try token_path(c, base), token);
}

/// Install the per-host credential helper (the same protocol the server's
/// installer writes) and point git's URL-scoped config at it. Idempotent.
fn ensure_git(c: *Ctx, base: []const u8) !void {
    const dir = try git_config_dir(c);
    if (std.Io.Dir.cwd().createDirPathOpen(c.io, dir, .{})) |_| {} else |e| switch (e) {
        error.PathAlreadyExists => {},
        else => return error.WriteFailed,
    }
    const helper_name = try std.fmt.allocPrint(c.alloc, "{s}-credential-helper", .{slug(c.alloc, host_of(base))});
    const helper_path = try std.fs.path.join(c.alloc, &.{ dir, helper_name });
    const body = try helper_script(c, base, try token_path(c, base));
    try write_executable(c, helper_path, body);
    const key = try std.fmt.allocPrint(c.alloc, "credential.{s}.helper", .{base});
    _ = gitx.run(c.alloc, c.io, null, &.{ "config", "--global", "--replace-all", key, helper_path }) catch {
        std.debug.print("wg: could not write git config {s}; the token file is still usable via WALGIT_TOKEN\n", .{key});
    };
}

fn helper_script(c: *Ctx, base: []const u8, token_file: []const u8) ![]u8 {
    const tmpl =
        \\#!/bin/sh
        \\# walgit credential helper for @BASE@ (installed by `wg auth register`).
        \\# get: answer git with the stored token; store/erase: keep or drop it.
        \\F="@TOKEN_FILE@"
        \\token() {
        \\  [ -n "${WALGIT_TOKEN:-}" ] && { printf '%s\n' "$WALGIT_TOKEN"; return; }
        \\  [ -s "$F" ] && { cat "$F"; return; }
        \\  echo "@BASE@: no token stored; run: wg auth register --url @BASE@" >&2
        \\  return 1
        \\}
        \\case "${1:-get}" in
        \\  token) token ;;
        \\  get)
        \\    while IFS= read -r line; do [ -z "$line" ] && break; done
        \\    t="$(token)" || exit 1
        \\    printf 'capability[]=authtype\nauthtype=Bearer\ncredential=%s\nusername=token\npassword=%s\n\n' "$t" "$t"
        \\    ;;
        \\  store)
        \\    p=""; while IFS= read -r line; do [ -z "$line" ] && break; case "$line" in password=*) p="${line#password=}" ;; esac; done
        \\    [ -z "$p" ] || { umask 077; mkdir -p "$(dirname "$F")"; printf '%s\n' "$p" > "$F.tmp" && mv "$F.tmp" "$F"; }
        \\    ;;
        \\  erase)
        \\    while IFS= read -r line; do [ -z "$line" ] && break; done
        \\    [ -n "${WALGIT_TOKEN:-}" ] || { rm -f "$F"; echo "@BASE@: the token was rejected; run: wg auth register --url @BASE@" >&2; }
        \\    ;;
        \\  *) exit 0 ;;
        \\esac
        \\
    ;
    // Git for Windows runs the helper through its own POSIX shell: forward
    // slashes survive there, native backslashes do not.
    const posix_file = try std.mem.replaceOwned(u8, c.alloc, token_file, "\\", "/");
    const with_file = try std.mem.replaceOwned(u8, c.alloc, tmpl, "@TOKEN_FILE@", posix_file);
    return std.mem.replaceOwned(u8, c.alloc, with_file, "@BASE@", base);
}

/// Write `bytes` to `path` with `0755` (the helper must be executable).
fn write_executable(c: *Ctx, path: []const u8, bytes: []const u8) !void {
    if (std.fs.path.dirname(path)) |parent| {
        if (std.Io.Dir.cwd().createDirPathOpen(c.io, parent, .{})) |_| {} else |_| {}
    }
    var d = std.Io.Dir.cwd();
    const f = d.createFile(c.io, path, .{ .truncate = true, .permissions = @fromBackingInt(@intCast(0o755)) }) catch return error.WriteFailed;
    defer f.close(c.io);
    f.writeStreamingAll(c.io, bytes) catch return error.WriteFailed;
    f.sync(c.io) catch {};
    if (@hasDecl(std.Io.File, "chmod")) {
        f.chmod(c.io, 0o755) catch {};
    } else if (@import("builtin").os.tag != .windows) {
        const c_path = c.alloc.allocSentinel(u8, path.len, 0) catch return;
        @memcpy(c_path, path);
        defer c.alloc.free(c_path);
        _ = std.c.chmod(c_path.ptr, 0o755);
    }
}

// ---- small helpers ----------------------------------------------------------------

fn me_check(c: *Ctx, base: []const u8, token: []const u8, p: *args.Parsed) !?Value {
    const url = try std.fmt.allocPrint(c.alloc, "{s}/api/v1/me", .{base});
    var headers: util.List(std.http.Header) = .init(c.alloc);
    defer headers.deinit();
    try headers.append(.{ .name = "accept", .value = "application/json" });
    try headers.append(.{ .name = "authorization", .value = try std.fmt.allocPrint(c.alloc, "Bearer {s}", .{token}) });
    const resp = try httpc.request_opts(c.alloc, c.io, .GET, url, null, headers.items, try http_opts(c, p));
    if (resp.status / 100 != 2) return null;
    const v = std.json.parseFromSliceLeaky(Value, c.alloc, resp.body, .{}) catch return null;
    const write = json_bool(v, "write") orelse return null;
    if (!write) return null;
    return v;
}

fn http_opts(c: *Ctx, p: *args.Parsed) !httpc.RequestOptions {
    const ca = p.opt("ca") orelse return .{};
    const expanded = httpc.expand_home(c.alloc, c.env, ca) orelse ca;
    return .{ .ca_path = expanded };
}

fn trimmed_env(c: *Ctx, name: []const u8) ?[]const u8 {
    if (c.env.get(name)) |v| {
        const t = std.mem.trim(u8, v, " \t");
        if (t.len > 0) return t;
    }
    return null;
}

fn fail_status(action: []const u8, url: []const u8, resp: httpc.Response) void {
    std.debug.print("wg: auth {s}: {s} -> {d}: {s}\n", .{ action, url, resp.status, resp.body });
}

fn json_str(v: Value, key: []const u8) ?[]const u8 {
    const o = switch (v) {
        .object => |o| o,
        else => return null,
    };
    return switch (o.get(key) orelse return null) {
        .string => |s| s,
        else => null,
    };
}

fn json_u64(v: Value, key: []const u8) u64 {
    const o = switch (v) {
        .object => |o| o,
        else => return 0,
    };
    return switch (o.get(key) orelse return 0) {
        .integer => |i| if (i < 0) 0 else @intCast(i),
        else => 0,
    };
}

fn json_bool(v: Value, key: []const u8) ?bool {
    const o = switch (v) {
        .object => |o| o,
        else => return null,
    };
    return switch (o.get(key) orelse return null) {
        .bool => |b| b,
        else => null,
    };
}

fn who_principal(v: Value) ?[]const u8 {
    return json_str(v, "principal");
}

fn who_namespace(v: Value) ?[]const u8 {
    return json_str(v, "namespace");
}

test "slug maps every non-alphanumeric to '-'" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const a = arena_state.allocator();
    try std.testing.expectEqualStrings("172-19-68-217-8081", slug(a, "172.19.68.217:8081"));
    try std.testing.expectEqualStrings("git-example-com", slug(a, "git.example.com"));
}

test "host_root keeps scheme and authority, drops a repo path" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const a = arena_state.allocator();
    var c = Ctx{ .alloc = a, .io = undefined, .env = undefined };
    try std.testing.expectEqualStrings("http://172.19.68.217:8081", try host_root(&c, "http://172.19.68.217:8081/owner/repo.git"));
    try std.testing.expectEqualStrings("https://git.example.com", try host_root(&c, "https://git.example.com/"));
}
