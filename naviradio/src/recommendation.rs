//! Deterministic track profiles and recommendations built from Navidrome's
//! existing sonic-neighbour API. This module does not download or analyse audio,
//! load an ML model, or call an external AI service.
//!
//! Each profile stores a sparse, weighted neighbourhood fingerprint plus
//! ordinary library metadata. Recommendation scores are explainable and
//! deterministic; Rust remains authoritative for validation and station data.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const PROFILE_VERSION: u32 = 1;
pub const PROFILE_SOURCE: &str = "navidrome-getSonicSimilarTracks";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SonicNeighbor {
    pub track_id: String,
    pub similarity: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrackProfile {
    pub profile_version: u32,
    pub profile_source: String,
    pub track_id: String,
    pub artist_key: String,
    pub year: Option<u16>,
    pub genres: Vec<String>,
    pub neighbors: Vec<SonicNeighbor>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Recommendation {
    pub track_id: String,
    pub artist_key: String,
    pub score: f64,
    pub direct_score: f64,
    pub neighborhood_score: f64,
    pub genre_score: f64,
    pub reason: String,
}

/// Build a versioned sparse similarity fingerprint from already-available
/// Navidrome neighbour results and the track's ordinary library metadata.
pub fn build_track_profile(
    track_id: &str,
    artist: &str,
    year: Option<u16>,
    genres: &[String],
    neighbors: &[(String, f64)],
) -> TrackProfile {
    let mut best_by_id: HashMap<String, f64> = HashMap::new();
    for (neighbor_id, score) in neighbors {
        if neighbor_id.is_empty()
            || neighbor_id == track_id
            || !score.is_finite()
            || *score <= 0.0
        {
            continue;
        }
        let score = score.clamp(0.0, 1.0);
        best_by_id
            .entry(neighbor_id.clone())
            .and_modify(|current| *current = current.max(score))
            .or_insert(score);
    }

    let mut neighbors: Vec<SonicNeighbor> = best_by_id
        .into_iter()
        .map(|(track_id, similarity)| SonicNeighbor {
            track_id,
            similarity,
        })
        .collect();
    neighbors.sort_by(|a, b| {
        b.similarity
            .total_cmp(&a.similarity)
            .then(a.track_id.cmp(&b.track_id))
    });
    neighbors.truncate(8);

    let mut genres: Vec<String> = genres
        .iter()
        .map(|genre| genre.trim().to_lowercase())
        .filter(|genre| !genre.is_empty())
        .collect();
    genres.sort();
    genres.dedup();

    TrackProfile {
        profile_version: PROFILE_VERSION,
        profile_source: PROFILE_SOURCE.to_string(),
        track_id: track_id.to_string(),
        artist_key: artist.trim().to_lowercase(),
        year: year.filter(|value| (1950..2030).contains(value)),
        genres,
        neighbors,
    }
}

fn neighbor_map(profile: &TrackProfile) -> HashMap<&str, f64> {
    profile
        .neighbors
        .iter()
        .map(|neighbor| (neighbor.track_id.as_str(), neighbor.similarity))
        .collect()
}

fn weighted_jaccard(left: &TrackProfile, right: &TrackProfile) -> f64 {
    let left = neighbor_map(left);
    let right = neighbor_map(right);
    let keys: HashSet<&str> = left.keys().chain(right.keys()).copied().collect();

    let mut intersection = 0.0;
    let mut union = 0.0;
    for key in keys {
        let a = left.get(key).copied().unwrap_or(0.0);
        let b = right.get(key).copied().unwrap_or(0.0);
        intersection += a.min(b);
        union += a.max(b);
    }

    if union <= f64::EPSILON {
        0.0
    } else {
        (intersection / union).clamp(0.0, 1.0)
    }
}

fn genre_jaccard(left: &TrackProfile, right: &TrackProfile) -> f64 {
    let left: HashSet<&str> = left.genres.iter().map(String::as_str).collect();
    let right: HashSet<&str> = right.genres.iter().map(String::as_str).collect();
    let union = left.union(&right).count();
    if union == 0 {
        0.0
    } else {
        left.intersection(&right).count() as f64 / union as f64
    }
}

fn direct_similarity(left: &TrackProfile, right: &TrackProfile) -> f64 {
    let forward = left
        .neighbors
        .iter()
        .find(|neighbor| neighbor.track_id == right.track_id)
        .map(|neighbor| neighbor.similarity)
        .unwrap_or(0.0);
    let reverse = right
        .neighbors
        .iter()
        .find(|neighbor| neighbor.track_id == left.track_id)
        .map(|neighbor| neighbor.similarity)
        .unwrap_or(0.0);
    forward.max(reverse).clamp(0.0, 1.0)
}

/// Shared-neighbour overlap below this cannot create a recommendation on its
/// own. A direct Navidrome match is unaffected. This stops a genre tag from
/// turning a trace overlap into a result.
const NEIGHBORHOOD_ONLY_FLOOR: f64 = 0.20;

fn score_pair(seed: &TrackProfile, candidate: &TrackProfile) -> Option<Recommendation> {
    if seed.track_id == candidate.track_id {
        return None;
    }

    let direct_score = direct_similarity(seed, candidate);
    let neighborhood_score = weighted_jaccard(seed, candidate);
    let genre_score = genre_jaccard(seed, candidate);

    // A genre tag alone must never create a recommendation. A trace of shared
    // neighbours is not sonic evidence either; genre overlap must not promote it.
    if direct_score <= 0.0 && neighborhood_score < NEIGHBORHOOD_ONLY_FLOOR {
        return None;
    }

    let score = (0.65 * direct_score
        + 0.25 * neighborhood_score
        + 0.10 * genre_score)
        .clamp(0.0, 1.0);

    let mut reasons = Vec::new();
    if direct_score > 0.0 {
        reasons.push(format!("direct Navidrome similarity {direct_score:.2}"));
    }
    if neighborhood_score > 0.0 {
        reasons.push(format!("shared sonic neighbours {neighborhood_score:.2}"));
    }
    if genre_score > 0.0 {
        reasons.push(format!("shared genre tags {genre_score:.2}"));
    }

    Some(Recommendation {
        track_id: candidate.track_id.clone(),
        artist_key: candidate.artist_key.clone(),
        score,
        direct_score,
        neighborhood_score,
        genre_score,
        reason: reasons.join("; "),
    })
}

/// Rank recommendations for a seed track. Results require sonic evidence,
/// exclude caller-supplied IDs, and apply a deterministic per-artist cap.
pub fn rank_recommendations(
    seed_track_id: &str,
    profiles: &HashMap<String, TrackProfile>,
    excluded_track_ids: &HashSet<String>,
    limit: usize,
    max_per_artist: usize,
) -> Vec<Recommendation> {
    if limit == 0 {
        return Vec::new();
    }
    let Some(seed) = profiles.get(seed_track_id) else {
        return Vec::new();
    };

    let mut candidates: Vec<Recommendation> = profiles
        .values()
        .filter(|candidate| !excluded_track_ids.contains(&candidate.track_id))
        .filter_map(|candidate| score_pair(seed, candidate))
        .collect();

    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.track_id.cmp(&b.track_id))
    });

    let artist_limit = max_per_artist.max(1);
    let mut artist_counts: HashMap<String, usize> = HashMap::new();
    let mut selected = Vec::new();

    for candidate in candidates {
        let artist_key = if candidate.artist_key.is_empty() {
            format!("__track:{}", candidate.track_id)
        } else {
            candidate.artist_key.clone()
        };
        let count = artist_counts.entry(artist_key).or_default();
        if *count >= artist_limit {
            continue;
        }
        *count += 1;
        selected.push(candidate);
        if selected.len() >= limit {
            break;
        }
    }

    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(
        id: &str,
        artist: &str,
        genres: &[&str],
        neighbors: &[(&str, f64)],
    ) -> TrackProfile {
        let genres = genres.iter().map(|value| value.to_string()).collect::<Vec<_>>();
        let neighbors = neighbors
            .iter()
            .map(|(id, score)| (id.to_string(), *score))
            .collect::<Vec<_>>();
        build_track_profile(id, artist, Some(2000), &genres, &neighbors)
    }

    #[test]
    fn profile_normalizes_and_deduplicates_source_data() {
        let profile = build_track_profile(
            "seed",
            "  Example Artist ",
            Some(2001),
            &["Rock".into(), " rock ".into(), "".into(), "Indie Pop".into()],
            &[
                ("seed".into(), 0.99),
                ("other".into(), 0.7),
                ("other".into(), 0.8),
                ("bad".into(), f64::NAN),
                ("zero".into(), 0.0),
            ],
        );

        assert_eq!(profile.artist_key, "example artist");
        assert_eq!(profile.genres, vec!["indie pop", "rock"]);
        assert_eq!(profile.neighbors.len(), 1);
        assert_eq!(profile.neighbors[0].track_id, "other");
        assert_eq!(profile.neighbors[0].similarity, 0.8);
    }

    #[test]
    fn direct_navidrome_similarity_is_the_primary_signal() {
        let seed = profile("seed", "seed artist", &["rock"], &[("candidate", 0.9)]);
        let candidate = profile("candidate", "other artist", &["pop"], &[]);
        let result = score_pair(&seed, &candidate).unwrap();
        assert_eq!(result.direct_score, 0.9);
        assert!(result.score > 0.5);
        assert!(result.reason.contains("direct Navidrome similarity"));
    }

    #[test]
    fn reverse_neighbour_edge_is_counted_as_direct_evidence() {
        let seed = profile("seed", "seed artist", &["rock"], &[]);
        let candidate = profile("candidate", "other artist", &["rock"], &[("seed", 0.7)]);
        assert_eq!(score_pair(&seed, &candidate).unwrap().direct_score, 0.7);
    }

    #[test]
    fn trace_neighbourhood_overlap_never_creates_a_recommendation() {
        let seed = profile("seed", "seed artist", &["rock"], &[("barely", 0.20)]);
        let candidate = profile(
            "candidate",
            "other artist",
            &["rock"],
            &[("barely", 0.05), ("elsewhere", 0.90)],
        );
        assert!(score_pair(&seed, &candidate).is_none());
    }

    #[test]
    fn shared_neighbourhood_can_recommend_without_a_direct_edge() {
        let seed = profile("seed", "seed artist", &["rock"], &[("shared", 0.8)]);
        let candidate = profile("candidate", "other artist", &["rock"], &[("shared", 0.7)]);
        let result = score_pair(&seed, &candidate).unwrap();
        assert_eq!(result.direct_score, 0.0);
        assert!(result.neighborhood_score > 0.0);
    }

    #[test]
    fn genre_overlap_alone_never_creates_a_recommendation() {
        let seed = profile("seed", "seed artist", &["rock"], &[]);
        let candidate = profile("candidate", "other artist", &["rock"], &[]);
        assert!(score_pair(&seed, &candidate).is_none());
    }

    #[test]
    fn ranking_excludes_seed_and_caps_artist_repetition() {
        let profiles = HashMap::from([
            ("seed".into(), profile("seed", "seed artist", &["rock"], &[
                ("a1", 0.95), ("a2", 0.90), ("b1", 0.85),
            ])),
            ("a1".into(), profile("a1", "artist a", &["rock"], &[])),
            ("a2".into(), profile("a2", "artist a", &["rock"], &[])),
            ("b1".into(), profile("b1", "artist b", &["rock"], &[])),
        ]);
        let results = rank_recommendations(
            "seed",
            &profiles,
            &HashSet::from(["seed".to_string()]),
            10,
            1,
        );
        assert_eq!(results.len(), 2);
        assert!(results.iter().any(|item| item.track_id == "a1"));
        assert!(results.iter().any(|item| item.track_id == "b1"));
        assert!(!results.iter().any(|item| item.track_id == "a2"));
    }
}
