mod genre_discovery;
mod ai_stations;
mod recommendation;
use genre_discovery::{discover_genres, genre_key};
use recommendation::{build_track_profile, extend_station, rank_recommendations, TrackProfile, DJ_TARGET};

use axum::{
    body::{Body, Bytes},
    extract::{ConnectInfo, Path, Query, State},
    http::{header::SET_COOKIE, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use md5::{Digest, Md5};
use rand::seq::SliceRandom;
use rand::Rng;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::{HashMap, HashSet},
    env,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone)]
struct AppState {
    db: Arc<Mutex<Connection>>,
    http: reqwest::Client,
    is_admin_port: bool,
    static_dir: String,
    logins: Arc<Mutex<HashMap<String, LoginStrike>>>,
    scan: Arc<Mutex<ScanStatus>>,
}

struct ScanStatus {
    running: bool,
    message: String,
    tracks: usize,
    stations: usize,
    error: String,
}

struct LoginStrike {
    fails: u32,
    open_at: Instant,
}

#[derive(Serialize, Deserialize, Clone)]
struct AppConfig {
    navidrome_url: String,
    navidrome_user: String,
    navidrome_pass: String,
    allow_navidrome_auth: bool,
    selected_folders: Vec<String>,
    fringe_percentage: u32,
    artist_cooldown: usize,
    min_station_tracks: usize,
    #[serde(default)]
    ai_base_url: String,
    #[serde(default)]
    ai_api_key: String,
    #[serde(default)]
    ai_model: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct Station {
    id: String,
    name: String,
    category: String,
    description: String,
    core_count: usize,
    fringe_count: usize,
    cover_id: String,
    cover_ids: Vec<String>,
    custom_icon: bool,
    is_favorite: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct TrackOut {
    id: String,
    title: String,
    artist: String,
    album: String,
    duration: u32,
    is_fringe: bool,
}

#[derive(Deserialize)]
struct LoginReq {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct QueueQuery {
    count: Option<usize>,
    exclude_artists: Option<String>,
    exclude_tracks: Option<String>,
}

#[derive(Deserialize)]
struct LocalUserReq {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct FavReq {
    favorite: bool,
}

#[derive(Deserialize)]
struct NameReq {
    name: String,
}

#[derive(Deserialize)]
struct TrackIdReq {
    track_id: String,
}

fn subsonic_auth_params(user: &str, pass: &str) -> Vec<(String, String)> {
    let salt: String = (0..8)
        .map(|_| rand::thread_rng().sample(rand::distributions::Alphanumeric) as char)
        .collect();
    let mut hasher = Md5::new();
    hasher.update(format!("{}{}", pass, salt).as_bytes());
    let token = hex::encode(hasher.finalize());
    vec![
        ("u".into(), user.into()),
        ("t".into(), token),
        ("s".into(), salt),
        ("v".into(), "1.16.1".into()),
        ("c".into(), "NaviRadio".into()),
        ("f".into(), "json".into()),
    ]
}

fn subsonic_password_params(user: &str, pass: &str) -> Vec<(String, String)> {
    vec![
        ("u".into(), user.into()),
        ("p".into(), pass.into()),
        ("v".into(), "1.16.1".into()),
        ("c".into(), "NaviRadio".into()),
        ("f".into(), "json".into()),
    ]
}

fn nd_auth_params(use_password: bool, user: &str, pass: &str) -> Vec<(String, String)> {
    if use_password {
        subsonic_password_params(user, pass)
    } else {
        subsonic_auth_params(user, pass)
    }
}

fn is_auth_error(message: &str) -> bool {
    let m = message.to_lowercase();
    m.contains("password") || m.contains("username") || m.contains("auth")
}

fn hash_pw(pw: &str) -> String {
    let mut h = Sha256::new();
    h.update(pw.as_bytes());
    hex::encode(h.finalize())
}

fn normalize_genre_text(raw: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for ch in raw.trim().to_lowercase().chars() {
        let mapped = match ch {
            '_' | '/' | ';' | '|' | '-' => ' ',
            other => other,
        };
        if mapped.is_whitespace() {
            if !out.is_empty() && !space {
                out.push(' ');
                space = true;
            }
        } else {
            out.push(mapped);
            space = false;
        }
    }
    out.trim().to_string()
}

fn clean_tag(raw: &str) -> Option<String> {
    let text = normalize_genre_text(raw);
    if text.is_empty()
        || text.chars().all(|ch| ch.is_ascii_digit())
        || matches!(
            text.as_str(),
            "unknown"
                | "other"
                | "various"
                | "misc"
                | "general"
                | "soundtrack"
                | "score"
                | "billboard"
                | "album"
                | "seen live"
                | "favorites"
                | "favourite"
                | "favorite"
                | "all"
                | "under 2000 listeners"
                | "spotify"
        )
    {
        return None;
    }
    Some(text)
}

fn title_tag(tag: &str) -> String {
    let mut words = Vec::new();
    for word in tag.split_whitespace() {
        let mut chars = word.chars();
        let Some(first) = chars.next() else { continue };
        let mut titled = first.to_uppercase().collect::<String>();
        titled.push_str(chars.as_str());
        words.push(titled);
    }
    if words.is_empty() {
        "Mix".to_string()
    } else {
        words.join(" ")
    }
}

fn usable_label_tag(raw: &str) -> Option<String> {
    let text = clean_tag(raw)?;
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() || words.len() > 3 {
        return None;
    }
    // "Alternative en Indie" is two styles glued together. It is not a station name.
    if words.iter().any(|word| {
        matches!(
            *word,
            "en" | "and" | "und" | "et" | "och" | "of" | "feat" | "featuring"
        )
    }) {
        return None;
    }
    Some(title_tag(&text))
}

fn canonical_genre(raw: &str) -> Option<String> {
    let cleaned = clean_tag(raw)?;
    usable_label_tag(&cleaned)
}

fn song_genre_raw(song: &serde_json::Value) -> Vec<String> {
    let mut raw = Vec::new();
    if let Some(items) = song["genres"].as_array() {
        for item in items {
            let name = item["name"]
                .as_str()
                .or_else(|| item.as_str())
                .unwrap_or("")
                .trim();
            if !name.is_empty() {
                raw.push(name.to_string());
            }
        }
    }
    if raw.is_empty() {
        let one = song["genre"].as_str().unwrap_or("").trim();
        if !one.is_empty() {
            raw.push(one.to_string());
        }
    }
    raw
}

fn sonic_matches(json: &serde_json::Value) -> Vec<(String, f64)> {
    let Some(items) = json["subsonic-response"]["sonicMatch"].as_array() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for item in items {
        let id = json_str(&item["entry"]["id"]);
        if id.is_empty() {
            continue;
        }
        let mut score = item["similarity"].as_f64().unwrap_or(0.0);
        if score > 1.0 {
            score /= 100.0;
        }
        if score > 0.0 {
            found.push((id, score));
        }
    }
    found
}

fn keep_strong(found: Vec<(String, f64)>, self_id: &str, library: &HashSet<String>) -> Vec<(String, f64)> {
    let mut found: Vec<(String, f64)> = found
        .into_iter()
        .filter(|(other, score)| other != self_id && library.contains(other) && *score >= 0.55)
        .collect();
    // The absolute 0.55 floor is the rule. A per-seed relative cutoff can
    // discard otherwise valid evidence from independent source tracks.
    // Navidrome normally returns strongest matches first, but do not rely on
    // response ordering when selecting the bounded profile/station neighbourhood.
    found.sort_by(|(left_id, left_score), (right_id, right_score)| {
        right_score
            .total_cmp(left_score)
            .then(left_id.cmp(right_id))
    });
    found.truncate(8);
    found
}

fn decade_label(year: u16) -> Option<&'static str> {
    Some(match year {
        1950..=1959 => "50s",
        1960..=1969 => "60s",
        1970..=1979 => "70s",
        1980..=1989 => "80s",
        1990..=1999 => "90s",
        2000..=2009 => "2000s",
        2010..=2019 => "2010s",
        2020..=2029 => "2020s",
        _ => return None,
    })
}

fn decade_index(label: &str) -> u16 {
    match label {
        "50s" => 1950,
        "60s" => 1960,
        "70s" => 1970,
        "80s" => 1980,
        "90s" => 1990,
        "2000s" => 2000,
        "2010s" => 2010,
        "2020s" => 2020,
        _ => 0,
    }
}

fn family_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !slug.is_empty() {
            slug.push('-');
            dash = true;
        }
    }
    slug.trim_matches('-').to_string()
}

async fn audiomuse_neighbors(
    state: &AppState,
    base: &str,
    auth: &NdAuth,
    ids: &[String],
    library: &HashSet<String>,
) -> HashMap<String, Vec<(String, f64)>> {
    let mut neighbors: HashMap<String, Vec<(String, f64)>> = HashMap::new();
    let total = ids.len();
    let mut done = 0usize;
    let mut used_scores = false;
    for chunk in ids.chunks(6) {
        let mut jobs = Vec::new();
        for id in chunk {
            let state = state.clone();
            let base = base.to_string();
            let auth = auth.clone();
            let id = id.clone();
            let library = library.clone();
            jobs.push(tokio::spawn(async move {
                let mut params = nd_params(&auth);
                params.push(("id".into(), id.clone()));
                params.push(("count".into(), "12".into()));
                let scored = match subsonic_get(&state, &base, "getSonicSimilarTracks.view", params).await {
                    Ok(json) => sonic_matches(&json),
                    Err(err) => {
                        log_ha(&format!("sonic similarity unavailable for {id}: {err}"));
                        Vec::new()
                    }
                };
                let kept = keep_strong(scored, &id, &library);
                let found = !kept.is_empty();
                (id, kept, found)
            }));
        }
        for job in jobs {
            let Ok((id, found, scored)) = job.await else {
                continue;
            };
            done += 1;
            if scored {
                used_scores = true;
            }
            if !found.is_empty() {
                neighbors.insert(id, found);
            }
        }
        if done == total || done % 60 == 0 {
            log_ha(&format!("audiomuse similar {done}/{total}"));
        }
    }
    if used_scores {
        log_ha("audiomuse similarity scores came from getSonicSimilarTracks");
    } else {
        log_ha("getSonicSimilarTracks returned no usable scores");
    }
    neighbors
}


fn init_db(path: &str) -> Connection {
    let conn = Connection::open(path).expect("Failed to open SQLite DB");
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS local_users (
            username TEXT PRIMARY KEY,
            password_hash TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS sessions (
            token TEXT PRIMARY KEY,
            username TEXT NOT NULL,
            created_at INTEGER DEFAULT (strftime('%s','now'))
        );
        CREATE TABLE IF NOT EXISTS tracks (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            artist TEXT NOT NULL,
            artist_id TEXT NOT NULL,
            album TEXT NOT NULL,
            genre TEXT NOT NULL,
            cluster TEXT NOT NULL,
            duration INTEGER NOT NULL,
            cover_id TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS track_metadata (
            track_id TEXT PRIMARY KEY,
            year INTEGER NOT NULL DEFAULT 0,
            raw_genres_json TEXT NOT NULL DEFAULT '[]'
        );
        CREATE TABLE IF NOT EXISTS track_genres (
            track_id TEXT NOT NULL,
            genre_key TEXT NOT NULL,
            display_name TEXT NOT NULL,
            PRIMARY KEY (track_id, genre_key)
        );
        CREATE INDEX IF NOT EXISTS idx_track_genres_key ON track_genres(genre_key);
        CREATE TABLE IF NOT EXISTS track_profiles (
            track_id TEXT PRIMARY KEY,
            profile_version INTEGER NOT NULL,
            profile_json TEXT NOT NULL,
            neighbor_count INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_track_profiles_version ON track_profiles(profile_version);
        CREATE TABLE IF NOT EXISTS genre_nodes (
            genre_key TEXT PRIMARY KEY,
            display_name TEXT NOT NULL,
            track_count INTEGER NOT NULL,
            artist_count INTEGER NOT NULL,
            family_key TEXT NOT NULL,
            family_label TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS genre_relationships (
            genre_a TEXT NOT NULL,
            genre_b TEXT NOT NULL,
            same_track_count INTEGER NOT NULL,
            sonic_track_pairs INTEGER NOT NULL,
            sonic_weight REAL NOT NULL,
            shared_artist_count INTEGER NOT NULL,
            affinity REAL NOT NULL,
            broader_genre TEXT,
            PRIMARY KEY (genre_a, genre_b)
        );
        CREATE TABLE IF NOT EXISTS similar_artists (
            artist_name TEXT NOT NULL,
            similar_name TEXT NOT NULL,
            PRIMARY KEY (artist_name, similar_name)
        );
        CREATE TABLE IF NOT EXISTS stations (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            category TEXT NOT NULL,
            description TEXT NOT NULL,
            core_tracks_json TEXT NOT NULL,
            fringe_tracks_json TEXT NOT NULL,
            cover_id TEXT NOT NULL,
            is_favorite INTEGER DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS station_reasons (
            station_id TEXT NOT NULL,
            track_id TEXT NOT NULL,
            reason TEXT NOT NULL,
            PRIMARY KEY (station_id, track_id)
        );
        CREATE TABLE IF NOT EXISTS favorite_lists (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS favorite_tracks (
            list_id TEXT NOT NULL,
            track_id TEXT NOT NULL,
            PRIMARY KEY (list_id, track_id)
        );
        CREATE TABLE IF NOT EXISTS custom_icons (
            id TEXT PRIMARY KEY,
            png BLOB NOT NULL
        );
        ",
    )
    .expect("Failed to initialize database schema");
    // 100 was the old clamp. The box could not be set lower, and the scan did not use it.
    let migrated: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'min_tracks_floor_fixed'",
            [],
            |row| row.get(0),
        )
        .unwrap_or_else(|_| "0".into());
    if migrated != "1" {
        let current: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'min_station_tracks'",
                [],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| "100".into());
        if current == "100" || current.is_empty() {
            let _ = conn.execute(
                "INSERT INTO settings (key, value) VALUES ('min_station_tracks', '10')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            );
        }
        let _ = conn.execute(
            "INSERT INTO settings (key, value) VALUES ('min_tracks_floor_fixed', '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        );
    }
    conn
}

fn load_config(conn: &Connection) -> AppConfig {
    let get_val = |k: &str, def: &str| -> String {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", params![k], |r| {
            r.get(0)
        })
        .unwrap_or_else(|_| def.to_string())
    };

    let def_url = env::var("DEFAULT_ND_URL").unwrap_or_default();
    let def_user = env::var("DEFAULT_ND_USER").unwrap_or_default();
    let def_pass = env::var("DEFAULT_ND_PASS").unwrap_or_default();
    let def_fringe = env::var("DEFAULT_FRINGE").unwrap_or_else(|_| "25".into());
    let def_cool = env::var("DEFAULT_COOLDOWN").unwrap_or_else(|_| "6".into());
    let def_min = env::var("DEFAULT_MIN_TRACKS").unwrap_or_else(|_| "10".into());

    let folders_raw = get_val("selected_folders", "[]");
    let selected_folders: Vec<String> = serde_json::from_str(&folders_raw).unwrap_or_default();

    AppConfig {
        navidrome_url: get_val("navidrome_url", &def_url).trim_end_matches('/').to_string(),
        navidrome_user: get_val("navidrome_user", &def_user),
        navidrome_pass: get_val("navidrome_pass", &def_pass),
        allow_navidrome_auth: get_val("allow_navidrome_auth", "true") == "true",
        selected_folders,
        fringe_percentage: get_val("fringe_percentage", &def_fringe).parse().unwrap_or(25),
        artist_cooldown: get_val("artist_cooldown", &def_cool).parse().unwrap_or(6),
        min_station_tracks: get_val("min_station_tracks", &def_min)
            .parse::<usize>()
            .unwrap_or(10)
            .clamp(1, 1000),
        ai_base_url: {
            let saved = get_val("ai_base_url", "https://api.x.ai/v1");
            if saved.trim().is_empty() {
                "https://api.x.ai/v1".to_string()
            } else {
                saved.trim_end_matches('/').to_string()
            }
        },
        ai_api_key: get_val("ai_api_key", ""),
        ai_model: {
            let saved = get_val("ai_model", "grok-4");
            if saved.trim().is_empty() {
                "grok-4".to_string()
            } else {
                saved.trim().to_string()
            }
        },
    }
}

fn save_setting(conn: &Connection, key: &str, value: &str) {
    let _ = conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    );
}

fn is_private_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn client_ip(headers: &HeaderMap, peer: SocketAddr) -> String {
    if is_private_peer(peer.ip()) {
        if let Some(real) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
            let ip = real.trim();
            if !ip.is_empty() {
                return ip.to_string();
            }
        }
        if let Some(forwarded) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(first) = forwarded.split(',').next() {
                let ip = first.trim();
                if !ip.is_empty() {
                    return ip.to_string();
                }
            }
        }
    }
    peer.ip().to_string()
}

fn pause_after(fails: u32) -> Duration {
    let secs = match fails {
        0..=4 => 0,
        5..=7 => 60,
        8..=11 => 300,
        _ => 900,
    };
    Duration::from_secs(secs)
}

fn login_pause_secs(guard: &HashMap<String, LoginStrike>, ip: &str) -> Option<u64> {
    let strike = guard.get(ip)?;
    let now = Instant::now();
    if strike.open_at > now {
        Some((strike.open_at - now).as_secs().max(1))
    } else {
        None
    }
}

fn note_login_failure(guard: &mut HashMap<String, LoginStrike>, ip: &str) {
    if guard.len() > 256 {
        let now = Instant::now();
        guard.retain(|_, strike| strike.open_at > now);
    }
    let strike = guard.entry(ip.to_string()).or_insert(LoginStrike {
        fails: 0,
        open_at: Instant::now(),
    });
    if strike.open_at + Duration::from_secs(1800) < Instant::now() {
        strike.fails = 0;
    }
    strike.fails = strike.fails.saturating_add(1);
    strike.open_at = Instant::now() + pause_after(strike.fails);
}

fn pause_message(seconds: u64) -> String {
    let wait = if seconds < 90 {
        "about a minute".to_string()
    } else {
        format!("about {} minutes", (seconds + 59) / 60)
    };
    format!(
        "Too many wrong passwords from this address. Try again in {wait}. The account is not locked."
    )
}

fn request_is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(',')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("https")
        })
        .unwrap_or(false)
}

fn session_cookie(token: &str, secure: bool) -> HeaderValue {
    let mut raw = format!(
        "naviradio_session={token}; HttpOnly; Path=/; SameSite=Lax; Max-Age=2592000"
    );
    if secure {
        raw.push_str("; Secure");
    }
    HeaderValue::from_str(&raw).expect("session cookie")
}

fn clear_session_cookie(secure: bool) -> HeaderValue {
    let mut raw = "naviradio_session=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0".to_string();
    if secure {
        raw.push_str("; Secure");
    }
    HeaderValue::from_str(&raw).expect("clear cookie")
}

fn presented_token(headers: &HeaderMap) -> Option<String> {
    if let Some(auth) = headers.get("authorization").and_then(|h| h.to_str().ok()) {
        if let Some(token) = auth.strip_prefix("Bearer ") {
            let token = token.trim();
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    let cookie = headers.get("cookie").and_then(|h| h.to_str().ok())?;
    for part in cookie.split(';') {
        if let Some(val) = part.trim().strip_prefix("naviradio_session=") {
            let val = val.trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn session_is_valid(state: &AppState, token: &str) -> bool {
    let conn = state.db.lock().unwrap();
    conn.query_row(
        "SELECT COUNT(*) FROM sessions WHERE token = ?1",
        params![token],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
        > 0
}

fn known_media_id(state: &AppState, id: &str) -> bool {
    let conn = state.db.lock().unwrap();
    let in_tracks: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tracks WHERE id = ?1 OR cover_id = ?1",
            params![id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if in_tracks > 0 {
        return true;
    }
    let in_stations: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM stations WHERE cover_id = ?1",
            params![id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    in_stations > 0
}

fn is_authenticated(state: &AppState, headers: &HeaderMap) -> bool {
    if state.is_admin_port {
        return true;
    }
    match presented_token(headers) {
        Some(token) => session_is_valid(state, &token),
        None => false,
    }
}

async fn index_html(State(state): State<AppState>) -> impl IntoResponse {
    let path = format!("{}/index.html", state.static_dir);
    match tokio::fs::read_to_string(&path).await {
        Ok(content) => Html(content).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Missing index.html").into_response(),
    }
}

async fn api_context(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let token = presented_token(&headers);
    let authed = if state.is_admin_port {
        true
    } else {
        token
            .as_deref()
            .map(|t| session_is_valid(&state, t))
            .unwrap_or(false)
    };
    let conn = state.db.lock().unwrap();
    let track_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
        .unwrap_or(0);
    let station_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM stations", [], |r| r.get(0))
        .unwrap_or(0);
    drop(conn);

    let mut resp = Json(serde_json::json!({
        "is_admin": state.is_admin_port,
        "authenticated": authed,
        "track_count": track_count,
        "station_count": station_count
    }))
    .into_response();
    if authed && !state.is_admin_port {
        if let Some(token) = token {
            resp.headers_mut().insert(
                SET_COOKIE,
                session_cookie(&token, request_is_https(&headers)),
            );
        }
    }
    resp
}

fn finish_login(token: String, username: &str, headers: &HeaderMap) -> Response {
    let mut resp = Json(serde_json::json!({ "token": token, "username": username })).into_response();
    resp.headers_mut().insert(
        SET_COOKIE,
        session_cookie(&token, request_is_https(headers)),
    );
    resp
}

async fn api_login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<LoginReq>,
) -> Result<Response, (StatusCode, String)> {
    let ip = client_ip(&headers, peer);
    {
        let guard = state.logins.lock().unwrap();
        if let Some(seconds) = login_pause_secs(&guard, &ip) {
            log_ha(&format!("login paused ip={ip} seconds={seconds}"));
            return Err((StatusCode::TOO_MANY_REQUESTS, pause_message(seconds)));
        }
    }

    let cfg = {
        let conn = state.db.lock().unwrap();
        let pw_hash = hash_pw(&req.password);
        let local_ok: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM local_users WHERE username = ?1 AND password_hash = ?2",
                params![req.username.trim(), pw_hash],
                |r| r.get(0),
            )
            .unwrap_or(0);

        if local_ok > 0 {
            let token = uuid::Uuid::new_v4().to_string();
            let _ = conn.execute(
                "INSERT INTO sessions (token, username) VALUES (?1, ?2)",
                params![token, req.username.trim()],
            );
            drop(conn);
            state.logins.lock().unwrap().remove(&ip);
            return Ok(finish_login(token, req.username.trim(), &headers));
        }
        load_config(&conn)
    };

    if !cfg.allow_navidrome_auth {
        note_login_failure(&mut state.logins.lock().unwrap(), &ip);
        return Err((StatusCode::UNAUTHORIZED, "Invalid credentials".into()));
    }

    let params = subsonic_auth_params(req.username.trim(), &req.password);
    let url = format!("{}/rest/ping.view", cfg.navidrome_url);
    let resp = state
        .http
        .get(&url)
        .query(&params)
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Navidrome unreachable: {}", e)))?;

    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|_| (StatusCode::BAD_GATEWAY, "Invalid Subsonic response".into()))?;

    if body["subsonic-response"]["status"].as_str() == Some("ok") {
        state.logins.lock().unwrap().remove(&ip);
        let token = uuid::Uuid::new_v4().to_string();
        let conn = state.db.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO sessions (token, username) VALUES (?1, ?2)",
            params![token, req.username.trim()],
        );
        Ok(finish_login(token, req.username.trim(), &headers))
    } else {
        note_login_failure(&mut state.logins.lock().unwrap(), &ip);
        log_ha(&format!("login failed ip={ip}"));
        Err((StatusCode::UNAUTHORIZED, "Invalid credentials".into()))
    }
}

async fn api_stations(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Station>>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT id, name, category, description, core_tracks_json, fringe_tracks_json, cover_id, is_favorite FROM stations ORDER BY is_favorite DESC, category ASC, name ASC")
        .unwrap();

    let rows: Vec<(String, String, String, String, Vec<String>, Vec<String>, String, bool)> = stmt
        .query_map([], |row| {
            let core_raw: String = row.get(4)?;
            let fringe_raw: String = row.get(5)?;
            let core: Vec<String> = serde_json::from_str(&core_raw).unwrap_or_default();
            let fringe: Vec<String> = serde_json::from_str(&fringe_raw).unwrap_or_default();
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                core,
                fringe,
                row.get(6)?,
                row.get::<_, i64>(7)? == 1,
            ))
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    drop(stmt);

    let list = rows
        .into_iter()
        .map(|(id, name, category, description, core, fringe, cover_id, is_favorite)| {
            let core_count = core.len();
            let fringe_count = fringe.len();
            let mut track_ids = core;
            track_ids.extend(fringe);
            let cover_ids = collage_covers(&conn, &track_ids);
            let custom_icon = has_custom_icon(&conn, &id);
            Station {
                id,
                name,
                category,
                description,
                core_count,
                fringe_count,
                cover_id: if cover_ids.is_empty() { cover_id } else { cover_ids[0].clone() },
                cover_ids,
                custom_icon,
                is_favorite,
            }
        })
        .collect();

    Ok(Json(list))
}

fn collage_covers(conn: &Connection, track_ids: &[String]) -> Vec<String> {
    let mut covers = Vec::new();
    let mut seen = HashSet::new();
    for id in track_ids {
        if covers.len() >= 6 {
            break;
        }
        let cover: String = match conn.query_row(
            "SELECT cover_id FROM tracks WHERE id = ?1",
            params![id],
            |row| row.get(0),
        ) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if cover.is_empty() || !seen.insert(cover.clone()) {
            continue;
        }
        covers.push(cover);
    }
    covers
}

fn has_custom_icon(conn: &Connection, id: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM custom_icons WHERE id = ?1",
        params![id],
        |_| Ok(true),
    )
    .unwrap_or(false)
}

async fn api_toggle_favorite(
    State(state): State<AppState>,
    Path(station_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FavReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let val = if req.favorite { 1 } else { 0 };
    let conn = state.db.lock().unwrap();
    let _ = conn.execute(
        "UPDATE stations SET is_favorite = ?1 WHERE id = ?2",
        params![val, station_id],
    );
    Ok(Json(serde_json::json!({ "status": "ok", "is_favorite": val })))
}

async fn api_favorites(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let mut lists = Vec::new();
    let mut stmt = conn
        .prepare("SELECT id, name FROM favorite_lists ORDER BY name COLLATE NOCASE")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let rows: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    for (id, name) in rows {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM favorite_tracks WHERE list_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let cover_ids: Vec<String> = match conn.prepare(
            "SELECT t.cover_id FROM favorite_tracks f
             JOIN tracks t ON t.id = f.track_id
             WHERE f.list_id = ?1 AND t.cover_id != ''
             GROUP BY t.cover_id
             ORDER BY MIN(f.rowid)
             LIMIT 6",
        ) {
            Ok(mut cover_stmt) => cover_stmt
                .query_map(params![id], |row| row.get(0))
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let custom_icon = has_custom_icon(&conn, &id);
        lists.push(serde_json::json!({
            "id": id,
            "name": name,
            "count": count,
            "cover_id": cover_ids.first().cloned().unwrap_or_default(),
            "cover_ids": cover_ids,
            "custom_icon": custom_icon,
        }));
    }
    let mut count_stmt = conn
        .prepare("SELECT track_id, COUNT(*) FROM favorite_tracks GROUP BY track_id")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let counted: Vec<(String, i64)> = count_stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .filter_map(Result::ok)
        .collect();
    let mut track_ids = Vec::new();
    let mut counts = serde_json::Map::new();
    for (id, n) in counted {
        counts.insert(id.clone(), serde_json::json!(n));
        track_ids.push(id);
    }
    Ok(Json(serde_json::json!({ "lists": lists, "track_ids": track_ids, "counts": counts })))
}

async fn api_favorite_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<NameReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let name = req.name.trim();
    if name.is_empty() || name.len() > 80 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let id = format!("fav-{}", uuid::Uuid::new_v4());
    let conn = state.db.lock().unwrap();
    conn.execute(
        "INSERT INTO favorite_lists (id, name) VALUES (?1, ?2)",
        params![id, name],
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(serde_json::json!({ "id": id, "name": name })))
}

async fn api_favorite_rename(
    State(state): State<AppState>,
    Path(list_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<NameReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let name = req.name.trim();
    if name.is_empty() || name.len() > 80 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let conn = state.db.lock().unwrap();
    let changed = conn
        .execute(
            "UPDATE favorite_lists SET name = ?1 WHERE id = ?2",
            params![name, list_id],
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if changed == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(serde_json::json!({ "id": list_id, "name": name })))
}

async fn api_favorite_add_track(
    State(state): State<AppState>,
    Path(list_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<TrackIdReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM favorite_lists WHERE id = ?1",
            params![list_id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if exists == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    conn.execute(
        "INSERT OR IGNORE INTO favorite_tracks (list_id, track_id) VALUES (?1, ?2)",
        params![list_id, req.track_id],
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

async fn api_favorite_remove_track(
    State(state): State<AppState>,
    Path((list_id, track_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    conn.execute(
        "DELETE FROM favorite_tracks WHERE list_id = ?1 AND track_id = ?2",
        params![list_id, track_id],
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

async fn api_favorite_tracks(
    State(state): State<AppState>,
    Path(list_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<TrackOut>>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.title, t.artist, t.album, t.duration
             FROM favorite_tracks f
             JOIN tracks t ON t.id = f.track_id
             WHERE f.list_id = ?1
             ORDER BY t.artist, t.album, t.title",
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let tracks = stmt
        .query_map(params![list_id], |row| {
            Ok(TrackOut {
                id: row.get(0)?,
                title: row.get(1)?,
                artist: row.get(2)?,
                album: row.get(3)?,
                duration: row.get(4)?,
                is_fringe: false,
            })
        })
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(tracks))
}

async fn api_station_tracks(
    State(state): State<AppState>,
    Path(station_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<TrackOut>>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let (core_raw, fringe_raw): (String, String) = conn
        .query_row(
            "SELECT core_tracks_json, fringe_tracks_json FROM stations WHERE id = ?1",
            params![station_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| StatusCode::NOT_FOUND)?;

    let core_ids: Vec<String> = serde_json::from_str(&core_raw).unwrap_or_default();
    let fringe_ids: Vec<String> = serde_json::from_str(&fringe_raw).unwrap_or_default();

    let mut load = |ids: &[String], is_fringe: bool, out: &mut Vec<TrackOut>| {
        for tid in ids {
            if let Ok(t) = conn.query_row(
                "SELECT id, title, artist, album, duration FROM tracks WHERE id = ?1",
                params![tid],
                |r| {
                    Ok(TrackOut {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        artist: r.get(2)?,
                        album: r.get(3)?,
                        duration: r.get(4)?,
                        is_fringe,
                    })
                },
            ) {
                out.push(t);
            }
        }
    };

    let mut tracks = Vec::new();
    load(&core_ids, false, &mut tracks);
    load(&fringe_ids, true, &mut tracks);
    tracks.sort_by(|a, b| {
        a.artist
            .to_lowercase()
            .cmp(&b.artist.to_lowercase())
            .then(a.album.to_lowercase().cmp(&b.album.to_lowercase()))
            .then(a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    Ok(Json(tracks))
}

async fn api_station_reasons(
    State(state): State<AppState>,
    Path(station_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<serde_json::Value>>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT r.track_id, t.title, t.artist, r.reason
             FROM station_reasons r
             LEFT JOIN tracks t ON t.id = r.track_id
             WHERE r.station_id = ?1
             ORDER BY t.artist, t.title",
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let rows = stmt
        .query_map(params![station_id], |row| {
            Ok(serde_json::json!({
                "id": row.get::<_, String>(0)?,
                "title": row.get::<_, String>(1).unwrap_or_default(),
                "artist": row.get::<_, String>(2).unwrap_or_default(),
                "reason": row.get::<_, String>(3)?,
            }))
        })
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows.filter_map(Result::ok).collect()))
}

fn era_years(station_id: &str) -> Option<(u16, u16)> {
    let rest = station_id.strip_prefix("era-")?;
    let decade = rest.split_once('-').map(|(decade, _)| decade).unwrap_or(rest);
    let start = decade_index(decade);
    if start == 0 {
        return None;
    }
    Some((start, start + 9))
}

async fn api_station_dj(
    State(state): State<AppState>,
    Path(station_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<serde_json::Value>>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let (category, core_raw): (String, String) = conn
        .query_row(
            "SELECT category, core_tracks_json FROM stations WHERE id = ?1",
            params![station_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if category != "Era Stations" {
        return Ok(Json(Vec::new()));
    }
    let years = era_years(&station_id);
    let core_ids: Vec<String> = serde_json::from_str(&core_raw).unwrap_or_default();
    let profiles = load_profiles(&conn)?;
    let additions = extend_station(&core_ids, &profiles, years, DJ_TARGET);
    let mut out = Vec::new();
    for addition in additions {
        if let Ok((title, artist, album, duration)) = conn.query_row(
            "SELECT title, artist, album, duration FROM tracks WHERE id = ?1",
            params![addition.track_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, u32>(3)?)),
        ) {
            out.push(serde_json::json!({
                "id": addition.track_id,
                "title": title,
                "artist": artist,
                "album": album,
                "duration": duration,
                "is_fringe": true,
                "reason": addition.reason,
            }));
        }
    }
    Ok(Json(out))
}

async fn api_station_queue(
    State(state): State<AppState>,
    Path(station_id): Path<String>,
    Query(q): Query<QueueQuery>,
    headers: HeaderMap,
) -> Result<Json<Vec<TrackOut>>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let batch_size = q.count.unwrap_or(20).min(100);
    let conn = state.db.lock().unwrap();
    let cfg = load_config(&conn);

    let (core_raw, fringe_raw): (String, String) = conn
        .query_row(
            "SELECT core_tracks_json, fringe_tracks_json FROM stations WHERE id = ?1",
            params![station_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| StatusCode::NOT_FOUND)?;

    let core_ids: Vec<String> = serde_json::from_str(&core_raw).unwrap_or_default();
    let fringe_ids: Vec<String> = serde_json::from_str(&fringe_raw).unwrap_or_default();

    let mut load_tracks = |ids: &[String], is_fringe: bool| -> Vec<TrackOut> {
        let mut out = Vec::new();
        for tid in ids {
            if let Ok(t) = conn.query_row(
                "SELECT id, title, artist, album, duration FROM tracks WHERE id = ?1",
                params![tid],
                |r| {
                    Ok(TrackOut {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        artist: r.get(2)?,
                        album: r.get(3)?,
                        duration: r.get(4)?,
                        is_fringe,
                    })
                },
            ) {
                out.push(t);
            }
        }
        out
    };

    let mut core_pool = load_tracks(&core_ids, false);
    let mut fringe_pool = load_tracks(&fringe_ids, true);

    let mut rng = rand::thread_rng();
    core_pool.shuffle(&mut rng);
    fringe_pool.shuffle(&mut rng);

    let mut recent_artists: Vec<String> = q
        .exclude_artists
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();

    let mut used_tracks: HashSet<String> = q
        .exclude_tracks
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();

    let mut queue = Vec::new();
    let cooldown = cfg.artist_cooldown;

    for _ in 0..batch_size {
        let want_fringe =
            !fringe_pool.is_empty() && rng.gen_range(0..100) < cfg.fringe_percentage;
        let (primary, secondary) = if want_fringe {
            (&mut fringe_pool, &mut core_pool)
        } else {
            (&mut core_pool, &mut fringe_pool)
        };

        let pick_idx = primary
            .iter()
            .position(|t| {
                !used_tracks.contains(&t.id)
                    && !recent_artists.contains(&t.artist.to_lowercase())
            })
            .or_else(|| {
                primary
                    .iter()
                    .position(|t| !recent_artists.contains(&t.artist.to_lowercase()))
            });

        if let Some(idx) = pick_idx {
            let chosen = primary.remove(idx);
            used_tracks.insert(chosen.id.clone());
            recent_artists.push(chosen.artist.to_lowercase());
            if recent_artists.len() > cooldown {
                recent_artists.remove(0);
            }
            primary.push(chosen.clone());
            queue.push(chosen);
        } else if let Some(idx) = secondary
            .iter()
            .position(|t| !recent_artists.contains(&t.artist.to_lowercase()))
            .or(if !primary.is_empty() { Some(0) } else { None })
        {
            let pool = if idx < secondary.len()
                && !recent_artists.contains(&secondary[idx].artist.to_lowercase())
            {
                secondary
            } else {
                primary
            };
            if !pool.is_empty() {
                let safe_idx = idx.min(pool.len() - 1);
                let chosen = pool.remove(safe_idx);
                used_tracks.insert(chosen.id.clone());
                recent_artists.push(chosen.artist.to_lowercase());
                if recent_artists.len() > cooldown {
                    recent_artists.remove(0);
                }
                pool.push(chosen.clone());
                queue.push(chosen);
            }
        }
    }

    Ok(Json(queue))
}

async fn api_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = presented_token(&headers) {
        let conn = state.db.lock().unwrap();
        let _ = conn.execute("DELETE FROM sessions WHERE token = ?1", params![token]);
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(
        SET_COOKIE,
        clear_session_cookie(request_is_https(&headers)),
    );
    resp
}

async fn proxy_stream(
    State(state): State<AppState>,
    Path(track_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !known_media_id(&state, &track_id) {
        return Err(StatusCode::NOT_FOUND);
    }
    let cfg = {
        let conn = state.db.lock().unwrap();
        load_config(&conn)
    };
    let params = subsonic_auth_params(&cfg.navidrome_user, &cfg.navidrome_pass);
    let mut url = reqwest::Url::parse(&format!("{}/rest/stream.view", cfg.navidrome_url))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    {
        let mut qp = url.query_pairs_mut();
        for (k, v) in params {
            qp.append_pair(&k, &v);
        }
        qp.append_pair("id", &track_id);
    }

    let mut req = state.http.get(url);
    if let Some(range) = headers.get("Range") {
        req = req.header("Range", range);
    }

    let upstream = req.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    let status = StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::OK);
    let mut resp_builder = Response::builder().status(status);

    for h in ["content-type", "content-length", "accept-ranges", "content-range"] {
        if let Some(val) = upstream.headers().get(h) {
            resp_builder = resp_builder.header(h, val);
        }
    }

    let body = Body::from_stream(upstream.bytes_stream());
    resp_builder.body(body).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn api_icon_get(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let png: Vec<u8> = conn
        .query_row(
            "SELECT png FROM custom_icons WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Response::builder()
        .header("content-type", "image/png")
        .header("cache-control", "no-cache")
        .body(Body::from(png))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn api_icon_save(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if body.len() < 8 || body.len() > 2_000_000 || &body[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let conn = state.db.lock().unwrap();
    let known: i64 = conn
        .query_row(
            "SELECT
                (SELECT COUNT(*) FROM stations WHERE id = ?1) +
                (SELECT COUNT(*) FROM favorite_lists WHERE id = ?1)",
            params![id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if known == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    conn.execute(
        "INSERT OR REPLACE INTO custom_icons (id, png) VALUES (?1, ?2)",
        params![id, body.as_ref()],
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

async fn api_icon_delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    conn.execute("DELETE FROM custom_icons WHERE id = ?1", params![id])
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

async fn proxy_cover(
    State(state): State<AppState>,
    Path(cover_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !known_media_id(&state, &cover_id) {
        return Err(StatusCode::NOT_FOUND);
    }
    let cfg = {
        let conn = state.db.lock().unwrap();
        load_config(&conn)
    };
    let mut params = subsonic_auth_params(&cfg.navidrome_user, &cfg.navidrome_pass);
    params.push(("id".into(), cover_id));
    params.push(("size".into(), "300".into()));

    let url = format!("{}/rest/getCoverArt.view", cfg.navidrome_url);
    let upstream = state
        .http
        .get(&url)
        .query(&params)
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;

    let mut resp_builder = Response::builder().status(StatusCode::OK);
    if let Some(ct) = upstream.headers().get("content-type") {
        resp_builder = resp_builder.header("content-type", ct);
    }
    let body = Body::from_stream(upstream.bytes_stream());
    resp_builder.body(body).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn admin_get_config(State(state): State<AppState>) -> impl IntoResponse {
    let cfg = {
        let conn = state.db.lock().unwrap();
        load_config(&conn)
    };
    let params = subsonic_auth_params(&cfg.navidrome_user, &cfg.navidrome_pass);
    let folder_url = format!("{}/rest/getMusicFolders.view", cfg.navidrome_url);
    let mut folders = Vec::new();
    if let Ok(resp) = state.http.get(&folder_url).query(&params).send().await {
        if let Ok(json) = resp.json::<serde_json::Value>().await {
            if let Some(arr) = json["subsonic-response"]["musicFolders"]["musicFolder"].as_array() {
                for f in arr {
                    folders.push(serde_json::json!({
                        "id": f["id"].to_string().trim_matches('"'),
                        "name": f["name"].as_str().unwrap_or("Library")
                    }));
                }
            }
        }
    }

    let users: Vec<String> = {
        let conn = state.db.lock().unwrap();
        let mut stmt = conn.prepare("SELECT username FROM local_users ORDER BY username").unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().filter_map(Result::ok).collect()
    };

    Json(serde_json::json!({
        "config": {
            "navidrome_url": cfg.navidrome_url,
            "navidrome_user": cfg.navidrome_user,
            "allow_navidrome_auth": cfg.allow_navidrome_auth,
            "selected_folders": cfg.selected_folders,
            "fringe_percentage": cfg.fringe_percentage,
            "artist_cooldown": cfg.artist_cooldown,
            "min_station_tracks": cfg.min_station_tracks,
            "password_saved": !cfg.navidrome_pass.is_empty(),
            "ai_base_url": cfg.ai_base_url,
            "ai_model": cfg.ai_model,
            "ai_key_saved": !cfg.ai_api_key.trim().is_empty()
        },
        "available_folders": folders,
        "local_users": users
    }))
}

async fn admin_save_config(
    State(state): State<AppState>,
    Json(cfg): Json<AppConfig>,
) -> impl IntoResponse {
    let conn = state.db.lock().unwrap();
    save_setting(&conn, "navidrome_url", cfg.navidrome_url.trim_end_matches('/'));
    save_setting(&conn, "navidrome_user", &cfg.navidrome_user);
    if !cfg.navidrome_pass.is_empty() {
        save_setting(&conn, "navidrome_pass", &cfg.navidrome_pass);
    }
    save_setting(
        &conn,
        "allow_navidrome_auth",
        if cfg.allow_navidrome_auth { "true" } else { "false" },
    );
    save_setting(
        &conn,
        "selected_folders",
        &serde_json::to_string(&cfg.selected_folders).unwrap_or_else(|_| "[]".into()),
    );
    save_setting(&conn, "fringe_percentage", &cfg.fringe_percentage.to_string());
    save_setting(&conn, "artist_cooldown", &cfg.artist_cooldown.to_string());
    save_setting(&conn, "min_station_tracks", &cfg.min_station_tracks.to_string());
    let ai_url = if cfg.ai_base_url.trim().is_empty() {
        "https://api.x.ai/v1".to_string()
    } else {
        cfg.ai_base_url.trim_end_matches('/').to_string()
    };
    let ai_model = if cfg.ai_model.trim().is_empty() {
        "grok-4".to_string()
    } else {
        cfg.ai_model.trim().to_string()
    };
    save_setting(&conn, "ai_base_url", &ai_url);
    save_setting(&conn, "ai_model", &ai_model);
    if !cfg.ai_api_key.trim().is_empty() {
        save_setting(&conn, "ai_api_key", cfg.ai_api_key.trim());
    }

    Json(serde_json::json!({ "status": "saved" }))
}

async fn admin_add_user(
    State(state): State<AppState>,
    Json(u): Json<LocalUserReq>,
) -> impl IntoResponse {
    let conn = state.db.lock().unwrap();
    let _ = conn.execute(
        "INSERT INTO local_users (username, password_hash) VALUES (?1, ?2)
         ON CONFLICT(username) DO UPDATE SET password_hash = excluded.password_hash",
        params![u.username.trim(), hash_pw(&u.password)],
    );
    Json(serde_json::json!({ "status": "ok" }))
}

async fn admin_del_user(
    State(state): State<AppState>,
    Path(username): Path<String>,
) -> impl IntoResponse {
    let conn = state.db.lock().unwrap();
    let _ = conn.execute("DELETE FROM local_users WHERE username = ?1", params![username]);
    Json(serde_json::json!({ "status": "deleted" }))
}

fn json_items(value: &serde_json::Value) -> Vec<serde_json::Value> {
    match value {
        serde_json::Value::Array(items) => items.clone(),
        serde_json::Value::Object(_) => vec![value.clone()],
        _ => Vec::new(),
    }
}

fn json_str(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn subsonic_failure(json: &serde_json::Value) -> Option<String> {
    let resp = &json["subsonic-response"];
    if resp.is_null() {
        return Some("Navidrome did not return a Subsonic response.".into());
    }
    if resp["status"].as_str() == Some("failed") {
        let message = resp["error"]["message"]
            .as_str()
            .unwrap_or("Navidrome rejected the request");
        return Some(message.to_string());
    }
    None
}

#[derive(Clone)]
struct NdAuth {
    user: String,
    token: String,
    salt: String,
}

fn nd_params(auth: &NdAuth) -> Vec<(String, String)> {
    vec![
        ("u".into(), auth.user.clone()),
        ("t".into(), auth.token.clone()),
        ("s".into(), auth.salt.clone()),
        ("v".into(), "1.16.1".into()),
        ("c".into(), "NaviRadio".into()),
        ("f".into(), "json".into()),
    ]
}

fn log_ha(message: &str) {
    eprintln!("naviradio: {message}");
}

fn header_str(headers: &reqwest::header::HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-")
        .to_string()
}

async fn navidrome_login(
    state: &AppState,
    base_url: &str,
    user: &str,
    pass: &str,
    typed_password: bool,
) -> Result<NdAuth, String> {
    let url = format!("{}/auth/login", base_url.trim_end_matches('/'));
    let source = if typed_password { "typed" } else { "saved" };
    log_ha(&format!("login start user={user:?} url={url} source={source}"));
    let resp = state
        .http
        .post(&url)
        .json(&serde_json::json!({ "username": user, "password": pass }))
        .send()
        .await
        .map_err(|e| {
            log_ha(&format!("login connection failed url={url} error={e}"));
            format!("Failed connecting to Navidrome: {}", e)
        })?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let limit = header_str(&headers, "x-ratelimit-limit");
    let remaining = header_str(&headers, "x-ratelimit-remaining");
    let reset = header_str(&headers, "x-ratelimit-reset");
    let body_text = resp.text().await.unwrap_or_default();
    log_ha(&format!(
        "login response http={} ratelimit={limit} remaining={remaining} reset={reset}",
        status.as_u16()
    ));
    if status.is_success() {
        let body: serde_json::Value = serde_json::from_str(&body_text)
            .map_err(|_| "Navidrome login did not return JSON.".to_string())?;
        let token = json_str(&body["subsonicToken"]);
        let salt = json_str(&body["subsonicSalt"]);
        if token.is_empty() || salt.is_empty() {
            log_ha("login succeeded but subsonicToken or subsonicSalt was missing");
            return Err("Navidrome accepted the login but did not return a Subsonic token.".into());
        }
        let name = json_str(&body["username"]);
        log_ha(&format!("login ok user={name:?}"));
        return Ok(NdAuth {
            user: if name.is_empty() {
                user.to_string()
            } else {
                name
            },
            token,
            salt,
        });
    }
    if status.as_u16() == 429 || remaining == "0" {
        return Err(
            "Navidrome temporarily blocked logins from this server after too many tries. Wait a minute, then rescan once. Details are in the NaviRadio add-on log."
                .into(),
        );
    }
    if status.as_u16() == 401 || status.as_u16() == 403 {
        let source = if typed_password {
            "the password just typed into Navidrome Service Password"
        } else {
            "the saved password. The box starts empty, so type the current website password into Navidrome Service Password"
        };
        return Err(format!(
            "Navidrome refused {source} for username \"{user}\"."
        ));
    }
    Err(format!(
        "Navidrome login failed with HTTP {}. See the NaviRadio add-on log.",
        status
    ))
}

async fn subsonic_get(
    state: &AppState,
    base_url: &str,
    endpoint: &str,
    params: Vec<(String, String)>,
) -> Result<serde_json::Value, String> {
    let url = format!("{}/rest/{}", base_url.trim_end_matches('/'), endpoint);
    let body = params
        .iter()
        .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let resp = state
        .http
        .post(&url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("Failed connecting to Navidrome: {}", e))?;
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|_| "Invalid JSON from Navidrome".to_string())?;
    if let Some(message) = subsonic_failure(&json) {
        return Err(message);
    }
    Ok(json)
}

#[derive(Deserialize, Default)]
struct RecommendationQuery {
    limit: Option<usize>,
    max_per_artist: Option<usize>,
}

#[derive(Deserialize, Default)]
struct ScanRequest {
    #[serde(default)]
    navidrome_url: String,
    #[serde(default)]
    navidrome_user: String,
    #[serde(default)]
    navidrome_pass: String,
    #[serde(default)]
    selected_folders: Option<Vec<String>>,
}

async fn perform_scan_and_build(state: &AppState, req: &ScanRequest) -> Result<(usize, usize), String> {
    let mut cfg = {
        let conn = state.db.lock().unwrap();
        load_config(&conn)
    };
    let url = req.navidrome_url.trim();
    if !url.is_empty() {
        cfg.navidrome_url = url.trim_end_matches('/').to_string();
    }
    let user = req.navidrome_user.trim();
    if !user.is_empty() {
        cfg.navidrome_user = user.to_string();
    }
    let typed_password = !req.navidrome_pass.is_empty();
    if !req.navidrome_pass.is_empty() {
        cfg.navidrome_pass = req.navidrome_pass.clone();
    }
    if let Some(folders) = &req.selected_folders {
        cfg.selected_folders = folders.clone();
    }
    cfg.navidrome_user = cfg.navidrome_user.trim().to_string();
    cfg.navidrome_url = cfg.navidrome_url.trim().trim_end_matches('/').to_string();

    if cfg.navidrome_pass.is_empty() {
        return Err(
            "Enter the Navidrome password in Navidrome Service Password, then rescan. The listener sign-in does not scan the library."
                .into(),
        );
    }
    if cfg.navidrome_user.is_empty() || cfg.navidrome_url.is_empty() {
        return Err("Navidrome URL and service username are required.".into());
    }

    let auth = navidrome_login(
        state,
        &cfg.navidrome_url,
        &cfg.navidrome_user,
        &cfg.navidrome_pass,
        typed_password,
    )
    .await?;
    cfg.navidrome_user = auth.user.clone();

    {
        let conn = state.db.lock().unwrap();
        save_setting(&conn, "navidrome_url", &cfg.navidrome_url);
        save_setting(&conn, "navidrome_user", &cfg.navidrome_user);
        save_setting(&conn, "navidrome_pass", &cfg.navidrome_pass);
        save_setting(
            &conn,
            "selected_folders",
            &serde_json::to_string(&cfg.selected_folders).unwrap_or_else(|_| "[]".into()),
        );
    }

    let mut all_tracks = Vec::new();
    let mut track_years: HashMap<String, u16> = HashMap::new();
    let mut track_file_tags: HashMap<String, Vec<String>> = HashMap::new();
    let mut track_raw_genres: HashMap<String, Vec<String>> = HashMap::new();
    let folders_to_scan = if cfg.selected_folders.is_empty() {
        vec![None]
    } else {
        cfg.selected_folders.iter().cloned().map(Some).collect()
    };

    let mut newest_params = nd_params(&auth);
    newest_params.push(("type".into(), "newest".into()));
    newest_params.push(("size".into(), "40".into()));
    let library_stamp = match subsonic_get(
        state,
        &cfg.navidrome_url,
        "getAlbumList2.view",
        newest_params,
    )
    .await
    {
        Ok(json) => json_items(&json["subsonic-response"]["albumList2"]["album"])
            .iter()
            .map(|album| format!("{}:{}", json_str(&album["id"]), json_str(&album["songCount"])))
            .collect::<Vec<_>>()
            .join(","),
        Err(err) => {
            log_ha(&format!("could not read newest albums: {err}"));
            String::new()
        }
    };

    // search3 with a blank query returns no songs on Navidrome. Walk albums instead.
    for folder_opt in folders_to_scan {
        let mut offset = 0usize;
        loop {
            let mut params = nd_params(&auth);
            params.push(("type".into(), "alphabeticalByName".into()));
            params.push(("size".into(), "500".into()));
            params.push(("offset".into(), offset.to_string()));
            if let Some(ref fid) = folder_opt {
                params.push(("musicFolderId".into(), fid.clone()));
            }

            let json = subsonic_get(state, &cfg.navidrome_url, "getAlbumList2.view", params).await?;
            let albums = json_items(&json["subsonic-response"]["albumList2"]["album"]);
            if albums.is_empty() {
                break;
            }

            for album in &albums {
                let album_id = json_str(&album["id"]);
                if album_id.is_empty() {
                    continue;
                }
                let mut params = nd_params(&auth);
                params.push(("id".into(), album_id));
                let album_json = subsonic_get(state, &cfg.navidrome_url, "getAlbum.view", params).await?;
                let album_body = &album_json["subsonic-response"]["album"];
                let album_year = album_body["year"].as_u64().unwrap_or(0) as u16;
                let songs = json_items(&album_body["song"]);
                for s in &songs {
                    let id = json_str(&s["id"]);
                    let title = s["title"].as_str().unwrap_or("Unknown").to_string();
                    let artist = s["artist"].as_str().unwrap_or("Unknown").to_string();
                    let artist_id = json_str(&s["artistId"]);
                    let album_name = s["album"].as_str().unwrap_or("Unknown").to_string();
                    let raw_genres = song_genre_raw(s);
                    let mut cleaned = Vec::new();
                    for value in &raw_genres {
                        if let Some(tag) = canonical_genre(value) {
                            if !cleaned.contains(&tag) {
                                cleaned.push(tag);
                            }
                        }
                    }
                    // Preserve every usable file tag. Genre relationships are inferred
                    // later from library-wide evidence; no curated parent/child list applies.
                    let tags = cleaned.clone();
                    let genre = if tags.is_empty() {
                        s["genre"].as_str().unwrap_or("").trim().to_string()
                    } else {
                        tags.join(", ")
                    };
                    let duration = s["duration"]
                        .as_u64()
                        .or_else(|| s["duration"].as_f64().map(|n| n as u64))
                        .unwrap_or(180) as u32;
                    let cover_id = {
                        let cover = json_str(&s["coverArt"]);
                        if cover.is_empty() { id.clone() } else { cover }
                    };
                    if !id.is_empty() {
                        track_file_tags.insert(id.clone(), cleaned);
                        track_raw_genres.insert(id.clone(), raw_genres.clone());
                        let song_year = s["year"].as_u64().unwrap_or(0) as u16;
                        let year = if (1950..2030).contains(&song_year) {
                            song_year
                        } else {
                            album_year
                        };
                        if (1950..2030).contains(&year) {
                            track_years.insert(id.clone(), year);
                        }
                        all_tracks.push((
                            id,
                            title,
                            artist,
                            artist_id,
                            album_name,
                            genre,
                            String::new(),
                            duration,
                            cover_id,
                        ));
                    }
                }
            }

            if albums.len() < 500 {
                break;
            }
            offset += 500;
        }
    }

    if all_tracks.is_empty() {
        return Err(
            "Navidrome returned no tracks. Check the URL, username, password, and selected libraries."
                .into(),
        );
    }

    let mut track_ids: Vec<String> = all_tracks.iter().map(|track| track.0.clone()).collect();
    track_ids.sort();
    track_ids.dedup();
    let library: HashSet<String> = track_ids.iter().cloned().collect();
    let mut artist_of: HashMap<String, String> = HashMap::new();
    for track in &all_tracks {
        artist_of.entry(track.0.clone()).or_insert_with(|| track.2.to_lowercase());
    }

    let neighbors =
        audiomuse_neighbors(state, &cfg.navidrome_url, &auth, &track_ids, &library).await;
    log_ha(&format!(
        "audiomuse similar songs: {} of {} had a match",
        neighbors.len(),
        track_ids.len()
    ));
    let mut similarity_pairs: Vec<(String, String)> = Vec::new();
    let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
    for (id, links) in &neighbors {
        let Some(left) = artist_of.get(id) else {
            continue;
        };
        for (other, _) in links {
            let Some(right) = artist_of.get(other) else {
                continue;
            };
            if left == right {
                continue;
            }
            let key = if left < right {
                (left.clone(), right.clone())
            } else {
                (right.clone(), left.clone())
            };
            if seen_pairs.insert(key.clone()) {
                similarity_pairs.push(key);
            }
        }
    }
    log_ha(&format!(
        "audiomuse artist links: {}",
        similarity_pairs.len()
    ));

    let genre_model = discover_genres(&track_file_tags, &artist_of, &neighbors);
    let display_by_key: HashMap<String, String> = genre_model
        .nodes
        .iter()
        .map(|node| (node.genre_key.clone(), node.display_name.clone()))
        .collect();
    let family_by_genre: HashMap<String, String> = genre_model
        .nodes
        .iter()
        .map(|node| (node.genre_key.clone(), node.family_label.clone()))
        .collect();
    let family_count = genre_model
        .nodes
        .iter()
        .map(|node| node.family_key.clone())
        .collect::<HashSet<_>>()
        .len();
    log_ha(&format!(
        "dynamic genre model: {} styles, {} relationships, {} discovered families",
        genre_model.nodes.len(),
        genre_model.relationships.len(),
        family_count
    ));

    let floor = cfg.min_station_tracks.max(1);
    let count_artists = |ids: &[String]| -> usize {
        let mut seen = HashSet::new();
        for id in ids {
            if let Some(artist) = artist_of.get(id) {
                seen.insert(artist.as_str());
            }
        }
        seen.len()
    };
    // Keep each file's own genre tags as separate stations. Related styles are
    // discovered dynamically for family/era grouping, not suppressed by a static list.
    let mut by_tag: HashMap<String, Vec<String>> = HashMap::new();
    for id in &track_ids {
        let Some(tags) = track_file_tags.get(id) else {
            continue;
        };
        for tag in genre_model.effective_tags(tags) {
            by_tag.entry(genre_key(&tag)).or_default().push(id.clone());
        }
    }
    let mut pending: Vec<(String, Vec<String>)> = by_tag.into_iter().collect();
    pending.sort_by(|left, right| right.1.len().cmp(&left.1.len()).then(left.0.cmp(&right.0)));

    let mut sound_stations: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut used_station_ids: HashSet<String> = HashSet::new();
    let mut placed_ids: HashSet<String> = HashSet::new();
    let mut reasons: Vec<(String, String, String)> = Vec::new();
    for (genre_key, mut ids) in pending {
        let name = display_by_key
            .get(&genre_key)
            .cloned()
            .unwrap_or_else(|| title_tag(&genre_key));
        ids.sort();
        ids.dedup();
        if ids.len() < floor || count_artists(&ids) < 2 {
            log_ha(&format!(
                "genre skipped {name} ({} songs, {} artists)",
                ids.len(),
                count_artists(&ids)
            ));
            continue;
        }
        let slug = {
            let raw = family_slug(&name);
            if raw.is_empty() { "mix".to_string() } else { raw }
        };
        let mut station_id = format!("genre-{slug}");
        let mut n = 2usize;
        while used_station_ids.contains(&station_id) {
            station_id = format!("genre-{slug}-{n}");
            n += 1;
        }
        used_station_ids.insert(station_id.clone());
        for id in &ids {
            placed_ids.insert(id.clone());
            if let Some(tags) = track_file_tags.get(id) {
                if !tags.is_empty() {
                    reasons.push((station_id.clone(), id.clone(), tags.join(", ")));
                }
            }
        }
        log_ha(&format!("genre station {name} songs={}", ids.len()));
        sound_stations.push((station_id, name, ids));
    }
    log_ha(&format!(
        "genre stations={} songs_placed={}",
        sound_stations.len(),
        placed_ids.len()
    ));

    let ai_built = if cfg.ai_api_key.trim().is_empty() {
        None
    } else {
        if let Ok(mut job) = state.scan.lock() {
            job.message = "The station model is reading the library and building the stations...".to_string();
        }
        log_ha("station model is reading the library");
        let catalog = all_tracks
            .iter()
            .map(|track| ai_stations::CatalogTrack {
                id: track.0.clone(),
                title: track.1.clone(),
                artist: track.2.clone(),
                album: track.4.clone(),
                year: track_years.get(&track.0).copied(),
                genres: track_file_tags.get(&track.0).cloned().unwrap_or_default(),
            })
            .collect::<Vec<_>>();
        let built = ai_stations::request_stations(
            &state.http,
            &cfg.ai_base_url,
            &cfg.ai_api_key,
            &cfg.ai_model,
            &catalog,
        )
        .await?;
        log_ha(&format!("station model returned {} stations", built.len()));
        Some(built)
    };

    let conn = state.db.lock().unwrap();
    struct ScanTx<'a> {
        conn: &'a Connection,
        open: bool,
    }
    impl Drop for ScanTx<'_> {
        fn drop(&mut self) {
            if self.open {
                let _ = self.conn.execute_batch("ROLLBACK");
            }
        }
    }
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| format!("Could not begin library update: {e}"))?;
    let mut scan_tx = ScanTx { conn: &conn, open: true };
    conn.execute("DELETE FROM tracks", [])
        .map_err(|e| format!("Could not clear old tracks: {e}"))?;
    for table in ["track_metadata", "track_genres", "track_profiles", "genre_nodes", "genre_relationships"] {
        conn.execute(&format!("DELETE FROM {table}"), [])
            .map_err(|e| format!("Could not refresh {table}: {e}"))?;
    }
    conn.execute("DELETE FROM similar_artists", [])
        .map_err(|e| format!("Could not clear old similar artists: {e}"))?;
    let mut existing_favorites: HashSet<String> = HashSet::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id FROM stations WHERE is_favorite = 1") {
        if let Ok(rows) = stmt.query_map([], |row| row.get(0)) {
            for r in rows.filter_map(Result::ok) {
                existing_favorites.insert(r);
            }
        }
    }
    conn.execute("DELETE FROM stations", [])
        .map_err(|e| format!("Could not clear old stations: {e}"))?;
    conn.execute("DELETE FROM station_reasons", [])
        .map_err(|e| format!("Could not clear old station reasons: {e}"))?;

    for (a, b) in &similarity_pairs {
        conn.execute(
            "INSERT OR IGNORE INTO similar_artists (artist_name, similar_name) VALUES (?1, ?2)",
            params![a, b],
        )
        .map_err(|e| format!("Could not save similar artist: {e}"))?;
    }

    let mut stations_built = 0;
    let mut placed = 0usize;
    for track in &all_tracks {
        conn.execute(
            "INSERT OR REPLACE INTO tracks (id, title, artist, artist_id, album, genre, cluster, duration, cover_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![track.0, track.1, track.2, track.3, track.4, track.5, "", track.7, track.8],
        )
        .map_err(|e| format!("Could not save track {}: {e}", track.0))?;
    }

    // Persist the source metadata and discovered genre graph independently of
    // station membership so future intelligence stages can build on these profiles.
    for track in &all_tracks {
        let year = track_years.get(&track.0).copied().unwrap_or(0);
        let raw_genres = track_raw_genres.get(&track.0).cloned().unwrap_or_default();
        conn.execute(
            "INSERT INTO track_metadata (track_id, year, raw_genres_json) VALUES (?1, ?2, ?3)",
            params![
                track.0,
                year,
                serde_json::to_string(&raw_genres)
                    .map_err(|e| format!("Could not serialize raw genres for {}: {e}", track.0))?
            ],
        )
        .map_err(|e| format!("Could not save metadata for {}: {e}", track.0))?;

        if let Some(tags) = track_file_tags.get(&track.0) {
            for tag in tags {
                conn.execute(
                    "INSERT OR IGNORE INTO track_genres (track_id, genre_key, display_name)
                     VALUES (?1, ?2, ?3)",
                    params![track.0, genre_key(tag), tag],
                )
                .map_err(|e| format!("Could not save genre tag for {}: {e}", track.0))?;
            }
        }
    }

    // Persist a compact, versioned similarity fingerprint for every track.
    // This uses Navidrome's existing sonic-neighbour response; it does not
    // download audio or run a separate audio/AI model.
    for track in &all_tracks {
        let track_genres = track_file_tags
            .get(&track.0)
            .map(|items| items.as_slice())
            .unwrap_or(&[]);
        let track_neighbors = neighbors
            .get(&track.0)
            .map(|items| items.as_slice())
            .unwrap_or(&[]);
        let profile = build_track_profile(
            &track.0,
            &track.2,
            track_years.get(&track.0).copied(),
            track_genres,
            track_neighbors,
        );
        let profile_json = serde_json::to_string(&profile)
            .map_err(|e| format!("Could not serialize profile for {}: {e}", track.0))?;
        conn.execute(
            "INSERT OR REPLACE INTO track_profiles (track_id, profile_version, profile_json, neighbor_count)
             VALUES (?1, ?2, ?3, ?4)",
            params![track.0, profile.profile_version, profile_json, profile.neighbors.len()],
        )
        .map_err(|e| format!("Could not save similarity profile for {}: {e}", track.0))?;
    }
    log_ha(&format!("persisted similarity profiles for {} tracks", all_tracks.len()));

    for node in &genre_model.nodes {
        conn.execute(
            "INSERT INTO genre_nodes
             (genre_key, display_name, track_count, artist_count, family_key, family_label)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                node.genre_key,
                node.display_name,
                node.track_count,
                node.artist_count,
                node.family_key,
                node.family_label
            ],
        )
        .map_err(|e| format!("Could not save discovered genre {}: {e}", node.genre_key))?;
    }

    for relation in &genre_model.relationships {
        conn.execute(
            "INSERT INTO genre_relationships
             (genre_a, genre_b, same_track_count, sonic_track_pairs, sonic_weight,
              shared_artist_count, affinity, broader_genre)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                relation.genre_a,
                relation.genre_b,
                relation.same_track_count,
                relation.sonic_track_pairs,
                relation.sonic_weight,
                relation.shared_artist_count,
                relation.affinity,
                relation.broader_genre
            ],
        )
        .map_err(|e| format!(
            "Could not save genre relationship {}/{}: {e}",
            relation.genre_a, relation.genre_b
        ))?;
    }

    if ai_built.is_none() {
    for (station_id, name, ids) in &sound_stations {
        let cover = all_tracks
            .iter()
            .find(|track| ids.iter().any(|id| id == &track.0) && !track.8.is_empty())
            .map(|track| track.8.clone())
            .unwrap_or_default();
        let is_fav = if existing_favorites.contains(station_id) { 1 } else { 0 };
        conn.execute(
            "INSERT INTO stations (id, name, category, description, core_tracks_json, fringe_tracks_json, cover_id, is_favorite)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                station_id,
                name,
                "Genre Stations",
                format!("{} songs", ids.len()),
                serde_json::to_string(&ids).map_err(|e| format!("Could not serialize genre station tracks: {e}"))?,
                "[]",
                cover,
                is_fav
            ],
        )
        .map_err(|e| format!("Could not save genre station {name}: {e}"))?;
        placed += ids.len();
        stations_built += 1;
        log_ha(&format!("genre station {name} songs={}", ids.len()));
    }
    }

    if ai_built.is_none() {
    let era_floor = 8usize;
    let mut era_buckets: HashMap<(String, String), (String, Vec<String>, String)> = HashMap::new();
    let mut main_members: HashMap<String, HashSet<String>> = HashMap::new();
    let mut rolled_by_track: HashMap<String, Vec<String>> = HashMap::new();
    for track in &all_tracks {
        let Some(tags) = track_file_tags.get(&track.0) else {
            continue;
        };
        let mut seen = HashSet::new();
        for tag in tags {
            let key = genre_key(tag);
            let main = family_by_genre
                .get(&key)
                .cloned()
                .unwrap_or_else(|| title_tag(&key));
            if seen.insert(main.clone()) {
                main_members.entry(main.clone()).or_default().insert(track.0.clone());
                rolled_by_track.entry(track.0.clone()).or_default().push(main);
            }
        }
    }
    let allowed: HashSet<String> = main_members
        .iter()
        .filter(|(_, ids)| ids.len() >= era_floor)
        .map(|(name, _)| name.clone())
        .collect();
    log_ha(&format!("era families {}", allowed.len()));
    for track in &all_tracks {
        let Some(year) = track_years.get(&track.0).copied() else {
            continue;
        };
        let Some(decade) = decade_label(year) else {
            continue;
        };
        let Some(mains) = rolled_by_track.get(&track.0) else {
            continue;
        };
        let mut seen_main = HashSet::new();
        for main in mains {
            let chosen = if allowed.contains(main) {
                main.clone()
            } else {
                continue;
            };
            if !seen_main.insert(chosen.clone()) {
                continue;
            }
            let entry = era_buckets
                .entry((decade.to_string(), chosen))
                .or_insert_with(|| (decade.to_string(), Vec::new(), track.8.clone()));
            if !entry.1.iter().any(|id| id == &track.0) {
                entry.1.push(track.0.clone());
            }
        }
    }
    let mut by_family: HashMap<String, Vec<(u16, String, Vec<String>, String)>> = HashMap::new();
    for ((decade, family), (_, ids, cover)) in era_buckets {
        by_family.entry(family).or_default().push((
            decade_index(&decade),
            decade,
            ids,
            cover,
        ));
    }
    let mut families: Vec<String> = by_family.keys().cloned().collect();
    families.sort();
    for family in families {
        let mut slices = by_family.remove(&family).unwrap_or_default();
        slices.sort_by_key(|slice| slice.0);
        for (_year, decade, ids, cover) in slices {
            if ids.len() < era_floor {
                log_ha(&format!(
                    "era skipped {decade} {family} ({} songs)",
                    ids.len()
                ));
                continue;
            }
            let label = format!("{decade} {family}");
            let station_id = format!("era-{decade}-{}", family_slug(&family));
            let is_fav = if existing_favorites.contains(&station_id) { 1 } else { 0 };
            conn.execute(
                "INSERT INTO stations (id, name, category, description, core_tracks_json, fringe_tracks_json, cover_id, is_favorite)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    station_id,
                    label,
                    "Era Stations",
                    format!("{} songs", ids.len()),
                    serde_json::to_string(&ids).map_err(|e| format!("Could not serialize era station tracks: {e}"))?,
                    "[]",
                    cover,
                    is_fav
                ],
            )
            .map_err(|e| format!("Could not save era station {label}: {e}"))?;
            stations_built += 1;
            log_ha(&format!("era station {label} songs={}", ids.len()));
        }
    }

    let mut by_artist: HashMap<String, Vec<String>> = HashMap::new();
    let mut artist_display: HashMap<String, String> = HashMap::new();
    let mut artist_cover: HashMap<String, String> = HashMap::new();
    for track in &all_tracks {
        let key = track.2.to_lowercase();
        by_artist.entry(key.clone()).or_default().push(track.0.clone());
        artist_display.entry(key.clone()).or_insert_with(|| track.2.clone());
        artist_cover.entry(key).or_insert_with(|| track.8.clone());
    }
    let artist_floor = cfg.min_station_tracks.max(8);
    let mut seeds: Vec<String> = by_artist
        .iter()
        .filter(|(_, ids)| ids.len() >= artist_floor)
        .map(|(name, _)| name.clone())
        .collect();
    seeds.sort_by(|a, b| {
        by_artist
            .get(b)
            .map(|ids| ids.len())
            .unwrap_or(0)
            .cmp(&by_artist.get(a).map(|ids| ids.len()).unwrap_or(0))
    });
    let mut admitted_artists = 0usize;
    let mut rejected_artists = 0usize;
    for artist_key in seeds {
        let Some(own) = by_artist.get(&artist_key).cloned() else {
            continue;
        };
        let artist_name = artist_display
            .get(&artist_key)
            .cloned()
            .unwrap_or_else(|| artist_key.clone());
        let mut evidence: HashMap<String, HashMap<String, f64>> = HashMap::new();
        let mut matched_tracks: HashMap<String, HashMap<String, f64>> = HashMap::new();
        for song_id in &own {
            let Some(links) = neighbors.get(song_id) else {
                continue;
            };
            for (other, score) in links {
                if *score < 0.55 {
                    continue;
                }
                let Some(other_artist) = artist_of.get(other) else {
                    continue;
                };
                if other_artist == &artist_key {
                    continue;
                }
                evidence
                    .entry(other_artist.clone())
                    .or_default()
                    .entry(song_id.clone())
                    .and_modify(|have| *have = have.max(*score))
                    .or_insert(*score);
                matched_tracks
                    .entry(other_artist.clone())
                    .or_default()
                    .entry(other.clone())
                    .and_modify(|have| *have = have.max(*score))
                    .or_insert(*score);
            }
        }
        let mut fringe: Vec<String> = Vec::new();
        let mut heard: Vec<(i64, String, f64, usize)> = Vec::new();
        for (other_artist, sources) in &evidence {
            if sources.len() < 3 {
                rejected_artists += 1;
                continue;
            }
            let average = sources.values().sum::<f64>() / sources.len() as f64;
            if average < 0.55 {
                rejected_artists += 1;
                continue;
            }
            let Some(tracks) = matched_tracks.get(other_artist) else {
                continue;
            };
            let mut added = false;
            for (track_id, score) in tracks {
                if *score < 0.55 {
                    continue;
                }
                fringe.push(track_id.clone());
                added = true;
            }
            if added {
                admitted_artists += 1;
                heard.push((
                    (average * 1000.0) as i64,
                    other_artist.clone(),
                    average,
                    sources.len(),
                ));
            }
        }
        fringe.sort();
        fringe.dedup();
        heard.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
        let shown = heard
            .iter()
            .take(4)
            .filter_map(|(_, key, _, _)| artist_display.get(key))
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let description = if shown.is_empty() {
            format!("{} songs", own.len())
        } else {
            format!("{} songs, also {shown}", own.len())
        };
        let st_id = format!("artist-{}", artist_key.replace([' ', '.', '&', '/'], "-"));
        for id in &own {
            reasons.push((st_id.clone(), id.clone(), format!("Artist: {artist_name}")));
        }
        for (_, other_artist, average, sources) in &heard {
            let Some(tracks) = matched_tracks.get(other_artist) else {
                continue;
            };
            for (track_id, _) in tracks {
                reasons.push((
                    st_id.clone(),
                    track_id.clone(),
                    format!("Similarity: {average:.2} across {sources} {artist_name} songs"),
                ));
            }
        }
        let is_fav = if existing_favorites.contains(&st_id) { 1 } else { 0 };
        let cover = artist_cover.get(&artist_key).cloned().unwrap_or_default();
        conn.execute(
            "INSERT INTO stations (id, name, category, description, core_tracks_json, fringe_tracks_json, cover_id, is_favorite)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                st_id,
                format!("{artist_name} Radio"),
                "Artist Stations",
                description,
                serde_json::to_string(&own).map_err(|e| format!("Could not serialize artist core tracks: {e}"))?,
                serde_json::to_string(&fringe).map_err(|e| format!("Could not serialize artist fringe tracks: {e}"))?,
                cover,
                is_fav
            ],
        )
        .map_err(|e| format!("Could not save artist station {artist_name}: {e}"))?;
        stations_built += 1;
        log_ha(&format!(
            "artist station {artist_name} songs={} fringe={}",
            own.len(),
            fringe.len()
        ));
    }
    log_ha(&format!(
        "artist fringe admitted={admitted_artists} rejected={rejected_artists}"
    ));
    }
    if let Some(built) = &ai_built {
        reasons.clear();
        for station in built {
            let cover = all_tracks
                .iter()
                .find(|track| station.track_ids.iter().any(|id| id == &track.0) && !track.8.is_empty())
                .map(|track| track.8.clone())
                .unwrap_or_default();
            let is_fav = if existing_favorites.contains(&station.id) { 1 } else { 0 };
            let description = if station.reason.is_empty() {
                format!("{} songs", station.track_ids.len())
            } else {
                format!("{} songs. {}", station.track_ids.len(), station.reason)
            };
            conn.execute(
                "INSERT INTO stations (id, name, category, description, core_tracks_json, fringe_tracks_json, cover_id, is_favorite)
                 VALUES (?1, ?2, ?3, ?4, ?5, '[]', ?6, ?7)",
                params![
                    station.id,
                    station.name,
                    station.category,
                    description,
                    serde_json::to_string(&station.track_ids).map_err(|e| format!("Could not save station {}: {e}", station.name))?,
                    cover,
                    is_fav
                ],
            )
            .map_err(|e| format!("Could not save station {}: {e}", station.name))?;
            for track_id in &station.track_ids {
                reasons.push((station.id.clone(), track_id.clone(), station.reason.clone()));
            }
            stations_built += 1;
            placed += station.track_ids.len();
            log_ha(&format!(
                "model station {} [{}] songs={}",
                station.name,
                station.category,
                station.track_ids.len()
            ));
        }
    }
    for (station_id, track_id, reason) in &reasons {
        conn.execute(
            "INSERT OR REPLACE INTO station_reasons (station_id, track_id, reason) VALUES (?1, ?2, ?3)",
            params![station_id, track_id, reason],
        )
        .map_err(|e| format!("Could not save station reason for {station_id}/{track_id}: {e}"))?;
    }
    conn.execute_batch("COMMIT")
        .map_err(|e| format!("Could not commit library update: {e}"))?;
    scan_tx.open = false;

    log_ha(&format!(
        "stations={} genre_songs={} indexed={}",
        stations_built,
        placed,
        all_tracks.len()
    ));
    if !library_stamp.is_empty() {
        save_setting(&conn, "library_stamp", &library_stamp);
    }

    Ok((all_tracks.len(), stations_built))
}

async fn newest_library_stamp(state: &AppState) -> Result<String, String> {
    let cfg = {
        let conn = state.db.lock().unwrap();
        load_config(&conn)
    };
    if cfg.navidrome_url.is_empty() || cfg.navidrome_user.is_empty() || cfg.navidrome_pass.is_empty() {
        return Ok(String::new());
    }
    let auth = navidrome_login(
        state,
        &cfg.navidrome_url,
        &cfg.navidrome_user,
        &cfg.navidrome_pass,
        false,
    )
    .await?;
    let mut params = nd_params(&auth);
    params.push(("type".into(), "newest".into()));
    params.push(("size".into(), "40".into()));
    let json = subsonic_get(state, &cfg.navidrome_url, "getAlbumList2.view", params).await?;
    Ok(json_items(&json["subsonic-response"]["albumList2"]["album"])
        .iter()
        .map(|album| format!("{}:{}", json_str(&album["id"]), json_str(&album["songCount"])))
        .collect::<Vec<_>>()
        .join(","))
}

async fn watch_library(state: AppState) {
    loop {
        tokio::time::sleep(Duration::from_secs(600)).await;
        if state.scan.lock().unwrap().running {
            continue;
        }
        let current = match newest_library_stamp(&state).await {
            Ok(stamp) => stamp,
            Err(err) => {
                log_ha(&format!("library check failed: {err}"));
                continue;
            }
        };
        if current.is_empty() {
            continue;
        }
        let previous = {
            let conn = state.db.lock().unwrap();
            conn.query_row(
                "SELECT value FROM settings WHERE key = 'library_stamp'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap_or_default()
        };
        if previous != current {
            log_ha("Navidrome library changed. Rebuilding stations.");
            run_scan(state.clone(), ScanRequest::default()).await;
        }
    }
}

async fn run_scan(state: AppState, req: ScanRequest) {
    {
        let mut job = state.scan.lock().unwrap();
        if job.running {
            return;
        }
        job.running = true;
        job.error.clear();
        job.message = "Checking the Navidrome login and scanning the library...".to_string();
    }
    let result = perform_scan_and_build(&state, &req).await;
    let mut job = state.scan.lock().unwrap();
    job.running = false;
    match result {
        Ok((tracks, stations)) => {
            job.tracks = tracks;
            job.stations = stations;
            job.message = format!(
                "Scan finished. {tracks} tracks indexed and {stations} stations created."
            );
        }
        Err(err) => {
            job.error = err.clone();
            job.message = format!("Error: {err}");
        }
    }
}

async fn admin_rescan(
    State(state): State<AppState>,
    Json(req): Json<ScanRequest>,
) -> impl IntoResponse {
    if state.scan.lock().unwrap().running {
        return Json(serde_json::json!({ "status": "running" })).into_response();
    }
    tokio::spawn(async move {
        run_scan(state, req).await;
    });
    Json(serde_json::json!({ "status": "started" })).into_response()
}

async fn admin_scan_status(State(state): State<AppState>) -> impl IntoResponse {
    let job = state.scan.lock().unwrap();
    Json(serde_json::json!({
        "running": job.running,
        "message": job.message,
        "tracks_indexed": job.tracks,
        "stations_created": job.stations,
        "error": job.error,
    }))
}

fn load_profiles(conn: &Connection) -> Result<HashMap<String, TrackProfile>, StatusCode> {
    let mut stmt = conn
        .prepare("SELECT track_id, profile_json FROM track_profiles")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mapped = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let rows = mapped
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut profiles = HashMap::new();
    for (stored_id, json) in rows {
        let profile: TrackProfile =
            serde_json::from_str(&json).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if profile.track_id != stored_id {
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        profiles.insert(stored_id, profile);
    }
    Ok(profiles)
}

async fn api_track_radio(
    State(state): State<AppState>,
    Path(track_id): Path<String>,
    Query(query): Query<RecommendationQuery>,
    headers: HeaderMap,
) -> Result<Json<Vec<TrackOut>>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let conn = state.db.lock().unwrap();
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tracks WHERE id = ?1",
            params![track_id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if exists == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    let profiles = load_profiles(&conn)?;
    let limit = query.limit.unwrap_or(40).clamp(1, 100);
    let max_per_artist = query.max_per_artist.unwrap_or(2).clamp(1, 10);
    let excluded = HashSet::from([track_id.clone()]);
    let recommendations = rank_recommendations(
        &track_id,
        &profiles,
        &excluded,
        limit,
        max_per_artist,
    );
    let mut out = Vec::new();
    for item in recommendations {
        if let Ok(track) = conn.query_row(
            "SELECT id, title, artist, album, duration FROM tracks WHERE id = ?1",
            params![item.track_id],
            |row| {
                Ok(TrackOut {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    artist: row.get(2)?,
                    album: row.get(3)?,
                    duration: row.get(4)?,
                    is_fringe: false,
                })
            },
        ) {
            out.push(track);
        }
    }
    Ok(Json(out))
}

async fn admin_track_recommendations(
    State(state): State<AppState>,
    Path(track_id): Path<String>,
    Query(query): Query<RecommendationQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !is_authenticated(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let conn = state.db.lock().unwrap();
    let seed: (String, String) = conn
        .query_row(
            "SELECT title, artist FROM tracks WHERE id = ?1",
            params![track_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| StatusCode::NOT_FOUND)?;

    let profiles = load_profiles(&conn)?;

    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    let max_per_artist = query.max_per_artist.unwrap_or(2).clamp(1, 10);
    let excluded = HashSet::from([track_id.clone()]);
    let recommendations = rank_recommendations(
        &track_id,
        &profiles,
        &excluded,
        limit,
        max_per_artist,
    );

    let candidates = recommendations
        .into_iter()
        .map(|item| {
            let (title, artist): (String, String) = conn
                .query_row(
                    "SELECT title, artist FROM tracks WHERE id = ?1",
                    params![item.track_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap_or_else(|_| (String::new(), item.artist_key.clone()));
            serde_json::json!({
                "track_id": item.track_id,
                "title": title,
                "artist": artist,
                "score": item.score,
                "direct_score": item.direct_score,
                "neighborhood_score": item.neighborhood_score,
                "genre_score": item.genre_score,
                "reason": item.reason,
            })
        })
        .collect::<Vec<_>>();

    Ok(Json(serde_json::json!({
        "seed_track_id": track_id,
        "seed_title": seed.0,
        "seed_artist": seed.1,
        "profile_source": recommendation::PROFILE_SOURCE,
        "profile_version": recommendation::PROFILE_VERSION,
        "candidate_count": candidates.len(),
        "candidates": candidates,
    })))
}

async fn admin_genre_model(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let conn = state.db.lock().unwrap();

    let nodes = {
        let mut stmt = conn
            .prepare(
                "SELECT genre_key, display_name, track_count, artist_count, family_key, family_label
                 FROM genre_nodes ORDER BY family_label COLLATE NOCASE, display_name COLLATE NOCASE",
            )
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(serde_json::json!({
                    "genre_key": row.get::<_, String>(0)?,
                    "display_name": row.get::<_, String>(1)?,
                    "track_count": row.get::<_, i64>(2)?,
                    "artist_count": row.get::<_, i64>(3)?,
                    "family_key": row.get::<_, String>(4)?,
                    "family_label": row.get::<_, String>(5)?,
                }))
            })
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let values = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        values
    };

    let relationships = {
        let mut stmt = conn
            .prepare(
                "SELECT genre_a, genre_b, same_track_count, sonic_track_pairs,
                        sonic_weight, shared_artist_count, affinity, broader_genre
                 FROM genre_relationships ORDER BY affinity DESC, genre_a, genre_b LIMIT 1000",
            )
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(serde_json::json!({
                    "genre_a": row.get::<_, String>(0)?,
                    "genre_b": row.get::<_, String>(1)?,
                    "same_track_count": row.get::<_, i64>(2)?,
                    "sonic_track_pairs": row.get::<_, i64>(3)?,
                    "sonic_weight": row.get::<_, f64>(4)?,
                    "shared_artist_count": row.get::<_, i64>(5)?,
                    "affinity": row.get::<_, f64>(6)?,
                    "broader_genre": row.get::<_, Option<String>>(7)?,
                }))
            })
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let values = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        values
    };

    Ok(Json(serde_json::json!({
        "styles_discovered": nodes.len(),
        "relationships_stored": relationships.len(),
        "nodes": nodes,
        "relationships": relationships
    })))
}

fn build_router(state: AppState) -> Router {
    let mut r = Router::new()
        .route("/", get(index_html))
        .route("/api/context", get(api_context))
        .route("/api/login", post(api_login))
        .route("/api/logout", post(api_logout))
        .route("/api/stations", get(api_stations))
        .route("/api/favorites", get(api_favorites).post(api_favorite_create))
        .route("/api/favorites/:id/rename", post(api_favorite_rename))
        .route("/api/favorites/:id/tracks", get(api_favorite_tracks).post(api_favorite_add_track))
        .route("/api/favorites/:id/tracks/:track_id", delete(api_favorite_remove_track))
        .route("/api/stations/:id/favorite", post(api_toggle_favorite))
        .route("/api/stations/:id/tracks", get(api_station_tracks))
        .route("/api/stations/:id/reasons", get(api_station_reasons))
        .route("/api/stations/:id/queue", get(api_station_queue))
        .route("/api/stations/:id/dj", get(api_station_dj))
        .route("/api/tracks/:id/radio", get(api_track_radio))
        .route("/api/stream/:id", get(proxy_stream))
        .route("/api/cover/:id", get(proxy_cover))
        .route("/api/icons/:id", get(api_icon_get).post(api_icon_save).delete(api_icon_delete))
        // Read-only diagnostic data is also available through the public listener,
        // so users accessing NaviRadio via the HA panel/reverse proxy can inspect it.
        .route("/api/admin/genre-model", get(admin_genre_model));

    if state.is_admin_port {
        r = r
            .route("/api/admin/config", get(admin_get_config).post(admin_save_config))
            .route("/api/admin/rescan", post(admin_rescan))
            .route("/api/admin/scan-status", get(admin_scan_status))
            .route("/api/admin/recommendations/:track_id", get(admin_track_recommendations))
            .route("/api/admin/users", post(admin_add_user))
            .route("/api/admin/users/:username", delete(admin_del_user));
    }

    r.with_state(state)
}

#[tokio::main]
async fn main() {
    let data_dir = env::var("DATA_DIR").unwrap_or_else(|_| ".".into());
    let static_dir = env::var("STATIC_DIR").unwrap_or_else(|_| "./static".into());
    let ingress_port: u16 = env::var("INGRESS_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8099);
    let public_port: u16 = env::var("PUBLIC_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8093);

    let db_path = format!("{}/naviradio.db", data_dir);
    let db = Arc::new(Mutex::new(init_db(&db_path)));
    let logins = Arc::new(Mutex::new(HashMap::new()));
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("NaviRadio/0.3.0 (https://github.com/BrunoNayrb/brunos-haos-apps)")
        .build()
        .unwrap();

    let scan = Arc::new(Mutex::new(ScanStatus {
        running: false,
        message: String::new(),
        tracks: 0,
        stations: 0,
        error: String::new(),
    }));
    let admin_state = AppState {
        db: db.clone(),
        http: http.clone(),
        is_admin_port: true,
        static_dir: static_dir.clone(),
        logins: logins.clone(),
        scan: scan.clone(),
    };

    let public_state = AppState {
        db: db.clone(),
        http: http.clone(),
        is_admin_port: false,
        static_dir,
        logins,
        scan,
    };

    let startup_state = admin_state.clone();
    tokio::spawn(async move {
        run_scan(startup_state, ScanRequest::default()).await;
    });
    let watch_state = admin_state.clone();
    tokio::spawn(async move {
        watch_library(watch_state).await;
    });

    let admin_app = build_router(admin_state);
    let public_app = build_router(public_state);

    let admin_addr = SocketAddr::from(([0, 0, 0, 0], ingress_port));
    let public_addr = SocketAddr::from(([0, 0, 0, 0], public_port));

    let admin_listener = tokio::net::TcpListener::bind(admin_addr).await.unwrap();
    let public_listener = tokio::net::TcpListener::bind(public_addr).await.unwrap();
    log_ha(&format!(
        "version 0.3.0 listening admin={ingress_port} public={public_port}"
    ));

    tokio::select! {
        _ = axum::serve(
            admin_listener,
            admin_app.into_make_service_with_connect_info::<SocketAddr>(),
        ) => {},
        _ = axum::serve(
            public_listener,
            public_app.into_make_service_with_connect_info::<SocketAddr>(),
        ) => {},
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_filter_uses_the_absolute_floor_without_relative_cutoff() {
        let library = HashSet::from(["seed".to_string(), "strong".to_string(), "valid".to_string()]);
        let found = vec![
            ("strong".to_string(), 0.95),
            ("valid".to_string(), 0.60),
            ("seed".to_string(), 0.99),
            ("outside".to_string(), 0.99),
        ];
        assert_eq!(
            keep_strong(found, "seed", &library),
            vec![("strong".to_string(), 0.95), ("valid".to_string(), 0.60)]
        );
    }

    #[test]
    fn similarity_filter_keeps_the_strongest_eight_even_if_source_order_differs() {
        let mut library = HashSet::from(["seed".to_string()]);
        let mut found = Vec::new();
        found.push(("too-weak".to_string(), 0.40));
        library.insert("too-weak".to_string());
        for n in 0..12 {
            let id = format!("track-{n:02}");
            library.insert(id.clone());
            found.push((id, 0.55 + (n as f64) * 0.03));
        }
        let kept = keep_strong(found, "seed", &library);
        assert_eq!(kept.len(), 8);
        assert_eq!(kept[0].0, "track-11");
        assert_eq!(kept[7].0, "track-04");
        assert!(kept.iter().all(|(id, _)| id != "too-weak"));
    }
}
