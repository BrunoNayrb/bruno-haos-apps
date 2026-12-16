# NaviRadio — Codex project handoff

**Read `docs/NAVIRADIO_FULL_CONTEXT.md` first.** It is the complete continuity document: project purpose, history, previous failures, technical decisions, exact stopping point, current next task, user constraints, and a ready-to-paste Codex prompt. Do not ask the user to repeat that context.

This shorter file is a quick index. Its earlier snapshot was checked on 2026-12-15; use the full-context document and live GitHub/source state for current facts.

## Repository map
- Repository: `BrunoNayrb/bruno-haos-apps`; default branch `main`.
- Add-on: `naviradio/`.
- Rust package: `naviradio/Cargo.toml` (`ha-naviradio`, edition 2021).
- Main app: `naviradio/src/main.rs`.
- Genre discovery: `naviradio/src/genre_discovery.rs`.
- Add-on metadata: `naviradio/config.yaml`.
- Changelog: `naviradio/CHANGELOG.md`.
- Image: `ghcr.io/brunonayrb/haos-naviradio`.
- Ports observed in config: HAOS Ingress 8099; standalone listener 8093.
- User's existing NaviRadio panel: `https://ha.lonecraft.net/app/75b332ab_naviradio`.

## GitHub PR timeline (snapshot; refresh before acting)
- PR #1 merged: genre classification and scan persistence stabilization.
- PR #2 merged: Stage 1 dynamic genre discovery.
- PR #3 merged: read-only `/api/admin/genre-model` on public and Ingress/admin listeners.
- PR #4 was open: version bump from 0.3.0 to 0.3.1 in `naviradio/config.yaml`.
- PR #5 is the draft documentation handoff branch `codex/naviradio-handoff`.

## Core requirements
- Genre stations derive from actual Navidrome file tags; tracks can have multiple genre tags.
- Preserve raw tags. No hardcoded genre taxonomy or name-based parent/child inference.
- Suppress a broad genre only on the same track that also has a narrower genre and only with reliable library-derived evidence.
- Keep genre families conservative; avoid weak bridge chaining.
- Station explanations use a separate reasons table, not `tracks.cluster`; do not delete explanations at scan start.
- Artist-station fringe matches require corroboration from at least three distinct source tracks (verify implementation).
- No unsupported mood stations, external AI/audio models, new containers, or unapproved dependencies.
- Preserve playback, existing stations, favorites, icons, accounts, settings, and all user data.

## Immediate next task
Audit current PR/version/build/image status; verify what is actually installed in HAOS; reach the read-only genre diagnostic endpoint; inspect actual library-derived output; report concrete errors and a small proposed next step. **Do not start Stage 2 until the user reviews the results and approves.**

## Working agreement
The user wants accurate, implementation-level answers, exact actionable steps, no speculative refactoring, no Docker requirement, no destructive changes, and one tested stage at a time. Never claim a build/release/deployment succeeded without verification.