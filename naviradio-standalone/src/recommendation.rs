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

pub const DJ_TARGET: usize = 50;
const DJ_DIRECT_FLOOR: f64 = 0.55;
const DJ_ADDED_PER_ARTIST: usize = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct StationAddition {
    pub track_id: String,
    pub direct_score: f64,
    pub in_station_years: bool,
    pub reason: String,
}

/// Add library songs to a station's listening queue.
///
/// Additions need a direct sonic match of at least 0.55 to a song already on
/// the station. Genre overlap cannot qualify a song. When the station has a
/// year window, songs from that window are used first, then songs within five
/// years of it. Nothing else is added. At most two added songs share an artist.
pub fn extend_station(
    core_ids: &[String],
    profiles: &HashMap<String, TrackProfile>,
    years: Option<(u16, u16)>,
    target: usize,
) -> Vec<StationAddition> {
    let core: HashSet<&str> = core_ids.iter().map(String::as_str).collect();
    if target <= core.len() {
        return Vec::new();
    }
    let mut best: HashMap<String, f64> = HashMap::new();
    for seed_id in &core {
        let Some(seed) = profiles.get(*seed_id) else {
            continue;
        };
        for candidate in profiles.values() {
            if core.contains(candidate.track_id.as_str()) {
                continue;
            }
            let direct = direct_similarity(seed, candidate);
            if direct < DJ_DIRECT_FLOOR {
                continue;
            }
            best.entry(candidate.track_id.clone())
                .and_modify(|current| *current = current.max(direct))
                .or_insert(direct);
        }
    }

    let mut ranked = Vec::new();
    for (track_id, direct) in best {
        let Some(profile) = profiles.get(&track_id) else {
            continue;
        };
        let in_station_years = match years {
            Some((start, end)) => profile
                .year
                .map(|year| (start..=end).contains(&year))
                .unwrap_or(false),
            None => true,
        };
        let near_enough = match years {
            Some((start, end)) => profile
                .year
                .map(|year| {
                    let first = start.saturating_sub(5);
                    let last = end.saturating_add(5);
                    (first..=last).contains(&year)
                })
                .unwrap_or(false),
            None => true,
        };
        if !near_enough {
            continue;
        }
        let reason = if years.is_none() || in_station_years {
            format!("sounds like a song on this station ({direct:.2})")
        } else {
            format!("sounds like a song on this station ({direct:.2}), from a neighbouring year")
        };
        ranked.push(StationAddition {
            track_id,
            direct_score: direct,
            in_station_years,
            reason,
        });
    }
    ranked.sort_by(|left, right| {
        right
            .in_station_years
            .cmp(&left.in_station_years)
            .then(right.direct_score.total_cmp(&left.direct_score))
            .then(left.track_id.cmp(&right.track_id))
    });

    let mut per_artist: HashMap<String, usize> = HashMap::new();
    let mut added = Vec::new();
    for candidate in ranked {
        if core.len() + added.len() >= target {
            break;
        }
        let artist = profiles
            .get(&candidate.track_id)
            .map(|profile| profile.artist_key.clone())
            .filter(|artist| !artist.is_empty())
            .unwrap_or_else(|| format!("__track:{}", candidate.track_id));
        let count = per_artist.entry(artist).or_default();
        if *count >= DJ_ADDED_PER_ARTIST {
            continue;
        }
        *count += 1;
        added.push(candidate);
    }
    added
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

    fn timed(id: &str, artist: &str, year: u16, neighbors: &[(&str, f64)]) -> TrackProfile {
        let neighbors = neighbors
            .iter()
            .map(|(id, score)| (id.to_string(), *score))
            .collect::<Vec<_>>();
        build_track_profile(id, artist, Some(year), &["rock".into()], &neighbors)
    }

    #[test]
    fn station_fill_keeps_same_decade_direct_matches_and_rejects_genre_only() {
        let profiles = HashMap::from([
            ("core".into(), timed("core", "queen", 1975, &[("fit", 0.9), ("late", 0.8), ("dust", 0.2)])),
            ("fit".into(), timed("fit", "heart", 1977, &[])),
            ("late".into(), timed("late", "the who", 1982, &[])),
            ("dust".into(), timed("dust", "blondie", 1978, &[])),
            ("tagged".into(), timed("tagged", "boston", 1976, &[])),
        ]);
        let added = extend_station(&["core".into()], &profiles, Some((1970, 1979)), 50);
        assert_eq!(added.len(), 2);
        assert_eq!(added[0].track_id, "fit");
        assert!(added[0].in_station_years);
        assert_eq!(added[1].track_id, "late");
        assert!(!added[1].in_station_years);
    }

    #[test]
    fn station_fill_stops_at_the_target_and_caps_one_artist() {
        let profiles = HashMap::from([
            ("core".into(), timed("core", "queen", 1975, &[
                ("a1", 0.95), ("a2", 0.94), ("a3", 0.93), ("b1", 0.80),
            ])),
            ("a1".into(), timed("a1", "heart", 1976, &[])),
            ("a2".into(), timed("a2", "heart", 1977, &[])),
            ("a3".into(), timed("a3", "heart", 1978, &[])),
            ("b1".into(), timed("b1", "free", 1973, &[])),
        ]);
        let added = extend_station(&["core".into()], &profiles, Some((1970, 1979)), 50);
        let ids: Vec<&str> = added.iter().map(|item| item.track_id.as_str()).collect();
        assert_eq!(ids, vec!["a1", "a2", "b1"]);
    }
}
