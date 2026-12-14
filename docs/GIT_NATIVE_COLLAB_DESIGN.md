# 协作层 git 原生化：设计草案与迁移计划

> **SUPERSEDED — historical draft (v0.1, 2026-12-11); do not implement.**
> The empty-commit `board` model and `work/<id>` staged items below were not
> adopted. D74–D78 replaced D1 with `skills/workflow/SKILL.md` (code on
> `feat/<id>`, records on `refs/issues/<id>`, messages on
> `refs/inboxes/<principal>`); D75 declined the D1 export and D78 keeps
> `refs/collab/*` undeleted, so §9–§11 must not be executed. The §4.1 policy
> snippet and §11 archive command are corrected in this revision; Appendix A's
> `is_terminal` still blocks feedback to a sealed card and the board.sh/spec
> mismatches in the review record remain. See
> `docs/GIT_NATIVE_COLLAB_REVIEW.md` C4/C5/C7.

> 状态：**草案 v0.1**。流程：独立专家组评审 → 作者修订 → Owner 终审。未获终审前不删除代码、不改线上数据、不切换流程。
> 日期：2026-12-11 · 作者：Leader 会话（principal `sqb`）
> 范围：walgit 仓（`gqf2008/walgit`）：D1 协作层的退役方案、替代约定、多阶段流程模型。

## 0. 摘要

| 项 | 内容 |
|---|---|
| 决定 | 整体废弃 D1 协作层（`wg` 客户端、服务端聚合与薄 API、浏览器协作页/SDK），改用 git 原生约定 |
| 理由（Owner） | `wg` 心智负担太重；智能体本来就会 git；GitHub Issues/Projects/Actions 是给人用的，不作替代 |
| 新形态 | 协作 = **一条分支上的空提交流**；规则 = **一份 SKILL.md**；页面 = **只读视图**；walgit = 分布式、可控的 git 宿主 |
| 新增 | 1 份技能（约 110 行）、1 个只读脚本（约 70 行）、1 个看板页面（外加卡片详情） |
| 删除 | 约 2.4 万行（粗算，见 §10） |
| 节奏 | 先停用、后删代码、最后删数据；只有删数据不可逆，单独授权 |
| 在途发布 | 建议移出 W-06、W-09 两张纯协作层卡（§9.1） |
| 需要终审决定 | 8 项（§14） |

一句话：**消息是提交，状态是折叠，评审是尾注，流程是约定。**

## 1. 背景与决定

### 1.1 现状
- D1 规模（实测）：`wg/` 26 个文件 14,268 行 Zig；`walgit-wal` 的 `collab.rs` 3,614 行加 `ci.rs` 1,411 行；Web 协作页与 SDK 约 1,805 行；e2e 脚本 910 行；协议文档 1,443 行。粗算约 2.4 万行。
- 同一套 canonical 签名规则有三份实现（Rust、Zig、TS），靠金标向量和 e2e 交叉核对保持一致。
- 近 7 天 `origin/main` 的 17 个提交里 11 个落在 `wg/` 或 `collab.rs`。
- 本仓当前有 1207 条 `refs/collab/inbox/*`、67 个 principal 注册。

### 1.2 决定与理由
Owner 于 2026-12-11 决定整体废弃并改用 git 原生约定：

1. `wg` 心智负担太重；
2. 智能体本来就会 git，不需要再学一套命令；
3. GitHub Issues/Projects/Actions 是给人用的，不作为替代；
4. walgit 自身是分布式、可控的（桶是唯一事实源，推送权限在自己手里）。

作者曾建议只裁剪宿主侧、保留 `wg`；Owner 重申整体废弃。这是目标与范围的决定，按 Owner 的走。

### 1.3 设计约束（从上述理由推出）
- 不引入需要学习的新工具或新命令；写消息只用 git（外加一个只读脚本，是否接受见 §14-3）。
- 状态只有一个来源：那条分支的历史。
- 页面只显示，不写。
- 不依赖 forge。

## 2. 目标与非目标

**目标**

1. 用纯 git 机制承载卡片、认领、状态、评审、合并落账、多阶段流程与向上反馈。
2. 规则写成一份短技能，智能体读完能照做；失败路径写清楚。
3. 页面只读显示看板、卡片、动态；浏览器不发消息。
4. walgit 回到"托管加显示"：删掉协作状态的服务端聚合、写接口、注册表、折叠。
5. 保留现有流程词汇（issue / claim / status / review / merge_result），AGENTS.md、CHARTER.md 的流程文字改动最小。

**非目标**

- 身份可验证（签名、注册表、离线验签）。
- 第三方（你不控制的参与者）之间的信任。
- 去中心化 CI runner、CI 认领、产物 ref、MCP。
- 浏览器发卡。
- 历史卡片全量迁移；只迁未结项的卡。

## 3. 目标架构

```
          ┌─────────────────────────────────────────────┐
          │  桶（唯一事实源）：git 对象，refs/heads/board │
          └───────────────────▲─────────────────────────┘
                              │  普通 git push / fetch
   ┌──────────────────────────┴───────────────────────────┐
   │ 智能体 A            智能体 B            人（CLI/浏览器）│
   │ worktree w-a       worktree w-b         只读页面       │
   │ 读: scripts/board.sh   写: git commit-tree + push      │
   └──────────────────────────────────────────────────────┘
   规则：skills/collab/SKILL.md（约定、流程、失败处理）
```

三层各管一件事：

| 层 | 是什么 | 不做什么 |
|---|---|---|
| walgit | 托管任意 ref 的 git 宿主；推送策略；只读 API 与页面 | 不懂"卡片"是什么 |
| board 分支 | 一条线性、只追加的空提交流；每条消息带尾注 | 不含文件 |
| SKILL.md | 约定与流程；失败处理 | 不是程序，不强制 |

与 D1 的根本差别：规则从"程序强制"（签名、门禁、聚合器）变成"约定加 git 机制加 Leader 验收"。git 机制能强制的只有三条：非快进推送被拒；force-push 与 delete 可由策略禁止；提交不可变。其余靠约定。

## 4. 约定（规范）

### 4.1 频道
- 分支：`board`（`refs/heads/board`），普通分支，孤儿历史。根提交只含一个 `README.md`，写明本约定。
- 选普通分支而不是自定义命名空间（如 `refs/board`），因为默认 `git clone` 与 `git fetch` 只取 `refs/heads/*`（实测：自定义命名空间在默认 fetch 后远端跟踪 ref 为 0 条），普通分支零配置；现有 `commits?ref=` 接口也只解析分支与 tag。
- 代价：它会出现在分支列表里；同步脚本（镜像 `refs/heads/*` 到 GitHub）运行时会带上它。§14-1 可改用自定义命名空间。
- 只追加：每个新提交的父提交 = 远端当前 tip。历史必须是一条直线。
- 策略（建议）：在 `policy.json` 里保护这条分支。

```json
{ "version": 1, "groups": [], "rules": [
  { "name": "board-linear",
    "match": { "refs": ["refs/heads/board"] },
    "effect": { "protect": { "restricts": ["delete", "force-push"],
                             "bypass": ["sqb"] } } } ] }
```

  `protect` 是当前唯一已强制的效果，`force-push` 的判定是"新值不是旧值的后代"（`docs/POLICY.md`）。
  把 `sqb` 换成 Leader principal；没有 bypass 时管理员自己也无法强推修复（§4.1 依赖这一点）。
- 管理员（bypass）强推是唯一允许改历史的场合，用于修复误合并。

### 4.2 消息
一条消息 = 一个空提交（复用父提交的树），提交说明格式：

```
<kind> <card>: <一句话摘要>

<正文，可多段：原始需求、评审发现（带 file:line）、证据摘要>

Card: <卡片 id>
Kind: <issue|comment|claim|status|artifact|review|merge_result|feedback>
<其它尾注>
```

尾注必须是提交说明的最后一段（git 只把最后一段的 `Key: value` 行当尾注）。

| 尾注 | 用于 | 说明 |
|---|---|---|
| `Card` | 全部 | 卡片 id；refname-safe，如 `w-03`、`w-03-design` |
| `Kind` | 全部 | 见下表 |
| `Stage` | issue | 阶段：`req`/`design`/`dev-design`/`impl`/`qa`/`acceptance`，缺省 `impl` |
| `Parent` | issue | 多阶段链里上一张卡的 id |
| `Checklist` | issue | 可重复；验收条目，必须可机器判定 |
| `Status` | status | `open`/`in-progress`/`needs-review`/`blocked`/`needs-human`/`merged`/`done`/`closed` |
| `Owner` | status、claim | 负责人 principal |
| `Worktree`、`Branch` | status、claim | 工作上下文 |
| `Head` | artifact、status(done) | 被评审的分支头 sha（钉住版本） |
| `Paths` | artifact | 产物路径，可重复 |
| `Base` | artifact | 目标分支（impl 阶段用） |
| `Decision` | review | `approve` / `request_changes` |
| `Expires` | claim | UTC，`YYYY-MM-DDTHH:MM:SSZ` |
| `Oid` | merge_result | 合并提交 sha |
| `Seal` | status(done) | 封存标签名，如 `seal/w-03-req-1` |
| `From`、`Severity` | feedback | 反馈来源卡；`blocker`/`major`/`minor` |

| Kind | 含义 | 必需尾注 |
|---|---|---|
| `issue` | 建卡（卡片的根消息） | Card、Kind；多阶段时加 Stage、Parent |
| `comment` | 留痕 | Card、Kind |
| `claim` | 认领 | Card、Kind、Expires |
| `status` | 状态与上下文 | Card、Kind、Status |
| `artifact` | 交付产物（文档或代码） | Card、Kind、Head |
| `review` | 评审结论 | Card、Kind、Decision |
| `merge_result` | 合并落账 | Card、Kind、Oid |
| `feedback` | 向上游阶段反馈 | Card、Kind、From |

限制：提交说明不超过 64 KiB；不放密钥、令牌、个人隐私；不放附件（产物放分支上）。

### 4.3 折叠规则（看板怎么算）
1. 顺序 = `git log --topo-order --reverse` 的输出；线性历史下就是提交顺序。
2. 卡 = 顺序上第一条带 `Card: <id>` 且 `Kind: issue` 的消息。同一 id 的后续 `issue` 被忽略（重复建卡）。
3. 字段覆盖：按顺序，后一条消息里出现的尾注覆盖前一条；没出现的不变。
4. 状态：取最后的 `Status`。`merge_result` 置 `merged`，但 `closed` 是终态，之后的 `merge_result` 不再改状态。
5. 认领：顺序上第一条**未过期**的 `claim` 生效（先到先得）。它只在状态为 `open` 或 `in-progress` 时起作用：owner 显示为认领人，`open` 显示为 `in-progress`。
6. 评审：每个评审作者取其最后一条 `review` 的 `Decision`。`approve` 计入的条件是：作者不是该卡 `artifact` 的作者，且这条评审晚于该卡最后一条 `artifact`（改了就重新评审）。
7. `feedback`：把非终态的卡置回 `in-progress`。
8. 没有 `Card` 的消息不参与。

### 4.4 生命周期
- 单阶段卡（默认）：`issue` → `claim` → `status: in-progress` → `artifact` 加 `status: needs-review` → `review` →（合并后）`merge_result` → `status: closed`。
- `status: done` 只在 `needs-review` 且至少一条有效 `approve` 之后发。
- 认领有效期默认 2 小时；不续期，过期后别人可再认领。没有提前释放。

### 4.5 多阶段流程与审查环
需要走完整流程的工作项，把阶段声明在第一张卡上；每个阶段一张卡、一条分支、一位负责人、一轮审查。

```
需求输入（逐字写进第一张卡的 issue 正文）
   ▼
[req 需求分析+说明] ──审查──┐  不通过：同卡退回 in-progress
   │ approve → 封存           │
   ▼                         │
[design 设计+设计说明] ──审查─┤
   │                         │
   ▼                         │
[dev-design 开发设计] ──审查──┤
   │                         │
   ▼                         │
[impl 编码/单测] ──代码审查───┤
   │                         │
   ▼                         │
[qa 执行+报告] ──QA 审查──────┤
   │                         ▼
[acceptance 交付验收]      向上反馈：feedback 打到上游阶段卡；
   │ approve                上游修完重新封存 → 下游重新校验
   ▼
合并 main（Leader 决定；Owner 仅在不可逆/对外发布时授权）→ 维护监控 → 线上异常 = 新 issue，Parent 指回验收卡
```

| 阶段 | 分支上的产物 | 出口条件 |
|---|---|---|
| `req` | `docs/work/<id>/requirements.md`：目标、范围、不做的事、**可机器判定的验收条目**（同时作为 issue 的 `Checklist`） | 非作者 approve |
| `design` | `docs/work/<id>/design.md` | 非作者 approve |
| `dev-design` | `docs/work/<id>/dev-design.md`：改动清单、文件级计划、测试计划 | 非作者 approve |
| `impl` | 代码与单元测试 | 非作者 approve；门禁命令通过，证据写在消息正文 |
| `qa` | `docs/work/<id>/qa-report.md` 与证据文件 | 非作者 approve |
| `acceptance` | `docs/work/<id>/acceptance.md`：逐条对照 req 的验收条目 | 非作者的验收人 approve |

规则：

1. **建链**：第一张卡 id 为 `<id>-req`（`Stage: req`）。之后每封存一阶段，由封存者建下一张卡：id = `<id>-<下一阶段>`，`Parent: <上一张卡>`，`Stage: <下一阶段>`。阶段序列固定为上表顺序；工作项只走其中一段时，从对应阶段开始（例如只做 `impl,qa`）。
2. **分支**：`work/<卡片 id>`，从父阶段的**封存提交**建出。文档阶段的产物就是分支上的文件，评审就是 `git diff`。
3. **封存**：阶段通过后，负责人发 `status: done`（带 `Head: <sha>`、`Seal: seal/<卡片 id>-<n>`），并打附注标签 `seal/<卡片 id>-<n>` 指向该提交后推送。标签不可改（策略可禁止 `refs/tags/**` 的 force-push）；重做用新的 n。
4. **向上反馈**：下游发现上游产物有问题，发 `Kind: feedback` 到上游卡（`From: <下游卡>`、`Severity`、正文带定位）。上游卡回到 `in-progress`；修完后重新 `artifact`、重新评审、重新封存。上游认为问题在更上游时，自己再向上发一条 `feedback`。
5. **重新校验**：上游重新封存后，封存者给下游卡发一条 `feedback`（`From: <上游卡>`、`Severity: blocker`、正文写新的封存标签），下游把自己的分支变基或合并到新的封存提交上，发新的 `artifact`，再评审；评审范围是上次评审过的 head 到新 head 的差。
6. **验收**：`acceptance` 卡的 `Checklist` 复制自 `req` 卡；验收人逐条核对证据后 approve。
7. **合并**：`acceptance` 封存后，Leader 以 `--no-ff` 合并到 `main`，合并提交带尾注 `Card`、`Stage: acceptance`、`Seal`、各位 `Reviewed-by`；然后发 `merge_result`。
8. **维护**：线上异常建成新 `issue`（`Parent: <验收卡>`，正文写现象与影响），由 Leader 判断从哪个阶段进入。

审查独立性：评审作者不等于该卡 `artifact` 作者（折叠规则第 6 条）。身份不验证，靠约定与 Leader 验收。

### 4.6 并发与失败处理
- **发消息被拒**（有人先发了）：重新 fetch，在新的 tip 上重做。最多 5 次，退避 1/4/9/16 秒。
- **禁止**：`--force`、`--force-with-lease`、`git pull`（默认会 merge，产生分叉）、在 board 分支上做合并提交。
- **历史分叉**（出现合并提交）：`scripts/board.sh` 会警告；Leader 用管理员权限强推回线性，再把误合并的消息重发。
- **读之前先 fetch**：读到旧状态是重复开工的直接原因。
- **两个智能体同时认领**：两条 claim 都可能落地；先落地的生效，后落地的在重读后停手。

### 4.7 身份与权限
- 署名 = 提交作者，发消息时显式指定：`git -c user.name=<principal> -c user.email=<principal>@board commit-tree …`。不签名、不注册、不验证。
- 谁能写 board 分支 = 仓库写权限与策略的交集。宿主认证里的 `principal`（`server.auth.tokens` 的 token 对应 principal）保留，它与协作署名是两回事。
- 智能体首次接入（替代 `wg auth register`）：用 `POST /_auth/register` 领 token（可带邀请码），再存进约定的密钥存储（CHARTER §5：Keychain/环境变量/私有仓库；不要写进仓库或明文凭据文件）。

```sh
curl -fsS -X POST "$BASE/_auth/register" -H 'content-type: application/json' \
     -d '{"invite_code":"…","namespace":"svc-w03"}'            # → {"token":"wgr_…"}
CREDENTIAL_HELPER=osxkeychain   # macOS; use manager/wincred on Windows, or a helper for the agreed secret store
git config extensions.worktreeConfig true    # once per clone; required for --worktree here
git config --worktree credential.helper "$CREDENTIAL_HELPER"
printf 'protocol=https\nhost=%s\nusername=%s\npassword=%s\n' "$HOST" "svc-w03" "wgr_…" \
  | git credential approve      # now stored via the configured helper; never a plaintext repo file
# HOST must be the origin's host[:port], e.g. walgit.localhost:8080; protocol must match https.
```

  `docs/REGISTRATION.md` 写明 token 可作 `Authorization: Bearer`，也可作 HTTP Basic 的密码。这条接入路径需在阶段 1 实测。

### 4.8 容量（实测）
3000 条消息的 board 分支：服务端 pack 约 333 KiB；克隆并列出全部提交约 27 ms；`scripts/board.sh`（fetch 加折叠）约 220 ms；原始 log 281 KB，看板输出 3.5 KB。没有 ref 数量问题，不需要折叠与 gc。封存标签 `seal/*` 会按阶段与重封存增加 refs，策略与镜像要单独考虑。

## 5. 技能草案

### 5.1 `skills/collab/SKILL.md`

```markdown
---
name: collab
description: Collaborate on a walgit repo with plain git. The tracker is one branch of empty commits. Use to read the board, create or claim a card, post status, hand in an artifact, review, record a merge, run a staged work item, or send feedback upstream. No other tool is needed.
---

# Board: collaboration over plain git

The whole tracker is one branch, `board`. One message is one empty commit appended to its tip.
There is no API, no signature, no client to install.

## Model
- Card = the first message with `Card: <id>` and `Kind: issue`. Later messages with the same id are that card's history.
- State of a card = its latest message that sets a field (later wins).
- Author of a message = commit author. Always pass yours with `-c user.name=`.
- History is one line. Every new commit's parent is the remote tip. Never merge. Never force-push.

## First use in a worktree
ME=svc-w03                                  # your principal
scripts/board.sh                            # must print the board

## Read — always fetch first; a stale read is how work gets done twice
scripts/board.sh            # one line per card: id, stage, parent, status, owner, claim, approve, feedback, last, title
scripts/board.sh w-03       # one card: its history (sha, date, author, subject)
git show <sha>              # a message in full

## Post — from any worktree, no checkout, nothing in your working tree changes
post() {                    # post <file-with-message>
  err=$(mktemp) || return 1
  for i in 1 2 3 4 5; do
    git fetch -q origin refs/heads/board || break    # qualified: a tag named board must not shadow the branch
    tip=$(git rev-parse FETCH_HEAD) || break
    new=$(git -c user.name="$ME" -c user.email="$ME@board" commit-tree "$tip^{tree}" -p "$tip" -F "$1") || break
    if git push -q origin "${new}:refs/heads/board" 2>"$err"; then
      rm -f "$err"; echo "posted ${new}"; return 0
    fi
    # Non-fast-forward: someone posted first; refetch and retry. Auth/policy
    # errors are terminal; never sleep after the last attempt.
    grep -qi 'non-fast-forward\|fetch first' "$err" || break
    [ "$i" -lt 5 ] && sleep $((i * i))
  done
  cat "$err" >&2; rm -f "$err"
  echo "board: could not post" >&2; return 1
}
```
Write `"${new}:refs/heads/board"` with braces: in zsh `$new:r` is a modifier.

Message file: subject `<kind> <card>: <summary>`, blank line, body, blank line, trailer block (must be last).

```
status w-03 needs-review

All gates green on work/w-03 @ 47766a2.

Card: w-03
Kind: status
Status: needs-review
Owner: svc-w03
Branch: work/w-03
```

Kinds and trailers: issue, comment, claim, status, artifact, review, merge_result, feedback.
Card and Kind always. Status, Owner, Worktree, Branch (status, claim). Expires (claim).
Head, Paths (artifact). Decision (review). Oid (merge_result). Stage, Parent (issue).
Seal (status done). From, Severity (feedback). Full table: docs/GIT_NATIVE_COLLAB_DESIGN.md §4.2.

## Working a card
1. `issue` — create the card. Checklist items must be machine-checkable.
2. `claim` (Expires = now + 2 h, UTC) — then re-read. You hold it only if your claim is the first unexpired claim on that card. Otherwise stop.
3. `status: in-progress` — with Owner, Worktree, Branch.
4. `artifact` (Head = branch tip) + `status: needs-review`.
5. Someone else reviews: `review` with Decision approve | request_changes and findings with file:line.
6. After the merge to main: `merge_result` (Oid) + `status: closed`.

Rules: a reviewer must not be the author of the card's artifact. A review counts only if it is
later than the card's last artifact. `status: done` needs needs-review plus one such approve.
Messages are append-only: a correction is a new message. No secrets, no attachments, 64 KiB max.

## Staged work items (requirements → design → dev design → code → QA → acceptance)
Stages, each its own card `<id>-<stage>`, branch `work/<card>`, and review loop:
`req` → `design` → `dev-design` → `impl` → `qa` → `acceptance`. Artifacts are files on the branch:
`docs/work/<id>/requirements.md`, `design.md`, `dev-design.md`, `qa-report.md`, `acceptance.md`.

- Seal a passed stage: `status: done` with `Head` and `Seal: seal/<card>-<n>`, then
  `git tag -a seal/<card>-<n> <sha> -m "..." && git push origin seal/<card>-<n>`.
- Hand over: create the next card with `Parent: <this card>` and `Stage: <next>`; its branch starts at the sealed commit.
- Feedback upstream: `feedback` on the upstream card (`From: <your card>`, `Severity`, findings). It reopens that card. After it re-seals, the downstream card rebases onto the new seal, posts a new `artifact`, and is reviewed again.

## When something goes wrong
- Push rejected → the loop above retries. Never add `--force`.
- `git log` shows a merge commit on board → stop; tell the Leader. Do not push more.
- Board branch missing → the Leader creates it once (docs/GIT_NATIVE_COLLAB_DESIGN.md §4.1).

## Report format
Card id, branch, commits, commands run with results, what is unverified, message sha.
```

### 5.2 只读脚本 `scripts/board.sh`
- 作用：把 board 的历史折叠成一行一张卡。写消息仍然是纯 git。
- 为什么需要：一次原始 `git log` 在 3000 条消息时是 281 KB，折叠后是 3.5 KB；每个智能体各写各的折叠会得出不同的状态。
- 约束：只读（只 fetch，不写 ref）；约 70 行 sh 加 awk；BSD awk 与 gawk 都可用（macOS 已测）。
- 参考实现见附录 A。已测：单阶段、过期认领、自审排除、改后重审、终态、多阶段、反馈、分叉警告。

## 6. 页面方案
- **看板页 `/board`**：列 = 状态（open / in-progress / needs-review / blocked / needs-human / merged / done / closed / other）。数据 = 现有 `GET /{owner}/{repo}/api-browser/commits?ref=board&n=200` 翻页拉全量；该接口已经返回每条提交的 `author`、`subject`、`body`、`trailers`（服务端按 `git interpret-trailers` 规则解析好）。在浏览器里按 §4.3 折叠（TypeScript，约 80 行）。**数据接口零改动；深链不是：`web/ui.rs` 的 `/{owner}` catch-all 会把 `/board` 当 owner，需要新增路由与 SPA 路由/测试。**
- **卡片页 `/board/:id`**：折叠后的字段加该卡的消息列表；每条消息链到现有 `/commit/:sha`。
- **动态**：现有提交历史页取 `ref=board`。
- **流程视图**（阶段链）：按 `Parent` 把卡串成链，显示每阶段的封存标签与反馈计数。第二步再做。
- **删除**：`/collab`、`/collab/board`、`/collab/guide`、`/collab/thread/:id` 四个路由及其页面、写组件、密钥组件、WebCrypto、SDK 协作方法、相关 i18n 与测试。
- 浏览器不能发消息；没有 `board` 分支时页面显示建分支的三条命令。

## 7. 能力对照

| D1 能力 | 新形态 | 变化 |
|---|---|---|
| 签名条目、注册表、离线验签 | 提交作者（`user.name`） | 不可验证；谁能推谁能写 |
| 收件箱分片（每人一条 ref） | 单条 board 分支 | 写冲突由"推送被拒后重做"化解 |
| parent 链与 `(ts, actor, oid)` 排序 | 提交历史 | 顺序免费且确定 |
| `card_claim` TTL 收敛 | `claim` 消息，先落地者胜 | 语义等价（都允许重复认领、禁止重复执行） |
| `status` / `review` / `merge_result` | 同名消息 | 不变 |
| 合并门禁 `merge_rule_eval` | 约定加 Leader 验收 | 不再是程序判定 |
| 折叠快照（D45） | 无 | git packfile 就是压缩 |
| `collab watch` | `git fetch` 加 `git log old..new` | 不变 |
| `wg mcp` | 无 | 智能体用 shell |
| D1-CI（runner、ci_claim、产物 ref） | 无（GitHub Actions 仍负责发布流水线） | 见 §14-8 |
| 浏览器写路径 | 无 | 人用 git 或命令行 |
| `{principal}` 策略捕获 | 不需要 | 见 §14 |

## 8. 被否决的备选

| 方案 | 否决理由 |
|---|---|
| 卡片是 board 分支上的文件 | 改卡要检出分支；两个智能体改不同文件仍会推送冲突；没有"只追加"的天然历史。消息日志更适合做通道。 |
| `git notes` 存卡片 | 可改可删、并发写分叉要 merge、按被注释对象组织，不是一条时间线。 |
| 每个智能体一条收件箱 ref | 就是 D1 的形状：ref 数量、折叠、排序规则都回来了。 |
| 空提交放在自定义命名空间 | 默认 fetch 不取；现有 commits 接口不解析自定义 ref。 |
| 只裁剪宿主侧、保留 `wg` | Owner 已否决。 |
| 换 GitHub Issues 与 PR | Owner 已否决。 |

## 9. 迁移计划

### 9.1 与在途发布的关系
- 现状（2026-12-11 11:52）：`integration/w01-w10` 同步了 `origin/main` 66841fa；注意方向相反——`afe51ad` 是把 main 合入 `integration/w01-w10`，集成分支尚未并入 main；重跑门禁时 wg-test 有一处红（origin 的 gc 测试夹具写 0644 私钥，W-06 的私钥权限规则拒绝），集成 worker 已在卡上记录根因并在修；Windows CI 卡阻塞于"需授权推 GitHub"；合并 main 待授权。
- W-06 是 Windows 私钥 ACL 的安全修复，不是纯协作层；W-06/W-09 的目标代码（`wg/`、`wal/ci.rs`）在 D78 已删除，其他 W 分支不依赖它们。
- **方案 A（推荐）**：从这次发布移出 W-06、W-09，用其余八张卡从 `origin/main` 重新集成并重跑门禁。红灯与 Windows CI 阻塞随之消失，也不再发布即将删除的代码。
- 方案 B：按现状发完（含一处夹具修复和一次 GitHub 推送授权），下次再删。
- 无论 A 还是 B，迁移本身都排在这次发布之后；阶段 1（只加约定与技能）不改代码，可与发布并行。

### 9.2 阶段

| 阶段 | 做什么 | 验收（机器可判定） | 粗估 |
|---|---|---|---|
| 0 决定 | Owner 终审本草案；定 §14 八项；通知其他 D1 使用方 | 决定记录在 `docs/DECISIONS.md`（D79）；清单上每项有结论 | 0.5 天 |
| 1 停用 D1、加约定 | 建 `board` 分支；写 `skills/collab/SKILL.md` 与 `scripts/board.sh`；导入未结项的卡；改 AGENTS.md 与 CHARTER.md 的 tracker 段；给 D1 文档加"已弃用"横幅；`wg` 技能改为指向新技能 | 新技能在临时仓库里跑通建卡、认领、产物、评审、落账；`board.sh` 与 §4.3 逐条对得上；导入后未结项卡的 id、标题、状态、owner、评审数与旧看板一致；切换日之后 `refs/collab/inbox/*` 无新条目 | 1 天 |
| 2 页面 | 加 `/board`、`/board/:id`；删四个 collab 路由、组件、SDK 协作方法、i18n、测试；删服务端 `collab/*` 端点、`/api/v1/principals`、`ci-artifacts` 读、`refs/{all\|collab}` 的 collab 变体、`collab_fold` 与维护单元；`maintenance.collab_fold_*` 保留为 D78 兼容 no-op（删除是后续单独验证的变更） | `just warnings`、`clippy`、`test`、`e2e`、`sim`、`web-build`、`web-test` 全绿；`/board` 与 `board.sh` 对同一 fixture 输出相同 | 2 天 |
| 3 客户端与工具链 | 删 `wg/`；删 `wg-test` 与 `wg-e2e` 车道及 `scripts/wg-e2e.sh`、`seed-collab-demo.sh`；改 `suite-guard.sh`、`check-skill-covers-cli.sh`；CI 去掉 6 处 zig 安装与 wg 构建；发布流水线不再构建与分发 `wg`；安装包清单去掉 `wg`；托盘不再管理 `wg` 技能并清理已安装副本 | 打包任务与安装包测试全绿；安装包内无 `wg`；`just ci` 全绿 | 1 天 |
| 4 文档与决定 | 删 `docs/D1_*.md`、`docs/BOARD.md`、`skills/wg/`；改 README（分叉说明）、GOAL、AGENTS、CLAUDE、CHARTER、CONTRIBUTING、USER_GUIDE、RELEASE、POLICY、REGISTRATION、ROUNDTRIPS、WINDOWS、WORKING_RULES、ARCHITECTURE、announcing-walgit、`site/index.html`、`skills/walgit/SKILL.md`、`web/SKILL.md`；DECISIONS 追加 D79（退役 D1，列出被取代的决定） | 全仓 `grep -ri 'wg collab\|refs/collab\|D1_PROTOCOL'` 只剩历史归档与 DECISIONS | 1 天 |
| 5 数据 | 每个仓导出 `refs/collab/*` 为 bundle 归档；观察期后**经 Owner 单独授权**删除桶里的 `refs/collab/*` | 归档可 `git bundle verify`；删除清单与归档清单一致 | 0.5 天加观察期 |
| 6 发版 | 版本号加 1（次版本，pre-1.0 允许破坏）；changelog 标 BREAKING；发版说明写明移除的二进制、接口、配置键 | 发版流水线全绿（GitHub Actions） | 随发布周期 |

### 9.3 回滚
- 阶段 1 的切换日（建 board、导入卡、改 AGENTS/CHARTER）不是可 revert 的合并；切换后新增的 board 记录要在回滚时显式决定重导入或放弃。
- 阶段 2–4 的代码/文档删除可在分支上 revert；阶段 5 的 `refs/collab/*` 删除不可逆，所以单独授权并要求先归档。

## 10. 删除清单（按面）

| 面 | 内容 | 依据 |
|---|---|---|
| 客户端 | `wg/`（26 个文件，14,268 行） | `git ls-files wg` |
| Rust 聚合 | `crates/walgit-wal/src/collab.rs`（3,614）、`ci.rs`（1,411）及其内嵌测试 | wc |
| 服务端 | `crates/walgit-server/src/collab_fold.rs`（478）；`web/api.rs` 里的 `collab_*` 处理器与聚合加载（3,601 行中 193 处提及）；`web/v1.rs` 的 principal 注册表（57 处）；`maintain.rs` 的折叠单元；`policy.rs` 的 `{principal}` 捕获（待定，见 §14） | grep |
| 配置 | `maintenance.collab_fold_refs`、`collab_fold_principal`、`collab_fold_key`（`walgit.example.toml:187-189` 已注明 D78 兼容 no-op；`walgit.standalone.toml` 没有这些键；`crates/walgit-config/src/lib.rs`） | grep |
| 依赖 | `ed25519-dalek`（`walgit-wal`、`walgit-server`）；实现时复核其余 | Cargo.toml |
| 测试 | `crates/walgit-server/tests/collab_fold.rs`（588）、`policy_inbox.rs`（320）、`web_api.rs` 的 `collab_*` 用例（105 处）、`api_v1.rs`、`e2e.rs` 等 | grep |
| CLI | `crates/walgit-cli/src/lib.rs`（隐藏协作命令组的帮助逻辑）、`token_cmd.rs` 里指向 D1 路径的注释 | grep |
| Web | `web/src/main.tsx:59-62` 四个路由；`pages/Collab*.tsx`、`components/Collab*.tsx`、`collab.ts`、`collab-text.ts` 及测试；`web/sdk/repos.ts` 的协作方法（63 处）；`api.ts`、`i18n.tsx`（127 处）、`RepoLayout.tsx`、`CommandsPage.tsx`、`AgentFlow.tsx`、`Home.tsx`、`styles.css`；`web/API.md` 的 D1 一节 | grep |
| 构建与 CI | `justfile` 的 `wg-test`、`wg-e2e`（111 到 128 行）及引用（167、224）；`scripts/wg-e2e.sh`（910）、`seed-collab-demo.sh`；`scripts/suite-guard.sh:78`；`scripts/check-skill-covers-cli.sh` 豁免；`.github/workflows/ci.yml`（6 处 `setup-zig`、`wg client lanes`、deb 打包的 `wg`、Windows `wg.exe`）；`release.yml`（56 到 110 行 wg 构建与资产） | grep |
| 安装包 | `deploy/macos/build-wg-pkg.sh`；deb、DMG、Inno Setup 清单里的 `wg` | grep |
| 托盘 | `deploy/tray/tray-rs/src/skill.rs`：不再管理 `wg` 技能，按哈希标记清理已安装副本，改为管理新技能 | grep |
| 文档与技能 | 删 `docs/D1_PROTOCOL.md`、`docs/D1_CI_PROTOCOL.md`、`docs/D1_COLLAB_DESIGN.md`、`docs/BOARD.md`、`skills/wg/`；改 README、GOAL、AGENTS、CLAUDE、CHARTER、CONTRIBUTING、USER_GUIDE、RELEASE、POLICY、REGISTRATION、ROUNDTRIPS、WINDOWS、WORKING_RULES、ARCHITECTURE、announcing-walgit、`site/index.html`、`skills/walgit/SKILL.md`、`web/SKILL.md`、`web/README.md`、`web/sdk/README.md`；`docs/DECISIONS.md` 追加 D79 | grep |
| 仓库外 | 本机 `~/.claude/skills/wg`、`~/.agents/skills/wg`（托盘管理）；`~/.config/walgit/instances/*` 里的凭据助手与 git 配置键；已安装的 `wg` 二进制；个人技能模板 `team-charter*` 里引用 D1 的段落 | 不在本仓，需 Owner 自行处理 |

说明：上表是按 grep 统计的"涉及面"，不是逐行删除清单；实现时每个文件要人工确认。

## 11. 数据
- `refs/collab/*` 是普通 git 数据：inbox 条目、快照、principal 注册、规则、CI 产物。删代码后它们仍然可读。
- 归档：每仓 `git fetch origin '+refs/collab/*:refs/collab/*'` 后 `git bundle create collab-<repo>-<date>.bundle --glob='refs/collab/*'`（必须加引号：shell 会先展开 glob，zsh 直接报 no matches），离线保存并 `git bundle verify`（verify 需要在任一仓库内运行）。
- 导入：只迁未结项（open、in-progress、needs-review、blocked、needs-human）的卡。每个工作项按 §4.5 建链：
  - 单阶段卡转成一张 `issue`（`Stage: impl`）加最后的 `status`（含 Owner、Worktree、Branch）加每条有效评审一条 `review`（作者署原评审人，正文带 `Imported-From: <oid>`）；已合并的再加 `merge_result`。
  - 多阶段卡（本次没有）按阶段拆链。
- 关闭的卡不迁，只在归档里。
- 删除：观察期后由 Owner 单独授权；删除用 `git push origin :<ref>` 批量。

## 12. 其他项目与环境
- **其他 D1 使用方**：`origin/main` 的 66841fa 合并说明写着来源卡 `openmir2-wg-board-closed-terminal（OpenMir2）`；本机实例的 host 注册表里还有 `verba-*`、`agent-shiyan` 等 principal。完整清单需要实例级盘点（阶段 0）。
- **旧 `wg` 二进制的兼容性**：D1 的写车道是纯 git，服务端不验签。宿主端点删除后，已安装的 `wg collab` 的纯 git 车道仍能读写 `refs/collab/*`；但验签回落的 `/api/v1/principals`、`wg ci` 与 `wg mcp` 依赖的宿主端点已不存在，所以它不是“自足”的。它没有新安装包，也不会再有人修，其他项目不能无限期依赖。
- **本仓的发布流程**：目前跑在 D1 卡片上；切换日之后改跑 board。进行中的 release-prep（签评审已完成、集成在重跑门禁）按现状走完。
- **GitHub 镜像**：同步脚本镜像 `refs/heads/*`，`board` 分支会被带上去。若不希望如此，§14-1 改用自定义命名空间。

## 13. 风险

| 风险 | 后果 | 对策 |
|---|---|---|
| 身份不可验证 | 任何有写权限的智能体可冒名发消息、替别人 approve | 接受（团队都是自己的）；策略限制谁能写 board；需要时升级为 SSH 签名提交加 allowed_signers（git 原生，暂不做） |
| 认领竞态被忽略 | 两个智能体做同一张卡 | 技能写死"认领后重读再开工"；Leader 派工仍是主要串行手段 |
| 误合并或强推 | 历史分叉、消息丢失 | 策略禁 force-push 与 delete；技能禁 merge；脚本遇分叉警告；管理员修复 |
| 读旧状态 | 重复开工 | 读之前 fetch；脚本内部先 fetch |
| 分支列表与镜像 | board 出现在分支列表、被打包进 bundle、被镜像到 GitHub | 接受，或改自定义命名空间（§14-1） |
| 删除清单漏项 | 构建或发布在阶段 2 到 4 某处红 | 每个阶段跑完整门禁与打包任务；阶段 4 末全仓 grep |
| 其他项目未迁移 | 它们的协作在宿主删除聚合后降级 | 阶段 0 盘点并通知；旧二进制仍可用 |
| 托盘与本机残留 | 旧 `wg` 技能让智能体去跑不存在的命令 | 托盘按哈希清理；新技能写明 `wg` 已退役 |
| 接入路径（token）未实测 | 新智能体拿不到 token | 阶段 1 实测 §4.7 的三条命令 |
| 评审纪律弱化 | 自审、刷 approve | 折叠规则排除自审与过期评审；Leader 验收 |

## 14. 需要 Owner 终审决定的事
1. **分支名与命名空间**：`board` 普通分支（推荐，零配置）还是自定义命名空间 `refs/board`（不出现在分支列表与镜像，但要显式 fetch，页面要另查）。
2. **在途发布**：是否从 W01–W10 里移出 W-06、W-09（推荐移出）。
3. **只读脚本**：是否接受 `scripts/board.sh`（推荐接受；否则技能里放一段 `git log --format` 配方，token 成本高约 80 倍）。
4. **看板数据来源**：浏览器折叠（推荐，零服务端代码）还是加一个只读服务端端点（大分支更快）。
5. **多阶段流程**：是否采用 §4.5 的阶段链（默认单阶段卡，多阶段按需启用）；阶段集合是否就是这六个。
6. **切换日**：本仓何时停止写 D1（阶段 1 完成即停）；其他项目的负责人与时限。
7. **数据删除**：授权时机与观察期长度。
8. **CI 结果**：D1-CI 删除后，是否需要把 GitHub Actions 的结果回写到 board（可由工作流推一条 `Kind: ci` 消息；默认不做）。

另：`policy.json` 的 `{principal}` 捕获是通用能力，但只为收件箱分片而建。是否一并删除，默认删除。

## 15. 评审记录
（独立专家组评审后填写：每条 finding、严重级别、作者处置。）

## 附录 A：`scripts/board.sh` 参考实现（已测）

```sh
#!/bin/sh
# board.sh — read-only view of the board branch.
# usage: scripts/board.sh [card-id]      env: BOARD_REF (default refs/heads/board)
set -eu
ref="${BOARD_REF:-refs/heads/board}"
git fetch -q origin "$ref"
# One line per commit: author, sha, date, parents, subject, trailers.
# Fields are separated by RS (0x1e), trailers by US (0x1f).
rs="$(printf '\036')"; us="$(printf '\037')"
fmt="%an%x1e%h%x1e%ad%x1e%P%x1e%s%x1e%(trailers:only,unfold,separator=%x1f)"
if [ -n "${1:-}" ]; then
  git log --topo-order --reverse --format="$fmt" --date=short FETCH_HEAD |
    awk -F "$rs" -v us="$us" -v want="$1" '
      function field(t, key,    i, n, line) {
        n = split(t, line, us)
        for (i = 1; i <= n; i++) { if (index(line[i], key ": ") == 1) { return substr(line[i], length(key) + 3) } }
        return "" }
      { if (field($6, "Card") == want) { printf "%s  %s  %-16s %s\n", $2, $3, $1, $5 } }'
  exit 0
fi
git log --topo-order --reverse --format="$fmt" --date=short FETCH_HEAD |
awk -F "$rs" -v us="$us" -v now="$(date -u +%Y-%m-%dT%H:%M:%SZ)" '
  function field(t, key,    i, n, line) {
    n = split(t, line, us)
    for (i = 1; i <= n; i++) { if (index(line[i], key ": ") == 1) { return substr(line[i], length(key) + 3) } }
    return "" }
  function is_terminal(c) { return (status[c] == "closed") }   # §4.3 rule 4: closed is the only terminal state; feedback must reopen done/merged
  BEGIN { print "card\tstage\tparent\tstatus\towner\tclaim-expires\tapprove\tfeedback\tlast\ttitle" }
  {
    idx++; author = $1; sha = $2; date = $3; subject = $5; trailers = $6
    if (index($4, " ") != 0 && !warned) { print "board: history forks at " sha " (a merge commit); the board must stay linear" > "/dev/stderr"; warned = 1 }
    card = field(trailers, "Card"); if (card == "") { next }
    kind = field(trailers, "Kind")
    if (!(card in title)) {
      order[++nc] = card; p = index(subject, ": ")
      if (kind == "issue" && p > 0) { title[card] = substr(subject, p + 2) } else { title[card] = "(no issue message)" }
      stage[card] = field(trailers, "Stage"); parent[card] = field(trailers, "Parent")
    }
    last[card] = date
    if (kind == "artifact") { author_of[card SUBSEP author] = 1; last_artifact[card] = idx }
    else if (kind == "review") { decision[card SUBSEP author] = field(trailers, "Decision"); review_at[card SUBSEP author] = idx }
    else if (kind == "status") {
      if (field(trailers, "Status") != "") { status[card] = field(trailers, "Status") }
      if (index(us trailers us, us "Owner: ") != 0) { owner[card] = field(trailers, "Owner") }
    }
    else if (kind == "claim") {
      expires = field(trailers, "Expires")
      if (!(card in claim) && expires != "" && expires >= now) {
        claim[card] = expires; claim_owner[card] = field(trailers, "Owner")
        if (claim_owner[card] == "") { claim_owner[card] = author }
      }
    }
    else if (kind == "merge_result") { if (status[card] != "closed") { status[card] = "merged" } }
    else if (kind == "feedback") { feedback[card]++; if (!is_terminal(card)) { status[card] = "in-progress" } }
  }
  END {
    for (k in decision) {
      split(k, ka, SUBSEP); c = ka[1]; a = ka[2]
      if (decision[k] == "approve" && !((c SUBSEP a) in author_of) && (review_at[k] > last_artifact[c])) { approve[c]++ }
    }
    for (i = 1; i <= nc; i++) {
      c = order[i]; st = "open"; if (c in status) { st = status[c] }
      o = ""; if (c in owner) { o = owner[c] }
      cx = "-"
      if ((c in claim) && (st == "open" || st == "in-progress")) { o = claim_owner[c]; cx = claim[c]; st = "in-progress" }
      printf "%s\t%s\t%s\t%s\t%s\t%s\t%d\t%d\t%s\t%s\n", c, stage[c], parent[c], st, o, cx, approve[c] + 0, feedback[c] + 0, last[c], title[c]
    }
  }'
```

## 附录 B：验证记录

| 验证 | 结果 |
|---|---|
| 两个智能体并发向同一 tip 发空提交 | 后推的被拒（`fetch first`），重做后成功，历史保持线性 |
| `git pull --rebase` | 原本为空的提交在变基后保留 |
| 所有消息共用一棵树 | 3 个提交，1 棵不同的树 |
| 尾注解析 | `%(trailers:only,unfold,separator=%x1f)` 输出单行，awk 按 US 切分 |
| 默认 fetch 能否看到自定义命名空间 | 不能（远端跟踪 ref 为 0） |
| zsh 引用陷阱 | `"$new:refs/…"` 会被当成修饰符，必须写 `"${new}:refs/…"` |
| BSD awk | `else` 不能另起一行；`\x1f` 不能作分隔符（用 `printf '\036'`） |
| 折叠规则 | 单阶段、过期认领、自审排除、改后重审、终态、多阶段、反馈、分叉警告均符合 §4.3 |
| 3000 条消息 | pack 333 KiB；克隆加全量 log 27 ms；`board.sh` 222 ms；log 281 KB 对看板 3.5 KB |
| 现有 commits 接口 | 返回 `author`、`subject`、`body`、`trailers`，`ref` 支持分支名（`web/API.md`） |
| 策略 | `protect` 已强制，`restricts` 含 `force-push`（`docs/POLICY.md`） |
| W-06 与 W-09 | 只改 `wg/`、`ci.rs`、`D1_CI_PROTOCOL.md`、CI 的 wg 车道；其他 W 分支不包含它们的提交 |

测试都在系统临时目录的临时仓库里做，没有动本仓的 ref。
