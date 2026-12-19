# Codex — start here

This is an ongoing NaviRadio project. Do not make the user explain the project again. The complete context, history, decisions, and immediate next task are recorded in `docs/NAVIRADIO_FULL_CONTEXT.md`.

## Read first
Read these files completely, in this order:
1. `AGENTS.md`
2. `docs/NAVIRADIO_FULL_CONTEXT.md`
3. `docs/CODEX_HANDOFF.md`
4. `docs/GENRE_SYSTEM.md`

The full-context document contains the direct cutover prompt and is the main continuity reference.

## Current stopping point
We stopped after merging Stage 1 dynamic genre discovery and adding the read-only `/api/admin/genre-model` diagnostic endpoint. The next job is to verify the actual Stage 1 results against the user's Navidrome library—not to start Stage 2.

The user's existing NaviRadio panel URL is:
`https://ha.lonecraft.net/app/75b332ab_naviradio`

The panel URL is valid. PR #3 specifically exposed the read-only diagnostic endpoint on the normal public listener as well as the HAOS Ingress/admin listener so the user could inspect diagnostics through the existing route without Nginx changes or an Ingress token. Verify the exact path/URL against current route registration and frontend behavior.

## First task — read-only audit only
1. Check current Git status, branch, recent commits, and open PRs.
2. Verify PR #4 (0.3.1 add-on version bump) and PR #5 (this handoff).
3. Inspect CI workflows and latest runs. Distinguish PR checks from GHCR image publication.
4. Inspect the current add-on config, Cargo version, changelog, and published image tags.
5. Read the current genre-discovery implementation, database migrations, route registration, and tests.
6. Determine how the user can safely reach `/api/admin/genre-model` through the existing panel URL.
7. Report the exact current state and the next evidence needed to evaluate genre grouping.

Do not modify code, merge PRs, bump versions, alter workflows, touch the database, change Nginx, or deploy anything during this initial audit. Do not start Stage 2. Ask for diagnostic output only if it cannot be retrieved through the repository or an available authorized integration.
