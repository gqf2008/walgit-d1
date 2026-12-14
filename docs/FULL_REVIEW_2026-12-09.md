# walgit 全量架构与代码审查（2026-12-09）

> **Historical record — frozen at 2026-12-09, not a live work order.**
> Baseline `main@639f0a4`, 135 commits behind the current tree. Since then
> D74–D78 removed the D1 layer and the `wg` client: §0.2's D1-card checklist
> and commands such as `just wg-e2e` no longer exist, and several W-items cite
> paths that are gone (`wg/`, `crates/walgit-wal/src/{collab,ci}.rs`) or
> modules that were never at the cited location (the code is
> `crates/walgit-store/src/coord.rs` and `crates/walgit-server/src/lfs.rs`).
> Do not update the status table or execute W-items from this file; current
> work uses `skills/workflow/SKILL.md` with `refs/issues/<id>` records. The
> §7.3 workspace snapshot is historical: the `.ignore`, `.trail/` and
> `.gitignore` additions in this working tree are deliberate tooling changes.

> **本文是审查工作单，不是修复补丁。**
> 实现者（Claude Code）按 `W-xx` 逐项开 D1 卡片、认领、在独立 worktree 实现、先红后绿、
> 提交证据；不要在一个提交里混做多个 `W-xx`，也不要把本文当作删除/强推/改历史的授权。

- 审查基线：`main@639f0a4`
- 远端参照：`origin/main@68eec03`（领先 13 个提交；`crates/` 无差异，差异集中在 `wg/` 与 D1 文档）
- 审查方式：6 个专家视角（架构/不变量、存储/WAL/协议、服务端运行时、Git/bundle、安全/鉴权、客户端面）
  + Leader 对测试/CI/文档轴线的直接核查
- 结论：**NO-GO（暂不可用于生产或对外交付）**
- 统计：**10 个 Critical**、若干 Important/Minor
- 说明：首次并行审查遇到 429，解除后全部专家完成；本次未运行全量 `just ci`，结论是代码审查 +
  定向测试结论，不是“全量门禁已绿”

---

## 0. 给实现者的执行说明

### 0.1 开工前必读

1. 根目录 `AGENTS.md`
2. `docs/CHARTER.md`（角色、派工、验收门禁、D59/D62）
3. 与工作项相关的设计文档：
   - 存储/WAL/协议：`docs/ARCHITECTURE.md`、`docs/ROUNDTRIPS.md`、`docs/INTEGRITY.md`
   - 策略/鉴权：`docs/POLICY.md`
   - Bundle：`docs/BUNDLE_URI_DESIGN.md`
   - D1/CI：`docs/D1_PROTOCOL.md`、`docs/D1_CI_PROTOCOL.md`
   - 配置：`walgit.example.toml`、`docs/CONTRACT.md`

### 0.2 每个工作项的完成标准

- [ ] 在 D1 创建/认领一张卡，卡片写明范围、验收标准、禁止事项
- [ ] 在 `.worktrees/<unit>` 的 `feat/<thread>` 分支工作，不 push `main`、不合并
- [ ] **先写失败测试**，确认红；再改实现，确认绿
- [ ] 新增行为有测试；修复缺陷有回归测试
- [ ] 不删除、不跳过、不削弱现有测试来换绿
- [ ] 协议/配置/API/工具 schema 变更同批更新文档与示例
- [ ] 日志只写 stderr；stdout 保持协议/输出约定；无凭据、无硬编码主机
- [ ] 每个 commit 可构建，Conventional Commits
- [ ] 最终报告：分支、commit SHA、红→绿证据、运行命令与结果、剩余风险、卡片 entry oid

### 0.3 全局禁止事项

- 不得以“兼容旧行为”为由保留 fail-open 分支；本仓 pre-1.0，协议桶格式除外，其余直接改形状
- 不得把未知/损坏数据静默降级为“空”或“成功”
- 不得用模型判断替代确定性门禁；门禁是命令
- 不得在卡片、日志、提交信息中出现 token、seed、私钥、上游凭据
- 删除远端数据、强推、改历史：必须另行取得 Owner 明确授权

---

## 1. 结论摘要

架构方向成立：**对象桶作为唯一事实源、WAL + 快照、D1 协作层、全链路内容寻址** 这条主线是对的。
问题集中在实现层，且反复出现同一类缺陷：

1. **Fail-open**：未知 proto kind/version 被跳过、orphan log 被当历史、policy group 解析失败翻转为
   bypass-all、wg rules/board 读取失败回默认、store 错误被当“不存在”、SSE 错误被当成功。
2. **线性化点不完整**：删除没有 tombstone/incarnation fence、条件 GET 丢失 404/304 三态、
   policy 授权真值无 CAS、bundle slot token 与内容 as-of 不一致。
3. **资源上限不完整**：archive 全量缓冲、D1 聚合可达 GiB 级、ref cache 按条数、LFS batch 无上限、
   GCS multipart part 泄漏。
4. **热路径静默等待**：info/refs 额外 bundle-list GET、refs 查询 O(N)/缓存 stampede、
   SSE 只按 pack readiness 判定、CLI/wg 无 HTTP 超时。
5. **跨平台安全边界未闭合**：Windows 私钥无 DACL，且 Windows `wg` 没有测试 verdict。
6. **契约/文档/CI 漂移**：多个配置键未接线、`just ci` 口径不符、skill 守卫用旧二进制、
   SDK SSE 事件名丢失。

---

## 2. 工作项总表

> 状态列由实现者更新：`todo` → `in-progress` → `needs-review` → `closed`。
> 优先级 `P0` 必须在生产/对外交付前完成；`P1` 应在本轮修复；`P2` 可排后续。

| ID | 优先级 | 主题 | 主要位置 | 状态 |
| --- | --- | --- | --- | --- |
| W-01 | P0 | 删除/重建线性化 + 条件 GET 三态 | `wal/registry.rs`、`server/smart.rs`、`wal/coord.rs`、`wal/sync.rs` | todo |
| W-02 | P0 | `freshness_ttl > 0` 破坏 read-after-write | `wal/handle.rs`、`walgit-config` | todo |
| W-03 | P0 | 日志重放/格式解析 fail-closed | `wal/log_reader.rs`、`wal/sync.rs`、`wal/registry.rs`、`wal.proto` | todo |
| W-04 | P0 | `archive` 全量缓冲导致 OOM | `server/web/api.rs`、`walgit-git` | todo |
| W-05 | P0 | CLI 把 SSE 终止错误当成功 | `walgit-cli/src/repo.rs` | todo |
| W-06 | P0 | Windows 私钥无 owner-only DACL | `wg/src/identity.zig` | todo |
| W-07 | P0 | Policy bypass fail-open 授权绕过 | `server/policy.rs` | todo |
| W-08 | P0 | Bundle as-of 内容与 creationToken 不一致 | `walgit-bundle/src/lib.rs`、`ops.rs` | todo |
| W-09 | P0 | CI result 可伪造、未绑定 claim | `wal/ci.rs`、`wal/collab.rs` | todo |
| W-10 | P0 | Setup 向导 DNS rebinding / CSRF 接管 | `server/setup_wizard.rs`、`server/web/v1.rs`、`server/lib.rs` | todo |
| W-11 | P1 | `policy.json` 无 CAS | `server/policy.rs` | todo |
| W-12 | P1 | principal key 优先级实现与文档相反 | `server/web/api.rs`、`docs/D1_PROTOCOL.md` | todo |
| W-13 | P1 | D1 聚合无总字节预算 | `server/web/api.rs`、`wal/collab.rs` | todo |
| W-14 | P1 | 登录回跳开放重定向 | `server/web/login.rs` | todo |
| W-15 | P1 | token 模式默认匿名读 | `walgit-config`、`server/auth.rs` | todo |
| W-16 | P1 | 配置键未接线 / 危险零值 | `server/middleware.rs`、`wal/handle.rs`、`server/maintain.rs`、配置层 | todo |
| W-17 | P1 | LFS batch/ spool 资源与错误语义 | `server/web/lfs.rs` | todo |
| W-18 | P1 | CLI/wg HTTP 无超时 | `walgit-cli/src/repo.rs`、`wg/src/httpc.zig` | todo |
| W-19 | P1 | 其他存储/协议正确性项 | 见 §5.3 | todo |
| W-20 | P2 | CI/测试/文档守卫 | `justfile`、`.github/workflows/ci.yml`、`scripts/*` | todo |

---

## 3. P0 工作项详情

### W-01 删除/重建线性化 + 条件 GET 三态

**代码位置**

- `crates/walgit-wal/src/registry.rs:151`：先删 manifest，再循环删除整个 repo prefix
- `crates/walgit-server/src/smart.rs:1806`：push 可 `open_or_create`
- `crates/walgit-wal/src/coord.rs:135`：条件 GET 的 `NotFound` 与 `NotModified` 折叠为 `Ok(None)`
- `crates/walgit-wal/src/sync.rs:98`：把上述 `Ok(None)` 视为 `Unchanged`

**失败场景**

A 删除仓库：先删 manifest，随后开始清理 prefix。B 在此期间创建/推送同名仓库并收到 ACK。
A 的清理循环继续删除 B 新仓库的对象和日志，B 的已确认写入被静默删除。
跨实例删除还可能因 404/304 不可区分而永不收敛。

**必须实现**

- 删除引入 tombstone + incarnation/generation fence（或等价的单调代际标识）
- 清理只删除属于旧 incarnation 的对象；新 incarnation 的对象不得被误删
- 条件 GET 返回三态：`NotFound` / `NotModified` / `Found`，不能折叠
- `sync` 对三态分别处理；删除状态必须可收敛，且不能把 404 当“没变化”
- open/create 在删除进行中必须失败或等待 fence，不能无条件下成功

**必须新增/调整测试**

- 并发删除 + 重建：删除线程暂停在 manifest 删除后，重建线程推送并 ACK，恢复删除线程，
  断言新仓库对象和 ref 仍在
- 跨实例删除收敛：实例 A 删除、实例 B 同步，断言 B 最终进入删除态
- 条件 GET 三态单测：404、304、200 分别映射到不同分支
- 现有删除测试不得削弱；新增测试必须在修复前红、修复后绿

**验收**

- `cargo test -p walgit-wal -p walgit-server`
- 全量 `just warnings`、`just clippy`、`just test`、`just wg-e2e`、`just e2e`、`just sim`
- `docs/ROUNDTRIPS.md` 若删除/条件 GET 的往返次数变化，必须补注记

**注意**

- 这是数据丢失级问题，不要用“重试”掩盖竞态；必须有线性化点
- 与 W-03 可能同文件，建议同一 principal 顺序做或严格拆分补丁

---

### W-02 `freshness_ttl > 0` 破坏 read-after-write

**代码位置**

- `crates/walgit-wal/src/handle.rs:890`：TTL 内跳过 manifest 条件 GET
- `crates/walgit-config/src/lib.rs:459`：默认 0，但允许非零
- `walgit.example.toml:175`：示例配置

**失败场景**

A push 收到 ACK 后，B 在 TTL 内继续返回旧 refs。用户可见后果是“推送成功但别人看不到”；
自动化会在旧 refs 上继续构建/合并。

**必须实现（二选一，优先 A）**

- A：禁止非零 `freshness_ttl`（配置校验直接拒绝），并删掉/隐藏该配置项
- B：保留 TTL，但写路径必须显式失效或推进本地版本，保证 ACK 后下一请求必见

无论选哪种，都要在文档和示例中写明语义；不能保留“默认 0 所以没事”的隐式契约。

**必须新增/调整测试**

- TTL > 0 时：push ACK 后立即读，断言新 refs 可见
- 跨实例：A 写、B 读，断言 B 不返回旧值
- 配置校验：非法/非零值被拒绝（若选 A）

**验收**

- `cargo test -p walgit-wal -p walgit-config`
- 定向集成测试 + 全量门禁

---

### W-03 日志重放/格式解析 fail-closed

**代码位置**

- `crates/walgit-wal/src/log_reader.rs:50/86`：按文件名扫描 `log/`，未验证 segment 是否被 manifest/checkpoint 引用
- `crates/walgit-wal/src/sync.rs:1143`：丢弃 `decode_entries` 的 `consumed`
- `crates/walgit-wal/src/sync.rs:1167`：只检查最后一条 seq
- `crates/walgit-wal/src/sync.rs:1216`：未知 `EntryKind::Unspecified` 只 warning 后跳过
- `crates/walgit-proto/.../wal.proto:28`：要求拒绝未知 `format_version`
- `crates/walgit-wal/src/registry.rs:98`：直接使用 manifest 的 `format_version`
- `crates/walgit-wal/src/registry.rs:456`：未知 `object_format` 默认当 SHA-1

**失败场景**

- 桶里存在未被 manifest 提交的 in-range orphan segment，重放把它当真实历史
- 中间 segment 被截断，`consumed` 不校验，后续 segment 仍被接受，历史被 short
- 未知 `EntryKind` 被跳过，`applied_seq` 仍推进，之后再也无法补回
- 未知 `format_version` / `object_format` 被当作已知格式解析，可能产生错误对象 id

**必须实现**

- 重放只接受被 manifest/checkpoint 明确引用的 segment；orphan 不进入历史
- 校验 `decode_entries` 的 `consumed`：必须覆盖整个 segment，尾部残缺即失败
- 未知 `EntryKind`、未知 `format_version`、未知 `object_format` 一律 hard fail，并给出可操作错误
- 失败时不得推进 `applied_seq`；错误要能被 `fsck/repair` 或监控看到
- 明确“损坏/未知”与“暂时不可达”的区别：前者 fail-closed，后者可重试但不得静默跳过

**必须新增/调整测试**

- orphan segment：在 manifest 之外写一个合法 segment，断言不可见
- 截断 segment：中间 segment 截断，断言重放失败且 `applied_seq` 不前进
- 未知 EntryKind：断言失败而不是 warning 跳过
- 未知 format_version/object_format：断言拒绝，不默认 SHA-1
- 修复后现有重放测试全绿

**验收**

- `cargo test -p walgit-wal`（含 integration）
- `just sim`（故障注入）
- `docs/INTEGRITY.md` / `docs/ROUNDTRIPS.md` 如有语义变化同步更新

---

### W-04 `archive` 全量缓冲导致 OOM

**代码位置**

- `crates/walgit-server/src/web/api.rs:1141`
- `crates/walgit-git/src/lib.rs:2190`：`cmd.output().await`

**失败场景**

对一个 20 GiB 仓库发起普通 `archive` 请求，子进程 stdout 全部落入内存，小实例 OOM。

**必须实现**

- stdout 流式写入 HTTP 响应（带背压），不要 `output()`
- 设置合理的输出上限/超时；超限返回明确错误，不返回半截压缩包冒充成功
- 客户端断开时终止子进程，避免僵尸/孤儿
- stderr 只用于诊断，不污染响应体

**必须新增/调整测试**

- 大输出流式测试：用受控大文件/大 pack，断言服务端内存不随输出线性增长（至少用有界缓冲断言）
- 客户端断开：断言子进程被终止
- 子进程失败：断言非 2xx 且错误可见

**验收**

- `cargo test -p walgit-server -p walgit-git`
- 手动/集成：对大仓库执行 archive，观察 RSS 与响应完整性

---

### W-05 CLI 把 SSE 终止错误当成功

**代码位置**

- `crates/walgit-cli/src/repo.rs:270/288`：`drain_sse` 只检查 `data.kind`
- 服务端终止包是 `event: error` + 无 `kind` 的 data

**失败场景**

`compact` / `fsck` / `repair` 失败时 CLI 退出码 0，错误 JSON 可能出现在 stdout；脚本误判成功。

**必须实现**

- 解析 SSE 的 `event` 字段，不只看 data
- `error` 终止包映射为非零退出码
- EOF 前未见 `done`/`error` 视为协议错误
- stdout 只保留协议数据；诊断写 stderr
- 统一 CLI 的错误码约定，并在 `web/SKILL.md`/CLI 文档中写清

**必须新增/调整测试**

- `event: error` + 无 kind：断言非零退出、错误在 stderr
- 正常 `done`：断言 0 退出
- 提前 EOF：断言非零退出
- 服务端返回错误 JSON：不得出现在 stdout

**验收**

- `cargo test -p walgit-cli`
- 若有 CLI e2e，补一条失败任务用例

---

### W-06 Windows 私钥无 owner-only DACL

**代码位置**

- `wg/src/identity.zig:140`：传 `0600`
- `make_private_dir` 在 Windows 直接返回；Zig POSIX permissions 不生成 DACL

**失败场景**

共享目录或宽松父目录 ACL 下，Ed25519 seed/token 可被其他本地用户读取。

**必须实现**

- Windows 上显式设置 DACL：仅当前用户（及必要的 SYSTEM/Administrators）可读
- 创建目录和文件时都收紧；不能只靠父目录
- 启动/加载密钥时校验权限；不满足则拒绝使用并给出修复命令
- 非 Windows 保持 0600/0700，不回归

**必须新增/调整测试**

- Windows 条件测试：创建密钥后检查 ACL（至少验证非当前用户无读权限）
- 权限过宽时加载失败
- 修复后 `zig build test` 在 Windows CI 真实执行（见 W-20）

**验收**

- Windows `zig build test`
- Linux/macOS `zig build test` 不回归
- `docs/WINDOWS.md` 更新密钥存放与 ACL 说明

---

### W-07 Policy bypass fail-open 授权绕过

**代码位置**

- `crates/walgit-server/src/policy.rs:438-474`：`principal_matches` / `actor_list_matches`
- `crates/walgit-server/src/policy.rs:584-589`：`{principal}` 快捷 bypass

**失败场景 A：嵌套 group 缺失/成环**

配置 `bypass = ["^group:outer"]`；`outer` 的成员是 `group:missing` 或成环。
`principal_matches("group:outer")` 返回 false，`exc=false`；纯排除列表因 `!any_inc` 变成
“匹配所有人”，保护规则对所有人生效被跳过。

**失败场景 B：`{principal}` 短路**

配置 `bypass = ["{principal}", "^alice"]`。alice 的 ref 命中 `{principal}` 捕获后直接
`continue`，同列表的 `^alice` 排除被忽略。

**必须实现**

- 排除语义必须 fail-closed：
  - 顶层缺失 group 当前已“排除所有人”，保留
  - 嵌套缺失/环形 group 也必须导致排除命中（不能退化为“不排除”）
  - 循环检测要区分“这个分支成环”和“整个列表失败”，并选择保守结果
- `{principal}` 展开必须与同列表其他项求交；不得短路跳过 exclusion
- 增加 policy 解析/求值的结构化错误，便于管理员发现坏配置

**必须新增/调整测试**

- `bypass = ["^group:outer"]`，outer 嵌套 missing：断言保护仍然生效（拒绝）
- outer 嵌套 cycle：同上
- `bypass = ["{principal}", "^alice"]`：断言 alice 仍被拒绝
- 正常 `{principal}` 无 exclusion：断言仍可 bypass
- 现有 policy 测试全绿

**验收**

- `cargo test -p walgit-server --lib policy`
- 全量 policy 相关集成测试
- `docs/POLICY.md` 写明缺失/循环 group 的 fail-closed 语义

---

### W-08 Bundle as-of 内容与 creationToken 不一致

**代码位置**

- `crates/walgit-bundle/src/lib.rs:674-685`：取 as-of-slot refs
- `crates/walgit-bundle/src/ops.rs:203-217`：stock-git 路径重新 `git rev-parse` live ref

**失败场景**

周二 slot 的 bundle 使用周四的 `main` 内容，但 creationToken 仍是周二；破坏 D22 的
“按时间点切”语义和增量链。下游按 token 做增量恢复会得到错误结果。

**必须实现**

- stock-git 路径必须使用传入的 as-of `tips`（name+oid），不得按 ref 名回读 live 状态
- 写入 bundle header 的 oid 与 `pack-objects --revs` 使用的 oid 必须一致
- gix 路径保持现有正确行为；两条引擎路径共用同一组 as-of tips
- 如果 ref 在本地不存在但 tips 有 oid，仍应能通过 oid 打包（必要时临时 ref 或直接 rev 输入）
- 任何无法解析的 as-of tip 必须报错，不得静默跳过

**必须新增/调整测试**

- 构造 slot T1 的 refs，随后把 live ref 推进到 T2；回填 T1，断言 bundle 内容是 T1
- stock-git 与 gix 两条引擎产出的 header/tips 一致
- 增量链：T1 base + T2 incremental，断言恢复后 refs 正确
- 修复前测试必须红（当前 stock-git 会取到 live 内容）

**验收**

- `cargo test -p walgit-bundle -p walgit-git`
- 定向 bundle e2e/恢复测试
- `docs/BUNDLE_URI_DESIGN.md` 如有行为澄清同步更新

---

### W-09 CI result 可伪造、未绑定 claim

**代码位置**

- `crates/walgit-wal/src/ci.rs:288`：`parse_result` 的 `actor` 来自结果条目自身
- `crates/walgit-wal/src/ci.rs:426-437`：`attempt_view` 只比较 `r.claim == winner.oid`
- `crates/walgit-wal/src/collab.rs:58`：`is_verified` 只证明“本人签名 + 本人 inbox”，
  不证明“本人有权回答该 claim”

**失败场景**

任意 verified principal 在自己 inbox 发布 `ci_result`，把 `claim` 指向别人的 claim oid，
即可把自己的 conclusion 计入该 run；若合并门禁消费该结果，等于绕过质量门禁。

**必须实现**

- result 必须绑定 claim 的 `(actor, task, repo_ref, commit, attempt)`
- 只接受 claim winner 本人的 result（或协议明确授权的 runner 身份）
- 不匹配的 result 计入 `unverified`，不得进入 `effective`
- `error` result 的 void 逻辑同样要校验归属，不能让他人 void 别人的 claim
- 明确 claim 过期后的 result 语义（是否接受、如何计入 unverified）
- 在 `docs/D1_CI_PROTOCOL.md` 写明绑定规则与拒绝行为

**必须新增/调整测试**

- 伪造者发布 result 指向他人 claim：断言不计入 effective、计入 unverified
- 正确 actor 的 result：断言计入
- task/ref/commit/attempt 任一不匹配：断言拒绝
- 伪造 error result 试图 void 他人 claim：断言无效
- 现有 CI 测试全绿

**验收**

- `cargo test -p walgit-wal ci`
- `just wg-e2e` / CI 相关集成测试
- 若 merge gate 消费 CI，补一条“伪造 result 不能放行合并”的端到端测试

---

### W-10 Setup 向导 DNS rebinding / CSRF 接管

**代码位置**

- `crates/walgit-server/src/setup_wizard.rs:34`：setup router
- `crates/walgit-server/src/setup_wizard.rs:421`：`save` 写配置并触发重启
- `crates/walgit-server/src/web/v1.rs:510`：same-origin 判断为 `Origin host == Host`
- `crates/walgit-server/src/lib.rs:596`：setup 态要求 loopback 监听，但没有 Host allowlist

**失败场景**

攻击者域名解析到 `127.0.0.1`，浏览器访问 `http://evil.example:<port>/setup`。
请求的 `Host` 和 `Origin` 都是 `evil.example`，same-origin 通过；随后可配置攻击者控制的
S3/GCS 和首个 admin token。未配置实例被远程接管。

**必须实现**

- setup 路由只接受明确的 loopback Host：`localhost`、`127.0.0.1`、`[::1]`（含端口规范化）
- 非 loopback Host 一律 403/404，不进入 `test`/`save`
- 加 CSRF token 或一次性 setup secret：由 setup 页面获取、`save` 校验
- same-origin 判断不能只信 Host；至少同时校验 Host allowlist + Origin + CSRF
- `save` 成功后确保 setup secret 失效；失败不泄漏敏感配置
- 考虑要求本地终端确认（可选加固，不作为唯一防线）

**必须新增/调整测试**

- `Host: evil.example` + `Origin: http://evil.example` 的 `POST /api/v1/setup/save`：断言拒绝
- `Host: 127.0.0.1:port` + 正确 CSRF：断言允许（在测试环境）
- 缺失/错误 CSRF：断言拒绝
- `Host: localhost`、`[::1]` 的边界测试
- 配置写失败/重启失败：断言错误可见且不产生半配置

**验收**

- `cargo test -p walgit-server`
- 手动/集成：setup 页面正常流程不被破坏
- `docs/REGISTRATION.md` / 安装文档更新安全说明

---

## 4. P1 工作项

### W-11 `policy.json` 无 CAS

- 位置：`crates/walgit-server/src/policy.rs:728`（`PutMode::Overwrite`）、`:779`（`http_put` 无 `If-Match`/version）
- 问题：两个管理员并发保存，后写静默覆盖先写，可能丢失保护规则
- 要求：读取时带回 version/ETag；写入必须 `If-Match`；冲突返回 409，客户端重读后重试
- 测试：并发两个 writer，断言一个成功、一个 409；最终策略不丢规则
- 文档：`docs/POLICY.md` 写明并发语义

### W-12 principal key 优先级实现与文档相反

- 位置：
  - `crates/walgit-server/src/web/api.rs:1688`：单 key 查询先 host 后 repo
  - `crates/walgit-server/src/web/api.rs:1945`：聚合先 repo 后 host
  - `docs/D1_PROTOCOL.md:166`：repo-local 永远覆盖 host
- 问题：同一 principal 在两处得到不同验签结果；repo-local 轮换 key 可能被 host 旧 key 覆盖
- 要求：统一为 repo-local 优先，host 只填空缺；单 key 与聚合共用同一合并函数
- 测试：repo-local 与 host 同时存在不同 key，断言两路径都选 repo-local；repo 缺失时回落 host
- 文档：确认 `D1_PROTOCOL.md` 与代码一致

### W-13 D1 聚合无总字节预算

- 位置：`crates/walgit-server/src/web/api.rs:1369`（20,000 条）、`:1382/1864`（全量 `HashMap<String, Vec<u8>>`）、
  `crates/walgit-wal/src/collab.rs:230`（单条 256 KiB）
- 问题：理论上可缓冲约 5 GiB，单请求可打爆实例
- 要求：总字节预算 + 提前失败/截断标记；按流式或分页处理；预算可配置且有安全默认
- 测试：构造大量大条目，断言在预算处返回明确错误/截断，不 OOM
- 文档：`docs/D1_PROTOCOL.md` / API 文档写明上限与错误码

### W-14 登录回跳开放重定向

- 位置：`crates/walgit-server/src/web/login.rs:148`（`safe_next` 只拒绝 `//`）
- 问题：`/%5Cevil.example` → `/\evil.example`，浏览器可能归一化为外部域名；控制字符可触发 `Redirect::to` panic/500
- 要求：解析并校验相对路径；拒绝反斜杠、控制字符、scheme-relative、绝对 URL；只允许站内 path
- 测试：开放重定向 payload 表驱动；合法 `/repos/x` 保留；控制字符返回 400 而非 panic
- 文档：登录/安全文档补充

### W-15 token 模式默认匿名读

- 位置：`crates/walgit-config/src/lib.rs:1178`（默认 `anonymous_read = true`）、`crates/walgit-server/src/auth.rs:878`
- 问题：token 模式默认允许匿名读，可能与私有仓库部署预期不符
- 要求：确认产品意图；若默认私有，改为 `false` 并更新示例/迁移说明；若保留，必须在启动日志和文档中高亮
- 测试：token 模式匿名读默认行为的配置测试 + 请求测试

### W-16 配置键未接线 / 危险零值

- 位置/问题：
  - `request_timeout`、`max_concurrent_requests`、`http2` 无运行时消费者
  - `max_concurrent_per_repo = 0` 使 `crates/walgit-server/src/middleware.rs:174` 永久等待
  - `cache.mode=budget + max_bytes=0` 绕过 `crates/walgit-wal/src/handle.rs:1027` 的 OOM 防线
  - `maintenance.interval=0s` 形成连续 pass/忙循环
- 要求：每个键要么接线，要么删除；零值必须显式校验并拒绝（除非语义明确安全）
- 测试：配置校验表驱动；运行时行为测试；0 值不导致永久等待/忙循环
- 文档：`walgit.example.toml`、`docs/CONTRACT.md` 同步

### W-17 LFS batch / spool 资源与错误语义

- 位置：`crates/walgit-server/src/web/lfs.rs:121`（串行 `store.exists`）、`:122`（`unwrap_or(false)`）、
  `:440-481`（系统 `/tmp` spool 无容量/并发准入）
- 问题：对象数量无上限、存储错误被当“不存在”、临时盘可被写满
- 要求：批量/并发查询，设置对象数与总字节上限；store 错误区分“不存在”和“暂时失败”；
  spool 使用受控目录 + 容量/并发配额
- 测试：store 错误注入断言不返回“不存在”；超限请求返回明确错误；临时目录写入失败可恢复
- 文档：`docs/LFS.md`

### W-18 CLI/wg HTTP 无超时

- 位置：`crates/walgit-cli/src/repo.rs:224`、`wg/src/httpc.zig:44`
- 问题：网络半开时可能永久挂起
- 要求：连接超时 + 空闲/总超时；可配置但必须有安全默认；错误可诊断
- 测试：本地 mock server 不响应，断言在限定时间返回错误
- 文档：CLI/wg 使用说明

### W-19 其他存储/协议正确性项

以下每项可作为独立小卡，按影响排序：

| 子项 | 位置 | 要求 |
| --- | --- | --- |
| receive-pack atomic 不一致 | `server/policy.rs:545-552`、`wal/publish.rs:894-906` | atomic 与非 atomic 的 per-ref 状态必须一致；补失败回执测试 |
| refname 校验不完整 | `walgit-git/src/lib.rs:110-124` | 拒绝 component 以 `.` 开头、以 `.lock` 结尾等非法 ref |
| gix `wait-for-done` 未实现 | `server/smart.rs:711-723`、`upload_gix.rs:134-146` | 实现或明确拒绝，不能广告支持后静默忽略 |
| gix shallow/filter 广告不符 | `upload_gix.rs:150/726/4127` | 要么实现，要么不广告；补能力协商测试，防止绕过 D17 |
| bundle 缺失/损坏不自动重建 | `bundle/slots.rs:353-385`、`bundle/lib.rs:653-656` | 检测到缺失/损坏时标记并重建，不能永久返回坏 bundle |
| compose full 忽略 refs | `bundle/ops.rs:1013-1034/51-59` | 尊重 `main_only`/strategy refs；glob 至少支持文档承诺的形式 |
| v0 advertisement HEAD 顺序 | `walgit-git/src/lib.rs:2140-2181`、`server/smart.rs:1077` | HEAD 放第一；remote-base v0 不应被误拒 |
| compaction lease 无 heartbeat | `bundle/ops.rs:1907-2015` | 长任务续租；过期后不得并发接管 |
| publish 可重试错误包装成 Corrupt | `wal/publish.rs:1354/1363` | 区分 retryable 与 corrupt；客户端可重试 |
| GCS multipart part 泄漏 | `server/util.rs:245-265` | 失败/取消时清理已上传 part |
| S3 Update(Version) 丢 incarnation | `store/s3.rs:20`、`store/lib.rs:137` | 条件更新同时校验 incarnation，不能只用裸 ETag |
| ref cache 按条数限额 | `wal/cache.rs:68/221/306/369` | 改为字节预算 + 条数上限 |
| OIDC 未知 kid 放大/刷新 401 | `server/auth.rs:302/306/413/330` | 未知 kid 不触发无界刷新；错误分类明确 |
| OIDC state 未绑定浏览器 | `server/web/login.rs:264/333/339` | state 绑定浏览器会话/nonce |
| static token 可 mint 长期 wgt_ | `server/web/login.rs:575/598`、`server/auth.rs:705` | 限制 token 交换的 TTL/用途，或禁止 static token mint |
| upstream URL 凭据泄漏 | `server/settings.rs:76/364`、`walgit-config/src/lib.rs:1002`、`lfs_upstream.rs:89` | 日志/响应脱敏，凭据只从密钥存储读取 |
| accel-redirect 信任任意 loopback | `server/static_object.rs:249/274` | 校验来源，不能仅凭 loopback |
| `json_bytes` 序列化失败变空 body | `server/web/api.rs:487` | 序列化失败返回 5xx，不能 `unwrap_or_default()` |
| SDK `ops.run` 丢 SSE event | `web/sdk/repos.ts:1217` | 把 `ev.event` 传给调用方；error/done 分支可命中 |
| JS canonical UTF-16 排序 | `web/sdk/repos.ts:540` | 与 Rust/Zig 统一为 UTF-8 字节序；或协议拒绝非 ASCII key |
| wg rules/board fail-open | `wg/src/collabreader.zig:289` | `ref_exists` 错误必须 fail-closed，不能回退空规则/默认 board |
| wg `--help` 不可用 | `wg/src/main.zig:50`、`web/SKILL.md:388` | 实现 help 或移除文档承诺 |

---

## 5. P2：CI / 测试 / 文档

### W-20 CI/测试/文档守卫

1. **`just ci` 不等于章程所称全量**
   - `justfile:219` 只跑 warnings、release filter、clippy、test、wg-e2e、e2e、sim
   - 不含 `web-build` / `web-test` / `suite-guard.sh` / `check-skill-covers-cli.sh`
   - 要求：要么把 `just ci` 扩成全量，要么在章程中明确“CI 分两段”
2. **Windows `wg` 只编译不测试**
   - `.github/workflows/ci.yml:376` Windows job 仅打包编译；`wg-test`/`wg-e2e` 只在 Ubuntu
   - 要求：Windows 增加 `zig build test` 与至少一条 wg e2e；否则在 WINDOWS.md 明确未覆盖
3. **skill 覆盖守卫信任旧二进制**
   - `scripts/check-skill-covers-cli.sh:8` 默认 `target/debug/walgit`
   - 要求：守卫先构建当前源码或使用 `cargo run`；缺失命令必须红
4. **`suite-guard.sh`**
   - 现有 31 个 integration suite files 都有 execution lanes，保持绿
5. **文档同步**
   - 所有新增/修改配置键：`walgit.example.toml` + `docs/CONTRACT.md`
   - CLI/wg MCP/工作流：`web/SKILL.md`、`skills/*/SKILL.md`
   - 协议/桶通道：`docs/ROUNDTRIPS.md`
   - D1/CI：`docs/D1_PROTOCOL.md`、`docs/D1_CI_PROTOCOL.md`

---

## 6. 建议派工批次（避免文件冲突）

| 批次 | 工作项 | 说明 |
| --- | --- | --- |
| A：存储线性化 | W-01、W-02、W-03 | 同属 WAL/handle/registry/sync，建议同一 principal 顺序做 |
| B：安全边界 | W-06、W-07、W-09、W-10 | 文件基本不重叠，可并行；W-07/W-11 同文件需顺序 |
| C：运行时 | W-04、W-05 | server web 与 CLI，互不重叠 |
| D：Bundle | W-08、W-19 中 bundle 子项 | 同属 bundle，建议顺序 |
| E：P1 资源/客户端 | W-13、W-17、W-18、SDK/wg 子项 | 可并行 |
| F：CI/文档 | W-20 | 最后做，吸收前面所有契约变化 |

**合并顺序建议**：A → B → C → D → E → F。每个批次完成后跑该批次定向测试；
合并到 `main` 前按 CHARTER 跑全量门禁。

---

## 7. 已验证 / 未验证边界

### 7.1 已运行并通过（定向）

- `just web-test`：54 passed
- `pnpm -C web run build`：通过
- `zig build`：通过；Windows cross-build 通过
- `zig build test`：75/75（一次瞬态红后稳定）
- `cargo test -p walgit-server --lib`：160 passed，3 ignored
- `cargo test -p walgit-config`：27 passed
- 存储/WAL 相关既有测试：188 passed
- `cargo test -p walgit-git -p walgit-bundle --no-fail-fast`：110 passed，4 ignored
- `cargo build -p walgit-server`：通过
- `bash scripts/suite-guard.sh`：绿

### 7.2 未运行

`just warnings`、`just clippy`、`just test`、`just e2e`、`just sim`、`just ci`、全量 S3/GCS 契约。
原因包括共享 Cargo build lock 竞争和审查时间预算。实现者不得把本文当作“门禁已绿”的证据；
每个工作项最终仍须按 CHARTER 跑门禁。

### 7.3 工作区状态

审查期间未修改文件、未提交、未 push。工作区原有：

- `M .gitignore`
- `?? .ignore`
- `?? .trail/`

实现者不得顺手提交这些无关变更。

---

## 8. 参考：审查发现的证据索引

| 主题 | 关键文件 |
| --- | --- |
| 删除/条件 GET | `crates/walgit-wal/src/registry.rs`、`coord.rs`、`sync.rs`；`crates/walgit-server/src/smart.rs` |
| TTL | `crates/walgit-wal/src/handle.rs`、`crates/walgit-config/src/lib.rs` |
| 重放 | `crates/walgit-wal/src/log_reader.rs`、`sync.rs`、`registry.rs`、`crates/walgit-proto/.../wal.proto` |
| Archive | `crates/walgit-server/src/web/api.rs`、`crates/walgit-git/src/lib.rs` |
| CLI SSE | `crates/walgit-cli/src/repo.rs` |
| Windows key | `wg/src/identity.zig` |
| Policy | `crates/walgit-server/src/policy.rs`、`docs/POLICY.md` |
| Bundle | `crates/walgit-bundle/src/lib.rs`、`ops.rs`、`slots.rs` |
| CI | `crates/walgit-wal/src/ci.rs`、`collab.rs`、`docs/D1_CI_PROTOCOL.md` |
| Setup | `crates/walgit-server/src/setup_wizard.rs`、`web/v1.rs`、`lib.rs` |
| D1 | `crates/walgit-server/src/web/api.rs`、`crates/walgit-wal/src/collab.rs` |
| LFS | `crates/walgit-server/src/web/lfs.rs`、`lfs_upstream.rs` |
| SDK/SPA | `web/sdk/repos.ts`、`web/src/*` |
| wg | `wg/src/identity.zig`、`httpc.zig`、`collabreader.zig`、`main.zig` |
| CI/文档 | `justfile`、`.github/workflows/ci.yml`、`scripts/check-skill-covers-cli.sh` |

---

## 9. 最终判断

**架构可以继续演进，但当前实现不具备生产交付条件。**

最重要的不是逐个修掉表面症状，而是先闭合三条主链路：

1. **删除/重建/同步的线性化**（W-01、W-02、W-03）
2. **授权与身份的可信边界**（W-06、W-07、W-09、W-10、W-11、W-12）
3. **资源上限与失败语义**（W-04、W-13、W-17、W-18）

这三条主链路闭合后，再处理 bundle/协议细节和客户端面，最后用 W-20 把 CI/文档守卫补齐。
