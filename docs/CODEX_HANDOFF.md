# NaviRadio — Codex project handoff

Last checked against GitHub: 2026-12-15 UTC. Re-check live status before relying on this note.

## Repository
- Repository: BrunoNayrb/bruno-haos-apps (default branch: main).
- Add-on: naviradio/; Rust package: naviradio/Cargo.toml; main app: naviradio/src/main.rs; genre module: naviradio/src/genre_discovery.rs.
- Add-on config observed on main: naviradio/config.yaml, version 0.3.0. Cargo package version observed: 0.3.0.
- Image: ghcr.io/brunonayrb/haos-naviradio. HAOS Ingress port 8099; standalone listener port 8093.
- Changelog shown by HAOS is naviradio/CHANGELOG.md.

## GitHub state observed 2026-12-15
- PR #1 merged: stabilized genre classification and scan persistence; removed fuzzy genre prefix/suffix inference, applied absolute 0.55 similarity floor, left unused tracks.cluster empty, made required scan writes fail closed, and added tests.
- PR #2 merged: Stage 1 dynamic genre discovery, SQLite metadata/evidence persistence, conservative genre families, diagnostics, and tests.
- PR #3 merged: made read-only /api/admin/genre-model available on both Ingress/admin and normal public listeners; other admin routes remain restricted.
- PR #4 was OPEN when checked: title 'Bump NaviRadio add-on version to 0.3.1'; intended to change only naviradio/config.yaml from 0.3.0 to 0.3.1. Check current status before touching version metadata.
- Latest main commit observed: cf70a66, 'NaviRadio: expose genre diagnostics through public listener'. Stage 1 commit: 463f2df.
- A merged PR or successful build does not prove the image was published, HAOS refreshed its repository index, or the installed add-on updated. Verify each separately.

## Product goal and user priorities
NaviRadio creates radio stations from a Navidrome library. The central problem has been unreliable genre grouping that mixed unrelated styles/artists. The user wants explainable stations grounded in actual file tags.
- A track can have multiple genre tags and belong to multiple matching genre stations.
- Preserve raw/original tags. Derived filtering must not destroy source metadata.
- Suppress a broad tag only for a track that also has a narrower tag, and only when the library-derived relationship is sufficiently supported.
- Do not infer relationships from genre-name similarity or a hardcoded universal taxonomy.
- Genre families must be conservative; a single weak bridge must not chain unrelated styles together.
- Avoid unrequested changes to playback, Navidrome integration, favorite lists, station icons, user accounts, or existing stations.

## Stage 1 implementation reported by merged PR #2
- Genre labels are discovered from tags actually present in Navidrome.
- Relationship evidence uses same-track co-tags, Navidrome sonic-neighbour track pairs, and shared artists.
- A broad tag is inferred only when its track set strictly contains the complete track set of a narrower tag; suppression applies only when both tags are present on the same track.
- Genre families use conservative complete-link clustering.
- SQLite stores raw track genre metadata, normalized per-track genres, genre nodes, and relationship evidence using additive tables.
- A read-only /api/admin/genre-model endpoint reports discovered styles, families, and relationship evidence.
- Existing scanner and playback pipeline remain; PR description says no audio model, external AI service, new container, or new dependency was added.
Treat this as a summary, not a substitute for reading the current source and tests.

## Prior design decisions to preserve unless the user changes them
- Artist station fringe matching should require evidence across at least three distinct source tracks by the seed artist; do not count repeated matches from one source track as independent confirmations. Verify current implementation.
- Station explanations belong in station_reasons, not tracks.cluster. Prior review found tracks.cluster was written but not read by the player; verify call sites before changing.
- A station-reason API should follow existing /api/stations/:id/... route conventions and include the existing authentication guard.
- Do not delete reason rows at scan start. Replace reason data consistently with station data only after successful scan work.
- Do not add mood stations unless getSonicSimilarTracks actually supports the required signal and the user approves.

## Environment and operational constraints
- User runs NaviRadio as a HAOS add-on; HAOS and internal services are behind Nginx reverse proxy. User has used Cloudflare/Let's Encrypt.
- User prefers no Docker, exact actionable instructions, staged work, and no speculative refactoring.
- Treat SQLite DB, stations, favorites, icons, accounts, settings, and music files as valuable user data. Never delete music or perform destructive DB changes.
- Do not deploy to HAOS or claim something is deployed without explicit authorization and verification.

## Immediate next step
First verify PR #4 and current CI/image publication status. Then inspect the actual /api/admin/genre-model response via the user's existing NaviRadio panel/reverse-proxy URL and evaluate Stage 1 results before proposing Stage 2. The user's add-on panel URL is https://ha.lonecraft.net/app/75b332ab_naviradio. Do not assume proxy path behavior; inspect route registration and proxy behavior before recommending Nginx edits.

Do not start Stage 2 automatically. Ask the user to review the Stage 1 findings and approve the next specific task.