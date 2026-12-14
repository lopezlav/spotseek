//! Explore: Spotify's home page, genres, search, artists, albums and playlists, with no Spotify
//! account. The backend (`spotseek-backend --explore`) talks to Spotify; this keeps what it
//! answered, and where the window is (a stack of screens, so BACK works).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use rune::{AppHandle, TextEdit};
use serde::Deserialize;

use crate::State;

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ArtistLink {
    pub name: String,
    pub uri: String,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Item {
    /// track, album, artist, playlist, user, page.
    pub kind: String,
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub image: String,
    pub secs: u32,
    pub bpm: f32,
    pub key: String,
    pub plays: u64,
    pub year: u32,
    pub album: String,
    pub artist: String,
    /// Every artist or channel linked on this item (in order).
    pub artists: Vec<ArtistLink>,
    pub color: String,
    /// "youtube" for a result of YouTube Music (its uri is `youtube:video:ID`).
    pub source: String,
    /// YouTube: "video" (an upload), "clip" (the artist's own music video), or empty (a song).
    pub note: String,
    /// YouTube: who uploaded a video, when that is not the artist.
    pub by: String,
}

impl Item {
    pub fn youtube(&self) -> bool {
        self.source == "youtube"
    }

    /// Every navigable artist or channel on this item, excluding `current` (if non-empty) and deduplicated by URI.
    pub fn owner_links(&self, current: &str) -> Vec<ArtistLink> {
        let mut out: Vec<ArtistLink> = if !self.artists.is_empty() {
            self.artists.clone()
        } else if !self.artist.is_empty() {
            let name = if !self.by.is_empty() { self.by.clone() } else { self.subtitle.clone() };
            vec![ArtistLink { name, uri: self.artist.clone() }]
        } else {
            Vec::new()
        };
        let mut seen = HashSet::new();
        out.retain(|a| !a.uri.is_empty() && (current.is_empty() || a.uri != current) && seen.insert(a.uri.clone()));
        out
    }
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Section {
    pub key: String,
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Page {
    pub kind: String,
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub about: String,
    pub image: String,
    pub stats: Vec<String>,
    pub tracks: Vec<Item>,
    pub sections: Vec<Section>,
}

/// A downloaded song in the player: the file, and what Spotify says about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub path: String,
    pub title: String,
    pub artist: String,
    /// An image URL (the cover).
    pub image: String,
    pub secs: u32,
    /// The album (its uri), so the player can open it.
    pub album: String,
    /// The artist or channel (its uri), so the player can open it.
    pub artist_uri: String,
    /// Every artist or channel on the song, so the player can pick one when there are several.
    pub artists: Vec<ArtistLink>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Load {
    Loading,
    Ready(Page),
    Failed(String),
}

/// What a request waits for.
enum Want {
    Page(String),
    Image(String),
    /// Does yt-dlp run (YouTube downloads need it).
    YtCheck,
}

/// The search filters, in order: all, songs, artists, albums, playlists, profiles, only YouTube Music.
pub const FILTERS: [&str; 7] = ["all", "tracks", "artists", "albums", "playlists", "users", "youtube"];
/// The index of the YouTube filter in [`FILTERS`].
pub const YOUTUBE: usize = 6;

/// The screen key of the start screen: Spotify's home page, then the genres.
pub const HOME: &str = "home";
pub const BROWSE: &str = "browse";

pub fn search_key(q: &str) -> String {
    format!("search:{}", q.trim())
}

/// The key of the YouTube Music results of a search, in the pages.
pub fn yt_key(q: &str) -> String {
    format!("yt:{}", q.trim())
}

/// `spotify:album:ID` → `https://open.spotify.com/album/ID`; `youtube:video:ID` → its YouTube Music page.
pub fn web_link(uri: &str) -> Option<String> {
    let mut p = uri.split(':');
    let (s, kind, id) = (p.next()?, p.next()?, p.next()?);
    match s {
        "spotify" if !id.is_empty() => Some(format!("https://open.spotify.com/{kind}/{id}")),
        "youtube" if kind == "video" => youtube_id(uri).map(|id| format!("https://music.youtube.com/watch?v={id}")),
        "youtube" if kind == "channel" && id.starts_with("UC") => Some(format!("https://music.youtube.com/channel/{id}")),
        "youtube" if kind == "album" && id.starts_with("MPREb_") => Some(format!("https://music.youtube.com/browse/{id}")),
        _ => None,
    }
}

/// The video id of a YouTube or YouTube Music link, or of `youtube:video:ID` (the same rule as
/// the backend's, which downloads that video).
pub fn youtube_id(input: &str) -> Option<String> {
    let s = input.trim();
    let ok = |id: &str| (id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then(|| id.to_string());
    let take = |rest: &str| ok(&rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect::<String>());
    if let Some(id) = s.strip_prefix("youtube:video:") {
        return ok(id);
    }
    if s.contains(char::is_whitespace) {
        return None;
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

/// The title without "(feat. X)" or "(with X)": Spotify names those people as artists, YouTube
/// Music in the title.
fn without_feat(title: &str) -> String {
    let mut out = String::new();
    let mut rest = title;
    while let Some(i) = rest.find(['(', '[']) {
        let close = if rest[i..].starts_with('(') { ')' } else { ']' };
        let Some(j) = rest[i..].find(close) else { break };
        let inner = rest[i + 1..i + j].trim_start().to_lowercase();
        if ["feat", "ft.", "ft ", "with "].iter().any(|p| inner.starts_with(p)) {
            out.push_str(rest[..i].trim_end());
        } else {
            out.push_str(&rest[..i + j + 1]);
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// Two results with the same key are the same song: the first artist and the whole title
/// ("Opal (Four Tet Remix)" is not "Opal").
fn same_key(artist: &str, title: &str) -> String {
    crate::history::full_key(artist, &without_feat(title))
}

/// The YouTube Music results that the Spotify results do not have already: another song, or
/// the same names with another length (an extended version, an edit). The artist's own music
/// video of a Spotify song is that song, whatever its length.
pub fn more_on_youtube(spotify: &[&Item], youtube: &[Item]) -> Vec<Item> {
    let have: Vec<(String, u32)> = spotify.iter().filter(|t| t.kind == "track").map(|t| (same_key(&t.subtitle, &t.title), t.secs)).collect();
    youtube
        .iter()
        .filter(|y| {
            let key = same_key(&y.subtitle, &y.title);
            !have.iter().any(|(k, secs)| *k == key && (y.note == "clip" || y.secs == 0 || *secs == 0 || y.secs.abs_diff(*secs) <= 7))
        })
        .cloned()
        .collect()
}

/// `https://open.spotify.com/intl-es/album/ID?si=…` → `spotify:album:ID` (what Explore can open).
pub fn uri_of_link(link: &str) -> Option<String> {
    // The uri itself ("spotify:album:ID"), as Spotify's "copy URI" gives it.
    let t = link.trim();
    let mut p = t.split(':');
    if let (Some("spotify"), Some(kind), Some(id), None) = (p.next(), p.next(), p.next(), p.next())
        && ["playlist", "album", "artist", "track", "user"].contains(&kind)
        && !id.is_empty()
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
    {
        return Some(t.to_string());
    }
    // An artist, a channel or an album of YouTube Music.
    let id_after = |tag: &str| t.split_once(tag).map(|(_, rest)| rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect::<String>());
    if let Some(id) = id_after("youtube.com/channel/").filter(|id| id.starts_with("UC") && id.len() == 24) {
        return Some(format!("youtube:channel:{id}"));
    }
    if let Some(id) = id_after("music.youtube.com/browse/").filter(|id| id.starts_with("MPREb_")) {
        return Some(format!("youtube:album:{id}"));
    }
    if t.contains("youtube.com/") || t.contains("youtu.be/") {
        return None;
    }
    for kind in ["playlist", "album", "artist", "track", "user"] {
        let tag = format!("/{kind}/");
        if let Some(i) = link.find(&tag) {
            let id: String = link[i + tag.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.' || *c == '-').collect();
            if !id.is_empty() {
                return Some(format!("spotify:{kind}:{id}"));
            }
        }
    }
    None
}

/// The text is a Spotify link (also one that Explore cannot open: a podcast, an episode).
pub fn spotify_link(text: &str) -> bool {
    let t = text.trim();
    !t.contains(char::is_whitespace) && (t.contains("open.spotify.com/") || t.contains("spotify.link/") || t.starts_with("spotify:"))
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
}

pub struct Explore {
    /// The Explore tab is shown (else the paste screen).
    pub open: bool,
    /// The screens, the shown one last: HOME, `search:…`, or a Spotify uri.
    pub stack: Vec<String>,
    pub query: TextEdit,
    /// The index in [`FILTERS`].
    pub filter: usize,
    pub pages: HashMap<String, Load>,
    /// Sections shown in full ("{screen}#{section}"); the others show one row.
    pub expanded: HashSet<String>,
    /// A track to point at when its album opens (its uri).
    pub highlight: String,
    /// Open picker when an item has multiple artists or channels: `(item title, choices)`.
    pub pick_artists: Option<(String, Vec<ArtistLink>)>,
    /// The player: the downloaded songs of the list a song was played from, and which one it
    /// is at. Empty: no player.
    pub queue: std::sync::Arc<Vec<Song>>,
    pub at: usize,
    /// The user's check: a search also asks YouTube Music (the setting).
    pub yt_on: bool,
    /// YouTube downloads need yt-dlp: None until the backend said if it runs, then Ok or why not.
    pub yt_tool: Option<Result<(), String>>,
    yt_asked: bool,
    /// The song played a moment ago, and how far: to see that it ended (and go to the next).
    heard: (bool, f64),
    handle: Option<AppHandle<State>>,
    lang: &'static str,
    proc: Mutex<Option<Proc>>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, Want>>,
    /// Image URL → local file ("" while it loads, "-" when it failed).
    images: Mutex<HashMap<String, String>>,
}

impl Explore {
    pub fn new(handle: Option<AppHandle<State>>, es: bool) -> Explore {
        Explore {
            open: false,
            stack: vec![HOME.into()],
            query: TextEdit::new(""),
            filter: 0,
            pages: HashMap::new(),
            expanded: HashSet::new(),
            highlight: String::new(),
            pick_artists: None,
            queue: Default::default(),
            at: 0,
            yt_on: false,
            yt_tool: None,
            yt_asked: false,
            heard: (false, 0.0),
            handle,
            lang: if es { "es" } else { "en" },
            proc: Mutex::new(None),
            next: AtomicU64::new(1),
            waiting: Mutex::new(HashMap::new()),
            images: Mutex::new(HashMap::new()),
        }
    }

    /// The song in the player.
    pub fn song(&self) -> Option<&Song> {
        self.queue.get(self.at)
    }

    /// Puts a list in the player at one song. False when that song is in it already.
    pub fn cue(&mut self, queue: std::sync::Arc<Vec<Song>>, at: usize) -> bool {
        let Some(new) = queue.get(at) else { return false };
        let same = self.song().is_some_and(|s| s.path == new.path);
        self.queue = queue;
        self.at = at;
        self.heard = (false, 0.0);
        !same
    }

    /// The next (1) or the previous (-1) song of the list, if there is one.
    pub fn step(&mut self, by: isize) -> Option<&Song> {
        let to = self.at as isize + by;
        if to < 0 || to as usize >= self.queue.len() {
            return None;
        }
        self.at = to as usize;
        self.heard = (false, 0.0);
        self.song()
    }

    /// A file was deleted: it leaves the player's list. When it was the song in the player,
    /// the player closes.
    pub fn forget_file(&mut self, path: &str) {
        let Some(k) = self.queue.iter().position(|s| s.path == path) else { return };
        if k == self.at {
            return self.close_player();
        }
        let mut q: Vec<Song> = self.queue.iter().cloned().collect();
        q.remove(k);
        if k < self.at {
            self.at -= 1;
        }
        self.queue = std::sync::Arc::new(q);
    }

    pub fn close_player(&mut self) {
        self.queue = Default::default();
        self.at = 0;
        self.heard = (false, 0.0);
    }

    /// Call with the player's state on each tick. True when the song has just ended: the sound
    /// stops at 0:00 by itself, after it played (a pause keeps its place).
    pub fn ended(&mut self, path: &str, playing: bool, waiting: bool, pos: f64) -> bool {
        let Some(song) = self.song() else { return false };
        if song.path != path {
            self.heard = (false, 0.0);
            return false;
        }
        if playing || waiting {
            self.heard = (true, pos);
            return false;
        }
        let ended = self.heard.0 && self.heard.1 > 1.0 && pos == 0.0;
        self.heard = (false, 0.0);
        ended
    }

    pub fn current(&self) -> &str {
        self.stack.last().map(String::as_str).unwrap_or(HOME)
    }

    pub fn page(&self, key: &str) -> Option<&Load> {
        self.pages.get(key)
    }

    /// YouTube can be used: yt-dlp runs, or the backend did not say yet.
    pub fn yt_usable(&self) -> bool {
        !matches!(self.yt_tool, Some(Err(_)))
    }

    /// The YouTube Music results of a search screen, when the check is on and YouTube can be used.
    pub fn youtube(&self, search: &str) -> Option<&Load> {
        let q = search.strip_prefix("search:")?;
        if !self.yt_on || !self.yt_usable() {
            return None;
        }
        self.pages.get(&yt_key(q))
    }

    /// The check: on asks YouTube Music for the shown search; off leaves the YouTube filter.
    pub fn set_youtube(&mut self, on: bool) {
        self.yt_on = on;
        if !on && self.filter == YOUTUBE {
            self.filter = 0;
        }
        let cur = self.current().to_string();
        self.load(&cur);
    }

    /// Asks YouTube Music for `q`, when the check is on and it is not there or on its way.
    fn load_youtube(&mut self, q: &str) {
        let key = yt_key(q);
        if !self.yt_on || !self.yt_usable() || matches!(self.pages.get(&key), Some(Load::Ready(_)) | Some(Load::Loading)) {
            return;
        }
        self.pages.insert(key.clone(), Load::Loading);
        if !self.send(serde_json::json!({"op": "yt_search", "q": q}), Want::Page(key.clone())) {
            self.pages.insert(key, Load::Failed("no backend".into()));
        }
    }

    /// Opens the tab, and asks for the start screen the first time.
    pub fn show(&mut self) {
        self.open = true;
        if !self.yt_asked {
            self.yt_asked = self.send(serde_json::json!({"op": "yt_check"}), Want::YtCheck);
        }
        self.load(HOME);
        self.load(BROWSE);
        let cur = self.current().to_string();
        self.load(&cur);
    }

    pub fn hide(&mut self) {
        self.open = false;
        self.pick_artists = None;
    }

    /// Goes to a screen (a Spotify uri, HOME or `search:…`).
    pub fn go(&mut self, key: &str) {
        self.pick_artists = None;
        if key.is_empty() || self.current() == key {
            return;
        }
        self.stack.push(key.to_string());
        if self.stack.len() > 40 {
            self.stack.remove(0);
        }
        self.load(key);
    }

    pub fn back(&mut self) -> bool {
        self.pick_artists = None;
        if self.stack.len() > 1 {
            self.stack.pop();
            let cur = self.current().to_string();
            self.load(&cur);
            return true;
        }
        false
    }

    /// The start screen, with nothing on the stack.
    pub fn home(&mut self) {
        self.pick_artists = None;
        self.stack = vec![HOME.into()];
        self.load(HOME);
        self.load(BROWSE);
    }

    /// Searches the text of the field. A Spotify link opens its page instead.
    pub fn search(&mut self) {
        let q = self.query.text.trim().to_string();
        if q.is_empty() {
            return;
        }
        if self.open_link(&q) {
            self.query = TextEdit::new("");
            return;
        }
        let key = search_key(&q);
        // A new search takes the place of the shown one, so BACK does not go through each.
        if self.current().starts_with("search:") {
            self.stack.pop();
        }
        if self.filter != YOUTUBE {
            self.filter = 0;
        }
        self.pages.remove(&key);
        self.pages.remove(&yt_key(&q));
        self.go(&key);
    }

    /// A pasted or typed Spotify link opens its page: a playlist, an album, an artist, a song
    /// (its album) or a profile. A link of another kind opens a screen that says so. False: the
    /// text is not a Spotify link.
    pub fn open_link(&mut self, text: &str) -> bool {
        match uri_of_link(text) {
            Some(uri) => self.open_item(&uri, ""),
            None if spotify_link(text) => {
                self.highlight.clear();
                self.go(&format!("link:{}", text.trim()));
            }
            None => return false,
        }
        true
    }

    /// Opens an item: a track opens its album, with the track marked.
    pub fn open_item(&mut self, uri: &str, album: &str) {
        self.pick_artists = None;
        if uri.starts_with("spotify:track:") {
            // With no album (a pasted track link) the backend finds it: the screen key is the
            // track, and the screen is its album.
            self.highlight = uri.to_string();
            self.go(if album.is_empty() { uri } else { album });
        } else {
            self.highlight.clear();
            self.go(uri);
        }
    }

    /// Opens the artist or channel when there is one, or opens a picker when there are several.
    pub fn open_owners(&mut self, title: &str, mut owners: Vec<ArtistLink>) {
        let cur = self.current().to_string();
        let mut seen = HashSet::new();
        owners.retain(|a| !a.uri.is_empty() && a.uri != cur && seen.insert(a.uri.clone()));
        match owners.len() {
            0 => {}
            1 => {
                let uri = owners.remove(0).uri;
                self.open_item(&uri, "");
            }
            _ => {
                self.pick_artists = Some((title.to_string(), owners));
            }
        }
    }

    /// Asks the backend for a screen, unless it is there or on its way. A failed screen is asked again.
    pub fn load(&mut self, key: &str) {
        if let Some(q) = key.strip_prefix("search:") {
            self.load_youtube(q);
        }
        if matches!(self.pages.get(key), Some(Load::Ready(_)) | Some(Load::Loading)) {
            return;
        }
        if key.starts_with("spotify:user:") {
            self.pages.insert(key.into(), Load::Failed("profile".into()));
            return;
        }
        // A Spotify link that is not a playlist, an album, an artist or a song.
        if key.starts_with("link:") {
            self.pages.insert(key.into(), Load::Failed("link".into()));
            return;
        }
        let req = if key == HOME {
            serde_json::json!({"op": "home"})
        } else if key == BROWSE {
            serde_json::json!({"op": "browse"})
        } else if let Some(q) = key.strip_prefix("search:") {
            serde_json::json!({"op": "search", "q": q})
        } else if key.starts_with("youtube:") {
            // An artist, a channel or an album of YouTube Music.
            serde_json::json!({"op": "yt_open", "uri": key})
        } else {
            serde_json::json!({"op": "open", "uri": key})
        };
        self.pages.insert(key.into(), Load::Loading);
        if !self.send(req, Want::Page(key.into())) {
            self.pages.insert(key.into(), Load::Failed("no backend".into()));
        }
    }

    /// The local file of an image ("-" when it failed), or None while it loads (the first
    /// call asks for it). The view calls this, so it works on `&self`.
    pub fn image(&self, url: &str) -> Option<String> {
        if url.is_empty() {
            return None;
        }
        {
            let mut imgs = self.images.lock().unwrap();
            match imgs.get(url) {
                // "-": it failed; the caller shows its letter block.
                Some(p) if p.is_empty() => return None,
                Some(p) => return Some(p.clone()),
                None => {
                    imgs.insert(url.to_string(), String::new());
                }
            }
        }
        if !self.send(serde_json::json!({"op": "image", "url": url}), Want::Image(url.to_string())) {
            self.images.lock().unwrap().insert(url.to_string(), "-".into());
        }
        None
    }

    /// Sends one request line; starts the backend first if it does not run. False when
    /// there is no backend (tests and headless scenes).
    fn send(&self, mut req: serde_json::Value, want: Want) -> bool {
        let Some(handle) = &self.handle else { return false };
        let mut proc = self.proc.lock().unwrap();
        if proc.is_none() {
            *proc = start(handle.clone(), self.lang);
        }
        let Some(p) = proc.as_mut() else { return false };
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        req["id"] = id.into();
        self.waiting.lock().unwrap().insert(id, want);
        if writeln!(p.stdin, "{req}").and_then(|_| p.stdin.flush()).is_err() {
            self.waiting.lock().unwrap().remove(&id);
            let _ = p.child.kill();
            *proc = None;
            return false;
        }
        true
    }

    /// One answer line from the backend.
    pub fn got(&mut self, line: &str) {
        #[derive(Deserialize)]
        struct Answer {
            id: u64,
            page: Option<Page>,
            path: Option<String>,
            error: Option<String>,
            ok: Option<bool>,
        }
        let Ok(a) = serde_json::from_str::<Answer>(line) else { return };
        let Some(want) = self.waiting.lock().unwrap().remove(&a.id) else { return };
        match want {
            Want::Page(key) => {
                let load = match (a.page, a.error) {
                    (Some(p), _) => Load::Ready(p),
                    (None, e) => Load::Failed(e.unwrap_or_default()),
                };
                self.pages.insert(key, load);
            }
            Want::Image(url) => {
                self.images.lock().unwrap().insert(url, a.path.unwrap_or_else(|| "-".into()));
            }
            Want::YtCheck => {
                self.yt_tool = Some(if a.ok == Some(true) { Ok(()) } else { Err(a.error.unwrap_or_default()) });
                if !self.yt_usable() && self.filter == YOUTUBE {
                    self.filter = 0;
                }
            }
        }
    }

    /// The backend stopped: what it did not answer fails, and the next request starts it again.
    pub fn backend_ended(&mut self) {
        *self.proc.lock().unwrap() = None;
        let waiting: Vec<Want> = self.waiting.lock().unwrap().drain().map(|(_, w)| w).collect();
        for w in waiting {
            match w {
                Want::Page(key) => {
                    self.pages.insert(key, Load::Failed("the backend stopped".into()));
                }
                Want::Image(url) => {
                    self.images.lock().unwrap().remove(&url);
                }
                // Asked again the next time the tab opens.
                Want::YtCheck => self.yt_asked = false,
            }
        }
    }

    pub fn stop(&self) {
        if let Some(mut p) = self.proc.lock().unwrap().take() {
            let _ = p.child.kill();
            let _ = p.child.wait();
        }
    }
}

fn start(handle: AppHandle<State>, lang: &str) -> Option<Proc> {
    let mut cmd = Command::new(crate::backend::binary());
    cmd.arg("--explore").arg("--cache").arg(crate::settings::config_dir().join("explore")).arg("--lang").arg(lang);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            handle.update(move |s: &mut State, _| s.explore.got(&line));
        }
        handle.update(|s: &mut State, _| s.explore.backend_ended());
    });
    Some(Proc { child, stdin })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        assert_eq!(web_link("spotify:album:4m2880jivSbbyEGAKfITCa").as_deref(), Some("https://open.spotify.com/album/4m2880jivSbbyEGAKfITCa"));
        assert_eq!(web_link("nothing"), None);
        assert_eq!(uri_of_link("https://open.spotify.com/intl-es/artist/4tZwfgrHOc3mvqYlEYSvVi?si=x").as_deref(), Some("spotify:artist:4tZwfgrHOc3mvqYlEYSvVi"));
        assert_eq!(uri_of_link("daft punk"), None);
        assert_eq!(uri_of_link(" spotify:playlist:37i9dQZF1DX8tZsk68tuDw ").as_deref(), Some("spotify:playlist:37i9dQZF1DX8tZsk68tuDw"));
        assert_eq!(uri_of_link("spotify:show:2MAi0BvDc6GTFvKFPXnkCL"), None);
        assert_eq!(uri_of_link("https://music.youtube.com/channel/UCv2BMKyKtPl4cnpxu0Uq8PA?si=x").as_deref(), Some("youtube:channel:UCv2BMKyKtPl4cnpxu0Uq8PA"));
        assert_eq!(uri_of_link("https://www.youtube.com/channel/UCv2BMKyKtPl4cnpxu0Uq8PA/videos").as_deref(), Some("youtube:channel:UCv2BMKyKtPl4cnpxu0Uq8PA"));
        assert_eq!(uri_of_link("https://music.youtube.com/browse/MPREb_qq64tK2RH4y").as_deref(), Some("youtube:album:MPREb_qq64tK2RH4y"));
        assert_eq!(uri_of_link("https://www.youtube.com/watch?v=lXc8EHmFXOM"), None);
        assert_eq!(web_link("youtube:channel:UCv2BMKyKtPl4cnpxu0Uq8PA").as_deref(), Some("https://music.youtube.com/channel/UCv2BMKyKtPl4cnpxu0Uq8PA"));
        assert_eq!(web_link("youtube:album:MPREb_qq64tK2RH4y").as_deref(), Some("https://music.youtube.com/browse/MPREb_qq64tK2RH4y"));
        // A podcast link is a Spotify link that Explore cannot open: not a text to search.
        assert!(spotify_link("https://open.spotify.com/show/2MAi0BvDc6GTFvKFPXnkCL?si=x"));
        assert!(!spotify_link("daft punk spotify:"));
        let mut e = Explore::new(None, false);
        assert!(e.open_link("https://open.spotify.com/episode/abc"));
        assert_eq!(e.page(e.current()).map(|l| matches!(l, Load::Failed(x) if x == "link")), Some(true));
        assert!(e.open_link("https://open.spotify.com/user/someone"));
        assert_eq!(e.page(e.current()).map(|l| matches!(l, Load::Failed(x) if x == "profile")), Some(true));
        assert!(!e.open_link("daft punk"));
        assert_eq!(web_link("youtube:video:lXc8EHmFXOM").as_deref(), Some("https://music.youtube.com/watch?v=lXc8EHmFXOM"));
        assert_eq!(youtube_id("https://music.youtube.com/watch?v=lXc8EHmFXOM&si=abc").as_deref(), Some("lXc8EHmFXOM"));
        assert_eq!(youtube_id("https://www.youtube.com/watch?list=PL1&v=-h6PCkfTBcc").as_deref(), Some("-h6PCkfTBcc"));
        assert_eq!(youtube_id("youtu.be/lXc8EHmFXOM?t=3").as_deref(), Some("lXc8EHmFXOM"));
        assert_eq!(youtube_id("https://www.youtube.com/playlist?list=PL1"), None);
        assert_eq!(youtube_id("bicep glue youtube.com/watch?v=lXc8EHmFXOM"), None);
        assert_eq!(youtube_id("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"), None);
    }

    #[test]
    fn youtube_results_that_spotify_has_are_hidden() {
        let sp = |title: &str, artists: &str, secs| Item { kind: "track".into(), title: title.into(), subtitle: artists.into(), secs, ..Default::default() };
        let yt = |title: &str, artist: &str, secs, note: &str| Item { kind: "track".into(), title: title.into(), subtitle: artist.into(), secs, note: note.into(), source: "youtube".into(), ..Default::default() };
        let spotify = [sp("Glue", "BICEP", 269), sp("Opal", "BICEP", 272), sp("X", "BICEP, Clara La San", 334), sp("Glue - Mixed", "BICEP", 241), Item { kind: "artist".into(), title: "Glue".into(), ..Default::default() }];
        let spotify: Vec<&Item> = spotify.iter().collect();
        let youtube = [
            yt("Glue", "Bicep", 270, ""),                    // the same song
            yt("GLUE", "BICEP", 285, "clip"),                // its music video, with an intro
            yt("Glue", "Bicep", 480, "video"),               // an extended upload: another length
            yt("Opal (Four Tet Remix)", "Bicep", 495, ""),   // a remix is another song
            yt("X (feat. Clara La San)", "Bicep", 334, ""),  // the same song, named as YouTube does
            yt("Glue (Mixed)", "BICEP", 240, ""),            // the same version, other punctuation
            yt("Glue", "Bakemono", 189, ""),                 // another artist
        ];
        let left = more_on_youtube(&spotify, &youtube);
        let left: Vec<(&str, &str, u32)> = left.iter().map(|i| (i.title.as_str(), i.subtitle.as_str(), i.secs)).collect();
        assert_eq!(left, vec![("Glue", "Bicep", 480), ("Opal (Four Tet Remix)", "Bicep", 495), ("Glue", "Bakemono", 189)]);
        assert_eq!(without_feat("X (feat. Clara La San) [Edit]"), "X [Edit]");
        assert_eq!(without_feat("Opal (Four Tet Remix)"), "Opal (Four Tet Remix)");
    }

    #[test]
    fn the_youtube_check() {
        let mut e = Explore::new(None, false);
        e.go("search:bicep");
        assert!(e.youtube("search:bicep").is_none(), "the check is off");
        e.set_youtube(true);
        assert!(matches!(e.youtube("search:bicep"), Some(Load::Failed(_))), "asked (no backend in a test)");
        e.waiting.lock().unwrap().insert(3, Want::Page(yt_key("bicep")));
        e.got(r#"{"id":3,"page":{"kind":"youtube","sections":[{"key":"youtube","items":[{"kind":"track","uri":"youtube:video:lXc8EHmFXOM","title":"Glue","source":"youtube"}]}]}}"#);
        let Some(Load::Ready(p)) = e.youtube("search:bicep") else { panic!() };
        assert!(p.sections[0].items[0].youtube());
        // yt-dlp is not there: YouTube is off, whatever the check says, and the filter goes back.
        e.filter = YOUTUBE;
        e.waiting.lock().unwrap().insert(4, Want::YtCheck);
        e.got(r#"{"id":4,"ok":false,"error":"yt-dlp is not installed"}"#);
        assert!(!e.yt_usable() && e.youtube("search:bicep").is_none() && e.filter == 0);
        e.waiting.lock().unwrap().insert(5, Want::YtCheck);
        e.got(r#"{"id":5,"ok":true,"version":"2026.08.19"}"#);
        assert!(e.yt_usable() && e.youtube("search:bicep").is_some());
        e.filter = YOUTUBE;
        e.set_youtube(false);
        assert!(e.youtube("search:bicep").is_none() && e.filter == 0);
    }

    #[test]
    fn the_stack() {
        let mut e = Explore::new(None, false);
        e.go("spotify:artist:a");
        e.open_item("spotify:track:t", "spotify:album:b");
        assert_eq!(e.current(), "spotify:album:b");
        assert_eq!(e.highlight, "spotify:track:t");
        // With no backend, a screen fails at once instead of loading for ever.
        assert!(matches!(e.page("spotify:album:b"), Some(Load::Failed(_))));
        e.query = TextEdit::new("bicep");
        e.search();
        e.query = TextEdit::new("bicep glue");
        e.search();
        assert_eq!(e.stack, vec![HOME.to_string(), "spotify:artist:a".into(), "spotify:album:b".into(), "search:bicep glue".into()]);
        assert!(e.back());
        assert_eq!(e.current(), "spotify:album:b");
        e.home();
        assert!(!e.back());
    }

    #[test]
    fn the_player_goes_to_the_next_song_at_the_end() {
        let mut e = Explore::new(None, false);
        let q = std::sync::Arc::new(vec![Song { path: "a.mp3".into(), ..Default::default() }, Song { path: "b.mp3".into(), ..Default::default() }]);
        assert!(e.cue(q.clone(), 0));
        assert!(!e.cue(q, 0), "the same song: only play or pause");
        assert!(!e.ended("a.mp3", true, false, 12.0));
        assert!(!e.ended("a.mp3", false, false, 12.0), "a pause is not the end");
        assert!(!e.ended("a.mp3", true, false, 200.0));
        assert!(e.ended("a.mp3", false, false, 0.0), "it stopped at 0:00 after it played");
        assert_eq!(e.step(1).map(|s| s.path.as_str()), Some("b.mp3"));
        assert!(e.step(1).is_none(), "the last song");
        assert!(!e.ended("other.mp3", false, false, 0.0), "another file plays");
        e.close_player();
        assert!(e.song().is_none());
    }

    #[test]
    fn answers() {
        let mut e = Explore::new(None, false);
        e.waiting.lock().unwrap().insert(7, Want::Page("home".into()));
        e.got(r#"{"id":7,"page":{"kind":"home","sections":[{"key":"home","title":"Trending songs","items":[{"kind":"track","uri":"spotify:track:x","title":"X"}]}]}}"#);
        let Some(Load::Ready(p)) = e.page("home") else { panic!() };
        assert_eq!(p.sections[0].items[0].title, "X");
        e.waiting.lock().unwrap().insert(8, Want::Page("spotify:album:z".into()));
        e.got(r#"{"id":8,"error":"Spotify returned HTTP 500"}"#);
        assert_eq!(e.page("spotify:album:z"), Some(&Load::Failed("Spotify returned HTTP 500".into())));
    }

    #[test]
    fn artist_picker_opens_only_for_multiple_owners() {
        let mut e = Explore::new(None, false);
        let a1 = ArtistLink { name: "Artist One".into(), uri: "youtube:channel:UC0000000000000000000001".into() };
        let a2 = ArtistLink { name: "Artist Two".into(), uri: "youtube:channel:UC0000000000000000000002".into() };
        // Two distinct channels: opens the picker instead of jumping straight to the first.
        e.open_owners("Collab", vec![a1.clone(), a2.clone(), a1.clone()]);
        assert_eq!(e.current(), HOME);
        assert_eq!(e.pick_artists.as_ref().map(|(t, list)| (t.as_str(), list.len())), Some(("Collab", 2)));
        // Picking one navigates and closes the picker.
        e.open_item(&a1.uri, "");
        assert_eq!(e.current(), a1.uri);
        assert!(e.pick_artists.is_none());
        // Already on a1's page: only a2 remains, so it navigates straight to a2 with no picker.
        e.open_owners("Collab", vec![a1.clone(), a2.clone()]);
        assert_eq!(e.current(), a2.uri);
        assert!(e.pick_artists.is_none());
    }
}
