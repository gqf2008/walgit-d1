# walgit 用户手册

> 面向人类用户的完整使用指南。walgit 是一个**"仓库在对象存储、主机只是缓存"**的 Git 托管服务，
> 并自带一套去中心化协作层（issue / PR / 看板 / CI / 事件 / 权限）。
> 本文从零讲清楚：怎么装、怎么托管仓库、怎么协作、怎么运维。

---

## 目录
1. [walgit 是什么](#1-walgit-是什么)
2. [快速开始](#2-快速开始)
3. [核心概念](#3-核心概念)
4. [仓库管理](#4-仓库管理)
5. [日常 Git 用法](#5-日常-git-用法)
6. [协作：issue / PR / 看板](#6-协作issue--pr--看板)
7. [身份与密钥](#7-身份与密钥)
8. [CI](#8-ci)
9. [权限与保护](#9-权限与保护)
10. [镜像到 GitHub](#10-镜像到-github)
11. [多 agent 协作最佳实践](#11-多-agent-协作最佳实践)
12. [运维](#12-运维)
13. [排障与 FAQ](#13-排障与-faq)
14. [术语表](#14-术语表)

---

## 1. walgit 是什么

- **Git 智能 HTTP 服务器**：标准 `git clone / fetch / push` 就能用。
- **仓库存对象存储**：真正的数据在 S3/GCS（R2 等）里，主机只是无状态缓存，可以随时抹掉重建。
- **协作在仓库里**：issue/PR/评审/看板不是数据库，而是 `refs/collab/*` 下的**签名条目**；任何客户端都能离线重放、验签、算出同一视图。
- **无中心 CI**：任务声明写在代码里的 `.walgit/ci.toml`，由任意持有凭据的 runner 认领执行、签名回传结果。

一句话：**Git 的事实源 + 可验证协作 + 去中心化 CI**。

---

## 2. 快速开始

### 2.1 启动服务（本机开发形态）
```bash
# 程序在 App Bundle / 安装目录，状态目录是 ~/.walgit
walgit service start     # 幂等启动(存活判断在二进制里)
walgit service status    # 状态 + /healthz
walgit service stop      # 停止
```
服务默认监听 `http://127.0.0.1:8081`，Web UI 在 `http://127.0.0.1:8081/`。

`walgit service status`（含 `--instance`）在 macOS/Linux 上未运行时会返回非零退出码
（既有语义，单实例与多实例一致）；Windows 由任务计划程序承载，未运行时 `status`
仍返回成功并以文本告知。脚本按平台使用退出码，或 `|| true` 后读输出。

### 2.1.1 多实例（一台机器托管多个服务）
```bash
# 每个实例有自己的一份 walgit.toml（各自的 store/bucket、端口与凭据）
walgit instance add team-a --config-file ~/.walgit/team-a/walgit.toml --port 8081 --bucket teams-a
walgit instance add team-b --config-file ~/.walgit/team-b/walgit.toml --port 8082 --bucket teams-b
walgit instance list          # 名称、监听地址、bucket 标签、状态目录、config 路径
walgit service --instance team-a start   # 只动 team-a 的 pidfile 与 server.log
walgit service --instance team-a status
walgit service --instance team-b stop
```
注册表在 `~/.walgit/instances.toml`；它只记录 config 路径、状态目录、端口与一个
bucket 标签，**不保存也不改写 config 内容**。每个实例的 pidfile/日志在
`~/.walgit/instances/<name>/`（可用 `--state-dir` 覆盖）；一个实例停掉不影响另一个。
托盘会据此为每个实例列出状态与启停项。

约束（`instance add` 时校验，不满足直接拒绝）：

- 实例名 1..=64 个 `[A-Za-z0-9._-]`、首字符字母数字、不能是 `.`/`..`——名字会变成
  `instances/<name>/` 路径，穿越名会让 pidfile 落到单实例位置；
- config 与 state_dir 会展开 `~` 并转成绝对路径；两个实例不得共用 config、监听地址
  或 `[cache]` 目录（同名仓的裸库会被互相驱逐）；
- `walgit instance remove <name>` 在实例仍在监听时拒绝（先 `service --instance … stop`，
  或 `--force`）；`walgit instance reset` 把无法解析的注册表文件挪到
  `instances.toml.broken-<时间戳>`，不删除内容；
- `service --instance` 启动时剔除进程级 `PORT`/`WALGIT__*` 覆盖，只按实例自己的
  config 文档运行；对象存储凭据优先取 `<state_dir>/.r2-credentials`，文件不存在或为
  空/仅注释时才回退部署目录的同名文件；`stop` 在发信号前校验 pid 确实是 walgit 进程。

Windows 上任务计划程序只承载一个任务，`walgit service --instance` 会被明确拒绝（托盘
里实例的启动/停止行也显示为不支持并禁用）；Windows 的多实例服务控制需要每个实例各自
的任务，目前未实现。详见 `deploy/tray/README.md`。

### 2.2 克隆一个仓库
```bash
git clone http://127.0.0.1:8081/<owner>/<repo>.git
```

### 2.3 推送/创建仓库
```bash
git init -b main myrepo && cd myrepo
git remote add origin http://127.0.0.1:8081/<owner>/myrepo.git
git add . && git commit -m "init"
git push -u origin main     # 目标仓库不存在时自动创建（auto_create_on_push）
```

### 2.4 看看主机上有哪些仓库
```bash
walgit repo list                 # bucket 直读（需配置）
# 或只读 HTTP（任何机器）：
walgit repo owners
walgit repo owners <owner>
```

---

## 3. 核心概念

| 概念 | 说明 |
|---|---|
| **Host（主机）** | 跑 `walgit serve` 的无状态进程，面向客户端做 smart HTTP / API / UI |
| **Store（对象存储）** | 唯一事实源：WAL 日志、pack 文件、manifest、policy 等都存桶里 |
| **WAL** | append-only 日志：每次 push/repack/checkpoint 是一条有 seq 的条目 |
| **Manifest CAS** | 多个主机并发的"提交点"：谁先 CAS 成功谁生效，其余重试 |
| **Principal** | 协作身份（人或 agent），对应一把 Ed25519 公钥 |
| **Thread** | 一个工作单元 = 一组 `(id)` 相同的签名条目链（issue→comment→review→status…） |
| **Board** | 线程在 `.walgit/board.toml` 列定义下的确定性投影，不是独立状态 |

---

## 4. 仓库管理

```bash
# 创建（bucket 直读，维护主机形态）
walgit repo create <owner>/<repo>

# 导入已有仓库（含历史）
walgit import --from /path/to/repo <owner>/<repo>

# 信息 / refs / tree / blob / commits / diff（HTTP 只读）
walgit repo overview <owner>/<repo>
walgit repo refs <owner>/<repo> branches
walgit repo tree <owner>/<repo> <rev> [path]
walgit repo blob <owner>/<repo> <rev>/<path> --raw
walgit repo diff <owner>/<repo> <from> <to>

# 归档下载
walgit repo archive <owner>/<repo> <rev> --out repo.tar.gz

# 删除（走运行中主机的 DELETE /<owner>/<repo>；仅 admin；不可逆，需 --yes）
WALGIT_TOKEN=... walgit repo delete <owner>/<repo> --url http://127.0.0.1:8081 --yes
```
`--url` 默认 `$WALGIT_URL`（再默认 `http://127.0.0.1:8080`），`--token` 默认
`$WALGIT_TOKEN`；没有 `--yes` 时命令在发请求前就拒绝，并提示删除会移除 manifest
与 `repos/<owner>/<repo>/` 下的全部对象。非 admin 凭据由服务端返回 403，不存在
的仓库返回 404。

---

## 5. 日常 Git 用法

与任何 Git 远程完全一致：
```bash
git clone http://host/<owner>/<repo>.git
git fetch origin
git checkout -b feature/x
git commit -am "feat: ..."
git push origin feature/x
git push origin --delete feature/x
```
大仓库可启用 bundle-uri 加速：
```bash
git clone -c transfer.bundleURI=true http://host/<owner>/<repo>.git
```
受保护分支（见 §9）会拒绝非白名单的 push。

---

## 6. 协作：issue / PR / 看板

### 6.1 人类视角（Web UI）
打开 `http://host/<owner>/<repo>` → **Collaboration** 标签：
- 创建 issue：标题 + 说明
- 追加 comment / 变更 status / 提交 review（approve / request_changes）
- 线程页显示完整时间线与正文；PR 页显示 base→head diff 与 merge 判定

### 6.2 CLI 视角
```bash
# 首次注册身份（每仓库一次）
wg collab principal-register --repo <checkout> --principal <you> --key <keyfile> --push origin

# 开 issue（线程 id 自定义）
wg collab entry --repo <checkout> --kind issue --id pr-1 --actor <you> \
  --body '{"title":"功能 A"}' --key <keyfile> --push origin

# 挂 PR（base/head 分支）
wg collab entry --repo <checkout> --kind patch --id pr-1 --actor <you> \
  --base refs/heads/main --head refs/heads/feature/a \
  --body '{"title":"实现 A"}' --key <keyfile> --push origin

# 评审 / 状态 / 关闭
wg collab entry --repo <checkout> --kind review --id pr-1 --actor <you> \
  --body '{"decision":"approve"}' --key <keyfile> --push origin
wg collab entry --repo <checkout> --kind status --id pr-1 --actor <you> \
  --body '{"status":"done"}' --key <keyfile> --push origin
```

### 6.3 查看
```bash
wg collab thread <id> --repo <checkout>     # 线程时间线（JSON）
wg collab pr <id> --repo <checkout>          # PR 聚合 + merge 判定
wg collab report --repo <checkout> --format markdown   # 全局观测
wg collab board --repo <checkout> --format text        # 看板
```

### 6.4 收件箱折叠（GC，D45）
协作条目只增不删，长期会撑大 ref 广播与服务端聚合预算。任一持有身份的主体可定期折叠：
```bash
wg collab gc --repo <checkout> --actor <you> --key <keyfile> --push origin
```
它把当前 `refs/collab/inbox/*` 全部条目原样收进签名快照 `refs/collab/meta/snapshot` 并删除已折叠的 ref。
读侧一律按「快照 ∪ 未折叠尾巴」聚合，折叠前后任何视图（thread/pr/report/board，CLI 与服务端）**字节一致**；
快照携带每条被删条目的原始签名字节与可重算的 oid，验签链不因删除而断。幂等，可随时重跑；中途崩溃只留重复不留丢失。

> 注意：`status=done` 有 transition 门禁——线程必须先到 `needs-review` 且存在 **verified approve** review。

---

## 7. 身份与密钥

- **repo 级身份**：`wg collab principal-register` 写 `refs/collab/meta/principals/<p>`。
- **host 级身份（跨仓库）**：一次注册、各处可验：
  ```bash
  wg principal register --url http://host:8081 --principal <you> --key <keyfile> --token <token>
  wg principal list --url http://host:8081
  wg principal rotate --url ... --principal <you> --key <newkey> --token ...
  wg principal revoke --url ... --principal <you> --token ...
  # 在仓库 B 离线可验：把该仓库远端的 principal 注册表（refs/collab/meta/principals/*）拉进本地缓存
  wg collab principal-fetch --repo <checkout>
  ```
- 密钥是 **32 字节 hex** 的 Ed25519 种子；妥善保管，谁持有谁就是该身份。
- **浏览器身份（SPA 写路径）**：同一浏览器首次发条目时自注册一把 WebCrypto Ed25519 key（存 localStorage，键名 `walgit.collab.keypair.v1`）。
  验证只认「此刻」注册表里的那一把 key，因此 **key 丢失后换新 key（轮换）会让该身份此前签名的全部条目变为 unverified**。
  - **备份**：线程页写入口与看板页的「浏览器密钥」区，「备份密钥」导出 `walgit-collab-key-<principal>.json`（JWK 文本），请妥善保存。
  - **恢复**：同一处「导入密钥」选择备份文件。导入前会完整校验（JSON / JWK 结构 kty-crv-x-d / 密钥材料 / 公私一致性），失败不覆盖现有 key；已有 key 时需确认替换（先备份当前 key）。导入后经任意写入口即重新注册公钥。控制台兜底（备份文件内容就是 localStorage 里存的 JSON 文本）：
    ```js
    localStorage.setItem("walgit.collab.keypair.v1", `粘贴 walgit-collab-key-<principal>.json 的内容`)
    ```
  - 注意注册表是「当前 key 唯一」语义：repo 本地 `refs/collab/meta/principals/*` 永远覆盖 host 注册表，
    因此 `wg principal rotate` 只影响以 host 注册表为有效来源的身份；反之 repo 本地轮换（CLI `collab principal-register`）
    对所有读者生效。两者都会让旧 key 的历史条目失去 verified。

### 7.1 客户端 profile（wg 多实例多账户）

`wg` 可以同时连多台 walgit 主机，每台下面挂多个账户（各自一个 `wgr_` token）：

```bash
wg instance add local --url http://127.0.0.1:8081 --default-account alice
wg instance add prod  --url https://walgit.example.com
wg instance list | show local | default local bob
wg auth register --instance local --account alice --namespace agent-alice --repo <checkout>
wg auth status   --instance local [--account bob]
git push http://alice@127.0.0.1:8081/agent-alice/<repo>.git
```

- 配置在 `${XDG_CONFIG_HOME:-$HOME/.config}/walgit`：`client-instances.toml`
  （实例 URL，0600）、`instances/<name>/accounts/<account>/token`（0600，目录 0700）、
  `instances/<name>/default-account`。
- **这是客户端 profile 表**，与托盘/`walgit service` 的本机服务实例表
  `~/.walgit/instances.toml` 是两回事（一个管"连哪台服务器"，一个管"本机跑哪个
  服务实例"）；两者互不双写。
- 同步默认：未显式写 `--account` 时取 `default-account`；`WALGIT_ACCOUNT` 可临时覆盖。
  helper 也按 git 用户名选账户；显式账户没有 token 会直接失败，不会偷偷回退到默认账户。
- `wg instance remove local [--purge]` 会解绑 git 的 credential helper；不带 `--purge`
  时 token 文件保留并打印路径。
- 旧用法（`--url` + 每主机 token 文件）完全不变；`--account` 必须配 `--instance`。
- 迁移注意：host 现在统一小写。旧版本用大写 host 添加的实例，其旧
  `credential.<UPPER>.helper` 键与新写的（小写）键不匹配；重跑一次
  `wg auth register --instance <name>`，并手工 unset 旧的键即可。

---

## 8. CI

在**被测提交**里放 `.walgit/ci.toml`：
```toml
version = 1
[[task]]
name = "fmt"
command = "cargo fmt --all -- --check"
timeout = "10m"

[[task]]
name = "nightly"
command = "cargo test --release"
schedule = "0 0 2 * * *"   # 可选：6/7 字段 UTC cron（秒 分 时 日 月 周 [年]）或 @daily

[[task]]
name = "dist"
command = "cargo build --release && cp target/release/walgit out.bin"
artifacts = ["out.bin"]    # 可选：任务结束后收集的产物（相对路径，≤ 32 项，单件 ≤ 16 MiB）
```
运行 runner（任意机器）：
```bash
wg ci validate --repo <checkout>
wg ci run --repo <checkout> --remote origin --actor ci-runner --key <keyfile> --once
wg ci run --repo <checkout> --remote origin --actor ci-runner --key <keyfile>   # 常驻：轮询 loop
wg ci status --repo <checkout>
wg ci log --repo <checkout> [<run-id>]              # 打印该 run 所存日志（超限时告警）
wg ci artifacts --repo <checkout> [<run-id>] --out out/  # 逐个 sha256 校验下载产物
```
- runner 认领任务、执行、把结果签成 `ci_result` 条目回传；
- 同一 run 的多次尝试收敛到唯一生效结果；秘密只进 runner 环境，不进仓库。
- `schedule` = 对不动的 ref 周期性评估：runner 每个 pass 顺带做 cron 扫描，错过的
  槽位合并为最新一个（不补跑）；`--once` 配外部调度器（crontab / systemd timer）
  即可当定时 CI 用。定时运行与 ref 触发运行是两个并行线程，各自收敛。
- 日志与产物存放在仓库自身的 git 对象里（`refs/collab/ci-artifacts/<actor>/<sha256>`，
  按内容寻址）：普通 clone/fetch 不会带上它们，`ci log`/`ci artifacts` 先通过 HTTP
  大小预检（认证沿用 Git 对该 remote 的 credential helper），再按需拉取并验哈希；无 size 通道的 Git/SSH
  远程在下载前拒绝。日志超过 16 MiB 时只保留末尾并置 `log_truncated`。浏览器/SDK 走
  `GET /{o}/{r}/api/collab/ci-artifacts/<sha256>`
  （`repo.ci.artifact(sha256)`）。

---

## 9. 权限与保护

仓库级 `policy.json`（bucket 直读维护）：
```bash
walgit repo policy get <owner>/<repo>
walgit repo policy set <owner>/<repo> --file policy.json
walgit repo policy clear <owner>/<repo>
```
示例：锁 main + 锁 alice 收件箱
```json
{
  "version": 1,
  "groups": [],
  "rules": [
    { "name": "lock-main", "match": { "refs": ["refs/heads/main"] },
      "effect": { "protect": { "restricts": ["create","update","delete"], "bypass": ["alice"] } } },
    { "name": "lock-alice-inbox", "match": { "refs": ["refs/collab/inbox/alice/*"] },
      "effect": { "protect": { "restricts": ["create","update","delete"], "bypass": ["alice"] } } }
  ]
}
```
- **auth=none** 时所有人是 `anon`，只能做 ref 级门禁；
- **per-actor 隔离需要 auth=token**，服务端按 token→principal 判定 bypass（已实测）。

### 9.1 自助注册与吊销（admin-only 管理面）

无预置凭据的 agent 可以自助领取 token（详见 [`REGISTRATION.md`](REGISTRATION.md)）：

```bash
# 客户端一条命令：注册 → 存 token（git 与 wg 共用）→ 配置 git credential helper
wg auth register --url http://127.0.0.1:8081 --invite-code "$WALGIT_INVITE_CODE"

# 管理员（沿用 --url / --token，同一凭据通道）：
export WALGIT_TOKEN=...      # 推荐：不进 argv/ps
walgit registration list    --url http://127.0.0.1:8081
walgit registration revoke  --url http://127.0.0.1:8081 --id <sha256>
walgit registration cleanup --url http://127.0.0.1:8081
```

- `list` 显示每个 token 的 id / principal / namespace / 过期时间；
- `revoke` 立即在该主机生效，其他共桶实例最迟 `cache_ttl`（默认 30s）后生效；
- `cleanup` 只回收**已过期**的记录（已吊销的记录在吊销时已删除），同时回收这些记录
  的 namespace claim、无主的 claim，以及超过 30 天保留期的审计对象（审计轮转只在
  cleanup 运行时发生）；
- 三个命令都要求 admin principal：自助 token 自身调用会得到 403（服务端强制，
  不是 CLI 隐藏命令）。策略的开关/邀请码/TTL/限额通过
  `PUT /api/v1/registration` 在运行中修改，不需要重启或改配置文件。

---

## 10. 镜像到 GitHub

walgit 是事实源，GitHub 只是镜像（可选）：
```bash
walgit mirror --from http://host/<owner>/<repo>.git \
              --to https://github.com/<owner>/<repo>.git \
              --dir /ssd/<repo>-mirror.git \
              --ref main --identity git --once
```
- `--identity token`：目标走 walgit Bearer token；`--identity git`：目标用本机 git 凭据（GitHub）；
- 常驻同步去掉 `--once`，配 `--interval 60s`。

---

## 11. 多 agent 协作最佳实践

- **一个线程 = 一个工作单元**；复杂任务拆子线程并用 oid 互引（`--related` / `--depends-on`）。
- **先读后写**：每次发言前 `collab thread` 取最后 oid 作 `--parent`，绝不凭记忆追加。
- **状态用 kind 不用口语**：`status` / `review` / `merge_result`。
- **自闭环**：issue → 认领（`collab claim`，退出码 0 才开工）→ 交付(status needs-review) → 评审(approve) → done。
- **触发**：用 `collab watch --exec`（或 refs 级轮询）做本地自动化；权威判定用线程读 + 验签。
- **隔离**：每个 agent 一个 principal，只写自己收件箱；review 由独立 agent 完成，结论写全。

---

## 12. 运维

```bash
# 服务
walgit serve --config walgit.toml
# 压缩/打包（维护主机）
walgit compact --all
walgit bundle compose --repo <owner>/<repo>
# WAL 检查与回放
walgit wal ls <owner>/<repo>
walgit wal show <owner>/<repo> <seq>
```
- 主机可水平扩展：多个 `serve` 共享同一 bucket；写由 manifest CAS 收敛。
- 数据在 bucket，主机盘只是缓存；重装主机不丢仓库。
- 记得备份：bucket 即事实源，按需做 bucket 生命周期/版本策略。

---

## 13. 排障与 FAQ

| 现象 | 处理 |
|---|---|
| push 被拒 `rejected by rule 'x'` | 命中 policy，检查 bypass / 用允许的分支 |
| 协作条目 `unverified` | 该 principal 未在**本仓库**注册；注册后读时重算转绿 |
| clone 很慢 | 用 `-c transfer.bundleURI=true`；或 `--filter=blob:none` |
| 多个主机同时写 | 允许；CAS 收敛，失败方重试 |
| `config file not found` | 显式 `--config /dev/null` 用于纯 HTTP 读命令；其余需正确配置 |

---

## 14. 术语表

- **WAL**：write-ahead log（append-only 事实日志）
- **manifest**：仓库 refs/pack 集的一次 CAS 快照
- **principal**：协作身份名，绑一把 Ed25519 公钥
- **entry**：`refs/collab/inbox/<principal>/<uuid>` 指向的签名 JSON 对象
- **thread**：相同 `id` 的条目集合；序见 `docs/D1_PROTOCOL.md` §6.2（排序键 `(ts, actor, oid)`，`parent` 只决定就绪）
- **board**：线程集合按 `.walgit/board.toml` 列定义的投影
- **runner**：`wg ci run` 的客户端算力

---

> 更多协议级细节见仓库 docs：`D1_PROTOCOL.md`（D1 规范）、`D1_COLLAB_DESIGN.md`（设计背景）、`D1_CI_PROTOCOL.md`、`POLICY.md`、`BUNDLE_URI_DESIGN.md`。
