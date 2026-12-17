//! Explore Spotify with no account: the home page, genres, search, artists, albums and playlists.
//!
//! It uses the anonymous token of the embed page (as `spotify.rs` does) and the GraphQL API of the
//! web player ("pathfinder"). Each GraphQL query is known by a hash, and the hashes change when
//! Spotify ships a new web player. So they are read from the web player's scripts, kept in a file,
//! and read again when Spotify does not know a hash any more.
//!
//! `spotseek-backend --explore --cache DIR [--lang es]` reads one request per stdin line and
//! writes one answer per stdout line, in any order (each answer has the id of its request):
//!
//! ```text
//! {"id":1,"op":"home"}                              → {"id":1,"page":{…}}
//! {"id":2,"op":"browse"}                            → {"id":2,"page":{…}}
//! {"id":3,"op":"search","q":"daft punk"}            → {"id":3,"page":{…}}
//! {"id":4,"op":"open","uri":"spotify:artist:…"}     → {"id":4,"page":{…}}  (artist, album, playlist, page, genre)
//! {"id":5,"op":"image","url":"https://i.scdn.co/…"} → {"id":5,"path":"DIR/img/….jpg"}
//! {"id":6,"op":"yt_search","q":"daft punk"}         → {"id":6,"page":{…}}  (YouTube Music: one section of tracks)
//! {"id":8,"op":"yt_open","uri":"youtube:channel:UC…"} → {"id":8,"page":{…}}  (an artist or a channel; `youtube:album:MPREb_…` is an album)
//! {"id":7,"op":"yt_check"}                          → {"id":7,"ok":true,"version":"…"} or {"id":7,"ok":false,"error":"…"}
//! any failure                                       → {"id":N,"error":"…"}
//! ```
//! It stops when stdin closes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131 Safari/537.36";
const PATHFINDER: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
/// Any public track: its embed page gives the anonymous token.
const TOKEN_PAGE: &str = "https://open.spotify.com/embed/track/4uLU6hMCjMI75M1A2tKUQC";
/// The queries this module uses. A hash scan stops looking when it has all of them.
const OPS: &[&str] = &["home", "browseAll", "browsePage", "searchDesktop", "queryArtistOverview", "getAlbum", "fetchPlaylist", "getTrack"];
/// The hashes of the web player of December 2026: a first run needs no scan. When Spotify
/// ships a new web player, a query fails once, and the scan finds the new hashes.
const SEED: &[(&str, &str)] = &[
    ("home", "b15801631eddd11480e2ffff75f2e7e68678c3f2fa4e9893829ee6b7dff1ff0b"),
    ("browseAll", "dbd8b55e09a58afc52eab438bc228ba28fd72ac2f2148c6c26354980e4579001"),
    ("browsePage", "6725ed9af4252225fb94a93debf333e019889f1e2ee732642a3285d0f342ed2d"),
    ("searchDesktop", "dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc"),
    ("queryArtistOverview", "1ac33ddab5d39a3a9c27802774e6d78b9405cc188c6f75aed007df2a32737c72"),
    ("getAlbum", "0b6ce3511e1b02e4a40fa95440f992acbe85080eb308af9194322d708fc1914f"),
    ("getTrack", "e7b1bf4e95cb3d733d48b442f93006e9712fd504e8b88d7a82e6e3bac9306a6b"),
    ("fetchPlaylist", "9d10e82a075b6d371a5a8161fc8b1b802ca55971d52bb79d127a0251a432c57e"),
];
/// Tracks shown for a playlist (a download reads the full list another way).
const PLAYLIST_MAX: usize = 300;

/// One artist or channel linked on a track or album.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ArtistLink {
    pub name: String,
    pub uri: String,
}

/// One thing on a page: a track, album, artist, playlist, user, or a genre page.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Item {
    /// track, album, artist, playlist, user, page.
    pub kind: String,
    pub uri: String,
    pub title: String,
    /// Artists (tracks, albums), the owner (playlists), or a short line.
    pub subtitle: String,
    /// An image URL, about 300 px.
    pub image: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub secs: u32,
    #[serde(skip_serializing_if = "is_zero_f")]
    pub bpm: f32,
    /// The Camelot key ("8A"), when the playlist has it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "is_zero_u")]
    pub plays: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub year: u32,
    /// The album of a track (its uri), so a track can open its album.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub album: String,
    /// The first artist (its uri).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    /// Every artist or channel linked on this item (in order).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub artists: Vec<ArtistLink>,
    /// A colour for a genre card ("#dc148c").
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// "youtube" for a result of YouTube Music (its uri is `youtube:video:ID`); else empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// YouTube: "video" (an upload), "clip" (the artist's own music video), or empty (a song).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// YouTube: who uploaded a video, when that is not the artist.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub by: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}
fn is_zero_u(n: &u64) -> bool {
    *n == 0
}
fn is_zero_f(n: &f32) -> bool {
    *n == 0.0
}

/// A row of items with a title. `key` names the kind of row, so the window can translate it.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Section {
    pub key: String,
    pub title: String,
    pub items: Vec<Item>,
}

/// One screen of Explore.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Page {
    /// home, browse, search, artist, album, playlist, page.
    pub kind: String,
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    /// The biography or the description, as plain text.
    pub about: String,
    /// A large image URL (about 640 px).
    pub image: String,
    /// Short facts: "28,350,251 monthly listeners", "Columbia · 2013".
    pub stats: Vec<String>,
    pub tracks: Vec<Item>,
    pub sections: Vec<Section>,
}

// ---------------------------------------------------------------------------------------------
// Reading the JSON. Spotify changes field names now and then; every read is tolerant.

fn st(v: &Value, path: &str) -> String {
    at(v, path).and_then(|x| match x {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
    .unwrap_or_default()
}

/// `a.b.0.c`: object keys and array indexes.
fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for part in path.split('.') {
        cur = match part.parse::<usize>() {
            Ok(i) => cur.get(i)?,
            Err(_) => cur.get(part)?,
        };
    }
    (!cur.is_null()).then_some(cur)
}

fn arr<'a>(v: &'a Value, path: &str) -> &'a [Value] {
    at(v, path).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn num(v: &Value, path: &str) -> f64 {
    match at(v, path) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// The image of `sources` closest to `want` px wide (a missing width counts as `want`).
fn best_image(sources: &[Value], want: i64) -> String {
    let mut best = (String::new(), i64::MAX);
    for s in sources {
        let url = st(s, "url");
        if url.is_empty() {
            continue;
        }
        let w = at(s, "width").and_then(Value::as_i64).unwrap_or(want);
        let d = if w < want { (want - w) * 2 } else { w - want };
        if d < best.1 {
            best = (url, d);
        }
    }
    best.0
}

const IMAGE_PATHS: &[&str] = &[
    "coverArt.sources",
    "albumOfTrack.coverArt.sources",
    "visuals.avatarImage.sources",
    "images.items.0.sources",
    "avatar.sources",
    "image.sources",
    "headerImage.data.sources",
];

fn image_of(d: &Value, want: i64) -> String {
    IMAGE_PATHS.iter().map(|p| best_image(arr(d, p), want)).find(|u| !u.is_empty()).unwrap_or_default()
}

fn artists_of(d: &Value) -> String {
    let names: Vec<String> = arr(d, "artists.items").iter().map(|a| st(a, "profile.name")).filter(|n| !n.is_empty()).collect();
    names.join(", ")
}

/// Removes tags and the common entities from a description ("<a href=…>Daft Punk</a>").
fn plain(html: &str) -> String {
    let re = regex::Regex::new(r"<[^>]*>").unwrap();
    let s = re.replace_all(html, "");
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#x27;", "'").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").trim().to_string()
}

/// The node with the entity in it: lists wrap items in `item`, `itemV2`, `data`, `track`,
/// `content` or `releases.items[0]`.
fn unwrap(v: &Value) -> &Value {
    let mut cur = v;
    for _ in 0..6 {
        if cur.get("uri").and_then(Value::as_str).is_some_and(|u| !u.is_empty()) && ["name", "profile", "displayName", "username"].iter().any(|k| cur.get(*k).is_some()) {
            return cur;
        }
        let next = ["itemV2", "item", "track", "content", "data"].iter().find_map(|k| cur.get(*k).filter(|x| x.is_object()));
        cur = match next {
            Some(n) => n,
            None => match at(cur, "releases.items.0") {
                Some(r) => r,
                None => return cur,
            },
        };
    }
    cur
}

/// One item from a list node, or None for what Explore does not show (podcasts, errors).
pub fn item_of(v: &Value) -> Option<Item> {
    // A genre card of the browse pages: the uri is outside, the names deep inside.
    if let Some(card) = at(v, "content.data.data.cardRepresentation") {
        let uri = st(v, "uri");
        let title = st(card, "title.transformedLabel");
        if uri.is_empty() || title.is_empty() {
            return None;
        }
        return Some(Item { kind: "page".into(), uri, title, image: best_image(arr(card, "artwork.sources"), 300), color: st(card, "backgroundColor.hex"), ..Default::default() });
    }
    let d = unwrap(v);
    let mut uri = st(d, "uri");
    if uri.is_empty() {
        uri = st(d, "_uri");
    }
    let kind = uri.split(':').nth(1).unwrap_or("").to_string();
    let kind = match kind.as_str() {
        "genre" => "page".to_string(),
        "track" | "album" | "artist" | "playlist" | "user" | "page" => kind,
        _ => return None,
    };
    let title = ["name", "profile.name", "displayName", "title.transformedLabel", "username"].iter().map(|p| st(d, p)).find(|t| !t.is_empty())?;
    let artists = artists_of(d);
    let subtitle = match kind.as_str() {
        "track" => artists,
        "album" => {
            if artists.is_empty() {
                st(d, "type").to_lowercase()
            } else {
                artists
            }
        }
        "playlist" => {
            let owner = st(d, "ownerV2.data.name");
            if owner.is_empty() { plain(&st(d, "description")) } else { owner }
        }
        _ => String::new(),
    };
    let ms = num(d, "duration.totalMilliseconds").max(num(d, "trackDuration.totalMilliseconds"));
    let mut year = num(d, "date.year") as u32;
    if year == 0 {
        year = st(d, "date.isoString").get(..4).and_then(|y| y.parse().ok()).unwrap_or(0);
    }
    Some(Item {
        kind,
        title,
        subtitle,
        image: image_of(d, 300),
        secs: (ms / 1000.0).round() as u32,
        bpm: num(d, "playlistAudioAttributes.bpm") as f32,
        key: st(d, "playlistAudioAttributes.key.camelotKey.value"),
        plays: num(d, "playcount") as u64,
        year,
        album: st(d, "albumOfTrack.uri"),
        artist: arr(d, "artists.items").first().map(|a| st(a, "uri")).unwrap_or_default(),
        artists: arr(d, "artists.items")
            .iter()
            .filter_map(|a| {
                let uri = st(a, "uri");
                let name = st(a, "profile.name");
                (!uri.is_empty() && !name.is_empty()).then_some(ArtistLink { name, uri })
            })
            .collect(),
        uri,
        ..Default::default()
    })
}

fn items(list: &[Value]) -> Vec<Item> {
    let mut seen = std::collections::HashSet::new();
    list.iter().filter_map(item_of).filter(|i| seen.insert(i.uri.clone())).collect()
}

fn section(key: &str, title: &str, list: &[Value]) -> Option<Section> {
    let items = items(list);
    (!items.is_empty()).then(|| Section { key: key.into(), title: title.into(), items })
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Pages from the answers of each query.

pub fn home_page(v: &Value) -> Page {
    let home = at(v, "data.home").cloned().unwrap_or_default();
    let sections = arr(&home, "sectionContainer.sections.items")
        .iter()
        .filter_map(|s| section("home", &st(s, "data.title.transformedLabel"), arr(s, "sectionItems.items")))
        .filter(|s| !s.title.is_empty())
        .collect();
    Page { kind: "home".into(), title: st(&home, "greeting.transformedLabel"), sections, ..Default::default() }
}

/// The browse start page, and a genre page (`data.browse`).
pub fn browse_page(v: &Value) -> Page {
    let (root, kind) = match at(v, "data.browseStart") {
        Some(r) => (r, "browse"),
        None => (at(v, "data.browse").unwrap_or(&Value::Null), "page"),
    };
    let sections = arr(root, "sections.items")
        .iter()
        .filter_map(|s| section(if kind == "browse" { "genres" } else { "page" }, &st(s, "data.title.transformedLabel"), arr(s, "sectionItems.items")))
        .collect();
    Page {
        kind: kind.into(),
        uri: st(root, "uri"),
        title: st(root, "header.title.transformedLabel"),
        image: best_image(arr(root, "header.backgroundImage.sources"), 640),
        sections,
        ..Default::default()
    }
}

pub fn search_page(v: &Value, q: &str) -> Page {
    let r = at(v, "data.searchV2").cloned().unwrap_or_default();
    let mut sections = Vec::new();
    let mut add = |key: &str, title: &str, path: &str| {
        if let Some(s) = section(key, title, arr(&r, path)) {
            sections.push(s);
        }
    };
    add("top", "Top results", "topResultsV2.itemsV2");
    add("tracks", "Songs", "tracksV2.items");
    add("artists", "Artists", "artists.items");
    add("albums", "Albums", "albumsV2.items");
    add("playlists", "Playlists", "playlists.items");
    add("featured", "Featuring", "topResultsV2.featured");
    add("users", "Profiles", "users.items");
    add("genres", "Genres and moods", "genres.items");
    Page { kind: "search".into(), title: q.into(), sections, ..Default::default() }
}

pub fn artist_page(v: &Value) -> Page {
    let a = at(v, "data.artistUnion").cloned().unwrap_or_default();
    let name = st(&a, "profile.name");
    let mut stats = Vec::new();
    let listeners = num(&a, "stats.monthlyListeners") as u64;
    if listeners > 0 {
        stats.push(format!("{} monthly listeners", thousands(listeners)));
    }
    let followers = num(&a, "stats.followers") as u64;
    if followers > 0 {
        stats.push(format!("{} followers", thousands(followers)));
    }
    let mut sections = Vec::new();
    let mut add = |key: &str, title: String, list: &[Value]| {
        if let Some(s) = section(key, &title, list) {
            sections.push(s);
        }
    };
    add("popular", "Popular releases".into(), arr(&a, "discography.popularReleasesAlbums.items"));
    add("albums", "Albums".into(), arr(&a, "discography.albums.items"));
    add("singles", "Singles and EPs".into(), arr(&a, "discography.singles.items"));
    add("compilations", "Compilations".into(), arr(&a, "discography.compilations.items"));
    let mut lists: Vec<Value> = arr(&a, "relatedContent.featuringV2.items").to_vec();
    lists.extend(arr(&a, "profile.playlistsV2.items").iter().cloned());
    add("featuring", format!("Featuring {name}"), &lists);
    add("related", "Fans also like".into(), arr(&a, "relatedContent.relatedArtists.items"));
    add("discovered", "Discovered on".into(), arr(&a, "relatedContent.discoveredOnV2.items"));
    add("appears", "Appears on".into(), arr(&a, "relatedContent.appearsOn.items"));
    let image = best_image(arr(&a, "visuals.avatarImage.sources"), 640);
    Page {
        kind: "artist".into(),
        uri: st(&a, "uri"),
        title: name,
        subtitle: if at(&a, "profile.verified").and_then(Value::as_bool) == Some(true) { "Verified artist".into() } else { String::new() },
        about: plain(&st(&a, "profile.biography.text")),
        image: if image.is_empty() { best_image(arr(&a, "headerImage.data.sources"), 640) } else { image },
        stats,
        tracks: items(arr(&a, "discography.topTracks.items")),
        sections,
    }
}

pub fn album_page(v: &Value) -> Page {
    let a = at(v, "data.albumUnion").cloned().unwrap_or_default();
    let mut stats = Vec::new();
    let year = st(&a, "date.isoString").get(..4).unwrap_or("").to_string();
    let label = st(&a, "label");
    stats.push([st(&a, "type").to_lowercase(), year, label].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "));
    let mut tracks = items(arr(&a, "tracksV2.items"));
    let total: u32 = tracks.iter().map(|t| t.secs).sum();
    if !tracks.is_empty() {
        stats.push(format!("{} tracks · {} min", tracks.len(), total.div_ceil(60)));
    }
    let uri = st(&a, "uri");
    for t in &mut tracks {
        t.album = uri.clone();
    }
    let artist = st(&a, "artists.items.0.profile.name");
    let mut sections = Vec::new();
    if let Some(s) = section("artists", "Artists", arr(&a, "artists.items")) {
        sections.push(s);
    }
    let more: Vec<Value> = arr(&a, "moreAlbumsByArtist.items.0.discography.popularReleasesAlbums.items").iter().filter(|x| st(x, "uri") != uri).cloned().collect();
    if let Some(s) = section("more", &format!("More by {artist}"), &more) {
        sections.push(s);
    }
    Page { kind: "album".into(), uri, title: st(&a, "name"), subtitle: artists_of(&a), image: image_of(&a, 640), stats, tracks, sections, ..Default::default() }
}

pub fn playlist_page(v: &Value) -> Page {
    let p = at(v, "data.playlistV2").cloned().unwrap_or_default();
    let mut stats = Vec::new();
    let followers = num(&p, "followers") as u64;
    if followers > 0 {
        stats.push(format!("{} saves", thousands(followers)));
    }
    let total = num(&p, "content.totalCount") as u64;
    if total > 0 {
        stats.push(format!("{total} tracks"));
    }
    Page {
        kind: "playlist".into(),
        uri: st(&p, "uri"),
        title: st(&p, "name"),
        subtitle: st(&p, "ownerV2.data.name"),
        about: plain(&st(&p, "description")),
        image: best_image(arr(&p, "images.items.0.sources"), 640),
        stats,
        tracks: items(arr(&p, "content.items")),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------------------------
// The client: token, query hashes, and the requests.

#[derive(Serialize, Deserialize, Default)]
struct Hashes {
    ops: HashMap<String, String>,
}

#[derive(Serialize, Deserialize, Default)]
struct CachedToken {
    token: String,
    exp_ms: u64,
}

pub struct Client {
    http: reqwest::Client,
    cache: PathBuf,
    lang: String,
    token: Mutex<(String, u64)>,
    hashes: Mutex<Hashes>,
    /// When the hashes were last read from the web player (unix seconds), so a broken query
    /// does not start a scan on every request.
    scanned: Mutex<u64>,
    /// Unix seconds until which we skip hitting `TOKEN_PAGE` again after a 429 (so simultaneous
    /// requests like HOME + BROWSE do not double-hit a rate-limited endpoint).
    rate_limited_until: Mutex<u64>,
    images: tokio::sync::Semaphore,
    yt: crate::ytmusic::YtMusic,
}

fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Positive `Retry-After` seconds from a 429 response. Varnish often sends `retry-after: 0`,
/// which we ignore so callers never retry in a tight loop.
pub(crate) fn retry_after_secs(resp: &reqwest::Response) -> Option<u64> {
    resp.headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|&s| s > 0)
}

pub(crate) fn rate_limit_err(retry_after: Option<u64>) -> anyhow::Error {
    match retry_after {
        Some(s) if s > 0 => anyhow!("rate_limited:{s}"),
        _ => anyhow!("rate_limited"),
    }
}

pub(crate) fn parse_rate_limit_secs(err: &anyhow::Error) -> Option<u64> {
    err.to_string().strip_prefix("rate_limited:").and_then(|s| s.parse::<u64>().ok()).filter(|&s| s > 0)
}

pub(crate) fn is_rate_limited_err(err: &anyhow::Error) -> bool {
    let s = err.to_string();
    s == "rate_limited" || s.starts_with("rate_limited:")
}

pub(crate) fn load_cached_token(cache: &std::path::Path) -> Option<(String, u64)> {
    if cache.as_os_str().is_empty() {
        return None;
    }
    let bytes = std::fs::read(cache.join("token.json")).ok()?;
    let t: CachedToken = serde_json::from_slice(&bytes).ok()?;
    let now_ms = now_s() * 1000;
    if !t.token.is_empty() && t.exp_ms > now_ms + 60_000 { Some((t.token, t.exp_ms)) } else { None }
}

pub(crate) fn save_cached_token(cache: &std::path::Path, token: &str, exp_ms: u64) {
    if cache.as_os_str().is_empty() || token.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(cache);
    let path = cache.join("token.json");
    let tmp = cache.join(format!("token.{}.part", std::process::id()));
    if let Ok(bytes) = serde_json::to_vec(&CachedToken { token: token.to_string(), exp_ms })
        && std::fs::write(&tmp, bytes).is_ok()
    {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Converts a Pathfinder `Track` node into a download `spotify::Track`.
fn track_from_node(v: &Value, album_fallback: &str) -> Option<crate::spotify::Track> {
    let d = unwrap(v);
    let mut uri = st(d, "uri");
    if uri.is_empty() {
        uri = st(d, "_uri");
    }
    let id = uri.strip_prefix("spotify:track:")?.to_string();
    let title = st(d, "name");
    if id.is_empty() || title.is_empty() {
        return None;
    }
    let artist = arr(d, "artists.items")
        .first()
        .or_else(|| arr(d, "firstArtist.items").first())
        .map(|a| st(a, "profile.name"))
        .unwrap_or_default();
    let album = {
        let a = st(d, "albumOfTrack.name");
        if a.is_empty() { album_fallback.to_string() } else { a }
    };
    let ms = num(d, "duration.totalMilliseconds").max(num(d, "trackDuration.totalMilliseconds"));
    Some(crate::spotify::Track { id, artist, title, album, duration: (ms / 1000.0).round() as u32, yt: String::new() })
}

pub(crate) fn collection_from_playlist(pages: &[Value]) -> crate::spotify::Collection {
    let Some(first) = pages.first() else {
        return crate::spotify::Collection { kind: "playlist".into(), ..Default::default() };
    };
    let p = at(first, "data.playlistV2").cloned().unwrap_or_default();
    let mut tracks = Vec::new();
    for page in pages {
        for it in arr(page, "data.playlistV2.content.items") {
            if let Some(t) = track_from_node(it, "") {
                tracks.push(t);
            }
        }
    }
    crate::spotify::Collection {
        kind: "playlist".into(),
        name: st(&p, "name"),
        artist: String::new(),
        cover: best_image(arr(&p, "images.items.0.sources"), 640),
        tracks,
    }
}

pub(crate) fn collection_from_album(pages: &[Value]) -> crate::spotify::Collection {
    let Some(first) = pages.first() else {
        return crate::spotify::Collection { kind: "album".into(), ..Default::default() };
    };
    let a = at(first, "data.albumUnion").cloned().unwrap_or_default();
    let name = st(&a, "name");
    let artist = st(&a, "artists.items.0.profile.name");
    let mut tracks = Vec::new();
    for page in pages {
        for it in arr(page, "data.albumUnion.tracksV2.items") {
            if let Some(t) = track_from_node(it, &name) {
                tracks.push(t);
            }
        }
    }
    crate::spotify::Collection {
        kind: "album".into(),
        name,
        artist,
        cover: image_of(&a, 640),
        tracks,
    }
}

pub(crate) fn collection_from_track(v: &Value) -> Option<crate::spotify::Collection> {
    let d = at(v, "data.trackUnion")?;
    let t = track_from_node(d, "")?;
    Some(crate::spotify::Collection {
        kind: "track".into(),
        name: t.title.clone(),
        artist: t.artist.clone(),
        cover: image_of(d, 640),
        tracks: vec![t],
    })
}

impl Client {
    pub fn new(cache: PathBuf, lang: &str) -> Client {
        let http = reqwest::Client::builder().user_agent(USER_AGENT).timeout(std::time::Duration::from_secs(30)).build().unwrap();
        let mut hashes: Hashes = if cache.as_os_str().is_empty() {
            Hashes::default()
        } else {
            std::fs::read(cache.join("queries.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
        };
        for (op, h) in SEED {
            hashes.ops.entry(op.to_string()).or_insert_with(|| h.to_string());
        }
        let cached = load_cached_token(&cache).unwrap_or_default();
        Client {
            http,
            cache,
            lang: lang.to_string(),
            token: Mutex::new(cached),
            hashes: Mutex::new(hashes),
            scanned: Mutex::new(0),
            rate_limited_until: Mutex::new(0),
            images: tokio::sync::Semaphore::new(6),
            yt: crate::ytmusic::YtMusic::new(),
        }
    }

    async fn get_text(&self, url: &str) -> Result<String> {
        for attempt in 0..2 {
            let resp = self.http.get(url).header("Accept-Language", &self.lang).send().await?;
            let status = resp.status();
            if status.as_u16() == 429 {
                let retry_after = retry_after_secs(&resp);
                if attempt == 0 {
                    let wait = retry_after.unwrap_or(2);
                    if wait <= 8 {
                        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                        continue;
                    }
                }
                return Err(rate_limit_err(retry_after));
            }
            let body = resp.text().await?;
            if !status.is_success() {
                return Err(anyhow!("{url} returned HTTP {}", status.as_u16()));
            }
            return Ok(body);
        }
        Err(rate_limit_err(None))
    }

    async fn token(&self, fresh: bool) -> Result<String> {
        let mut t = self.token.lock().await;
        let now_ms = now_s() * 1000;
        if !fresh && !t.0.is_empty() && t.1 > now_ms + 60_000 {
            return Ok(t.0.clone());
        }
        if !fresh && let Some(cached) = load_cached_token(&self.cache) {
            *t = cached.clone();
            return Ok(cached.0);
        }
        {
            let until = *self.rate_limited_until.lock().await;
            let now = now_s();
            if now < until {
                return Err(rate_limit_err(Some(until - now)));
            }
        }
        let html = match self.get_text(TOKEN_PAGE).await {
            Ok(h) => h,
            Err(e) => {
                if is_rate_limited_err(&e) {
                    let wait = parse_rate_limit_secs(&e).unwrap_or(5).clamp(5, 60);
                    *self.rate_limited_until.lock().await = now_s() + wait;
                }
                return Err(e);
            }
        };
        let re = regex::Regex::new(r#"(?s)<script id="__NEXT_DATA__" type="application/json">(.*?)</script>"#).unwrap();
        let m = re.captures(&html).ok_or_else(|| anyhow!("no __NEXT_DATA__ in the embed page"))?;
        let nd: Value = serde_json::from_str(&m[1]).context("bad __NEXT_DATA__")?;
        let session = at(&nd, "props.pageProps.state.settings.session").ok_or_else(|| anyhow!("no session in the embed page"))?;
        let token = st(session, "accessToken");
        if token.is_empty() {
            return Err(anyhow!("no token in the embed page"));
        }
        let exp = num(session, "accessTokenExpirationTimestampMs") as u64;
        let exp_ms = if exp > 0 { exp } else { now_ms + 30 * 60_000 };
        *t = (token.clone(), exp_ms);
        save_cached_token(&self.cache, &token, exp_ms);
        Ok(token)
    }

    /// Reads the query hashes from the web player's scripts and saves them.
    /// Only one scan runs; the other requests wait for it, then use its hashes.
    async fn scan(&self, op: &str) -> Result<()> {
        let mut last = self.scanned.lock().await;
        if self.hashes.lock().await.ops.contains_key(op) {
            return Ok(());
        }
        if now_s() < *last + 600 {
            return Err(anyhow!("Spotify changed its web player; try again in a few minutes"));
        }
        *last = now_s();
        let html = self.get_text("https://open.spotify.com/").await?;
        let found = scan_scripts(&self.http, &html).await?;
        let mut h = self.hashes.lock().await;
        h.ops.extend(found);
        if !self.cache.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(&self.cache);
            let _ = std::fs::write(self.cache.join("queries.json"), serde_json::to_vec_pretty(&*h).unwrap_or_default());
        }
        Ok(())
    }

    async fn hash(&self, op: &str) -> Result<String> {
        if let Some(h) = self.hashes.lock().await.ops.get(op) {
            return Ok(h.clone());
        }
        self.scan(op).await?;
        self.hashes.lock().await.ops.get(op).cloned().ok_or_else(|| anyhow!("Spotify has no query {op} any more"))
    }

    /// One GraphQL query. It gets a new token on 401, retries once on 429, and finds new hashes
    /// when Spotify does not know one.
    pub async fn query(&self, op: &str, vars: Value) -> Result<Value> {
        let mut fresh_token = false;
        let mut rescanned = false;
        let mut retried_429 = false;
        for _ in 0..4 {
            let token = self.token(fresh_token).await?;
            let hash = self.hash(op).await?;
            let body = json!({"variables": vars, "operationName": op, "extensions": {"persistedQuery": {"version": 1, "sha256Hash": hash}}});
            let resp = self
                .http
                .post(PATHFINDER)
                .bearer_auth(&token)
                .header("app-platform", "WebPlayer")
                .header("Accept", "application/json")
                .header("Accept-Language", &self.lang)
                .header("Content-Type", "application/json;charset=UTF-8")
                .body(body.to_string())
                .send()
                .await?;
            let status = resp.status().as_u16();
            let retry_after = if status == 429 { retry_after_secs(&resp) } else { None };
            let text = resp.text().await?;
            if status == 401 && !fresh_token {
                fresh_token = true;
                continue;
            }
            // An unknown hash: HTTP 412, or an error that names it.
            if (status == 412 || text.contains("PersistedQueryNotFound")) && !rescanned {
                rescanned = true;
                self.hashes.lock().await.ops.remove(op);
                continue;
            }
            if status == 429 {
                if !retried_429 {
                    let wait = retry_after.unwrap_or(2);
                    if wait <= 8 {
                        retried_429 = true;
                        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                        continue;
                    }
                }
                return Err(rate_limit_err(retry_after));
            }
            if status != 200 {
                return Err(anyhow!("Spotify returned HTTP {status} for {op}"));
            }
            // `SPOTSEEK_EXPLORE_DEBUG=1`: the start of each raw answer goes to stderr.
            if std::env::var_os("SPOTSEEK_EXPLORE_DEBUG").is_some() {
                eprintln!("{op}: {}", text.chars().take(700).collect::<String>());
            }
            let v: Value = serde_json::from_str(&text).context("bad answer from Spotify")?;
            if at(&v, "data").is_none() {
                let msg = st(&v, "errors.0.message");
                return Err(anyhow!("Spotify: {}", if msg.is_empty() { "no data".into() } else { msg }));
            }
            return Ok(v);
        }
        Err(anyhow!("Spotify did not answer {op}"))
    }

    /// Reads a full playlist, album or track for downloading, using Pathfinder pagination (100
    /// tracks per playlist request, 300 per album) instead of scraping one embed page per track.
    pub async fn extract_collection(&self, kind: &str, id: &str) -> Result<crate::spotify::Collection> {
        let uri = format!("spotify:{kind}:{id}");
        match kind {
            "playlist" => {
                let mut pages = Vec::new();
                let mut offset = 0usize;
                loop {
                    if offset > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    }
                    let v = found(self.query("fetchPlaylist", json!({"uri": uri, "offset": offset, "limit": 100, "enableWatchFeedEntrypoint": false})).await?, "playlistV2")?;
                    let total = num(&v, "data.playlistV2.content.totalCount") as usize;
                    let got = arr(&v, "data.playlistV2.content.items").len();
                    pages.push(v);
                    offset += got;
                    if got == 0 || offset >= total {
                        break;
                    }
                }
                Ok(collection_from_playlist(&pages))
            }
            "album" => {
                let mut pages = Vec::new();
                let mut offset = 0usize;
                loop {
                    if offset > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    }
                    let v = found(self.query("getAlbum", json!({"uri": uri, "locale": "", "offset": offset, "limit": 300})).await?, "albumUnion")?;
                    let total = num(&v, "data.albumUnion.tracksV2.totalCount") as usize;
                    let got = arr(&v, "data.albumUnion.tracksV2.items").len();
                    pages.push(v);
                    offset += got;
                    if got == 0 || offset >= total {
                        break;
                    }
                }
                Ok(collection_from_album(&pages))
            }
            "track" => {
                let v = found(self.query("getTrack", json!({"uri": uri})).await?, "trackUnion")?;
                collection_from_track(&v).ok_or_else(|| anyhow!("Spotify did not return the track"))
            }
            _ => Err(anyhow!("cannot extract {uri}")),
        }
    }

    pub async fn home(&self) -> Result<Page> {
        let tz = std::env::var("TZ").unwrap_or_else(|_| "UTC".into());
        let v = self.query("home", json!({"timeZone": tz, "sp_t": "", "facet": "", "sectionItemsLimit": 20, "homeEndUserIntegration": "INTEGRATION_WEB_PLAYER"})).await?;
        Ok(home_page(&v))
    }

    pub async fn browse(&self) -> Result<Page> {
        let v = self.query("browseAll", json!({"pagePagination": {"offset": 0, "limit": 10}, "sectionPagination": {"offset": 0, "limit": 99}, "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER"})).await?;
        Ok(browse_page(&v))
    }

    pub async fn search(&self, q: &str) -> Result<Page> {
        let v = self
            .query(
                "searchDesktop",
                json!({"searchTerm": q, "offset": 0, "limit": 30, "numberOfTopResults": 5, "includeAudiobooks": false, "includeArtistHasConcertsField": false, "includePreReleases": true, "includeLocalConcertsField": false, "includeAuthors": false}),
            )
            .await?;
        Ok(search_page(&v, q))
    }

    pub async fn open(&self, uri: &str) -> Result<Page> {
        let kind = uri.split(':').nth(1).unwrap_or("");
        match kind {
            "artist" => Ok(artist_page(&found(self.query("queryArtistOverview", json!({"uri": uri, "locale": "", "includePrerelease": true})).await?, "artistUnion")?)),
            "album" => Ok(album_page(&found(self.query("getAlbum", json!({"uri": uri, "locale": "", "offset": 0, "limit": 300})).await?, "albumUnion")?)),
            "playlist" => {
                let mut page = Page::default();
                let mut offset = 0;
                loop {
                    if offset > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    }
                    let v = found(self.query("fetchPlaylist", json!({"uri": uri, "offset": offset, "limit": 100, "enableWatchFeedEntrypoint": false})).await?, "playlistV2")?;
                    let part = playlist_page(&v);
                    let total = num(&v, "data.playlistV2.content.totalCount") as usize;
                    let got = arr(&v, "data.playlistV2.content.items").len();
                    if offset == 0 {
                        page = part;
                    } else {
                        page.tracks.extend(part.tracks);
                    }
                    offset += got;
                    if got == 0 || offset >= total || offset >= PLAYLIST_MAX {
                        break;
                    }
                }
                Ok(page)
            }
            "page" | "genre" => {
                let id = uri.rsplit(':').next().unwrap_or("");
                let v = self
                    .query(
                        "browsePage",
                        json!({"uri": format!("spotify:page:{id}"), "pagePagination": {"offset": 0, "limit": 10}, "sectionPagination": {"offset": 0, "limit": 20}, "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER"}),
                    )
                    .await?;
                Ok(browse_page(&v))
            }
            "track" => {
                // A track opens its album: there the track is in its place.
                let v = found(self.query("getTrack", json!({"uri": uri})).await?, "trackUnion")?;
                let album = st(&v, "data.trackUnion.albumOfTrack.uri");
                if album.is_empty() {
                    return Err(anyhow!("Spotify did not say the album of this track"));
                }
                Box::pin(self.open(&album)).await
            }
            "user" => Err(anyhow!("profiles are not in Spotseek yet")),
            _ => Err(anyhow!("cannot open {uri}")),
        }
    }

    /// YouTube Music's songs and videos for `q`, as one section of tracks.
    pub async fn yt_search(&self, q: &str) -> Result<Page> {
        let items = self.yt.search(q).await?.iter().map(yt_item).collect();
        Ok(Page { kind: "youtube".into(), title: q.to_string(), sections: vec![Section { key: "youtube".into(), title: "YouTube Music".into(), items }], ..Default::default() })
    }

    /// A page of YouTube Music: an artist or a channel (`youtube:channel:UC…`), or an album
    /// (`youtube:album:MPREb_…`). A channel that uploads videos shows all its uploads (from
    /// yt-dlp; without it, the few that YouTube Music gives).
    pub async fn yt_open(&self, uri: &str) -> Result<Page> {
        use crate::ytmusic::{album_id, channel_id};
        if let Some(id) = album_id(uri) {
            let a = self.yt.album(&id).await?;
            let owner = if a.owner.is_empty() { String::new() } else { format!("youtube:channel:{}", a.owner) };
            let album_artists: Vec<ArtistLink> = a.owners.iter().map(|(n, cid)| ArtistLink { name: if n.is_empty() { a.artist.clone() } else { n.clone() }, uri: format!("youtube:channel:{cid}") }).collect();
            let tracks = a
                .tracks
                .iter()
                .map(|s| {
                    let mut it = yt_item(s);
                    it.image.clear();
                    if it.artist.is_empty() {
                        it.artist = owner.clone();
                    }
                    if it.artists.is_empty() {
                        it.artists = album_artists.clone();
                    }
                    it
                })
                .collect();
            // The artists, as cards that open each artist's page (as on a Spotify album).
            let mut sections = Vec::new();
            if !album_artists.is_empty() {
                let items = album_artists.iter().map(|al| Item { kind: "artist".into(), uri: al.uri.clone(), title: al.name.clone(), source: "youtube".into(), ..Default::default() }).collect();
                sections.push(Section { key: "artists".into(), title: "Artists".into(), items });
            } else if !owner.is_empty() {
                sections.push(Section { key: "artists".into(), title: "Artists".into(), items: vec![Item { kind: "artist".into(), uri: owner, title: a.artist.clone(), source: "youtube".into(), ..Default::default() }] });
            }
            return Ok(Page { kind: "album".into(), uri: format!("youtube:album:{id}"), title: a.title, subtitle: a.artist, image: a.image, stats: vec![a.sub], tracks, sections, ..Default::default() });
        }
        let id = channel_id(uri).ok_or_else(|| anyhow!("cannot open {uri}"))?;
        let ch = self.yt.channel(&id).await?;
        let own = format!("youtube:channel:{id}");
        let mut page = Page { kind: if ch.artist { "artist" } else { "channel" }.into(), uri: own.clone(), title: ch.name.clone(), image: ch.image.clone(), ..Default::default() };
        if !ch.subs.is_empty() && ch.subs != "0" {
            page.stats.push(format!("{} subscribers", ch.subs));
        }
        if ch.artist {
            page.tracks = ch.songs.iter().map(yt_item).collect();
            for (title, list) in &ch.shelves {
                let items = list.iter().map(|r| Item { kind: "album".into(), uri: format!("youtube:album:{}", r.id), title: r.title.clone(), subtitle: r.sub.clone(), image: r.image.clone(), source: "youtube".into(), ..Default::default() }).collect();
                // The keys of Spotify's artist page, so the window names the shelves the same.
                let key = if title.starts_with("Singles") { "singles".to_string() } else { title.to_lowercase() };
                page.sections.push(Section { key, title: title.clone(), items });
            }
            if !ch.videos.is_empty() {
                page.sections.push(Section { key: "videos".into(), title: "Videos".into(), items: ch.videos.iter().map(yt_item).collect() });
            }
        } else {
            // All the uploads, newest first. YouTube Music itself gives 10 at most.
            let all = yt_uploads(&id, &ch.name).await.unwrap_or_default();
            let list = if all.len() >= ch.videos.len() { all } else { ch.videos.clone() };
            page.tracks = list.iter().map(|s| Item { artist: own.clone(), ..yt_item(s) }).collect();
        }
        Ok(page)
    }

    /// A local copy of an image (kept in the cache folder).
    pub async fn image(&self, url: &str) -> Result<PathBuf> {
        use sha2::{Digest, Sha256};
        if !url.starts_with("https://") {
            return Err(anyhow!("not an image URL"));
        }
        let name = format!("{:x}", Sha256::digest(url.as_bytes()));
        let path = self.cache.join("img").join(format!("{}.jpg", &name[..20]));
        if path.exists() {
            return Ok(path);
        }
        let _p = self.images.acquire().await?;
        crate::spotify::download_file(url, &path).await?;
        Ok(path)
    }
}

/// A song or a video of YouTube Music as a track of Explore.
pub fn yt_item(s: &crate::ytmusic::Song) -> Item {
    Item {
        kind: "track".into(),
        uri: format!("youtube:video:{}", s.id),
        title: s.title.clone(),
        subtitle: s.artist.clone(),
        image: s.image.clone(),
        secs: s.secs,
        plays: s.plays,
        source: "youtube".into(),
        note: if !s.video { "" } else if s.official { "clip" } else { "video" }.into(),
        by: s.by.clone(),
        // The album (when known) and the pages of the artist(s) or uploader.
        album: if s.album_id.is_empty() { String::new() } else { format!("youtube:album:{}", s.album_id) },
        artist: if s.owner.is_empty() { String::new() } else { format!("youtube:channel:{}", s.owner) },
        artists: s
            .owners
            .iter()
            .map(|(name, id)| ArtistLink {
                name: if name.is_empty() {
                    if !s.by.is_empty() { s.by.clone() } else { s.artist.clone() }
                } else {
                    name.clone()
                },
                uri: format!("youtube:channel:{id}"),
            })
            .collect(),
        ..Default::default()
    }
}

/// The uploads of a channel, newest first (at most 200), from yt-dlp's list of its videos.
async fn yt_uploads(channel: &str, name: &str) -> Result<Vec<crate::ytmusic::Song>> {
    let mut c = crate::convert::command("yt-dlp");
    c.args(["--no-warnings", "--ignore-config", "--flat-playlist", "--playlist-end", "200", "--print", "%(id)s\t%(duration)s\t%(view_count)s\t%(title)s"])
        .arg(format!("https://www.youtube.com/channel/{channel}/videos"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let out = tokio::time::timeout(std::time::Duration::from_secs(40), c.output()).await.map_err(|_| anyhow!("yt-dlp does not answer"))??;
    Ok(String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| upload_line(l, channel, name)).collect())
}

/// One line of that list: id, seconds, views, title (tabs between them).
fn upload_line(line: &str, channel: &str, name: &str) -> Option<crate::ytmusic::Song> {
    let mut p = line.splitn(4, '\t');
    let (id, secs, views, raw) = (p.next()?, p.next()?, p.next()?, p.next()?);
    if id.len() != 11 || raw.trim().is_empty() {
        return None;
    }
    let (artist, title) = crate::ytmusic::video_names(raw.trim(), name);
    let by = if crate::rank::norm(&artist) == crate::rank::norm(name) { String::new() } else { name.to_string() };
    Some(crate::ytmusic::Song {
        id: id.to_string(),
        title,
        artist,
        secs: secs.parse::<f64>().map(|x| x.round() as u32).unwrap_or(0),
        plays: views.parse::<f64>().map(|x| x as u64).unwrap_or(0),
        image: format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"),
        video: true,
        by,
        owner: channel.to_string(),
        ..Default::default()
    })
}

/// YouTube downloads need yt-dlp. Its version, or why it cannot run.
async fn yt_check() -> Result<String> {
    let mut c = crate::convert::command("yt-dlp");
    c.arg("--version").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let out = tokio::time::timeout(std::time::Duration::from_secs(15), c.output()).await.map_err(|_| anyhow!("yt-dlp does not answer"))?.map_err(|_| anyhow!("yt-dlp is not installed"))?;
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || version.is_empty() {
        return Err(anyhow!("yt-dlp does not work"));
    }
    Ok(version)
}

/// The query hashes in the web player's scripts: the main scripts of the page, then the parts
/// they load later (the search and browse queries are there).
async fn scan_scripts(http: &reqwest::Client, html: &str) -> Result<HashMap<String, String>> {
    let script_re = regex::Regex::new(r#"https://open\.spotifycdn\.com/cdn/build/web-player/[^"']+\.js"#).unwrap();
    let op_re = regex::Regex::new(r#""([A-Za-z]+)","(?:query|mutation)","([a-f0-9]{64})""#).unwrap();
    let mut scripts: Vec<String> = script_re.find_iter(html).map(|m| m.as_str().to_string()).collect();
    scripts.sort();
    scripts.dedup();
    if scripts.is_empty() {
        return Err(anyhow!("no web player scripts on open.spotify.com"));
    }
    let get = |u: String| {
        let http = http.clone();
        async move {
            let r = http.get(&u).send().await.ok()?;
            if !r.status().is_success() {
                return None;
            }
            r.text().await.ok()
        }
    };
    let mut ops = HashMap::new();
    let mut main = String::new();
    for u in &scripts {
        if let Some(body) = get(u.clone()).await {
            for c in op_re.captures_iter(&body) {
                ops.insert(c[1].to_string(), c[2].to_string());
            }
            if u.contains("/web-player.") {
                main = body;
            }
        }
    }
    if OPS.iter().all(|o| ops.contains_key(*o)) {
        return Ok(ops);
    }
    // The part files: `{id:"name"}` and `{id:"8-hex hash"}` maps in the main script.
    let pair_re = regex::Regex::new(r#"(\d+):"([a-z0-9][a-z0-9\-~_.]*)""#).unwrap();
    let hex_re = regex::Regex::new(r"^[a-f0-9]{8}$").unwrap();
    let (mut names, mut hashes) = (HashMap::new(), HashMap::new());
    for c in pair_re.captures_iter(&main) {
        let (k, v) = (c[1].to_string(), c[2].to_string());
        if hex_re.is_match(&v) {
            hashes.entry(k).or_insert(v);
        } else {
            names.entry(k).or_insert(v);
        }
    }
    let base = "https://open.spotifycdn.com/cdn/build/web-player/";
    let urls: Vec<String> = hashes.iter().map(|(k, h)| format!("{base}{}.{h}.js", names.get(k).unwrap_or(k))).collect();
    let mut set = tokio::task::JoinSet::new();
    let sem = Arc::new(tokio::sync::Semaphore::new(12));
    for u in urls {
        let (sem, fut) = (sem.clone(), get(u));
        set.spawn(async move {
            let _p = sem.acquire().await;
            fut.await
        });
    }
    while let Some(r) = set.join_next().await {
        if let Ok(Some(body)) = r {
            for c in op_re.captures_iter(&body) {
                ops.insert(c[1].to_string(), c[2].to_string());
            }
        }
    }
    Ok(ops)
}

// ---------------------------------------------------------------------------------------------
// The stdin/stdout loop.

#[derive(Deserialize, Default)]
#[serde(default)]
struct Request {
    id: u64,
    op: String,
    q: String,
    uri: String,
    url: String,
}

async fn answer(c: &Client, r: &Request) -> Value {
    let page = match r.op.as_str() {
        "home" => c.home().await,
        "browse" => c.browse().await,
        "search" => c.search(r.q.trim()).await,
        "open" => c.open(&r.uri).await,
        "yt_search" => c.yt_search(r.q.trim()).await,
        "yt_open" => c.yt_open(&r.uri).await,
        "yt_check" => {
            return match yt_check().await {
                Ok(v) => json!({"id": r.id, "ok": true, "version": v}),
                Err(e) => json!({"id": r.id, "ok": false, "error": e.to_string()}),
            };
        }
        "image" => {
            return match c.image(&r.url).await {
                Ok(p) => json!({"id": r.id, "path": p.to_string_lossy()}),
                Err(e) => json!({"id": r.id, "error": e.to_string()}),
            };
        }
        op => Err(anyhow!("unknown op {op:?}")),
    };
    match page {
        Ok(p) => json!({"id": r.id, "page": p}),
        Err(e) => json!({"id": r.id, "error": e.to_string()}),
    }
}

/// Spotify answers `NotFound` for a thing that does not exist, and for a private playlist (it
/// does not say which). The error is the word `not_found`: the window says it in its language.
fn found(v: Value, root: &str) -> Result<Value> {
    if st(&v, &format!("data.{root}.__typename")) == "NotFound" || at(&v, &format!("data.{root}")).is_none_or(Value::is_null) {
        return Err(anyhow!("not_found"));
    }
    Ok(v)
}

pub async fn serve(cache: PathBuf, lang: String) -> i32 {
    use std::io::{BufRead, Write};
    let client = Arc::new(Client::new(cache, &lang));
    // Stdin is read on a thread; answers go out through one channel, one line each.
    let (req_tx, mut req_rx) = tokio::sync::mpsc::unbounded_channel::<Request>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(std::result::Result::ok) {
            if let Ok(req) = serde_json::from_str::<Request>(line.trim())
                && req_tx.send(req).is_err()
            {
                break;
            }
        }
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let writer = std::thread::spawn(move || {
        let mut out = std::io::stdout().lock();
        while let Some(line) = rx.blocking_recv() {
            if writeln!(out, "{line}").is_err() || out.flush().is_err() {
                break;
            }
        }
    });
    while let Some(req) = req_rx.recv().await {
        let (client, tx) = (client.clone(), tx.clone());
        tokio::spawn(async move {
            let v = answer(&client, &req).await;
            let _ = tx.send(v.to_string());
        });
    }
    drop(tx);
    let _ = tokio::task::spawn_blocking(move || writer.join()).await;
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/explore").join(format!("{name}.json"));
        serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap()
    }

    #[test]
    fn a_line_of_the_uploads_list() {
        let s = upload_line("abcdefghijk\t270.0\t379\tSome Artist - A Song (Bootleg)", "UC0000000000000000000001", "Uploader 1").unwrap();
        assert_eq!((s.id.as_str(), s.secs, s.plays, s.artist.as_str(), s.title.as_str(), s.by.as_str()), ("abcdefghijk", 270, 379, "Some Artist", "A Song (Bootleg)", "Uploader 1"));
        assert!(s.video && !s.official && s.owner == "UC0000000000000000000001");
        // A video with no "Artist - Title": the channel is the artist. No length: 0.
        let s = upload_line("abcdefghijk\tNA\tNA\tLive at the club", "UC0000000000000000000001", "Uploader 1").unwrap();
        assert_eq!((s.artist.as_str(), s.by.as_str(), s.secs, s.plays), ("Uploader 1", "", 0, 0));
        assert!(upload_line("ERROR: something", "UC1", "x").is_none());
    }

    #[test]
    fn a_private_or_missing_page_is_not_an_empty_page() {
        let gone = json!({"data": {"playlistV2": {"__typename": "NotFound", "message": "Object with uri 'spotify:playlist:x' not found"}}});
        assert_eq!(found(gone, "playlistV2").unwrap_err().to_string(), "not_found");
        assert_eq!(found(json!({"data": {"albumUnion": null}}), "albumUnion").unwrap_err().to_string(), "not_found");
        assert!(found(fixture("album"), "albumUnion").is_ok());
        assert!(found(fixture("playlist"), "playlistV2").is_ok());
        assert!(found(fixture("artist"), "artistUnion").is_ok());
    }

    #[test]
    fn search() {
        let p = search_page(&fixture("search"), "daft punk");
        let keys: Vec<&str> = p.sections.iter().map(|s| s.key.as_str()).collect();
        for k in ["top", "tracks", "artists", "albums", "playlists", "users", "genres"] {
            assert!(keys.contains(&k), "no {k} section: {keys:?}");
        }
        let tracks = &p.sections.iter().find(|s| s.key == "tracks").unwrap().items;
        let t = &tracks[0];
        assert_eq!((t.kind.as_str(), t.title.as_str(), t.subtitle.as_str(), t.secs), ("track", "One More Time", "Daft Punk", 320));
        assert!(t.image.starts_with("https://") && t.album.starts_with("spotify:album:"));
        let artist = &p.sections.iter().find(|s| s.key == "artists").unwrap().items[0];
        assert_eq!((artist.kind.as_str(), artist.title.as_str()), ("artist", "Daft Punk"));
        let genre = &p.sections.iter().find(|s| s.key == "genres").unwrap().items[0];
        assert_eq!(genre.kind, "page");
    }

    #[test]
    fn artist() {
        let p = artist_page(&fixture("artist"));
        assert_eq!(p.title, "Daft Punk");
        assert!(!p.image.is_empty() && !p.about.contains('<'));
        assert!(p.stats[0].ends_with("monthly listeners"));
        assert!(p.tracks.len() >= 3 && p.tracks[0].plays > 0);
        let related = p.sections.iter().find(|s| s.key == "related").unwrap();
        assert_eq!(related.items[0].kind, "artist");
        assert!(p.sections.iter().any(|s| s.key == "albums" && s.items[0].kind == "album"));
    }

    #[test]
    fn album_and_playlist() {
        let a = album_page(&fixture("album"));
        assert_eq!(a.title, "Random Access Memories");
        assert_eq!(a.tracks[0].title, "Give Life Back to Music");
        assert!(a.tracks.iter().all(|t| t.album == a.uri));
        let p = playlist_page(&fixture("playlist"));
        assert!(!p.title.is_empty() && !p.tracks.is_empty());
        let t = &p.tracks[0];
        assert!(t.bpm > 0.0 && !t.key.is_empty() && t.secs > 0, "{t:?}");
    }

    #[test]
    fn home_and_browse() {
        let h = home_page(&fixture("home"));
        assert!(h.sections.len() >= 3);
        assert!(h.sections.iter().all(|s| !s.items.is_empty() && !s.title.is_empty()));
        let b = browse_page(&fixture("browse"));
        let g = &b.sections[0].items[0];
        assert_eq!(g.kind, "page");
        assert!(g.uri.starts_with("spotify:page:") && g.color.starts_with('#'));
        let page = browse_page(&fixture("genre"));
        assert_eq!(page.kind, "page");
        assert!(!page.title.is_empty() && !page.sections.is_empty());
    }

    #[test]
    fn small_helpers() {
        assert_eq!(thousands(28350251), "28,350,251");
        assert_eq!(plain("Hi <a href=\"x\">Daft &amp; Punk</a>"), "Hi Daft & Punk");
        assert_eq!(best_image(&[json!({"url":"a","width":64}), json!({"url":"b","width":300}), json!({"url":"c","width":640})], 300), "b");
    }

    #[test]
    fn collections_from_pathfinder_and_rate_limit_helpers() {
        let p = collection_from_playlist(&[fixture("playlist")]);
        assert_eq!(p.kind, "playlist");
        assert!(!p.name.is_empty() && p.tracks.len() == 4);
        assert_eq!(p.tracks[0].artist, "Don Toliver");
        assert_eq!(p.tracks[0].title, "VOGUE (feat. Tame Impala & FKA Twigs)");
        assert_eq!(p.tracks[0].album, "NITROUS");
        assert_eq!(p.tracks[0].id, "0KZi2EIPlUGzm75Mcp9MGo");

        let a = collection_from_album(&[fixture("album")]);
        assert_eq!(a.kind, "album");
        assert_eq!(a.name, "Random Access Memories");
        assert_eq!(a.artist, "Daft Punk");
        assert_eq!(a.tracks.len(), 4);
        assert!(a.tracks.iter().all(|t| t.album == "Random Access Memories"));

        // getTrack puts the artist under firstArtist.items rather than artists.items.
        let tr = collection_from_track(&json!({
            "data": {
                "trackUnion": {
                    "uri": "spotify:track:abc123",
                    "name": "One More Time",
                    "duration": {"totalMilliseconds": 320000},
                    "firstArtist": {"items": [{"profile": {"name": "Daft Punk"}}]},
                    "albumOfTrack": {"name": "Discovery"}
                }
            }
        }))
        .unwrap();
        assert_eq!((tr.kind.as_str(), tr.artist.as_str(), tr.name.as_str()), ("track", "Daft Punk", "One More Time"));
        assert_eq!((tr.tracks[0].artist.as_str(), tr.tracks[0].album.as_str(), tr.tracks[0].duration), ("Daft Punk", "Discovery", 320));

        let e = rate_limit_err(Some(30));
        assert!(is_rate_limited_err(&e));
        assert_eq!(parse_rate_limit_secs(&e), Some(30));
        let e0 = rate_limit_err(None);
        assert!(is_rate_limited_err(&e0));
        assert_eq!(parse_rate_limit_secs(&e0), None);
        assert!(!is_rate_limited_err(&anyhow!("not_found")));

        // Shared disk token cache persists valid tokens and ignores expired ones.
        let dir = std::env::temp_dir().join(format!("spotseek-token-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let future = (now_s() + 1800) * 1000;
        save_cached_token(&dir, "tok-fresh", future);
        assert_eq!(load_cached_token(&dir), Some(("tok-fresh".into(), future)));
        save_cached_token(&dir, "tok-old", now_s() * 1000);
        assert_eq!(load_cached_token(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
