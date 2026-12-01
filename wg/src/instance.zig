//! Named instances and per-instance accounts (feat/wg-multi-instance,
//! `docs/USER_GUIDE.md` §"Instances and accounts").
//!
//! One instance = one server URL + one auth method. An instance holds any
//! number of accounts, each with its own `wgr_` token; the git credential
//! helper installed for the instance picks the account from the git username
//! (or `WALGIT_ACCOUNT`, or the instance's default account). Everything lives
//! under `${XDG_CONFIG_HOME:-$HOME/.config}/walgit`:
//!
//! * `instances.toml` — `[instance.<name>] url = "…"`, `auth = "token"|"oidc"`,
//!   optional `default_account = "…"` (0600);
//! * `instances/<name>/default-account` — the account the helper falls back to;
//! * `instances/<name>/accounts/<account>/token` — the token (0600);
//! * `instances/<name>/credential-helper` — the account-aware helper (0755).
//!
//! The legacy single-instance path is untouched: `--url` keeps using the
//! per-host `<config>/git/<host>-token` file and the per-host helper.

const std = @import("std");
const args = @import("args.zig");
const gitx = @import("gitx.zig");
const identity = @import("identity.zig");
const toml = @import("toml.zig");
const util = @import("util.zig");

const Io = std.Io;
const Ctx = @import("cmd_collab.zig").Ctx;

pub const AuthMethod = enum {
    token,
    oidc,

    pub fn name(self: AuthMethod) []const u8 {
        return switch (self) {
            .token => "token",
            .oidc => "oidc",
        };
    }

    fn parse(s: []const u8) ?AuthMethod {
        if (std.mem.eql(u8, s, "token")) return .token;
        if (std.mem.eql(u8, s, "oidc")) return .oidc;
        return null;
    }
};

pub const Instance = struct {
    name: []const u8,
    url: []const u8,
    auth: AuthMethod = .token,
    default_account: ?[]const u8 = null,
};

pub const Registry = struct {
    list: util.List(Instance),

    pub fn init(alloc: std.mem.Allocator) Registry {
        return .{ .list = util.List(Instance).init(alloc) };
    }

    pub fn find(self: *const Registry, name: []const u8) ?Instance {
        for (self.list.items) |i| {
            if (std.mem.eql(u8, i.name, name)) return i;
        }
        return null;
    }
};

// ---- paths ------------------------------------------------------------------------

pub fn config_home(c: *Ctx) ![]const u8 {
    if (c.env.get("XDG_CONFIG_HOME")) |v| {
        const t = std.mem.trim(u8, v, " \t");
        if (t.len > 0) return t;
    }
    // Same precedence as `cmd_auth.config_home`: the installer's helper uses
    // ${XDG_CONFIG_HOME:-$HOME/.config}, so both find the same files.
    if (c.env.get("HOME")) |v| return std.fs.path.join(c.alloc, &.{ v, ".config" });
    if (c.env.get("USERPROFILE")) |v| return std.fs.path.join(c.alloc, &.{ v, ".config" });
    return error.NoHome;
}

pub fn root(c: *Ctx) ![]const u8 {
    return std.fs.path.join(c.alloc, &.{ try config_home(c), "walgit" });
}

pub fn registry_path(c: *Ctx) ![]const u8 {
    return std.fs.path.join(c.alloc, &.{ try root(c), "instances.toml" });
}

pub fn instance_dir(c: *Ctx, name: []const u8) ![]const u8 {
    return std.fs.path.join(c.alloc, &.{ try root(c), "instances", name });
}

pub fn account_token_path(c: *Ctx, name: []const u8, account: []const u8) ![]const u8 {
    return std.fs.path.join(c.alloc, &.{ try instance_dir(c, name), "accounts", account, "token" });
}

pub fn default_account_path(c: *Ctx, name: []const u8) ![]const u8 {
    return std.fs.path.join(c.alloc, &.{ try instance_dir(c, name), "default-account" });
}

pub fn helper_path(c: *Ctx, name: []const u8) ![]const u8 {
    return std.fs.path.join(c.alloc, &.{ try instance_dir(c, name), "credential-helper" });
}

/// `https://host[:port]` of a URL (path and trailing slash dropped).
pub fn host_root(c: *Ctx, url: []const u8) ![]const u8 {
    return host_root_alloc(c.alloc, url);
}

fn host_root_alloc(alloc: std.mem.Allocator, url: []const u8) ![]const u8 {
    const t = std.mem.trimEnd(u8, url, "/");
    const scheme_end = std.mem.indexOf(u8, t, "://") orelse return error.BadUrl;
    const host_start = scheme_end + 3;
    const host_end = std.mem.indexOfScalarPos(u8, t, host_start, '/') orelse t.len;
    return alloc.dupe(u8, t[0..host_end]) catch error.OutOfMemory;
}

fn host_of(base: []const u8) []const u8 {
    const scheme_end = (std.mem.indexOf(u8, base, "://") orelse 0) + 3;
    return base[scheme_end..];
}

pub fn slug(alloc: std.mem.Allocator, host: []const u8) []u8 {
    const out = alloc.alloc(u8, host.len) catch @panic("oom");
    for (host, 0..) |ch, i| {
        out[i] = if (std.ascii.isAlphanumeric(ch)) ch else '-';
    }
    return out;
}

// ---- validation -------------------------------------------------------------------

/// 1..=64 chars, `[A-Za-z0-9._-]`, no leading `.`, not `..`.
pub fn valid_segment(s: []const u8) bool {
    if (s.len == 0 or s.len > 64) return false;
    if (s[0] == '.' or std.mem.eql(u8, s, "..")) return false;
    for (s) |b| {
        if (!(std.ascii.isAlphanumeric(b) or b == '.' or b == '_' or b == '-')) return false;
    }
    return true;
}

fn valid_url(s: []const u8) bool {
    return std.mem.startsWith(u8, s, "http://") or std.mem.startsWith(u8, s, "https://");
}

// ---- registry I/O -----------------------------------------------------------------

pub fn load(c: *Ctx) !Registry {
    const path = try registry_path(c);
    var d = std.Io.Dir.cwd();
    const raw = d.readFileAlloc(c.io, path, c.alloc, .limited(1 << 20)) catch |e| switch (e) {
        error.FileNotFound => return Registry.init(c.alloc),
        else => return error.ReadFailed,
    };
    const root_table = toml.parse(c.alloc, raw) catch {
        std.debug.print("wg: {s} is not valid TOML\n", .{path});
        return error.BadRegistry;
    };
    return parse_tables(c.alloc, path, root_table);
}

/// Parse the already-decoded document. Split from `load` so the rules can be
/// unit-tested without touching the filesystem.
pub fn parse_tables(alloc: std.mem.Allocator, path: []const u8, root_table: *toml.Table) !Registry {
    var reg = Registry.init(alloc);
    // Unknown top-level keys fail closed, like every other wg config document.
    for (root_table.keys.items) |k| {
        if (!std.mem.eql(u8, k, "instance")) {
            std.debug.print("wg: {s}: unknown key \"{s}\"\n", .{ path, k });
            return error.BadRegistry;
        }
    }
    const table = switch (root_table.get("instance") orelse return reg) {
        .table => |t| t,
        else => {
            std.debug.print("wg: {s}: [instance.<name>] tables expected\n", .{path});
            return error.BadRegistry;
        },
    };
    for (table.keys.items, table.vals.items) |name, v| {
        if (!valid_segment(name)) {
            std.debug.print("wg: {s}: invalid instance name \"{s}\"\n", .{ path, name });
            return error.BadRegistry;
        }
        const t = switch (v) {
            .table => |t| t,
            else => return error.BadRegistry,
        };
        var inst = Instance{ .name = name, .url = "" };
        for (t.keys.items, t.vals.items) |key, val| {
            if (std.mem.eql(u8, key, "url")) {
                inst.url = switch (val) {
                    .string => |s| s,
                    else => return error.BadRegistry,
                };
            } else if (std.mem.eql(u8, key, "auth")) {
                const s = switch (val) {
                    .string => |s| s,
                    else => return error.BadRegistry,
                };
                inst.auth = AuthMethod.parse(s) orelse {
                    std.debug.print("wg: {s}: instance \"{s}\" auth must be token|oidc\n", .{ path, name });
                    return error.BadRegistry;
                };
            } else if (std.mem.eql(u8, key, "default_account")) {
                inst.default_account = switch (val) {
                    .string => |s| s,
                    else => return error.BadRegistry,
                };
            } else {
                std.debug.print("wg: {s}: instance \"{s}\" has unknown key \"{s}\"\n", .{ path, name, key });
                return error.BadRegistry;
            }
        }
        if (!valid_url(inst.url)) {
            std.debug.print("wg: {s}: instance \"{s}\" url must be http(s)://…\n", .{ path, name });
            return error.BadRegistry;
        }
        for (reg.list.items) |other| {
            if (std.mem.eql(u8, try host_root_alloc(alloc, other.url), try host_root_alloc(alloc, inst.url))) {
                std.debug.print("wg: {s}: instances \"{s}\" and \"{s}\" share a URL\n", .{ path, other.name, name });
                return error.BadRegistry;
            }
        }
        try reg.list.append(inst);
    }
    return reg;
}

pub fn save(c: *Ctx, reg: *const Registry) !void {
    try identity.write_private_file(c.alloc, c.io, try registry_path(c), try render(c.alloc, reg));
}

/// The `instances.toml` text for a registry (pure; used by `save` and tests).
pub fn render(alloc: std.mem.Allocator, reg: *const Registry) ![]const u8 {
    var buf = util.List(u8).init(alloc);
    try buf.append_slice("# wg instances (managed by `wg instance`); one instance = one server URL.\n");
    for (reg.list.items) |inst| {
        try buf.append_slice(try std.fmt.allocPrint(alloc, "\n[instance.{s}]\n", .{inst.name}));
        try buf.append_slice(try std.fmt.allocPrint(alloc, "url = \"{s}\"\n", .{inst.url}));
        try buf.append_slice(try std.fmt.allocPrint(alloc, "auth = \"{s}\"\n", .{inst.auth.name()}));
        if (inst.default_account) |a| {
            try buf.append_slice(try std.fmt.allocPrint(alloc, "default_account = \"{s}\"\n", .{a}));
        }
    }
    return buf.items;
}

// ---- commands ---------------------------------------------------------------------

fn instance_add(c: *Ctx, p: *args.Parsed) !u8 {
    const name = try p.required_positional("name", 0);
    if (!valid_segment(name)) {
        std.debug.print("wg: invalid instance name \"{s}\" ([A-Za-z0-9._-], 1..=64, no leading dot)\n", .{name});
        return error.BadName;
    }
    const url = try host_root(c, try p.required("url"));
    if (!valid_url(url)) {
        std.debug.print("wg: --url must start with http:// or https://\n", .{});
        return error.BadUrl;
    }
    const auth = blk: {
        const raw = p.get("auth", "token");
        break :blk AuthMethod.parse(raw) orelse {
            std.debug.print("wg: --auth must be token|oidc, got \"{s}\"\n", .{raw});
            return error.BadAuth;
        };
    };
    const account = p.opt("default-account");
    if (account) |a| if (!valid_segment(a)) {
        std.debug.print("wg: invalid account name \"{s}\"\n", .{a});
        return error.BadName;
    };
    var reg = try load(c);
    if (reg.find(name)) |_| {
        std.debug.print("wg: instance \"{s}\" already exists (edit {s} or remove it first)\n", .{ name, try registry_path(c) });
        return error.Exists;
    }
    for (reg.list.items) |other| {
        if (std.mem.eql(u8, other.url, url)) {
            std.debug.print("wg: instance \"{s}\" already uses {s}; one URL belongs to one instance\n", .{ other.name, url });
            return error.Exists;
        }
    }
    try reg.list.append(.{ .name = name, .url = url, .auth = auth, .default_account = account });
    try save(c, &reg);
    if (account) |a| try set_default_account(c, name, a);
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "instance {s} -> {s} ({s})", .{ name, url, auth.name() }));
    c.stdout_line(try std.fmt.allocPrint(
        c.alloc,
        "next: wg auth register --instance {s} --account <name>",
        .{name},
    ));
    return 0;
}

fn set_default_account(c: *Ctx, name: []const u8, account: []const u8) !void {
    if (!valid_segment(account)) return error.BadName;
    try identity.write_private_file(c.alloc, c.io, try default_account_path(c, name), account);
}

fn instance_default(c: *Ctx, p: *args.Parsed) !u8 {
    const name = try p.required_positional("instance", 0);
    const account = try p.required_positional("account", 1);
    var reg = try load(c);
    const inst = reg.find(name) orelse {
        std.debug.print("wg: no instance \"{s}\"\n", .{name});
        return error.UnknownInstance;
    };
    _ = inst;
    try set_default_account(c, name, account);
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "instance {s}: default account {s}", .{ name, account }));
    return 0;
}

fn instance_list(c: *Ctx) !u8 {
    const reg = try load(c);
    if (reg.list.items.len == 0) {
        c.stdout_line("no instances configured (wg instance add <name> --url <url>)");
        return 0;
    }
    for (reg.list.items) |inst| {
        const accounts = try list_accounts(c, inst.name);
        const default = (try read_default_account(c, inst.name)) orelse "-";
        c.stdout_line(try std.fmt.allocPrint(
            c.alloc,
            "{s}\t{s}\t{s}\tdefault={s}\taccounts={d}",
            .{ inst.name, inst.url, inst.auth.name(), default, accounts },
        ));
    }
    return 0;
}

fn instance_show(c: *Ctx, p: *args.Parsed) !u8 {
    const name = try p.required_positional("instance", 0);
    const reg = try load(c);
    const inst = reg.find(name) orelse {
        std.debug.print("wg: no instance \"{s}\"\n", .{name});
        return error.UnknownInstance;
    };
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "instance: {s}", .{inst.name}));
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "url: {s}", .{inst.url}));
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "auth: {s}", .{inst.auth.name()}));
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "default_account: {s}", .{(try read_default_account(c, inst.name)) orelse "-"}));
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "dir: {s}", .{try instance_dir(c, inst.name)}));
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "accounts: {d}", .{try list_accounts(c, inst.name)}));
    return 0;
}

fn instance_remove(c: *Ctx, p: *args.Parsed) !u8 {
    const name = try p.required_positional("instance", 0);
    var reg = try load(c);
    var kept = util.List(Instance).init(c.alloc);
    var removed = false;
    for (reg.list.items) |inst| {
        if (std.mem.eql(u8, inst.name, name)) {
            removed = true;
        } else {
            try kept.append(inst);
        }
    }
    if (!removed) {
        std.debug.print("wg: no instance \"{s}\"\n", .{name});
        return error.UnknownInstance;
    }
    reg.list = kept;
    try save(c, &reg);
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "instance {s} removed from the registry", .{name}));
    c.stdout_line(try std.fmt.allocPrint(
        c.alloc,
        "credentials left in place: {s} (delete the directory to forget them)",
        .{try instance_dir(c, name)},
    ));
    return 0;
}

pub fn run(c: *Ctx, action: []const u8, p: *args.Parsed) !u8 {
    if (std.mem.eql(u8, action, "add")) return instance_add(c, p);
    if (std.mem.eql(u8, action, "list") or std.mem.eql(u8, action, "ls")) return instance_list(c);
    if (std.mem.eql(u8, action, "show")) return instance_show(c, p);
    if (std.mem.eql(u8, action, "remove") or std.mem.eql(u8, action, "rm")) return instance_remove(c, p);
    if (std.mem.eql(u8, action, "default")) return instance_default(c, p);
    std.debug.print("wg: unknown instance action \"{s}\" (add|list|show|remove|default)\n", .{action});
    return error.UnknownAction;
}

// ---- resolution (shared by auth / principal / ci) ---------------------------------

pub const Resolved = struct {
    /// Scheme+host of the server.
    base: []const u8,
    /// The named instance, when `--instance`/`WALGIT_INSTANCE` selected one.
    instance: ?[]const u8 = null,
    /// The account under that instance (explicit, env, or the default).
    account: ?[]const u8 = null,
};

pub fn env_opt(c: *Ctx, name: []const u8) ?[]const u8 {
    const v = c.env.get(name) orelse return null;
    const t = std.mem.trim(u8, v, " \t");
    return if (t.len == 0) null else t;
}

/// Resolve the server and account from `--instance` / `--account` (or the
/// `WALGIT_INSTANCE` / `WALGIT_ACCOUNT` environment) with `--url` as the legacy
/// fallback. `--account` without an instance is an error: a bare URL has one
/// credential file, not an account tree.
pub fn resolve(c: *Ctx, p: *args.Parsed) !Resolved {
    const name = p.opt("instance") orelse env_opt(c, "WALGIT_INSTANCE");
    const want_account = p.opt("account") orelse env_opt(c, "WALGIT_ACCOUNT");
    if (name) |n| {
        const reg = try load(c);
        const inst = reg.find(n) orelse {
            std.debug.print("wg: no instance \"{s}\" (wg instance list)\n", .{n});
            return error.UnknownInstance;
        };
        const account = want_account orelse (try read_default_account(c, inst.name)) orelse "default";
        if (!valid_segment(account)) {
            std.debug.print("wg: invalid account name \"{s}\"\n", .{account});
            return error.BadName;
        }
        return .{ .base = try host_root(c, inst.url), .instance = inst.name, .account = account };
    }
    if (want_account != null) {
        std.debug.print("wg: --account needs --instance (a bare --url has one credential file)\n", .{});
        return error.BadUsage;
    }
    return .{ .base = try host_root(c, try p.required("url")) };
}

/// The token this context should present: explicit `--token`/`WALGIT_TOKEN`
/// first, then the stored one.
pub fn token_for(c: *Ctx, p: *args.Parsed, ctx: Resolved) !?[]const u8 {
    if (p.opt("token")) |t| {
        const trimmed = std.mem.trim(u8, t, " \t\r\n");
        if (trimmed.len > 0) return trimmed;
    }
    if (env_opt(c, "WALGIT_TOKEN")) |t| return t;
    return stored_token(c, ctx);
}

/// The credential on disk for this context (no `--token`/environment).
pub fn stored_token(c: *Ctx, ctx: Resolved) !?[]const u8 {
    if (ctx.instance) |name| {
        const account = ctx.account orelse "default";
        return read_file_opt(c, try account_token_path(c, name, account));
    }
    return read_file_opt(c, try legacy_token_path(c, ctx.base));
}

pub fn read_file_opt(c: *Ctx, path: []const u8) !?[]const u8 {
    var d = std.Io.Dir.cwd();
    const raw = d.readFileAlloc(c.io, path, c.alloc, .limited(1 << 20)) catch |e| switch (e) {
        error.FileNotFound => return null,
        else => return e,
    };
    const t = std.mem.trim(u8, raw, " \t\r\n");
    return if (t.len == 0) null else t;
}

pub fn write_token(c: *Ctx, ctx: Resolved, token: []const u8) !void {
    if (ctx.instance) |name| {
        const account = ctx.account orelse "default";
        return identity.write_private_file(c.alloc, c.io, try account_token_path(c, name, account), token);
    }
    return identity.write_private_file(c.alloc, c.io, try legacy_token_path(c, ctx.base), token);
}

/// `<config>/git/<host>-token`: the legacy per-host file `install.sh`'s helper reads.
pub fn legacy_token_path(c: *Ctx, base: []const u8) ![]const u8 {
    const dir = try git_config_dir(c);
    const name = try std.fmt.allocPrint(c.alloc, "{s}-token", .{slug(c.alloc, host_of(base))});
    return std.fs.path.join(c.alloc, &.{ dir, name });
}

pub fn git_config_dir(c: *Ctx) ![]const u8 {
    return std.fs.path.join(c.alloc, &.{ try config_home(c), "git" });
}

/// Install the credential helper and point git's URL-scoped config at it.
/// Legacy (`--url`) installs the per-host helper; an instance installs the
/// account-aware helper under the instance directory.
pub fn ensure_git(c: *Ctx, ctx: Resolved) !void {
    if (ctx.instance) |name| {
        const helper = try helper_path(c, name);
        const body = try helper_script_instance(c, ctx.base, name);
        try write_executable(c, helper, body);
        try point_git_at(c, ctx.base, helper);
        return;
    }
    const dir = try git_config_dir(c);
    if (std.Io.Dir.cwd().createDirPathOpen(c.io, dir, .{})) |_| {} else |e| switch (e) {
        error.PathAlreadyExists => {},
        else => return error.WriteFailed,
    }
    const helper_name = try std.fmt.allocPrint(c.alloc, "{s}-credential-helper", .{slug(c.alloc, host_of(ctx.base))});
    const helper = try std.fs.path.join(c.alloc, &.{ dir, helper_name });
    const body = try helper_script_legacy(c, ctx.base, try legacy_token_path(c, ctx.base));
    try write_executable(c, helper, body);
    try point_git_at(c, ctx.base, helper);
}

fn point_git_at(c: *Ctx, base: []const u8, helper: []const u8) !void {
    const key = try std.fmt.allocPrint(c.alloc, "credential.{s}.helper", .{base});
    _ = gitx.run(c.alloc, c.io, null, &.{ "config", "--global", "--replace-all", key, helper }) catch {
        std.debug.print("wg: could not write git config {s}; the token file is still usable via WALGIT_TOKEN\n", .{key});
    };
}

fn helper_script_legacy(c: *Ctx, base: []const u8, token_file: []const u8) ![]u8 {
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
        \\    # username=<account> (not a sentinel): git calls `store` after a
        \\    # successful auth with this tuple, and that must land on the same
        \\    # account, never on the default one.
        \\    printf 'capability[]=authtype\nauthtype=Bearer\ncredential=%s\nusername=%s\npassword=%s\n\n' "$t" "$acct" "$t"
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
    const posix_file = try std.mem.replaceOwned(u8, c.alloc, token_file, "\\", "/");
    const with_file = try std.mem.replaceOwned(u8, c.alloc, tmpl, "@TOKEN_FILE@", posix_file);
    return std.mem.replaceOwned(u8, c.alloc, with_file, "@BASE@", base);
}

/// The account-aware helper: the git username names an account when it exists;
/// `WALGIT_ACCOUNT` wins; otherwise the instance default (`default-account`
/// file) or the literal account `default`.
pub fn helper_script_instance(c: *Ctx, base: []const u8, name: []const u8) ![]u8 {
    const dir = try std.mem.replaceOwned(u8, c.alloc, try instance_dir(c, name), "\\", "/");
    const tmpl =
        \\#!/bin/sh
        \\# walgit credential helper for @BASE@, instance "@INSTANCE@" (installed by `wg auth register`).
        \\# Accounts: the git username selects accounts/<name> when it exists,
        \\# WALGIT_ACCOUNT overrides, else the instance's default account.
        \\D="@DIR@"
        \\acct="${WALGIT_ACCOUNT:-}"
        \\if [ -z "$acct" ] && [ -s "$D/default-account" ]; then acct="$(cat "$D/default-account")"; fi
        \\[ -n "$acct" ] || acct="default"
        \\token() {
        \\  F="$D/accounts/$acct/token"
        \\  [ -n "${WALGIT_TOKEN:-}" ] && { printf '%s\n' "$WALGIT_TOKEN"; return 0; }
        \\  [ -s "$F" ] && { cat "$F"; return 0; }
        \\  echo "@BASE@: no token stored for account $acct; run: wg auth register --instance @INSTANCE@ --account $acct" >&2
        \\  return 1
        \\}
        \\case "${1:-get}" in
        \\  token) token ;;
        \\  get)
        \\    u=""
        \\    while IFS= read -r line; do
        \\      [ -z "$line" ] && break
        \\      case "$line" in username=*) u="${line#username=}" ;; esac
        \\    done
        \\    [ -n "$u" ] && [ -s "$D/accounts/$u/token" ] && acct="$u"
        \\    t="$(token)" || exit 1
        \\    # username=<account> (not a sentinel): git calls `store` after a
        \\    # successful auth with this tuple, and that must land on the same
        \\    # account, never on the default one.
        \\    printf 'capability[]=authtype\nauthtype=Bearer\ncredential=%s\nusername=%s\npassword=%s\n\n' "$t" "$acct" "$t"
        \\    ;;
        \\  store)
        \\    p=""; u=""
        \\    while IFS= read -r line; do
        \\      [ -z "$line" ] && break
        \\      case "$line" in password=*) p="${line#password=}" ;; username=*) u="${line#username=}" ;; esac
        \\    done
        \\    [ -n "$u" ] && [ -d "$D/accounts/$u" ] && acct="$u"
        \\    F="$D/accounts/$acct/token"
        \\    [ -z "$p" ] || { umask 077; mkdir -p "$D/accounts/$acct"; printf '%s\n' "$p" > "$F.tmp" && mv "$F.tmp" "$F"; }
        \\    ;;
        \\  erase)
        \\    while IFS= read -r line; do [ -z "$line" ] && break; done
        \\    [ -n "${WALGIT_TOKEN:-}" ] || { rm -f "$D/accounts/$acct/token"; echo "@BASE@: the token was rejected; run: wg auth register --instance @INSTANCE@ --account $acct" >&2; }
        \\    ;;
        \\  *) exit 0 ;;
        \\esac
        \\
    ;
    const with_dir = try std.mem.replaceOwned(u8, c.alloc, tmpl, "@DIR@", dir);
    const with_base = try std.mem.replaceOwned(u8, c.alloc, with_dir, "@BASE@", base);
    return std.mem.replaceOwned(u8, c.alloc, with_base, "@INSTANCE@", name);
}

pub fn read_default_account(c: *Ctx, name: []const u8) !?[]const u8 {
    return read_file_opt(c, try default_account_path(c, name));
}

fn list_accounts(c: *Ctx, name: []const u8) !usize {
    var d = std.Io.Dir.cwd();
    const accounts_dir = try std.fs.path.join(c.alloc, &.{ try instance_dir(c, name), "accounts" });
    var dir = d.openDir(c.io, accounts_dir, .{ .iterate = true }) catch |e| switch (e) {
        error.FileNotFound => return 0,
        else => return e,
    };
    defer dir.close(c.io);
    var it = dir.iterate();
    var n: usize = 0;
    while (it.next(c.io) catch return n) |ent| {
        if (ent.kind == .directory) n += 1;
    }
    return n;
}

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

// ---- tests ------------------------------------------------------------------------

test "registry round-trips through instances.toml" {
    const t = std.testing;
    var arena_state = std.heap.ArenaAllocator.init(t.allocator);
    defer arena_state.deinit();
    const text =
        \\[instance.local]
        \\url = "http://127.0.0.1:8081"
        \\auth = "token"
        \\default_account = "alice"
        \\
        \\[instance.prod]
        \\url = "https://walgit.example.com"
        \\auth = "oidc"
        \\
    ;
    const doc = try toml.parse(arena_state.allocator(), text);
    const reg = try parse_tables(arena_state.allocator(), "instances.toml", doc);
    try t.expectEqual(@as(usize, 2), reg.list.items.len);
    try t.expectEqualStrings("local", reg.list.items[0].name);
    try t.expectEqualStrings("http://127.0.0.1:8081", reg.list.items[0].url);
    try t.expect(reg.list.items[0].auth == .token);
    try t.expectEqualStrings("alice", reg.list.items[0].default_account.?);
    try t.expect(reg.list.items[1].auth == .oidc);
    try t.expect(reg.list.items[1].default_account == null);
}

test "two instances cannot share a URL and unknown keys fail closed" {
    const t = std.testing;
    var arena_state = std.heap.ArenaAllocator.init(t.allocator);
    defer arena_state.deinit();
    const a = arena_state.allocator();
    const dup =
        \\[instance.a]
        \\url = "http://h:1/one"
        \\
        \\[instance.b]
        \\url = "http://h:1/two"
        \\
    ;
    try t.expectError(error.BadRegistry, parse_tables(a, "instances.toml", try toml.parse(a, dup)));
    const unknown =
        \\[instance.a]
        \\url = "http://h:1"
        \\port = 1
        \\
    ;
    try t.expectError(error.BadRegistry, parse_tables(a, "instances.toml", try toml.parse(a, unknown)));
    const bad_auth =
        \\[instance.a]
        \\url = "http://h:1"
        \\auth = "kerberos"
        \\
    ;
    try t.expectError(error.BadRegistry, parse_tables(a, "instances.toml", try toml.parse(a, bad_auth)));
}

test "render round-trips through parse_tables" {
    const t = std.testing;
    var arena_state = std.heap.ArenaAllocator.init(t.allocator);
    defer arena_state.deinit();
    const a = arena_state.allocator();
    var reg = Registry.init(a);
    try reg.list.append(.{ .name = "local", .url = "http://127.0.0.1:8081", .auth = .token, .default_account = "alice" });
    try reg.list.append(.{ .name = "prod", .url = "https://w.example", .auth = .oidc });
    const text = try render(a, &reg);
    const back = try parse_tables(a, "instances.toml", try toml.parse(a, text));
    try t.expectEqual(@as(usize, 2), back.list.items.len);
    try t.expectEqualStrings("prod", back.list.items[1].name);
    try t.expectEqualStrings("alice", back.list.items[0].default_account.?);
    try t.expect(back.list.items[1].auth == .oidc);
}

test "instance names and accounts are validated" {
    const t = std.testing;
    try t.expect(valid_segment("local"));
    try t.expect(valid_segment("agent-alice_1"));
    try t.expect(!valid_segment(""));
    try t.expect(!valid_segment(".hidden"));
    try t.expect(!valid_segment(".."));
    try t.expect(!valid_segment("a/b"));
    try t.expect(!valid_segment("a b"));
}

test "host_root strips the path but keeps scheme and port" {
    const t = std.testing;
    var arena_state = std.heap.ArenaAllocator.init(t.allocator);
    defer arena_state.deinit();
    var c = Ctx{ .alloc = arena_state.allocator(), .io = undefined, .env = undefined };
    try t.expectEqualStrings("http://127.0.0.1:8081", try host_root(&c, "http://127.0.0.1:8081/"));
    try t.expectEqualStrings("https://h.example", try host_root(&c, "https://h.example/owner/repo.git"));
    try t.expectError(error.BadUrl, host_root(&c, "127.0.0.1:8081"));
}
