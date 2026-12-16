# NaviRadio standalone development copy

This is a separate development copy of NaviRadio, based on the pre-Stage-2
snapshot at commit `4cea6ac24adbce8247c60b5531b4dc0addba0816`.

- Original HAOS add-on source remains in `naviradio/`.
- Development source is in `naviradio-standalone/`.
- Pre-change snapshot is preserved on `backup/pre-stage2-2026-12-16`.
- Development branch: `codex/naviradio-pre-ai-development`.

This folder retains the add-on's existing source layout so changes can be
reviewed and tested independently. The presence of the HAOS Dockerfile is for
the existing add-on packaging path only; this work does not require Docker for
local development.

See `PRE_AI_ROADMAP.md` for the Stage 2/3 scope and safety boundaries.

## Read-only library diagnostics

To evaluate the recommendation scorer against a real Navidrome library without
installing this development add-on, run the standard-library-only exporter from
a machine that can reach Navidrome:

```bash
python3 tools/export_navidrome_diagnostics.py -o naviradio-diagnostics.json
```

It prompts for the Navidrome URL, username, and password. The password is
prompted without echo and is not saved. The exporter only reads album/track
metadata and `getSonicSimilarTracks` results. It does not access audio files,
modify Navidrome, or write to the NaviRadio database.

The JSON uses hashed track IDs and contains titles, artists, album names, years,
genres, and similarity scores. Review it before sharing; music-library metadata
can still be personal. The exporter has no third-party Python dependencies.

Rank that file locally, without starting NaviRadio:

```bash
python3 tools/review_diagnostics.py naviradio-diagnostics.json
```

The reviewer uses the Stage 3 weights: 65% direct sonic similarity, 25% shared
neighbours, and 10% genre overlap. A shared genre tag alone is not a
recommendation. Add `--artist Queen` to rank every track by that artist. Add
`--stations` to apply the artist-station rule: another artist is included only
when at least three of the seed artist's songs score 0.55 or better against it.
