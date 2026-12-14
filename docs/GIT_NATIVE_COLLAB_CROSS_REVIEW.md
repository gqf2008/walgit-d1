# 交叉评审记录：协作层 git 原生化

> **Historical review record (2026-12-11/12).** The `work/<id>` +
> `refs/worklog/*` model and the migration plan below were superseded by
> D74–D78. Do not copy its policy targets: the live refs are
> `refs/issues/**` and `refs/inboxes/**`.

> 对象：另一个会话的草案（`origin/docs/git-native-collab` @ 732e297；`origin/docs/git-native-workflow` 冻结头 `ee0e584`，决策后修订 `c67cccd`，本地未推）。
> 方法：本会话 4 位独立评审（Git 机制、实现可行性、智能体流程、迁移与风险）各自审 `1c429fa`；作者逐条对照 `ee0e584` 与 `c67cccd` 复核，已修或已过时的条目单列在 §4，不再作为待办。
> 反向：对方会话对 `docs/GIT_NATIVE_COLLAB_DESIGN.md` 的交叉评审见 `docs/GIT_NATIVE_COLLAB_REVIEW.md` §8。
> 结论：**方向采纳，尚未可成为规范。** 4 位评审的结论是 1 份 approve with changes（Git 机制）+ 3 份 request changes（实现、流程、迁移）。

## 1. 各评审结论

| 评审 | 对象 | 结论 | 主要理由 |
|---|---|---|---|
| Git 机制 | WORKFLOW @1c429fa | approve with changes | 轻量披露诚实；sync/策略、最终合并、sync 失效语义、证据保留、有效 gate 规则待修 |
| 实现可行性 | WORKFLOW @1c429fa + 迁移 | request changes | sync 与 SHA 尾注冲突、策略表达与 fail-open、共享分支事件并发、迁移阶段与测试耦合、清单不全 |
| 智能体流程 | WORKFLOW @1c429fa | request changes | 启动阶段 gate 不可满足、智能体写权限未定义、没有可用技能、共享分支恢复路径缺失 |
| 迁移与风险 | 迁移 + WORKFLOW @1c429fa | request changes | 跨团队门禁、回滚、试点、估算、集成卡与 W-06/W-09；部分 Critical 已过时（§4） |

## 2. 待修（对 `c67cccd` 复核仍成立）

### 2.1 流程本身

| # | 严重度 | 问题 | 证据 | 建议 |
|---|---|---|---|---|
| A1 | Critical | **流水线无法启动**：§5 规则 2 要求上游各阶段最新 attempt 有有效 gate，而 `intake`/`analysis` 是 bootstrap（无 gate），`requirements` 永远不满足；§3.3 示例还写了 `Input-Gate: <analysis gate>` | WORKFLOW §4/§5、§3.3 | bootstrap 阶段视为"空洞有效"，或给 `analysis` 一个 gate；修示例 |
| A2 | Critical | **智能体写权限未定义**：自注册 token 的作用域是其 namespace（`agent-*`），写不了 `gqf2008/walgit` 的 `work/*`；也没有说每个智能体是否独立 principal | REGISTRATION.md；WORKFLOW | 管理员签发静态 token（`server.auth.tokens`）或写权限组；一 agent 一 principal |
| A3 | Critical | **没有可用技能**：树里只有 `skills/collab/SKILL.md`，其 frontmatter 仍在描述已废弃的协议（智能体按描述选技能）；没有 workflow 技能与 `pipeline.toml` | 树、WORKFLOW §11/§13 | 与本草案同批交付技能与 `pipeline.toml`，并让试点依赖它们 |
| A4 | Important | **共享分支的事件并发**：作者、评审、CI、gate、Leader 都向 `work/<id>` 追加；只允许快进的规则下，被拒的一方要丢弃自己的评审/CI 提交；重复 `(Stage, Attempt)` 在 fetch 后仍可快进追加，看板会取后到者 | WORKFLOW §3.4/§5.1 | 明确非产物事件提交的重放规则，或把重复 `(Stage, Attempt)` 定为看板硬错误 |
| A5 | Important | **同步卫生**：`sync-*` 标签只建在本地、未要求推送；`<old-base>` 未定义；冲突变基缺 `rebase --abort`；示例用 `refs/heads/work/W-01`（新克隆只有 `origin/work/W-01`）；work-id 语法未定义（旧 card-id 允许 `W..1`、`W.lock`、`W@{1}` 等 git 拒绝的名字）；缺本地重放恢复配方；"latest attempt" 未定义；技能里没有 per-agent `user.name/email` | WORKFLOW §6/§9/§3.3 | 逐条补；work-id 用 refname-safe 语法并定义基点 |
| A6 | Important | **页面/看板**：没有聚合看板端点，看板是 O(工作项×提交) 的远端读；需要新的 `ui.rs` 路由、SPA 页与测试；`react-markdown` 默认允许 http(s)、irc(s)、mailto、xmpp；没有 YAML 解析器，而 WORKFLOW 的 `card.md` 没有 frontmatter，"防御式解析 YAML"无法落地 | API 端点、`web/ui.rs`、`web/package.json` | 明确页面数据源（可用现有 per-item 端点）、URL 白名单、去掉 YAML 或定义最小键值格式 |
| A7 | Important | **产物进入 main**：`work/<id>/` 下的需求、设计、QA 文档会随合并永久进入产品树与 GitHub 镜像；需显式决定 | WORKFLOW §3.2 | 保留并接受，或把文档挪到旁路分支 |
| A8 | Important | **作者身份只是声明**：策略只看到传输 principal，看不到提交作者；页面不应给 gate 打"verified" | 实现评审读码 | 文档与页面措辞修正 |

### 2.2 策略与宿主

| # | 严重度 | 问题 | 证据 | 建议 |
|---|---|---|---|---|
| B1 | Critical（宿主缺陷） | `policy.rs` 的 fail-open 路径：`bypass` 里的 `{principal}` 捕获会短路其余项；嵌套/循环 `^group:` 排他解析失败返回 false，纯排他 bypass 变成"匹配所有人"；`@tag` 规格永远不匹配 | 实现评审读码（policy.rs:450-453/457-485/584-590），未复现 | 先修宿主 + 加测试，再依赖策略；这是代码卡，不是文档问题 |
| B2 | Important | 规则集合与删除权限：`work/*` 应为 deny `delete`+`force-push`、允许 create/update；`main` 应 deny update+delete+force-push 并给 Leader bypass；文档仍写"`work/*` 允许删除"与 deny delete 矛盾；`policy.json` 缺失即 allow-all，且是逐仓的，没有宿主默认 | WORKFLOW §7/§8；POLICY.md | 给出完整 JSON 与 bypass 组；说明谁删分支/标签；阶段 0 在全实例安装并实测拒绝 |
| B3 | Important | `host/principals/*` 同时是自注册的 namespace 围栏，不只是 D1 密钥；`refs/walgit/principals/*` 是 wg 客户端本地缓存，文档把它当服务端状态 | registration.rs:807；D1_PROTOCOL §4.4 | 明确是否保留这个围栏，再谈清理 |
| B4 | Important | 配置键保留的细节：`walgit.example.toml` 随包发布且 `collab_fold_refs` 未注释；"保留可读"需要一个版本的弃用窗口，并在同一改动里改示例 | walgit-config/src/lib.rs:488；example:187 | 加弃用告警与启动测试 |

### 2.3 迁移

| # | 严重度 | 问题 | 证据 | 建议 |
|---|---|---|---|---|
| C1 | Important | **删除与测试耦合**：删 `walgit-wal::collab` 会断 `tests/registration.rs`（用 `Entry`/`sign_entry`，在 `SERVER_TESTS`）；删 `tests/collab_fold.rs` 不同步删 `--test collab_fold` 会让 `just test` 红；删 `wg/` 不同步改 `just test`/`just ci`/`suite-guard.sh` 的 grep 会让 CI 红 | justfile:103/167/224；suite-guard.sh:51-54；registration.rs:792-794 | 每个删除拆成"代码+测试+justfile/suite-guard"同一提交 |
| C2 | Important | 清单仍不全：`web/ui.rs`、`main.tsx` 四个路由、`Collab*` 页面、SDK 协作方法、i18n；`cache.rs` 的 `host_principals`、`v1.rs`、`ops.rs`、`lib.rs`、`maintain.rs`；`walgit repo refs collab`；`tests/*`；`walgit.example.toml`；六处 `setup-zig`；release 的 wg 资产；`build-deb.sh` 四二进制、`installer.iss`、`build-dmg.sh`、`build-wg-pkg.sh` | 实现评审读码 | 逐项补 owner 与阶段 |
| C3 | Important | 跨团队门禁：实例注册表 69 个 principal，含 `openmir2-orchestrator`、`mirclientzig-coordinator`、`aerodesk-coord`、`abb-*`、`agent-codex/pi/dsh-win`、`echo-peer`；OpenMir2 自报约 1.1 万条 ref；计划只有"announce" | 注册表；origin/main 合并说明 | 每项目 owner + 书面签收，作为阶段 2/4 的进入条件 |
| C4 | Important | 回滚只有一行：缺 owner、上一版本重部署、策略回退、分支保留、已安装技能清理、失败窗口内提交的对账 | 迁移文档 | 补完整回滚小节 |
| C5 | Important | 试点不足：没有真 refs 副本上的导出、冻结/增量、配置与策略启动、principal 清理、镜像决定、回滚、页面；没有估算与阶段 owner；新决定编号要占 D79 | WORKFLOW §13；DECISIONS | 加真实副本演练，删除以演练通过为前提 |
| C6 | Important | 导出保真：需按 snapshot ∪ tail；保留每种 kind（本仓 1,225 条：431 status、208 comment、154 issue、136 merge_result、136 review、109 patch、51 card_claim）、oid、签名与验签状态、公钥注册表；出清单并按条目数而非 ref 数校验；"导出阶段产物"未定义 | D1_PROTOCOL §9；本仓数据 | 写导入清单格式并与卡 id 映射 |
| C7 | Important | 集成卡需要重新挂产物与独立评审：只有 comment，无 patch/review；`cd8ee18` 时 needs-review、`afe51ad` 被重置为 in-progress；`afe51ad` 有真实的 wg-test 红；Windows CI 卡仍等 GitHub 推送授权 | 卡片线程 | 在最终头重新发 artifact 并评审，再谈发布 |
| C8 | Important | W-06/W-09：W-06 是安全修复（拒绝组/其他用户可读的密钥、身份、令牌；对 0644 旧密钥是破坏性变更），W-09 是 CI 归因；默认"先发当前版本再迁移"；W-06 已推 origin，W-09 与集成分支仅本地 | identity.zig、ci.rs、ls-remote | 保持"先发"或先推团队分支；不要用"只改协作层"描述 W-06 |

## 3. 方向性判断（给 Owner）

- **机制**：一个工作项一条 `work/<id>` 分支、事件即提交、无全局折叠，比空提交消息流简单；文件是产物，历史是审计。采纳。
- **强制级别**：轻量 = 只有 `policy.json` 保护 ref + 约定 + Leader 验收；评审独立性、阶段顺序、gate-before-next 都不可强制。文档已明说。**这是 Owner 要明确接受的取舍**；要服务端强制，需另立钩子+验签项目。
- **心智负担**：机制层是纯 git；约定层仍有约 12 个阶段、15 个尾注、gate 代数与 sync 流程，且依赖两个脚本（`workflow-check.sh`、`merge-work.sh`）。"不用学新东西"在机制层成立，在约定层不完全成立。
- **代价**：`main` 一动，sync 就要重跑全部 gated 阶段并重做全部评审；合并因此串行、`main` 在最终 sync 与 ff-only 合并之间冻结。本仓 `main` 有持续提交，这个成本要写进排期。

## 4. 已修 / 已过时（不要再追）

- 钩子与签名 ref：WORKFLOW 已改为轻量，COLLAB.md 已标"superseded"并计划退役时删除；迁移文档不再依赖钩子。
- sync：整个 gate 链失效、从最早阶段重跑、尾注重建；ff-only 合并；合并串行、main 冻结；checker/merge wrapper 为试点必过项。
- 有效 gate：产物 `Input-Gate` 等于最新有效上游 gate 且是其祖先、评审 `Target` 等于产物、gate 在评审之后。
- 策略：完整信封、命名 bypass principal、缺文件即 allow-all 的警告、`{principal}` 与 bucket key 风险行、归档命令细节、配置键、snapshot ∪ tail、冻结与增量导出、回滚行、W-06/W-09 措辞、D79。
- 迁移评审的部分 Critical（C1/C2/C3/C5）读过时版本，已在 7c9a7e8 之后修复；本记录已剔除。

## 5. 与我方草案的关系

- 我方 `docs/GIT_NATIVE_COLLAB_DESIGN.md`（空提交消息流 + 折叠）在机制上被这份工作分支模型取代：评审对折叠规则提了 20 余条问题，工作分支模型没有折叠。我方保留价值在迁移加固清单（`docs/GIT_NATIVE_COLLAB_REVIEW.md`）与实测数据（附录 B）。
- 建议：以 WORKFLOW `c67cccd` 为唯一约定底稿，先修 A1–A3、B1–B2 与 C1/C3/C4，再进入规范状态；我方草案不再出 v0.2，迁移加固项并入对方的迁移文档。

## 6. 复现与证据

- 所有实验都在临时目录，未改本仓 ref；关键实测：`git merge-tree --write-tree <父1> <父2>` 可重现合并树；`git rebase` 不改写尾注中的 SHA；删除 sync 标签后旧 gate 可被 gc；`git bundle create … 'refs/collab/*'` 为空归档；默认 clone 不取自定义命名空间；walgit 无钩子、无提交/标签验签。
- 读码结论（未复现）：policy.rs 的三条 fail-open；`{principal}` 捕获在 bypass 中的短路。
