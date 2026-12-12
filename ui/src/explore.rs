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
    pub color: String,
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
}

/// The search filters, in order: all, songs, artists, albums, playlists, profiles.
pub const FILTERS: [&str; 6] = ["all", "tracks", "artists", "albums", "playlists", "users"];

/// The screen key of the start screen: Spotify's home page, then the genres.
pub const HOME: &str = "home";
pub const BROWSE: &str = "browse";

pub fn search_key(q: &str) -> String {
    format!("search:{}", q.trim())
}

/// `spotify:album:ID` → `https://open.spotify.com/album/ID`.
pub fn web_link(uri: &str) -> Option<String> {
    let mut p = uri.split(':');
    let (s, kind, id) = (p.next()?, p.next()?, p.next()?);
    (s == "spotify" && !id.is_empty()).then(|| format!("https://open.spotify.com/{kind}/{id}"))
}

/// `https://open.spotify.com/intl-es/album/ID?si=…` → `spotify:album:ID` (what Explore can open).
pub fn uri_of_link(link: &str) -> Option<String> {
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
    /// The player: the downloaded songs of the list a song was played from, and which one it
    /// is at. Empty: no player.
    pub queue: std::sync::Arc<Vec<Song>>,
    pub at: usize,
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
            queue: Default::default(),
            at: 0,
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

    /// Opens the tab, and asks for the start screen the first time.
    pub fn show(&mut self) {
        self.open = true;
        self.load(HOME);
        self.load(BROWSE);
        let cur = self.current().to_string();
        self.load(&cur);
    }

    pub fn hide(&mut self) {
        self.open = false;
    }

    /// Goes to a screen (a Spotify uri, HOME or `search:…`).
    pub fn go(&mut self, key: &str) {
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
        if let Some(uri) = uri_of_link(&q) {
            self.query = TextEdit::new("");
            self.open_item(&uri, "");
            return;
        }
        let key = search_key(&q);
        // A new search takes the place of the shown one, so BACK does not go through each.
        if self.current().starts_with("search:") {
            self.stack.pop();
        }
        self.filter = 0;
        self.pages.remove(&key);
        self.go(&key);
    }

    /// Opens an item: a track opens its album, with the track marked.
    pub fn open_item(&mut self, uri: &str, album: &str) {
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

    /// Asks the backend for a screen, unless it is there or on its way. A failed screen is asked again.
    pub fn load(&mut self, key: &str) {
        if matches!(self.pages.get(key), Some(Load::Ready(_)) | Some(Load::Loading)) {
            return;
        }
        if key.starts_with("spotify:user:") {
            self.pages.insert(key.into(), Load::Failed("profile".into()));
            return;
        }
        let req = if key == HOME {
            serde_json::json!({"op": "home"})
        } else if key == BROWSE {
            serde_json::json!({"op": "browse"})
        } else if let Some(q) = key.strip_prefix("search:") {
            serde_json::json!({"op": "search", "q": q})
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
}
