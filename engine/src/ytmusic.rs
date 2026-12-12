//! YouTube Music with no account and no API key: the requests of its web player
//! (`music.youtube.com/youtubei/v1`). Explore's YouTube results come from here, and a YouTube
//! link becomes a collection of one track that is downloaded from that exact video.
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
            let album = by.get(1).filter(|g| by.len() >= 3 && clock(g).is_none()).cloned().unwrap_or_default();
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
            song_from(id, &first_str(it, "musicVideoType"), cols.first().map(|c| runs_text(c)).unwrap_or_default(), &by, &it["thumbnail"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"])
        })
        .collect()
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

    /// What a video is: title, artist, album, length and picture.
    pub async fn video(&self, id: &str) -> Result<Song> {
        let v = self.post("next", json!({"videoId": id, "isAudioOnly": true, "enablePersistentPlaylistPanel": true})).await?;
        next_song(&v, id).ok_or_else(|| anyhow!("YouTube Music does not have the video {id}"))
    }
}

/// A YouTube link as a collection of one track. The track keeps the video id, so the download
/// takes that exact video.
pub async fn collection(input: &str) -> Result<Collection> {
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
}
