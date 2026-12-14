# CLAUDE.md

@AGENTS.md

读入上面这份通用协作框架后遵守它；**本仓的项目协作章程是
[`docs/CHARTER.md`](docs/CHARTER.md)**（角色、派工、验收门禁、tracker 约定、
D1–D78 决定链的引用），与本框架冲突时以章程与全局规则为准。本文件只是入口指针，
规则一律不改写在这里。
当前已知与规则不符的现实（agent 不要误判）：

- 宿主不提供 MCP 端点、也没有 `[mcp]` 配置（D72）：仓库读取走 git；协作是
  git-native（代码 `feat/<id>`、记录 `refs/issues/<id>`、消息
  `refs/inboxes/<principal>`、注记 `refs/notes/*`，见 `skills/workflow/SKILL.md`）。
  D1 层与 `wg` 客户端已在 v0.18 移除（D78）；旧配置残留 `[mcp]` 会被忽略并告警，
  不影响启动。
- `clippy -D warnings` 工作区门禁已全绿（issue #1 清偿，2026-09-03）；CI 的 clippy
  job 不再是 known-red——ruleset 将其列入 required checks 前，红即该 PR 引入回归、
  按约定阻塞合并。
- e2e 与 sim 套件已在 Windows 上跑通（issue #2 已合并）；CI 的 windows leg 覆盖
  快速层 + server 集成套件 + sim + e2e + web-test 与零 rustc 警告门（各 lane 清单
  单一来源在 justfile：SERVER_TESTS / WILDCARD_TEST_PKGS，完备性守卫
  scripts/suite-guard.sh 推广到全部 crate，issue #137/#141）。
  跑 `just test` 若断言 SPA 资产（api_v1 的 /repos.js）须先 `just web-build`，否则
  占位 web/dist 造成环境性假红。测试偶发红先查 docs/WORKING_RULES.md known-flaky 名单与
  docs/RELEASE.md 的 CI 信号。
