# 对抗审查记录：git-native workflow @ b65014d

> **Historical adversarial review (branch b65014d).** The adopted protocol is
> `skills/workflow/SKILL.md`; the Owner decisions are recorded in
> `docs/DECISIONS.md` D74–D78. Do not use `refs/worklog/*`.

> 对象：本地分支 `docs/git-native-workflow-refs` @ b65014d（未推）。
> 方法：三路对抗（评审门禁与合并、记录 ref 完整性、迁移与数据安全），先读文档，再在临时仓库里复现；下面每条都带复现步骤或代码依据。
> 结论：**数据模型成立（一条代码分支 + 一条记录 ref），门禁与运维规则不成立为"规范"。** 需要补规则和一个小检查器，不需要重做架构。

## 1. 评审门禁（攻击成功）

| # | 严重度 | 攻击 | 复现/依据 | 最小修法 |
|---|---|---|---|---|
| 1 | Critical | 评审的 SHA 不是合并的 tip：评审选"最后一个 `Stage: implement` 提交"，合并落的是分支 tip；之后推一个不带该尾注的提交即可夹带 | 推 `A`（`Stage: implement`）→ 获 approve → 推 `B`（无 Stage）→ `--ff-only` 落 `B` | 目标恒为最终 tip（含 main-in merge 之后）；`Review-Of` 必须等于它；检查器断言 `target..tip` 为空 |
| 2 | Critical | 落地的树（main-in merge `M`）从未被评审：干净合并也可能语义破坏；`Review-Of: <merge sha>` 不是合法目标 | §4 只认 doc 产物与 implement 提交 | 评审与 CI 都绑 `M`（推送后的 tip）；main 再动就重做 |
| 3 | Critical | 后到的 `request-changes` 不撤销先前的 `approve`；无"最新判决"规则 | 同一评审人先 approve、后 request-changes，Leader 仍见有效 approve | 每个目标只认最新一条评审；request-changes 阻断 |
| 4 | Critical | "独立评审"是自由文本：任何写者都能追加任意 `Reviewer` 的 approve；快进 append 还能改 `design.md` 的内容（历史不是内容追加） | 任意 token 写 `refs/worklog/W-01`；`git -c user.name=bob …` | 承认这是程序性评审；或按 principal 分 ref / 只由 Leader 代录；产物路径内容寻址、不可覆盖 |
| 5 | Critical | 任何写者能预创建/投毒工作项记录：`create` 未限制 | 在 owner 开工前推一条伪造历史与 approve | `refs/worklog/*` 的 create 限 Leader；Leader 分配时播种并记录 seed SHA |
| 6 | Important | Leader 读到过期记录：`git fetch origin` 不取 `refs/worklog/*`，fresh checkout 上 `git show refs/worklog/...` 失败 | 已验证 | 克隆时加 `+refs/worklog/*:refs/worklog/*`；`log` 读 `origin/…` 前显式 fetch |
| 7 | Important | CI 自报且绑错对象；GitHub Actions 读不到 `refs/worklog/*`，无法产生所需 CI 提交 | §3 CI 的 `Commit:` 可指任意 SHA | CI 绑最终 `M`；CI 从 walgit 实例克隆并带自己的 token；Leader 自己跑门禁 |
| 8 | Important | 合并不落地：步骤停在本地 ff，没有 `git push origin main`；崩溃窗口与多 leader 未定义 | §4 合并步骤 | fetch → 校验 → main-in merge → 重取 → ff → push → 被拒则重置重来；记录 `merge_result` |
| 9 | Important | 检查器被删：交叉评审 §4 曾把 checker/merge wrapper 列为试点必过项，b65014d 改为"不需要 checker"；`log` 输出与退出码未定义 | 文档对比 | 保留一个小检查器（约 150 行）+ 合并包装脚本；`log` 非零退出 |
| 10 | Important | 需求与验收条目消失：4 阶段集无 req 产物，没有东西读 `accept` | §2 阶段表 | 恢复 req 清单与 verify 报告，或删除 accept 并写明"验收 = Leader 判断" |
| 11 | Important | 重开/反馈手工且有损：无 `Supersedes`；发现写在固定路径会被覆盖；无 reply | §5 | 新产物带 `Supersedes`；发现按 `reviews/<stage>-<target-sha>.md` 命名；helper 拒绝覆盖 |
| 12 | Minor | id 语法小写与所有示例（`W-01`）矛盾；APFS 上大小写别名是同一文件 | 已验证 | 示例全小写；helper 规范化；加 macOS 测试 |

## 2. 记录 ref 的完整性（攻击成功）

| # | 严重度 | 攻击 | 复现/依据 | 最小修法 |
|---|---|---|---|---|
| 13 | Critical | 记录单副本、可删除、无归档：默认 clone 无、镜像无；`bundle 'refs/worklog/*'` 是空归档；Leader bypass 删除后 GC 回收 | 已验证 | 记录永不删除；`clone --mirror` 或 `bundle --all` + 清单（record tip、code tips、policy sha、skill 版本），host 外保存并演练恢复 |
| 14 | Important | 删除工作分支后 `Review-Of` 悬空、代码被 GC | 删分支 + `gc --prune=now` 后 `cat-file -e` 失败 | 未合并分支永不删除；删前打归档 ref（如 `refs/worklog/<id>-t-<sha>`）；检查器 `cat-file -e` 每个目标 |
| 15 | Important | `refs/worklog/*` 不匹配嵌套 ref（`refs/worklog/W-01/evil`），可被用来做 fetch DoS（D/F 冲突）；`refs/heads/work/*` 同理 | 已在 stock git 复现；walgit 的 publish 路径不复查 refname | 策略覆盖 `refs/worklog/**` 与 `refs/heads/work/**`；服务端补 D/F 冲突拒绝；试点推嵌套 ref |
| 16 | Important | 并发 append 语义缺口：同文件 last-wins；丢响应重试产生重复 artifact；`fetch --prune` 会删除本地未推的记录 ref；helper 未交付 | 已验证 | 规定算法：fetch 远端 tip → 临时 index 建树 → push `<new>:refs/worklog/<id>` → 再更新本地；有界重试；幂等摘要；永不 `--force` |
| 17 | Important | 页面缺 tree/blob 调用；记录树布局未定义；2 MiB 上限与二进制问题 | `/refs/all`、`/refs/name`、`/commits` 可用，但展示正文还要 tree/blob | 明确文件布局；helper 只收 UTF-8 文本并限大小；页面用 tree/blob 读正文 |
| 18 | Important | 发现性/CI：新克隆看不到记录；GitHub Actions 读不到 | 已验证 | 把 refspec 写进克隆说明；CI 从实例取 |

## 3. 迁移与数据安全（攻击成功）

| # | 严重度 | 攻击 | 复现/依据 | 最小修法 |
|---|---|---|---|---|
| 19 | Critical | D1 冻结不是冻结：薄写 API（`POST …/collab/entries`）与维护者折叠走 WAL，绕过 receive-pack 策略 | 代码路径 | 导出前关闭薄 API、`collab_fold_refs=0`；再装无 bypass 的 `refs/collab/**` 拒绝；用旧 `wg` 与裸 push 实测；记录每线程水位 |
| 20 | Critical | 切换后回滚不可行：新记录只在 `refs/worklog/*`；迁移文档写"导出回 D1 或签名对账卡"，但无导入器、纯 git agent 无 D1 密钥，Phase 3 还会销毁密钥 | 迁移文档 §5 | 写 worklog→`card.md` 导入器并保留 Leader 密钥，或书面接受"回滚即丢失新记录" |
| 21 | Important | 导出 id 与新 id 撞车：D1 线程 id 与新工作项 id 共用 `refs/worklog/<id>` | 设计 | 导出记录加前缀（如 `d1-<slug>`）或维护保留 id 清单 |
| 22 | Important | 逐仓策略默认 allow-all；其他项目共存；"announce"不是门禁 | `policy.rs` | 每个仓安装拒绝规则；D1 读 API 保留一个弃用窗口；每项目排期与签收 |
| 23 | Important | 配置键/托盘/镜像排除未版本化：`collab_fold_refs` 随示例发布且 `deny_unknown_fields`；托盘装了 `wg` 不会移除；镜像排除在仓库外的脚本里 | `walgit.example.toml:187`、`tray-rs/src/skill.rs`、`docs/RELEASE.md` | 键保留为空操作或大版本移除；托盘按标记退役并装新技能；镜像排除进版本化脚本 |
| 24 | Important | 试点与估算不足：缺备份恢复、并发 append、真实拒绝、冻结期写尝试、回滚演练、其他项目、托盘升级演练；Phase 0 未含 `policy.rs` 修复 | 迁移文档 | 补齐演练；给 owner 与工期；D79 现在可用，但 W01–W10 会带来 D74–D78 |

## 4. 没打穿的（可信的部分）

- 自定义 ref 在 walgit 上可用：`validate_ref_name` 接受 `refs/worklog/…`；`/refs/all`、`/refs/name`、`commits?ref=<sha>` 都能解析。
- `policy.json` 的 PUT/DELETE 只限管理员；策略加载失败 fail closed；完整信封示例合法；ff-only + 禁强推可实现。
- 默认 clone 与镜像排除 `refs/worklog/*`；`clone --mirror`、`bundle --all` 可作备份。
- SHA 钉住的 `Review-Of` 在诚实写入前提下能检出过期；代码与记录分离、记录不合并、删掉 gate 代数后的旧失效模式确实消失。
- 按工作项读取的现有端点可用（`/refs/all`、`/refs/name`、`/commits` 带尾注）。

## 5. 给 Owner 的两个取舍（不是技术细节）

1. **评审独立性不可验证**：所有 agent 共用一个实例，任何写者都能伪造"另一个人"的 approve。要么接受"程序性评审 + Leader 确认"，要么上按 principal 的 ref 或签名提交（另一个项目）。
2. **记录单副本**：记录只在实例上，必须有一个 host 外备份任务；否则实例丢，记录就丢。

## 6. 如果继续，最小修法清单

1. 目标 = 最终 tip（main-in merge 之后）；评审与 CI 都绑它；后续任何提交使评审失效。
2. 判决规则：每目标最新一条评审生效；request-changes 阻断。
3. 记录 ref 的 create 限 Leader；评审按 principal 分 ref，或只由 Leader 代录；承认这不是身份校验。
4. 小检查器（约 150 行）作为合并前置；`log` 输出判决并非零退出；合并包装脚本做 fetch/校验/main-in merge/重取/ff/push。
5. 记录永不删除；备份用 `clone --mirror` 或 `bundle --all` + 清单；删工作分支前先打归档 ref。
6. 策略覆盖 `refs/worklog/**` 与 `refs/heads/work/**`；服务端补 D/F 冲突拒绝；试点推嵌套 ref。
7. helper 交付并规定：临时 index 建树、保留父树、拒 `..`/绝对路径/二进制/超限、push 失败非零、有界重试、幂等摘要。
8. 迁移：先关薄 API 与折叠，再装无 bypass 的 D1 拒绝；回滚要么写导入器并保留 Leader 密钥，要么书面接受丢失；导出 id 加前缀；逐仓装策略；试点补备份/并发/拒绝/冻结/回滚/跨项目/托盘演练。
9. 需求与验收：恢复 req 清单与 verify 报告，或删掉 accept 并写明验收 = Leader 判断。

## 7. 对 3e0745b 的差异（对方在本记录写成后推出的修订）

已在 `3e0745b` 修掉：WebUI 的 `resolve_rest` 只解析分支/标签，文档不再声称记录 ref 可直接浏览（页面需专门页面或改 `resolve_rest`）；记录改为 fetch 到 `refs/remotes/origin/worklog/*`，不覆盖本地未推的 ref；id 语法允许示例里的 `W-01`；写明两 ref 推送一条命令但不原子；人类阅读路径显式给出。

仍成立（本记录 §1–§3 的全部 Critical/Important）：评审目标仍是"最后一个 `Stage: implement` 提交"而不是最终 tip；没有"最新判决"规则；评审独立性是自由文本、且可预创建/投毒记录；记录无归档/备份、删分支后 `Review-Of` 悬空；`refs/worklog/*` 不匹配嵌套 ref（D/F 洞）；helper 未交付且语义未定；迁移侧薄 API/折叠绕过冻结、回滚丢失新记录、导出 id 撞车、逐仓策略默认 allow-all。

## 8. Owner 决定（2026-12-11）

**接受"程序性评审 + Leader 确认"。** 即：评审是建议，合并门禁是 Leader 本人；不追求评审身份的可验证性。

落到文档与流程上的含义：

1. 文档不再把评审写成"验证/独立证明"，改写为"评审是建议，Leader 确认后合并"；页面上的状态用 "reviewed by（声明）" 而不是 "verified"。
2. 仍然保留三条规则，因为它们定义 Leader 要看什么：目标恒为最终 tip（main-in merge 之后）、每个目标只认最新判决、记录 ref 由 Leader 创建/播种（防止预创建投毒）。
3. 检查器与合并包装从"必需"降为"推荐辅助"：它们只是把 Leader 本要做的检查算一遍，减少手误；不替代 Leader 的决定。
4. CI 提交是自报；Leader 合并前自己跑门禁。
5. 记录单副本的外部备份仍列为迁移必做项（`clone --mirror` 或 `bundle --all` + 清单），除非 Owner 明确放弃。
