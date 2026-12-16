# NaviRadio pre-AI development plan

This work is being developed in `naviradio-standalone/` on branch
`codex/naviradio-pre-ai-development`. The original `naviradio/` HAOS add-on
directory is not changed by this branch.

## Constraints

- No LLM, external AI service, model download, or new audio-analysis model.
- No Essentia / Discogs-EffNet dependency or model licensing exposure.
- No Docker-based local development requirement.
- No destructive SQLite migrations or changes to music files.
- Existing genre, artist, decade, favorites, icon, account, and playback behavior
  remains the baseline until recommendation output has been inspected.

## Stage 2: persistent track similarity profiles

The current scanner already calls Navidrome's
`getSonicSimilarTracks.view` endpoint and receives scored neighbouring track
IDs. Stage 2 persists this existing signal as a versioned sparse neighbour
fingerprint alongside each track's existing year, artist, and genre metadata.

A profile is not claimed to be a raw audio embedding. NaviRadio does not fetch
or decode audio and does not run a separate AI/audio model. Profiles are
rebuilt transactionally during the existing library scan. If a scan fails,
the previous profile and station data remain available because replacement
happens inside the existing scan transaction.

## Stage 3: deterministic recommendation engine

The first recommendation scorer combines:
- direct Navidrome sonic-neighbour similarity (primary signal);
- weighted overlap between two tracks' neighbour fingerprints;
- genre-tag overlap as a small tie-breaker only.

Genre overlap alone cannot create a recommendation. Results are deterministic,
explain their score components, exclude the seed track, and apply a per-artist
cap to reduce repetitive recommendations.

A diagnostic route exposes ranked candidates for a track without changing the
existing station builder or playback queue:
`/api/admin/recommendations/{track_id}`

This route is mounted only when NaviRadio is running on its admin listener
(port 8099 by default, used by HAOS Ingress). The admin listener is expected to
be protected by HAOS Ingress access controls; it bypasses NaviRadio's ordinary
listener-session check in the same way as the existing admin configuration and
scan routes. The route is not registered on the public listener (port 8093).

Optional query parameters:
- `limit`: 1–100, default 20.
- `max_per_artist`: 1–10, default 2.

## Validation and integration boundary

The standalone project has its own CI workflow running:
- `cargo test`
- `cargo check`

No change is made to the production add-on image workflow. After the
recommendation diagnostics are reviewed against the real Navidrome library,
the tested code can be ported into `naviradio/` in a separate, reviewed
integration change. The AI DJ stage remains out of scope.
