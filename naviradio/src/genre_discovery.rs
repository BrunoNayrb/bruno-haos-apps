//! Data-driven genre relationships derived from the current music library.
//!
//! No genre names or parent/child taxonomy are embedded here. Relationships are
//! inferred from same-track tags, Navidrome sonic-neighbour results, and artist
//! overlap. Families use conservative complete-link clustering so one broad or
//! accidental relationship cannot bridge otherwise unrelated styles.

use std::collections::{HashMap, HashSet};

const FAMILY_AFFINITY_FLOOR: f64 = 0.10;

#[derive(Debug, Clone)]
pub struct GenreNode {
    pub genre_key: String,
    pub display_name: String,
    pub track_count: usize,
    pub artist_count: usize,
    pub family_key: String,
    pub family_label: String,
}

#[derive(Debug, Clone)]
pub struct GenreRelationship {
    pub genre_a: String,
    pub genre_b: String,
    pub broader_genre: Option<String>,
    pub same_track_count: usize,
    pub sonic_track_pairs: usize,
    pub sonic_weight: f64,
    pub shared_artist_count: usize,
    pub affinity: f64,
}

#[derive(Debug, Default)]
pub struct GenreDiscovery {
    pub nodes: Vec<GenreNode>,
    pub relationships: Vec<GenreRelationship>,
    pub broader_by_child: HashMap<String, Vec<String>>,
}

impl GenreDiscovery {
    /// Remove a dynamically inferred broad tag only when its narrower tag is
    /// also present on this same track. Original tags remain stored separately.
    pub fn effective_tags(&self, tags: &[String]) -> Vec<String> {
        let present: HashSet<String> = tags.iter().map(|tag| normalize_key(tag)).collect();
        let mut suppressed = HashSet::new();

        for child in &present {
            if let Some(parents) = self.broader_by_child.get(child) {
                for parent in parents {
                    if present.contains(parent) {
                        suppressed.insert(parent.clone());
                    }
                }
            }
        }

        tags.iter()
            .filter(|tag| !suppressed.contains(&normalize_key(tag)))
            .cloned()
            .collect()
    }
}

#[derive(Debug, Default, Clone)]
struct PairEvidence {
    same_track_count: usize,
    sonic_track_pairs: usize,
    sonic_weight: f64,
}

fn normalize_key(raw: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.trim().to_lowercase().chars() {
        let mapped = match ch {
            '_' | '/' | ';' | '|' | '-' => ' ',
            other => other,
        };
        if mapped.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(mapped);
        }
    }
    out.trim().to_string()
}

/// Canonical lookup key for a discovered genre label.
pub fn genre_key(raw: &str) -> String {
    normalize_key(raw)
}

fn display_name(key: &str) -> String {
    key.split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn pair_key(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

fn affinity(
    evidence: &PairEvidence,
    tracks_a: usize,
    tracks_b: usize,
    artists_a: usize,
    artists_b: usize,
    shared_artists: usize,
) -> f64 {
    let track_scale = ((tracks_a.max(1) * tracks_b.max(1)) as f64).sqrt();
    let artist_scale = ((artists_a.max(1) * artists_b.max(1)) as f64).sqrt();

    let same_track = evidence.same_track_count as f64 / track_scale;
    let sonic = evidence.sonic_weight / track_scale;
    let artist_overlap = shared_artists as f64 / artist_scale;

    (0.40 * same_track + 0.50 * sonic + 0.10 * artist_overlap).clamp(0.0, 1.0)
}

fn eligible_family_link(relationship: &GenreRelationship) -> bool {
    relationship.broader_genre.is_some()
        || (relationship.affinity >= FAMILY_AFFINITY_FLOOR
            && relationship.same_track_count + relationship.sonic_track_pairs >= 2)
}

fn complete_link_families(
    keys: &[String],
    relationships: &HashMap<(String, String), GenreRelationship>,
) -> Vec<Vec<String>> {
    let mut clusters: Vec<Vec<String>> = keys.iter().map(|key| vec![key.clone()]).collect();

    loop {
        let mut best: Option<(f64, usize, usize)> = None;

        for left in 0..clusters.len() {
            for right in (left + 1)..clusters.len() {
                let mut minimum_affinity = 1.0_f64;
                let mut can_merge = true;

                'cross: for a in &clusters[left] {
                    for b in &clusters[right] {
                        let key = pair_key(a, b);
                        match relationships.get(&key) {
                            Some(relation) if eligible_family_link(relation) => {
                                minimum_affinity = minimum_affinity.min(relation.affinity);
                            }
                            _ => {
                                can_merge = false;
                                break 'cross;
                            }
                        }
                    }
                }

                if !can_merge {
                    continue;
                }

                let candidate = (minimum_affinity, left, right);
                let replace = match best {
                    None => true,
                    Some((score, best_left, best_right)) => {
                        candidate.0 > score
                            || (candidate.0 == score
                                && (candidate.1, candidate.2) < (best_left, best_right))
                    }
                };
                if replace {
                    best = Some(candidate);
                }
            }
        }

        let Some((_, left, right)) = best else {
            break;
        };

        let mut merged = clusters.remove(right);
        clusters[left].append(&mut merged);
        clusters[left].sort();
        clusters[left].dedup();
    }

    clusters
}

/// Build a live genre relationship graph from tags and the library's existing
/// sonic-neighbour data. All genre names are discovered from the supplied data.
pub fn discover_genres(
    track_genres: &HashMap<String, Vec<String>>,
    artist_by_track: &HashMap<String, String>,
    neighbours: &HashMap<String, Vec<(String, f64)>>,
) -> GenreDiscovery {
    let mut tracks_by_genre: HashMap<String, HashSet<String>> = HashMap::new();
    let mut artists_by_genre: HashMap<String, HashSet<String>> = HashMap::new();
    let mut genres_by_track: HashMap<String, Vec<String>> = HashMap::new();

    for (track_id, tags) in track_genres {
        let mut keys: Vec<String> = tags
            .iter()
            .map(|tag| normalize_key(tag))
            .filter(|key| !key.is_empty())
            .collect();
        keys.sort();
        keys.dedup();

        for key in &keys {
            tracks_by_genre
                .entry(key.clone())
                .or_default()
                .insert(track_id.clone());

            if let Some(artist) = artist_by_track.get(track_id) {
                let artist = artist.trim().to_lowercase();
                if !artist.is_empty() {
                    artists_by_genre
                        .entry(key.clone())
                        .or_default()
                        .insert(artist);
                }
            }
        }
        genres_by_track.insert(track_id.clone(), keys);
    }

    let mut evidence: HashMap<(String, String), PairEvidence> = HashMap::new();

    // Co-tagging is direct evidence that styles can overlap on an individual track.
    for keys in genres_by_track.values() {
        for left in 0..keys.len() {
            for right in (left + 1)..keys.len() {
                evidence
                    .entry(pair_key(&keys[left], &keys[right]))
                    .or_default()
                    .same_track_count += 1;
            }
        }
    }

    // Deduplicate directional/repeated sonic-neighbour responses by track pair.
    let mut sonic_pairs: HashMap<(String, String), f64> = HashMap::new();
    for (track_id, matches) in neighbours {
        for (other_id, score) in matches {
            if track_id == other_id || !score.is_finite() || *score <= 0.0 {
                continue;
            }
            let key = pair_key(track_id, other_id);
            let entry = sonic_pairs.entry(key).or_insert(0.0);
            *entry = entry.max(score.min(1.0));
        }
    }

    for ((left_track, right_track), score) in sonic_pairs {
        let Some(left_genres) = genres_by_track.get(&left_track) else {
            continue;
        };
        let Some(right_genres) = genres_by_track.get(&right_track) else {
            continue;
        };

        for left in left_genres {
            for right in right_genres {
                if left == right {
                    continue;
                }
                let item = evidence.entry(pair_key(left, right)).or_default();
                item.sonic_track_pairs += 1;
                item.sonic_weight += score;
            }
        }
    }

    let mut keys: Vec<String> = tracks_by_genre.keys().cloned().collect();
    keys.sort();

    let mut relationships_by_pair: HashMap<(String, String), GenreRelationship> = HashMap::new();
    let mut relationships = Vec::new();
    let mut broader_by_child: HashMap<String, Vec<String>> = HashMap::new();

    for left in 0..keys.len() {
        for right in (left + 1)..keys.len() {
            let a = &keys[left];
            let b = &keys[right];
            let pair = pair_key(a, b);
            let item = evidence.get(&pair).cloned().unwrap_or_default();

            let artists_a = artists_by_genre.get(a).cloned().unwrap_or_default();
            let artists_b = artists_by_genre.get(b).cloned().unwrap_or_default();
            let shared_artist_count = artists_a.intersection(&artists_b).count();

            if item.same_track_count == 0
                && item.sonic_track_pairs == 0
                && shared_artist_count == 0
            {
                continue;
            }

            let track_count_a = tracks_by_genre.get(a).map(HashSet::len).unwrap_or(0);
            let track_count_b = tracks_by_genre.get(b).map(HashSet::len).unwrap_or(0);
            // A tag is inferred as broader only when it appears on every track
            // carrying the narrower tag, and on additional tracks of its own.
            let broader_genre = if track_count_b >= 2
                && item.same_track_count == track_count_b
                && track_count_a > track_count_b
            {
                broader_by_child.entry(b.clone()).or_default().push(a.clone());
                Some(a.clone())
            } else if track_count_a >= 2
                && item.same_track_count == track_count_a
                && track_count_b > track_count_a
            {
                broader_by_child.entry(a.clone()).or_default().push(b.clone());
                Some(b.clone())
            } else {
                None
            };

            let relationship = GenreRelationship {
                genre_a: a.clone(),
                genre_b: b.clone(),
                broader_genre,
                same_track_count: item.same_track_count,
                sonic_track_pairs: item.sonic_track_pairs,
                sonic_weight: item.sonic_weight,
                shared_artist_count,
                affinity: affinity(
                    &item,
                    track_count_a,
                    track_count_b,
                    artists_a.len(),
                    artists_b.len(),
                    shared_artist_count,
                ),
            };
            relationships_by_pair.insert(pair, relationship.clone());
            relationships.push(relationship);
        }
    }

    let clusters = complete_link_families(&keys, &relationships_by_pair);
    let mut family_by_genre: HashMap<String, (String, String)> = HashMap::new();

    for mut cluster in clusters {
        cluster.sort_by(|a, b| {
            tracks_by_genre
                .get(b)
                .map(HashSet::len)
                .unwrap_or(0)
                .cmp(&tracks_by_genre.get(a).map(HashSet::len).unwrap_or(0))
                .then(a.cmp(b))
        });

        let family_key = cluster.first().cloned().unwrap_or_default();
        let family_label = display_name(&family_key);
        for key in cluster {
            family_by_genre.insert(key, (family_key.clone(), family_label.clone()));
        }
    }

    let mut nodes = Vec::new();
    for key in keys {
        let (family_key, family_label) = family_by_genre
            .get(&key)
            .cloned()
            .unwrap_or_else(|| (key.clone(), display_name(&key)));
        nodes.push(GenreNode {
            genre_key: key.clone(),
            display_name: display_name(&key),
            track_count: tracks_by_genre.get(&key).map(HashSet::len).unwrap_or(0),
            artist_count: artists_by_genre.get(&key).map(HashSet::len).unwrap_or(0),
            family_key,
            family_label,
        });
    }

    relationships.sort_by(|a, b| {
        b.affinity
            .total_cmp(&a.affinity)
            .then(a.genre_a.cmp(&b.genre_a))
            .then(a.genre_b.cmp(&b.genre_b))
    });

    for parents in broader_by_child.values_mut() {
        parents.sort();
        parents.dedup();
    }

    GenreDiscovery {
        nodes,
        relationships,
        broader_by_child,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track_tags(items: &[(&str, &[&str])]) -> HashMap<String, Vec<String>> {
        items
            .iter()
            .map(|(id, tags)| {
                (
                    (*id).to_string(),
                    tags.iter().map(|tag| (*tag).to_string()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn discovers_relationships_from_sonic_neighbours_without_genre_rules() {
        let genres = track_tags(&[
            ("a1", &["Style Alpha"]),
            ("a2", &["Style Alpha"]),
            ("b1", &["Style Beta"]),
            ("b2", &["Style Beta"]),
            ("c1", &["Unrelated Style"]),
        ]);
        let artists = ["a1", "a2", "b1", "b2", "c1"]
            .into_iter()
            .map(|id| (id.to_string(), format!("artist-{id}")))
            .collect();
        let neighbours = HashMap::from([
            ("a1".to_string(), vec![("b1".to_string(), 0.9)]),
            ("a2".to_string(), vec![("b2".to_string(), 0.9)]),
        ]);

        let result = discover_genres(&genres, &artists, &neighbours);
        let alpha = result.nodes.iter().find(|node| node.genre_key == "style alpha").unwrap();
        let beta = result.nodes.iter().find(|node| node.genre_key == "style beta").unwrap();
        let unrelated = result.nodes.iter().find(|node| node.genre_key == "unrelated style").unwrap();

        assert_eq!(alpha.family_key, beta.family_key);
        assert_ne!(alpha.family_key, unrelated.family_key);
        assert_eq!(result.relationships.len(), 1);
        assert_eq!(result.relationships[0].sonic_track_pairs, 2);
    }

    #[test]
    fn broad_tags_are_inferred_from_library_coverage_and_suppressed_only_on_matching_tracks() {
        let genres = track_tags(&[
            ("t1", &["Rock", "Hard Rock"]),
            ("t2", &["Rock", "Hard Rock"]),
            ("t3", &["Rock"]),
            ("t4", &["Rock"]),
            ("t5", &["Rock", "Jazz Fusion"]),
            ("t6", &["Jazz Fusion"]),
        ]);
        let artists = ["t1", "t2", "t3", "t4", "t5", "t6"]
            .into_iter()
            .map(|id| (id.to_string(), format!("artist-{id}")))
            .collect();
        let model = discover_genres(&genres, &artists, &HashMap::new());

        assert_eq!(
            model.effective_tags(&["Rock".to_string(), "Hard Rock".to_string()]),
            vec!["Hard Rock".to_string()]
        );
        assert_eq!(
            model.effective_tags(&["Rock".to_string()]),
            vec!["Rock".to_string()]
        );
        assert_eq!(
            model.effective_tags(&["Rock".to_string(), "Jazz Fusion".to_string()]),
            vec!["Rock".to_string(), "Jazz Fusion".to_string()]
        );
    }

    #[test]
    fn co_tagged_styles_are_discovered_as_a_relationship() {
        let genres = track_tags(&[
            ("t1", &["Style One", "Style Two"]),
            ("t2", &["Style One", "Style Two"]),
        ]);
        let artists = HashMap::from([
            ("t1".to_string(), "artist one".to_string()),
            ("t2".to_string(), "artist two".to_string()),
        ]);

        let result = discover_genres(&genres, &artists, &HashMap::new());
        assert_eq!(result.relationships.len(), 1);
        assert_eq!(result.relationships[0].same_track_count, 2);
        assert_eq!(result.nodes[0].family_key, result.nodes[1].family_key);
    }

    #[test]
    fn complete_link_clustering_does_not_join_unrelated_styles_through_a_bridge() {
        let genres = track_tags(&[
            ("a1", &["Style A"]),
            ("a2", &["Style A"]),
            ("b1", &["Style B"]),
            ("b2", &["Style B"]),
            ("c1", &["Style C"]),
            ("c2", &["Style C"]),
        ]);
        let artists = ["a1", "a2", "b1", "b2", "c1", "c2"]
            .into_iter()
            .map(|id| (id.to_string(), format!("artist-{id}")))
            .collect();
        let neighbours = HashMap::from([
            ("a1".to_string(), vec![("b1".to_string(), 0.9)]),
            ("a2".to_string(), vec![("b2".to_string(), 0.9)]),
            ("b1".to_string(), vec![("c1".to_string(), 0.9)]),
            ("b2".to_string(), vec![("c2".to_string(), 0.9)]),
        ]);

        let result = discover_genres(&genres, &artists, &neighbours);
        let family = |key: &str| {
            result.nodes.iter().find(|node| node.genre_key == key).unwrap().family_key.clone()
        };

        assert_eq!(family("style a"), family("style b"));
        assert_ne!(family("style a"), family("style c"));
    }

    #[test]
    fn genre_keys_are_normalized_without_a_curated_taxonomy() {
        assert_eq!(normalize_key("  Arena_Rock / Blues-Rock  "), "arena rock blues rock");
        assert_eq!(display_name("arena rock"), "Arena Rock");
    }
}
