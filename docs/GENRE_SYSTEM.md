# NaviRadio genre discovery — architecture and invariants

This records the current Stage 1 direction, not blanket permission to change code. Verify all details against current source/tests before modifying the implementation.

## Objective
Discover genre labels and relationships from the user's Navidrome library. Avoid a universal hardcoded taxonomy and avoid unrelated styles being grouped through broad labels or chains of weak similarity.

## Evidence signals
Stage 1 relationship evidence consists of: (1) same-track genre co-tags, (2) Navidrome sonic-neighbour track pairs, and (3) shared artists. Keep these signals inspectable and distinguishable in diagnostics.

## Broad-tag inference
A candidate broad tag is inferred only when every track carrying the narrower tag also carries the candidate broad tag, and the broad tag occurs on additional tracks beyond the narrower tag's complete track set. Suppression is local to a track: suppress the broad tag only when that same track also has the narrower tag. Keep original tags stored separately.

Do not infer parent/child relationships from textual prefix/suffix matching, shared words, or general music knowledge. Examples raised during design include Hard Rock/Rock as a possible valid broad/narrow pair, while Jazz Fusion must not suppress Rock merely because some relationship signal exists. These examples are cautions, not hardcoded rules.

## Genre families
Stage 1 uses conservative complete-link clustering to prevent one weak relationship from bridging otherwise unrelated styles. The source observed in this review declares FAMILY_AFFINITY_FLOOR = 0.10. Do not alter thresholds/weights without explaining expected library impact, presenting concrete diagnostic evidence, and adding positive and negative regression tests.

## Persistence
Stage 1 adds SQLite structures including track_metadata (year and raw genre JSON), track_genres, genre_nodes, and genre_relationships. Existing tables/user data should not be dropped. Prefer additive, backward-compatible schema changes; propose a migration plan before any incompatible change.

## Diagnostics and access
The read-only /api/admin/genre-model endpoint reports discovered styles, families, and relationship evidence. PR #3 made it available through both HAOS Ingress/admin and the normal public listener. Other admin routes remain restricted. Use diagnostics to observe real library results before changing the algorithm; do not invent output or assume Nginx forwards every path unchanged.

## Required validation
Run cargo test --manifest-path naviradio/Cargo.toml, cargo fmt --manifest-path naviradio/Cargo.toml -- --check, and cargo check --manifest-path naviradio/Cargo.toml when the environment permits. Report exact commands and actual outcomes. Tests should include co-tag, sonic-neighbour, shared-artist, strict set containment, per-track suppression, unrelated-style separation, bridge resistance, and empty/small/normalized-tag edge cases.