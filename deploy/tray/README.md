# walgit 托盘应用(deploy/tray)

本机 walgit 服务的系统托盘:启停、新版本自动检测(Windows 装机版**免点击自动
升级**,其余形态检测到只提示、由用户点击才升级)、退出仅退托盘(服务保持运行)。
三平台共用同一套 Rust 实现
`tray-rs`(issue #183);`macos/` 只负责 App Bundle / DMG 的组装、签名与
公证,以及首次启动的状态目录 bootstrap。

| 目录 | 平台 | 技术 |
|---|---|---|
| `macos/` | macOS | 打包:`build.sh` 组 App Bundle、`build-dmg.sh` 签名+公证+出 DMG;`release-install.sh` 换装回滚 |
| `tray-rs/` | macOS / Windows / Linux | Rust + tray-icon + winit(独立 crate,**不加入** walgit workspace);Windows 更新 helper 也从这里构建并随安装器分发 |

## 菜单(三平台一致)

菜单就是**实例列表**：每个实例一个子菜单，所有实例一律平等——没有“全局服务”行，
也没有哪个实例被当作默认实例。

- **实例子菜单**，标题 `名称 — 127.0.0.1:<端口>`：
  - 状态行（只读）：`运行中 · 健康` / `运行中 · /healthz 无响应` / `已停止`；
    配置读不出来时显示原因；配置为 memory 后端的实例额外标注「内存后端(数据不落盘)」。
  - **一个动词行**：按实时状态显示「启动」或「停止」；点击时再以端口探测决定动作，
    标签与动作不会不一致。
  - **打开 Web UI**：打开该实例自己的 `http://<listen>/`（通配监听映射到回环）。
  - **打开日志**：打开该实例的 `server.log`。
  动作统一走 `walgit service <verb> --instance <name>`（pidfile/日志按实例隔离）；
  一个实例配置坏、起不来或不通只影响它自己那一行。
- **旧式单实例配置自动纳管**：启动时若 `<state dir>/walgit.toml` 存在且尚未登记，
  托盘在建菜单之前完成一次性迁移——先 `walgit instance add default --config-file …`
  （只校验配置、写注册表，不动在跑的旧服务），成功后再停旧单实例服务、以实例方式启动；
  任一步失败都按相反顺序回滚（撤销登记、必要时重启旧服务），并在备注里说明原因。
  迁移后 `default` 就是一个普通实例，与其它实例完全平级，没有特权入口。
  - 旧服务若由 launchd 等外部 supervisor 托管（停掉会被拉回），托盘不擅自停用它：
    备注里点名该 job，先 `launchctl bootout`/`disable` 再启动托盘。
  - 空注册表时显示“未登记实例 — `walgit instance add …`”。
- **版本/升级行**（托盘级，与实例无关，abb 式状态机）：
  `版本 <version> · 检查更新…` → `正在检查更新…` → `已是最新 ✓(点击重查)`
  → `⬆️ 下载并升级到 v<version>(当前 <version>)` 或 `⬆️ 从源码升级到 <sha>`
  → `升级中… · 下载/校验/换装` → 成功回「已是最新」/ 失败保留旧版本
- **退出托盘(服务保持运行)**
- **Windows**：实例的启动/停止行显示“不支持”并禁用——任务计划程序只承载一个
  `walgit` 任务(D48)，Windows 的多实例需要每个实例各自的任务（未实现）。

注册表由 `walgit instance add|list|show|remove` 维护；托盘只读
`walgit instance list --format json`，**从不解析或改写实例的 walgit 配置内容**。
菜单在托盘启动时读取注册表；旧配置的迁移发生在建菜单之前，所以 `default` 一出现就是普通行。

> macOS 入口(D63,取代 #197 的 Dock 方案):App Bundle 声明 `LSUIElement=true`,
> 托盘只驻留**菜单栏**,不占 Dock、不进 Cmd+Tab——它就是一个后台 agent。
> 菜单栏状态项是唯一入口;**`open -a walgit-tray` = 打开 Web UI**:对一个已运行
> 的 app 来说,macOS 把"再次打开"投递给应用 delegate 的
> `applicationShouldHandleReopen:hasVisibleWindows:`,winit 不转发它,所以托盘在
> 启动时把该方法注入 **winit 的 delegate 类**(它没实现,故不覆盖其行为;实现见
> `deploy/tray/tray-rs/src/main.rs` 的 `install_dock_reopen_hook`)。CI 没有窗口
> 服务器,`test.sh` 用 `WALGIT_REOPEN_SELFTEST=1` 直接调那个选择子作为回归门禁。
> 运行时的 activation policy 也设成 `Accessory`,所以裸 `cargo run`(没有
> Info.plist)同样不弹 Dock 图标。

### 多实例的语义与限制

- **注册表边界**:`~/.walgit/instances.toml` 只管本机**服务实例**(host instance)。
  远端认证由普通 git 的 credential helper 承担;`wg` 客户端及其 client profile
  (`client-instances.toml`、`wg instance`)已在 v0.18 随 D1 层移除(D78)。
- **名字与路径**:实例名 1..=64 个 `[A-Za-z0-9._-]`、首字符字母数字、不能 `.`/`..`;
  config/state_dir 入库前展开 `~` 并转绝对路径。名字会变成路径,穿越名会被拒绝。
- **冲突**:两个实例不得共用 config、监听地址或 `[cache]` 目录;`instance add` 时
  加载两份配置文档核对,`WALGIT__*`/`PORT` 环境覆盖不参与判断。
- **动作与守卫**:任何动作在途时全部实例行禁用(同一个 busy 守卫);状态行每次重建时
  重新探测(监听 + `/healthz`),不会停在旧状态。
- **env 与凭据**:`service --instance start` 剔除继承的 `PORT`/`WALGIT__*`,只按实例
  config 文档运行;对象存储凭据优先 `<state_dir>/.r2-credentials`,否则回退部署目录
  同名文件。`stop` 发信号前用 `ps` 校验 pid 确实是 walgit 进程,pidfile 不再等于
  杀任意同用户进程。
- **删除**:`walgit instance remove <name>` 在实例仍监听时拒绝(先 stop,或 `--force`);
  注册表写入带锁文件,损坏时 `walgit instance reset` 把文件挪到
  `.broken-<ts>` 而不是删除。
- **Windows**:`walgit service --instance` 会被明确拒绝——任务计划程序只承载一个
  `walgit` 任务(D48);托盘里实例的启动/停止行在 Windows 上显示为不支持并禁用。
- 注册表在托盘启动时读取一次;增删实例后重启托盘生效。
- 托盘调用 `walgit instance list --format json` 只读 stdout,CLI 的 stderr 警告不会
  再把解析打坏(否则托盘会显示零实例)。

## 托管技能包（Claude Code）

托盘启动时（除非停用）安装一个**跨智能体共享**的技能。两层结构，与钉钉等技能同构：

- **共享层（唯一事实源）**：`<home>/.agents/skills/<name>/SKILL.md`
  （环境提供绝对路径的 `AGENTS_HOME` 时用它作根，否则 `~/.agents`）。
- **发现层**：`CLAUDE_CONFIG_DIR/skills/<name>`（默认 `~/.claude/skills`，
  Windows `%USERPROFILE%\.claude\skills`）是**相对软链**
  `../../.agents/skills/<name>`；Claude Code 按自己的约定发现它。

安装的技能：

- `walgit-instances` —— 本机实例配置：注册表格式、`walgit instance` /
  `walgit service --instance`、`[store]`（S3/R2 endpoint、bucket、凭据位置）、
  自助注册与常见故障。

正文来自仓库的 `skills/walgit-instances/SKILL.md`，构建时 `include_str!` 进二进制
（运行时不依赖检出，也没有第二份副本）。

**版本与冲突**：每份共享层文件最后一行是
`<!-- walgit-tray-skill: sha256=<正文哈希>; app=<版本> -->`。缺失则写；内容相同
不动；旧版且正文哈希与标记一致才更新；用户改过、标记后追加、无标记、非普通文件
或符号链接时**不覆盖**，菜单显示「有用户修改」。发现层是软链且指向共享层则保持；
指向别处、或是个真实目录时保留原样并报冲突——只有一个例外：**只含我们 pristine
副本的真实目录**（Windows 无软链权限时的回退形态）会被重试链接，仍不行则原子刷新
副本，菜单显示「副本同步 / 已安装(副本) / 已更新(副本)」，不报用户修改。共享层目录/文件若本身是软链同样拒绝，
写入走同目录临时文件 + rename。

**迁移**：旧版本（只写 `~/.claude/skills` 真实目录）首次运行新托盘时，带合法标记
的真实目录会被搬到共享层、原位置换成软链；无标记或用户改过的目录保留不动并提示。

**清理退役技能**：旧托盘安装过 `wg` 技能，v0.18 起不再安装。升级时托盘会清理它，
但只删除**仍是托盘写入的 pristine 副本**（共享层标记与正文哈希一致、目录只含
`SKILL.md`；发现层是指回共享层的软链或同样的 pristine 副本）。用户改过、外来目录
或指向别处的软链一律保留，并把原因写进 `tray.log`。

标记里的 sha256 是**完整性**校验（判断“是不是我们写的那份”），不是签名：刻意伪造
一个自洽标记等同于自己改文件，托盘会把它当作我们的版本；这不会带来越权（只能写
这个技能目录）。

菜单：`安装/更新技能包 · <状态>` 手动执行一次；`停止自动安装技能包` /
`恢复自动安装技能包` 切换启动时自动安装（标记文件
`<状态目录>/skill-autoupdate-off`）。

## 升级语义


自动的只有「检测」:启动 30 秒后、此后每 30 分钟检查一次。macOS App Bundle
与 Windows 安装目录用已安装 app 版本比对 GitHub latest release(机器上不需要
源码仓库)；开发机与 Linux 比对源码仓库 `HEAD` 与 `origin/main`——源码已
对齐 main 时,新的 Release 仍会提示。
发现更新 → 菜单行变「⬆️ 下载并升级」或「⬆️ 从源码升级」+ 系统通知。升级由谁
触发分两种:**Windows 装机版(安装器目录)自动装**——检测到 90 秒后走与点击
完全相同的安装管线(helper 停服务 → 静默安装 → 版本/健康校验 → 起服务 →
重启托盘),失败回滚;**macOS App Bundle、开发机与 Linux 仍必须用户点击**。
`WALGIT_AUTO_UPGRADE=0` 可把某台机器钉回手动。被回滚过的版本写进
`<state>/update/auto-upgrade-failed`,托盘不再自动重试它(菜单里仍可手动点)——
否则 helper 回滚后拉起旧托盘、旧托盘再检测到同一版本,会无限循环。

macOS Release 升级管线:下载 DMG → 校验 GitHub `sha256`(精确等值)→ 校验
签名/公证/版本(精确 token)→ 停服务 → 备份并替换 App Bundle → 从新
Bundle 启动服务 → 健康验证；失败恢复旧 App Bundle。`~/.walgit` 里的
配置、cache、keys、日志和凭证不参与换装或回滚。

Windows Release 升级管线:从安装目录运行且 `walgit.exe --version` 可读时进入
Release 通道(不需要源码仓库)。只选择 `walgit-setup-<version>-x64.exe`；
GitHub API 的 `sha256` digest 缺失/格式错误/与下载文件不等值时拒绝安装。
下载新版和当前版本两个安装器后，托盘把同目录的 `walgit-upgrade-helper.exe`
复制到 `%USERPROFILE%\.walgit\update\<pid>`，启动 helper 后退出。helper
等待旧托盘 PID 退出 → 用旧安装目录的 `walgit service stop`（D48 任务收尾）→ 静默运行新版安装器
(`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`) → 校验安装目录的二进制版本
→ `walgit service start` → 轮询 `/healthz` 的 `version` 等于目标版本。任一步
失败都运行旧版本安装器回滚，再启动旧服务、校验旧版本健康并重启旧托盘；
全过程写入 `%USERPROFILE%\.walgit\tray.log`。当前安装目录是
`%LOCALAPPDATA%\Programs\walgit`，同时识别旧 `%USERPROFILE%\walgit` 布局；安装器在
`{app}` 写的 `.walgit-install` 标记也覆盖自定义安装目录。
升级成功后 helper 会清理 `%USERPROFILE%\.walgit\update\<pid>`（含新版和回滚两份
安装器）；失败时保留该目录与两份安装器，便于排查。

> **Bootstrap 边界**：本机制从**首个包含 helper 的发布版**开始生效；此前已安装的
> Windows 装机版需要手动运行一次该版安装器，之后菜单升级才能生效。旧托盘没有
> Release 通道，无法自举到第一个支持它的版本。
>
> **真机验证边界**：UAC / 杀软 / 未签名告警、真实 Inno 安装器替换正在运行的
> 文件、真实 Task Scheduler 与安装器组合仍需发布后在真 Windows 上验证；当前
> `tray-rs` 集成测试使用临时目录中的假安装器真跑成功与健康失败回滚两条序列。
macOS 0.5.x/0.6.0 升级到新布局时，新 tray 会临时建立
`~/.walgit/walgit -> App Bundle/walgit` 和 `.skeleton-version`，让旧 helper
完成升级；5 分钟后自动清理，不保留程序副本。
健康检查与 `[server].listen` 同源,自定义端口不会被误判成服务已停止。

源码升级管线:ff-merge main → `cargo build --release -p walgit-cli` →
备份(`walgit.bak-tray`)→ 停 → 热换 → 起 → 15s 健康验证,失败自动回滚。
源码升级需要本机有 git 与 rustup/cargo。

## 约定

- **程序目录**:macOS 在 `walgit-tray.app/Contents/Resources/walgit`；
  Windows/Linux 在安装目录或 `/usr/bin`。程序不再复制到用户状态目录。
- **状态目录**:`~/.walgit`，只放 `walgit.toml`、`cache/`、
  `server.log`、`walgit.pid`、`.r2-credentials` 等用户状态。macOS 首次
  启动只初始化缺失的 `walgit.toml`。**CLI 入口全平台一致**（`src/cli_entry.rs`）：
  每次启动都确保新开的 shell 能解析到 `walgit` —— 先看进程与登录 shell 的
  `PATH`，在「在 PATH 上且可写」的候选里挑一个（`~/.local/bin` → `/opt/homebrew/bin`
  → `/usr/local/bin`；Linux 同序去掉 Homebrew）建软链；都不在 PATH 上时仍建入口，
  日志说明还要自己加一行 PATH（walgit 不改任何 shell 配置）。Windows 没有软链车道，
  等价动作是把安装目录幂等追加进 `HKCU\Environment\Path`。显式 `WALGIT_CLI_LINK`
  仍是单目标覆盖，失败会明确记录。
- **CLI 入口只能是软链（D65）**:上面那个路径上若是**手抄的副本**,升级永远
  到不了它——实测线上:一份 10 月 27 日复制的 `~/.local/bin/walgit` 一直在
  跑 `walgit mcp`,而那条子命令早已随发版删除,同一台机器的 `/healthz` 却是
  `v0.11.0`。现在启动时:副本(能 `--version` 答出 walgit,且 ≥1 MiB,因此
  永不执行别人的包装脚本)被改名为 `walgit.copy-<unix 秒>`(不删除,是用户的
  文件)并换成软链,同时写 `~/.walgit/cli-link-healed.json` 供 UI 报告;
  **不是** walgit 程序的文件(包装脚本、别的工具、用户自建软链)一律不动。
- **release 资产一个平台一件安装器(issue #108)**:
  macOS `walgit-<version>-arm64.dmg`(app 拖入 Applications,首次启动
  自动建部署骨架)、Windows `walgit-setup-<version>-x64.exe`
  (`deploy/windows/`,含托盘与本体)、Linux `walgit_<version>_amd64.deb`
  (`deploy/linux/build-deb.sh`,装 /usr/bin 三件 + 示例配置 + 托盘
  .desktop)。裸二进制不再发布。
- 服务地址:`http://127.0.0.1:8081`(托盘探活/开页与 `walgit.toml` 的
  `[server] listen` 同源解析,改端口不再需要改托盘;#73)
- 内存后端:托盘点状态行与 Web 概览页横幅显式标注「数据不落盘」(#73)
- 源码仓库:环境变量 `WALGIT_REPO`,默认 `/Volumes/DataExt/GitHub/walgit`
  (仅源码升级通道需要;macOS Release 升级不需要)
- 日志:`~/.walgit/tray.log`

## 构建

### macOS(DMG)

```bash
./build.sh 0.6.4                                    # 只组 App Bundle(cargo 构建 tray-rs)
./build-dmg.sh 0.6.4                                # 构建/注入版本/签名/公证
NOTARY_KEYCHAIN=/path/to/notary.keychain-db ./build-dmg.sh 0.6.4
./test.sh                                           # tray-rs 单测 + AppleDouble/公证/换装守卫
```

`build.sh` 用 `cargo build --release` 构建 `tray-rs` 并组装 App Bundle
(`WALGIT_TRAY_BIN` 可传预构建产物)；`build-dmg.sh` 自己执行
`WALGIT_BUILD_SHA=v<version> cargo build` 并断言
`walgit --version`；在原生 APFS 临时目录组装/签名，去 AppleDouble 后
用 `ditto --norsrc --noextattr` 提交公证，失败不会覆盖已有 DMG。默认
notary profile 为 `voicecall-notary`；非交互环境可显式传
`NOTARY_KEYCHAIN`。

CI 使用 `APPLE_ID` + `APPLE_TEAM_ID` + `APPLE_APP_PASSWORD` 直传公证凭据，
并设置 `CODESIGN_KEYCHAIN` + `CODESIGN_KEYCHAIN_PASSWORD` 让 `codesign`
显式使用临时钥匙串；三件套缺一即失败，不会悄悄回退到本机 profile。

构建只需要 Rust 工具链(无 Swift/Xcode SDK 依赖)。`build.sh` 把托盘
`walgit-tray`(tray-rs)放进 `Contents/MacOS`,walgit 二进制 +
`release-install.sh` + `walgit.toml.template` 打进 app Resources；首次启动
只在 `~/.walgit` 初始化缺失的状态配置(旧 `~/walgit` 布局则复制状态并留
5 分钟升级桥),产物做 ad-hoc 整体签名,独立
`codesign --verify --deep --strict` 可过。`build-dmg.sh` 走全链:app 签名+
公证+装订 → hdiutil 出 DMG(拖放安装)→ DMG 签名+公证+装订。App 图标
`walgit.icns`(Finder / 通知里看到的那个)仍然打进 bundle:把 `walgit.icns` 放在
同目录再跑 build.sh(可选,缺省用通用图标)。Dock 里不显示它(D63)。
开机自启:系统设置 → 通用 → 登录项 → 添加 walgit-tray.app。

菜单上的版本语义:upgrade 行显示**托盘 app 版本**(`版本 X`),正在跑的服务
版本另附为 `· 服务 Y`——两者不同步时不再把服务版本当成"当前/已最新"
(#170)。

`test.sh` 先跑 tray-rs 单测(Release JSON 解析含 stale asset/缺 digest 负例、
语义版本比较含 build metadata、菜单版本语义),再跑打包链路守卫, fixture 覆盖:

- 真实 App Bundle 布局：程序在 Resources，缺席 `walgit-ensure` /
  `run-walgit.sh` 等旧托管文件；
- `release-install.sh` 成功换装、版本不符时回滚 App Bundle；
- `~/.walgit` 状态初始化、旧布局清理、cache/用户文件保留；
- **升级前服务在跑** → 从新 App Bundle 重启并确认 `/healthz` 到 `v<new>`;
  **升级前停着** → 不拉起(尊重"停止服务"的显式意图);
  新版本;
- 构建/发布路径不再出现 Swift 托盘(源码名或编译命令命中即红)。

全部在临时状态目录内完成,不碰真实 `~/.walgit` 与 launchd/服务。

### Linux(.deb)

```bash
cargo build --release --bin walgit --bin walgit-server   # 先有二进制
cargo build --release --target-dir target --manifest-path deploy/tray/tray-rs/Cargo.toml
deploy/linux/build-deb.sh target/release 0.2.0           # 产物 walgit_0.2.0_amd64.deb
```

`dpkg-deb` 组装,零新依赖:三件二进制 → /usr/bin,`walgit.example.toml` 与
D43 未配置模板 → /usr/share/walgit,托盘 → /usr/share/applications;
postinst 只初始化安装用户的 `~/.walgit/walgit.toml`(幂等不覆盖)；程序
留在 `/usr/bin`，与 mac App Bundle / Windows 安装目录一致。CI 每个 PR 用
debug 二进制校验脚本(release.yml 打 tag 时用 release 二进制)。

### Windows / Linux / macOS(Rust)

```bash
cd deploy/tray/tray-rs && cargo build --release
# 产物 tray-rs/target/release/walgit-tray(.exe),与 walgit 放同一安装目录
```

Linux 无需额外系统开发包：托盘走 `tray-icon` 的 `ksni` feature（StatusNotifierItem/
DBusMenu，纯 Rust），不再引 libappindicator/gtk/libxdo，也不再依赖 glib。Windows 上 release
产物为 GUI 子系统(无控制台)、单实例、首次运行自动创建 `~/.walgit`
状态目录并写 `tray.log`;细节见 `tray-rs/README.md` 的「Windows 说明」。
