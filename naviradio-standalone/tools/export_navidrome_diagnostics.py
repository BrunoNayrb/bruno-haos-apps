#!/usr/bin/env python3
"""Read-only Navidrome export for validating NaviRadio recommendations.

Uses only Python's standard library. It exports track metadata and scored
sonic-neighbour IDs; it never downloads or reads audio files and never writes
to Navidrome. Credentials are prompted interactively and are not saved.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import getpass
import hashlib
import json
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone


CLIENT = "NaviRadio-Diagnostic-Export"
SUBSONIC_VERSION = "1.16.1"
MIN_SIMILARITY = 0.55
NEIGHBOR_LIMIT = 8


def request_json(url: str, data: dict | None = None, timeout: int = 45,
                 json_body: bool = False) -> dict:
    encoded = None
    headers = {"User-Agent": CLIENT}
    if data is not None:
        if json_body:
            encoded = json.dumps(data).encode("utf-8")
            headers["Content-Type"] = "application/json"
        else:
            encoded = urllib.parse.urlencode(data).encode("utf-8")
            headers["Content-Type"] = "application/x-www-form-urlencoded"
    request = urllib.request.Request(url, data=encoded, headers=headers)
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode("utf-8"))


def api_call(base: str, endpoint: str, params: dict, retries: int = 2) -> dict:
    url = base.rstrip("/") + "/rest/" + endpoint
    last_error = None
    for attempt in range(retries + 1):
        try:
            result = request_json(url, params)
            body = result.get("subsonic-response", {})
            if body.get("status") == "failed":
                message = body.get("error", {}).get("message", "Subsonic API error")
                raise RuntimeError(message)
            if not body:
                raise RuntimeError("Navidrome returned no Subsonic response")
            return body
        except Exception as exc:
            last_error = exc
            if attempt < retries:
                time.sleep(1.5 * (attempt + 1))
    raise RuntimeError(str(last_error))


def stable_id(raw_id: str) -> str:
    return hashlib.sha256(raw_id.encode("utf-8")).hexdigest()[:20]


def genre_names(song: dict) -> list[str]:
    raw = song.get("genres") or []
    values = []
    for item in raw:
        name = item.get("name", "") if isinstance(item, dict) else str(item)
        name = name.strip()
        if name:
            values.append(name)
    if not values and song.get("genre"):
        values.append(str(song["genre"]).strip())
    return sorted({value.lower() for value in values if value})


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-o", "--output", default="naviradio-diagnostics.json",
                        help="output JSON file (default: naviradio-diagnostics.json)")
    parser.add_argument("-w", "--workers", type=int, default=6,
                        help="parallel read requests, 1-8 (default: 6)")
    args = parser.parse_args()
    workers = max(1, min(args.workers, 8))

    base = input("Navidrome URL (for example https://music.example.com): ").strip().rstrip("/")
    if not base.startswith(("http://", "https://")):
        print("Enter a full http:// or https:// URL.", file=sys.stderr)
        return 2
    username = input("Navidrome username: ").strip()
    password = getpass.getpass("Navidrome password (not saved): ")
    if not username or not password:
        print("Username and password are required.", file=sys.stderr)
        return 2

    print("Signing in...")
    login_url = base + "/auth/login"
    login = request_json(login_url, {"username": username, "password": password},
                          json_body=True)
    token = login.get("subsonicToken")
    salt = login.get("subsonicSalt")
    authenticated_user = login.get("username") or username
    if not token or not salt:
        print("Navidrome login did not return a Subsonic token and salt.", file=sys.stderr)
        return 1

    common = {
        "u": authenticated_user,
        "t": token,
        "s": salt,
        "v": SUBSONIC_VERSION,
        "c": CLIENT,
        "f": "json",
    }

    print("Reading album list...")
    albums = []
    offset = 0
    while True:
        body = api_call(base, "getAlbumList2.view",
                        {**common, "type": "alphabeticalByName", "size": "500",
                         "offset": str(offset)})
        page = body.get("albumList2", {}).get("album", [])
        if isinstance(page, dict):
            page = [page]
        if not page:
            break
        albums.extend(page)
        offset += len(page)
        print(f"  found {len(albums)} albums", flush=True)
        if len(page) < 500:
            break

    print(f"Reading tracks from {len(albums)} albums...")
    raw_tracks: dict[str, dict] = {}

    def read_album(album: dict) -> list[dict]:
        album_id = str(album.get("id", ""))
        if not album_id:
            return []
        body = api_call(base, "getAlbum.view", {**common, "id": album_id})
        album_data = body.get("album", {})
        songs = album_data.get("song", [])
        if isinstance(songs, dict):
            songs = [songs]
        return songs

    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        futures = [pool.submit(read_album, album) for album in albums]
        for index, future in enumerate(concurrent.futures.as_completed(futures), 1):
            try:
                for song in future.result():
                    track_id = str(song.get("id", ""))
                    if not track_id:
                        continue
                    raw_tracks[track_id] = {
                        "id": stable_id(track_id),
                        "title": str(song.get("title") or "Unknown"),
                        "artist": str(song.get("artist") or "Unknown"),
                        "album": str(song.get("album") or "Unknown"),
                        "year": song.get("year"),
                        "genres": genre_names(song),
                    }
            except Exception as exc:
                print(f"  warning: an album could not be read: {exc}", file=sys.stderr)
            if index % 100 == 0 or index == len(futures):
                print(f"  processed {index}/{len(futures)} albums", flush=True)

    if not raw_tracks:
        print("No tracks were returned; nothing exported.", file=sys.stderr)
        return 1

    library_ids = set(raw_tracks)
    ordered_ids = sorted(library_ids)
    print(f"Found {len(ordered_ids)} tracks. Reading sonic-neighbour results...")
    failures = []
    profiles: dict[str, list[dict]] = {}

    def read_neighbors(track_id: str) -> tuple[str, list[dict]]:
        body = api_call(base, "getSonicSimilarTracks.view",
                        {**common, "id": track_id, "count": "12"})
        matches = body.get("sonicMatch", [])
        if isinstance(matches, dict):
            matches = [matches]
        found = {}
        for item in matches:
            entry = item.get("entry", {}) or {}
            other_id = str(entry.get("id", ""))
            try:
                score = float(item.get("similarity", 0.0))
            except (TypeError, ValueError):
                continue
            if score > 1.0:
                score /= 100.0
            if (not other_id or other_id == track_id or other_id not in library_ids
                    or score < MIN_SIMILARITY):
                continue
            found[other_id] = max(found.get(other_id, 0.0), min(score, 1.0))
        ranked = sorted(found.items(), key=lambda pair: (-pair[1], pair[0]))[:NEIGHBOR_LIMIT]
        return track_id, [
            {"track_id": stable_id(other_id), "similarity": score}
            for other_id, score in ranked
        ]

    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        futures = {pool.submit(read_neighbors, track_id): track_id for track_id in ordered_ids}
        for index, future in enumerate(concurrent.futures.as_completed(futures), 1):
            track_id = futures[future]
            try:
                _, neighbors = future.result()
                profiles[track_id] = neighbors
            except Exception as exc:
                failures.append(stable_id(track_id))
                profiles[track_id] = []
                print(f"  warning: similarity lookup failed for one track: {exc}",
                      file=sys.stderr)
            if index % 250 == 0 or index == len(futures):
                print(f"  processed {index}/{len(futures)} tracks", flush=True)

    tracks = []
    for raw_id in ordered_ids:
        item = dict(raw_tracks[raw_id])
        item["neighbors"] = profiles.get(raw_id, [])
        tracks.append(item)

    document = {
        "format": "naviradio-diagnostic-export-v1",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "track_count": len(tracks),
        "tracks_with_similarity_errors": len(failures),
        "tracks": tracks,
    }
    with open(args.output, "w", encoding="utf-8") as handle:
        json.dump(document, handle, ensure_ascii=False, separators=(",", ":"))

    print(f"Export complete: {args.output}")
    print(f"Tracks: {len(tracks)}; similarity lookups with errors: {len(failures)}")
    print("The export contains hashed track IDs, titles, artists, albums, years, genres,")
    print("and similarity scores. It does not contain credentials, server URLs, or audio.")
    print("Review the file before sharing it. It may reveal details of your music library.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
