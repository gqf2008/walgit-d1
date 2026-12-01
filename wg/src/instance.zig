//! Named client profiles ("instances") and their accounts (feat/wg-multi-instance).
//!
//! One instance = one server URL. An instance holds any number of accounts,
//! each with its own `wgr_` token; the git credential helper installed for the
//! instance picks the account from the git username (or `WALGIT_ACCOUNT`, or
//! the instance's default account). Everything lives under
//! `${XDG_CONFIG_HOME:-$HOME/.config}/walgit`:
//!
//! * `client-instances.toml` — `[instance.<name>] url = "…"` (0600);
//! * `instances/<name>/default-account` — the account the helper falls back to;
//! * `instances/<name>/accounts/<account>/token` — the token (0600);
//! * `instances/<name>/credential-helper` — the account-aware helper (0755).
//!
//! This is the **client** registry: it says which servers this checkout talks
//! to and with which accounts. It is deliberately a different file from the
//! tray/service registry (`~/.walgit/instances.toml`, the local *servers* on
//! this machine — see deploy/tray/README.md); the two are never
//! double-written. A one-way import from the server registry into a profile
//! may come later.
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

pub const Instance = struct {
    name: []const u8,
    url: []const u8,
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

/// The client profile registry. Named `client-*` so it cannot be confused
/// with the tray/service registry (`~/.walgit/instances.toml`).
pub fn registry_path(c: *Ctx) ![]const u8 {
    return std.fs.path.join(c.alloc, &.{ try root(c), "client-instances.toml" });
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
    if (host_end <= host_start) return error.BadUrl;
    // Authorities are case-insensitive (`http://H:1` == `http://h:1`); one
    // normalised spelling keeps duplicate detection and git's credential keys
    // from splitting them into two instances.
    const out = alloc.alloc(u8, host_end) catch return error.OutOfMemory;
    for (t[0..host_end], 0..) |ch, i| out[i] = std.ascii.toLower(ch);
    return out;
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

/// Instance names additionally forbid `.`: the registry renders them as bare
/// TOML table keys (`[instance.<name>]`), and a dot there would create a
/// nested table the loader then rejects — one bad `add` would break the whole
/// registry.
pub fn valid_instance_name(s: []const u8) bool {
    return valid_segment(s) and std.mem.indexOfScalar(u8, s, '.') == null;
}

/// A URL this client can safely persist and paste into a shell helper: http(s),
/// printable, no quoting characters, no whitespace. Anything else is refused
/// at `instance add` — it would either corrupt the registry or break the
/// helper script.
pub fn valid_url(s: []const u8) bool {
    if (!(std.mem.startsWith(u8, s, "http://") or std.mem.startsWith(u8, s, "https://"))) return false;
    if (host_root_alloc(std.heap.page_allocator, s)) |base_h| {
        std.heap.page_allocator.free(base_h);
    } else |_| return false;
    for (s) |b| {
        if (b < 0x21 or b > 0x7e) return false;
        if (b == '"' or b == '\'' or b == '\\' or b == '`' or b == '$') return false;
        const safe = std.ascii.isAlphanumeric(b) or b == ':' or b == '/' or b == '.' or
            b == '-' or b == '_' or b == '[' or b == ']' or b == ':' or b == '%' or b == '~';
        if (!safe) return false;
    }
    return true;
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
        std.debug.print("wg: {s} is not valid TOML (repair it by hand, or `wg instance quarantine`)\n", .{path});
        return error.BadRegistry;
    };
    return parse_tables(c.alloc, path, root_table);
}

/// Parse the already-decoded document. Split from `load` so the rules can be
/// unit-tested without touching the filesystem.
pub fn parse_tables(alloc: std.mem.Allocator, path: []const u8, root_table: *toml.Table) !Registry {
    var reg = Registry.init(alloc);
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
        if (!valid_instance_name(name)) {
            std.debug.print("wg: {s}: invalid instance name \"{s}\" (no '.', 1..=64 of [A-Za-z0-9_-])\n", .{ path, name });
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
            } else {
                std.debug.print("wg: {s}: instance \"{s}\" has unknown key \"{s}\"\n", .{ path, name, key });
                return error.BadRegistry;
            }
        }
        if (!valid_url(inst.url)) {
            std.debug.print("wg: {s}: instance \"{s}\" has an invalid url\n", .{ path, name });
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

/// The registry text for a registry (pure; used by `save` and tests).
pub fn render(alloc: std.mem.Allocator, reg: *const Registry) ![]const u8 {
    var buf = util.List(u8).init(alloc);
    try buf.append_slice("# wg client profiles (managed by `wg instance`); one instance = one server URL.\n");
    for (reg.list.items) |inst| {
        try buf.append_slice(try std.fmt.allocPrint(alloc, "\n[instance.{s}]\n", .{inst.name}));
        try buf.append_slice(try std.fmt.allocPrint(alloc, "url = \"{s}\"\n", .{inst.url}));
    }
    return buf.items;
}

// ---- commands ---------------------------------------------------------------------

fn instance_add(c: *Ctx, p: *args.Parsed) !u8 {
    const name = try p.required_positional("name", 0);
    if (!valid_instance_name(name)) {
        std.debug.print("wg: invalid instance name \"{s}\" (1..=64 of [A-Za-z0-9_-], no '.' or leading dot)\n", .{name});
        return error.BadName;
    }
    const url = try host_root(c, try p.required("url"));
    if (!valid_url(url)) {
        std.debug.print("wg: --url must be http(s)://host[:port] with no quotes, whitespace or control characters\n", .{});
        return error.BadUrl;
    }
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
    const url_root = try host_root(c, url);
    for (reg.list.items) |other| {
        if (std.mem.eql(u8, try host_root(c, other.url), url_root)) {
            std.debug.print("wg: instance \"{s}\" already uses {s}; one URL belongs to one instance\n", .{ other.name, url_root });
            return error.Exists;
        }
    }
    try reg.list.append(.{ .name = name, .url = url_root });
    try save(c, &reg);
    if (account) |a| try set_default_account(c, name, a);
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "instance {s} -> {s}", .{ name, url_root }));
    c.stdout_line(try std.fmt.allocPrint(
        c.alloc,
        "next: wg auth register --instance {s} --account <name>",
        .{name},
    ));
    return 0;
}

fn set_default_account(c: *Ctx, name: []const u8, account: []const u8) !void {
    if (!valid_segment(account)) return error.BadName;
    try ensure_private_dir(c, try instance_dir(c, name));
    try identity.write_private_file(c.alloc, c.io, try default_account_path(c, name), account);
}

fn instance_default(c: *Ctx, p: *args.Parsed) !u8 {
    const name = try p.required_positional("instance", 0);
    const account = try p.required_positional("account", 1);
    const reg = try load(c);
    _ = reg.find(name) orelse {
        std.debug.print("wg: no instance \"{s}\"\n", .{name});
        return error.UnknownInstance;
    };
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
            "{s}\t{s}\tdefault={s}\taccounts={d}",
            .{ inst.name, inst.url, default, accounts },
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
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "default_account: {s}", .{(try read_default_account(c, inst.name)) orelse "-"}));
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "dir: {s}", .{try instance_dir(c, inst.name)}));
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "accounts: {d}", .{try list_accounts(c, inst.name)}));
    return 0;
}

/// Remove the profile **and unbind it from git**. Leaving
/// `credential.<url>.helper` behind would keep authenticating to a host the
/// operator just decided to stop trusting. Tokens are kept unless `--purge`
/// is passed (the caller is told where they are either way).
fn instance_remove(c: *Ctx, p: *args.Parsed) !u8 {
    const name = try p.required_positional("instance", 0);
    var reg = try load(c);
    const spec = reg.find(name) orelse {
        std.debug.print("wg: no instance \"{s}\"\n", .{name});
        return error.UnknownInstance;
    };
    const helper = try helper_path(c, name);
    unset_git_helper(c, spec.url, helper);
    var kept = util.List(Instance).init(c.alloc);
    for (reg.list.items) |inst| {
        if (!std.mem.eql(u8, inst.name, name)) try kept.append(inst);
    }
    reg.list = kept;
    try save(c, &reg);
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "instance {s} removed from the registry; git no longer uses its helper", .{name}));
    if (p.boolean("purge")) {
        const dir_path = try instance_dir(c, name);
        const exists = (std.Io.Dir.cwd().access(c.io, dir_path, .{}) catch error.FileNotFound) != error.FileNotFound;
        if (exists) {
            std.Io.Dir.cwd().deleteTree(c.io, dir_path) catch |e| {
                std.debug.print("wg: could not delete {s}: {t}\n", .{ dir_path, e });
                return error.DeleteFailed;
            };
        }
        c.stdout_line("credentials purged (the instance directory is gone)");
    } else {
        c.stdout_line(try std.fmt.allocPrint(
            c.alloc,
            "credentials left in place: {s} (re-run with --purge to delete them)",
            .{try instance_dir(c, name)},
        ));
    }
    return 0;
}

/// Unset `credential.<url>.helper` only when it still points at this
/// instance's helper; a user's own helper config is left alone.
fn unset_git_helper(c: *Ctx, base: []const u8, helper: []const u8) void {
    const key = std.fmt.allocPrint(c.alloc, "credential.{s}.helper", .{base}) catch return;
    const current = gitx.run(c.alloc, c.io, null, &.{ "config", "--global", "--get", key }) catch return;
    if (!current.ok()) return;
    const got = std.mem.trim(u8, current.stdout, " \t\r\n");
    if (!std.mem.eql(u8, got, helper)) return;
    const cleared = gitx.run(c.alloc, c.io, null, &.{ "config", "--global", "--unset-all", key }) catch {
        std.debug.print("wg: could not unset {s}; remove it by hand if git is done with {s}\n", .{ key, base });
        return;
    };
    if (!cleared.ok()) {
        std.debug.print("wg: could not unset {s}; remove it by hand if git is done with {s}\n", .{ key, base });
    }
}

/// A broken registry file cannot be edited through the commands (they all
/// load it first). `quarantine` moves it aside so a fresh one can be written;
/// nothing is deleted.
fn instance_quarantine(c: *Ctx) !u8 {
    const path = try registry_path(c);
    var d = std.Io.Dir.cwd();
    _ = d.readFileAlloc(c.io, path, c.alloc, .limited(1 << 20)) catch |e| switch (e) {
        error.FileNotFound => {
            c.stdout_line("no registry to quarantine");
            return 0;
        },
        else => return error.ReadFailed,
    };
    const ts = util.now_ts();
    const aside = try std.fmt.allocPrint(c.alloc, "{s}.broken-{d}", .{ path, ts });
    try std.Io.Dir.cwd().rename(path, std.Io.Dir.cwd(), aside, c.io);
    c.stdout_line(try std.fmt.allocPrint(c.alloc, "moved {s} to {s}", .{ path, aside }));
    return 0;
}

pub fn run(c: *Ctx, action: []const u8, p: *args.Parsed) !u8 {
    if (std.mem.eql(u8, action, "add")) return instance_add(c, p);
    if (std.mem.eql(u8, action, "list") or std.mem.eql(u8, action, "ls")) return instance_list(c);
    if (std.mem.eql(u8, action, "show")) return instance_show(c, p);
    if (std.mem.eql(u8, action, "remove") or std.mem.eql(u8, action, "rm")) return instance_remove(c, p);
    if (std.mem.eql(u8, action, "default")) return instance_default(c, p);
    if (std.mem.eql(u8, action, "quarantine")) return instance_quarantine(c);
    std.debug.print("wg: unknown instance action \"{s}\" (add|list|show|remove|default|quarantine)\n", .{action});
    return error.UnknownAction;
}

// ---- resolution (shared by auth / principal / ci) ---------------------------------

pub const Resolved = struct {
    base: []const u8,
    instance: ?[]const u8 = null,
    account: ?[]const u8 = null,
};

pub fn env_opt(c: *Ctx, name: []const u8) ?[]const u8 {
    const v = c.env.get(name) orelse return null;
    const t = std.mem.trim(u8, v, " \t");
    return if (t.len == 0) null else t;
}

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

/// The token this context should present. An explicit `--token` always wins.
/// With an instance bound, the account's stored token is next and the
/// process-global `WALGIT_TOKEN` is **not** consulted — that variable is the
/// legacy single-host override and must not leak one host's credential into
/// another instance's request. On the legacy `--url` path `WALGIT_TOKEN` keeps
/// its documented precedence.
pub fn token_for(c: *Ctx, p: *args.Parsed, ctx: Resolved) !?[]const u8 {
    if (p.opt("token")) |t| {
        const trimmed = std.mem.trim(u8, t, " \t\r\n");
        if (trimmed.len > 0) return trimmed;
    }
    if (ctx.instance != null) return stored_token(c, ctx);
    if (env_opt(c, "WALGIT_TOKEN")) |t| return t;
    return stored_token(c, ctx);
}

/// The credential on disk for this context (no `--token`/environment).
pub fn stored_token(c: *Ctx, ctx: Resolved) !?[]const u8 {
    if (ctx.instance) |name| {
        const account = ctx.account orelse "default";
        if (!valid_segment(account)) return error.BadName;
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
        if (!valid_segment(account)) return error.BadName;
        const token_path = try account_token_path(c, name, account);
        if (std.fs.path.dirname(token_path)) |dir| try ensure_private_dir(c, dir);
        return identity.write_private_file(c.alloc, c.io, token_path, token);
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
pub fn ensure_git(c: *Ctx, ctx: Resolved) !void {
    if (ctx.instance) |name| {
        try ensure_private_dir(c, try instance_dir(c, name));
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
        std.debug.print("wg: could not write git config {s}; the token file is still usable via WALGIT_TOKEN on the legacy --url path\n", .{key});
    };
}

fn helper_script_legacy(c: *Ctx, base: []const u8, token_file: []const u8) ![]u8 {
    const tmpl =
        \\#!/bin/sh
        \\# walgit credential helper for @BASE@ (installed by `wg auth register`).
        \\# get: answer git with the stored token; store/erase: keep or drop it.
        \\F='@TOKEN_FILE@'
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
    const quoted_file = try sh_single_quote(c.alloc, token_file);
    const with_file = try std.mem.replaceOwned(u8, c.alloc, tmpl, "@TOKEN_FILE@", quoted_file);
    return std.mem.replaceOwned(u8, c.alloc, with_file, "@BASE@", base);
}

/// The account-aware helper. Account names reach a filesystem path here, so
/// every candidate is validated in the shell too — a git username such as
/// `../../b/accounts/bob` (git percent-decodes the userinfo) must never move
/// the read outside `accounts/`. An explicitly named account without a token
/// fails closed instead of silently using the default one.
pub fn helper_script_instance(c: *Ctx, base: []const u8, name: []const u8) ![]u8 {
    const dir = try sh_single_quote(c.alloc, try instance_dir(c, name));
    const tmpl =
        \\#!/bin/sh
        \\# walgit credential helper for @BASE@, instance "@INSTANCE@" (installed by `wg auth register`).
        \\# Accounts: the git username selects accounts/<name> when that account exists,
        \\# WALGIT_ACCOUNT overrides, else the instance's default account.
        \\D='@DIR@'
        \\ok_name() {
        \\  case "$1" in
        \\    ''|.*|*[!A-Za-z0-9._-]*) return 1 ;;
        \\  esac
        \\  [ "${#1}" -le 64 ]
        \\}
        \\acct="${WALGIT_ACCOUNT:-}"
        \\if [ -z "$acct" ] && [ -s "$D/default-account" ]; then acct="$(cat "$D/default-account")"; fi
        \\[ -n "$acct" ] || acct="default"
        \\ok_name "$acct" || { echo "@BASE@: invalid account name" >&2; exit 1; }
        \\token() {
        \\  F="$D/accounts/$acct/token"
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
        \\    if [ -n "$u" ]; then
        \\      ok_name "$u" || { echo "@BASE@: invalid git username" >&2; exit 1; }
        \\      [ -s "$D/accounts/$u/token" ] || { echo "@BASE@: no token for account $u" >&2; exit 1; }
        \\      acct="$u"
        \\    fi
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
        \\    if [ -n "$u" ]; then
        \\      ok_name "$u" || { echo "@BASE@: invalid git username" >&2; exit 1; }
        \\      [ -d "$D/accounts/$u" ] || { echo "@BASE@: unknown account $u" >&2; exit 1; }
        \\      acct="$u"
        \\    fi
        \\    F="$D/accounts/$acct/token"
        \\    [ -z "$p" ] || { umask 077; mkdir -p "$D/accounts/$acct"; printf '%s\n' "$p" > "$F.tmp" && mv "$F.tmp" "$F"; }
        \\    ;;
        \\  erase)
        \\    u=""
        \\    while IFS= read -r line; do
        \\      [ -z "$line" ] && break
        \\      case "$line" in username=*) u="${line#username=}" ;; esac
        \\    done
        \\    if [ -n "$u" ]; then
        \\      ok_name "$u" || { echo "@BASE@: invalid git username" >&2; exit 1; }
        \\      [ -d "$D/accounts/$u" ] || { echo "@BASE@: unknown account $u" >&2; exit 1; }
        \\      acct="$u"
        \\    fi
        \\    rm -f "$D/accounts/$acct/token"
        \\    echo "@BASE@: the token for account $acct was rejected; run: wg auth register --instance @INSTANCE@ --account $acct" >&2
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

/// Create the directory chain with `0700` at every level that belongs to us.
/// Tokens and account names live below these paths; group/other read access is
/// never intended (the files themselves are written 0600).
pub fn ensure_private_dir(c: *Ctx, path: []const u8) !void {
    if (std.Io.Dir.cwd().createDirPathOpen(c.io, path, .{})) |_| {} else |e| switch (e) {
        error.PathAlreadyExists => {},
        else => return error.WriteFailed,
    }
    // chmod every component from `root` down, so an interrupted older version
    // (or the shell helper's mkdir) cannot leave a world-readable parent.
    const base = try root(c);
    var i: usize = path.len;
    while (i > base.len) : (i -= 1) {
        if (path[i - 1] != '/') continue;
        chmod_dir_private(c, path[0 .. i - 1]);
    }
    chmod_dir_private(c, path);
}

fn chmod_dir_private(c: *Ctx, path: []const u8) void {
    if (@import("builtin").os.tag == .windows) return;
    const c_path = c.alloc.allocSentinel(u8, path.len, 0) catch return;
    @memcpy(c_path, path);
    defer c.alloc.free(c_path);
    _ = std.c.chmod(c_path.ptr, 0o700);
}

fn write_executable(c: *Ctx, path: []const u8, bytes: []const u8) !void {
    if (std.fs.path.dirname(path)) |parent| {
        ensure_private_dir(c, parent) catch {};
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

/// A path embedded in a POSIX shell script as a single-quoted string. Client
/// paths come from the environment (`XDG_CONFIG_HOME`, `HOME`); a `$()` or a
/// backtick in there must stay text, not become a command.
fn sh_single_quote(alloc: std.mem.Allocator, path: []const u8) ![]u8 {
    const posix = try std.mem.replaceOwned(u8, alloc, path, "\\", "/");
    return std.mem.replaceOwned(u8, alloc, posix, "'", "'\\''");
}

// ---- tests ------------------------------------------------------------------------

test "registry round-trips through client-instances.toml" {
    const t = std.testing;
    var arena_state = std.heap.ArenaAllocator.init(t.allocator);
    defer arena_state.deinit();
    const text =
        \\[instance.local]
        \\url = "http://127.0.0.1:8081"
        \\
        \\[instance.prod]
        \\url = "https://walgit.example.com"
        \\
    ;
    const doc = try toml.parse(arena_state.allocator(), text);
    const reg = try parse_tables(arena_state.allocator(), "client-instances.toml", doc);
    try t.expectEqual(@as(usize, 2), reg.list.items.len);
    try t.expectEqualStrings("local", reg.list.items[0].name);
    try t.expectEqualStrings("http://127.0.0.1:8081", reg.list.items[0].url);
    try t.expectEqualStrings("https://walgit.example.com", reg.list.items[1].url);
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
    try t.expectError(error.BadRegistry, parse_tables(a, "client-instances.toml", try toml.parse(a, dup)));
    const unknown =
        \\[instance.a]
        \\url = "http://h:1"
        \\port = 1
        \\
    ;
    try t.expectError(error.BadRegistry, parse_tables(a, "client-instances.toml", try toml.parse(a, unknown)));
    const bad_url =
        \\[instance.a]
        \\url = "http://h:1\""
        \\
    ;
    try t.expectError(error.BadRegistry, parse_tables(a, "client-instances.toml", try toml.parse(a, bad_url)));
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
    try t.expect(!valid_segment("../../b/accounts/bob"));
    // Instance names (not account names) must also refuse '.': the registry
    // writes them as bare table keys.
    try t.expect(valid_instance_name("local"));
    try t.expect(valid_instance_name("git-example-com"));
    try t.expect(!valid_instance_name("git.example.com"));
    try t.expect(!valid_instance_name("a.b"));
}

test "urls are validated before they reach the registry or a helper" {
    const t = std.testing;
    try t.expect(valid_url("http://127.0.0.1:8081"));
    try t.expect(valid_url("https://walgit.example.com"));
    try t.expect(!valid_url("http://x\""));
    try t.expect(!valid_url("http://x y"));
    try t.expect(!valid_url("http://x\\"));
    try t.expect(!valid_url("ftp://x"));
    try t.expect(!valid_url("http://"));
}

test "host_root strips the path but keeps scheme and port" {
    const t = std.testing;
    var arena_state = std.heap.ArenaAllocator.init(t.allocator);
    defer arena_state.deinit();
    var c = Ctx{ .alloc = arena_state.allocator(), .io = undefined, .env = undefined };
    try t.expectEqualStrings("http://127.0.0.1:8081", try host_root(&c, "http://127.0.0.1:8081/"));
    try t.expectEqualStrings("https://h.example", try host_root(&c, "https://h.example/owner/repo.git"));
    try t.expectError(error.BadUrl, host_root(&c, "127.0.0.1:8081"));
    try t.expectEqualStrings("http://h:1", try host_root(&c, "http://H:1/x"));
}

test "render round-trips through parse_tables" {
    const t = std.testing;
    var arena_state = std.heap.ArenaAllocator.init(t.allocator);
    defer arena_state.deinit();
    const a = arena_state.allocator();
    var reg = Registry.init(a);
    try reg.list.append(.{ .name = "local", .url = "http://127.0.0.1:8081" });
    try reg.list.append(.{ .name = "prod", .url = "https://w.example" });
    const text = try render(a, &reg);
    const back = try parse_tables(a, "client-instances.toml", try toml.parse(a, text));
    try t.expectEqual(@as(usize, 2), back.list.items.len);
    try t.expectEqualStrings("prod", back.list.items[1].name);
    try t.expectEqualStrings("https://w.example", back.list.items[1].url);
}

test "helper embeds config paths literally (no shell evaluation)" {
    const t = std.testing;
    if (@import("builtin").os.tag == .windows) return error.SkipZigTest;
    var arena_state = std.heap.ArenaAllocator.init(t.allocator);
    defer arena_state.deinit();
    const a = arena_state.allocator();

    const marker = "/tmp/wg-helper-injection-marker";
    var threaded = std.Io.Threaded.init(std.heap.page_allocator, .{});
    defer threaded.deinit();
    const io = threaded.io();
    std.Io.Dir.cwd().deleteFile(io, marker) catch {};
    defer std.Io.Dir.cwd().deleteFile(io, marker) catch {};

    // A config home that would run `touch <marker>` if the helper interpolated
    // it into a double-quoted shell string.
    const evil = try std.fmt.allocPrint(a, "/tmp/wg-helper-home/$(touch {s})", .{marker});
    var env = std.process.Environ.Map.init(a);
    defer env.deinit();
    try env.put("XDG_CONFIG_HOME", evil);
    var c = Ctx{ .alloc = a, .io = io, .env = &env };

    // The literal path is legal on disk; only a shell interprets `$(…)`.
    const token_path = try account_token_path(&c, "a", "default");
    try identity.write_private_file(a, io, token_path, "tok-123\n");

    const script = try helper_script_instance(&c, "http://127.0.0.1:1", "a");
    try t.expect(std.mem.indexOf(u8, script, "D='") != null);
    var count: usize = 0;
    var idx: usize = 0;
    while (std.mem.indexOfPos(u8, script, idx, "$(touch")) |p| {
        count += 1;
        idx = p + 1;
    }
    try t.expectEqual(@as(usize, 1), count);

    const script_path = "/tmp/wg-helper-injection.sh";
    try identity.write_private_file(a, io, script_path, script);
    const script_z = try a.allocSentinel(u8, script_path.len, 0);
    @memcpy(script_z, script_path);
    _ = std.c.chmod(script_z.ptr, 0o755);

    const res = try std.process.run(a, io, .{ .argv = &.{ "/bin/sh", script_path, "get" } });
    const code: u8 = switch (res.term) {
        .exited => |x| x,
        else => 255,
    };
    try t.expectEqual(@as(u8, 0), code);
    try t.expect(std.mem.indexOf(u8, res.stdout, "password=tok-123") != null);
    try t.expectError(error.FileNotFound, std.Io.Dir.cwd().access(io, marker, .{}));
}
