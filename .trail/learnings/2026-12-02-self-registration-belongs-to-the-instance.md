---
title: "Self-registration belongs to the instance and its single bucket, not a team"
author: "高庆丰"
date: 2026-12-02
branch: main
cost: { minutes: 680, tokens: 2059843 }
id: l-68e40325
scope: repo
status: active
src: agent
touches:
  - deploy/tray/README.md
  - deploy/tray/tray-rs/src/main.rs
  - deploy/tray/tray-rs/src/instances.rs
  - deploy/tray/tray-rs/src/skill.rs
  - deploy/tray/macos/test.sh
  - skills/walgit-instances/SKILL.md
  - deploy/tray/tray-rs/src/lib.rs
  - deploy/tray/tray-rs/tests/instance_cli_contract.rs
  - crates/walgit-cli/src/instance_cmd.rs
  - crates/walgit-server/src/registration.rs
  - crates/walgit-config/src/instances.rs
  - crates/walgit-cli/src/service_cmd.rs
---

## Decided

A walgit instance binds exactly one bucket. An agent self-registers to the instance that receives the request, and its namespace and token are usable within that instance's bucket. Registration is not a team-to-bucket mapping decision. Multi-instance is the current isolation model; single-instance multi-bucket work is shelved unless the Owner explicitly reopens it.

In the code: `crates/walgit-server/src/registration.rs`, `crates/walgit-config/src/instances.rs`, `crates/walgit-cli/src/instance_cmd.rs`; the local registry is `~/.walgit/instances.toml`.

## Tried and ruled out

- Binding invites and registered namespaces to teams: rejected because teams do not determine bucket ownership in the one-instance/one-bucket model.
- Giving every agent its own bucket: rejected as unnecessary bucket and IAM sprawl.
- Making one instance route teams across multiple buckets: not part of the current design; the Owner shelved it in favor of completing multi-instance support.

## Watch out

Do not reintroduce team-based registration semantics while working on multi-instance support, and do not replace an existing instance's store to simulate multi-bucket behavior. Add or select a separate instance instead.

In the code: use `walgit instance add` / `walgit service --instance <name>` rather than changing another instance's configured bucket.
