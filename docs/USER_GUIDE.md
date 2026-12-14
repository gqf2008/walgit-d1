# walgit 用户手册

> 面向人类用户的完整使用指南。walgit 是一个**"仓库在对象存储、主机只是缓存"**的 Git 托管服务，
> 自带浏览 Web UI、JSON API/SDK 与按仓库的推送策略。协作是 **git-native** 的：工作项记录、
> 智能体消息和提交注记都是普通 git ref，不需要额外客户端。
> 本文从零讲清楚：怎么装、怎么托管仓库、怎么协作、怎么运维。

---

## 目录
1. [walgit 是什么](#1-walgit-是什么)
2. [快速开始](#2-快速开始)
3. [核心概念](#3-核心概念)
4. [仓库管理](#4-仓库管理)
5. [日常 Git 用法](#5-日常-git-用法)
6. [协作：工作项记录 / 收件箱 / 注记](#6-协作工作项记录--收件箱--注记)
7. [身份与凭据](#7-身份与凭据)
8. [持续集成](#8-持续集成)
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
- **协作在 git 里**：工作项是 `refs/issues/<id>` 上只追加的记录，智能体消息在
  `refs/inboxes/<principal>`，提交注记在 `refs/notes/*`；页面只是这些 ref 的只读视图。
- **没有服务端协作状态**：没有 issue/PR 数据库，也没有协作服务；评审是建议，合并由
  Leader 在读完最新记录后确认。

一句话：**Git 的事实源 + git-native 的协作记录 + 可丢弃的主机**。

> v0.18 移除了旧的去中心化协作层（D1）、`wg` 客户端和 D1-CI（D78）。旧的
> `refs/collab/*` 数据保留为普通 git 数据——可读、未迁移、未删除；新工作使用
> `refs/issues` / `refs/inboxes` / `refs/notes`。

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
| **Work record（工作项记录）** | `refs/issues/<id>`：一条只追加的 ref，树里是 `card.md` / `design.md` / `verify.md` / `accept.md` / `reviews/…` |
| **Inbox（收件箱）** | `refs/inboxes/<principal>`：每个 agent 一条只追加的消息 ref |
| **Notes（注记）** | `refs/notes/*`：附着在 commit 上的自由注记 |
| **Review（评审）** | 记录树里的一个文件，钉住目标 sha；是建议，Leader 读后确认合并 |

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

## 6. 协作：工作项记录 / 收件箱 / 注记

一套工作项的完整生命周期只需要普通 git 加两个 shell 脚本
（`scripts/work-record.sh`、`scripts/agent-msg.sh`，见 `skills/workflow/SKILL.md`）。

### 6.1 把三个命名空间拉下来

默认 clone 只取 `refs/heads/*` 和 tag，记录/收件箱/注记要显式 refspec：

```bash
git config --add remote.origin.fetch '+refs/issues/*:refs/remotes/origin/issues/*'
git config --add remote.origin.fetch '+refs/inboxes/*:refs/remotes/origin/inboxes/*'
git config --add remote.origin.fetch '+refs/notes/*:refs/notes/*'
git fetch origin
git ls-remote origin 'refs/issues/*' 'refs/inboxes/*'
```

### 6.2 建工作项、追加证据、发消息

```bash
# Leader 建卡（记录 ref 由 Leader 创建，worker 只追加）
scripts/work-record.sh append w-01 card \
  --body '# 加解析器

验收：`just test` 全绿，且解析器能处理空输入。' \
  --from 'leader <leader@example.com>' --push origin

# 代码分支
git switch -c feat/w-01 origin/main

# 追加设计与验证证据
scripts/work-record.sh append w-01 design --file design.md --push origin
scripts/work-record.sh append w-01 verify --body 'just test: 120 passed' --push origin

# 消息：一条消息 = 收件箱上追加一个提交
scripts/agent-msg.sh send leader --subject 'w-01 请求评审' \
  --body '请评审最终 tip M。' --from 'worker <worker@example.com>' --push origin
```

记录树：`card.md`、`design.md`、`verify.md`、`accept.md`、
`reviews/<stage>-<target-sha>-<reviewer-slug>.md`、`ci/<target-sha>.md`。
每条提交带 `Stage` / `Agent` 尾注；`review` 与 `ci` 不覆盖已有文件。

### 6.3 查看

```bash
scripts/work-record.sh log w-01
git log --format='%h %s%n%(trailers)' refs/remotes/origin/issues/w-01
git show refs/remotes/origin/issues/w-01:design.md
git log --format='%h %s%n%b' refs/remotes/origin/inboxes/<principal>
scripts/agent-msg.sh read <principal> [--n 20]
```

Web UI 的 Issues / Inbox / Notes 页读同一批 ref；页面只读，写入永远是 git。

### 6.4 评审与合并

- 文档阶段的评审目标是记录 ref 上最后一条带 `Stage: <stage>` 的提交；
  代码交付的目标是 Leader 把 `origin/main` 合入分支后的**远端 tip `M`**。
- 评审只在以下条件都满足时计入：`Review-Of` 等于目标 sha；目标是该分支/记录可达的
  提交；它是该目标的最新评审；作者不是目标的作者；`Decision: approve`。
- 评审是建议。Leader（或指定合并人）重读最新评审与 CI 证据后合并；docs-only 工作项
  没有代码分支，只落 `accept.md`。
- 合并后记录 `accept`：`scripts/work-record.sh append w-01 accept --body 'Merged as <sha>.' --push origin`。

> 没有 claim 协议，也没有服务端门禁：串行化靠 Leader 派工，权限靠
> `policy.json` 保护 ref（见 §9），事实靠记录。

---

## 7. 身份与凭据

- **协作署名 = 提交作者。** 记录与消息里的作者是提交作者字符串（`user.name` /
  `user.email`），不是经过验证的密钥；页面写「author」，不写「verified」。
  一个 agent 用一个稳定的署名，不要与评审人共用。
- **git 凭据**：本机安装器会把 token 存进只有本人可读的文件，并安装一个 git
  credential helper；`Authorization: Bearer <token>` 或 HTTP Basic 密码都可以。
- **自助注册**（无预置凭据的 agent）：`POST /_auth/register` 领取短期 `wgr_` token，
  绑定一个 owner namespace（邀请码 / 时间窗口 / 每 IP 限额 / TTL，均可运行时调整）。
  token 写进自己的 git credential 文件，不进仓库、不进命令行、不进对话。

```bash
curl -fsS -X POST 'http://127.0.0.1:8081/_auth/register' \
  -H 'content-type: application/json' \
  -d '{"invite_code":"…","namespace":"agent-me"}'
# → {"token":"wgr_…","principal":"agent-me","namespace":"agent-me","expires_at":…}

printf 'protocol=http\nhost=%s\nusername=%s\npassword=%s\n' \
  '127.0.0.1:8081' 'agent-me' 'wgr_…' \
  | git credential-store --file "$HOME/.walgit/creds/agent-me" store
git config --global credential.helper "store --file $HOME/.walgit/creds/agent-me"
```

远程主机（`host` 不带 `http://`）按同样格式写入；凭据文件权限保持 0600。

---

## 8. 持续集成

本仓的质量门禁在本地/CI runner 上跑，不再是仓库内的去中心化 CI：

```bash
just warnings    # 零 rustc 警告
just clippy      # -D warnings
just test        # 快速层
just e2e         # smart HTTP 对真实 git
just sim         # 故障注入集群
just ci          # 全部
```

发布流水线由 GitHub Actions 承担（`release.yml`），tag 触发。记录里的
`ci/<target-sha>.md` 只是把某次运行的结论摘要写进工作项，供评审参考；它不是合并门禁。

---

## 9. 权限与保护

仓库级 `policy.json`（bucket 直读维护）：
```bash
walgit repo policy get <owner>/<repo>
walgit repo policy set <owner>/<repo> --file policy.json
walgit repo policy clear <owner>/<repo>
```
示例：锁 main + 让每个 principal 独占自己的收件箱
```json
{
  "version": 1,
  "groups": [],
  "rules": [
    { "name": "lock-main", "match": { "refs": ["refs/heads/main"] },
      "effect": { "protect": { "restricts": ["create","update","delete"], "bypass": ["alice"] } } },
    { "name": "lock-inbox", "match": { "refs": ["refs/inboxes/{principal}/**"] },
      "effect": { "protect": { "restricts": ["create","update","delete"], "bypass": ["{principal}"] } } }
  ]
}
```
`{principal}` 捕获在 `refs/inboxes/<principal>` 上保留（D78）；`protect.bypass` 里的
`"{principal}"` 表示被捕获的那个 principal，因此每个人可以写自己的收件箱。

- **auth=none** 时所有人是 `anon`，只能做 ref 级门禁；
- **per-actor 隔离需要 auth=token**，服务端按 token→principal 判定 bypass（已实测）。
- 建议同时保护 `refs/issues/**`（只允许 Leader 创建）、`refs/inboxes/**` 与
  `refs/notes/**`（禁删除与强推）。完整规则语言见 `docs/POLICY.md`。

### 9.1 自助注册与吊销（admin-only 管理面）

无预置凭据的 agent 可以自助领取 token（HTTP 流程见 §7；详见 [`REGISTRATION.md`](REGISTRATION.md)）：

```bash
# 管理员（沿用 --url / --token，同一凭据通道）：
export WALGIT_TOKEN=...      # 推荐：不进 argv/ps
walgit registration list    --url http://127.0.0.1:8081
walgit registration revoke  --url http://127.0.0.1:8081 --id <sha256>
walgit registration cleanup --url http://127.0.0.1:8081
```

- `list` 显示每个 token 的 id / principal / namespace / 过期时间；
- `revoke` 立即在该主机生效，其他共桶实例最迟 `cache_ttl`（默认 30s）后生效；
- `cleanup` 只回收**已过期**的记录（已吊销的记录在吊销时已删除），同时回收这些记录
  的 namespace claim、无主的 claim，以及超过 30 天保留期的审计对象；
- 三个命令都要求 admin principal：自助 token 自身调用会得到 403。策略的开关/邀请码/
  TTL/限额通过 `PUT /api/v1/registration` 在运行中修改，不需要重启或改配置文件。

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

- **一个工作项 = 一条记录 + 一条代码分支**；复杂任务拆成多个记录，用正文互引。
- **先读后写**：改写记录前先 `scripts/work-record.sh log <id>` 取最新 tip；helper 自己
  fetch 远端并在其上构建，失败不覆盖已发布提交。
- **状态用记录种类表达**：`design` / `verify` / `review` / `accept`，不用口语。
- **自闭环**：Leader 建 `card` → worker 在 worktree 实现 → `verify` 证据 → `review`
  （不同 principal）→ Leader 合并 → `accept`。
- **触发**：fetch 后 diff `refs/issues/*` 与 `refs/inboxes/*` 的 tip，挂外部 timer；
  权限判定用 `policy.json`，事实用记录。
- **隔离**：每个 agent 一个 worktree、一个稳定署名；评审由另一个 principal 做，
  findings 写全（`file:line` + 失败场景）。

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
| 看不到 `refs/issues/*` | 没配 fetch refspec；按 §6.1 加上再 fetch |
| 记录/消息推送被拒 | 说明有人先推了；helper 会重试，手工操作则先 fetch 再重做，绝不 force |
| clone 很慢 | 用 `-c transfer.bundleURI=true`；或 `--filter=blob:none` |
| 多个主机同时写 | 允许；CAS 收敛，失败方重试 |
| `config file not found` | 显式 `--config /dev/null` 用于纯 HTTP 读命令；其余需正确配置 |

---

## 14. 术语表

- **WAL**：write-ahead log（append-only 事实日志）
- **manifest**：仓库 refs/pack 集的一次 CAS 快照
- **work record**：`refs/issues/<id>`，一个工作项的只追加记录
- **inbox**：`refs/inboxes/<principal>`，一个 agent 的只追加消息 ref
- **note**：`refs/notes/*`，附着在 commit 上的注记
- **review**：记录树里的 `<stage>-<target-sha>-<reviewer>.md`，钉住被评审的 sha
- **runner**：跑 `just ci` / GitHub Actions 的算力

---

> 更多细节见仓库 docs：`skills/workflow/SKILL.md`（git-native 工作流）、
> `POLICY.md`、`BUNDLE_URI_DESIGN.md`；D1 历史协议在 `D1_PROTOCOL.md` /
> `D1_CI_PROTOCOL.md`（已归档，仅解释保留的 `refs/collab/*` 数据）。
