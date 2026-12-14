# Contributing

动手前先读 [AGENTS.md](AGENTS.md)（协作框架）与 [docs/CHARTER.md](docs/CHARTER.md)（项目章程：角色、派工、验收、合并）
以及 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)（架构：约束、WAL、原则）—— 本文件只是路标。

## 环境

- 需要 stable Rust 工具链（`rustup` 默认即可，不再锁定版本）；还需 `protoc`、`git ≥ 2.46`；web UI 需要 `node 24 + pnpm`。
- 一键环境：`nix develop`（flake.nix），或按 README 的 Platforms 段落自备。
- Windows 原生可编译可测（NTFS 卷 + Developer Mode）；容器仍是推荐部署形态。

## 流程

主仓在 walgit（`origin = http://127.0.0.1:8081/gqf2008/walgit.git`），GitHub 只做镜像与发布。
工作项是 git-native 的：代码在 `feat/<id>`，记录在 `refs/issues/<id>`，消息在
`refs/inboxes/<principal>`，注记在 `refs/notes/*`（见 `skills/workflow/SKILL.md`），
不再走 GitHub 的 label/PR 流程。

1. 从记录开始：Leader 用 `scripts/work-record.sh append <id> card` 建工作项（同类同机制 ≥3 条合并为一个批次 + checklist）。
2. 在 worktree/分支上开发（基于 `origin/main`），不在 main 直接改；证据用 `artifact`/`verify` 追加到记录。
3. 自跑门禁：`just warnings && just clippy && just test`（当前 clippy/warnings 有预存债务，
   见跟踪 issue —— 增量必须为零）；smart HTTP 改动加 `just e2e`。
4. 实现完 push 分支，并用 `review` 记录请另一位 principal 审查（钉住目标 sha）。
5. 本地合并进 main 并 `git push origin`，随后记 `accept`；清理合并分支（worktree 保留，D62）。

## 提交

Conventional Commits（`feat|fix|chore|docs|refactor|test|perf(scope): 描述`），一个提交一个逻辑变更，
信息说"为什么"。

## 发布

- 版本语义化（semver）：`v<major>.<minor>.<patch>`；在 walgit 侧打 tag 并 push `origin`，**再手动
  `git push github main` + `git push github v<major>.<minor>.<patch>`** 把主分支与 tag 推到 GitHub——
  发布由 GitHub Actions 统一执行，tag 到不了 GitHub 就没有 release（docs/DECISIONS.md D57）——然后 `release.yml`
  触发（构建 linux/windows/macOS 产物、从 Conventional Commits 生成 changelog、挂到 GitHub Release）。
  镜像脚本不在发布路径里（其它分支不推，GitHub 只收 main 与 release tag）。
- 发布本身是一个工作单元：开 `batch` issue 列发布清单（里程碑 `v0.1` 是首个目标）。
- 里程碑与批次的关系：一个里程碑一个版本，issue 挂里程碑表示"进这个版本"。
