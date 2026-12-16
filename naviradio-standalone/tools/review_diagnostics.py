#!/usr/bin/env python3
"""Rank NaviRadio recommendations from a diagnostic export.

Uses the same rules as naviradio-standalone/src/recommendation.rs for
single-track ranking, and the artist-station rule from the library scan:
another artist is included only when at least three different songs by the
seed artist score 0.55 or better. Standard library only.
"""
from __future__ import annotations

import argparse
import json
import sys


DIRECT_WEIGHT = 0.65
NEIGHBOR_WEIGHT = 0.25
GENRE_WEIGHT = 0.10
NEIGHBORHOOD_ONLY_FLOOR = 0.20

DEFAULT_SEEDS = (
    ("Queen", "Bohemian Rhapsody"),
    ("Queen", "Killer Queen"),
    ("Queen", "We Will Rock You"),
    ("Oliver Tree", "Alien Boy"),
    ("Foo Fighters", "Everlong"),
    ("Boston", "More Than a Feeling"),
    ("Blondie", "Heart of Glass"),
)


def load_tracks(path: str) -> list[dict]:
    with open(path, encoding="utf-8") as handle:
        document = json.load(handle)
    tracks = document.get("tracks")
    if not isinstance(tracks, list):
        raise ValueError("export has no tracks array")
    return tracks


def neighbor_map(track: dict) -> dict[str, float]:
    found: dict[str, float] = {}
    for item in track.get("neighbors") or []:
        other_id = str(item.get("track_id") or "")
        try:
            score = float(item.get("similarity", 0.0))
        except (TypeError, ValueError):
            continue
        if not other_id or score <= 0.0:
            continue
        found[other_id] = max(found.get(other_id, 0.0), min(score, 1.0))
    return found


def weighted_jaccard(left: dict[str, float], right: dict[str, float]) -> float:
    keys = set(left) | set(right)
    intersection = 0.0
    union = 0.0
    for key in keys:
        a = left.get(key, 0.0)
        b = right.get(key, 0.0)
        intersection += min(a, b)
        union += max(a, b)
    if union <= 1e-12:
        return 0.0
    return max(0.0, min(1.0, intersection / union))


def genre_jaccard(left: list[str], right: list[str]) -> float:
    a = set(left)
    b = set(right)
    union = a | b
    if not union:
        return 0.0
    return len(a & b) / len(union)


def direct_similarity(seed_id: str, seed_neighbors: dict[str, float],
                      candidate_id: str, candidate_neighbors: dict[str, float]) -> float:
    forward = seed_neighbors.get(candidate_id, 0.0)
    reverse = candidate_neighbors.get(seed_id, 0.0)
    return max(0.0, min(1.0, max(forward, reverse)))


def rank(seed: dict, tracks: list[dict], maps: dict[str, dict[str, float]],
         limit: int, max_per_artist: int) -> list[dict]:
    seed_id = seed["id"]
    seed_neighbors = maps[seed_id]
    seed_genres = seed.get("genres") or []
    ranked = []
    for candidate in tracks:
        candidate_id = candidate["id"]
        if candidate_id == seed_id:
            continue
        candidate_neighbors = maps[candidate_id]
        direct = direct_similarity(seed_id, seed_neighbors, candidate_id, candidate_neighbors)
        neighborhood = weighted_jaccard(seed_neighbors, candidate_neighbors)
        genre = genre_jaccard(seed_genres, candidate.get("genres") or [])
        if direct <= 0.0 and neighborhood < NEIGHBORHOOD_ONLY_FLOOR:
            continue
        score = max(0.0, min(1.0, DIRECT_WEIGHT * direct
                              + NEIGHBOR_WEIGHT * neighborhood
                              + GENRE_WEIGHT * genre))
        ranked.append({
            "track": candidate,
            "score": score,
            "direct": direct,
            "neighborhood": neighborhood,
            "genre": genre,
        })
    ranked.sort(key=lambda item: (-item["score"], item["track"]["id"]))

    counts: dict[str, int] = {}
    selected = []
    cap = max(1, max_per_artist)
    for item in ranked:
        artist = (item["track"].get("artist") or "").strip().lower()
        if not artist:
            artist = f"__track:{item['track']['id']}"
        if counts.get(artist, 0) >= cap:
            continue
        counts[artist] = counts.get(artist, 0) + 1
        selected.append(item)
        if len(selected) >= limit:
            break
    return selected


def find_seed(tracks: list[dict], artist: str, title: str) -> dict | None:
    artist_key = artist.strip().lower()
    title_key = title.strip().lower()
    for track in tracks:
        if (track.get("artist") or "").strip().lower() == artist_key and (
                track.get("title") or "").strip().lower() == title_key:
            return track
    return None


def print_seed(seed: dict, ranked: list[dict]) -> None:
    genres = ", ".join(seed.get("genres") or []) or "none"
    print(f"\n{seed.get('artist')} — {seed.get('title')}")
    print(f"  file genres: {genres}")
    print(f"  stored neighbours: {len(seed.get('neighbors') or [])}")
    if not ranked:
        print("  no sonic recommendation")
        return
    for index, item in enumerate(ranked, 1):
        track = item["track"]
        print(
            f"  {index:2}. {item['score']:.3f}  {track.get('artist')} — {track.get('title')}"
            f"  (direct {item['direct']:.2f}, neighbours {item['neighborhood']:.2f},"
            f" genre {item['genre']:.2f})"
        )


def artist_stations(tracks: list[dict], by_id: dict[str, dict], names: list[str]) -> None:
    """Apply the scan's artist-station rule to the named artists."""
    by_artist: dict[str, list[dict]] = {}
    display: dict[str, str] = {}
    for track in tracks:
        key = (track.get("artist") or "").strip().lower()
        if not key:
            continue
        by_artist.setdefault(key, []).append(track)
        display.setdefault(key, track.get("artist") or key)

    print("\nArtist stations")
    for name in names:
        key = name.strip().lower()
        own = by_artist.get(key, [])
        print(f"\n{display.get(key, name)} Radio — {len(own)} songs")
        if not own:
            print("  artist not in this export")
            continue
        evidence: dict[str, dict[str, float]] = {}
        matched: dict[str, dict[str, float]] = {}
        for song in own:
            for neighbor in song.get("neighbors") or []:
                try:
                    score = float(neighbor.get("similarity", 0.0))
                except (TypeError, ValueError):
                    continue
                if score < 0.55:
                    continue
                other = by_id.get(str(neighbor.get("track_id") or ""))
                if other is None:
                    continue
                other_key = (other.get("artist") or "").strip().lower()
                if not other_key or other_key == key:
                    continue
                sources = evidence.setdefault(other_key, {})
                sources[song["id"]] = max(sources.get(song["id"], 0.0), score)
                heard = matched.setdefault(other_key, {})
                heard[other["id"]] = max(heard.get(other["id"], 0.0), score)
        admitted = []
        for other_key, sources in evidence.items():
            if len(sources) < 3:
                continue
            average = sum(sources.values()) / len(sources)
            if average < 0.55:
                continue
            admitted.append((
                average,
                len(sources),
                display.get(other_key, other_key),
                matched[other_key],
            ))
        admitted.sort(key=lambda item: (-item[0], item[2]))
        if not admitted:
            print("  no other artist qualified")
            continue
        for average, count, artist_name, songs in admitted:
            best = sorted(songs.items(), key=lambda item: (-item[1], item[0]))[:4]
            shown = []
            for track_id, score in best:
                other = by_id.get(track_id)
                title = other.get("title") if other else track_id
                shown.append(f"{title} {score:.2f}")
            print(f"  {average:.2f} across {count} songs: {artist_name}")
            print(f"    {'; '.join(shown)}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("export", help="naviradio-diagnostics JSON file")
    parser.add_argument("--limit", type=int, default=12, help="recommendations per seed (default 12)")
    parser.add_argument("--max-per-artist", type=int, default=2, help="artist cap (default 2)")
    parser.add_argument("--artist", action="append", default=[],
                        help="print every track by this artist; repeatable")
    parser.add_argument("--stations", action="store_true",
                        help="also print artist stations for the default artists")
    args = parser.parse_args()
    limit = max(1, min(args.limit, 100))
    max_per_artist = max(1, min(args.max_per_artist, 10))

    try:
        tracks = load_tracks(args.export)
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"Could not read export: {exc}", file=sys.stderr)
        return 1

    maps = {track["id"]: neighbor_map(track) for track in tracks if track.get("id")}
    by_id = {track["id"]: track for track in tracks if track.get("id")}
    empty = [track for track in tracks if not maps.get(track["id"])]
    print(f"Tracks: {len(tracks)}")
    print(f"Tracks with sonic neighbours: {len(tracks) - len(empty)}")
    print(f"Tracks with no sonic neighbours: {len(empty)}")
    if empty:
        artists: dict[str, int] = {}
        for track in empty:
            name = track.get("artist") or "Unknown"
            artists[name] = artists.get(name, 0) + 1
        top = sorted(artists.items(), key=lambda item: (-item[1], item[0]))[:12]
        print("Most unanalysed artists: " + ", ".join(f"{name} ({count})" for name, count in top))

    seeds: list[dict] = []
    if args.artist:
        wanted = {name.strip().lower() for name in args.artist}
        seeds = [track for track in tracks if (track.get("artist") or "").strip().lower() in wanted]
        seeds.sort(key=lambda track: ((track.get("artist") or ""), (track.get("title") or "")))
    else:
        for artist, title in DEFAULT_SEEDS:
            seed = find_seed(tracks, artist, title)
            if seed is None:
                print(f"\nMissing from export: {artist} — {title}")
            else:
                seeds.append(seed)

    for seed in seeds:
        print_seed(seed, rank(seed, tracks, maps, limit, max_per_artist))

    if args.stations:
        names = args.artist or ["Queen", "Oliver Tree", "Foo Fighters", "Linkin Park"]
        artist_stations(tracks, by_id, names)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
