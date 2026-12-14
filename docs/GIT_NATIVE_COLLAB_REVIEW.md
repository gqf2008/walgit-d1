# 评审汇总：协作层 git 原生化草案

> **Historical review record (2026-12-11).** The board/empty-commit draft it
> reviews was superseded by D74–D78; the adopted protocol is
> `skills/workflow/SKILL.md`. Its C4/C5 corrections are applied to the draft; C7
> (the feedback/terminal-state mismatch) remains.

> 4 位独立评审（Git 机制、实现与清单、智能体流程、迁移与风险）分别审了 `docs/GIT_NATIVE_COLLAB_DESIGN.md`（v0.1，空提交消息流方案），结论 **4/4 Request changes**。本文件是去重后的汇总。
> 证据标记：✅ 作者已抽核；🧪 评审在临时仓库实测；📖 评审读码（未运行）；❔ 未能核实。
> 适用列：**消息流** = 只对空提交消息流方案成立；**文件** = 对 `origin/docs/git-native-collab` 的卡片文件方案成立；**迁移** = 与机制无关，任何迁移计划都要处理。

## 0. 先决问题

| # | 问题 | 证据 | 处置 |
|---|---|---|---|
| 0.1 | **两份草案并存**：另一个会话 12:17 推送 `origin/docs/git-native-collab`（732e297：`docs/COLLAB.md`、`docs/D1_TO_GIT_MIGRATION.md`、`skills/collab/SKILL.md`），并有三个评审 worktree；评审对象是主检出里未提交的 v0.1 | ✅ `git ls-remote`、`git worktree list` | Owner 指定终审对象 |
| 0.2 | **机制选择**：评审组对消息流方案的折叠规则、尾注解析、认领语义共提 20 余条问题，复杂度集中在"由消息折叠出状态"；文件方案把状态放在文件里，没有折叠，但需要检出分支、可能遇到 rebase 冲突 | 综合 | 倾向以文件方案为底稿；消息流方案的实测数据与迁移加固项可并入 |

## 1. Critical

| # | 问题 | 证据 | 适用 | 建议 |
|---|---|---|---|---|
| C1 | 自助注册 token 只能读写 owner 等于其 namespace 的仓，写不了 `gqf2008/walgit`；`namespace_prefix` 默认 `agent-`；本克隆未开 `extensions.worktreeConfig`，`git config --worktree` 报错；`credential-store` 明文与 CHARTER §5 冲突 | ✅ `docs/REGISTRATION.md:44-45,70-77`；📖 `auth.rs:67-90` | 迁移 | board 写权限沿用现有 `origin` 凭据或管理员签发的静态 token；`ME` 只是署名 |
| C2 | 删 `maintenance.collab_fold_*` 会让现有宿主启动失败：配置结构是 `deny_unknown_fields`，示例配置里该键未注释 | ✅ `walgit-config/src/lib.rs:486-489,544-554`；`walgit.example.toml:187` | 迁移 | 保留为带警告的空操作一个版本，或把"改完所有已部署的 `walgit.toml`"设为阶段前置 |
| C3 | 删 `/api/v1/principals` 后自注册过的 namespace 永久被占：`host/principals/<ns>` 是桶键不是 ref，只有该端点能释放 | ✅ `web/v1.rs:223-224`；`registration.rs:807` | 迁移 | 归档并清理 `host/principals/*`（Owner 授权），或保留端点一个版本 |
| C4 | 归档命令产出空归档：`git bundle create f.bundle 'refs/collab/*'` 报 `Refusing to create empty bundle` | 🧪 两位评审各自复现 | 迁移 | 用 `$(git for-each-ref --format='%(refname)' 'refs/collab/**')`；`verify` 要在仓库内；回读要显式 refspec；归档里带上协议文档与 `.walgit/board.toml` |
| C5 | `policy.json` 片段不是合法信封：顶层单条规则会被解析成空 `rules`，校验通过，**静默变成 allow-all** | ✅ `policy.rs:20-31,715-727`（无 `deny_unknown_fields`，`rules` 有默认值） | 消息流、文件 | 给完整信封 `{version, groups, rules}`；验收必须实测一次强推被拒 |
| C6 | 修复分叉的强推路径被自己的策略堵死（无 bypass）；而且分叉可以由普通快进推送产生（合并提交是旧 tip 的后代） | 🧪 | 消息流、文件 | 加 `bypass: ["group:admins"]` 与 `groups`；注意 `check_overlap_bypass` 会让整份策略加载失败 |
| C7 | `feedback` 打不开已封存的卡：脚本把 `done`/`merged` 算终态 | 🧪 | 消息流 | 只有 `closed` 是终态 |
| C8 | 技能漏了推送工作分支：评审与封存指向远端不存在的提交 | 📖 | 消息流、文件 | 补 `git push origin <工作分支>`；`Head` 必须远端可达 |
| C9 | 尾注块不规范时消息静默消失；且 git 与服务端对尾注的判定不同（尾注后接评审发现、裸 URL、`-- ` 签名行时，git 返回空、服务端返回尾注） | 🧪 两位评审；📖 `web/trailers.rs:44-88` | 消息流 | 规范写明；脚本统计"无 Card 的消息"并非零退出；页面与脚本必须同一语义 |
| C10 | "旧 `wg` 仍可用"只对纯 git 写车道成立：验签回落依赖 `/api/v1/principals`，`wg ci log/artifacts` 依赖宿主端点，`wg mcp` 镜像宿主端点，`wg auth register` 的公钥注册会失败 | 📖 `cmd_principal.zig:32-73`、`cmd_ci.zig:374-399`、`cmd_mcp.zig:732,789` | 迁移 | 改写；阶段验收加"另一个项目的仓在全新克隆上前后对比" |

## 2. Important

### 2.1 消息流机制（只适用消息流方案）

| # | 问题 | 证据 |
|---|---|---|
| I1 | 认领会静默换主：先落地者过期后，当初已停手的输家自动成为 owner；`Expires` 是字符串比较，跨时区或格式偏差静默出错，结果取决于读者本机时钟 | 🧪 两位 |
| I2 | 脚本与折叠规则不一致：卡取"第一条带 `Card` 的任意消息"而非 `Kind: issue`；`Stage`/`Parent`/`Head`/`Paths`/`Seal`/`Checklist` 从不折叠；可重复尾注只取第一条；空 `Owner:` 抹掉原值 | 🧪 📖 |
| I3 | 关键信息在只读输出里看不到（为什么 blocked、评审的是哪个 head、验收条目） | 🧪 |
| I4 | `status: done` 不校验前置条件（无 approve 也显示 done） | 🧪 |
| I5 | 历史分叉只警告到 stderr 且退出码 0；管道里 `git log` 失败被 awk 掩盖，可能输出"空看板" | 🧪 |
| I6 | 发消息配方：`ME` 与函数在智能体每次工具调用间丢失（作者会变成机器 git 用户）；push 的 stderr 被丢弃，认证或策略失败与"有人先发"无法区分；`$new` 为空时 push 变成删除 ref；网络抖动会重复发消息 | 🧪 |
| I7 | 没有"上次看到哪"的游标；不存在的卡查询返回空且退出码 0；输出用缩写 sha | 🧪 |
| I8 | 评审独立性只剩可伪造的字符串：折叠只排除 `artifact` 消息作者，不排除分支提交作者（D59）；身份只用 `%an`，同名智能体会被合并 | 🧪 📖 |
| I9 | 多阶段：封存标签指向有歧义、标签推送与消息非原子且无人校验、标签未被策略保护（可删）；下游变基需要强推而技能禁止强推；变基后 `old..new` 不是增量；第一阶段基点未定义；验收条目不可变更（后续 issue 被忽略） | 🧪 📖 |
| I10 | 多阶段把心智负担加回来：6 阶段加封存标签、重封存编号、重新校验编舞是 20 多个新概念 | 评审判断 |

### 2.2 页面

| # | 问题 | 证据 | 适用 |
|---|---|---|---|
| I11 | "服务端零改动"不成立：SPA 深链要在 `web/ui.rs:81-86` 注册新路由，页面路由契约与 `tests/web_ui.rs` 同步改 | 📖 | 消息流、文件 |
| I12 | 浏览器折叠撑不到一年：`n` 上限 200、只有 `skip` 翻页且从当前 tip 计数、SWR 60 秒；10k 消息 50 次请求约 2 秒，50k 消息 250 次请求约 44 秒；追加消息时分页会重复或漏读 | 🧪 📖 `api.rs:3337-3420` | 消息流 |
| I13 | `commits?ref=` 并非只解析分支与 tag：本地有对象时回落到 `rev_parse_commit`，自定义命名空间在部分宿主可解析、部分 404 | 📖 `api.rs:2540-2606` | 消息流、文件 |

### 2.3 策略与权限

| # | 问题 | 证据 | 适用 |
|---|---|---|---|
| I14 | 标签保护有缺口：`refs/tags/**` 的更新一律算 force-push（禁改指向），但删除不在其中；策略文件在 git 之外，修复前要先带外编辑 | 📖 `policy.rs:578` | 消息流、文件 |
| I15 | 删 `{principal}` 捕获对其他仓是静默 fail-open：`refs/collab/inbox/{principal}/**` 退化成字面 glob，规则永不命中；`policy.json` 是桶对象，无法靠提交修复 | 📖 `policy.rs:648-680` | 迁移 |
| I16 | 一级自定义 ref 推不上去：plain git 拒绝 `refs/board`（"funny ref"），`refs/board/main` 可以；walgit 自己的 refname 校验未核实 | 🧪 ❔ | 消息流、文件 |

### 2.4 删除清单与阶段归属

| # | 问题 | 证据 |
|---|---|---|
| I17 | 清单漏项：`web/ui.rs`、`src/cache.rs:357-361`（`host_principals` 缓存删后成死字段，`just warnings` 会红）、`src/ops.rs:52-66`（公开 ops 列表里的 `collab-fold`）、`src/lib.rs:8`、`walgit-wal/src/lib.rs:8`、`walgit-cli/src/repo.rs:342`（`walgit repo refs collab`）、`tests/registration.rs`（用了 `walgit_wal::collab` 与 `ed25519_dalek`）、`tests/api_v1.rs:571`、`.walgit/board.toml(.example)`、`.github/copilot-instructions.md`、`.github/PULL_REQUEST_TEMPLATE.md`、`deploy/tray/README.md`、`deploy/windows/README.md`、`docs/PACKFILE_URI_EVALUATION.md` | 📖 |
| I18 | 阶段表没把 `collab.rs`/`ci.rs` 删除、`ed25519-dalek` 移除、`tests/registration.rs` 修改归到任何阶段；删测试必须同步改 `justfile:103` 的 `SERVER_TESTS`，否则 `suite-guard.sh` 直接 die | 📖 |
| I19 | 阶段 2 删宿主端点后 `wg-e2e` 仍在跑：它把 `collab/board` 的 404 当"旧服务器"跳过，交叉核对静默失效，而该阶段验收没列 `wg-test`/`wg-e2e` | 📖 `scripts/wg-e2e.sh:832-836` |
| I20 | 阶段 3 的"`just ci` 全绿"不覆盖托盘（独立 workspace）、托盘 macOS 测试、deb 与 Inno Setup 打包 | 📖 |
| I21 | 托盘用 `include_str!` 内嵌 `skills/wg/SKILL.md`，删技能与改托盘必须同一提交；托盘没有"移除已安装技能"的路径，按哈希清理是新增代码 | ✅ 📖 `deploy/tray/tray-rs/src/skill.rs:34,104-130` |
| I22 | 数字要更正：`wg/` 14,307 行；`api.rs` collab 140 行/167 处；`v1.rs` 56 行/78 处；`web_api.rs` 85 行/86 处；`release.yml` 56–117 加 macOS 段 184–329；协议文档合计 1,876 行；Web 协作文件 1,829 行；`walgit.standalone.toml` 没有 `collab_fold` 键；本仓 inbox 1,225 条（1,222 verified:true + 3 false）、principal 69 个 | 📖 🧪 |

### 2.5 数据、导入、回滚

| # | 问题 | 证据 |
|---|---|---|
| I23 | 导入配方缺 `artifact`：导入的评审在第一条真实 `artifact` 之后全部失效，已 `done` 的卡悄悄失去签署。丢失项：签名、`ts`、条目顺序、评论、CI 结果、认领状态、已折叠历史、卡与 D1 线程的映射 | 📖 |
| I24 | 回滚描述错：阶段 1 不是可 revert 的合并（board 分支、导入的卡、切换日是宿主与流程状态）；三个不可逆点：切换日、安装包升级、数据删除 | 📖 |
| I25 | 阶段 1 不能与在途发布并行；应拆成 1a（只增不改）与 1b（切换、导入、改章程），1b 以"发布收口"为前置；`DECISIONS.md` 在 main 上最大是 D73，W01–W10 带来 D74–D78，新决定编号要预留 | ✅ 📖 |
| I26 | 阶段 1 验收不可机器判定："切换日后无新条目"是时序断言；"评审数与旧看板一致"不成立（D1 只计已验签的人类 approve，`svc-` 前缀不计）；页面与脚本一致性缺 fixture | 📖 |
| I27 | 阶段 4 的 grep 验收会命中 copilot 指令、PR 模板等；先删协议文档会让归档失去解读依据 | 📖 |

### 2.6 在途发布

| # | 问题 | 证据 |
|---|---|---|
| I28 | 第二个红灯存在（tier3 `metrics_are_admin_only` 第三次红），移出 W-06/W-09 不会消除 | ✅ 卡片条目 |
| I29 | 重新集成会重撞 `docs/DECISIONS.md` 冲突（八个分支都在文件尾追加 D74–D78）；更省事且已验证的做法是在 `integration/w01-w10` 上 `git revert -m 1 12f05ed` 再 `git revert -m 1 eaa1447` | 📖 |
| I30 | 那一轮只签了七张卡（W-01/06/07 没有）；评审钉的是分支 tip，重新集成后集成卡要重新挂产物、重新评审 | 📖 |
| I31 | W-06 不只是协作层：它是安全修复（拒绝组或其他用户可读的密钥、身份、令牌；对已有 0644 密钥的用户是破坏性变更）。移出它等于发布"仍接受全局可读密钥"的 `wg` | 📖 `identity.zig:31-60` |
| I32 | `integration/w01-w10` 与 `feat/w-03/04/05/09` 只存在于本检出；任何方案都要先推团队分支 | 🧪 |

### 2.7 跨团队、镜像、发版

| # | 问题 | 证据 |
|---|---|---|
| I33 | 跨团队影响没有门禁：注册表 69 个名字里有 `mirclientzig-coordinator`、`aerodesk-coord`、`abb-*`、`agent-codex(-win)`、`agent-dsh-win`、`agent-pi`、`agent-release`、`agent-shiyan`、`echo-peer`、`sqb-win(-review)`；阶段 2 是随版本下发的实例级宿主变更 | 📖 |
| I34 | 镜像改变披露面：同步脚本镜像所有 `refs/heads/*` 与 `refs/tags/*`，从不镜像 `refs/collab/*`，并删除 walgit 上已不存在的 GitHub 分支。普通分支会把卡标题、带 file:line 的评审发现、principal 名送进 `gqf2008/walgit-d1`（可见性未知） | 📖 `docs/RELEASE.md:33` |
| I35 | 发版的破坏性清单不全：稳定的资产下载地址、`/usr/local/bin/wg`、三个安装包清单、`/api/v1/principals`、`api-browser/collab/*`、`maintenance.collab_fold_*`、`{principal}` 捕获（也用于 `protect.bypass`）、托盘安装的 `wg` 技能、D1 文档；版本号来自 tag（最新 v0.16.1）；验收要加"现有 `walgit.toml` 与 `policy.json` 在新构建上只告警即可启动" | 📖 |
| I36 | 估算偏乐观：同类迁移 D69/D70/D71 在 11-06、D72 在 11-07，两天左右（并行 worker）；W-01–W-10 约三天；一次全量门禁要数小时且偶发红（tier3 四次里三次）。阶段 2–4 串行，各要全量门禁加打包，涉及约 2.4 万行、三种语言（en、zh-CN、zh-TW，未翻译字符串会失败）、约 20 份文档 | 📖 |

### 2.8 流程文档

| # | 问题 |
|---|---|
| I37 | 要改写的清单：AGENTS.md §1 表（verified approve / merge_rule_eval）、§9 派工模板（`wg collab claim … 退出 2`）；CHARTER §0 参数、§1 Worker（密钥路径 D58/D59/D62、"signed comment"、stand down）、§1 Leader D59、§3 门禁表、§4、§5（改写历史需人类先批，而草案让 Leader 自行强推修复 board）、§9 DoD、§10 文档地图；`CONTRIBUTING.md:14-24` 整节；`.walgit/board.toml` 的列定义没有替代 |

## 3. Minor（合并）

- 脚本与输出：硬编码 `origin`；`last` 只有日期；未知卡查询退出码 0；`board.sh` 实际会写 `FETCH_HEAD` 与 `refs/remotes/origin/board`（"只读"措辞要改）；第 5 次失败后仍 sleep。
- 规范缺口：重复键取第一条；`Checklist` 要求"可机器判定"但全文无判定机制；`Base` 在技能尾注清单里漏掉；技能指向草案作参考（应指向正式文档）；标题取 `index(subject, ": ")` 在 kind 或 card 含 `: ` 时截错。
- 环境：`git config --worktree` 在多 worktree 仓报错；GitHub 远端是 `gqf2008/walgit-d1`；`check-skill-covers-cli.sh` 没有 collab 豁免可删；`e2e.rs` 无 collab 用法。

## 4. 已核实为真

并发行为（后推被拒、重做后线性）、zsh `$var:` 陷阱、`protect` 语义（完整信封时）、`commits` 接口返回 `author`/`subject`/`body`/`trailers`、四个 collab 路由在 `main.tsx:59-62`、`collab.rs` 3,614 / `ci.rs` 1,411 / `collab_fold.rs` 478 / 测试 588 与 320 / `wg-e2e.sh` 910、justfile 111–128/167/224、`walgit.example.toml:187-190`、ci.yml 六处 `setup-zig`、W-06/W-09 与其他 W 分支互不包含、通用 `principal` 认证面与 D1 无关应保留、脚本层面"不需要折叠"（10k 消息：pack 2.66 MiB、log 0.10 秒、脚本 0.28 秒；50k：13.3 MiB、0.61 秒、1.39 秒）。

## 5. 未能核实（需要在真实宿主上实测）

- 向 walgit 推空提交、附注标签、删除 ref、一级自定义 ref 名、拒绝信息文本。
- 桶侧事实：其他仓的 `policy.json`、host 注册表内容、镜像仓库可见性。
- 阶段 2 之后 `wg-e2e` 的实际表现。

## 6. 评审组已知的、另一份草案（文件方案）的缺口

评审对象是消息流方案；以下是读 `docs/COLLAB.md` 与 `D1_TO_GIT_MIGRATION.md` 时确认的问题，未做对抗测试：

1. **钩子落不了地**：walgit 没有 git 钩子机制（`pre-receive`、`post-receive`、`hooks_dir` 全仓零命中 ✅）。它的 Phase 2 要"部署 pre-receive/update 钩子"，Phase 5 验收要"合并钩子拒绝缺评审、CI 失败、强推、过期认领"。要么先在宿主里造一套钩子系统，要么退化成约定。
2. **评审记录可伪造**：`Reviewed-by` 写在合并提交上，由合并者写；没有钩子时"verified review"（签名对象加 `allowed_signers`）无人校验。
3. **检出冲突**：`git switch -c collab-work origin/collab` 在智能体自己的 worktree 里切分支，和正在做的代码工作抢工作区（需要 stash 或专用 worktree）。
4. **认领默认不过期**，清理靠"维护任务或钩子"；没有钩子时崩溃的智能体永久占卡。
5. **迁移计划缺**：配置键启动失败（C2）、host principal 清理（C3）、归档命令（C4）、导入保真（I23）、回滚点（I24）、跨团队门禁（I33）、镜像披露（I34）、发版破坏清单（I35）、时间估算（I36）；W-06 被写成"wg 删除后无关"，与 I31 冲突。
6. `policy.json` 的保护规则需要完整信封与 bypass（C5、C6）。

## 7. 结论

4/4 Request changes。方向成立：一条分支、只追加、只变基、不强推、页面只读、不引入客户端。评审组的主要修正意见：

1. 先定终审对象（0.1），再改稿。
2. 机制倾向文件方案（0.2）；消息流方案的折叠复杂度是问题集中地。
3. 强制手段只能是 `policy.json`（完整信封、实测拒绝）加约定；钩子与合并门禁在当前宿主上不可承诺。
4. 迁移计划的 C2、C3、C4、I17–I21、I23–I27、I31–I36 与机制无关，任何一份都要照改。

## 8. 对方会话对我草案的交叉评审（walgit-39 会话，2026-12-11）

对方读了 `GIT_NATIVE_COLLAB_REVIEW.md` 之后，只提汇总里没有的问题。全部接受，已进入修订清单：

| # | 问题 | 处置 |
|---|---|---|
| M1 | 阶段 2 的验收在阶段 3 之前无法满足：`just ci` 仍跑 `wg-test`/`wg-e2e`，而 `wg-e2e` 把 404 当"旧服务器"静默跳过交叉核对 | 接受。修订为：把 wg 车道的删除或改写移到该门禁之前，或定义明确排除它们且对静默跳过报错的门禁 |
| M2 | 多阶段链缺下游失效规则：上游重封存后，忽略 `feedback` 的下游仍是 `done`，`seal/*` 仍有效 | 接受。补"下游封存只在其上游各阶段最新封存都是祖先时有效，否则自动重开" |
| M3 | 回滚只写"回退代码"，没定义切换后、回滚前产生的 board 消息如何处理 | 接受。加切换水位（最后一条 D1 条目 oid + 第一条 board 提交 sha）与重导入/放弃的显式决定 |
| M4 | 阶段 1 的"切换日后 `refs/collab/inbox/*` 无新条目"靠约定做不到：旧 `wg` 和其他项目仍可推送 | 接受。改为服务端写冻结，或换成可验证的增量导入判据 |
| M5 | "观察期"没有时长、信号与退出条件 | 接受。定义 N 天、零写入、已知消费者全部迁出 |
| M6 | "关闭的卡不迁"会断掉未结项卡到已关闭卡的链接 | 接受。记录 id 到归档的映射，导入时改写或加注 |
| F1 | §9.1 说 W-06/W-09"只改协作层"与评审汇总 I31 自相矛盾（W-06 是安全修复） | 接受。修订那句话 |
| F2 | §4.8"没有 ref 数量问题"忽略了封存标签；每个阶段与重封存都加一条 ref | 接受。补标签保留规则 |
| F3 | board 是普通分支、会被镜像；应在阶段 0 决定披露面，而不是留作导入后的开放问题 | 接受。列为阶段 0 决定项 |

另一条机制层面的更正：本文件 §8（"被否决的备选"）里"卡片是文件没有只追加的天然历史"是错的——线性文件分支的提交历史本身就是只追加的；真实的取舍是"折叠层"对"检出与变基"，不是"有没有历史"。对方的新版 `WORKFLOW_GIT_NATIVE.md`（7c9a7e8）已改成：轻量验证（无签名 ref、无钩子，只用 `policy.json`）、一个工作项一条分支、事件即提交、gate 有效性规则、`sync` 提交处理 main 前进、保留策略。本文件 §6 对对方草案的批评针对 732e297 与 dca28f4；工作流部分以 7c9a7e8 为准（钩子依赖、下游失效、ref 增长、main 移动四条已在其新版本中被吸收）。

**补充（同日，walgit-39 第二次回复）**：工作流文档已更新到 `docs/git-native-workflow@1c429fa`。轻量模式下**只有 Leader/调度器做串行化**，attempt 编号只是记录不是锁；第一快进推送胜出，第二个必须 fetch 后停手（`work/<id>/claim` 或租约文件被列为显式升级项，不在草案内）。阶段顺序与 gate-before-next 只是**约定加视图规则**：§8 现在有明确的"未强制"清单（阶段顺序、attempt 单调、评审独立性、CI-before-gate、claim 独占），仓库保留证据并让违例可见，但不阻止写入；有效 gate 规则由看板标红、Leader 拒绝合并非合规提交。迁移文档 `D1_TO_GIT_MIGRATION` §8 已吸收本文件 §1–§2 的机制无关条目（`{principal}` fail-open、完整 policy 信封、归档命令、SERVER_TESTS 与 suite-guard、破坏性发版清单、托盘 `include_str!` 与哈希清理）。评审组已改指向 1c429fa。
