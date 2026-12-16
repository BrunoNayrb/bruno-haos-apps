# Repository instructions

Read docs/CODEX_HANDOFF.md and docs/GENRE_SYSTEM.md before changing NaviRadio. Inspect current code and git status first. Preserve user data and existing behavior. No destructive database changes, Docker requirement, external AI services, audio models, new dependencies, or deployment without explicit approval. Do not introduce hardcoded genre taxonomies. Run `cargo test --manifest-path naviradio/Cargo.toml` and report actual results. Work one stage at a time; do not begin the next stage without user approval.
