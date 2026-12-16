# Instructions for coding agents

These instructions apply to the entire repository. For NaviRadio, read **all** of the following before starting: `docs/NAVIRADIO_FULL_CONTEXT.md`, `docs/CODEX_HANDOFF.md`, `docs/GENRE_SYSTEM.md`, and `docs/CODEX_START_HERE.md`. The full-context document is the continuity record; do not ask the user to repeat background already documented there.

## Before changing anything
- Inspect the current implementation, call sites, tests, Git history, workflows, open pull requests, and `git status`.
- Treat checked-out source and live GitHub state as authoritative. Handoff notes are context, not proof that code or releases are current.
- Do not overwrite, discard, reset, or reformat unrelated user changes.
- Prefer the smallest targeted change that solves the stated problem.

## NaviRadio requirements
- NaviRadio is the Home Assistant add-on under `naviradio/`; its Rust application is in `naviradio/src/`.
- Preserve Navidrome integration, HAOS Ingress behavior, standalone listener, reverse-proxy compatibility, player, stations, and user data unless explicitly asked to change them.
- Do not introduce Docker as a user-facing/local deployment requirement, external AI services, audio-model analysis, or new dependencies without explaining why and obtaining approval.
- Do not add a hardcoded genre taxonomy or name-based genre hierarchy. Use library-derived relationships based on actual metadata and supported sonic-neighbour evidence.
- Preserve original file genre tags. Any effective-tag filtering must be conservative, explainable, and reversible.
- Suppress a broad genre tag only on a track that also carries the narrower tag, and only when a reliable data-derived relationship supports it.
- Do not use `tracks.cluster` as station state or explanation storage. Prior review found it is written but not read by the player; verify call sites before touching it.
- Keep station inclusion explanations in the dedicated reason table; follow existing `/api/stations/:id/...` route conventions and authentication guards.
- Do not delete station-reason rows at scan start. Failed scans must not destroy the last good station/reason state.
- Artist-station fringe matching was designed to require evidence from at least three distinct seed-artist source tracks. Verify current code/tests before changing it.
- Do not add mood stations unless the current Navidrome API supports the required signal and the user approves.
- Do not silently change thresholds, similarity floors, station minimums, genre-family rules, or migrations.

## Safety and compatibility
- Treat SQLite DB, stations, favorites, icons, accounts, settings, and music files as persistent user data.
- Prefer additive, backward-compatible schema changes. Never drop/rewrite existing data as a shortcut.
- Never run destructive SQL, reset a database, delete music files, or deploy to the user's HAOS instance without explicit authorization for that exact action.
- Keep credentials and tokens out of source control, logs, tests, and handoff documents.
- Keep `naviradio/config.yaml`, `naviradio/Cargo.toml`, and `naviradio/CHANGELOG.md` consistent when a release is intentionally prepared.

## Validation
- Run `cargo test --manifest-path naviradio/Cargo.toml`.
- Also run `cargo fmt --manifest-path naviradio/Cargo.toml -- --check` and `cargo check --manifest-path naviradio/Cargo.toml` when possible.
- Add regression tests for changed behavior, including negative cases and edge cases.
- Report exact commands and actual outcomes. Never claim a test/build passed if it was not run.
- PR validation and HAOS image publication are separate; verify workflows and published image tags.

## Working style
- Explain the plan and risks before substantial changes.
- Work one stage at a time. The user wants each stage completed and tested before deciding on the next.
- Do not bundle unrelated cleanup/refactoring with a requested fix.
- Do not claim a change is deployed merely because a branch, PR, build, or image exists. Distinguish merged code, published image, HAOS version detection, and installed add-on update.
- Avoid asking the user to repeat information already in the NaviRadio handoff documents.
