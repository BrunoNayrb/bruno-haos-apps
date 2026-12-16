# Codex — start here

1. Read AGENTS.md, docs/CODEX_HANDOFF.md, and docs/GENRE_SYSTEM.md.
2. Inspect current branch, git status, recent commits, and open PRs. Handoff notes were checked 2026-12-15 and may be stale.
3. Verify whether PR #4 (0.3.1 add-on version bump) is still open or has merged. Do not duplicate it.
4. Read naviradio/src/main.rs, naviradio/src/genre_discovery.rs, naviradio/Cargo.toml, naviradio/config.yaml, and naviradio/CHANGELOG.md as needed.
5. During the initial review, do not modify code, versions, workflows, database schema, or deployment configuration.

## Initial task
Prepare a concise technical report for the user covering: what Stage 1 actually does in current code; relevant SQLite tables and routes; existing tests and whether they pass; PR #4 and CI/image/release status; what /api/admin/genre-model returns and how it can be reached through the existing app URL; and any discrepancies between this handoff, PR descriptions, and source.

Do not begin Stage 2 or make changes until the user reviews the report and explicitly chooses the next task.

## User priorities
Reliable, explainable genre classification; preserve existing behavior and user data; show implementation and tests, not just theory; one stage at a time. No speculative refactoring, destructive changes, or unapproved deployment.