//! Station membership decided by a chat model, not by genre-family rules.
//!
//! The model receives the library and returns the stations. File genre tags are
//! hints. Track ids that the model invents are dropped.

use serde::Deserialize;

pub const MIN_STATION_SONGS: usize = 8;

#[derive(Debug, Clone)]
pub struct CatalogTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub year: Option<u16>,
    pub genres: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AiStation {
    pub id: String,
    pub name: String,
    pub category: String,
    pub reason: String,
    pub track_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ModelResponse {
    stations: Vec<ModelStation>,
}

#[derive(Debug, Deserialize)]
struct ModelStation {
    name: String,
    category: String,
    #[serde(default)]
    reason: String,
    track_ids: Vec<String>,
}

pub fn catalog_lines(tracks: &[CatalogTrack]) -> String {
    let mut lines = String::new();
    for track in tracks {
        let year = track
            .year
            .map(|year| year.to_string())
            .unwrap_or_else(|| "-".into());
        let tags = if track.genres.is_empty() {
            "-".to_string()
        } else {
            track.genres.join(", ")
        };
        lines.push_str(&track.id);
        lines.push('\t');
        lines.push_str(&year);
        lines.push('\t');
        lines.push_str(&track.artist);
        lines.push('\t');
        lines.push_str(&track.title);
        lines.push('\t');
        lines.push_str(&track.album);
        lines.push('\t');
        lines.push_str(&tags);
        lines.push('\n');
    }
    lines
}

pub fn parse_stations(body: &str, known_ids: &std::collections::HashSet<String>) -> Result<Vec<AiStation>, String> {
    let json_text = json_object(body).ok_or_else(|| "The station model did not return JSON.".to_string())?;
    let parsed: ModelResponse = serde_json::from_str(json_text)
        .map_err(|error| format!("The station model returned JSON that could not be read: {error}"))?;
    let mut used_ids = std::collections::HashSet::new();
    let mut stations = Vec::new();
    for station in parsed.stations {
        let Some(category) = canonical_category(&station.category) else {
            continue;
        };
        let name = station.name.trim();
        if name.is_empty() {
            continue;
        }
        let mut track_ids = Vec::new();
        for id in station.track_ids {
            if known_ids.contains(&id) && track_ids.iter().all(|existing| existing != &id) {
                track_ids.push(id);
            }
        }
        if track_ids.len() < MIN_STATION_SONGS {
            continue;
        }
        let mut id = format!("{}-{}", category_prefix(category), slug(name));
        if id.ends_with('-') || id.ends_with(category_prefix(category)) {
            id = format!("{}-station", category_prefix(category));
        }
        let mut suffix = 2usize;
        let base = id.clone();
        while !used_ids.insert(id.clone()) {
            id = format!("{base}-{suffix}");
            suffix += 1;
        }
        stations.push(AiStation {
            id,
            name: name.to_string(),
            category: category.to_string(),
            reason: station.reason.trim().to_string(),
            track_ids,
        });
    }
    if stations.is_empty() {
        return Err("The station model did not return any usable stations.".into());
    }
    Ok(stations)
}

pub async fn request_stations(
    http: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    tracks: &[CatalogTrack],
) -> Result<Vec<AiStation>, String> {
    let known_ids = tracks
        .iter()
        .map(|track| track.id.clone())
        .collect::<std::collections::HashSet<_>>();
    let prompt = format!(
        "Program radio stations for this personal library. Read every row.\n\
         Columns are: id, year, artist, title, album, file tags.\n\
         File tags are hints and are often wrong. Use what you know about the artist and the song.\n\
         Create Genre Stations, Era Stations, and Artist Stations.\n\
         A genre station is a style a listener would recognize. Do not make one station per stray tag.\n\
         Do not put a song in a genre because the tag says so when you know that tag is wrong.\n\
         An era station is a decade plus the style you judge. Include a song from that decade when it belongs, even if its tag says hard rock, progressive rock, art rock, classic rock, or is blank. Do not drop a song because that tag is rare.\n\
         An artist station is named \"Artist Radio\" and is that artist's own songs. Add another artist only when those songs clearly belong.\n\
         Use only ids from the list. Do not invent songs. Skip a station with fewer than 8 songs.\n\
         Return JSON only, with this shape: {{\"stations\":[{{\"name\":\"70s Rock\",\"category\":\"Era Stations\",\"reason\":\"short reason\",\"track_ids\":[\"id\"]}}]}}\n\
         Category must be exactly \"Genre Stations\", \"Era Stations\", or \"Artist Stations\".\n\n{}",
        catalog_lines(tracks)
    );
    let url = format!(
        "{}/chat/completions",
        base_url.trim_end_matches('/')
    );
    let body = serde_json::json!({
        "model": model,
        "temperature": 0.2,
        "messages": [
            {"role": "system", "content": "You program radio stations from a music library. You answer with JSON only."},
            {"role": "user", "content": prompt}
        ]
    });
    let response = http
        .post(&url)
        .timeout(std::time::Duration::from_secs(180))
        .bearer_auth(api_key.trim())
        .json(&body)
        .send()
        .await
        .map_err(|error| format!("The station model could not be reached: {error}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("The station model response could not be read: {error}"))?;
    if !status.is_success() {
        let detail = text.chars().take(400).collect::<String>();
        return Err(format!("The station model returned {status}: {detail}"));
    }
    let content = message_content(&text)?;
    parse_stations(&content, &known_ids)
}

fn message_content(body: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|error| format!("The station model response was not JSON: {error}"))?;
    value["choices"][0]["message"]["content"]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "The station model returned an empty reply.".into())
}

fn json_object(body: &str) -> Option<&str> {
    let trimmed = body.trim();
    let trimmed = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .unwrap_or(trimmed)
        .trim();
    let trimmed = trimmed.strip_suffix("```").unwrap_or(trimmed).trim();
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end < start {
        return None;
    }
    Some(&trimmed[start..=end])
}

fn canonical_category(value: &str) -> Option<&'static str> {
    match value.trim().to_lowercase().as_str() {
        "genre" | "genre stations" | "genres" => Some("Genre Stations"),
        "era" | "era stations" | "year" | "years" | "decade" | "decades" => Some("Era Stations"),
        "artist" | "artist stations" | "artists" => Some("Artist Stations"),
        _ => None,
    }
}

fn category_prefix(category: &str) -> &'static str {
    match category {
        "Era Stations" => "era",
        "Artist Stations" => "artist",
        _ => "genre",
    }
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let slug = out.trim_matches('-');
    if slug.is_empty() {
        "station".to_string()
    } else {
        slug.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[&str]) -> std::collections::HashSet<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn parser_keeps_a_real_station_and_drops_invented_ids() {
        let body = r#"```json
        {"stations":[
          {"name":"70s Rock","category":"Era Stations","reason":"Rock from the 1970s","track_ids":["a","missing","b","c","d","e","f","g","h"]},
          {"name":"Nope","category":"Genre Stations","reason":"","track_ids":["a"]}
        ]}
        ```"#;
        let stations = parse_stations(body, &ids(&["a", "b", "c", "d", "e", "f", "g", "h"])).unwrap();
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "70s Rock");
        assert_eq!(stations[0].category, "Era Stations");
        assert_eq!(stations[0].id, "era-70s-rock");
        assert!(!stations[0].track_ids.iter().any(|id| id == "missing"));
        assert_eq!(stations[0].track_ids.len(), 8);
    }
}
