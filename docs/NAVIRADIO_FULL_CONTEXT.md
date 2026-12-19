# NaviRadio — complete project context for Codex

> This is the continuity document for the ongoing NaviRadio development project. Read it before asking the user to repeat background. It consolidates project goals, historical failures, design decisions, current GitHub state, next task, and working preferences.
>
> Last GitHub review: 2026-12-16 (UTC). Historical design notes may predate current code; always verify implementation before editing.

## 1. Current handoff: where the previous work stopped

The immediate work was Stage 1 of making genre classification reliable. Stage 1 code has been merged to `main`, and a read-only diagnostic endpoint was added and merged so the actual discovered genre model can be inspected through the user's existing NaviRadio access path.

**The next task is NOT Stage 2 implementation.** It is:
1. Check the current status of PR #4 (the 0.3.1 add-on version bump) and its CI/image publication.
2. Make sure the user can access the diagnostic endpoint through the running HAOS add-on.
3. Inspect the actual diagnostic output from the user's Navidrome library.
4. Compare the output to the user's expectations and identify concrete false positives/negatives.
5. Report findings and propose a narrowly scoped next step. Do not modify the algorithm until the user approves.

The user explicitly asked to finish Stage 1, get it running, and test it before moving on. A successful GitHub merge or CI run is not proof that the new image is published, Home Assistant has detected the new version, or the installed add-on is running that code.

### Current URLs and repo state
- Repository: https://github.com/BrunoNayrb/bruno-haos-apps
- User's NaviRadio HAOS panel: https://ha.lonecraft.net/app/75b332ab_naviradio
- Diagnostic endpoint path introduced by PR #3: `/api/admin/genre-model`
- Default branch: `main`
- Handoff branch: `codex/naviradio-handoff`
- Handoff draft PR: https://github.com/BrunoNayrb/bruno-haos-apps/pull/5
- Version PR: https://github.com/BrunoNayrb/bruno-haos-apps/pull/4

The user corrected an earlier assistant mistake: the panel URL above is valid and opens NaviRadio. Do not tell the user that `/app/75b332ab_naviradio` is a 404 or that they must append an Ingress token. The panel stays on that URL. PR #3 was specifically created to make the read-only diagnostic route available on the public listener as well as Ingress/admin, so the user could inspect it through the existing URL without Nginx changes or an Ingress token.

## 2. Product purpose and intended experience

NaviRadio is a self-hosted radio-station generator using the user's Navidrome music library. The goal is to create useful, coherent, explainable stations from the user's own music collection—not to import streaming playlists or outsource taste/classification to a black-box AI service.

The key quality issue is genre grouping. Earlier classification was too broad and sometimes musically nonsensical. The desired system should use the library's actual file metadata and available Navidrome sonic-similarity data, preserve evidence for why a track belongs, and avoid silently forcing all tracks into broad generic buckets.

The user wants stations that reflect real musical styles. A track can carry multiple valid genre tags and should be eligible for multiple genre stations. A station should not become a grab-bag just because artists share a broad label or a weak similarity connection.

## 3. Historical problem statement and examples

The previous AudioMuse-based analysis/classification was considered poor:
- Oliver Tree was being classified as grunge or otherwise grouped with grunge/rock-oriented artists such as Linkin Park and Foo Fighters.
- Queen could appear mixed into stations with Oliver Tree.
- Too much of the library ended up in Rock.
- Broad or weakly related styles were being blended rather than kept distinct.

These are examples of the kind of bad result the user wants to eliminate. Do not hardcode special-case rules for these artists. Use them as regression examples when real diagnostic evidence and test fixtures can be constructed.

The user has also considered different code proposals and explicitly compared ChatGPT's suggestions with Grok's suggestions. They want implementation-level reasoning, not a theoretical list of ideas. Explain exactly which module, data flow, route, query, and tests will change before proposing a substantial implementation.

## 4. Genre system requirements and non-negotiable design direction

### Source of truth
- Use actual genre tags stored on Navidrome tracks as the source for genre stations.
- Support multiple tags on a single file; do not reduce every track to one genre.
- Preserve the original/raw file tags in storage. Normalization and effective-tag filtering must be derived views, not destructive edits to the source metadata.
- Do not introduce a curated universal genre list or hardcoded genre parent/child hierarchy.
- Do not infer genre parentage from string prefix/suffix, shared words, or broad music knowledge alone.

### Broad and narrow genre handling
The design goal is to avoid a track appearing redundantly in both a broad genre station and a more specific child station when the library evidence supports that distinction. However, suppression must be conservative and local to the individual track.

- A broad tag may be suppressed for one track only if that same track also has the narrower tag.
- The system must have strong library-derived evidence that the narrower tag is a true subset/style within the broad tag.
- A relationship inferred from some tracks must not cause broad tags to be removed from unrelated tracks that do not carry the narrower tag.
- A true pair such as Hard Rock/Rock was discussed as a plausible broad/narrow case.
- Jazz Fusion must not suppress Rock simply because a loose relation/evidence path happens to connect them.
- Alternative vs Indie Pop/Electropop and Punk vs Pop Punk were identified as ambiguous cases requiring careful evidence, not assumptions.
- A candidate broad tag should not be inferred merely because two genres co-occur sometimes. Stage 1's reported strict set-containment rule is intentionally stronger.

### Genre families
- Genre families are for grouping related genre labels in a controlled way, not for erasing their individual identity.
- Weak graph bridges must not chain otherwise unrelated genres into one family.
- Stage 1 uses conservative complete-link clustering (verify exact implementation and thresholds).
- Decade groupings/families were also part of the earlier design discussion; inspect current code and do not assume all decade-family behavior is identical to genre-family behavior.

### Sonic similarity
- Navidrome's `getSonicSimilarTracks`/sonic-neighbour capability may provide evidence for style relationships or artist stations, but do not treat it as a universal genre classifier.
- No external audio analysis model, AI service, cloud classification service, or extra container should be added without explicit approval.
- Do not add mood stations unless the current API actually exposes a reliable supported mood signal and the user approves the feature.

## 5. Stage 1 — what was merged

PR #2, “NaviRadio Stage 1: dynamic genre discovery”, merged on 2026-12-15. Its PR description says it:
- Adds a dedicated `genre_discovery` module.
- Discovers genre labels from Navidrome track tags; no genre names or hierarchy are hardcoded.
- Builds relationship evidence from same-track genre co-tags, Navidrome sonic-neighbour pairs, and shared artists.
- Infers a broad tag only when its track set strictly contains the complete track set of a narrower tag.
- Suppresses the broad tag only on tracks that also carry the narrower tag.
- Uses conservative complete-link clustering for decade-family grouping so a weak bridge cannot chain unrelated genres together.
- Persists original genre metadata, normalized per-track genres, genre nodes, and relationship evidence in SQLite.
- Adds `/api/admin/genre-model` to inspect discovered styles, families, and relationship evidence.
- Adds tests for sonic discovery, co-tag relationships, inferred broad-tag suppression, and bridge-resistant family clustering.
- Uses additive tables; does not drop existing tables/user data.
- Leaves the existing Navidrome scanner and playback pipeline in place.
- Adds no audio model, external AI service, new container, or new dependency.

This is the PR's declared behavior. Codex must read the merged implementation and tests to confirm details, actual thresholds, SQL transactions, normalization, and whether every item is complete. Do not treat PR prose as a substitute for source inspection.

### Earlier stabilization PR
PR #1, “Stabilize NaviRadio genre classification and scan persistence”, merged before Stage 1. It:
- Removed fuzzy genre prefix/suffix inference from decade-family classification and used the explicit hierarchy that existed at that point.
- Removed a relative similarity cutoff so an absolute 0.55 threshold was applied consistently.
- Left the unused `tracks.cluster` field empty.
- Made required scan writes fail closed so errors roll back station/reason replacement.
- Added Rust tests for genre suppression, decade-family labels, and similarity filtering.
- Added Rust test execution to PR validation.
- Kept image builds/publication separate from PR validation.

PR #2 then replaced the curated genre parent/child taxonomy for genre discovery with library-derived relationships. Be careful not to describe PR #1's intermediate hierarchy as the final Stage 1 architecture.

### Diagnostic endpoint PR
PR #3, “NaviRadio: expose genre diagnostics through public listener”, merged on 2026-12-15. It:
- Registers read-only `/api/admin/genre-model` on both HAOS Ingress/admin listener and normal public listener.
- Keeps configuration, rescanning, scan-status, and user-management routes restricted to admin listener.
- Was specifically intended to let the user inspect Stage 1 through their existing panel/reverse-proxy URL without changing Nginx or obtaining an Ingress token.
- Its PR description says CI runs existing Rust tests and build checks.

## 6. Important architecture and data-model decisions from earlier reviews

These points arose from detailed prior design discussions. Confirm them in current source before changing anything.

### `tracks.cluster` is not the station explanation store
The user explicitly corrected a prior assistant review: `tracks.cluster` is written but never read by the player. The player uses each station's own track list. Therefore a later station overwriting that one column does not itself change which tracks play. Keep this distinction clear; do not repeat the earlier incorrect criticism.

However, do not use `tracks.cluster` for new station state or explanations. The agreed direction is a separate reasons table.

### Station inclusion reasons
- Store why a track was included in a station in a dedicated `station_reasons` table (verify exact current schema/name).
- A station-reason API should follow the existing route style, e.g. `/api/stations/:id/...`, not invent a different route convention.
- Include the existing `is_authenticated` check/guard as appropriate.
- The player uses the station's own track list; reasons are explanatory metadata, not the player queue's source of truth.
- Deleting reason rows at scan start was considered unsafe. A failed/incomplete scan must not leave the user's last good station set without its explanations.
- Prefer transactionally replacing reasons alongside the station data after successful scan work. Preserve last-known-good data if the scan fails.

### Artist station fringe matching
The user preferred requiring corroboration from at least three different source tracks by the seed artist before accepting fringe/similar-track matches. A source-track map should be used so three similar results from one seed track cannot be miscounted as three independent confirmations. Verify exact implementation and tests before modifying.

### Mood stations
Do not build mood stations unless the current `getSonicSimilarTracks` API genuinely supports a useful mood signal. User explicitly rejected adding unsupported mood logic.

## 7. Repository and runtime map

Known paths and facts from GitHub:
- Repository: `BrunoNayrb/bruno-haos-apps`
- Add-on folder: `naviradio/`
- Rust package manifest: `naviradio/Cargo.toml`
- Main application source: `naviradio/src/main.rs`
- Genre discovery source: `naviradio/src/genre_discovery.rs`
- Add-on metadata: `naviradio/config.yaml`
- Add-on changelog: `naviradio/CHANGELOG.md`
- Image: `ghcr.io/brunonayrb/haos-naviradio`
- HAOS Ingress port observed in config: 8099
- Standalone listener port observed in config: 8093
- Cargo package observed: `ha-naviradio`, Rust edition 2021
- Main branch version observed during prior check: 0.3.0 in config and Cargo manifest.

The user's HAOS setup is managed in a browser. Nginx is the reverse proxy for internal IP services; Cloudflare and Let's Encrypt are also used. Do not assume the external path is the same as a direct local API path. Inspect route registration and actual proxy behavior before recommending configuration changes. Do not make the user change Nginx when PR #3 was specifically meant to avoid that.

## 8. GitHub pull-request timeline and release status

As checked 2026-12-16:
- PR #1 — merged: Stabilize NaviRadio genre classification and scan persistence.
- PR #2 — merged: NaviRadio Stage 1: dynamic genre discovery.
- PR #3 — merged: NaviRadio: expose genre diagnostics through public listener.
- PR #4 — OPEN: “Bump NaviRadio add-on version to 0.3.1”. Intended to change only `naviradio/config.yaml` from 0.3.0 to 0.3.1 so Home Assistant can detect the release containing the public diagnostic endpoint.
- PR #5 — OPEN DRAFT: “Add NaviRadio Codex handoff and repository instructions”. Documentation-only branch `codex/naviradio-handoff`; adds `AGENTS.md`, `docs/CODEX_HANDOFF.md`, `docs/GENRE_SYSTEM.md`, and `docs/CODEX_START_HERE.md`. A more comprehensive version of this document is being added as part of the same handoff branch.

Observed main commit before PR #5: `cf70a66`, “NaviRadio: expose genre diagnostics through public listener”. Stage 1 commit: `463f2df`.

**Important release distinction:** PR CI does not publish HAOS images. The Stage 1 PR description states images are published only on a push to `main`, not from a PR. Verify the actual GitHub Actions workflow and GHCR tags. Then verify the add-on repository index and installed add-on version in HAOS. Do not claim the user is running Stage 1 merely because PR #2 merged.

## 9. Exact next-work sequence

### Step A — audit live GitHub state
- Refresh PR #4 and #5 statuses.
- Inspect PR #4 CI and whether its version change was merged.
- Inspect the actual workflow definitions and most recent workflow runs.
- Confirm which GHCR image tags exist and which version the add-on config points to.
- Do not change versions or merge PRs as part of this audit.

### Step B — confirm running version
Help the user establish which NaviRadio version is installed/running in HAOS. Be precise about the distinction between add-on repository version, installed add-on version, container image tag/digest, and app-reported version if available. Do not guess.

### Step C — reach diagnostic endpoint
The route is `/api/admin/genre-model`. PR #3 says it is registered on the normal public listener as well as Ingress/admin. Use the existing panel URL and inspect the app's actual frontend/router conventions before telling the user an exact full URL. The endpoint should be read-only. If the first route fails, diagnose the actual status code/response and inspect route registration; do not immediately prescribe Nginx changes or invent query parameters.

### Step D — evaluate real output
Ask the user to provide the actual JSON/diagnostic output only if Codex cannot retrieve it through the app or a permitted connected integration. Interpret actual discovered styles, family membership, relationship edges, evidence counts, and suppressed tags. Compare to the examples in section 3 and the desired rules in section 4. Call out concrete questionable groupings rather than making broad assumptions.

### Step E — report before editing
Provide:
- what the system currently does, based on source and runtime evidence;
- which diagnostic groupings appear correct/incorrect and why;
- any data gaps that prevent a conclusion;
- a proposed small next-stage change with precise files, data flow, and regression tests;
- any risks to current stations, playback, and stored data.

Wait for explicit user approval before implementation. The user wants to validate Stage 1 before proceeding to Stage 2.

## 10. User's development environment and preferences

- Development machine is an Ubuntu desktop/laptop. The user has previously tried Codex on Ubuntu and uninstalled it after authentication/setup trouble; now they are setting up a direct GitHub-to-Codex handoff.
- Main server is a headless Ubuntu Server 24.04.5 LTS system. HAOS is separate; NaviRadio runs as a HAOS add-on.
- User strongly prefers no Docker as a local workflow/deployment requirement.
- User wants browser-based management where possible.
- User wants exact, actionable steps and expects code proposals to be grounded in the actual repository.
- User is cautious about scripts and automated actions that might delete or overwrite data; previous software unexpectedly deleted music-library files.
- User does not want unnecessary duplicate long-lived music folders or automatic music-file deletion.
- User wants one stage at a time: implement, test, inspect results, then decide on the next stage.
- User does not want to pay for an expensive plan merely to continue development; do not make paid-plan upgrades a prerequisite for this project.
- User is technically capable and will run commands, inspect output, and challenge inaccuracies. Do not oversimplify, but do not bury them in irrelevant setup.
- Avoid asking the user to repeat known background. Ask only for genuinely missing runtime evidence (e.g. current diagnostic JSON) after exhausting repo/available-tool inspection.
- Own mistakes plainly. Acknowledge when an earlier assumption was wrong; do not defend or repeat a disproven claim.
- Do not address the user by name.

## 11. Working agreement for Codex

1. Start by reading this entire document plus `AGENTS.md`, `docs/CODEX_HANDOFF.md`, `docs/GENRE_SYSTEM.md`, and `docs/CODEX_START_HERE.md`.
2. Check Git status, branch, current PRs, and latest commit before doing work.
3. Treat current source, tests, workflows, and live GitHub state as authoritative; these notes are context and may be stale.
4. Explain the concrete problem and proposed implementation before substantial changes.
5. Make a focused change; do not combine unrelated cleanup or refactoring.
6. Do not change the user's HAOS installation, reverse proxy, database, or music library without explicit authorization.
7. Never claim a test, build, release, or deployment succeeded unless it was actually run and verified.
8. Run and report the relevant checks, including:
   ```bash
   cargo test --manifest-path naviradio/Cargo.toml
   cargo fmt --manifest-path naviradio/Cargo.toml -- --check
   cargo check --manifest-path naviradio/Cargo.toml
   ```
9. Do not begin Stage 2 until the user has reviewed Stage 1's real diagnostic output and approved the next task.

## 12. First-session prompt

After opening this repository in Codex, use this prompt:

> Read `AGENTS.md`, `docs/CODEX_HANDOFF.md`, `docs/GENRE_SYSTEM.md`, `docs/CODEX_START_HERE.md`, and `docs/NAVIRADIO_FULL_CONTEXT.md` completely. This is an ongoing project; do not ask me to restate the background.
>
> We stopped after merging Stage 1 dynamic genre discovery and adding the read-only `/api/admin/genre-model` diagnostic endpoint. My next goal is to test the actual Stage 1 results against my Navidrome library before approving Stage 2.
>
> First audit the current repository, Git status, main branch, PR #4 (0.3.1 version bump), PR #5 (documentation handoff), CI/workflows, image publication, and current add-on version. Then inspect the current source and tests for the genre discovery module and diagnostic route.
>
> Give me a technical report of what is actually merged, what is actually running/published, how I can reach the diagnostic endpoint through my existing NaviRadio panel URL, and what evidence we need to judge the genre groupings. Do not modify code, merge PRs, bump versions, alter Nginx, touch the database, or deploy anything during this first pass. Do not begin Stage 2. Do not ask me to repeat information already in the handoff.
