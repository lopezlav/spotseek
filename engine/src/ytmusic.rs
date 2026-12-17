//! YouTube Music with no account and no API key: the requests of its web player
//! (`music.youtube.com/youtubei/v1`). Explore's YouTube results come from here, and a YouTube
//! link becomes a collection of one track that is downloaded from that exact video. The pages
//! of an artist, a channel and an album come from the same requests (`browse`).
//!
//! A search asks two lists: songs (releases of labels, which Spotify mostly has too) and videos
//! (uploads: bootlegs, edits, sets, which Spotify does not have).

use std::sync::Mutex;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::rank::{main_artist, norm};
use crate::spotify::{Collection, Track};

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
const SITE: &str = "https://music.youtube.com";
/// The web player version the requests name. YouTube takes old ones for years; when it stops,
/// the current one is read from the page (`refresh_version`).
const CLIENT_VERSION: &str = "1.20261208.11.00";
/// The search filters of the web player: songs only, videos only.
const SONGS: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";
const VIDEOS: &str = "EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    /// The video id (11 characters).
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub secs: u32,
    pub plays: u64,
    /// An image URL.
    pub image: String,
    /// A video (an upload or a music video), not a song of a release.
    pub video: bool,
    /// The artist's own music video: the same recording as the song, often with an intro.
    pub official: bool,
    /// Who uploaded a video, when that is not the artist.
    pub by: String,
    /// The page of the artist or of the uploader (a channel id, "UC…"), when it is known.
    pub owner: String,
    /// Every artist or channel linked on the item: `(name, channel_id)`.
    pub owners: Vec<(String, String)>,
    /// The album's browse id ("MPREb_…"), when it is known.
    pub album_id: String,
}

/// An album, a single or an EP on an artist's page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    /// The browse id ("MPREb_…").
    pub id: String,
    pub title: String,
    /// "Single • 2025", "2023".
    pub sub: String,
    pub image: String,
}

/// The page of an artist or of a channel that uploads videos.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub image: String,
    /// "1.2M" (subscribers), or empty.
    pub subs: String,
    /// An artist of YouTube Music (songs, albums), not a channel of uploads.
    pub artist: bool,
    /// An artist's top songs.
    pub songs: Vec<Song>,
    pub videos: Vec<Song>,
    /// "Albums", "Singles & EPs": each with its releases.
    pub shelves: Vec<(String, Vec<Release>)>,
}

/// An album with its songs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artist: String,
    /// The artist's page (a channel id).
    pub owner: String,
    /// Every artist linked on the album: `(name, channel_id)`.
    pub owners: Vec<(String, String)>,
    /// "Single • 2014", and "4 songs • 24 minutes".
    pub sub: String,
    pub about: String,
    pub image: String,
    pub tracks: Vec<Song>,
}

impl Song {
    /// The first artist and the whole title: "Opal (Four Tet Remix)" is not "Opal".
    fn key(&self) -> String {
        format!("{}|{}", norm(main_artist(&self.artist)), norm(&self.title))
    }
}

// ---------------------------------------------------------------------------------------------
// Reading the JSON. The answers are deep trees of "renderers"; every read is tolerant.

/// Every value of `key`, at any depth, in document order.
fn find_all<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if k == key {
                    out.push(x);
                }
                find_all(x, key, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| find_all(x, key, out)),
        _ => {}
    }
}

fn first_str(v: &Value, key: &str) -> String {
    let mut out = Vec::new();
    find_all(v, key, &mut out);
    out.iter().find_map(|x| x.as_str()).unwrap_or("").to_string()
}

fn runs(v: &Value) -> &[Value] {
    v["runs"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn runs_text(v: &Value) -> String {
    runs(v).iter().filter_map(|r| r["text"].as_str()).collect()
}

/// "Bicep • Isles • 4:07" as its parts.
fn groups(v: &Value) -> Vec<String> {
    runs_text(v).split(" • ").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// "4:30" → 270, "1:24:57" → 5097.
fn clock(s: &str) -> Option<u32> {
    let parts: Vec<&str> = s.split(':').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty() || p.len() > 2 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some(parts.iter().fold(0, |n, p| n * 60 + p.parse::<u32>().unwrap_or(0)))
}

/// "116M plays" → 116000000, "5.3M views" → 5300000, "275 plays" → 275.
fn count(s: &str) -> u64 {
    let word = s.split_whitespace().next().unwrap_or("");
    let (digits, mult) = match word.chars().last() {
        Some('K') => (&word[..word.len() - 1], 1e3),
        Some('M') => (&word[..word.len() - 1], 1e6),
        Some('B') => (&word[..word.len() - 1], 1e9),
        _ => (word, 1.0),
    };
    digits.replace(',', "").parse::<f64>().map(|n| (n * mult) as u64).unwrap_or(0)
}

/// The largest picture. Album covers come from a server that makes any size: ask for `want`.
fn image(thumbs: &Value, want: u32) -> String {
    let url = thumbs.as_array().and_then(|a| a.last()).and_then(|t| t["url"].as_str()).unwrap_or("");
    match url.rfind("=w") {
        Some(i) if url.contains("googleusercontent.com") => format!("{}=w{want}-h{want}-l90-rj", &url[..i]),
        _ => url.to_string(),
    }
}

/// Words in brackets that say what the video is, not what the song is.
const NOISE: &[&str] = &["official", "oficial", "officiel", "video", "videoclip", "videoclipe", "audio", "lyric", "lyrics", "letra", "visualizer", "visualiser", "hd", "hq", "4k", "mv"];

/// "BICEP | GLUE (Official Video)" → "BICEP | GLUE". Brackets like "(Four Tet Remix)" stay.
fn without_noise(title: &str) -> String {
    let re = regex::Regex::new(r"\s*[\(\[]([^\)\]]*)[\)\]]").unwrap();
    let out = re.replace_all(title, |c: &regex::Captures| {
        let inner = norm(&c[1]);
        if inner.split(' ').any(|w| NOISE.contains(&w)) { String::new() } else { c[0].to_string() }
    });
    let out = out.trim();
    if out.is_empty() { title.trim().to_string() } else { out.to_string() }
}

/// The artist and the title of a video. Uploads are named "Artist - Title"; a music video of
/// the artist's own channel is "ARTIST | TITLE" or only the title. Else the channel is the artist.
pub fn video_names(raw: &str, channel: &str) -> (String, String) {
    let t = without_noise(raw);
    let channel = channel.trim_end_matches(" - Topic").trim();
    for sep in [" - ", " – ", " — "] {
        if let Some((a, b)) = t.split_once(sep)
            && !a.trim().is_empty()
            && !b.trim().is_empty()
        {
            return (a.trim().to_string(), b.trim().to_string());
        }
    }
    if let Some((a, b)) = t.split_once(" | ")
        && norm(a) == norm(channel)
        && !b.trim().is_empty()
    {
        return (a.trim().to_string(), b.trim().to_string());
    }
    (channel.to_string(), t)
}

/// What a song or a video is, from its type and its texts.
fn song_from(id: String, kind: &str, raw_title: String, by: &[String], thumbs: &Value) -> Option<Song> {
    if id.is_empty() || raw_title.is_empty() {
        return None;
    }
    let secs = by.iter().rev().find_map(|g| clock(g)).unwrap_or(0);
    let plays = by.iter().find(|g| g.ends_with("plays") || g.ends_with("views")).map(|g| count(g)).unwrap_or(0);
    let first = by.first().cloned().unwrap_or_default();
    match kind {
        // A song of a release: artists, then the album.
        "MUSIC_VIDEO_TYPE_ATV" => {
            let album = by.get(1).filter(|g| by.len() >= 3 && clock(g).is_none() && !g.ends_with("plays") && !g.ends_with("views")).cloned().unwrap_or_default();
            Some(Song { id, title: raw_title, artist: first, album, secs, plays, image: image(thumbs, 300), ..Default::default() })
        }
        "MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_UGC" | "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC" => {
            let (artist, title) = video_names(&raw_title, &first);
            let by = if norm(&first) == norm(&artist) { String::new() } else { first };
            Some(Song { id, title, artist, secs, plays, image: image(thumbs, 300), video: true, official: kind == "MUSIC_VIDEO_TYPE_OMV", by, ..Default::default() })
        }
        // Podcast episodes and what is not music.
        _ => None,
    }
}

/// The songs or videos of a search answer.
pub fn search_songs(v: &Value) -> Vec<Song> {
    let mut items = Vec::new();
    find_all(v, "musicResponsiveListItemRenderer", &mut items);
    items
        .into_iter()
        .filter_map(|it| {
            let cols: Vec<&Value> = it["flexColumns"].as_array().into_iter().flatten().map(|c| &c["musicResponsiveListItemFlexColumnRenderer"]["text"]).collect();
            let mut id = it["playlistItemData"]["videoId"].as_str().unwrap_or("").to_string();
            if id.is_empty() {
                id = first_str(it, "videoId");
            }
            let mut by = cols.get(1).map(|c| groups(c)).unwrap_or_default();
            // The plays of a song are in a column of their own.
            by.extend(cols.get(2).map(|c| groups(c)).unwrap_or_default());
            // In an album the length is in a fixed column.
            for c in it["fixedColumns"].as_array().into_iter().flatten() {
                by.extend(groups(&c["musicResponsiveListItemFixedColumnRenderer"]["text"]));
            }
            let mut song = song_from(id, &first_str(it, "musicVideoType"), cols.first().map(|c| runs_text(c)).unwrap_or_default(), &by, &it["thumbnail"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"])?;
            song.owners = cols.get(1).map(|c| owners_of(c)).unwrap_or_default();
            if song.owners.is_empty() {
                let id = browse_of(&it["menu"], &["MUSIC_PAGE_TYPE_ARTIST", "MUSIC_PAGE_TYPE_USER_CHANNEL"]);
                if !id.is_empty() {
                    let name = if !song.by.is_empty() { song.by.clone() } else { song.artist.clone() };
                    song.owners.push((name, id));
                }
            }
            song.owner = song.owners.first().map(|(_, id)| id.clone()).unwrap_or_default();
            let aid = cols.get(1).map(|c| browse_of(c, &["MUSIC_PAGE_TYPE_ALBUM"])).unwrap_or_default();
            let aid = if aid.is_empty() { browse_of(&it["menu"], &["MUSIC_PAGE_TYPE_ALBUM"]) } else { aid };
            if aid.starts_with("MPREb_") {
                song.album_id = aid;
            }
            Some(song)
        })
        .collect()
}

/// The first `browseId` inside `v` whose `pageType` is one of `kinds`.
fn browse_of(v: &Value, kinds: &[&str]) -> String {
    let mut eps = Vec::new();
    find_all(v, "browseEndpoint", &mut eps);
    eps.into_iter()
        .find_map(|b| {
            let kind = b["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"].as_str().unwrap_or("");
            kinds.contains(&kind).then(|| b["browseId"].as_str().unwrap_or("").to_string()).filter(|id| !id.is_empty())
        })
        .unwrap_or_default()
}

/// Every artist or uploader channel linked in `text`, in order, deduplicated by channel id.
fn owners_of(text: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for r in runs(text) {
        let b = &r["navigationEndpoint"]["browseEndpoint"];
        let kind = b["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"].as_str().unwrap_or("");
        let id = b["browseId"].as_str().unwrap_or("");
        if (kind == "MUSIC_PAGE_TYPE_ARTIST" || kind == "MUSIC_PAGE_TYPE_USER_CHANNEL") && !id.is_empty() && !out.iter().any(|(_, x)| x == id) {
            out.push((r["text"].as_str().unwrap_or("").trim().to_string(), id.to_string()));
        }
    }
    out
}

/// The cards of a shelf of a page: videos, and albums or singles.
fn shelf_cards(shelf: &Value) -> (Vec<Song>, Vec<Release>) {
    let (mut videos, mut releases) = (Vec::new(), Vec::new());
    for it in shelf["contents"].as_array().into_iter().flatten() {
        let it = &it["musicTwoRowItemRenderer"];
        let thumbs = &it["thumbnailRenderer"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"];
        let title = runs_text(&it["title"]);
        let nav = &it["navigationEndpoint"];
        if let Some(id) = nav["watchEndpoint"]["videoId"].as_str() {
            if let Some(mut song) = song_from(id.to_string(), &first_str(nav, "musicVideoType"), title, &groups(&it["subtitle"]), thumbs) {
                song.owners = owners_of(&it["subtitle"]);
                if song.owners.is_empty() {
                    let cid = browse_of(&it["menu"], &["MUSIC_PAGE_TYPE_ARTIST", "MUSIC_PAGE_TYPE_USER_CHANNEL"]);
                    if !cid.is_empty() {
                        let name = if !song.by.is_empty() { song.by.clone() } else { song.artist.clone() };
                        song.owners.push((name, cid));
                    }
                }
                song.owner = song.owners.first().map(|(_, id)| id.clone()).unwrap_or_default();
                videos.push(song);
            }
        } else if first_str(nav, "pageType") == "MUSIC_PAGE_TYPE_ALBUM" {
            let id = nav["browseEndpoint"]["browseId"].as_str().unwrap_or("").to_string();
            if !id.is_empty() && !title.is_empty() {
                releases.push(Release { id, title, sub: runs_text(&it["subtitle"]), image: image(thumbs, 300) });
            }
        }
    }
    (videos, releases)
}

/// The page of an artist or of a channel (a `browse` answer for its id).
pub fn channel_page(v: &Value, id: &str) -> Option<Channel> {
    let header = v["header"].as_object()?.values().next()?;
    let name = runs_text(&header["title"]);
    if name.is_empty() {
        return None;
    }
    let artist = v["header"].get("musicImmersiveHeaderRenderer").is_some();
    let mut thumbs = Vec::new();
    find_all(header, "thumbnails", &mut thumbs);
    let mut subs = Vec::new();
    find_all(header, "subscriberCountText", &mut subs);
    let mut ch = Channel { id: id.to_string(), name, artist, image: thumbs.first().map(|t| image(t, 300)).unwrap_or_default(), subs: subs.first().map(|t| runs_text(t)).unwrap_or_default(), ..Default::default() };
    let mut lists = Vec::new();
    find_all(v, "sectionListRenderer", &mut lists);
    for c in lists.first().and_then(|l| l["contents"].as_array()).into_iter().flatten() {
        if let Some(shelf) = c.get("musicShelfRenderer") {
            ch.songs.extend(search_songs(shelf));
        } else if let Some(shelf) = c.get("musicCarouselShelfRenderer") {
            let title = runs_text(&shelf["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"]);
            let (videos, releases) = shelf_cards(shelf);
            ch.videos.extend(videos);
            if !releases.is_empty() {
                ch.shelves.push((title, releases));
            }
        }
    }
    for s in ch.songs.iter_mut().chain(ch.videos.iter_mut()) {
        if s.owners.is_empty() {
            s.owners.push((ch.name.clone(), id.to_string()));
        }
        if s.owner.is_empty() {
            s.owner = id.to_string();
        }
    }
    Some(ch)
}

/// An album (a `browse` answer for its id): the header and the songs in their order.
pub fn album_page(v: &Value, id: &str) -> Option<Album> {
    let mut headers = Vec::new();
    find_all(v, "musicResponsiveHeaderRenderer", &mut headers);
    let h = headers.first()?;
    let title = runs_text(&h["title"]);
    let artist = runs_text(&h["straplineTextOne"]);
    let mut thumbs = Vec::new();
    find_all(&h["thumbnail"], "thumbnails", &mut thumbs);
    let cover = thumbs.first().map(|t| image(t, 300)).unwrap_or_default();
    let mut tracks = search_songs(&v["contents"]);
    for t in &mut tracks {
        t.album = title.clone();
        if t.artist.is_empty() {
            t.artist = artist.clone();
        }
        if t.image.is_empty() {
            t.image = cover.clone();
        }
    }
    if title.is_empty() || tracks.is_empty() {
        return None;
    }
    let sub = [runs_text(&h["subtitle"]), runs_text(&h["secondSubtitle"])].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" • ");
    let owners = owners_of(&h["straplineTextOne"]);
    let owner = owners.first().map(|(_, id)| id.clone()).unwrap_or_default();
    Some(Album { id: id.to_string(), title, artist, owner, owners, sub, about: String::new(), image: cover, tracks })
}

/// The id of a YouTube Music album: `youtube:album:MPREb_…`, or its link (`…/browse/MPREb_…`).
pub fn album_id(input: &str) -> Option<String> {
    let s = input.trim();
    let rest = match s.strip_prefix("youtube:album:") {
        Some(id) => id,
        None => s.split_once("music.youtube.com/browse/")?.1,
    };
    let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    (id.starts_with("MPREb_") && id.len() > 8).then_some(id)
}

/// The id of a channel or of an artist: `youtube:channel:UC…`, or a link with `/channel/UC…`.
pub fn channel_id(input: &str) -> Option<String> {
    let s = input.trim();
    let rest = match s.strip_prefix("youtube:channel:") {
        Some(id) => id,
        None => s.split_once("youtube.com/channel/")?.1,
    };
    let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    (id.starts_with("UC") && id.len() == 24).then_some(id)
}

/// The one video of a "next" answer (what the player shows for a video id).
pub fn next_song(v: &Value, id: &str) -> Option<Song> {
    let mut items = Vec::new();
    find_all(v, "playlistPanelVideoRenderer", &mut items);
    let it = items.iter().find(|it| it["videoId"].as_str() == Some(id)).or(items.first())?;
    let mut by = groups(&it["longBylineText"]);
    // Songs: artist, album, year. Videos: channel, views, likes.
    by.retain(|g| !g.ends_with("likes") && !(g.len() == 4 && g.bytes().all(|b| b.is_ascii_digit())));
    by.push(runs_text(&it["lengthText"]));
    let mut s = song_from(id.to_string(), &first_str(it, "musicVideoType"), runs_text(&it["title"]), &by, &it["thumbnail"]["thumbnails"])?;
    s.image = image(&it["thumbnail"]["thumbnails"], 640);
    Some(s)
}

/// Songs first, then the videos that are not one of those songs again: the artist's own music
/// video of a song, or an upload of it with the same length. A video id shows once.
pub fn merge(songs: Vec<Song>, videos: Vec<Song>) -> Vec<Song> {
    let mut out: Vec<Song> = Vec::new();
    for s in songs.into_iter().chain(videos) {
        let key = s.key();
        let again = out.iter().any(|o| {
            o.id == s.id || (o.key() == key && (s.official || o.official || s.secs == 0 || o.secs == 0 || s.secs.abs_diff(o.secs) <= if s.video == o.video { 2 } else { 7 }))
        });
        if !again {
            out.push(s);
        }
    }
    out
}

/// The video id of a YouTube or YouTube Music link, or of `youtube:video:ID`.
pub fn video_id(input: &str) -> Option<String> {
    let s = input.trim();
    let ok = |id: &str| (id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then(|| id.to_string());
    let take = |rest: &str| ok(&rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect::<String>());
    if let Some(id) = s.strip_prefix("youtube:video:") {
        return ok(id);
    }
    let rest = s.strip_prefix("https://").or(s.strip_prefix("http://")).unwrap_or(s);
    let (host, path) = rest.split_once('/')?;
    let host = host.trim_start_matches("www.").trim_start_matches("m.").trim_start_matches("music.");
    match host {
        "youtu.be" => take(path),
        "youtube.com" => {
            if let Some(p) = path.strip_prefix("shorts/").or(path.strip_prefix("live/")).or(path.strip_prefix("embed/")) {
                return take(p);
            }
            let query = path.strip_prefix("watch?")?;
            query.split('&').find_map(|kv| kv.strip_prefix("v=")).and_then(take)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// The requests.

pub struct YtMusic {
    http: reqwest::Client,
    version: Mutex<String>,
}

impl YtMusic {
    pub fn new() -> YtMusic {
        let http = reqwest::Client::builder().user_agent(USER_AGENT).timeout(std::time::Duration::from_secs(20)).build().unwrap();
        YtMusic { http, version: Mutex::new(CLIENT_VERSION.to_string()) }
    }

    async fn post_once(&self, endpoint: &str, body: &Value) -> Result<Value> {
        let version = self.version.lock().unwrap().clone();
        let mut body = body.clone();
        // English, so "plays" and "views" read the same everywhere; the titles do not change.
        body["context"] = json!({"client": {"clientName": "WEB_REMIX", "clientVersion": version, "hl": "en"}});
        let resp = self.http.post(format!("{SITE}/youtubei/v1/{endpoint}?prettyPrint=false")).header("Content-Type", "application/json").header("Origin", SITE).body(body.to_string()).send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(anyhow!("YouTube Music returned HTTP {}", status.as_u16()));
        }
        Ok(serde_json::from_str(&text)?)
    }

    /// The web player's current version, from its page.
    async fn refresh_version(&self) -> Result<()> {
        let html = self.http.get(SITE).send().await?.text().await?;
        let re = regex::Regex::new(r#""INNERTUBE_CLIENT_VERSION":"([0-9.]+)""#).unwrap();
        let v = re.captures(&html).map(|c| c[1].to_string()).ok_or_else(|| anyhow!("YouTube Music changed its web player"))?;
        *self.version.lock().unwrap() = v;
        Ok(())
    }

    /// One request. A refused request is sent once more as the current web player.
    async fn post(&self, endpoint: &str, body: Value) -> Result<Value> {
        match self.post_once(endpoint, &body).await {
            Ok(v) => Ok(v),
            Err(e) => {
                let before = self.version.lock().unwrap().clone();
                if self.refresh_version().await.is_err() || *self.version.lock().unwrap() == before {
                    return Err(e);
                }
                self.post_once(endpoint, &body).await
            }
        }
    }

    /// Songs and videos for `q`. One of the two lists may fail; both failing is an error.
    pub async fn search(&self, q: &str) -> Result<Vec<Song>> {
        let (songs, videos) = tokio::join!(self.post("search", json!({"query": q, "params": SONGS})), self.post("search", json!({"query": q, "params": VIDEOS})));
        if let (Err(e), Err(_)) = (&songs, &videos) {
            return Err(anyhow!("{e}"));
        }
        let list = |r: Result<Value>| r.map(|v| search_songs(&v)).unwrap_or_default();
        Ok(merge(list(songs), list(videos)))
    }

    /// Official YouTube Music label songs only (`MUSIC_VIDEO_TYPE_ATV`, never user uploads or music videos).
    pub async fn search_official_songs(&self, q: &str) -> Result<Vec<Song>> {
        let v = self.post("search", json!({"query": q, "params": SONGS})).await?;
        Ok(search_songs(&v).into_iter().filter(|s| !s.video).collect())
    }

    /// The page of an artist or of a channel. YouTube Music shows at most 10 videos of a
    /// channel here; all its uploads are asked from yt-dlp (`explore.rs`).
    pub async fn channel(&self, id: &str) -> Result<Channel> {
        let v = self.post("browse", json!({"browseId": id})).await?;
        channel_page(&v, id).ok_or_else(|| anyhow!("not_found"))
    }

    pub async fn album(&self, id: &str) -> Result<Album> {
        let v = self.post("browse", json!({"browseId": id})).await?;
        album_page(&v, id).ok_or_else(|| anyhow!("not_found"))
    }

    /// What a video is: title, artist, album, length and picture.
    pub async fn video(&self, id: &str) -> Result<Song> {
        let v = self.post("next", json!({"videoId": id, "isAudioOnly": true, "enablePersistentPlaylistPanel": true})).await?;
        next_song(&v, id).ok_or_else(|| anyhow!("YouTube Music does not have the video {id}"))
    }
}

/// A YouTube link as a collection of one track. The track keeps the video id, so the download
/// takes that exact video.
pub async fn collection(input: &str) -> Result<Collection> {
    // An album of YouTube Music: each song is downloaded from its own video.
    if let Some(id) = album_id(input) {
        let a = YtMusic::new().album(&id).await.map_err(|_| anyhow!("YouTube Music does not have this album"))?;
        let tracks = a.tracks.iter().map(|s| Track { id: s.id.clone(), artist: s.artist.clone(), title: s.title.clone(), album: a.title.clone(), duration: s.secs, yt: s.id.clone() }).collect();
        return Ok(Collection { kind: "album".into(), name: a.title, artist: a.artist, cover: a.image, tracks });
    }
    let id = video_id(input).ok_or_else(|| anyhow!("cannot read a YouTube video id from {input:?}"))?;
    let s = YtMusic::new().video(&id).await?;
    let track = Track { id: s.id.clone(), artist: s.artist.clone(), title: s.title.clone(), album: s.album.clone(), duration: s.secs, yt: s.id.clone() };
    Ok(Collection { kind: "track".into(), name: s.title, artist: s.artist, cover: s.image, tracks: vec![track] })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/ytmusic").join(name);
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn the_page_of_an_artist() {
        let ch = channel_page(&fixture("browse_artist.json"), "UC0000000000000000000009").unwrap();
        assert!(ch.artist && !ch.name.is_empty() && !ch.image.is_empty());
        assert_eq!(ch.subs, "30");
        assert_eq!(ch.songs.len(), 5);
        assert!(ch.songs.iter().all(|s| s.id.len() == 11 && !s.title.is_empty() && !s.video && s.owner.starts_with("UC")));
        let names: Vec<&str> = ch.shelves.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(names, ["Albums", "Singles & EPs"]);
        assert!(ch.shelves.iter().all(|(_, l)| !l.is_empty() && l.iter().all(|r| r.id.starts_with("MPREb_") && !r.title.is_empty() && !r.image.is_empty())));
        assert_eq!(ch.shelves[1].1[0].sub, "Single • 2025");
        // Its videos are uploads of another channel: they keep that channel as their page.
        assert!(!ch.videos.is_empty() && ch.videos.iter().all(|v| v.video && v.owner.starts_with("UC") && v.owner != ch.id));
    }

    #[test]
    fn the_page_of_a_channel_of_uploads() {
        let ch = channel_page(&fixture("browse_channel.json"), "UC0000000000000000000009").unwrap();
        assert!(!ch.artist && ch.songs.is_empty() && ch.shelves.is_empty());
        assert_eq!(ch.videos.len(), 3);
        assert!(ch.videos.iter().all(|v| v.video && !v.official && v.id.len() == 11 && v.plays > 0));
        assert!(channel_page(&json!({"contents": {}}), "UC1").is_none(), "a page with no header is not a channel");
    }

    #[test]
    fn the_page_of_an_album() {
        let a = album_page(&fixture("browse_album.json"), "MPREb_fake00001").unwrap();
        assert!(!a.title.is_empty() && !a.artist.is_empty() && !a.image.is_empty() && a.owner.starts_with("UC"));
        assert_eq!(a.sub, "Single • 2014 • 4 songs • 24 minutes");
        assert_eq!(a.tracks.len(), 4);
        assert_eq!((a.tracks[0].secs, a.tracks[0].plays), (338, 137_000));
        assert!(a.tracks.iter().all(|t| t.id.len() == 11 && !t.video && t.album == a.title && !t.artist.is_empty() && !t.image.is_empty()));
        assert!(album_page(&json!({}), "MPREb_x").is_none());
    }

    #[test]
    fn links_of_pages() {
        assert_eq!(album_id("youtube:album:MPREb_qq64tK2RH4y").as_deref(), Some("MPREb_qq64tK2RH4y"));
        assert_eq!(album_id("https://music.youtube.com/browse/MPREb_qq64tK2RH4y?si=x").as_deref(), Some("MPREb_qq64tK2RH4y"));
        assert_eq!(album_id("https://music.youtube.com/watch?v=lXc8EHmFXOM"), None);
        assert_eq!(channel_id("youtube:channel:UCv2BMKyKtPl4cnpxu0Uq8PA").as_deref(), Some("UCv2BMKyKtPl4cnpxu0Uq8PA"));
        assert_eq!(channel_id("https://www.youtube.com/channel/UCv2BMKyKtPl4cnpxu0Uq8PA/videos").as_deref(), Some("UCv2BMKyKtPl4cnpxu0Uq8PA"));
        assert_eq!(channel_id("youtube:channel:short"), None);
        assert_eq!(video_id("https://music.youtube.com/browse/MPREb_qq64tK2RH4y"), None);
    }

    #[test]
    fn small_helpers() {
        assert_eq!(clock("4:30"), Some(270));
        assert_eq!(clock("1:24:57"), Some(5097));
        assert_eq!(clock("2017"), None);
        assert_eq!(clock("5.3M views"), None);
        assert_eq!(count("116M plays"), 116_000_000);
        assert_eq!(count("5.3M views"), 5_300_000);
        assert_eq!(count("8.3K plays"), 8_300);
        assert_eq!(count("275 plays"), 275);
        assert_eq!(without_noise("BICEP | GLUE (Official Video)"), "BICEP | GLUE");
        assert_eq!(without_noise("Opal (Four Tet Remix) [Official Audio]"), "Opal (Four Tet Remix)");
        assert_eq!(without_noise("(Official Video)"), "(Official Video)", "a title of only noise stays");
        let small = json!([{"url": "https://yt3.googleusercontent.com/abc=w60-h60-l90-rj"}, {"url": "https://yt3.googleusercontent.com/abc=w120-h120-l90-rj"}]);
        assert_eq!(image(&small, 300), "https://yt3.googleusercontent.com/abc=w300-h300-l90-rj");
        assert_eq!(image(&json!([{"url": "https://i.ytimg.com/vi/x/hqdefault.jpg?a=w1"}]), 300), "https://i.ytimg.com/vi/x/hqdefault.jpg?a=w1");
    }

    #[test]
    fn names_of_a_video() {
        assert_eq!(video_names("BICEP | GLUE (Official Video)", "Bicep"), ("BICEP".into(), "GLUE".into()));
        assert_eq!(video_names("Peggy Gou - It Goes Like (Night Bus Bootleg)", "Uploader 1"), ("Peggy Gou".into(), "It Goes Like (Night Bus Bootleg)".into()));
        assert_eq!(video_names("Sundial", "Bicep - Topic"), ("Bicep".into(), "Sundial".into()));
        // "A | B" where A is not the channel is one title.
        assert_eq!(video_names("RA Live: Bicep at Printworks 2018 | Uploader 1", "Uploader 1"), ("Uploader 1".into(), "RA Live: Bicep at Printworks 2018 | Uploader 1".into()));
    }

    #[test]
    fn links() {
        assert_eq!(video_id("https://music.youtube.com/watch?v=lXc8EHmFXOM&si=abc").as_deref(), Some("lXc8EHmFXOM"));
        assert_eq!(video_id("https://www.youtube.com/watch?list=PL1&v=lXc8EHmFXOM").as_deref(), Some("lXc8EHmFXOM"));
        assert_eq!(video_id("youtu.be/lXc8EHmFXOM?t=3").as_deref(), Some("lXc8EHmFXOM"));
        assert_eq!(video_id("youtube:video:-h6PCkfTBcc").as_deref(), Some("-h6PCkfTBcc"));
        assert_eq!(video_id("https://www.youtube.com/shorts/lXc8EHmFXOM").as_deref(), Some("lXc8EHmFXOM"));
        assert_eq!(video_id("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"), None);
        assert_eq!(video_id("https://www.youtube.com/playlist?list=PL1"), None);
        assert_eq!(video_id("https://www.youtube.com/watch?v=short"), None);
        assert_eq!(video_id("glue"), None);
    }

    #[test]
    fn songs_and_videos() {
        let songs = search_songs(&fixture("songs.json"));
        assert_eq!(songs.len(), 20);
        let glue = &songs[0];
        assert_eq!((glue.title.as_str(), glue.artist.as_str(), glue.album.as_str(), glue.secs, glue.plays), ("Glue", "Bicep", "Bicep", 270, 116_000_000));
        assert_eq!(glue.id, "lXc8EHmFXOM");
        assert!(glue.image.ends_with("=w300-h300-l90-rj") && !glue.video);
        assert!(songs.iter().any(|s| s.title == "Opal (Four Tet Remix)" && s.secs == 495));

        let videos = search_songs(&fixture("videos.json"));
        assert!(videos.len() >= 15 && videos.iter().all(|v| v.video && !v.id.is_empty()));
        let clip = videos.iter().find(|v| v.title == "GLUE").expect("the music video of Glue");
        assert!(clip.official && clip.artist == "BICEP" && clip.by.is_empty() && clip.secs == 285);
        let set = videos.iter().find(|v| v.title.starts_with("RA Live")).expect("a set");
        assert_eq!((set.artist.as_str(), set.by.as_str(), set.secs, set.plays), ("Uploader 1", "", 5097, 5_300_000));
        let edit = videos.iter().find(|v| v.title.contains("(SF EDIT)")).expect("an upload named Artist - Title");
        assert_eq!((edit.artist.as_str(), edit.by.starts_with("Uploader")), ("Bicep", true));

        // The music video of Glue is the song again; the edit and the set are not.
        let all = merge(songs.clone(), videos.clone());
        assert!(!all.iter().any(|s| s.title == "GLUE"), "the song is there already");
        assert!(all.iter().any(|s| s.title.contains("(SF EDIT)")) && all.iter().any(|s| s.title.starts_with("RA Live")));
        assert_eq!(all.iter().filter(|s| !s.video).count(), songs.len());
    }

    #[test]
    fn merge_rules() {
        let song = |t: &str, secs| Song { id: format!("s{t}{secs}"), title: t.into(), artist: "Bicep".into(), secs, ..Default::default() };
        let video = |t: &str, secs, official| Song { id: format!("v{t}{secs}"), title: t.into(), artist: "BICEP".into(), secs, video: true, official, ..Default::default() };
        let out = merge(vec![song("Glue", 270), song("Glue", 271), song("Opal", 272)], vec![video("Glue", 285, true), video("Glue", 274, false), video("Glue", 480, false), video("Opal (Four Tet Remix)", 495, false)]);
        let names: Vec<(&str, u32)> = out.iter().map(|s| (s.title.as_str(), s.secs)).collect();
        assert_eq!(names, vec![("Glue", 270), ("Opal", 272), ("Glue", 480), ("Opal (Four Tet Remix)", 495)]);
    }

    #[test]
    fn one_video() {
        let s = next_song(&fixture("next_song.json"), "lXc8EHmFXOM").unwrap();
        assert_eq!((s.title.as_str(), s.artist.as_str(), s.album.as_str(), s.secs, s.video), ("Glue", "Bicep", "Bicep", 270, false));
        assert!(s.image.ends_with("=w640-h640-l90-rj"));
        let v = next_song(&fixture("next_video.json"), "upload00001").unwrap();
        assert_eq!((v.artist.as_str(), v.by.as_str(), v.secs, v.video), ("Bicep", "Uploader 1", 241, true));
        assert!(v.title.ends_with("(SF EDIT)") && v.album.is_empty());
    }

    #[test]
    fn owner_from_menu_and_album_id() {
        let item = json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": {"videoId": "abc12345678"},
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Track One", "navigationEndpoint": {"watchEndpoint": {"videoId": "abc12345678", "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"musicVideoType": "MUSIC_VIDEO_TYPE_ATV"}}}}}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                        {"text": "Artist Name"},
                        {"text": " • "},
                        {"text": "Album Name", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_test12345", "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ALBUM"}}}}},
                        {"text": " • "},
                        {"text": "3:10"}
                    ]}}}
                ],
                "menu": {"menuRenderer": {"items": [
                    {"menuNavigationItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "UC0000000000000000000042", "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ARTIST"}}}}}}
                ]}}
            }
        });
        let songs = search_songs(&item);
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].owner, "UC0000000000000000000042");
        assert_eq!(songs[0].owners, vec![("Artist Name".into(), "UC0000000000000000000042".into())]);
        assert_eq!(songs[0].album_id, "MPREb_test12345");
    }

    #[test]
    fn multiple_artists_keep_every_channel() {
        let artist_run = |name: &str, id: &str| json!({
            "text": name,
            "navigationEndpoint": {"browseEndpoint": {"browseId": id, "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ARTIST"}}}}
        });
        let item = json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": {"videoId": "xyz12345678"},
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Collab", "navigationEndpoint": {"watchEndpoint": {"videoId": "xyz12345678", "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"musicVideoType": "MUSIC_VIDEO_TYPE_ATV"}}}}}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                        artist_run("Artist One", "UC0000000000000000000001"),
                        {"text": ", "},
                        {"text": "Unlinked Artist"},
                        {"text": " & "},
                        artist_run("Artist Two", "UC0000000000000000000002"),
                        {"text": " • "},
                        {"text": "3:00"}
                    ]}}}
                ]
            }
        });
        let songs = search_songs(&item);
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].owner, "UC0000000000000000000001");
        assert_eq!(songs[0].owners, vec![
            ("Artist One".into(), "UC0000000000000000000001".into()),
            ("Artist Two".into(), "UC0000000000000000000002".into()),
        ]);
    }
}
