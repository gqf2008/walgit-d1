const std = @import("std");

// wg — the standalone D1 collaboration client (`docs/D1_PROTOCOL.md`).
// Ported from the retired Rust collaboration command families.
pub fn build(b: *std.Build) void {
    const target = b.standardTargetOptions(.{});
    const optimize = b.standardOptimizeOption(.{});

    const exe_mod = b.createModule(.{
        .root_source_file = b.path("src/main.zig"),
        .target = target,
        .optimize = optimize,
        // identity.zig's POSIX mode fallback goes through std.c (Io.File has
        // no chmod lane); musl targets link it statically, the others use the
        // system C runtime. The module flag covers the exe and the tests.
        .link_libc = true,
    });

    const exe = b.addExecutable(.{ .name = "wg", .root_module = exe_mod });
    b.installArtifact(exe);

    const tests = b.addTest(.{ .root_module = exe_mod });
    const run_tests = b.addRunArtifact(tests);
    const test_step = b.step("test", "Run unit tests");
    test_step.dependOn(&run_tests.step);

    // `test-bin` installs that same test artifact as a standalone executable in
    // zig-out/bin/wg-test instead of running it through `zig build test`. Zig
    // 0.17's test runner deadlocks on some hosts (the build step emits nothing
    // and never returns); `just wg-test` builds this binary and runs it
    // directly, while `zig build test` stays available for manual use.
    const install_tests = b.addInstallArtifact(tests, .{ .dest_sub_path = "wg-test" });
    const test_bin_step = b.step("test-bin", "Build the unit-test binary into zig-out/bin/wg-test");
    test_bin_step.dependOn(&install_tests.step);
}
