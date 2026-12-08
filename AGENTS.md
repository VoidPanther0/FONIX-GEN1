# Fonix AI — Agent Development Guide

This file is the canonical repository contract for Claude Code, OpenCode, Codex, Antigravity and other coding agents. `CLAUDE.md` imports this file; keep tool-specific instructions there only when genuinely required.

## Product direction

Fonix is an AI-first personal desktop and mobile assistant with a web control plane, extensible agents, skills, MCP connectors, voice and user-approved device automation. The product should feel like a capable Jarvis-style assistant while remaining transparent, secure, lightweight and controllable.

The public website is a separate Astro application (`Fonix Ai Webside/`). The desktop application currently contains Electron-era code and React/Vite UI. Neon integration is present in the current codebase, but neither a complete Tauri migration nor a complete cloud architecture should be assumed to exist until code and tests prove it.

## Read first

1. `roadmap.md` — authoritative phased product roadmap, dependencies and completion gates.
2. `README.md` — current repository entry point and commands; update it when verified commands or architecture change.
3. `docs/FEATURES.md` — existing feature inventory; verify source before relying on its status.
4. The nearest package-level instructions and relevant source files for the task.
5. Relevant tests, migrations, CI workflows and configuration before changing behavior.

## Non-negotiable engineering rules

- **Evidence before claims:** inspect the implementation, not just labels, mock screens, comments or roadmap promises.
- **One phase at a time:** do not start a dependent roadmap phase until the previous phase's exit criteria pass. A UI-only implementation is not a completed feature.
- **Reuse, repair, then extend:** search for existing components, services, IPC handlers, migrations and tests before adding files. Avoid duplicate implementations and `-new`, `-v2` or similarly named parallel files.
- **Preserve working behavior:** make focused changes, maintain backward compatibility where practical, and document unavoidable migrations.
- **Keep docs honest:** update `docs/FEATURES.md`, this guide and relevant architecture docs when behavior or ownership changes. Mark incomplete integrations as planned, partial or in progress.
- **No fabricated verification:** never claim a build, test, migration, deployment or external integration passed unless it was actually run and its result inspected.
- **Secrets:** never commit API keys, passwords, OAuth tokens, private certificates, database URLs or production credentials. Use environment variables and a secret manager. Rotate any secret found in Git history.
- **No credential harvesting:** never automate sign-ins using a user's email password to scrape provider dashboards, mint unofficial API keys, bypass verification, evade rate limits or reuse accounts. Use official OAuth/API flows, provider-supported free tiers and explicit user consent.
- **User consent for device actions:** file access, shell commands, remote control, startup tasks, browser actions, social posting, purchases and destructive operations require clear permissions, scoped access and confirmation appropriate to their risk. Provide logs, stop controls and revocation.
- **Client/server boundary:** do not put privileged secrets or authorization decisions in the client. Cloudflare services may own authentication, policy, orchestration, billing and synchronization; the desktop/mobile client must still perform device-local work when required. Never claim a client app is impossible to crack.
- **Neon is the primary database direction:** use Neon Postgres for durable relational application data unless a documented decision changes this. Keep schema changes in versioned, reviewed migrations. Separate pooled runtime connections from direct migration connections. Do not assume a Neon feature is configured merely because an SDK is installed.
- **Cloudflare is the cloud platform direction:** use Workers for authenticated APIs and suitable orchestration, with other Cloudflare services only where justified. Keep provider credentials server-side and isolate each user's data.
- **Astro website stays Astro:** website pages, SEO, content and marketing integrations belong in the existing Astro website project. Do not create a second unrelated website stack.
- **Desktop migration is gated:** the current root package still declares Electron. Do not describe Fonix as Tauri until the Tauri runtime, IPC bridge, packaging, updater and supported platform builds have passed migration gates. Keep Python engines as sidecars until a tested replacement exists; Rust may host native functionality without forcing a risky rewrite of every Python capability.
- **Third-party code:** inspect licenses, attribution requirements, security posture and provenance before adapting OpenClaw or any other project. Do not copy proprietary UI, assets, text or code. Keep a third-party notices and license inventory.
- **Open source governance:** contributions may be submitted by anyone, but changes are not automatically trusted. Require automated checks, AI-assisted review as a supplement, human maintainer approval, security review for sensitive changes and signed/reproducible release practices.

## Implementation workflow

1. Confirm the requested behavior and identify its roadmap phase.
2. Inspect the current branch, working tree, existing implementation, related docs and tests.
3. Trace the full path: UI → client bridge/API → service/backend → database/provider → returned UI state.
4. Write or update tests for the behavior and relevant failure paths.
5. Implement the smallest coherent change. Do not build decorative UI that implies unavailable functionality.
6. Run focused tests, type checks, lint, build and security checks available for the touched package.
7. Test migrations against a disposable/test Neon database, never production by default.
8. Inspect logs and the final diff. Update docs and feature status.
9. Report exactly what changed, commands run, results, known gaps and the next blocked dependency.

## Feature status contract

Use only these states in docs and UI:

- **Planned:** not implemented.
- **In Progress:** implementation exists but one or more acceptance checks are missing.
- **Blocked:** work cannot safely proceed because a dependency or decision is unresolved.
- **Implemented, Unverified:** code exists but required tests or real integration checks have not passed.
- **Verified:** end-to-end acceptance criteria and regression checks pass in the stated environment.
- **Deprecated:** still present for compatibility but not the supported path.
- **Removed:** deleted and migration/compatibility impact handled.

Never mark a feature Verified because its screen renders, a prompt was sent, a mock returned data, or a unit test covers only a helper.

## Completion gate

A task is complete only when:

- The intended user flow works end to end.
- Loading, empty, permission-denied, timeout, offline, rate-limit and error states are handled where relevant.
- Authentication, authorization, data isolation and secret handling are checked.
- Relevant automated tests and build checks pass.
- Existing behavior has no known regression from the change.
- Documentation and feature status match the implementation.
- The final report states test evidence and any remaining limitations.

## Branch and release policy

- `main`: stable, reviewed release candidate only.
- `beta`: integrated features undergoing broader testing.
- `experiment/*`: isolated prototypes and risky investigations.
- Promote changes through pull requests and CI; do not merge directly to a release branch without required checks.
- A release must have versioned notes, migration/rollback guidance, tested artifacts and a known-good previous version.
