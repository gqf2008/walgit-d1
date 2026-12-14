---
name: walgit-instances
description: 配置、注册、启停与排障本机 walgit 实例（~/.walgit/instances.toml；walgit instance / walgit service --instance）。当用户要新增、迁移或启停 walgit 实例、让实例指向某个 S3/rustfs/R2 桶，或托盘里的实例行异常时使用。
---

# walgit 实例（本机服务）

一个**实例**就是本机上的一个 walgit 服务进程：一份 `walgit.toml`、一个监听
地址、一个状态目录（pidfile + server.log）。所有实例一律平等，由
`~/.walgit/instances.toml` 登记，托盘和 `walgit service --instance` 都读它。

注册表只有一套：**host instance**——本机跑的**服务**，登记在
`~/.walgit/instances.toml`，由 `walgit instance` 管理。`wg` 客户端及其
client profile（`client-instances.toml`、`wg instance`）已随 D1 层在 v0.18
移除（D78）；远端认证现在由普通 git 的 credential helper 承担。

## 注册表格式

```toml
[[instance]]
name = "local"                          # [A-Za-z0-9._-]，首字符字母数字，不能是 . / ..
config = "/Users/me/.walgit/local/walgit.toml"   # 绝对路径
state_dir = "/Users/me/.walgit/instances/local"  # 可选；默认 <部署目录>/instances/<name>
port = 8081                             # 可选；与 config 的 listen 对照，漂移即报错
bucket = "teams-acme"                   # 可选标签，只给人看
```

约束（`walgit instance add` 会校验）：config/state_dir 必须绝对；两个实例不得
共用 config、监听地址或 `[cache]` 目录；state_dir 不能是部署目录本身。

## 命令

```bash
walgit instance add <name> --config-file <walgit.toml> [--port N] [--bucket B]
walgit instance list [--format json]     # 托盘读这个；JSON 含 listen/backend/error
walgit instance show <name>
walgit instance remove <name> [--force]  # 运行中需先 stop；--force 跳过检查
walgit instance reset                    # 注册表损坏：挪到 .broken-<ts>，不删除
walgit service --instance <name> start|stop|status|restart
```

`status` 在 macOS/Linux 上未运行会返回非零；Windows 由任务计划程序承载，
`service --instance` 被明确拒绝（多实例需要每实例独立任务，未实现）。

## 让实例指向对象存储

```toml
# <实例配置>/walgit.toml
[store]
backend = "s3"
bucket = "walgit"                 # 物理桶名
# endpoint / region / path-style 按 [store.s3] 的约定写（见 walgit.example.toml）

[server]
listen = "127.0.0.1:8081"
public_url = "http://127.0.0.1:8081"
auto_create_on_push = true

[cache]
dir = "~/.walgit/instances/<name>/cache"   # 每实例独立；共用会互相驱逐裸库
```

凭据**不进 config**：启动实例时读取 `<state_dir>/.r2-credentials`
（KEY=VALUE，第一条生效；`export ` 前缀可容忍），没有/为空才回退部署目录同名
文件。文件权限 0600，别写进仓库或对话。

```bash
# <state_dir>/.r2-credentials，0600
AWS_ACCESS_KEY_ID=...
AWS_SECRET_ACCESS_KEY=...
```

## 自助注册（HTTP，不是本机实例）

客户端要拿 `wgr_` token 时直接走 HTTP，并把 token 交给普通 git 的
credential helper（不再有 `wg` client profile）：

```bash
curl -fsS -X POST "http://127.0.0.1:8081/_auth/register" \
  -H 'content-type: application/json' \
  -d '{"invite_code":"…","namespace":"agent-x"}'
# → {"token":"wgr_…","principal":"agent-x","namespace":"agent-x",…}
printf 'protocol=http\nhost=%s\nusername=%s\npassword=%s\n' \
  '127.0.0.1:8081' 'agent-x' 'wgr_…' \
  | git credential-store --file "$HOME/.walgit/creds/agent-x" store
git config --global credential.helper "store --file $HOME/.walgit/creds/agent-x"
```

服务端需要 `[server.auth.registration]` 开启（见 docs/REGISTRATION.md）。
token 可作 `Authorization: Bearer`，也可作 HTTP Basic 的密码。

## 常见故障

- **端口漂移**：`instance list` 显示 `unavailable`/`declares port` —— 注册表里的
  `port` 与实际 config 的 `listen` 不一致；改注册表或 config 使两者一致。
- **pidfile**：`service --instance <n> stop` 报“not a walgit process”拒绝发信号——
  pidfile 陈旧或对不上；确认没有该实例的服务后删 `<state_dir>/walgit.pid`。
- **注册表损坏**：`instance list` 报解析错误 → `walgit instance reset` 挪走坏文件，
  再重新 `add`。
- **healthz 无响应**：状态行“运行中 · /healthz 无响应”= 进程在但卡住；看
  `<state_dir>/server.log`，必要时 stop/start。
- **迁移旧单实例**：托盘空注册表时提供“导入默认配置为实例…”；等价 CLI 为
  `walgit service stop` → `walgit instance add default --config-file <旧 walgit.toml>`
  → `walgit service --instance default start`。
