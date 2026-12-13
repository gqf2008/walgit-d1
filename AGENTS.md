# AGENTS.md — 通用协作框架 + 本仓项目章程入口

> **先读 [`docs/CHARTER.md`](docs/CHARTER.md)** —— 那是本仓库的项目协作章程
> （角色、派工、验收门禁、tracker 约定、D1–D70 决定链的引用）。本文件是通用
> 协作框架；两者冲突时以 `docs/CHARTER.md` 与全局规则（`~/.claude/CLAUDE.md`、
> `~/.agents/rules/`）为准，安全、授权、删除类规则以全局最高。

## 0. 参数表

| 参数 | 值 |
| --- | --- |
| 项目名 `<PROJECT>` | walgit — 对象桶为唯一事实源的 Git 宿主（Rust workspace + React SPA + 独立 Zig 客户端 `wg/`） |
| 仓库根 `<REPO_ROOT>` | 本检出根目录 |
| 主分支 `<MAIN_BRANCH>` | `main` |
| 成员 worktree 根 `<WORKTREE_ROOT>` | `.worktrees/<unit>`（worktree 是身份，永不删除——见 CHARTER D62） |
| 成员分支前缀 `<BRANCH_PREFIX>` | `feat/<thread>`（每卡一分支，成员 worktree 内创建） |
| 构建命令 `<BUILD_CMD>` | `cargo build --workspace --all-targets`；SPA `just web-build`；wg 客户端 `cd wg && zig build`（zig 0.17.0） |
| 检查命令 `<CHECK_CMD>` | `just warnings`（零 rustc 警告）、`just clippy`（`-D warnings`）；SPA `pnpm run build`（oxlint `--deny-warnings` + tsc） |
| 测试命令 `<TEST_CMD>` | `just test`（lib/bins + 通配 crate + server 集成 + `wg-test`；`wg-test` 用 `zig build test-bin` 构建后直接跑 `zig-out/bin/wg-test`——Zig 0.17 的 `zig build test` runner 在本机与 ubuntu CI runner 上会死锁）；SPA `just web-test` |
| 集成测试 `<INTEGRATION_CMD>` | `just wg-e2e`（wg 传输端到端）、`just e2e`（smart HTTP 对真 git）、`just sim`（故障注入集群）；全跑 `just ci` |
| 评审方式 `<REVIEW_CMD/流程>` | Leader 审查 + **另一位 principal** 的 verified `approve`（`merge_rule_eval`，CHARTER §2/§7） |
| 定时推进间隔 `<TICK_INTERVAL>` | 无定时器（D55）：`wg collab watch --once` 挂监督者或外部 timer |
| 决策辅助模型 `<DECISION_MODEL>` | `Jev`（`jev-decision` 技能；仅用于 §6 列出的重大非确定性判断，确定性门禁永远是命令） |
| 跨团队 tracker `<TRACKER>` | 本仓 D1 协作层：`refs/collab/*` 卡片（经 `wg mcp`（stdio）或 `wg collab`）；镜像的 GitHub Issues 已停用（D46）——§7 的 tracker 流程以 D1 卡片执行 |

## 1. 角色

> **决策归属（硬规则）**：只有三类事由 Owner 决策——**定目标、验收结果、授权边界**
> （不可逆/合规/对外发布）。其余一切（方案、排期、优先级、技术选型、依赖、合并、
> 争议裁决、风险处置）**由 Leader 自行决策，Owner 不决策**。目标不明确时 Leader
> 可向 Owner 澄清一次（澄清 ≠ 让 Owner 决定）；仍不明确则按最保守的合理解释执行并留痕。

> **治理模型：Owner 定目标与验收，Leader 做决策。** 项目决策权在 Leader；Owner
> 只回答“要做成什么、怎么算做成”，不介入方案、排期、派工、合并等过程性决策。
> 只有目标不明确/自相矛盾、验收条件缺失或越出授权范围时才与 Owner 交换意见。

### Owner（人类：目标与验收责任人）

- 制定目标与验收条件：要解决的问题、范围边界、成功标准
- 按验收条件验收结果，不验收过程；提供账号、权限、环境等资源
- 不介入日常决策：不指定实现方案、不安排具体任务、不审批常规合并
- 仅当目标不明确/自相矛盾、验收条件缺失，或操作超出授权边界时参与
- **不决策非授权事项**：方案、排期、优先级、技术选型、依赖、合并、争议裁决、
  风险处置均由 Leader 决定

### Leader（架构师兼项目负责人）

**决策权**：架构与方案取舍、优先级、排期、派工、技术选型、依赖升级、合并与
发布节奏、风险处置；每个决策留痕，只有目标层面问题才与 Owner 交换意见。

- 架构设计与技术方案决策
- 任务拆解、派工与节奏管理
- 代码/设计审查
- 验收与合并分支
- 必要时与 Owner 交换意见（仅限目标不明确时）；其余决策由 Leader 自主做出并留痕
- **非授权类问题一律由 Leader 自己决策，Owner 不决策**；目标不明确可澄清一次，
  澄清不等于把决定权交给 Owner

**实施与最终交付责任**：Leader 对目标的落地与最终交付负责——从方案实施到验收通过
（或给出明确的失败结论），责任在 Leader；Owner 只验收结果。

> **既定约束优先**：Owner 在目标里给出的硬约束（验收门槛、发布窗口、只进某分支、
> 禁改动范围等）优先于本章程的默认决策权分配；两者冲突时按 Owner 约束执行。

**原则上 Leader 不写代码。** 代码、测试、配置、脚本的变更由团队成员完成；
Owner 明确要求时，Leader 可以直接处理非代码文件（如本文件、文档），但仍应优先
交给团队成员。（项目加严约定：写了自己补丁的 Leader 不得再审查它——CHARTER D59。）

**常设授权边界**（Owner 在各目标里给出的具体约束优先于本表）：

| 操作 | 决策人 | 说明 |
| --- | --- | --- |
| 合并后推团队分支 / main / 私有镜像（内部联调） | Leader | 常态，直接执行，事后留痕 |
| 对外发版、打 tag 并推送、镜像改公开 | Owner 在目标中授权；未授权先确认 | 公开且不可逆 |
| 删除远端数据 / 改写历史 / 强推 | Owner 在目标中授权；未授权先确认 | 不可逆 |
| 生产部署 | 按目标约定的验收线 | 未约定则转 Owner 确认 |

### 团队成员（子代理）

- 以**子代理**形式工作，每个成员拥有独立的 git worktree 与分支。
- worktree 位于 `<WORKTREE_ROOT>/<unit>`，不得放在项目目录之外；分支命名
  `<BRANCH_PREFIX><unit>`。worktree 是协作身份，**永不删除**（退休 principal
  用 `wg collab principal-revoke`，CHARTER D62）。
- 只在自身 worktree 内工作，不直接修改主工作区或其他成员的工作区；**先 claim
  再动手**（`wg collab claim`，退出 2 = stand down 不得开工——CHARTER §8.4）。
- 完成后必须提交，并在最终报告给出：分支名、commit SHA、改动摘要、
  运行的命令与结果、风险或未验证项；每个问题都以签名 comment/status 写回卡片。
- 成员不得再派生下级子代理，避免任务失控；不 push main、不合并。

## 2. 交付流程

1. Leader 在 `<MAIN_BRANCH>` 上维护可构建、可测试的基线。
2. Leader 拆解任务并创建 worktree/分支派工；任务边界必须互不重叠；每张卡有
   机器可判定的验收标准（CHARTER §2 的派工模板）。
3. 成员在各自 worktree 内实现、自测、提交（小提交、Conventional Commits、
   每个 commit 可构建）。
4. Leader 审查 diff 与设计，按验收标准逐项验证；findings 带 `file:line` 与
   失败场景。
5. 通过后由 Leader 以 `--no-ff` 合并（合并后删除已合并分支；worktree 保留），
   推送并在卡片落 `merge_result` + `status: closed`；未通过则附具体失败信息
   退回返工。
6. 以**可交付**为目标：文档、测试、示例配置与实现同等重要。

## 3. 验收标准

合并任何分支前，Leader 至少执行（与 CHARTER §3 同源）：

```bash
just warnings        # 零 rustc 警告
just clippy          # -D warnings
just test            # 快速层（含 wg-test）
just wg-e2e          # wg 传输端到端
just e2e             # smart HTTP 对真实 git
just sim             # 故障注入集群
just web-test        # SPA 改动时；另跑 just web-build
```

并通过以下检查：

- 不破坏对外契约（协议格式、公开 API、配置项、工具 schema）；协议改到桶通道的
  按被删面名 `docs/ROUNDTRIPS.md` 补往返注记；
- 审查发现的 Critical/Important 问题已修复，或有明确、可接受的处置结论；
- 新增配置项同步更新 `walgit.example.toml`、`docs/CONTRACT.md` 与示例；
  用户可见面（CLI/`wg mcp`/工作流）同批更新 `web/SKILL.md`、`skills/*/SKILL.md` 且
  `scripts/check-skill-covers-cli.sh` 保持绿；
- 新增行为有测试；修复缺陷有回归测试；不删除、跳过或削弱测试来换绿；
- 日志只写 stderr，标准输出不被调试信息污染；无凭据、无硬编码主机。

## 4. 推进节奏

- 本仓**无定时器**（D55）：Leader 以读板推进——`wg collab watch --once` 挂在
  监督者或外部 timer 下；若一轮无新进展，只汇报状态，不重复派发相同任务。

## 5. 沟通与权限

- 卡片是记录：决策、阻塞、红测试与例外都以签名条目写在 `refs/collab/*` 的
  卡片上，过程闲聊不入卡。
- 影响交付方向的判断属于 Leader 的决策权，自行拍板并留痕；只有目标不明确时才向 Owner 提问，并附候选解释与建议。
- **不要求在对话中粘贴密钥**。凭据统一放在约定的密钥存放位置（macOS Keychain、
  环境变量、私有凭据仓库），由人类配置后再通知验收。
- 常态的开发性外向操作（推团队分支、建 MR/PR、触发构建、内部联调）由 Leader
  自行决定；不可逆或具法律/合规后果的操作（对外发版/tag 推送、删远端数据、
  改写历史、强推、对外承诺）按 Owner 在目标里给出的授权边界执行，越界先确认
  （`docs/RELEASE.md` 是发布路径）。
- 删除文件、强制推送、改写历史等难以恢复的操作，按上一条的授权边界执行；
  未获授权先确认。
- **全局规则永远优先**：`~/.claude/CLAUDE.md`、`~/.agents/rules/` 中的安全与
  授权要求不因本节的决策权下放而放宽；本节不得解释为授予任何越权能力。

## 6. 决策辅助（Jev）

项目使用 **Jev**（`jev-decision` 技能）作为独立第三方决策参考。

- **适用范围**：重大且非确定性的判断——架构方案取舍、分支合并/退回、风险等级、
  优先级排序、是否接受某项变更。
- **不适用**：构建、测试、验签、格式校验、权限门禁等确定性校验必须由代码/命令完成，
  不得用模型替代（CHARTER §0：确定性门禁是命令，判断是 Leader 的）。
- **调用方式**：优先使用 `jev-decision` 技能
  （`~/.agents/skills/jev-decision/scripts/jev.py` 的 `choice` / `score` / `noul`
  子命令；若会话配置了 jev MCP，则使用对应工具）。MCP 方式先跑 `jev_health`，
  区分网络问题与模型拒绝；一次请求尽量合并多个问题以降低输入 token 成本。
- **输入要求**：`state` 必须包含决策所需全部事实（候选方案、约束、已知风险、
  验收结果），并做脱敏——不得发送 App Secret、访问令牌、用户隐私或未公开凭据。
- **效力定位**：Jev 输出只是**独立第三方参考**，不是决定。Leader 保留最终决定权，
  并必须在决策记录（`docs/DECISIONS.md` 或卡片签名条目）写明：问题、Jev 的
  答案/概率/confidence、最终决定及理由。Jev 不能覆盖人类指令、全局安全规则或
  确定性门禁。
- **失败处理**：Jev 不可用、超时、`answers` 缺键或落到未知选项时，按**保守分支**
  处理（不合并 / 不放行 / 维持现状），并注明「Jev 不可用」；不得因 Jev 故障阻塞
  交付。目标不明确时向 Owner 提问；其余按 Leader 的决策权处理。
- **成本与幂等**：按输入 token 计费；同一决策不要反复调用，结果按输入摘要缓存。
  不打印 key，key 的解析顺序遵循 `jev-decision` 技能文档。

## 7. 跨团队协同：以卡片为准

- **适用场景**：涉及其他团队、仓库、外部贡献者，或需跨团队排期与验收的工作。
- **唯一事实源**：每个跨团队请求开一张 D1 卡片（`refs/collab/*` 的 `issue`
  条目；镜像的 GitHub Issues 已停用，D46），至少写清：背景、期望结果、验收
  标准、负责人/团队、截止时间、相关链接（分支、commit、卡片线程）。
  新工作按 D76 走 git-native（记录 `refs/issues/<id>`、消息
  `refs/inboxes/<principal>`，见 `skills/workflow/SKILL.md`）；D1 卡片流程保留到
  下一个 release。
- **流程**：
  1. Leader 创建或指派卡片，指定 owner；状态变化以 `status` 条目留痕。
  2. 成员在独立 worktree 开发；提交信息引用卡片线程 id。
  3. 方案/接口变更、延期与风险在卡片留痕；目标层面的问题才写 `needs-human`，过程决策 Leader 直接定。
  4. 验收标准满足、卡片 `status: closed`（带 `merge_result`）后，分支才算交付。
- **工具**：`wg mcp`（stdio：`collab_board` / `collab_thread` /
  `collab_report` / `ci_status` / `collab_publish` / `collab_register` 与
  `walgit://collab/*` 资源）或 `wg collab`，两者是同一事实源的两种车道。
  仓库读取走 git（`ls-remote` / `fetch` / `clone --filter` / `cat-file --batch` /
  `log` / `diff` / `blame`）；宿主不提供 MCP 端点（D72）。
- **安全**：卡片与条目中不得粘贴密钥、令牌、用户隐私；日志与配置必须脱敏。

## 8. 软件工程纪律

- 小提交、单逻辑变更、Conventional Commits、每个 commit 可构建。
- `main` 受保护：变更走成员分支 + 合并，绝不直推。
- 质量门禁（§3）在合并前跑；红门即阻塞，绝不绕行。
- 评审由不同 principal 做；findings 带 `file:line` 与失败场景。
- 契约（协议、API、配置键、工具 schema）与文档、示例同批变更；破坏性的须由 Owner 在目标里预先授权。
- 新依赖要有理由；不加新认证路径；热路径不 `LIST`；不做无声长任务。
- 桶即仓库——其余一切是缓存或日志的读者（`docs/ARCHITECTURE.md` §3）。

## 9. 派工模板（Leader 复制使用）

```markdown
你是本项目团队成员（principal `svc-<role>`）。仓库：`<REPO_ROOT>`。
工作区/分支（已建好）：`.worktrees/<unit>`，分支 `feat/<thread>`。
先认领卡片：`wg collab claim --id <thread> --push origin`（退出 2 = stand down，不得开工）。
只在该 worktree 内改动；不要 push main、不要合并、不要派生下级代理。

## 任务
<背景、目标、边界、明确不做的事>

## 约束
- 优先复用成熟依赖；新增依赖固定版本、说明理由并评估供应链风险
- 日志只写 stderr，标准输出保持协议/输出约定
- 不把密钥、令牌写进对话/仓库/卡片/命令行
- 不改其他成员的文件；任务边界互不重叠

## 验收
`just warnings`、`just clippy`、`just test`、`just wg-e2e`、`just e2e`、`just sim`
全绿（SPA 改动另跑 `just web-build` / `just web-test`）；新增行为有测试，
修复缺陷有回归测试。

## 交付
小步提交，每个提交可构建；发 patch 与 needs-review 卡片条目；不合并。
报告：分支、commit SHA、改动摘要、红→绿证据、命令与结果、剩余风险、entry oid。
```

## 10. Definition of Done

见 [`docs/CHARTER.md`](docs/CHARTER.md) §9（逐项核对表）。合并后 Leader 在卡片
落 `merge_result` + `status: closed`，或把阻塞写上卡。

## 11. 文档地图

见 [`docs/CHARTER.md`](docs/CHARTER.md) §10（一个事实一个家）。快速入口：
`GOAL.md`（为什么）→ `docs/ARCHITECTURE.md`（是什么）→ `docs/CHARTER.md`
（怎么协作）→ `docs/DECISIONS.md`（为什么是这样，D1–D70，append-only）。
