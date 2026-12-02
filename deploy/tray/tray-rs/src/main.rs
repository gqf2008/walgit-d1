//! walgit-tray — walgit 服务的系统托盘(macOS / Windows / Linux 一套代码)。
//!
//! 菜单:状态行 · 启动/停止 · 版本升级状态行(abb 同款状态机) ·
//!      打开 Web UI · 退出托盘(服务保持运行)。
//! 升级语义:检测每 30 分钟一次(启动 30 秒先查一次);发现新版本后,
//!      **Windows 装机版(安装器目录)免点击自动安装**(检测到 90 秒后触发,
//!      与点击共用同一条管线;被回滚过的版本有栅栏、不再自动重试),
//!      macOS App Bundle 与源码形态仍把菜单行变成「⬆️ 升级到新版本」、
//!      **由用户点击才升级**:ff-merge main → cargo 构建 → 备份 → 停 → 热换 →
//!      健康验证,失败回滚。
//!
//! 服务控制:直接调用安装目录/App Bundle 里的 `walgit service`；程序文件
//!          不复制进 ~/.walgit，状态、配置和日志才属于那里。
//! 健康检查:内置裸 HTTP(loopback),零额外依赖。
//! 打开 Web UI:直接开新页面(三平台一致)。
//! Release 升级:macOS 下载 DMG → 校验 sha256/签名/公证 → 交给
//! release-install.sh 换装回滚;Windows 下载 Inno 安装器 → 交给独立
//! walgit-upgrade-helper 静默安装/健康检查/回滚。
//!
//! 版本比较、release 解析与菜单文本在 `release.rs`(纯函数 + 单测)。

// Windows release 不带控制台:双击静默驻留托盘(debug 构建保留控制台便于排查)。
// 注意 start 引号:cmd 只认双引号,`start "" "url"` 的 "" 是占位标题。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bootstrap;
mod cli_entry;
use walgit_tray::instances;
use walgit_tray::skill;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{TrayIcon, TrayIconBuilder};
use walgit_tray::release::{
    self, upgrade_line, ReleaseInfo, ReleaseTarget, ST_AVAILABLE, ST_CHECKING, ST_CHECK_FAILED,
    ST_FAILED, ST_IDLE, ST_INSTALLING, ST_LATEST,
};
use winit::application::ApplicationHandler;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};

const DEFAULT_LISTEN: &str = "127.0.0.1:8081";
const DEFAULT_RELEASE_API: &str = "https://api.github.com/repos/gqf2008/walgit-d1/releases/latest";
const RELEASE_PAGE_URL: &str = "https://github.com/gqf2008/walgit-d1/releases/latest";
#[cfg(target_os = "windows")]
const WINDOWS_HELPER_EXE: &str = "walgit-upgrade-helper.exe";
#[cfg(target_os = "windows")]
const WINDOWS_INSTALL_MARKER: &str = ".walgit-install";

fn home() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default())
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from(std::env::var("HOME").unwrap_or_default())
    }
}

fn state_dir() -> PathBuf {
    // macOS:WALGIT_STATE_DIR / WALGIT_DEPLOY_DIR 优先(升级 helper 用
    // `open --env WALGIT_DEPLOY_DIR=…` 把新 app 指回同一份状态)。
    #[cfg(target_os = "macos")]
    let dir = bootstrap::state_dir();
    #[cfg(not(target_os = "macos"))]
    let dir = {
        let home = home();
        if home.as_os_str().is_empty() {
            PathBuf::new()
        } else {
            home.join(".walgit")
        }
    };
    dir
}

/// Program location, never the state directory. In a macOS .app this is
/// Contents/Resources/walgit; Windows/Linux installers put it next to the tray.
fn walgit_binary() -> PathBuf {
    if let Ok(path) = std::env::var("WALGIT_BIN") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            #[cfg(target_os = "macos")]
            if let Some(contents) = dir.parent() {
                let bundled = contents.join("Resources").join(exe_name());
                if bundled.is_file() {
                    return bundled;
                }
            }
            let flat = dir.join(exe_name());
            if flat.is_file() {
                return flat;
            }
        }
    }
    home().join(".local/bin").join(exe_name())
}

fn repo_dir() -> PathBuf {
    std::env::var("WALGIT_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            #[cfg(target_os = "macos")]
            {
                PathBuf::from("/Volumes/DataExt/GitHub/walgit")
            }
            #[cfg(not(target_os = "macos"))]
            {
                home().join("walgit-repo")
            }
        })
}

/// 运行中的 App Bundle(`…/walgit-tray.app`)。非 bundle 形态(开发机直接跑
/// target/release/walgit-tray、Windows/Linux 安装目录)返回 None——Release
/// 升级要替换的正是 bundle 本身。
#[cfg(target_os = "macos")]
fn app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    let bundle = contents.parent()?;
    if bundle.extension()? != "app" {
        return None;
    }
    Some(bundle.to_path_buf())
}

/// 托盘/App 版本。macOS 取 bundle 的 `CFBundleShortVersionString`;Windows
/// 优先取测试注入，否则运行安装目录的 `walgit.exe --version`。菜单在没有
/// app 版本时才回退服务版本（见 `App::current_version`）。
fn app_version() -> String {
    #[cfg(target_os = "macos")]
    {
        use walgit_tray::release::parse_bundle_version;

        if let Some(bundle) = app_bundle() {
            if let Ok(plist) = std::fs::read_to_string(bundle.join("Contents/Info.plist")) {
                if let Some(version) = parse_bundle_version(&plist) {
                    return version;
                }
            }
        }
        String::new()
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(version) = std::env::var("WALGIT_APP_VERSION") {
            let version = release::strip_version_prefix(&version);
            if !version.is_empty() {
                return version;
            }
        }
        let bin = walgit_binary();
        let (code, out) = run(None, &bin.to_string_lossy(), &["--version"], &[]);
        if code == 0 {
            return release::parse_tool_version(&out).unwrap_or_default();
        }
        String::new()
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        std::env::var("WALGIT_APP_VERSION").unwrap_or_default()
    }
}

/// 当前平台对应的 Release 资产族。
fn release_target() -> Result<ReleaseTarget, String> {
    #[cfg(target_os = "macos")]
    {
        Ok(ReleaseTarget::Macos)
    }
    #[cfg(target_os = "windows")]
    {
        Ok(ReleaseTarget::Windows)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Err("release updates are not enabled on this platform".into())
    }
}

/// Query one GitHub release endpoint. The asset name is chosen by target and
/// `sha256` is mandatory; a missing digest never falls back to an unverified
/// download.
fn fetch_release(endpoint: &str, label: &str) -> Result<ReleaseInfo, String> {
    use walgit_tray::release::{arch_slug, parse_latest_release};

    let (code, body) = run(
        None,
        "curl",
        &[
            "-fsSL",
            "--retry",
            "2",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: walgit-tray",
            endpoint,
        ],
        &[],
    );
    if code != 0 {
        return Err(format!(
            "{label} lookup failed {}: {}",
            endpoint,
            body.trim().chars().take(160).collect::<String>()
        ));
    }
    parse_latest_release(&body, release_target()?, arch_slug())
}

/// GitHub latest release(或 `WALGIT_RELEASE_FIXTURE` 指向的本地 JSON)。
fn latest_release() -> Result<ReleaseInfo, String> {
    use walgit_tray::release::{arch_slug, parse_latest_release};

    if let Ok(fixture) = std::env::var("WALGIT_RELEASE_FIXTURE") {
        if !fixture.is_empty() {
            let body = std::fs::read_to_string(&fixture)
                .map_err(|e| format!("cannot read fixture {fixture}: {e}"))?;
            return parse_latest_release(&body, release_target()?, arch_slug());
        }
    }
    let endpoint =
        std::env::var("WALGIT_RELEASE_API").unwrap_or_else(|_| DEFAULT_RELEASE_API.to_string());
    fetch_release(&endpoint, "latest")
}

/// The installer for the currently installed version, used only for rollback.
/// This is deliberately a fresh API lookup: an installer kept inside the
/// version being replaced would already have lost the rollback copy.
#[cfg(target_os = "windows")]
fn release_for_version(version: &str) -> Result<ReleaseInfo, String> {
    use walgit_tray::release::{arch_slug, parse_latest_release};

    if let Ok(fixture) = std::env::var("WALGIT_ROLLBACK_RELEASE_FIXTURE") {
        if !fixture.is_empty() {
            let body = std::fs::read_to_string(&fixture)
                .map_err(|e| format!("cannot read rollback fixture {fixture}: {e}"))?;
            return parse_latest_release(&body, release_target()?, arch_slug());
        }
    }
    let version = release::strip_version_prefix(version);
    let endpoint = if let Ok(endpoint) = std::env::var("WALGIT_RELEASE_TAG_API") {
        endpoint
    } else {
        let base =
            std::env::var("WALGIT_RELEASE_API").unwrap_or_else(|_| DEFAULT_RELEASE_API.to_string());
        let prefix = base.strip_suffix("/latest").ok_or_else(|| {
            format!("cannot derive tag release endpoint from {base}; set WALGIT_RELEASE_TAG_API")
        })?;
        format!("{prefix}/tags/v{version}")
    };
    fetch_release(&endpoint, "release")
}

/// 检测结果:菜单状态机据此选「下载并升级(Release)」还是「从源码升级」。
#[derive(Debug, Clone)]
enum Detected {
    Nothing,
    Source(String),
    Failed,
    Release(ReleaseInfo),
}

/// 源码仓库是否可做源码升级。
fn has_source_repo() -> bool {
    repo_dir().join(".git").exists()
}

/// Normalize a Windows path for case-insensitive, separator-insensitive
/// comparison. Kept platform-neutral so the install-layout predicate is tested
/// on every CI leg.
#[cfg(any(target_os = "windows", test))]
fn normalize_windows_path(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

/// Windows installer locations that are release-managed. The current installer
/// uses `%LOCALAPPDATA%\\Programs\\walgit`; the older `%USERPROFILE%\\walgit`
/// remains recognized because the installer explicitly migrates that layout.
#[cfg(any(target_os = "windows", test))]
fn windows_install_dir_matches(
    dir: &std::path::Path,
    local_app_data: Option<&str>,
    user_profile: Option<&str>,
) -> bool {
    let dir = normalize_windows_path(dir);
    let mut candidates = Vec::new();
    if let Some(base) = local_app_data.filter(|base| !base.is_empty()) {
        candidates.push(std::path::Path::new(base).join("Programs").join("walgit"));
    }
    if let Some(base) = user_profile.filter(|base| !base.is_empty()) {
        candidates.push(std::path::Path::new(base).join("walgit"));
    }
    candidates
        .iter()
        .any(|candidate| normalize_windows_path(candidate) == dir)
}

#[cfg(target_os = "windows")]
fn windows_install_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let local = std::env::var("LOCALAPPDATA").ok();
    let profile = std::env::var("USERPROFILE").ok();
    let managed = windows_install_dir_matches(dir, local.as_deref(), profile.as_deref())
        || dir.join(WINDOWS_INSTALL_MARKER).is_file();
    managed.then(|| dir.to_path_buf())
}

/// Whether the running tray is a release-managed installation. macOS uses the
/// App Bundle shape; Windows uses the installer directory. A source checkout
/// therefore stays on the source-upgrade path on both platforms.
fn release_channel() -> bool {
    #[cfg(target_os = "macos")]
    {
        app_bundle().is_some()
    }
    #[cfg(target_os = "windows")]
    {
        windows_install_dir().is_some()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

/// Detect an available update. Installed Release builds do not need a source
/// checkout; a release lookup failure falls back to source only when that
/// checkout exists.
fn detected_update() -> Detected {
    // 每条检测都留痕:菜单为什么写「可升级/已最新」要能从 tray.log 倒推,
    // 否则现场只能猜(原 Swift 托盘同样打 detect 行)。
    if release_channel() {
        let app = app_version();
        let current = if app.is_empty() {
            service_version()
        } else {
            app
        };
        if current.is_empty() {
            log_line("detect: current app version is unknown");
            if !has_source_repo() {
                return Detected::Failed;
            }
        } else {
            match latest_release() {
                Ok(info) => {
                    let newer = release::is_version_newer(&info.version, &current);
                    log_line(&format!(
                        "detect: app={current} release=v{} → {}",
                        info.version,
                        if newer { "available" } else { "up-to-date" }
                    ));
                    return if newer {
                        Detected::Release(info)
                    } else {
                        Detected::Nothing
                    };
                }
                Err(reason) => {
                    log_line(&format!(
                        "detect: app={current} release unavailable ({reason})"
                    ));
                    if !has_source_repo() {
                        return Detected::Failed;
                    }
                }
            }
        }
    }
    if !has_source_repo() {
        log_line(&format!(
            "detect: source=none(无仓库 {})",
            repo_dir().display()
        ));
        return Detected::Failed;
    }
    let repo = repo_dir();
    let (fc, fout) = run(Some(&repo), "git", &["fetch", "origin", "main"], &[]);
    if fc != 0 {
        log_line(&format!(
            "detect: source fetch failed {}",
            fout.trim().chars().take(160).collect::<String>()
        ));
        return Detected::Failed;
    }
    let (c1, lout) = run(Some(&repo), "git", &["rev-parse", "HEAD"], &[]);
    let (c2, rout) = run(Some(&repo), "git", &["rev-parse", "origin/main"], &[]);
    let local = lout.trim().to_string();
    let remote = rout.trim().to_string();
    if c1 != 0 || c2 != 0 || local.is_empty() || remote.is_empty() {
        log_line("detect: source skip(git failed)");
        return Detected::Failed;
    }
    let short = |sha: &str| sha[..7.min(sha.len())].to_string();
    log_line(&format!(
        "detect: local={} remote={} → {}",
        short(&local),
        short(&remote),
        if local == remote {
            "up-to-date"
        } else {
            "available"
        }
    ));
    if local == remote {
        return Detected::Nothing;
    }
    Detected::Source(short(&remote))
}

/// 每次检测启动都分配递增 generation。自动检测和点击重试可能并发,
/// 事件循环只接受最新 generation 的结果,晚到的旧结果不得覆盖新结果。
#[derive(Default)]
struct DetectEpoch {
    next: u64,
    latest: u64,
}

impl DetectEpoch {
    fn start(&mut self) -> u64 {
        self.next += 1;
        self.latest = self.next;
        self.latest
    }

    /// 作废当前这一代检测。进入升级时调用,让升级前发出的结果永久失效。
    fn invalidate(&mut self) {
        self.next += 1;
        self.latest = self.next;
    }

    fn accepts(&self, generation: u64, busy: u8) -> bool {
        busy != 2 && generation == self.latest
    }
}

/// 自动检测只在空闲且没有需要用户处理的终止状态时触发。升级失败必须
/// 停在 ST_FAILED,不能被定时器悄悄翻回「可升级/已最新」。
fn auto_detect_allowed(busy: u8, state: u8) -> bool {
    busy == 0 && !matches!(state, ST_CHECKING | ST_INSTALLING | ST_FAILED)
}

/// Delay between detecting a release and installing it unattended. Long enough
/// that a logon-time detection cannot yank the tray out from under the user's
/// first minute of work; the 5 s status poll is what makes the deadline fire.
const AUTO_INSTALL_DELAY: Duration = Duration::from_secs(90);

/// Is installing a detected release without a click allowed?
///
/// Windows only, and only for a release-managed installation: the install goes
/// through the verified installer + helper path, which already stops/starts the
/// service, health-checks the new version and rolls back. macOS keeps the click
/// (its swap replaces the App Bundle) and a source checkout keeps the click (it
/// would rebuild). `WALGIT_AUTO_UPGRADE=0|1` overrides the default — `0` pins a
/// machine, `1` is the test/CI seam.
fn auto_install_allowed(windows: bool, release_install: bool, override_: Option<&str>) -> bool {
    if !windows {
        return false;
    }
    match override_ {
        Some("0") => false,
        Some("1") => true,
        _ => release_install,
    }
}

fn auto_install_enabled() -> bool {
    auto_install_allowed(
        cfg!(target_os = "windows"),
        release_channel(),
        std::env::var("WALGIT_AUTO_UPGRADE").ok().as_deref(),
    )
}

fn auto_install_delay() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("WALGIT_AUTO_UPGRADE_DELAY_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
    {
        return Duration::from_millis(ms);
    }
    AUTO_INSTALL_DELAY
}

/// macOS Release 升级:下载 DMG → 校验 sha256 → 挂载 → 校验签名/公证/版本
/// → 交给 `release-install.sh` 换装(它等托盘退出,失败回滚)。
/// 成功返回后调用方立即退出托盘进程,把 bundle 让给辅助脚本。
#[cfg(target_os = "macos")]
fn release_upgrade(report: &dyn Fn(String), release: &ReleaseInfo) -> Result<String, String> {
    use walgit_tray::release::parse_bundle_version;

    let bundle =
        app_bundle().ok_or_else(|| "不是 App Bundle 安装,无法走 Release 升级".to_string())?;
    let cache = home().join("Library/Caches/walgit");
    std::fs::create_dir_all(&cache).map_err(|e| format!("创建缓存目录失败: {e}"))?;
    let dmg = cache.join(&release.asset.name);
    let _ = std::fs::remove_file(&dmg);

    report("下载安装包…".into());
    let (code, out) = run(
        None,
        "curl",
        &[
            "-fL",
            "--retry",
            "2",
            "--connect-timeout",
            "10",
            "--max-time",
            "600",
            "-o",
            &dmg.to_string_lossy(),
            &release.asset.url,
        ],
        &[],
    );
    if code != 0 {
        return Err(format!("下载安装包失败: {}", tail(&out, 200)));
    }

    report("校验安装包…".into());
    let got = walgit_tray::upgrade_helper::sha256_file(&dmg)?;
    if got != release.asset.sha256 {
        return Err("SHA-256 校验失败".into());
    }

    let mount = cache.join(format!("mount-{}-{}", release.version, std::process::id()));
    let _ = std::fs::remove_dir_all(&mount);
    std::fs::create_dir_all(&mount).map_err(|e| format!("创建挂载点失败: {e}"))?;
    let mount_text = mount.to_string_lossy().to_string();
    let dmg_text = dmg.to_string_lossy().to_string();
    let (code, out) = run(
        None,
        "hdiutil",
        &[
            "attach",
            "-nobrowse",
            "-readonly",
            "-mountpoint",
            &mount_text,
            &dmg_text,
        ],
        &[],
    );
    if code != 0 {
        return Err(format!("挂载 DMG 失败: {}", tail(&out, 200)));
    }
    let mut mount_guard = MountGuard::new(mount_text.clone());

    let staged = mount.join("walgit-tray.app");
    let staged_text = staged.to_string_lossy().to_string();
    let verify = (|| -> Result<(), String> {
        let plist = std::fs::read_to_string(staged.join("Contents/Info.plist"))
            .map_err(|e| format!("DMG 内 app 版本不可读: {e}"))?;
        let version =
            parse_bundle_version(&plist).ok_or_else(|| "DMG 内 app 版本不可读".to_string())?;
        if version != release::strip_version_prefix(&release.version) {
            return Err(format!(
                "DMG 内 app 版本不匹配(包内 {version},release {})",
                release.version
            ));
        }
        let (code, out) = run(
            None,
            "codesign",
            &["--verify", "--deep", "--strict", &staged_text],
            &[],
        );
        if code != 0 {
            return Err(format!("DMG 内 app 签名校验失败: {}", tail(&out, 200)));
        }
        let (code, out) = run(
            None,
            "spctl",
            &["--assess", "--type", "execute", &staged_text],
            &[],
        );
        if code != 0 {
            return Err(format!("DMG 内 app 公证校验失败: {}", tail(&out, 200)));
        }
        Ok(())
    })();
    verify?;

    report("换装中…".into());
    let script = bundle.join("Contents/Resources/release-install.sh");
    if !script.is_file() {
        return Err("缺少 release-install.sh".into());
    }
    let _ = std::fs::create_dir_all(state_dir());
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir().join("tray.log"))
        .map_err(|e| format!("打开升级日志失败: {e}"))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("打开升级日志失败: {e}"))?;
    let mut cmd = std::process::Command::new("/bin/bash");
    cmd.arg(&script)
        .arg(&dmg)
        .arg(&mount)
        .arg(&bundle)
        .arg(&release.version)
        .arg(std::process::id().to_string())
        .env("WALGIT_DEPLOY_DIR", state_dir())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_err));
    cmd.spawn()
        .map_err(|e| format!("启动升级辅助脚本失败: {e}"))?;
    // 换装脚本接管挂载点(它会 detach),从这里起不再由我们卸载。
    mount_guard.disarm();
    log_line(&format!(
        "release: updater spawned for v{}",
        release.version
    ));
    Ok(format!("v{}", release.version))
}

/// Download and verify one release asset into the update staging directory.
#[cfg(target_os = "windows")]
fn download_release_asset(
    report: &dyn Fn(String),
    directory: &std::path::Path,
    release: &ReleaseInfo,
) -> Result<PathBuf, String> {
    let path = directory.join(&release.asset.name);
    report(format!("下载安装包 v{}…", release.version));
    let path_text = path.to_string_lossy().to_string();
    let (code, out) = run(
        None,
        "curl",
        &[
            "-fL",
            "--retry",
            "2",
            "--connect-timeout",
            "10",
            "--max-time",
            "600",
            "-o",
            &path_text,
            &release.asset.url,
        ],
        &[],
    );
    if code != 0 {
        return Err(format!("下载安装包失败: {}", tail(&out, 200)));
    }
    report("校验安装包…".into());
    let got = walgit_tray::upgrade_helper::sha256_file(&path)?;
    if got != release.asset.sha256 {
        return Err(format!("SHA-256 校验失败: {}", release.asset.name));
    }
    Ok(path)
}

/// Windows Release upgrade: download the new and rollback installers, copy the
/// helper out of the installation directory, then hand the sequence to it. The
/// tray exits immediately after the helper is running so the installer can
/// replace both tray and service binaries.
#[cfg(target_os = "windows")]
fn release_upgrade_windows(
    report: &dyn Fn(String),
    release: &ReleaseInfo,
) -> Result<String, String> {
    let install =
        windows_install_dir().ok_or_else(|| "不是安装器布局,无法走 Release 升级".to_string())?;
    let app = app_version();
    let current = if app.is_empty() {
        service_version()
    } else {
        app
    };
    let current = release::strip_version_prefix(&current);
    if current.is_empty() {
        return Err("无法读取当前版本,拒绝在无法回滚时升级".into());
    }
    if !release::is_version_newer(&release.version, &current) {
        return Err(format!(
            "release v{} 不比当前 v{current} 新",
            release.version
        ));
    }

    let update = state_dir()
        .join("update")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&update).map_err(|e| format!("创建升级目录失败: {e}"))?;
    let new_installer = download_release_asset(report, &update, release)?;

    report("准备回滚包…".into());
    let rollback = release_for_version(&current)?;
    if release::strip_version_prefix(&rollback.version) != current {
        return Err(format!(
            "回滚资产版本不匹配(需要 {current},release 为 {})",
            rollback.version
        ));
    }
    let rollback_installer = download_release_asset(report, &update, &rollback)?;

    let helper_source = install.join(WINDOWS_HELPER_EXE);
    if !helper_source.is_file() {
        return Err(format!("缺少升级 helper: {}", helper_source.display()));
    }
    let helper = update.join(format!(
        "walgit-upgrade-helper-{}-{}.exe",
        release.version,
        std::process::id()
    ));
    std::fs::copy(&helper_source, &helper).map_err(|e| format!("复制升级 helper 失败: {e}"))?;

    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir().join("tray.log"))
        .map_err(|e| format!("打开升级日志失败: {e}"))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("打开升级日志失败: {e}"))?;
    let mut cmd = std::process::Command::new(&helper);
    cmd.arg("--new-installer")
        .arg(&new_installer)
        .arg("--rollback-installer")
        .arg(&rollback_installer)
        .arg("--new-sha256")
        .arg(&release.asset.sha256)
        .arg("--rollback-sha256")
        .arg(&rollback.asset.sha256)
        .arg("--target-version")
        .arg(&release.version)
        .arg("--rollback-version")
        .arg(&current)
        .arg("--install-dir")
        .arg(&install)
        .arg("--state-dir")
        .arg(state_dir())
        .arg("--update-dir")
        .arg(&update)
        .arg("--log")
        .arg(state_dir().join("tray.log"))
        .arg("--tray-pid")
        .arg(std::process::id().to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_err));
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn()
        .map_err(|e| format!("启动升级 helper 失败: {e}"))?;
    log_line(&format!(
        "release: windows updater spawned for v{}",
        release.version
    ));
    Ok(format!("v{}", release.version))
}

/// attach 成功后,任何返回路径都必须 detach——用 RAII 而不是在每个 `?`/`return`
/// 前手写一次(审查指出:`OpenOptions::open` / `spawn` 的失败分支漏了 detach)。
/// 交棒给 `release-install.sh` 前 `disarm()`:换装脚本自己负责卸载。
#[cfg(target_os = "macos")]
struct MountGuard {
    mount: String,
    armed: bool,
}

#[cfg(target_os = "macos")]
impl MountGuard {
    fn new(mount: String) -> Self {
        Self { mount, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

#[cfg(target_os = "macos")]
impl Drop for MountGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = run(None, "hdiutil", &["detach", &self.mount], &[]);
        }
    }
}

/// 错误串只带尾部若干字符:命令输出可能很长,菜单/日志只需要线索。
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn tail(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    let skip = trimmed.chars().count().saturating_sub(max);
    trimmed.chars().skip(skip).collect()
}

fn exe_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "walgit.exe"
    } else {
        "walgit"
    }
}

fn log_line(s: &str) {
    let dir = state_dir();
    // home 缺失时退化为相对路径——宁可丢日志也不在 CWD/System32 下建杂散目录
    if dir.as_os_str().is_empty() {
        return;
    }
    // 部署目录首次运行可能不存在:建出来,否则日志被 OpenOptions 静默丢弃。
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("tray.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "[{s}]");
    }
}

// ---------- 裸 HTTP ----------

/// 部署目录 walgit.toml 的行扫描解析 → (listen, backend, memory_intentional)。注释行跳过;
/// 找不到/解析失败回退默认。简单位扫描即可——`listen` 只在 [server] 节、
/// `backend` 只在 [store] 节出现(#73:托盘探活与配置同源,用户改 listen
/// 不再使状态行恒「已停止」、升级健康验证恒失败)。
fn deploy_config() -> (String, String, bool) {
    let path = state_dir().join("walgit.toml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return (DEFAULT_LISTEN.to_string(), String::new(), false);
    };
    let mut listen = String::new();
    let mut backend = String::new();
    let mut intentional = false;
    for line in text.lines() {
        // TOML 行尾注释(#115 审查修正):仓库模板全是
        // `listen = "127.0.0.1:8081"  # 注释` 风格,不剥则解析恒落空。
        // listen/backend 的值不可能含 #,split 安全。
        let t = line.trim().split('#').next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        if let Some(v) = t
            .strip_prefix("listen = \"")
            .and_then(|s| s.strip_suffix('"'))
        {
            listen = v.to_string();
        } else if let Some(v) = t
            .strip_prefix("backend = \"")
            .and_then(|s| s.strip_suffix('"'))
        {
            backend = v.to_string();
        } else if t.starts_with("memory_backend_intentional = ") {
            intentional = t.ends_with("true");
        }
    }
    if listen.is_empty() {
        listen = DEFAULT_LISTEN.to_string();
    }
    (listen, backend, intentional)
}

/// 返回 healthz 响应体(含 version 字段);服务不在时 None。
fn healthz() -> Option<String> {
    let (host, _, _) = deploy_config();
    healthz_at(&host)
}

/// One `/healthz` probe of a concrete `host:port` (an instance's address).
fn healthz_at(host: &str) -> Option<String> {
    let mut stream = TcpStream::connect(host).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    // [::1]:8081 的 IPv6 括号形式:取 ] 前的部分当 Host。
    let hostname = host
        .trim_start_matches('[')
        .split([']', ':'])
        .next()
        .unwrap_or("localhost");
    write!(
        stream,
        "GET /healthz HTTP/1.1\r\nHost: {hostname}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf).ok()?;
    let body = buf.split_once("\r\n\r\n")?.1;
    body.contains("ok").then(|| body.trim().to_string())
}

/// Is something *listening* on the configured address? That is **liveness** —
/// "the service is started" — and it is what the start/stop rows follow.
/// `/healthz` answering is a different fact (see [`healthz`]): a started server
/// that is still warming up, or one that is wedged, must not be reported as
/// stopped, and nothing about the verbs may depend on it.
fn port_open() -> bool {
    let (host, _, _) = deploy_config();
    let target = match host.strip_prefix("0.0.0.0:") {
        Some(rest) => format!("127.0.0.1:{rest}"),
        None => host,
    };
    TcpStream::connect(&target).is_ok()
}

/// 从 healthz 响应体提取 `version` 字段(与 release-install.sh 的
/// `health_version` 同口径)。用 JSON 解析而不是字符串包含:v0.5.1 不能匹配
/// v0.5.10,排版带空格(手写/再序列化过的 JSON)也要能读。
fn version_of(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body.trim())
        .ok()
        .and_then(|v| {
            v.get("version")
                .and_then(|s| s.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

// ---------- shell ----------

// POSIX sh:open / xdg-open / kill 仍走字符串(真 sh
// 认单引号);Windows 一律走 run() 的 argv 直传,不过 shell。
#[cfg(not(target_os = "windows"))]
fn sh(cmd: &str) -> (i32, String) {
    match std::process::Command::new("sh")
        .arg("-lc")
        .arg(cmd)
        .output()
    {
        Ok(o) => (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr),
        ),
        Err(e) => (-1, format!("{e}")),
    }
}

/// 起子进程的统一入口:argv 直传,**不拼 shell 字符串**——Rust std 会给含
/// 空格/引号的参数做 MSVCRT 式转义,而 cmd 的 /C 只剥最外层一对引号,两者
/// 规则互不兼容:嵌套引号全灭(`start "" "x"` 挂起、`set "VAR=v"&&` 变垃圾
/// 变量),cmd 又从不认单引号(`git -C 'x'` fatal)。Windows 侧加
/// CREATE_NO_WINDOW:GUI 进程每 spawn 一个控制台程序(cmd/git/taskkill)
/// 不带它就闪一次黑窗。环境变量经 .env() 传,不经 `set`。
fn run(
    dir: Option<&std::path::Path>,
    program: &str,
    args: &[&str],
    envs: &[(&str, &str)],
) -> (i32, String) {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.output() {
        Ok(o) => (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr),
        ),
        Err(e) => (-1, format!("{e}")),
    }
}

/// Like [`run`], but returns **stdout only**. Machine-parsed output (the
/// instance registry JSON) must not be corrupted by a warning the CLI printed
/// on stderr — a single `[mcp]` deprecation line used to make the tray show
/// zero instances (I9).
fn run_stdout(program: &str, args: &[&str]) -> (i32, String) {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.output() {
        Ok(o) => (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).to_string(),
        ),
        Err(e) => (-1, format!("{e}")),
    }
}

/// Per-instance menu rows kept for live refresh (I4/I5): status text, and the
/// start/stop rows that must be disabled while another action is in flight.
struct InstanceHandle {
    row: instances::Row,
    status: MenuItem,
    /// One verb row, labelled with the action a click will take (启动/停止),
    /// decided from a live probe on every rebuild.
    toggle: MenuItem,
    web: MenuItem,
    log: MenuItem,
}

/// What `apply_note` must do given the current row state. Pure, so the
/// pending→failure transition that regressed is pinned by a test (F-A).
#[derive(Debug, Clone, PartialEq, Eq)]
enum NoteAction {
    /// The row does not exist and none is wanted.
    Keep,
    /// Create the row (the menu layout changes).
    Show(String),
    /// The row exists; replace its text.
    Update(String),
    /// Remove the row (the menu layout changes).
    Hide,
}

fn note_action(
    shown: bool,
    current: &str,
    pending: &str,
    service_note: &str,
) -> NoteAction {
    match (shown, tray_note(pending, service_note)) {
        (false, None) => NoteAction::Keep,
        (false, Some(t)) => NoteAction::Show(t),
        (true, None) => NoteAction::Hide,
        (true, Some(t)) if t != current => NoteAction::Update(t),
        (true, Some(_)) => NoteAction::Keep,
    }
}

/// One short state for the whole pack, for the install row.
fn skill_state_of(results: &[skill::SkillResult]) -> String {
    use skill::Outcome;
    if results.is_empty() {
        return "未检查".to_string();
    }
    let mut installed = false;
    let mut updated = false;
    let mut conflict = false;
    let mut copied = false;
    let mut error = false;
    let mut current = 0usize;
    for r in results {
        if r.file.is_err() || r.link.is_err() {
            error = true;
            continue;
        }
        if r.is_conflict() {
            conflict = true;
        }
        if matches!(&r.link, Ok(skill::LinkOutcome::Copied)) {
            copied = true;
        }
        match &r.file {
            Ok(Outcome::Installed) => installed = true,
            Ok(Outcome::Updated | Outcome::Migrated) => updated = true,
            Ok(Outcome::UpToDate) => current += 1,
            _ => {}
        }
    }
    if error {
        "安装失败"
    } else if conflict {
        "有用户修改"
    } else if copied {
        if installed {
            "已安装(副本)"
        } else if updated {
            "已更新(副本)"
        } else {
            "副本同步"
        }
    } else if installed {
        "已安装"
    } else if updated {
        "已更新"
    } else if current == results.len() {
        "已是最新"
    } else {
        "未检查"
    }
    .to_string()
}

/// The tray-level note row: what is happening / what failed, in one line.
/// Empty when idle (no row at all — the menu is unchanged).
fn tray_note(pending: &str, service_note: &str) -> Option<String> {
    if !pending.is_empty() {
        return Some(sanitize_note(&format!("{pending}…")));
    }
    if !service_note.is_empty() {
        return Some(sanitize_note(service_note));
    }
    None
}

/// Notes can carry CLI output: strip control characters, collapse whitespace
/// and cap the length so one failure cannot swallow the menu (F9).
fn sanitize_note(raw: &str) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for ch in raw.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if ch == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(ch);
        if out.chars().count() >= 200 {
            out.push('…');
            break;
        }
    }
    out.trim().to_string()
}

/// Windows menus treat `&` as a mnemonic; dynamic text must escape it.
fn menu_text(s: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        return s.replace('&', "&&");
    }
    #[cfg(not(target_os = "windows"))]
    s.to_string()
}

/// The migration is only safe when the legacy server is really gone before the
/// instance claims the port; otherwise the instance would "start" on top of a
/// process it cannot stop.
#[cfg(not(target_os = "windows"))]
fn import_gate(stop: Result<(), String>, port_still_open: bool) -> Result<(), String> {
    if let Err(e) = stop {
        return Err(format!("停止旧服务失败: {e}"));
    }
    if port_still_open {
        return Err("旧服务仍在监听；先手动停止它再导入".to_string());
    }
    Ok(())
}

/// Build the whole menu from the registry. Every instance is a submenu with
/// the same four rows; no instance is privileged. An empty registry offers to
/// import the legacy single-instance config (`<state dir>/walgit.toml`) once,
/// or says how to register one.
fn build_menu(
    note: Option<&str>,
    skill_state: &str,
    skill_auto: bool,
) -> MenuBundle {
    let menu = Menu::new();
    let mut handles = Vec::new();
    let mut note_item = None;
    if let Some(note) = note {
        let item = MenuItem::with_id("tray-note", menu_text(note), false, None);
        let _ = menu.append_items(&[&item, &PredefinedMenuItem::separator()]);
        note_item = Some(item);
    }
    let rows = instance_rows();
    match rows {
        Err(e) => {
            let item =
                MenuItem::with_id("registry-broken", menu_text(&e.menu_text()), false, None);
            let _ = menu.append(&item);
        }
        Ok(rows) if rows.is_empty() => {
            #[cfg(target_os = "windows")]
            let hint = "未登记实例 — Windows 暂不支持按实例启停";
            #[cfg(not(target_os = "windows"))]
            let hint = "未登记实例 — walgit instance add <name> --config-file <toml>";
            let item = MenuItem::with_id("no-instances", hint, false, None);
            let _ = menu.append(&item);
        }
        Ok(rows) => {
        for row in rows {
            let title = match row
                .listen
                .as_deref()
                .and_then(instances::probe_target)
            {
                Some(a) => format!("{} — {}", row.name, a),
                None => format!("{} — 配置不可用", row.name),
            };
            let sub = Submenu::new(menu_text(&title), true);
            let status = MenuItem::with_id(
                format!("inst-status:{}", row.name),
                menu_text(&row.status_text(false, false)),
                false,
                None,
            );
            let toggle = MenuItem::with_id(
                instances::item_id("toggle", &row.name),
                "启动",
                true,
                None,
            );
            let web = MenuItem::with_id(
                instances::item_id("web", &row.name),
                "打开 Web UI",
                row.listen.is_some(),
                None,
            );
            let log = MenuItem::with_id(
                instances::item_id("log", &row.name),
                "打开日志",
                !row.log.is_empty(),
                None,
            );
            let _ = sub.append_items(&[&status, &toggle, &web, &log]);
            let _ = menu.append(&sub);
            handles.push(InstanceHandle {
                row,
                status,
                toggle,
                web,
                log,
            });
        }
        }
    }
    let _ = menu.append(&PredefinedMenuItem::separator());
    let install_skill = MenuItem::with_id(
        "install-skill",
        menu_text(&format!("安装/更新技能包 · {skill_state}")),
        true,
        None,
    );
    let toggle_skill = MenuItem::with_id(
        "toggle-skill-auto",
        if skill_auto {
            "停止自动安装技能包"
        } else {
            "恢复自动安装技能包"
        },
        true,
        None,
    );
    let _ = menu.append_items(&[&install_skill, &toggle_skill]);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let upgrade = MenuItem::with_id("upgrade", "版本 … · 检查更新…", true, None);
    let release_page =
        MenuItem::with_id("open-release-page", "打开下载页面（Release）", true, None);
    let _ = menu.append_items(&[&upgrade, &release_page]);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let quit = MenuItem::with_id("quit", "退出托盘(服务保持运行)", true, None);
    let _ = menu.append(&quit);
    MenuBundle {
        menu,
        instances: handles,
        note: note_item,
        install_skill,
        toggle_skill,
        upgrade,
        quit,
    }
}

// ---------- macOS reopen 钩子(#200, D63) ----------

/// `open -a walgit-tray`（Dock 图标已按 D63 移除）→ 打开 Web UI。
///
/// 一个已在运行的 app 被“再次打开”时，macOS 把这件事投递给**应用 delegate** 的
/// `applicationShouldHandleReopen:hasVisibleWindows:`；winit 持有 delegate 且不实现也不
/// 转发它，而替换 winit 的 delegate 会破坏事件循环。所以启动时（主线程、事件循环开始
/// 前）往 **winit 的 delegate 类**上注入这一个方法：
///
/// * 注入前先 `class_getInstanceMethod` 检查：已存在（例如未来的 winit 实现了它）就跳过，
///   **绝不覆盖**别人的实现；
/// * 注入的选择子 winit 未实现，因此不改变 winit 的任何行为；
/// * 类型编码按当前目标的 `BOOL` 生成（arm64 是 `B`、x86_64 是 `c` —— 硬编码任何一个都会
///   在另一个架构上伪造方法元数据）；
/// * 任何一步失败只记日志，不 panic：托盘主体功能不依赖它。
#[cfg(target_os = "macos")]
fn install_dock_reopen_hook() {
    use objc2::encode::Encode;
    use objc2::runtime::{AnyObject, Bool, Sel};
    use objc2::sel;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::MainThreadMarker;

    /// The delegate callback: open the Web UI when the app is asked to reopen
    /// (`open -a walgit-tray`; there is no Dock icon since D63). `false` = "I
    /// handled it, there is no window to show" (this app has no windows).
    unsafe extern "C" fn should_handle_reopen(
        _this: &AnyObject,
        _cmd: Sel,
        _sender: *mut AnyObject,
        _has_visible_windows: Bool,
    ) -> Bool {
        log_line("reopen: opening the Web UI");
        open_preferred_web();
        Bool::NO
    }

    let Some(mtm) = MainThreadMarker::new() else {
        log_line("reopen: hook skipped (not on the main thread)");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: main thread (MainThreadMarker above) and the app exists.
    let Some(delegate) = (unsafe { app.delegate() }) else {
        log_line("reopen: hook skipped (no NSApplication delegate)");
        return;
    };
    let delegate_ptr: *const AnyObject = std::ptr::from_ref(&*delegate).cast();
    let class_ptr = unsafe { objc2::ffi::object_getClass(delegate_ptr.cast()) };
    if class_ptr.is_null() {
        log_line("reopen: hook skipped (delegate has no class)");
        return;
    }
    let selector = sel!(applicationShouldHandleReopen:hasVisibleWindows:);
    if !unsafe { objc2::ffi::class_getInstanceMethod(class_ptr, selector.as_ptr()) }.is_null() {
        log_line("reopen: hook skipped (the delegate already implements it)");
        return;
    }
    // `BOOL` is `B` on aarch64 and `c` on x86_64: take it from the type itself
    // instead of hardcoding either.
    let bool_encoding = Bool::ENCODING.to_string();
    let Ok(types) = std::ffi::CString::new(format!("{bool_encoding}@:@{bool_encoding}")) else {
        log_line("reopen: hook skipped (bad type encoding)");
        return;
    };
    // SAFETY: the selector is absent (checked above), so this cannot shadow an
    // existing implementation; the signature matches the documented AppKit
    // method for this target's BOOL; and this runs on the main thread before the
    // event loop starts dispatching.
    let added = unsafe {
        let imp: objc2::ffi::IMP = Some(std::mem::transmute::<
            unsafe extern "C" fn(&AnyObject, Sel, *mut AnyObject, Bool) -> Bool,
            unsafe extern "C" fn(),
        >(should_handle_reopen));
        objc2::ffi::class_addMethod(class_ptr.cast_mut(), selector.as_ptr(), imp, types.as_ptr())
    };
    log_line(&format!(
        "reopen: hook installed={added} on the winit delegate class"
    ));

    // `WALGIT_REOPEN_SELFTEST=1`: prove the injected method is callable without a
    // window server (CI has nothing to click). This invokes exactly the IMP
    // AppKit calls on a reopen, then leaves before the event loop.
    if std::env::var("WALGIT_REOPEN_SELFTEST").as_deref() != Ok("1") {
        return;
    }
    // `ffi::BOOL` is `bool` on arm64 but `i8` on x86_64: go through `Bool`
    // instead of a bare `!` (which does not compile on the latter).
    if Bool::from_raw(added).is_false() {
        log_line("reopen: selftest skipped (the method was not added)");
        return;
    }
    // SAFETY: the selector exists with this exact signature (we just added it,
    // verified above); no other thread is messaging the delegate yet.
    let raw: unsafe extern "C" fn() = objc2::ffi::objc_msgSend;
    let send: unsafe extern "C" fn(*const AnyObject, Sel, *const AnyObject, Bool) -> Bool =
        unsafe { std::mem::transmute(raw) };
    let handled = unsafe {
        send(
            delegate_ptr,
            selector,
            std::ptr::from_ref(&*app).cast(),
            Bool::NO,
        )
    };
    println!("reopen-selftest handled={}", handled.as_bool());
    std::process::exit(0);
}

// ---------- 实例(多实例托盘) ----------

/// The registered instances, read through the CLI (the registry's one parser).
/// A failure is logged and yields no rows: a broken registry must not keep the
/// tray from starting.
/// Why the registry could not be read (typed, so the menu does not have to
/// string-match the cause — F-D).
#[derive(Debug, Clone, PartialEq, Eq)]
enum RegistryError {
    MissingBinary(String),
    Command(String),
    Parse(String),
}

impl RegistryError {
    fn menu_text(&self) -> String {
        match self {
            RegistryError::MissingBinary(p) => format!("找不到 walgit 二进制 — {p}"),
            RegistryError::Command(e) | RegistryError::Parse(e) => {
                format!("注册表读取失败 — {e}（修复：walgit instance reset）")
            }
        }
    }
}

/// The legacy single-instance config. Until the tray has migrated it, it is
/// just another walgit server on this machine; the menu must show it like any
/// other instance, so startup converts it instead of offering a special row.
fn legacy_config() -> std::path::PathBuf {
    state_dir().join("walgit.toml")
}

#[cfg(not(target_os = "windows"))]
fn same_path(a: &str, b: &std::path::Path) -> bool {
    let a = std::path::Path::new(a);
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Is the legacy config already a registered instance?
#[cfg(not(target_os = "windows"))]
fn legacy_is_registered(rows: &[instances::Row], legacy: &std::path::Path) -> bool {
    rows.iter().any(|r| same_path(&r.config, legacy))
}

/// A free instance name for the legacy config (`default`, else `default-2`…).
#[cfg(not(target_os = "windows"))]
fn legacy_instance_name(rows: &[instances::Row]) -> String {
    let mut candidate = "default".to_string();
    let mut n = 1;
    while rows.iter().any(|r| r.name == candidate) {
        n += 1;
        candidate = format!("default-{n}");
    }
    candidate
}

/// The launchd job that owns the listener on `listen`, if any (macOS). A
/// supervised server cannot be migrated by `walgit service stop`: the
/// supervisor would simply restart it onto the port we are about to give the
/// instance. The tray does not disable jobs it did not create — it names the
/// job so the user can retire it deliberately.
#[cfg(target_os = "macos")]
fn launchd_job_of_listener(listen: &str) -> Option<String> {
    let port = listen.rsplit(':').next()?;
    let lsof = std::process::Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-t"])
        .output()
        .ok()?;
    let pid: u32 = String::from_utf8_lossy(&lsof.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()?;
    let list = std::process::Command::new("launchctl")
        .arg("list")
        .output()
        .ok()?;
    launchd_label_of(pid, &String::from_utf8_lossy(&list.stdout))
}

/// Match a listener pid against `launchctl list` (`PID<TAB>Status<TAB>Label`).
#[cfg(any(target_os = "macos", test))]
fn launchd_label_of(pid: u32, table: &str) -> Option<String> {
    table.lines().find_map(|line| {
        let mut cols = line.split_whitespace();
        let p: u32 = cols.next()?.parse().ok()?;
        let _status = cols.next()?;
        let label = cols.next()?;
        (p == pid).then(|| label.to_string())
    })
}

/// The effects of one migration, split from its ordering so the back-out
/// paths are testable without a registry, services or a real server.
#[cfg(not(target_os = "windows"))]
trait MigrationIo {
    fn rows(&self) -> Result<Vec<instances::Row>, String>;
    fn register(&self, name: &str) -> Result<(), String>;
    fn unregister(&self, name: &str) -> Result<(), String>;
    fn stop_legacy(&self) -> Result<(), String>;
    fn start_legacy(&self) -> Result<(), String>;
    fn start_instance(&self, name: &str) -> Result<(), String>;
    fn port_open(&self) -> bool;
    fn launchd_label(&self) -> Option<String>;
}

/// One automatic migration, ordered so no failure can leave the machine with
/// neither the old service nor a registered instance:
///
/// 1. `instance add` first — it validates the config and writes the registry
///    without touching the running server, so a config the new binary rejects
///    never costs the user their service.
/// 2. Only then stop the legacy server and prove the port is free.
/// 3. Start the instance. Any failure after step 1 unregisters the instance
///    and restarts the old service if it was running before.
#[cfg(not(target_os = "windows"))]
fn migrate_legacy<F: MigrationIo>(face: &F) -> Result<Option<String>, String> {
    let rows = face.rows()?;
    let cfg = legacy_config();
    if legacy_is_registered(&rows, &cfg) {
        return Ok(None);
    }
    if let Some(label) = face.launchd_label() {
        return Err(format!(
            "默认服务由 launchd 管理（{label}）；先停用该 LaunchAgent 再启动托盘"
        ));
    }
    let name = legacy_instance_name(&rows);
    face.register(&name)?;
    let was_open = face.port_open();
    let outcome = (|| {
        import_gate(face.stop_legacy(), face.port_open())?;
        face.start_instance(&name)
    })();
    if let Err(e) = outcome {
        let removed = face.unregister(&name);
        let restored = if was_open { face.start_legacy() } else { Ok(()) };
        log_line(&format!(
            "legacy migration: rollback remove={removed:?} start={restored:?}"
        ));
        return Err(match (removed, restored) {
            (Ok(()), Ok(())) => format!("{e}（已回滚，旧服务保持运行）"),
            (r, s) => format!("{e}（回滚未完全成功：撤销登记={r:?}，重启旧服务={s:?}）"),
        });
    }
    log_line(&format!("legacy config migrated to instance {name}"));
    Ok(Some(name))
}

/// The real effects: the CLI, the service controller and the port.
#[cfg(not(target_os = "windows"))]
struct RealMigration;

#[cfg(not(target_os = "windows"))]
impl MigrationIo for RealMigration {
    fn rows(&self) -> Result<Vec<instances::Row>, String> {
        instance_rows().map_err(|e| e.menu_text())
    }

    fn register(&self, name: &str) -> Result<(), String> {
        let bin = walgit_binary();
        let bin_s = bin.display().to_string();
        let cfg_s = legacy_config().display().to_string();
        let (code, out) = run(
            None,
            &bin_s,
            &["instance", "add", name, "--config-file", &cfg_s],
            &[],
        );
        if code == 0 {
            Ok(())
        } else {
            Err(format!("登记失败: {}", out.trim()))
        }
    }

    fn unregister(&self, name: &str) -> Result<(), String> {
        let bin = walgit_binary();
        let bin_s = bin.display().to_string();
        // --force: the rollback must be able to take back the entry it just
        // wrote even if the port probe is still answering.
        let (code, out) = run(None, &bin_s, &["instance", "remove", name, "--force"], &[]);
        if code == 0 {
            Ok(())
        } else {
            Err(format!("撤销登记失败: {}", out.trim()))
        }
    }

    fn stop_legacy(&self) -> Result<(), String> {
        service_cmd_legacy("stop")
    }

    fn start_legacy(&self) -> Result<(), String> {
        service_cmd_legacy("start")
    }

    fn start_instance(&self, name: &str) -> Result<(), String> {
        service_cmd_instance("start", name)
    }

    fn port_open(&self) -> bool {
        port_open()
    }

    fn launchd_label(&self) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            launchd_job_of_listener(&deploy_config().0)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }
}

/// Register the legacy config as an ordinary instance (one-time, automatic).
fn ensure_legacy_instance() -> Result<Option<String>, String> {
    if !legacy_config().is_file() {
        return Ok(None);
    }
    #[cfg(target_os = "windows")]
    {
        // No per-instance service control on Windows (D48), and the installer
        // always writes the legacy config: that is the normal state there,
        // not a failure worth reporting on every launch.
        Ok(None)
    }
    #[cfg(not(target_os = "windows"))]
    {
        migrate_legacy(&RealMigration)
    }
}

/// The registry, through the CLI. `Err` is a *broken* registry (not an empty
/// one): the menu says so and points at `walgit instance reset`, instead of
/// pretending nothing is registered (F6).
fn instance_rows() -> Result<Vec<instances::Row>, RegistryError> {
    let bin = walgit_binary();
    if !bin.is_file() {
        return Err(RegistryError::MissingBinary(bin.display().to_string()));
    }
    let bin_s = bin.display().to_string();
    let (code, out) = run_stdout(&bin_s, &["instance", "list", "--format", "json"]);
    if code != 0 {
        let msg = out.trim().to_string();
        log_line(&format!("instances: `walgit instance list` failed: {msg}"));
        return Err(RegistryError::Command(msg));
    }
    match instances::parse_rows(&out) {
        Ok(rows) => {
            if !rows.is_empty() {
                log_line(&format!("instances: {} registered", rows.len()));
            }
            Ok(rows)
        }
        Err(e) => {
            log_line(&format!("instances: {e}"));
            Err(RegistryError::Parse(e))
        }
    }
}

/// One round of probes for every registered instance — run on the poll and
/// action threads, never on the UI thread (F10).
fn probe_rows() -> Vec<instances::Probe> {
    match instance_rows() {
        Ok(rows) => probe_rows_of(&rows),
        Err(_) => Vec::new(),
    }
}

/// Probes for rows already read (one CLI call per round, not two).
fn probe_rows_of(rows: &[instances::Row]) -> Vec<instances::Probe> {
    rows.iter()
        .map(|row| {
            let target = row.listen.as_deref().and_then(instances::probe_target);
            let open = target.as_deref().is_some_and(addr_open);
            let body = target.as_deref().and_then(healthz_at);
            instances::Probe {
                name: row.name.clone(),
                open,
                healthy: body.is_some(),
                version: body.as_deref().map(version_of).unwrap_or_default(),
            }
        })
        .collect()
}

/// Is something listening at `addr`? One instance being down (or unparsable)
/// is a property of that row, never of the tray.
fn addr_open(addr: &str) -> bool {
    addr.parse::<std::net::SocketAddr>()
        .ok()
        .and_then(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_millis(300)).ok())
        .is_some()
}

/// One instance's service action, through the binary that owns the pidfile
/// (`walgit service <verb> --instance <name>`).
fn service_cmd_instance(verb: &str, name: &str) -> Result<(), String> {
    let bin = walgit_binary();
    if !bin.is_file() {
        return Err(format!("missing walgit binary: {}", bin.display()));
    }
    let bin_s = bin.display().to_string();
    let (code, out) = run(None, &bin_s, &["service", verb, "--instance", name], &[]);
    if code == 0 { Ok(()) } else { Err(out) }
}

/// The legacy single-instance action, used only by the one-time migration
/// (stop the old server before its config becomes an instance).
#[cfg(not(target_os = "windows"))]
fn service_cmd_legacy(verb: &str) -> Result<(), String> {
    let bin = walgit_binary();
    if !bin.is_file() {
        return Err(format!("missing walgit binary: {}", bin.display()));
    }
    let cfg = state_dir().join("walgit.toml");
    let bin_s = bin.display().to_string();
    let cfg_s = cfg.display().to_string();
    let (code, out) = run(None, &bin_s, &["service", verb, "--config", &cfg_s], &[]);
    if code == 0 { Ok(()) } else { Err(out) }
}

/// Open one instance's server log in the platform's default viewer.
fn open_log(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("this instance has no log path".to_string());
    }
    if !std::path::Path::new(path).is_file() {
        return Err(format!("日志尚不存在: {path}"));
    }
    #[cfg(target_os = "macos")]
    let (program, args): (&str, &[&str]) = ("open", &["--", path]);
    #[cfg(all(unix, not(target_os = "macos")))]
    let (program, args): (&str, &[&str]) = ("xdg-open", &[path]);
    #[cfg(target_os = "windows")]
    let (program, args): (&str, &[&str]) = ("notepad", &[path]);
    let (code, out) = run(None, program, args, &[]);
    if code == 0 { Ok(()) } else { Err(out) }
}

// ---------- 服务控制 ----------

/// macOS **and Windows** use the in-binary service command (D48): on Windows the
/// process belongs to the Task Scheduler, so the tray is a client. Linux keeps the
/// tray-side supervisor — `walgit serve` exits 75 after the setup wizard saves and
/// needs an immediate respawn, and there is no desktop scheduler to hand it to.
/// Either way: no walgit-ensure shell, and no binary copy under ~/.walgit.
/// 服务生命周期统一走二进制里的 `walgit service`（macOS 与 Windows，D48）：进程
/// 不属于托盘，托盘只是客户端 —— 起停、pidfile/任务的记账都归二进制一处。
/// Windows 上还必须带 CREATE_NO_WINDOW（`run` 已带），否则每点一次菜单闪一次黑窗。
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn service_cmd(verb: &str) -> Result<(), String> {
    let bin = walgit_binary();
    if !bin.is_file() {
        return Err(format!("missing walgit binary: {}", bin.display()));
    }
    let cfg = state_dir().join("walgit.toml");
    let bin_s = bin.display().to_string();
    let cfg_s = cfg.display().to_string();
    let (code, out) = run(None, &bin_s, &["service", verb, "--config", &cfg_s], &[]);
    if code == 0 {
        Ok(())
    } else {
        Err(out)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn service_start() -> Result<(), String> {
    service_cmd("start")
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn service_stop() -> Result<(), String> {
    service_cmd("stop")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn pid_file() -> PathBuf {
    state_dir().join("walgit.pid")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn service_start() -> Result<(), String> {
    let child = spawn_service()?;
    std::fs::write(pid_file(), child.id().to_string()).map_err(|e| format!("pidfile: {e}"))?;
    // D43: the setup wizard's save exits 75 ("restart me"). Supervise the
    // child so 保存并重启 is one click — respawn on 75, bounded (a real
    // restart loop means the written config does not hold).
    std::thread::spawn(move || supervise_service(child));
    Ok(())
}

/// Spawn `walgit serve --config <state>/walgit.toml` detached (windows: no
/// console window, new group; unix: own session).
#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_service() -> Result<std::process::Child, String> {
    let exe = walgit_binary();
    let cfg = state_dir().join("walgit.toml");
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("serve").arg("--config").arg(&cfg);
    // D43: the setup save exits 75 only when the server knows a supervisor
    // will respawn it — this marker arms the exit.
    cmd.env("WALGIT_SUPERVISED", "1");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0008 | 0x0000_0200); // DETACHED | NEW_GROUP
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    cmd.spawn()
        .map_err(|e| format!("spawn {}: {e}", exe.display()))
}

/// Watch the service process: exit code 75 = the setup wizard saved and asks
/// for a restart (D43) — respawn, at most five times in a row (a loop means
/// the written config does not hold; the user reads the log). Any other exit
/// is final.
#[cfg(all(unix, not(target_os = "macos")))]
fn supervise_service(mut child: std::process::Child) {
    let mut restarts: u32 = 0;
    loop {
        let status = match child.wait() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("walgit service watcher: {e}");
                return;
            }
        };
        if status.code() != Some(75) {
            eprintln!(
                "walgit service exited ({})",
                status
                    .code()
                    .map_or_else(|| "signal".to_string(), |c| c.to_string())
            );
            return;
        }
        restarts += 1;
        if restarts > 5 {
            eprintln!("walgit service restarted 5 times in a row — giving up (check walgit.toml)");
            return;
        }
        eprintln!("walgit service: restart after setup save ({restarts})");
        match spawn_service() {
            Ok(c) => {
                let _ = std::fs::write(pid_file(), c.id().to_string());
                child = c;
            }
            Err(e) => {
                eprintln!("walgit service restart failed: {e}");
                return;
            }
        }
    }
}

/// Linux only: the tray is the supervisor there (no scheduler to hand the
/// process to), so it owns the pidfile and stops the child it forked. On Windows
/// `walgit service stop` ends the scheduled task instead — see D48.
#[cfg(all(unix, not(target_os = "macos")))]
fn service_stop() -> Result<(), String> {
    let pid: u32 = std::fs::read_to_string(pid_file())
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| "no pidfile".to_string())?;
    let (code, out) = sh(&format!("kill {pid}"));
    if code == 0 {
        Ok(())
    } else {
        Err(out)
    }
}

/// 当前服务进程版本(healthz 的 version 字段);服务不在时为空。
fn service_version() -> String {
    healthz().map(|body| version_of(&body)).unwrap_or_default()
}

/// 升级入口:选择了 Release 走平台安装器管线,否则走源码管线。
fn run_upgrade(report: &dyn Fn(String), release: Option<&ReleaseInfo>) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        if let Some(release) = release {
            return release_upgrade(report, release);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(release) = release {
            return release_upgrade_windows(report, release);
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = release;
    upgrade_pipeline(report)
}

/// 升级管线(仅由用户点击触发):fetch → ff-merge → 构建 → 备份 → 停 → 换 → 起 → 验证。
/// 换装阶段任何一步失败都走同一条回滚路径(还原备份 → 重启服务),并把回滚
/// 本身的结果如实写进错误串——不谎报「已回滚」。
fn upgrade_pipeline(report: &dyn Fn(String)) -> Result<String, String> {
    let repo = repo_dir();
    let bin = walgit_binary();
    let bin_text = bin.to_string_lossy();
    if bin_text.contains(".app/Contents/") || bin_text.starts_with("/usr/") {
        return Err("该安装由 App Bundle / 系统包管理，请使用 Release 或安装器升级".into());
    }

    report("对齐 main…".into());
    let _ = run(Some(&repo), "git", &["fetch", "origin", "main"], &[]);
    let (mc, mout) = run(
        Some(&repo),
        "git",
        &["merge", "--ff-only", "origin/main"],
        &[],
    );
    if mc != 0 {
        log_line(&format!(
            "upgrade: ff-merge FAILED {}",
            &mout[..mout.len().min(200)]
        ));
        return Err("本地 main 无法快进到 origin/main".into());
    }

    report("构建中…".into());
    let (bc, bout) = run(
        Some(&repo),
        "cargo",
        &["build", "--release", "-p", "walgit-cli"],
        &[("RUSTUP_TOOLCHAIN", "1.98.0")],
    );
    if bc != 0 {
        log_line(&format!(
            "upgrade: build FAILED {}",
            &bout[..bout.len().min(300)]
        ));
        return Err("cargo 构建失败,旧版本继续运行".into());
    }
    let (_, sha_out) = run(Some(&repo), "git", &["rev-parse", "--short=7", "HEAD"], &[]);
    let sha = sha_out.trim().to_string();

    report("换装中…".into());
    let bak = bin.with_extension("bak-tray");
    let _ = std::fs::copy(&bin, &bak);
    let _ = service_stop();
    let swap = std::fs::copy(repo.join("target/release").join(exe_name()), &bin)
        .map_err(|e| format!("copy binary: {e}"))
        .and_then(|_| service_start());

    // 健康验证:换装成功才等;15 秒内 /healthz 报出本次 sha 即成功。
    let healthy = swap.is_ok()
        && (0..15).any(|_| {
            let ok = healthz().is_some_and(|h| h.contains(&sha));
            if !ok {
                std::thread::sleep(Duration::from_secs(1));
            }
            ok
        });
    if healthy {
        log_line(&format!("upgrade: success {sha}"));
        return Ok(sha);
    }

    // 回滚:无论换装死在哪一步,还原备份并尽力重启服务,结果如实报告。
    let restore = std::fs::copy(&bak, &bin).map_err(|e| format!("restore backup: {e}"));
    let _ = service_stop();
    let restart = service_start();
    let why = swap.err().unwrap_or_else(|| "健康检查未过".into());
    log_line(&format!(
        "upgrade: {why} — rollback restore={restore:?} restart={restart:?}"
    ));
    Err(match (restore.is_ok(), restart.is_ok()) {
        (true, true) => format!("{why},已回滚旧版本并重启"),
        (true, false) => format!("{why},备份已还原但服务重启失败(托盘菜单「启动服务」重试)"),
        _ => format!(
            "{why},回滚失败——备份损坏,请重装或手动处理 {}",
            bak.display()
        ),
    })
}

// ---------- 打开 Web UI(不重复开页) ----------

/// 打开 Web UI:直接开新页面(三平台一致)。Windows 用 explorer(GUI 进程,
/// spawn 立即返回、无控制台、不经 shell——cmd 的 start 经 Rust 参数转义后
/// 引号全灭,实测会挂起事件循环线程 2 分钟以上)。
/// Only the macOS reopen hook reaches it; elsewhere it would be dead code.
#[cfg(target_os = "macos")]
fn open_web() {
    // Legacy single-instance URL (the default config), for the case where no
    // instance is registered.
    log_line("web: opening the default instance's page");
    let (host, _, _) = deploy_config();
    // 通配监听(0.0.0.0/::)浏览器开不出地址——回环替换,只取端口(#115 审查)。
    let (hostname, port) = host
        .rsplit_once(':')
        .map_or((host.as_str(), ""), |(h, p)| (h, p));
    let hostname = match hostname {
        "0.0.0.0" | "::" => "127.0.0.1",
        other => other,
    };
    let url = if port.is_empty() {
        format!("http://{hostname}/")
    } else {
        format!("http://{hostname}:{port}/")
    };
    if let Err(e) = open_url(&url) {
        log_line(&format!("web: open failed: {e}"));
    }
}

/// One instance's page: its own listen address, wildcard mapped to loopback.
fn open_instance_web(row: &instances::Row) -> Result<(), String> {
    let target = row
        .listen
        .as_deref()
        .and_then(instances::probe_target)
        .ok_or_else(|| "this instance has no usable address".to_string())?;
    let url = format!("http://{target}/");
    log_line(&format!("web: opening instance {} at {url}", row.name));
    open_url(&url)
}

/// The macOS reopen hook (`open -a walgit-tray`) and nothing else: prefer the
/// first registered instance with an address, fall back to the legacy config.
#[cfg(target_os = "macos")]
fn open_preferred_web() {
    // The reopen callback runs on the main thread; the shell/browser launch
    // must not block it. The CI selftest (`WALGIT_OPEN_URL_FILE`) needs the
    // write to happen before it exits, so that seam runs inline.
    let seam = std::env::var("WALGIT_OPEN_URL_FILE").is_ok_and(|p| !p.is_empty());
    if seam {
        open_preferred_web_now();
    } else {
        std::thread::spawn(open_preferred_web_now);
    }
}

#[cfg(target_os = "macos")]
fn open_preferred_web_now() {
    // One listing for both the rows and their probes.
    let rows = instance_rows().unwrap_or_default();
    let probes = probe_rows_of(&rows);
    let pick = rows
        .iter()
        .find(|r| probes.iter().any(|p| p.name == r.name && p.healthy))
        .or_else(|| rows.iter().find(|r| r.listen.is_some()));
    match pick {
        Some(row) => {
            let _ = open_instance_web(row);
        }
        None => open_web(),
    }
}

/// Open a URL (three platforms), with the CI seam that records it instead of
/// launching a browser (`WALGIT_OPEN_URL_FILE`).
fn open_url(url: &str) -> Result<(), String> {
    // Test seam (#200): with `WALGIT_OPEN_URL_FILE` set, record the URL instead
    // of launching a browser. The reopen regression asserts *this* — a log line
    // alone would stay green if the action were dropped — and CI never pops a
    // browser window.
    if let Ok(path) = std::env::var("WALGIT_OPEN_URL_FILE") {
        if !path.is_empty() {
            return std::fs::write(path, format!("{url}\n")).map_err(|e| e.to_string());
        }
    }
    #[cfg(target_os = "macos")]
    let (code, out) = sh(&format!("open '{url}'"));
    #[cfg(target_os = "windows")]
    let (code, out) = match std::process::Command::new("explorer").arg(url).spawn() {
        Ok(_) => (0, String::new()),
        Err(e) => (-1, e.to_string()),
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let (code, out) = sh(&format!("xdg-open '{url}'"));
    if code == 0 {
        Ok(())
    } else {
        Err(out)
    }
}

// ---------- 图标:分支汇入桶(手工光栅化,分状态着色) ----------

fn seg_dist(px: f32, py: f32, p0: [f32; 2], p1: [f32; 2]) -> f32 {
    let (vx, vy) = (p1[0] - p0[0], p1[1] - p0[1]);
    let (wx, wy) = (px - p0[0], py - p0[1]);
    let len2 = vx * vx + vy * vy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
    };
    let (dx, dy) = (px - (p0[0] + t * vx), py - (p0[1] + t * vy));
    (dx * dx + dy * dy).sqrt()
}

/// 状态色:运行绿 / 升级橙 / 检查与切换黄 / 停止灰。
fn state_color(running: bool, busy: u8) -> [u8; 3] {
    if busy == 2 {
        [232, 160, 32] // 橙:升级中
    } else if busy == 1 {
        [255, 204, 0] // 黄:切换中
    } else if running {
        [46, 160, 67] // 绿:运行中
    } else {
        [138, 138, 138] // 灰:已停止
    }
}

fn icon_rgba(size: usize, color: [u8; 3]) -> Vec<u8> {
    let n = size;
    let s = 256.0 / n as f32;
    let mut rgba = vec![0u8; n * n * 4];
    let mut segments: Vec<([f32; 2], [f32; 2])> = Vec::new();
    segments.push(([78.0, 180.0], [78.0, 88.0]));
    let mut prev = [186.0_f32, 180.0];
    for i in 1..=24 {
        let t = i as f32 / 24.0;
        let mt = 1.0 - t;
        let x = mt * mt * mt * 186.0
            + 3.0 * mt * mt * t * 186.0
            + 3.0 * mt * t * t * 78.0
            + t * t * t * 78.0;
        let y = mt * mt * mt * 180.0
            + 3.0 * mt * mt * t * 152.0
            + 3.0 * mt * t * t * 152.0
            + t * t * t * 138.0;
        segments.push((prev, [x, y]));
        prev = [x, y];
    }
    let circles: [(f32, f32, f32); 2] = [(78.0, 200.0, 17.0), (186.0, 200.0, 17.0)];
    let slabs: [(f32, f32, f32, f32); 2] = [(52.0, 22.0, 152.0, 24.0), (52.0, 50.0, 152.0, 24.0)];
    let half = 7.5;

    for py in 0..n {
        for px in 0..n {
            let cx = (px as f32 + 0.5) * s;
            let cy = 256.0 - (py as f32 + 0.5) * s;
            let mut cov = 0.0f32;
            for sy in 0..4u8 {
                for sx in 0..4u8 {
                    let x = cx + (f32::from(sx) - 1.5) / 4.0 * s;
                    let y = cy + (f32::from(sy) - 1.5) / 4.0 * s;
                    let inside = segments
                        .iter()
                        .any(|(p0, p1)| seg_dist(x, y, *p0, *p1) <= half)
                        || circles.iter().any(|(ccx, ccy, r)| {
                            (x - ccx) * (x - ccx) + (y - ccy) * (y - ccy) <= r * r
                        })
                        || slabs.iter().any(|(rx, ry, rw, rh)| {
                            x >= *rx && x <= rx + rw && y >= *ry && y <= ry + rh
                        });
                    if inside {
                        cov += 1.0 / 16.0;
                    }
                }
            }
            let i = (py * n + px) * 4;
            rgba[i] = color[0];
            rgba[i + 1] = color[1];
            rgba[i + 2] = color[2];
            rgba[i + 3] = (cov * 255.0) as u8;
        }
    }
    rgba
}

// ---------- 事件与状态 ----------

#[derive(Debug, Clone)]
enum Msg {
    /// Periodic refresh: every menu rebuild re-probes each instance, so this
    /// only has to wake the event loop.
    Tick,
    Note(String),
    /// Last service-action failure (empty clears it). A failed 启动 must not look
    /// like a no-op, which is exactly what "exit 0, nothing happens" looked like.
    ServiceNote(String),
    Busy(u8),
    UpgradeFinished { ok: bool },
    Detected { generation: u64, detected: Detected },
    /// Probe results from the poll/action thread; the UI thread never blocks on
    /// sockets of its own (F10).
    Probes(Vec<instances::Probe>),
    /// One skill install pass finished.
    Skills(Vec<skill::SkillResult>),
}

/// Everything the tray builds from the registry at one moment. Rebuilt from
/// scratch when the registry changes, so the menu never shows a row for an
/// instance that no longer exists.
struct MenuBundle {
    menu: Menu,
    instances: Vec<InstanceHandle>,
    note: Option<MenuItem>,
    install_skill: MenuItem,
    toggle_skill: MenuItem,
    upgrade: MenuItem,
    quit: MenuItem,
}

/// Global menu ids are routed through one exhaustive dispatch. Keeping the
/// literal mapping next to this type prevents a menu item from silently
/// falling through the event loop when the menu is rebuilt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlobalMenuAction {
    InstallSkill,
    ToggleSkillAuto,
    Upgrade,
    OpenReleasePage,
    Quit,
}

impl GlobalMenuAction {
    fn from_id(id: &str) -> Option<Self> {
        match id {
            "install-skill" => Some(Self::InstallSkill),
            "toggle-skill-auto" => Some(Self::ToggleSkillAuto),
            "upgrade" => Some(Self::Upgrade),
            "open-release-page" => Some(Self::OpenReleasePage),
            "quit" => Some(Self::Quit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpgradeClickAction {
    Check,
    Install,
    Ignore,
}

fn upgrade_click_action(busy: u8, state: u8) -> UpgradeClickAction {
    if busy != 0 {
        return UpgradeClickAction::Ignore;
    }
    match state {
        ST_IDLE | ST_LATEST | ST_FAILED | ST_CHECK_FAILED => UpgradeClickAction::Check,
        ST_AVAILABLE => UpgradeClickAction::Install,
        _ => UpgradeClickAction::Ignore,
    }
}

struct App {
    tray: Option<TrayIcon>,
    /// Handles into the *current* menu (replaced wholesale on a registry
    /// change).
    upgrade: Option<MenuItem>,
    quit: Option<MenuItem>,
    /// The tray-level note row (present only while a note is shown) and its
    /// current text — failures must be visible *and* must update in place
    /// when a pending label turns into an error (F1).
    note_item: Option<MenuItem>,
    note_text: String,
    install_skill: Option<MenuItem>,
    toggle_skill: Option<MenuItem>,
    /// Short state of the managed skill pack ("已是最新"/"有用户修改"/…), shown
    /// on the install row.
    skill_state: String,
    /// Whether startup auto-install is enabled (the opt-out flag is absent).
    skill_auto: bool,
    /// Whether `service_note` currently carries a skill message (so a clean
    /// install pass clears only its own note, not an unrelated service one).
    skill_note_active: bool,
    proxy: Option<Arc<EventLoopProxy<Msg>>>,
    /// Started or not: the task is `Running` / the process is alive. What the
    /// 启动服务 /停止服务 rows do is fixed; this only drives the status line.
    running: bool,
    /// Last service-action failure, shown in the status line until the next one
    /// succeeds (a failed start must not look like a no-op).
    service_note: String,
    /// `启动中` / `停止中` while a service action is in flight. The row is disabled
    /// for exactly that window, so a second click cannot race the first one.
    pending: String,
    busy: u8,                // 0 idle, 1 service action in flight, 2 upgrading
    state: u8,               // 升级状态机(ST_*)
    version: String,         // 托盘/App 版本(#183:升级判断的唯一依据)
    service_version: String, // healthz 报的服务进程版本,只作展示
    available_sha: String,   // 源码升级目标
    release: Option<ReleaseInfo>,
    note: String,
    /// Menu rows per instance, refreshed on every rebuild (I4) and disabled
    /// while any action is in flight (I5).
    instance_ui: Vec<InstanceHandle>,
    probes: Vec<instances::Probe>,
    /// Whether the tray-level note row is currently shown (menu layout swap).
    note_shown: bool,
    detect_epoch: DetectEpoch,
    next_auto_detect: Option<Instant>,
    /// Deadline of a pending unattended install. Armed when a release is
    /// detected on a release-managed Windows install, fired by the event loop
    /// once it is due, cleared on any other state transition.
    auto_install_at: Option<Instant>,
}

impl App {
    /// 菜单里的「当前版本」:App 版本优先;没有 App 版本(Windows/Linux
    /// 安装目录形态)时用服务版本兜底,避免状态行印一个空版本。
    fn current_version(&self) -> String {
        let app = release::strip_version_prefix(&self.version);
        if !app.is_empty() {
            return app;
        }
        let service = release::strip_version_prefix(&self.service_version);
        if !service.is_empty() {
            return service;
        }
        "…".to_string()
    }

    /// 与服务版本不同才单独展示(#170:别在「已是最新」旁印一个更旧的服务版本)。
    fn service_line(&self) -> String {
        let service = release::strip_version_prefix(&self.service_version);
        if service.is_empty() || service == self.current_version() {
            String::new()
        } else {
            service
        }
    }

    /// 启动一次检测。generation 在事件循环线程分配,结果回来时只认最新一代。
    fn start_detection(&mut self, proxy: &Arc<EventLoopProxy<Msg>>, show_checking: bool) {
        let generation = self.detect_epoch.start();
        if show_checking {
            self.state = ST_CHECKING;
            self.rebuild_menu();
        }
        let proxy = Arc::clone(proxy);
        std::thread::spawn(move || {
            let detected = detected_update();
            let _ = proxy.send_event(Msg::Detected {
                generation,
                detected,
            });
        });
    }

    /// 事件循环驱动的 30 分钟自动检测。相比独立线程投递 tick,这里能在
    /// 升级/失败状态上直接拒绝,不存在排队 tick 穿透终止态的问题。
    fn maybe_auto_detect(&mut self) {
        if !auto_detect_allowed(self.busy, self.state) {
            return;
        }
        let Some(next) = self.next_auto_detect else {
            return;
        };
        let now = Instant::now();
        if now < next {
            return;
        }
        self.next_auto_detect = Some(now + Duration::from_secs(1800));
        if let Some(proxy) = self.proxy.clone() {
            self.start_detection(&proxy, false);
        }
    }

    /// Arm the unattended install for a detected release, if this platform and
    /// installation allow it. Called once per detection result.
    fn arm_auto_install(&mut self) {
        if self.release.is_none() || !auto_install_enabled() {
            // 目标不是 Release(或本形态不允许自动装):连悬置的 deadline 一起清掉,
            // 否则上一轮的 deadline 会在目标变成源码升级后到期,自动触发一次重建。
            self.auto_install_at = None;
            return;
        }
        // 回滚过的版本要有栅栏:helper 回滚后会把旧托盘拉起来,它再检测到同一
        // 版本就会「装 → 回滚 → 再装」无限循环。被栅栏挡住的版本仍可在菜单里
        // 手动点。
        if let Some(info) = &self.release {
            if walgit_tray::upgrade_helper::auto_upgrade_fenced(&state_dir(), &info.version) {
                self.note = format!("v{} 自动升级已回滚过,请手动升级", info.version);
                log_line(&format!(
                    "auto upgrade: v{} is fenced after an earlier rollback",
                    info.version
                ));
                self.auto_install_at = None;
                return;
            }
        }
        if self.auto_install_at.is_none() {
            self.auto_install_at = Some(Instant::now() + auto_install_delay());
            log_line("auto upgrade: release detected, installing without a click when due");
        }
    }

    /// Fire a due unattended install. The event loop reaches here on every 5 s
    /// status poll, so the deadline is honoured within one poll.
    fn maybe_auto_install(&mut self) {
        let Some(at) = self.auto_install_at else {
            return;
        };
        // 只自动装「检测到的 Release」:检测结果可能把目标换成源码(开发机),
        // 那条路径要重建二进制,必须留给用户点。
        if self.state != ST_AVAILABLE || self.release.is_none() {
            self.auto_install_at = None;
            return;
        }
        // 正在做别的动作(服务启停)时不抢,但 deadline 留着:动作一结束就到期,
        // 不必再等下一个 30 分钟检测。
        if self.busy != 0 {
            return;
        }
        if Instant::now() < at {
            return;
        }
        self.auto_install_at = None;
        let Some(proxy) = self.proxy.clone() else {
            return;
        };
        log_line("auto upgrade: deadline reached, installing without a click");
        self.begin_install(&proxy);
    }

    /// Run the install pipeline. One implementation for both triggers: the menu
    /// click and the unattended deadline must not drift apart.
    fn begin_install(&mut self, proxy: &Arc<EventLoopProxy<Msg>>) {
        // 作废升级前启动的检测,防止它在新状态落定后回灌。
        self.detect_epoch.invalidate();
        self.auto_install_at = None;
        self.state = ST_INSTALLING;
        self.busy = 2;
        self.rebuild_menu();
        let release = self.release.clone();
        let proxy = Arc::clone(proxy);
        std::thread::spawn(move || {
            let r = run_upgrade(
                &|m| {
                    let _ = proxy.send_event(Msg::Note(m));
                },
                release.as_ref(),
            );
            // Release 交棒成功:辅助进程会替换/安装新版本并等待本 pid 退出;
            // 这里直接退场,不再做状态回灌。
            if r.is_ok() && release.is_some() {
                log_line(&format!("upgrade -> {r:?}"));
                std::process::exit(0);
            }
            let _ = proxy.send_event(Msg::UpgradeFinished { ok: r.is_ok() });
            let _ = proxy.send_event(Msg::Tick);
            log_line(&format!("upgrade -> {r:?}"));
        });
    }

    /// 一次性应用检测结果:菜单状态与对应的 payload 必须同代写入。
    fn apply_detected(&mut self, detected: Detected) {
        match detected {
            Detected::Nothing => {
                self.release = None;
                self.available_sha.clear();
                self.state = ST_LATEST;
            }
            Detected::Source(sha) => {
                self.release = None;
                self.available_sha = sha;
                self.state = ST_AVAILABLE;
            }
            Detected::Failed => {
                self.release = None;
                self.available_sha.clear();
                self.state = ST_CHECK_FAILED;
            }
            Detected::Release(info) => {
                self.available_sha.clear();
                self.release = Some(info);
                self.state = ST_AVAILABLE;
            }
        }
    }

    fn update_icon(&mut self) {
        let Some(tray) = self.tray.as_mut() else {
            return;
        };
        let color = state_color(self.running, self.busy);
        if let Ok(icon) = tray_icon::Icon::from_rgba(icon_rgba(32, color), 32, 32) {
            let _ = tray.set_icon(Some(icon));
        }
    }

    /// Any note from outside the installer replaces the menu note and clears
    /// the "came from the skill installer" flag, so a later clean install
    /// cannot wipe an unrelated service message (and vice versa).
    fn set_service_note(&mut self, note: String) {
        self.service_note = note;
        self.skill_note_active = false;
    }

    /// Keep the tray note in sync with `pending`/`service_note`: appearing or
    /// disappearing swaps the menu (the row exists only when needed); a text
    /// change updates the row in place, so a pending label turning into an
    /// error is actually shown (F1).
    fn apply_note(&mut self) {
        match note_action(
            self.note_shown,
            &self.note_text,
            &self.pending,
            &self.service_note,
        ) {
            NoteAction::Keep => {}
            NoteAction::Update(text) => {
                if let Some(item) = &self.note_item {
                    item.set_text(menu_text(&text));
                }
                self.note_text = text;
            }
            NoteAction::Show(text) => self.swap_menu_with_note(Some(text)),
            NoteAction::Hide => self.swap_menu_with_note(None),
        }
    }

    /// The menu layout changes (a note appears/disappears): rebuild it and
    /// take the new handles.
    fn swap_menu_with_note(&mut self, note: Option<String>) {
        let bundle = build_menu(note.as_deref(), &self.skill_state, self.skill_auto);
        if let Some(tray) = &self.tray {
            tray.set_menu(Some(Box::new(bundle.menu)));
        }
        self.instance_ui = bundle.instances;
        self.upgrade = Some(bundle.upgrade);
        self.quit = Some(bundle.quit);
        self.note_item = bundle.note;
        self.note_shown = note.is_some();
        self.note_text = note.unwrap_or_default();
        self.install_skill = Some(bundle.install_skill);
        self.toggle_skill = Some(bundle.toggle_skill);
    }

    /// The registry changed: rebuild every row and swap
    /// the tray's menu wholesale, so no stale row survives.
    fn rebuild_menu(&mut self) {
        // Probe results arrive from the poll/action threads; the UI thread only
        // renders them (F10). The icon aggregates the outcome; each row gets
        // its own status and verb.
        let mut any_open = false;
        let mut version = String::new();
        for h in &self.instance_ui {
            let target = h.row.listen.as_deref().and_then(instances::probe_target);
            let probe = self.probes.iter().find(|p| p.name == h.row.name);
            let open = probe.is_some_and(|p| p.open);
            let healthy = probe.is_some_and(|p| p.healthy);
            any_open |= open;
            if version.is_empty() {
                if let Some(p) = probe {
                    if p.healthy && !p.version.is_empty() {
                        version = p.version.clone();
                    }
                }
            }
            h.status
                .set_text(menu_text(&h.row.status_text(open, healthy)));
            #[cfg(target_os = "windows")]
            {
                h.toggle.set_text("启动/停止(Windows 不支持)");
                h.toggle.set_enabled(false);
            }
            #[cfg(not(target_os = "windows"))]
            {
                // One row, labelled with the next action; the handler decides
                // the verb from a live probe, so label and action cannot drift.
                h.toggle.set_text(if open { "停止" } else { "启动" });
                h.toggle.set_enabled(self.busy == 0 && target.is_some());
            }
            h.web.set_enabled(self.busy == 0 && target.is_some());
            h.log.set_enabled(!h.row.log.is_empty());
        }
        if self.instance_ui.is_empty() {
            // No registry: the icon still reflects the legacy default instance.
            any_open = port_open();
        }
        self.running = any_open;
        if !version.is_empty() {
            self.service_version = version;
        }
        // 升级通道:macOS/Windows 装好的 Release 不需要源码仓库;
        // 开发机与 Linux 走源码仓库(#73:都没有时菜单禁点并指路)。
        if let Some(h) = &self.upgrade {
            let can_upgrade = release_channel() || has_source_repo() || self.release.is_some();
            if !can_upgrade {
                h.set_text(format!("版本 {}(经安装器升级)", self.current_version()));
                h.set_enabled(false);
            } else {
                h.set_text(upgrade_line(
                    self.state,
                    &self.current_version(),
                    &self.service_line(),
                    self.release.as_ref(),
                    &self.available_sha,
                    &self.note,
                ));
                h.set_enabled(
                    self.busy == 0 && self.state != ST_CHECKING && self.state != ST_INSTALLING,
                );
            }
        }
        if let Some(item) = &self.install_skill {
            item.set_text(menu_text(&format!("安装/更新技能包 · {}", self.skill_state)));
            item.set_enabled(self.busy == 0);
        }
        if let Some(item) = &self.toggle_skill {
            item.set_text(if self.skill_auto {
                "停止自动安装技能包"
            } else {
                "恢复自动安装技能包"
            });
            item.set_enabled(self.busy == 0);
        }
        // 升级中禁用退出:此刻 exit 会把升级线程杀在 停→换→起 之间,
        // 服务留下停机且再无托盘可救。
        if let Some(q) = &self.quit {
            q.set_enabled(self.busy != 2);
        }
    }
}

impl ApplicationHandler<Msg> for App {
    fn resumed(&mut self, _loop: &ActiveEventLoop) {}

    fn window_event(
        &mut self,
        _loop: &ActiveEventLoop,
        _window: winit::window::WindowId,
        _event: winit::event::WindowEvent,
    ) {
    }

    fn user_event(&mut self, _loop: &ActiveEventLoop, msg: Msg) {
        match msg {
            Msg::Tick => {}
            Msg::Probes(p) => self.probes = p,
            Msg::Skills(results) => {
                self.skill_state = skill_state_of(&results);
                let conflict = results.iter().any(skill::SkillResult::is_conflict);
                if conflict {
                    self.service_note = format!("技能包冲突: {}", skill::summary(&results));
                    self.skill_note_active = true;
                } else if self.skill_note_active {
                    self.service_note.clear();
                    self.skill_note_active = false;
                }
                log_line(&format!("skills: {}", skill::summary(&results)));
            }
            Msg::Note(n) => self.note = n,
            Msg::ServiceNote(n) => self.set_service_note(n),
            Msg::Busy(b) => {
                self.busy = b;
                if b == 0 {
                    self.pending.clear();
                }
            }
            // 升级结束必须是一次原子状态转换:不能先把 busy 清掉、等下一
            // 条消息才落 ST_FAILED,否则在途检测会从窗口里穿过去。
            Msg::UpgradeFinished { ok } => {
                self.busy = 0;
                self.note.clear();
                self.state = if ok { ST_LATEST } else { ST_FAILED };
            }
            Msg::Detected {
                generation,
                detected,
            } => {
                if self.detect_epoch.accepts(generation, self.busy) {
                    self.apply_detected(detected);
                    self.arm_auto_install();
                }
            }
        }
        self.apply_note();
        self.update_icon();
        self.rebuild_menu();
    }

    fn about_to_wait(&mut self, _loop: &ActiveEventLoop) {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            let id = event.id.as_ref().to_string();
            let Some(proxy) = self.proxy.clone() else {
                continue;
            };
            if let Some((verb, name)) = instances::split_item_id(&id) {
                // Same in-flight guard as the global verbs: a second start
                // must not race the first, and an upgrade (busy == 2) must not
                // be downgraded to a service action (I5).
                if self.busy != 0 {
                    continue;
                }
                match verb {
                    "log" => {
                        let path = self
                            .instance_ui
                            .iter()
                            .find(|h| h.row.name == name)
                            .map(|h| h.row.log.clone())
                            .unwrap_or_default();
                        if let Err(e) = open_log(&path) {
                            self.set_service_note(format!("{name}: {e}"));
                        }
                    }
                    "web" => {
                        let row = self
                            .instance_ui
                            .iter()
                            .find(|h| h.row.name == name)
                            .map(|h| h.row.clone());
                        if let Some(row) = row {
                            if let Err(e) = open_instance_web(&row) {
                                self.set_service_note(format!("{name}: {e}"));
                            }
                        }
                    }
                    "toggle" => {
                        // The verb comes from a live probe, never from the
                        // label's memory of it: a running instance stops, a
                        // stopped one starts.
                        let row = self
                            .instance_ui
                            .iter()
                            .find(|h| h.row.name == name)
                            .map(|h| h.row.clone());
                        if let Some(row) = row {
                            let target = row.listen.as_deref().and_then(instances::probe_target);
                            let verb = if target.as_deref().is_some_and(addr_open) {
                                "stop"
                            } else {
                                "start"
                            };
                            let name = name.to_string();
                            self.busy = 1;
                            self.pending = format!("{name} {verb}");
                            self.apply_note();
                            self.rebuild_menu();
                            let proxy = proxy.clone();
                            std::thread::spawn(move || {
                                let r = service_cmd_instance(verb, &name);
                                log_line(&format!("instance {name} {verb} -> {r:?}"));
                                let _ = proxy.send_event(Msg::ServiceNote(match &r {
                                    Ok(()) => String::new(),
                                    Err(e) => format!("{name} {verb} 失败: {e}"),
                                }));
                                let _ = proxy.send_event(Msg::Busy(0));
                                let _ = proxy.send_event(Msg::Probes(probe_rows()));
                            });
                        }
                    }
                    _ => {}
                }
                self.rebuild_menu();
                continue;
            }
            match GlobalMenuAction::from_id(&id) {
                Some(GlobalMenuAction::InstallSkill) => {
                    if self.busy == 0 {
                        self.busy = 1;
                        self.pending = "安装技能包".to_string();
                        self.apply_note();
                        self.rebuild_menu();
                        let proxy = proxy.clone();
                        std::thread::spawn(move || {
                            let results = match (
                                skill::agents_skills_dir(),
                                skill::claude_skills_dir(),
                            ) {
                                (Some(agents), Some(claude)) => {
                                    skill::install_all(&agents, &claude, &app_version())
                                }
                                _ => Vec::new(),
                            };
                            let _ = proxy.send_event(Msg::Skills(results));
                            let _ = proxy.send_event(Msg::Busy(0));
                        });
                    }
                }
                Some(GlobalMenuAction::ToggleSkillAuto) => {
                    let flag = state_dir().join("skill-autoupdate-off");
                    if flag.is_file() {
                        match std::fs::remove_file(&flag) {
                            Ok(()) => {
                                self.skill_auto = true;
                                self.set_service_note("已恢复自动安装技能包".to_string());
                            }
                            Err(e) => self.set_service_note(format!("恢复自动安装失败: {e}")),
                        }
                    } else {
                        match std::fs::write(&flag, "") {
                            Ok(()) => {
                                self.skill_auto = false;
                                self.set_service_note("已停止自动安装技能包".to_string());
                            }
                            Err(e) => self.set_service_note(format!("停止自动安装失败: {e}")),
                        }
                    }
                    self.rebuild_menu();
                }
                Some(GlobalMenuAction::Upgrade) => {
                    match upgrade_click_action(self.busy, self.state) {
                        UpgradeClickAction::Check => self.start_detection(&proxy, true),
                        UpgradeClickAction::Install => self.begin_install(&proxy),
                        UpgradeClickAction::Ignore => {}
                    }
                }
                Some(GlobalMenuAction::OpenReleasePage) => {
                    log_line(&format!("release: opening {RELEASE_PAGE_URL}"));
                    if let Err(e) = open_url(RELEASE_PAGE_URL) {
                        let message = format!("打开下载页面失败: {e}");
                        log_line(&message);
                        self.set_service_note(message);
                        self.apply_note();
                    }
                }
                Some(GlobalMenuAction::Quit) => std::process::exit(0), // 仅退托盘;服务是独立进程
                None => {}
            }
            self.rebuild_menu();
        }
        self.maybe_auto_detect();
        self.maybe_auto_install();
    }
}

// ---------- 单实例(Windows) ----------

/// 命名互斥:已有托盘实例在跑则 false;创建失败(h==0,资源耗尽等)不阻断
/// 启动——没有单实例保护好过托盘起不来。句柄故意泄漏:进程生命周期即持有期。
#[cfg(target_os = "windows")]
fn single_instance_ok() -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = std::ffi::OsStr::new("Local\\walgit-tray")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        // GetLastError 须紧跟 CreateMutexW 取,中间不能夹会改写它的调用
        let err = GetLastError();
        if h == 0 {
            log_line(&format!("single-instance mutex FAILED: os error {err}"));
            return true;
        }
        err != ERROR_ALREADY_EXISTS
    }
}

// ---------- 菜单循环自愈(Windows) ----------

/// 托盘弹出菜单是**模态循环**(tray-icon → muda → `TrackPopupMenu`):它在自己的
/// 循环里持有全局鼠标捕获,并在 `GetGUIThreadInfo` 里报 `GUI_INMENUMODE |
/// GUI_POPUPMENUMODE`。Windows 不给这个循环任何超时——一旦它收不到关闭/失活消息
/// (经典成因:`TrackPopupMenu` 之后少了 `PostMessage(WM_NULL)`,muda 不做这一步),
/// 菜单就无限期挂着;而持有捕获期间**任何窗口都收不到激活点击**,用户看到的是
/// "点哪儿都不聚焦、打不了字",托盘又是唯一常驻入口,只能杀进程自救。
/// 线程 `win-tray-menu-capture-stuck` 的现场证据:`flags=0x14`、`hwndCapture` 与
/// `hwndMenuOwner` 都是托盘窗口、连续 ≥10 分钟不变;外部投一条 `WM_CANCELMODE`
/// 之后立即恢复(用户当场确认能输入了)。
///
/// 这条自愈是那个缺口的兜底:看守线程轮询菜单模式,持续超过阈值就投
/// `WM_CANCELMODE` 打断循环,并在 `tray.log` 留痕。看守**必须是独立线程**——
/// GUI 线程正卡在模态循环里,winit 的定时器回调根本不会被调用。
/// 正常浏览托盘菜单是秒级,阈值放得很宽,不会误伤。
#[cfg(any(target_os = "windows", test))]
const MENU_STUCK: Duration = Duration::from_secs(90);
/// 第一次处置后仍卡在菜单模式多久 → 升级为再处置一次。
#[cfg(any(target_os = "windows", test))]
const MENU_ESCALATE: Duration = Duration::from_secs(30);
/// 最多处置几次:自愈失败也不能变成无限投递。
#[cfg(any(target_os = "windows", test))]
const MENU_MAX_ATTEMPTS: u8 = 3;
/// 采样间隔(只有看守线程用;非 Windows 的 test 构建里同样没人用,所以单独门)。
#[cfg(target_os = "windows")]
const MENU_SAMPLE: Duration = Duration::from_secs(5);

/// 自愈决策:纯函数,只吃"采样时刻 + 此刻是否处于菜单模式"。抽出来是为了能单测
/// ——真机上诱发一次卡死不可控,判据必须能在 CI 里被断言。
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default)]
struct MenuWatch {
    stuck_since: Option<Instant>,
    last_action: Option<Instant>,
    attempts: u8,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, PartialEq, Eq)]
enum MenuAction {
    Idle,
    /// 投 `WM_CANCELMODE` 打断菜单循环。
    Break,
    /// 第一次没救回来,再处置一次。
    Escalate,
}

#[cfg(any(target_os = "windows", test))]
impl MenuWatch {
    fn observe(&mut self, now: Instant, in_menu: bool) -> MenuAction {
        if !in_menu {
            *self = Self::default();
            return MenuAction::Idle;
        }
        let since = *self.stuck_since.get_or_insert(now);
        if now.duration_since(since) < MENU_STUCK {
            return MenuAction::Idle;
        }
        match self.last_action {
            None => {
                self.attempts = 1;
                self.last_action = Some(now);
                MenuAction::Break
            }
            Some(prev) if now.duration_since(prev) >= MENU_ESCALATE => {
                if self.attempts >= MENU_MAX_ATTEMPTS {
                    return MenuAction::Idle;
                }
                self.attempts += 1;
                self.last_action = Some(now);
                MenuAction::Escalate
            }
            Some(_) => MenuAction::Idle,
        }
    }

    /// 已经在菜单模式里待了多久(日志用)。
    fn stuck_for(&self, now: Instant) -> Duration {
        self.stuck_since
            .map_or(Duration::ZERO, |t| now.duration_since(t))
    }
}

/// 起看守线程。必须在 GUI 线程上调用 `GetCurrentThreadId`:要盯的就是它。
#[cfg(target_os = "windows")]
fn spawn_menu_watchdog() {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    let gui_thread = unsafe { GetCurrentThreadId() };
    std::thread::spawn(move || {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetGUIThreadInfo, GUITHREADINFO, GUI_INMENUMODE, GUI_POPUPMENUMODE, PostMessageW,
            WM_CANCELMODE,
        };
        let mut watch = MenuWatch::default();
        loop {
            std::thread::sleep(MENU_SAMPLE);
            let now = Instant::now();
            let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
            info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
            let ok = unsafe { GetGUIThreadInfo(gui_thread, &mut info) };
            let in_menu = ok != 0 && (info.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE)) != 0;
            let action = watch.observe(now, in_menu);
            if action == MenuAction::Idle {
                continue;
            }
            // 菜单宿主窗口优先(现场证据里它就是托盘窗口);捕获窗口可能是另一个。
            let mut targets = vec![info.hwndMenuOwner];
            if info.hwndCapture != 0 && info.hwndCapture != info.hwndMenuOwner {
                targets.push(info.hwndCapture);
            }
            targets.retain(|h| *h != 0);
            if targets.is_empty() {
                log_line(&format!(
                    "menu watchdog: {action:?} after {:?} in menu mode, but no owner/capture window to cancel",
                    watch.stuck_for(now)
                ));
                continue;
            }
            for t in targets {
                unsafe { PostMessageW(t, WM_CANCELMODE, 0, 0) };
                log_line(&format!(
                    "menu watchdog: {action:?} — posted WM_CANCELMODE to 0x{t:x} after {:?} in menu mode (attempt {})",
                    watch.stuck_for(now),
                    watch.attempts
                ));
            }
        }
    });
}

fn main() {
    // 单实例:双击多次不叠图标、不留幽灵进程。
    #[cfg(target_os = "windows")]
    if !single_instance_ok() {
        log_line("second instance — exiting");
        return;
    }
    // GUI 子系统下 panic 无控制台可见,落进 tray.log;链回默认 hook,
    // debug 构建的控制台输出与 RUST_BACKTRACE 照旧。
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log_line(&format!("panic: {info}"));
        prev_hook(info);
    }));
    log_line("tray-rs launched");

    // macOS 首次启动:状态目录初始化、旧布局迁移、CLI 软链。测试用它单独
    // 跑一遍 bootstrap 后立即退出(WALGIT_BOOTSTRAP_ONLY=1)。
    bootstrap::bootstrap_deploy();
    if std::env::var("WALGIT_BOOTSTRAP_ONLY").as_deref() == Ok("1") {
        return;
    }

    // 检测一次就退出(WALGIT_DETECT_ONCE=1):CI 没有可靠窗口服务器,但
    // “菜单说升级到哪个版本”是 Release 通道最该被守住的语义。与 fixture
    // (WALGIT_RELEASE_FIXTURE)配合即可离线断言;Windows 无控制台，可把
    // 菜单行同时写到 WALGIT_DETECT_ONCE_FILE。
    if std::env::var("WALGIT_DETECT_ONCE").as_deref() == Ok("1") {
        let detected = detected_update();
        let (state, release, sha) = match detected {
            Detected::Nothing => (ST_LATEST, None, String::new()),
            Detected::Source(sha) => (ST_AVAILABLE, None, sha),
            Detected::Failed => (ST_CHECK_FAILED, None, String::new()),
            Detected::Release(info) => (ST_AVAILABLE, Some(info), String::new()),
        };
        let line = upgrade_line(
            state,
            &app_version(),
            &service_version(),
            release.as_ref(),
            &sha,
            "",
        );
        println!("{line}");
        if let Ok(path) = std::env::var("WALGIT_DETECT_ONCE_FILE") {
            if !path.is_empty() {
                let _ = std::fs::write(path, format!("{line}\n"));
            }
        }
        return;
    }

    // 安装器自启标记(Windows 安装器勾选「开机自动启动」时写):自启的托盘
    // 把服务一并拉起——勾选框承诺的是「部署开机可用」,不是只把托盘拉起来。
    // 仅在服务未运行时尝试一次;失败不重试,留给菜单「启动服务」。
    if state_dir().join("service.autostart").exists() && healthz().is_none() {
        log_line("autostart marker: starting service");
        let _ = service_start();
    }
    // macOS: a menu-bar *agent*, not a Dock app (D63). The bundle's
    // `LSUIElement=true` is what LaunchServices reads; setting the accessory
    // policy here makes a bare `cargo run` (no bundle, so no Info.plist) behave
    // the same way instead of putting a Dock icon back.
    let mut loop_builder = EventLoop::<Msg>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        loop_builder.with_activation_policy(ActivationPolicy::Accessory);
    }
    let event_loop = loop_builder.build().unwrap();
    let proxy = Arc::new(event_loop.create_proxy());

    let icon = tray_icon::Icon::from_rgba(icon_rgba(32, state_color(false, 0)), 32, 32)
        .expect("icon rgba");
    // Managed skills: installed at startup unless the user opted out; a
    // conflict (user-edited file) is reported in the menu, never overwritten.
    let skill_flag = state_dir().join("skill-autoupdate-off");
    let skill_auto = skill::auto_install_enabled(&skill_flag);
    let mut skill_state = "未检查".to_string();
    let mut skill_note = String::new();
    if skill_auto {
        match (skill::agents_skills_dir(), skill::claude_skills_dir()) {
            (Some(agents), Some(claude)) => {
                let results = skill::install_all(&agents, &claude, &app_version());
                log_line(&format!("skills: {}", skill::summary(&results)));
                skill_state = skill_state_of(&results);
                if results.iter().any(skill::SkillResult::is_conflict) {
                    skill_note = format!("技能包: {}", skill::summary(&results));
                }
            }
            _ => {
                log_line("skills: no home directory; skipping the managed skills");
            }
        }
    } else {
        skill_state = "自动安装已停止".to_string();
    }

    // The legacy single-instance config is migrated into an ordinary instance
    // before the menu is built, so it appears (and behaves) exactly like every
    // other instance — no special row, no privileged service.
    let mut migration_note = String::new();
    match ensure_legacy_instance() {
        Ok(Some(name)) => {
            skill_note = if skill_note.is_empty() {
                format!("默认配置已纳入实例 {name}")
            } else {
                format!("{}；默认配置已纳入实例 {name}", skill_note)
            };
        }
        Ok(None) => {}
        Err(e) => {
            log_line(&format!("legacy migration: {e}"));
            migration_note = format!("默认配置未纳入实例管理: {e}");
        }
    }
    // The menu is built from the registry: every instance is an equal
    // submenu.
    let bundle = build_menu(None, &skill_state, skill_auto);
    let menu = bundle.menu;
    let tray = TrayIconBuilder::new()
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(true)
        .with_tooltip("walgit — 仓库活在桶上")
        .build()
        .expect("tray build");

    // 菜单循环自愈看守(Windows)。放在托盘建好之后:一次性检测路径
    // (WALGIT_DETECT_ONCE)在上面就 return 了,不会被这条线程缠上。
    #[cfg(target_os = "windows")]
    spawn_menu_watchdog();

    let detect_enabled = release_channel() || has_source_repo();
    if !detect_enabled {
        log_line(&format!(
            "detect: no repo at {} — update checks disabled (set WALGIT_REPO to enable)",
            repo_dir().display()
        ));
    }
    let mut app = App {
        tray: Some(tray),
        upgrade: Some(bundle.upgrade),
        quit: Some(bundle.quit),
        note_item: bundle.note,
        note_text: skill_note.clone(),
        install_skill: Some(bundle.install_skill),
        toggle_skill: Some(bundle.toggle_skill),
        skill_state,
        skill_auto,
        skill_note_active: !skill_note.is_empty(),
        proxy: Some(proxy.clone()),
        running: false,
        service_note: if migration_note.is_empty() {
            skill_note
        } else {
            migration_note
        },
        pending: String::new(),
        busy: 0,
        state: ST_IDLE,
        version: app_version(),
        service_version: service_version(),
        available_sha: String::new(),
        release: None,
        note: String::new(),
        instance_ui: bundle.instances,
        probes: Vec::new(),
        note_shown: false,
        detect_epoch: DetectEpoch::default(),
        next_auto_detect: detect_enabled.then(|| Instant::now() + Duration::from_secs(30)),
        auto_install_at: None,
    };
    app.rebuild_menu();

    // Poll thread (5 s): rebuild_menu re-probes every instance and the icon;
    // the message only wakes the event loop.
    let poll_proxy = proxy;
    std::thread::spawn(move || loop {
        let _ = poll_proxy.send_event(Msg::Probes(probe_rows()));
        std::thread::sleep(Duration::from_secs(5));
    });

    #[cfg(target_os = "macos")]
    install_dock_reopen_hook();

    event_loop.run_app(&mut app).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "windows"))]
    fn row(name: &str, config: &str) -> instances::Row {
        instances::Row {
            name: name.into(),
            config: config.into(),
            listen: Some("127.0.0.1:1".into()),
            state_dir: String::new(),
            log: String::new(),
            bucket: None,
            backend: None,
            error: None,
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_legacy_config_is_migrated_only_once() {
        // The registration check compares canonical paths; with a temp config
        // the row that names it suppresses the migration.
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("walgit.toml");
        std::fs::write(&cfg, "").unwrap();
        let r = row("default", cfg.to_str().unwrap());
        assert!(legacy_is_registered(&[r], &cfg));
        assert!(!legacy_is_registered(&[row("x", "/elsewhere/walgit.toml")], &cfg));
        assert!(!legacy_is_registered(&[], &cfg));
    }

    #[test]
    fn a_launchd_owned_listener_is_named() {
        let table = "PID\tStatus\tLabel\n34588\t0\tcom.sqb.walgit-serve\n-\t0\tcom.sqb.other\n";
        assert_eq!(
            launchd_label_of(34588, table).as_deref(),
            Some("com.sqb.walgit-serve")
        );
        assert_eq!(launchd_label_of(1, table), None);
    }

    /// A migration face that records every step and can fail one of them.
    #[cfg(not(target_os = "windows"))]
    struct FakeIo {
        rows: Vec<instances::Row>,
        launchd: Option<String>,
        port_was_open: bool,
        port_reads: std::cell::Cell<u8>,
        fail: Option<&'static str>,
        steps: std::cell::RefCell<Vec<String>>,
    }

    #[cfg(not(target_os = "windows"))]
    impl FakeIo {
        fn new() -> Self {
            Self {
                rows: Vec::new(),
                launchd: None,
                port_was_open: true,
                port_reads: std::cell::Cell::new(0),
                fail: None,
                steps: std::cell::RefCell::new(Vec::new()),
            }
        }
        fn steps(&self) -> Vec<String> {
            self.steps.borrow().clone()
        }
    }

    #[cfg(not(target_os = "windows"))]
    impl MigrationIo for FakeIo {
        fn rows(&self) -> Result<Vec<instances::Row>, String> {
            Ok(self.rows.clone())
        }
        fn register(&self, name: &str) -> Result<(), String> {
            self.steps.borrow_mut().push(format!("register:{name}"));
            if self.fail == Some("register") {
                return Err("config rejected".into());
            }
            Ok(())
        }
        fn unregister(&self, name: &str) -> Result<(), String> {
            self.steps.borrow_mut().push(format!("unregister:{name}"));
            Ok(())
        }
        fn stop_legacy(&self) -> Result<(), String> {
            self.steps.borrow_mut().push("stop-legacy".into());
            if self.fail == Some("stop") {
                return Err("no pidfile".into());
            }
            Ok(())
        }
        fn start_legacy(&self) -> Result<(), String> {
            self.steps.borrow_mut().push("start-legacy".into());
            Ok(())
        }
        fn start_instance(&self, name: &str) -> Result<(), String> {
            self.steps.borrow_mut().push(format!("start-instance:{name}"));
            if self.fail == Some("start") {
                return Err("bind failed".into());
            }
            Ok(())
        }
        fn port_open(&self) -> bool {
            // Only the first read sees the old server; the gate's read after
            // the stop must show the port freed.
            let n = self.port_reads.get();
            self.port_reads.set(n + 1);
            n == 0 && self.port_was_open
        }
        fn launchd_label(&self) -> Option<String> {
            self.launchd.clone()
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn migration_registers_before_it_stops_anything() {
        let io = FakeIo::new();
        assert_eq!(migrate_legacy(&io).unwrap(), Some("default".into()));
        assert_eq!(
            io.steps(),
            ["register:default", "stop-legacy", "start-instance:default"]
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_rejected_config_never_stops_the_old_service() {
        let mut io = FakeIo::new();
        io.fail = Some("register");
        let err = migrate_legacy(&io).unwrap_err();
        assert!(err.contains("config rejected"), "{err}");
        assert_eq!(io.steps(), ["register:default"]);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_failed_instance_start_rolls_back_to_the_old_service() {
        let mut io = FakeIo::new();
        io.fail = Some("start");
        let err = migrate_legacy(&io).unwrap_err();
        assert!(err.contains("已回滚"), "{err}");
        assert_eq!(
            io.steps(),
            [
                "register:default",
                "stop-legacy",
                "start-instance:default",
                "unregister:default",
                "start-legacy"
            ]
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn an_old_service_that_was_not_running_is_not_started_by_the_rollback() {
        let mut io = FakeIo::new();
        io.fail = Some("start");
        io.port_was_open = false;
        let _ = migrate_legacy(&io).unwrap_err();
        assert_eq!(
            io.steps(),
            [
                "register:default",
                "stop-legacy",
                "start-instance:default",
                "unregister:default"
            ]
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_failed_stop_rolls_the_registration_back() {
        let mut io = FakeIo::new();
        io.fail = Some("stop");
        let err = migrate_legacy(&io).unwrap_err();
        assert!(err.contains("停止旧服务失败"), "{err}");
        assert_eq!(
            io.steps(),
            ["register:default", "stop-legacy", "unregister:default", "start-legacy"]
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_launchd_owned_service_is_named_and_left_alone() {
        let mut io = FakeIo::new();
        io.launchd = Some("com.example.walgit".into());
        let err = migrate_legacy(&io).unwrap_err();
        assert!(err.contains("com.example.walgit"), "{err}");
        assert!(io.steps().is_empty());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn an_already_registered_legacy_config_is_left_alone() {
        let mut io = FakeIo::new();
        let cfg = legacy_config().display().to_string();
        io.rows = vec![row("default", &cfg)];
        assert_eq!(migrate_legacy(&io).unwrap(), None);
        assert!(io.steps().is_empty());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn the_migrated_instance_gets_a_free_name() {
        assert_eq!(legacy_instance_name(&[]), "default");
        let taken = row("default", "/x/walgit.toml");
        assert_eq!(legacy_instance_name(&[taken]), "default-2");
    }

    #[test]
    fn tray_note_is_visible_while_busy_and_after_a_failure() {
        assert_eq!(tray_note("", ""), None);
        assert!(tray_note("web 启动", "").unwrap().contains("web 启动"));
        assert!(tray_note("", "web 启动失败: boom").unwrap().contains("启动失败"));
        // The transition that used to be lost: pending ends, failure begins.
        let during = tray_note("web 启动", "").unwrap();
        let after = tray_note("", "web 启动失败: boom").unwrap();
        assert_ne!(during, after);
        assert_ne!(tray_note("", ""), after.clone().into());
    }

    #[test]
    fn note_actions_cover_the_pending_to_failure_transition() {
        // idle, nothing shown
        assert_eq!(note_action(false, "", "", ""), NoteAction::Keep);
        // action starts: the row appears
        assert_eq!(
            note_action(false, "", "web 启动", ""),
            NoteAction::Show("web 启动…".into())
        );
        // while the action is still in flight the pending label wins (the
        // failure text arrives first; the row must not flicker)
        assert_eq!(
            note_action(true, "web 启动…", "web 启动", "web 启动失败: boom"),
            NoteAction::Keep
        );
        // then the action ends (pending cleared): the row must be *updated*
        // to the failure, not left as the stale pending label
        assert_eq!(
            note_action(true, "web 启动…", "", "web 启动失败: boom"),
            NoteAction::Update("web 启动失败: boom".into())
        );
        // a clean action ends: the row disappears
        assert_eq!(note_action(true, "web 启动…", "", ""), NoteAction::Hide);
        // same text again: nothing to do
        assert_eq!(
            note_action(true, "x", "", "x"),
            NoteAction::Keep
        );
    }

    #[test]
    fn notes_are_sanitised_and_bounded() {
        let long = format!("a\u{7} b{}", "x".repeat(500));
        let out = sanitize_note(&long);
        assert!(!out.contains('\u{7}'));
        assert!(out.chars().count() <= 201, "{}", out.chars().count());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn the_import_gate_refuses_a_server_it_cannot_stop() {
        assert!(import_gate(Err("no pidfile".into()), false).is_err());
        assert!(import_gate(Ok(()), true).is_err());
        assert!(import_gate(Ok(()), false).is_ok());
    }

    #[test]
    fn skill_state_is_one_short_word_for_the_menu() {
        use skill::{LinkOutcome, Outcome, SkillResult};
        let ok = |name: &'static str, file: Outcome| SkillResult {
            name,
            file: Ok(file),
            link: Ok(LinkOutcome::Ok),
        };
        assert_eq!(skill_state_of(&[]), "未检查");
        assert_eq!(
            skill_state_of(&[
                ok("a", Outcome::UpToDate),
                ok("b", Outcome::UpToDate)
            ]),
            "已是最新"
        );
        assert_eq!(
            skill_state_of(&[ok("a", Outcome::Installed), ok("b", Outcome::UpToDate)]),
            "已安装"
        );
        assert_eq!(
            skill_state_of(&[ok("a", Outcome::Updated), ok("b", Outcome::UpToDate)]),
            "已更新"
        );
        assert_eq!(
            skill_state_of(&[
                ok("a", Outcome::KeptUserEdit("x".into())),
                ok("b", Outcome::UpToDate)
            ]),
            "有用户修改"
        );
        assert_eq!(
            skill_state_of(&[ok("a", Outcome::Migrated)]),
            "已更新"
        );
        let with_link = |file: Outcome, link: LinkOutcome| SkillResult {
            name: "a",
            file: Ok(file),
            link: Ok(link),
        };
        assert_eq!(
            skill_state_of(&[with_link(Outcome::UpToDate, LinkOutcome::Copied)]),
            "副本同步"
        );
        assert_eq!(
            skill_state_of(&[with_link(Outcome::Installed, LinkOutcome::Copied)]),
            "已安装(副本)"
        );
        assert_eq!(
            skill_state_of(&[with_link(Outcome::Updated, LinkOutcome::Copied)]),
            "已更新(副本)"
        );
        assert_eq!(
            skill_state_of(&[SkillResult {
                name: "a",
                file: Err("boom".into()),
                link: Ok(LinkOutcome::Ok)
            }]),
            "安装失败"
        );
    }

    #[test]
    fn dynamic_menu_text_escapes_windows_mnemonics() {
        let text = "a&b";
        #[cfg(target_os = "windows")]
        assert_eq!(menu_text(text), "a&&b");
        #[cfg(not(target_os = "windows"))]
        assert_eq!(menu_text(text), "a&b");
    }

    /// Unattended install is Windows + release-install only, and the env knob
    /// both pins (`0`) and forces (`1`) it.
    #[test]
    fn auto_install_only_applies_to_windows_release_installs() {
        // Not Windows: never, override or not.
        assert!(!auto_install_allowed(false, true, None));
        assert!(!auto_install_allowed(false, true, Some("1")));
        // Windows + installer directory: on by default.
        assert!(auto_install_allowed(true, true, None));
        // Windows + source checkout: the upgrade would rebuild — keep the click.
        assert!(!auto_install_allowed(true, false, None));
        // The knob wins in both directions.
        assert!(!auto_install_allowed(true, true, Some("0")));
        assert!(auto_install_allowed(true, false, Some("1")));
        // Anything else (unset, empty, junk) keeps the default.
        assert!(!auto_install_allowed(true, false, Some("")));
        assert!(auto_install_allowed(true, true, Some("yes")));
    }

    #[test]
    fn windows_release_channel_uses_installer_directories_only() {
        let current = std::path::Path::new(r"C:\Users\me\AppData\Local\Programs\walgit");
        assert!(windows_install_dir_matches(
            current,
            Some(r"C:\Users\me\AppData\Local"),
            Some(r"C:\Users\me")
        ));
        let legacy = std::path::Path::new(r"C:\Users\me\walgit");
        assert!(windows_install_dir_matches(
            legacy,
            Some(r"C:\Users\me\AppData\Local"),
            Some(r"C:\Users\me")
        ));
        let source = std::path::Path::new(r"C:\src\walgit\target\release");
        assert!(!windows_install_dir_matches(
            source,
            Some(r"C:\Users\me\AppData\Local"),
            Some(r"C:\Users\me")
        ));
    }

    #[test]
    fn enabled_global_menu_ids_route_including_upgrade() {
        assert_eq!(
            GlobalMenuAction::from_id("install-skill"),
            Some(GlobalMenuAction::InstallSkill)
        );
        assert_eq!(
            GlobalMenuAction::from_id("toggle-skill-auto"),
            Some(GlobalMenuAction::ToggleSkillAuto)
        );
        assert_eq!(
            GlobalMenuAction::from_id("upgrade"),
            Some(GlobalMenuAction::Upgrade)
        );
        assert_eq!(
            GlobalMenuAction::from_id("open-release-page"),
            Some(GlobalMenuAction::OpenReleasePage)
        );
        assert_eq!(
            GlobalMenuAction::from_id("quit"),
            Some(GlobalMenuAction::Quit)
        );
        assert_eq!(GlobalMenuAction::from_id("unknown"), None);
    }

    #[test]
    fn upgrade_click_checks_or_installs_from_the_expected_states() {
        for state in [ST_IDLE, ST_LATEST, ST_FAILED, ST_CHECK_FAILED] {
            assert_eq!(upgrade_click_action(0, state), UpgradeClickAction::Check);
        }
        assert_eq!(
            upgrade_click_action(0, ST_AVAILABLE),
            UpgradeClickAction::Install
        );
    }

    #[test]
    fn upgrade_click_ignores_in_flight_work() {
        for state in [ST_CHECKING, ST_INSTALLING] {
            assert_eq!(upgrade_click_action(0, state), UpgradeClickAction::Ignore);
        }
        for busy in [1, 2] {
            for state in [ST_IDLE, ST_LATEST, ST_FAILED, ST_CHECK_FAILED, ST_AVAILABLE] {
                assert_eq!(
                    upgrade_click_action(busy, state),
                    UpgradeClickAction::Ignore
                );
            }
        }
    }

    #[test]
    fn release_page_stays_routable_after_failures_and_while_busy() {
        for state in [ST_CHECK_FAILED, ST_FAILED] {
            assert_eq!(upgrade_click_action(0, state), UpgradeClickAction::Check);
            assert_eq!(
                GlobalMenuAction::from_id("open-release-page"),
                Some(GlobalMenuAction::OpenReleasePage)
            );
        }
        assert_eq!(
            upgrade_click_action(2, ST_AVAILABLE),
            UpgradeClickAction::Ignore
        );
        assert_eq!(
            GlobalMenuAction::from_id("open-release-page"),
            Some(GlobalMenuAction::OpenReleasePage)
        );
    }

    #[test]
    fn stale_detection_cannot_overwrite_newer_result() {
        let mut epoch = DetectEpoch::default();
        let automatic = epoch.start();
        let retry = epoch.start();
        let mut state = ST_CHECKING;

        // 点击重试更新一代,先回来并写入结果……
        if epoch.accepts(retry, 0) {
            state = ST_LATEST;
        }
        // ……更慢的自动检测旧结果后到,不能把菜单覆盖回旧状态。
        if epoch.accepts(automatic, 0) {
            state = ST_AVAILABLE;
        }
        assert_eq!(state, ST_LATEST);
    }

    #[test]
    fn detection_result_is_ignored_during_upgrade() {
        let mut epoch = DetectEpoch::default();
        let generation = epoch.start();
        assert!(!epoch.accepts(generation, 2));
    }

    #[test]
    fn upgrade_failure_is_not_overwritten_by_pre_upgrade_detection() {
        let mut epoch = DetectEpoch::default();
        let in_flight = epoch.start();

        // 进入升级:在途检测作废。
        epoch.invalidate();
        assert!(!epoch.accepts(in_flight, 2));

        // 旧结果在升级终止后到达,仍不能落到已经恢复的空闲状态上。
        let busy = 0;
        let mut state = ST_FAILED;
        if epoch.accepts(in_flight, busy) {
            state = ST_LATEST;
        }
        assert_eq!(state, ST_FAILED);

        // 终止态也不会被自动 tick 立刻重新开启检测。
        assert!(!auto_detect_allowed(busy, state));
    }

    // ---- 菜单循环自愈(win-tray-menu-capture-stuck) ----
    //
    // 真机上诱发一次"菜单循环卡死"不可控(触发条件未知),所以把判据抽成纯函数
    // 在这里断言:阈值、冷却、升级、上限、菜单关闭后重新计时。

    #[test]
    fn menu_watch_ignores_a_menu_the_user_is_browsing() {
        let t0 = Instant::now();
        let mut w = MenuWatch::default();
        assert_eq!(w.observe(t0, true), MenuAction::Idle);
        assert_eq!(
            w.observe(t0 + Duration::from_secs(30), true),
            MenuAction::Idle
        );
        assert_eq!(
            w.observe(t0 + MENU_STUCK - Duration::from_secs(1), true),
            MenuAction::Idle
        );
    }

    #[test]
    fn menu_watch_breaks_the_loop_after_the_stuck_threshold() {
        let t0 = Instant::now();
        let mut w = MenuWatch::default();
        assert_eq!(w.observe(t0, true), MenuAction::Idle);
        assert_eq!(w.observe(t0 + MENU_STUCK, true), MenuAction::Break);
        assert_eq!(w.stuck_for(t0 + MENU_STUCK), MENU_STUCK);
    }

    #[test]
    fn menu_watch_escalates_when_the_break_did_not_help() {
        let t0 = Instant::now();
        let mut w = MenuWatch::default();
        assert_eq!(w.observe(t0, true), MenuAction::Idle);
        let broke = t0 + MENU_STUCK;
        assert_eq!(w.observe(broke, true), MenuAction::Break);
        // 冷却窗口里不重复投递。
        assert_eq!(
            w.observe(broke + Duration::from_secs(5), true),
            MenuAction::Idle
        );
        assert_eq!(w.observe(broke + MENU_ESCALATE, true), MenuAction::Escalate);
    }

    #[test]
    fn menu_watch_gives_up_after_max_attempts() {
        let t0 = Instant::now();
        let mut w = MenuWatch::default();
        assert_eq!(w.observe(t0, true), MenuAction::Idle);
        let mut at = t0 + MENU_STUCK;
        assert_eq!(w.observe(at, true), MenuAction::Break);
        for _ in 2..=MENU_MAX_ATTEMPTS {
            at += MENU_ESCALATE;
            assert_eq!(w.observe(at, true), MenuAction::Escalate);
        }
        at += MENU_ESCALATE;
        assert_eq!(
            w.observe(at, true),
            MenuAction::Idle,
            "达到处置上限后不再投递(自愈失败也不能变成无限消息)"
        );
    }

    #[test]
    fn menu_watch_resets_when_the_menu_closes() {
        let t0 = Instant::now();
        let mut w = MenuWatch::default();
        assert_eq!(w.observe(t0, true), MenuAction::Idle);
        assert_eq!(w.observe(t0 + MENU_STUCK, true), MenuAction::Break);
        // 菜单关掉了:一切归零(下一次开菜单重新计时,不接上一轮)。
        assert_eq!(
            w.observe(t0 + MENU_STUCK + Duration::from_secs(1), false),
            MenuAction::Idle
        );
        let t1 = t0 + MENU_STUCK + Duration::from_secs(10);
        assert_eq!(w.observe(t1, true), MenuAction::Idle);
        assert_eq!(w.observe(t1 + MENU_STUCK, true), MenuAction::Break);
    }
}
