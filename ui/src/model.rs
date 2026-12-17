//! App state and what the backend's events do to it. No drawing here.
//!
//! One link is one session. A session can need more than one backend run: the first run
//! downloads the tracks the user does not have yet, and asks about the others (tracks already in
//! the folder). Each "download again" answer queues the track for a follow-up run. Questions
//! that get no answer are skipped after a countdown that starts when nothing is downloading.

use std::sync::{Arc, Mutex};

use rune::{AppHandle, TextEdit};

use crate::account::{self, Account, Check};
use crate::backend::{self, Cand, Event, Run};
use crate::i18n::Lang;
use crate::gfx;
use crate::explore::Explore;
use crate::history::{self, History, Library, SavedTrack, Session};
use crate::media::Media;
use crate::notes::{self, Level, Note};
use crate::settings::{Settings, config_dir};
use crate::update::{self, Up};

/// Seconds the user has to answer "you already have these" once nothing else is downloading.
pub const ASK_SECS: f64 = 10.0;
/// The same when every track of the link is already there.
pub const ASK_ALL_SECS: f64 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TState {
    #[default]
    Pending,
    Searching,
    Downloading,
    Done,
    /// Not on Soulseek; the YouTube fallback may still find it.
    Failed,
    YtSearch,
    YtDownload,
    Missing,
    /// Already in the folder: waits for "download again" or "skip".
    Have,
    /// The user said "download again"; it goes in the next run.
    Queued,
    /// Already in the folder, and not downloaded again.
    Skipped,
}

impl TState {
    fn from(s: &str) -> Option<TState> {
        Some(match s {
            "searching" => TState::Searching,
            "downloading" => TState::Downloading,
            "done" => TState::Done,
            "failed" => TState::Failed,
            "yt_search" => TState::YtSearch,
            "yt_download" => TState::YtDownload,
            "missing" => TState::Missing,
            _ => return None,
        })
    }
}

/// State of a custom fallback URL pasted for a missing track (currently YouTube; extensible to
/// other sources like SoundCloud later).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum CustomLinkState {
    #[default]
    Empty,
    Invalid,
    Checking,
    Ready { url: String, title: String, duration: u32 },
    Downloading,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct Track {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub id: String,
    /// Seconds, from Spotify.
    pub duration: u32,
    pub state: TState,
    pub bytes: u64,
    pub total: u64,
    pub peer: String,
    pub youtube: bool,
    pub url: String,
    pub bitrate: u32,
    /// The mp3 in the output folder, after the run.
    pub path: String,
    /// The file the user already has (for `Have` and `Skipped`).
    pub have: String,
    /// Unix seconds: when its download started and ended.
    pub started: f64,
    pub finished: f64,
    /// Part of the backend run that is going on.
    pub in_run: bool,
    /// The Soulseek files found for it, best first.
    pub cands: Vec<Cand>,
    /// No more candidates will come.
    pub settled: bool,
    /// The candidate it downloads (or downloaded).
    pub cand: Option<u32>,
    /// The file that grows while it downloads (for the preview player), and its format.
    pub part: String,
    pub format: String,
    /// The person deleted its file.
    pub gone: bool,
    /// Custom YouTube URL input when the track was not found.
    pub link_edit: TextEdit,
    pub link_state: CustomLinkState,
    pub(crate) link_checked_raw: String,
    pub(crate) link_check_seq: u64,
}

impl Default for Track {
    fn default() -> Self {
        Track {
            artist: String::new(),
            title: String::new(),
            album: String::new(),
            id: String::new(),
            duration: 0,
            state: TState::Pending,
            bytes: 0,
            total: 0,
            peer: String::new(),
            youtube: false,
            url: String::new(),
            bitrate: 0,
            path: String::new(),
            have: String::new(),
            started: 0.0,
            finished: 0.0,
            in_run: false,
            cands: Vec::new(),
            settled: false,
            cand: None,
            part: String::new(),
            format: String::new(),
            gone: false,
            link_edit: TextEdit::new(""),
            link_state: CustomLinkState::Empty,
            link_checked_raw: String::new(),
            link_check_seq: 0,
        }
    }
}

impl Track {
    pub fn new(artist: &str, title: &str) -> Track {
        Track { artist: artist.into(), title: title.into(), ..Default::default() }
    }

    /// Manual mode: the files are there and the track waits for the user's pick.
    pub fn choosing(&self, manual: bool) -> bool {
        manual && self.in_run && self.state == TState::Searching && !self.cands.is_empty() && self.cand.is_none()
    }

    /// The preview can play its file while it downloads (the formats the player reads).
    pub fn previewable(&self) -> bool {
        !self.part.is_empty() && matches!(self.format.as_str(), "mp3" | "flac" | "wav" | "aif" | "aiff")
    }

    /// How far this track is, 0 to 1.
    pub fn progress(&self) -> f32 {
        match self.state {
            TState::Pending | TState::Queued => 0.0,
            TState::Searching => 0.04,
            TState::Downloading => 0.06 + 0.94 * if self.total > 0 { self.bytes as f32 / self.total as f32 } else { 0.0 },
            TState::Failed | TState::YtSearch => 0.2,
            TState::YtDownload => 0.55,
            TState::Done | TState::Missing | TState::Have | TState::Skipped => 1.0,
        }
    }

    fn saved(&self) -> SavedTrack {
        let size = if self.youtube || self.total == 0 { std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0) } else { self.total };
        SavedTrack {
            artist: self.artist.clone(),
            title: self.title.clone(),
            album: self.album.clone(),
            id: self.id.clone(),
            duration: self.duration,
            state: if self.state == TState::Done { "done" } else { "missing" }.into(),
            source: if self.youtube { "youtube" } else if self.state == TState::Done { "soulseek" } else { "" }.into(),
            peer: self.peer.clone(),
            url: self.url.clone(),
            bitrate: self.bitrate,
            size,
            path: self.path.clone(),
            started: self.started,
            finished: self.finished,
        }
    }
}

/// What the details panel of a track shows, from the run or from the history.
#[derive(Clone, Debug, Default)]
pub struct Detail {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u32,
    /// "DOWNLOADED", "DOWNLOADING 64%", "NOT FOUND", …
    pub status: String,
    pub source: String,
    pub peer: String,
    pub url: String,
    pub bitrate: u32,
    pub size: u64,
    /// The file to play, or empty.
    pub path: String,
    pub started: f64,
    pub finished: f64,
    /// An image file to show when the mp3 has no picture.
    pub cover: String,
    /// The file is gone from the folder.
    pub moved: bool,
    /// Something went wrong (not found, moved): the status shows in red.
    pub bad: bool,
    /// `path` is the file that is still downloading (a preview), not the mp3.
    pub preview: bool,
}

impl Detail {
    /// Bytes per second over the whole download.
    pub fn speed(&self) -> f64 {
        let t = self.finished - self.started;
        if self.size > 0 && t > 0.5 { self.size as f64 / t } else { 0.0 }
    }

    pub fn took(&self) -> f64 {
        if self.finished > self.started && self.started > 0.0 { self.finished - self.started } else { 0.0 }
    }

    fn from_saved(t: &SavedTrack, cover: &str, l: Lang) -> Detail {
        let moved = t.state == "done" && !t.path.is_empty() && !std::path::Path::new(&t.path).is_file();
        Detail {
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            duration: t.duration,
            status: if t.state == "done" {
                if moved { l.t("FILE MOVED OR DELETED", "EL ARCHIVO SE MOVIÓ O SE BORRÓ") } else { l.t("DOWNLOADED", "DESCARGADA") }
            } else {
                l.t("NOT FOUND", "NO ENCONTRADA")
            }
            .into(),
            source: t.source.clone(),
            peer: t.peer.clone(),
            url: t.url.clone(),
            bitrate: t.bitrate,
            size: t.size,
            path: if moved { String::new() } else { t.path.clone() },
            started: t.started,
            finished: t.finished,
            cover: cover.to_string(),
            moved,
            bad: moved || t.state != "done",
            preview: false,
        }
    }
}

pub struct State {
    pub link: TextEdit,
    pub phase: Phase,
    /// The backend's phase: spotify, soulseek, youtube, convert, done.
    pub stage: String,
    pub name: String,
    pub kind: String,
    pub tracks: Vec<Track>,
    pub convert: (usize, usize),
    pub files: usize,
    pub out_dir: String,
    pub error: String,
    pub notice: String,
    pub last_log: String,
    /// Download speed in bytes per second, smoothed.
    pub speed: f32,
    speed_bytes: u64,
    speed_t: f64,
    pub settings: Settings,
    pub settings_open: bool,
    pub dir_edit: TextEdit,
    /// The Soulseek account the runs use.
    pub account: Account,
    /// The sign-in form (first launch, and in the settings).
    pub login_user: TextEdit,
    pub login_pass: TextEdit,
    pub login_busy: bool,
    pub login_error: String,
    /// The sign-in window that opens at launch while there is no account.
    pub login_open: bool,
    /// The engine could not sign in to Soulseek (wrong password, account in use elsewhere).
    pub login_problem: bool,
    pub lang: Lang,
    pub run: Option<Run>,
    pub run_id: u64,
    /// The tracks the next run downloads (a follow-up run), or None for the first run.
    next_only: Option<Vec<usize>>,
    pub running_link: String,
    pub handle: Option<AppHandle<State>>,
    /// `SPOTSEEK_DEMO=1`: runs play a scripted download on the app's clock, with no backend.
    pub demo: bool,
    demo_t0: Option<f64>,
    pub now: f64,
    /// Saves history, logs and covers (not in tests, headless scenes or the demo).
    persist: bool,
    pub history: History,
    library: Arc<Mutex<Option<Library>>>,
    /// The session of the current link.
    pub session_id: String,
    pub session_started: f64,
    /// The cover image file of the current link, once the backend has saved it.
    pub cover: String,
    /// The open details panel: "c{i}" for a track of this run, "h{session}:{j}" in the history.
    pub open: Option<String>,
    /// The "you already have these" countdown: (seconds left, length). It only runs while
    /// the window has focus, so nothing is skipped while the user cannot see the question.
    pub countdown: Option<(f64, f64)>,
    last_tick: f64,
    /// The window has keyboard focus.
    pub focused: bool,
    /// A drag on a waveform: (path, 0..1).
    pub scrub: Option<(String, f32)>,
    /// The history screen, opened from the paste screen.
    pub show_history: bool,
    /// STOP was pressed: the backend converts the finished tracks, then the poster shows.
    pub stopping: bool,
    /// The app clock at the last download progress (a track event or bytes).
    pub last_progress: f64,
    /// The last run was stopped early: tracks it did not get are "not downloaded", not missing.
    pub stopped_early: bool,
    /// The run waits for the user to pick a file for each track.
    pub manual: bool,
    /// The log: what happens, in plain words (and the technical lines).
    pub notes: Vec<Note>,
    /// The log panel is open, and it shows the technical lines too.
    pub log_open: bool,
    pub log_tech: bool,
    /// The Soulseek session dropped and the engine signs in again.
    pub soulseek_down: bool,
    /// The track that plays because the mouse is over it.
    pub hover_started: Option<usize>,
    /// A newer Spotseek: the banner on the paste screen, and the update as it goes.
    pub update: Up,
    pub media: Media,
    /// The Explore tab: Spotify's pages, with no account.
    pub explore: Explore,
    /// What is already downloaded, for Explore's marks (read again each time Explore opens).
    pub have: Arc<Mutex<Option<Library>>>,
    /// The Explore item (its uri) of the current session, when Explore started it. Such a
    /// session stays in Explore: its progress shows there, and it asks no question.
    pub dl_uri: String,
    /// Explore items that wait for the current session to end (one Soulseek login: one
    /// session at a time).
    pub dl_queue: std::collections::VecDeque<String>,
    /// DELETE was pressed for this file: it waits for YES or NO.
    pub confirm_delete: Option<String>,
    /// The file that could not be deleted, and why.
    pub delete_error: Option<(String, String)>,
    /// Active per-track downloads started from custom URLs on missing tracks (max 2 concurrent).
    custom_runs: std::collections::HashMap<usize, backend::Run>,
    /// Missing track indexes waiting to start their custom-URL download.
    custom_queue: std::collections::VecDeque<usize>,
}

/// Moves a file to the system trash. On a disk with no trash, the file is removed.
fn to_trash(path: &str) -> Result<(), String> {
    #[allow(unused_mut)]
    let mut ctx = trash::TrashContext::default();
    // macOS: with no Finder (no sound, and no question about the control of Finder).
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
    ctx.delete(path).map_err(|e| e.to_string()).or_else(|_| std::fs::remove_file(path).map_err(|e| e.to_string()))
}

/// What Explore shows for a song, an album or a playlist that a download touches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dl {
    /// Nothing: the usual DOWNLOAD button.
    None,
    /// It waits: in the queue, or in the session before its turn.
    Queued,
    /// It is searched for, with no number yet.
    Searching,
    /// It downloads: 0 to 1.
    Loading(f32),
    /// Soulseek and YouTube do not have it.
    Missing,
    /// An album or a playlist: (songs with nothing more to do, songs).
    Job(usize, usize),
}

impl State {
    pub fn new(handle: Option<AppHandle<State>>) -> State {
        // Tests never read the settings of the person who runs them.
        let settings = if cfg!(test) { Settings::default() } else { Settings::load() };
        let demo = std::env::var_os("SPOTSEEK_DEMO").is_some_and(|v| v != "0");
        let persist = handle.is_some() && !demo;
        let wake = handle.clone();
        let mut explore = Explore::new(handle.clone(), Lang::from_setting(&settings.lang).es());
        explore.yt_on = settings.explore_youtube;
        // Tests and headless scenes (no handle) never open a sound output.
        let media = if handle.is_some() {
            Media::new(move || {
                if let Some(h) = &wake {
                    h.update(|_, _| {});
                }
            })
        } else {
            Media::silent()
        };
        State {
            link: TextEdit::new(""),
            phase: Phase::Idle,
            stage: String::new(),
            name: String::new(),
            kind: String::new(),
            tracks: Vec::new(),
            convert: (0, 0),
            files: 0,
            out_dir: String::new(),
            error: String::new(),
            notice: String::new(),
            last_log: String::new(),
            speed: 0.0,
            speed_bytes: 0,
            speed_t: 0.0,
            dir_edit: TextEdit::new(&settings.dir),
            account: if persist { account::current(&settings.user) } else { Account::None },
            login_user: TextEdit::new(&settings.user),
            login_pass: TextEdit::new("").secure(),
            login_busy: false,
            login_error: String::new(),
            login_open: false,
            login_problem: false,
            lang: Lang::from_setting(&settings.lang),
            settings,
            settings_open: false,
            run: None,
            run_id: 0,
            next_only: None,
            running_link: String::new(),
            handle,
            demo,
            demo_t0: None,
            now: 0.0,
            persist,
            history: if persist { History::load() } else { History::default() },
            library: Arc::default(),
            session_id: String::new(),
            session_started: 0.0,
            cover: String::new(),
            open: None,
            countdown: None,
            last_tick: 0.0,
            focused: true,
            scrub: None,
            show_history: false,
            stopping: false,
            last_progress: 0.0,
            stopped_early: false,
            manual: false,
            notes: Vec::new(),
            log_open: false,
            log_tech: false,
            soulseek_down: false,
            hover_started: None,
            update: Up::None,
            media,
            explore,
            have: Arc::default(),
            dl_uri: String::new(),
            dl_queue: Default::default(),
            confirm_delete: None,
            delete_error: None,
            custom_runs: Default::default(),
            custom_queue: Default::default(),
        }
    }

    /// Cmd-V with no field focused: the text becomes the link.
    pub fn paste(&mut self, text: &str) {
        if self.in_explore() && !self.settings_open {
            // In Explore a pasted link opens its page; any other text is a search. A YouTube
            // link has no page: it downloads.
            if let Some(id) = crate::explore::youtube_id(text) {
                self.explore_download(&format!("youtube:video:{id}"));
                return;
            }
            if !self.explore.open_link(text) {
                self.explore.query.replace_text(text.trim());
                self.explore.search();
            }
            return;
        }
        if self.phase == Phase::Idle && !self.settings_open {
            self.show_history = false;
            self.link.replace_text(text.trim());
            self.notice.clear();
        }
    }

    pub fn close_settings(&mut self) {
        let dir = self.dir_edit.text.trim();
        if !dir.is_empty() {
            self.settings.dir = dir.to_string();
        }
        if self.persist {
            self.settings.save();
        }
        self.settings_open = false;
    }

    /// The pasted text as a Spotify link, or None.
    pub fn link_url(&self) -> Option<String> {
        // A YouTube link (Explore's YouTube results) downloads that video.
        spotify_link(&self.link.text)
            .or_else(|| crate::explore::youtube_id(&self.link.text).map(|id| format!("https://music.youtube.com/watch?v={id}")))
            // An album of YouTube Music (Explore's DOWNLOAD ALL on its page).
            .or_else(|| crate::explore::uri_of_link(&self.link.text).filter(|u| u.starts_with("youtube:album:")).and_then(|u| crate::explore::web_link(&u)))
    }

    /// Enter in Explore's search field: a YouTube link downloads that video, a Spotify link
    /// opens its page, other text is a search.
    pub fn explore_search(&mut self) {
        if let Some(id) = crate::explore::youtube_id(&self.explore.query.text) {
            self.explore.query.replace_text("");
            self.explore_download(&format!("youtube:video:{id}"));
            return;
        }
        self.explore.search();
    }

    /// Explore's check: a search also asks YouTube Music.
    pub fn set_explore_youtube(&mut self, on: bool) {
        self.settings.explore_youtube = on;
        if self.persist {
            self.settings.save();
        }
        self.explore.set_youtube(on);
    }

    /// Download only from YouTube (preferring official YouTube Music tracks) instead of Soulseek.
    pub fn set_youtube_only(&mut self, on: bool) {
        self.settings.youtube_only = on;
        if self.persist {
            self.settings.save();
        }
    }

    /// DELETE on a downloaded song: the first step. Nothing is deleted before YES.
    pub fn ask_delete(&mut self, path: &str) {
        self.delete_error = None;
        self.confirm_delete = Some(path.to_string());
    }

    /// YES: the file goes to the system trash (it can come back from there), and the app
    /// forgets it: the player stops it, and its marks go away.
    pub fn delete_file(&mut self, path: &str) {
        self.confirm_delete = None;
        if path.is_empty() {
            return;
        }
        // Scenes, tests and the demo have no real files.
        if self.persist && !path.starts_with("demo://") && std::path::Path::new(path).exists() {
            // The player lets go of the file first.
            if self.media.status().path == path {
                self.media.stop();
            }
            if let Err(e) = to_trash(path) {
                self.delete_error = Some((path.to_string(), e));
                return;
            }
        } else if self.media.status().path == path {
            self.media.stop();
        }
        self.explore.forget_file(path);
        for lib in [&self.have, &self.library] {
            if let Some(l) = lib.lock().unwrap().as_mut() {
                l.forget(path);
            }
        }
        for t in &mut self.tracks {
            if t.path == path {
                t.path.clear();
                t.gone = true;
            }
            if t.have == path {
                t.have.clear();
                t.gone = true;
            }
        }
    }

    /// Explore is on the screen. It stays there while a session runs.
    pub fn in_explore(&self) -> bool {
        self.explore.open && !self.show_history
    }

    /// Explore's DOWNLOAD (a song, an album, a playlist): the session starts and Explore stays
    /// on the screen. While another session runs, the item waits in the queue.
    pub fn explore_download(&mut self, uri: &str) {
        if crate::explore::web_link(uri).is_none() || self.dl_queue.iter().any(|u| u == uri) {
            return;
        }
        if self.phase == Phase::Running {
            if self.dl_uri != uri {
                self.dl_queue.push_back(uri.to_string());
            }
            return;
        }
        self.explore_begin(uri);
    }

    fn explore_begin(&mut self, uri: &str) {
        let Some(link) = crate::explore::web_link(uri) else { return };
        self.link = TextEdit::new(&link);
        self.start();
        if self.phase == Phase::Running {
            self.dl_uri = uri.to_string();
        }
    }

    /// STOP in Explore's download bar: the session stops (the finished songs are kept) and
    /// nothing more starts.
    pub fn explore_stop(&mut self) {
        self.dl_queue.clear();
        self.stop();
    }

    /// × in Explore's download bar, when the session has ended: the bar goes away. After a
    /// failure, the items that still wait go on.
    pub fn explore_dismiss(&mut self) {
        if self.phase == Phase::Running {
            return;
        }
        self.run_id += 1;
        self.reset_run();
        self.phase = Phase::Idle;
        self.link.replace_text("");
        self.explore_next();
    }

    /// The next item of the queue starts.
    fn explore_next(&mut self) {
        if self.phase != Phase::Running
            && let Some(next) = self.dl_queue.pop_front()
        {
            self.explore_begin(&next);
        }
    }

    /// The session waits for the person: a file to pick, a sign-in problem, a question.
    pub fn needs_you(&self) -> bool {
        self.phase == Phase::Running && !self.stopping && (self.login_problem || (self.choosing() > 0 && !self.downloading()) || (self.asking() > 0 && !self.tracks.iter().any(|t| t.in_run)))
    }

    /// What a download does with this Explore item now. `page` is the album or playlist whose
    /// list the song is in (its songs wait with it).
    pub fn dl_state(&self, uri: &str, page: &str) -> Dl {
        let waits = |u: &str| !u.is_empty() && self.dl_queue.iter().any(|q| q == u);
        if self.phase != Phase::Idle && !self.dl_uri.is_empty() {
            let id = uri.rsplit(':').next().unwrap_or("");
            if uri.contains(":track:") || uri.contains(":video:") {
                if let Some(t) = self.tracks.iter().find(|t| !t.id.is_empty() && t.id == id) {
                    return match t.state {
                        // Its file was deleted: the usual DOWNLOAD button again.
                        _ if t.gone => Dl::None,
                        TState::Pending | TState::Queued if self.phase == Phase::Running => Dl::Queued,
                        TState::Searching | TState::Failed | TState::YtSearch if self.phase == Phase::Running => Dl::Searching,
                        TState::Downloading | TState::YtDownload if self.phase == Phase::Running => Dl::Loading(t.progress()),
                        // The file is there, and the mp3 is made next.
                        TState::Done if t.path.is_empty() && self.phase == Phase::Running => Dl::Loading(1.0),
                        TState::Missing => Dl::Missing,
                        _ => Dl::None,
                    };
                }
                // The list of the session has not come yet.
                if self.phase == Phase::Running && self.tracks.is_empty() && (self.dl_uri == uri || (!page.is_empty() && self.dl_uri == page)) {
                    return Dl::Queued;
                }
            } else if self.dl_uri == uri && self.phase == Phase::Running {
                let n = self.tracks.len();
                return Dl::Job(self.finished(), n);
            }
        }
        if waits(uri) || waits(page) { Dl::Queued } else { Dl::None }
    }

    /// The mp3 of an Explore song that the current session has just made.
    pub fn just_downloaded(&self, uri: &str) -> Option<String> {
        if self.dl_uri.is_empty() {
            return None;
        }
        let id = uri.rsplit(':').next().filter(|x| !x.is_empty())?;
        self.tracks.iter().find(|t| t.id == id && t.state == TState::Done && !t.path.is_empty()).map(|t| t.path.clone())
    }

    /// The PASTE and EXPLORE tabs.
    pub fn set_tab(&mut self, explore: bool) {
        if explore {
            self.show_history = false;
            self.open = None;
            self.explore.show();
            self.scan_have();
        } else {
            self.explore.hide();
        }
    }

    /// Explore's player: plays a downloaded song of a list, or pauses it when it plays.
    pub fn explore_play(&mut self, queue: Arc<Vec<crate::explore::Song>>, at: usize) {
        let Some(path) = queue.get(at).map(|s| s.path.clone()) else { return };
        self.explore.cue(queue, at);
        self.explore_toggle(&path);
    }

    /// Explore plays a song from its start: the place where a song was left is only for the
    /// hover play of the download screen. The song that is loaded pauses and goes on.
    pub fn explore_toggle(&mut self, path: &str) {
        if self.handle.is_none() || self.demo {
            return;
        }
        if self.media.status().path == path {
            self.media.toggle(path);
        } else {
            self.media.seek(path, 0.0);
        }
    }

    /// A double click on a downloaded song: it plays (it does not pause one that plays).
    pub fn explore_start(&mut self, queue: Arc<Vec<crate::explore::Song>>, at: usize) {
        let Some(path) = queue.get(at).map(|s| s.path.clone()) else { return };
        self.explore.cue(queue, at);
        let st = self.media.status();
        let plays = st.path == path && (st.playing || st.buffering);
        if !plays {
            self.explore_toggle(&path);
        }
    }

    /// The next or the previous song of the player's list, from its start.
    pub fn explore_step(&mut self, by: isize) {
        let Some(path) = self.explore.step(by).map(|s| s.path.clone()) else { return };
        if self.handle.is_some() && !self.demo {
            self.media.seek(&path, 0.0);
        }
    }

    pub fn explore_close_player(&mut self) {
        if self.explore.song().is_some_and(|s| s.path == self.media.status().path) {
            self.media.stop();
        }
        self.explore.close_player();
    }

    /// Reads the history and the download folder on a thread, for Explore's marks.
    pub fn scan_have(&self) {
        if !self.persist {
            return;
        }
        let (have, hist, dir, wake) = (self.have.clone(), self.history.clone(), self.settings.dir.clone(), self.handle.clone());
        std::thread::spawn(move || {
            let lib = Library::scan(&hist, &dir);
            *have.lock().unwrap() = Some(lib);
            if let Some(h) = wake {
                h.update(|_, _| {});
            }
        });
    }

    /// The file of an Explore track that is already downloaded.
    pub fn have_track(&self, uri: &str, artists: &str, title: &str) -> Option<String> {
        let id = uri.strip_prefix("spotify:track:").or_else(|| uri.strip_prefix("youtube:video:"))?;
        self.have.lock().unwrap().as_ref()?.find_exact(id, artists, title).map(str::to_string)
    }

    /// The file of an Explore result. A YouTube video (an upload, a music video) counts only
    /// when that video was downloaded: a song with the same names can be another version.
    pub fn have_item(&self, t: &crate::explore::Item) -> Option<String> {
        if let Some(p) = self.just_downloaded(&t.uri) {
            return Some(p);
        }
        if t.note.is_empty() {
            return self.have_track(&t.uri, &t.subtitle, &t.title);
        }
        let id = t.uri.strip_prefix("youtube:video:")?;
        self.have.lock().unwrap().as_ref()?.find_id(id).map(str::to_string)
    }

    /// Starts a session for the pasted link.
    pub fn start(&mut self) {
        if self.phase == Phase::Running {
            return;
        }
        let Some(url) = self.link_url() else {
            self.notice = self.lang.t("THAT IS NOT A SPOTIFY LINK", "ESO NO ES UN LINK DE SPOTIFY").into();
            return;
        };
        self.reset_run();
        self.show_history = false;
        self.phase = Phase::Running;
        self.stage = "spotify".into();
        self.running_link = url;
        self.session_started = history::now();
        self.session_id = session_id();
        if self.demo {
            self.run_id += 1;
            self.demo_t0 = Some(self.now);
            return;
        }
        // Read the folder while Spotify answers; the collection event needs it.
        if self.persist {
            let (lib, hist, dir) = (self.library.clone(), self.history.clone(), self.settings.dir.clone());
            *lib.lock().unwrap() = None;
            std::thread::spawn(move || {
                let l = Library::scan(&hist, &dir);
                *lib.lock().unwrap() = Some(l);
            });
        }
        self.next_only = None;
        self.launch();
    }

    /// Starts a backend run for the current link.
    fn launch(&mut self) {
        self.run_id += 1;
        self.countdown = None;
        let Some(handle) = self.handle.clone() else { return };
        let id = self.run_id;
        let stamp = session_id();
        let youtube_only = self.settings.youtube_only;
        let req = backend::Request {
            url: self.running_link.clone(),
            dir: self.settings.dir.clone(),
            bitrate: self.settings.bitrate.clone(),
            fallback: self.settings.fallback || youtube_only,
            user: match &self.account {
                Account::App(u, _) => u.clone(),
                _ => String::new(),
            },
            pass: match &self.account {
                Account::App(_, p) => p.clone(),
                _ => String::new(),
            },
            ask: true,
            skip_soulseek: self.account == Account::None && !youtube_only,
            youtube_only,
            manual: self.settings.manual && !youtube_only,
            cover_out: if self.persist && self.cover.is_empty() { config_dir().join("covers").join(format!("{}.jpg", self.session_id)).to_string_lossy().into_owned() } else { String::new() },
            log: self.persist.then(|| config_dir().join("logs").join(format!("{stamp}.log"))),
            ..Default::default()
        };
        let events = handle.clone();
        let exits = handle.clone();
        let started = Run::start(
            &req,
            move |e| events.update(move |s, _| if s.run_id == id { s.apply(e) }),
            move |msg| exits.update(move |s, _| if s.run_id == id { s.exited(msg) }),
        );
        match started {
            Ok(run) => {
                self.stage = "spotify".into();
                self.run = Some(run);
            }
            Err(e) => {
                self.phase = Phase::Failed;
                self.error = e;
            }
        }
    }

    /// STOP: the downloads end, and the finished tracks are still converted and kept. A second
    /// STOP while that runs stops at once.
    pub fn stop(&mut self) {
        // What waits in Explore's queue does not start after a stop.
        self.dl_queue.clear();
        if !self.demo && !self.stopping {
            // Unanswered questions are skipped, and nothing more is queued.
            for t in &mut self.tracks {
                if matches!(t.state, TState::Have | TState::Queued) {
                    t.state = TState::Skipped;
                }
            }
            self.countdown = None;
            if let Some(r) = self.run.as_mut() {
                self.stopping = true;
                r.finish();
                return;
            }
            if self.phase == Phase::Running && !self.tracks.is_empty() {
                self.finish();
                return;
            }
        }
        self.stop_now();
    }

    /// Stops at once: the files so far stay in the work folder.
    pub fn stop_now(&mut self) {
        self.dl_queue.clear();
        self.dl_uri.clear();
        self.stopping = false;
        self.demo_t0 = None;
        if let Some(mut r) = self.run.take() {
            r.stop();
        }
        // Events of the stopped run are ignored from here on.
        self.run_id += 1;
        self.countdown = None;
        self.save_session();
        self.phase = Phase::Idle;
        self.notice = self.lang.t("STOPPED. FILES SO FAR ARE IN THE WORK FOLDER.", "FRENADO. LO QUE SE DESCARGÓ ESTÁ EN LA CARPETA DE TRABAJO.").into();
    }

    /// Back to the paste screen for a new link.
    pub fn new_link(&mut self) {
        self.dl_queue.clear();
        self.demo_t0 = None;
        if let Some(mut r) = self.run.take() {
            r.stop();
        }
        if self.phase == Phase::Running {
            self.save_session();
        }
        self.run_id += 1;
        self.reset_run();
        self.phase = Phase::Idle;
        self.show_history = false;
        self.link.replace_text("");
        self.link.focused = true;
    }

    fn reset_run(&mut self) {
        self.stop_custom_runs();
        self.dl_uri.clear();
        self.stage.clear();
        self.name.clear();
        self.kind.clear();
        self.tracks.clear();
        self.convert = (0, 0);
        self.files = 0;
        self.error.clear();
        self.notice.clear();
        self.last_log.clear();
        self.speed = 0.0;
        self.speed_bytes = 0;
        self.cover.clear();
        self.countdown = None;
        self.next_only = None;
        self.open = None;
        self.out_dir.clear();
        self.stopping = false;
        self.login_problem = false;
        self.stopped_early = false;
        self.manual = false;
        self.notes.clear();
        self.soulseek_down = false;
    }

    pub fn apply(&mut self, e: Event) {
        match e.ev.as_str() {
            "phase" => {
                self.stage = e.phase;
                self.last_progress = self.now;
            }
            "collection" => self.collection(e),
            "cover" => self.cover = e.path,
            "track" => {
                self.last_progress = self.now;
                let Some(t) = e.i.and_then(|i| self.tracks.get_mut(i)) else { return };
                let Some(st) = TState::from(&e.state) else { return };
                if st == TState::Downloading && (t.state != TState::Downloading || e.path != t.part) {
                    t.bytes = 0;
                }
                if e.cand.is_some() {
                    t.cand = e.cand;
                }
                if st == TState::Downloading {
                    t.part = e.path.clone();
                    t.format = e.format.clone();
                    let secs = t.cands.iter().find(|c| Some(c.id) == t.cand).map(|c| c.duration).filter(|d| *d > 0).unwrap_or(t.duration) as f64;
                    self.media.set_growing(&t.part, 0, e.total, secs);
                }
                if st == TState::Searching && t.state == TState::Downloading {
                    // That file failed; it goes on with another.
                    t.cand = None;
                    t.part.clear();
                }
                if matches!(st, TState::Downloading | TState::YtDownload) && t.started == 0.0 {
                    t.started = history::now();
                }
                t.state = st;
                if !e.peer.is_empty() {
                    t.peer = e.peer;
                }
                if e.total > 0 {
                    t.total = e.total;
                }
                if e.bitrate > 0 {
                    t.bitrate = e.bitrate;
                }
                if !e.url.is_empty() {
                    t.url = e.url;
                }
                if e.source == "youtube" {
                    t.youtube = true;
                }
                if st == TState::Done {
                    t.finished = history::now();
                    if !t.part.is_empty() && t.total > 0 {
                        let secs = self.media.growing(&t.part).map_or(t.duration as f64, |g| g.secs);
                        self.media.set_growing(&t.part, t.total, t.total, secs);
                    }
                    if t.total > 0 && !t.youtube {
                        // Progress comes a few times a second; the end of a file can
                        // arrive only with "done".
                        if t.total > t.bytes {
                            self.speed_bytes += t.total - t.bytes;
                        }
                        t.bytes = t.total;
                    }
                }
            }
            "bytes" => {
                self.last_progress = self.now;
                let Some(t) = e.i.and_then(|i| self.tracks.get_mut(i)) else { return };
                if e.bytes > t.bytes {
                    self.speed_bytes += e.bytes - t.bytes;
                }
                t.bytes = e.bytes;
                if e.total > 0 {
                    t.total = e.total;
                }
                if !t.part.is_empty() {
                    let secs = self.media.growing(&t.part).map_or(t.duration as f64, |g| g.secs);
                    self.media.set_growing(&t.part, t.bytes, t.total, secs);
                }
            }
            "candidates" => {
                self.last_progress = self.now;
                let Some(t) = e.i.and_then(|i| self.tracks.get_mut(i)) else { return };
                t.cands = e.cands.unwrap_or_default();
                t.settled = e.settled;
            }
            "file" => {
                if let Some(t) = e.i.and_then(|i| self.tracks.get_mut(i)) {
                    // A preview that plays goes on with the mp3.
                    self.media.swap(&t.part, &e.path);
                    t.path = e.path;
                    if e.bitrate > 0 {
                        t.bitrate = e.bitrate;
                    }
                }
            }
            "convert" => self.convert = (e.done, e.count),
            "log" => {
                self.push_note(Level::Tech, String::new(), e.line.clone(), None);
                self.last_log = e.line;
            }
            "note" => self.note(e),
            "login" => self.login_problem = true,
            "result" => {
                self.run = None;
                self.stopped_early |= e.stopped;
                self.files += e.files;
                if !e.dir.is_empty() {
                    self.out_dir = e.dir;
                }
                self.run_ended();
            }
            "error" => {
                self.run = None;
                if e.message == "stopped" {
                    self.phase = Phase::Idle;
                } else {
                    self.phase = Phase::Failed;
                    self.error = e.message;
                }
            }
            _ => {}
        }
    }

    /// The track list: on the first run, find the tracks the user already has and tell the
    /// backend to leave them out; on a follow-up run, ask for the queued tracks only.
    fn collection(&mut self, e: Event) {
        let only: Vec<usize> = if let Some(only) = self.next_only.take() {
            if e.tracks.len() != self.tracks.len() {
                self.error = "the track list changed on Spotify; paste the link again".into();
                if let Some(r) = self.run.as_mut() {
                    r.answer(&[]);
                }
                return;
            }
            self.manual = e.manual;
            only
        } else {
            self.name = e.name;
            self.kind = e.kind;
            self.manual = e.manual;
            self.tracks = e
                .tracks
                .iter()
                .map(|t| Track { album: t.album.clone(), id: t.id.clone(), duration: t.duration, ..Track::new(&t.artist, &t.title) })
                .collect();
            let lib = self.library_now();
            // A session from Explore asks nothing. One song that was asked for downloads; in
            // an album or a playlist, the songs that Explore shows as downloaded (the same id,
            // or the same artist and whole title) are left out.
            let explore = !self.dl_uri.is_empty();
            let one = self.dl_uri.contains(":track:") || self.dl_uri.contains(":video:");
            let mut only = Vec::new();
            for (i, t) in self.tracks.iter_mut().enumerate() {
                let had = match &lib {
                    Some(_) if one => None,
                    Some(l) if explore => l.find_exact(&t.id, &t.artist, &t.title),
                    Some(l) => l.find(&t.id, &t.artist, &t.title),
                    None => None,
                };
                match had {
                    Some(p) => {
                        t.have = p.to_string();
                        t.state = if explore { TState::Skipped } else { TState::Have };
                    }
                    None => only.push(i),
                }
            }
            only
        };
        for &i in &only {
            if let Some(t) = self.tracks.get_mut(i) {
                t.in_run = true;
                t.state = TState::Pending;
                t.bytes = 0;
            }
        }
        if let Some(r) = self.run.as_mut() {
            r.answer(&only);
        }
    }

    /// A note from the engine: words it, and keeps the state it tells about.
    fn note(&mut self, e: Event) {
        let title = e.i.and_then(|i| self.tracks.get(i)).map(|t| format!("{} – {}", t.artist, t.title)).unwrap_or_default();
        let text = notes::word(self.lang, &e.code, &title, &e.peer, &e.message, e.count, e.secs);
        match e.code.as_str() {
            "offline" | "reconnecting" => self.soulseek_down = true,
            "reconnected" | "signed_in" => self.soulseek_down = false,
            "login_failed" => {
                self.soulseek_down = false;
                self.login_problem = true;
            }
            _ => {}
        }
        if !e.line.is_empty() {
            self.last_log = e.line.clone();
        }
        self.push_note(Level::from(&e.level), text, e.line, e.i);
    }

    fn push_note(&mut self, level: Level, text: String, tech: String, i: Option<usize>) {
        if text.is_empty() && tech.is_empty() {
            return;
        }
        self.notes.push(Note { at: history::now(), level: if text.is_empty() { Level::Tech } else { level }, text, tech, i });
        if self.notes.len() > notes::MAX_NOTES {
            let n = self.notes.len() - notes::MAX_NOTES;
            self.notes.drain(..n);
        }
    }

    /// The newest note for people, for the footer.
    pub fn latest_note(&self) -> Option<&Note> {
        self.notes.iter().rev().find(|n| n.level != Level::Tech)
    }

    fn library_now(&self) -> Option<Library> {
        let ready = self.library.lock().unwrap().take();
        if ready.is_some() || !self.persist {
            return ready;
        }
        Some(Library::scan(&self.history, &self.settings.dir))
    }

    /// A backend run has finished: what it could not find is missing. Then start the queued
    /// tracks, or wait for the open questions, or end the session.
    fn run_ended(&mut self) {
        for t in &mut self.tracks {
            if t.in_run {
                t.in_run = false;
                if t.state != TState::Done {
                    t.state = TState::Missing;
                }
            }
        }
        self.speed = 0.0;
        self.next_step();
    }

    fn next_step(&mut self) {
        if self.phase != Phase::Running || self.run.is_some() || self.demo_t0.is_some() {
            return;
        }
        if self.stopping {
            self.stopping = false;
            return self.finish();
        }
        let queued: Vec<usize> = self.tracks.iter().enumerate().filter(|(_, t)| t.state == TState::Queued).map(|(i, _)| i).collect();
        if !queued.is_empty() {
            for &i in &queued {
                self.tracks[i].state = TState::Pending;
            }
            if self.demo {
                for &i in &queued {
                    let t = &mut self.tracks[i];
                    t.state = TState::Done;
                    t.path = format!("demo://{i}");
                }
                return self.next_step();
            }
            self.next_only = Some(queued);
            self.launch();
            return;
        }
        if self.asking() > 0 {
            if self.countdown.is_none() {
                let all = self.tracks.iter().all(|t| matches!(t.state, TState::Have | TState::Skipped));
                let len = if all { ASK_ALL_SECS } else { ASK_SECS };
                self.countdown = Some((len, len));
            }
            return;
        }
        self.finish();
    }

    /// The session is over: show the poster, save it to the history.
    fn finish(&mut self) {
        self.countdown = None;
        self.phase = Phase::Done;
        self.stage = "done".into();
        if self.out_dir.is_empty() {
            self.out_dir = self.settings.dir.clone();
        }
        // A downloaded track whose file the backend did not name: look for it by its tags.
        if self.persist && self.tracks.iter().any(|t| t.state == TState::Done && t.path.is_empty()) {
            let lib = Library::scan(&History::default(), &self.out_dir);
            for t in &mut self.tracks {
                if t.state == TState::Done && t.path.is_empty() {
                    if let Some(p) = lib.find("", &t.artist, &t.title) {
                        t.path = p.to_string();
                    }
                }
            }
        }
        self.save_session();
        if !self.dl_uri.is_empty() {
            // Explore's marks: the new files now, then the folder again (on a thread).
            if let Some(lib) = self.have.lock().unwrap().as_mut() {
                for t in self.tracks.iter().filter(|t| t.state == TState::Done && !t.path.is_empty()) {
                    lib.add(&t.id, &t.artist, &t.title, &t.path);
                }
            }
            self.scan_have();
            self.explore_next();
        }
    }

    fn save_session(&mut self) {
        if !self.persist || self.session_id.is_empty() {
            return;
        }
        // A done track without a file (a run stopped at once) is still in the work folder: leave
        // it out, or the history would show it as moved.
        let tracks: Vec<SavedTrack> = self
            .tracks
            .iter()
            .filter(|t| (t.state == TState::Done && !t.path.is_empty()) || (t.state == TState::Missing && !self.stopped_early))
            .map(Track::saved)
            .collect();
        if !tracks.iter().any(|t| t.state == "done") {
            return;
        }
        self.history.put(Session {
            id: self.session_id.clone(),
            link: self.running_link.clone(),
            name: self.name.clone(),
            kind: self.kind.clone(),
            cover: self.cover.clone(),
            dir: if self.out_dir.is_empty() { self.settings.dir.clone() } else { self.out_dir.clone() },
            started: self.session_started,
            finished: history::now(),
            tracks,
        });
        self.history.save();
    }

    fn exited(&mut self, msg: Option<String>) {
        self.run = None;
        if self.phase == Phase::Running && msg.is_some() {
            self.phase = Phase::Failed;
            self.error = msg.unwrap_or_default();
        }
    }

    // ---------------------------------------------------------------- custom links for missing tracks

    /// Stops any in-flight custom-URL downloads (called when starting a new run or closing).
    pub fn stop_custom_runs(&mut self) {
        self.custom_queue.clear();
        for (_, mut r) in self.custom_runs.drain() {
            r.stop();
        }
    }

    /// True if any missing track's custom URL input currently has focus.
    pub fn custom_link_focused(&self) -> bool {
        self.tracks.iter().any(|t| t.link_edit.focused)
    }

    /// True if any missing track is checking or downloading a custom link.
    pub fn custom_link_busy(&self) -> bool {
        self.tracks.iter().any(|t| matches!(t.link_state, CustomLinkState::Checking | CustomLinkState::Downloading))
    }

    /// Number of missing tracks with a verified link ready to download.
    pub fn ready_custom_links(&self) -> usize {
        self.tracks.iter().filter(|t| t.state == TState::Missing && matches!(t.link_state, CustomLinkState::Ready { .. })).count()
    }

    /// Watches missing tracks' custom URL inputs and triggers an async check whenever a URL changes.
    pub fn sync_custom_links(&mut self) -> bool {
        let mut changed = false;
        let run_id = self.run_id;
        for i in 0..self.tracks.len() {
            if self.tracks[i].state != TState::Missing || matches!(self.tracks[i].link_state, CustomLinkState::Downloading) {
                continue;
            }
            let raw = self.tracks[i].link_edit.text.trim().to_string();
            if raw == self.tracks[i].link_checked_raw {
                continue;
            }
            self.tracks[i].link_checked_raw = raw.clone();
            self.tracks[i].link_check_seq += 1;
            let seq = self.tracks[i].link_check_seq;
            changed = true;
            if raw.is_empty() {
                self.tracks[i].link_state = CustomLinkState::Empty;
                continue;
            }
            let Some(vid) = crate::explore::youtube_id(&raw) else {
                self.tracks[i].link_state = CustomLinkState::Invalid;
                continue;
            };
            let check_url = format!("https://www.youtube.com/watch?v={vid}");
            self.tracks[i].link_state = CustomLinkState::Checking;
            let Some(handle) = self.handle.clone() else { continue };
            std::thread::spawn(move || {
                let res = backend::check_url(&check_url);
                handle.update(move |s, _| {
                    if s.run_id != run_id {
                        return;
                    }
                    let Some(t) = s.tracks.get_mut(i) else { return };
                    if t.link_check_seq != seq || t.state != TState::Missing {
                        return;
                    }
                    t.link_state = match res {
                        Ok(info) if info.ok => CustomLinkState::Ready {
                            url: if info.url.is_empty() { check_url } else { info.url },
                            title: if !info.artist.is_empty() && !info.title.to_lowercase().contains(&info.artist.to_lowercase()) {
                                format!("{} – {}", info.artist, info.title)
                            } else {
                                info.title
                            },
                            duration: info.duration,
                        },
                        Ok(info) => CustomLinkState::Error(if info.error.is_empty() { "unavailable".into() } else { info.error }),
                        Err(e) => CustomLinkState::Error(e),
                    };
                });
            });
        }
        changed
    }

    /// Starts (or queues) downloading missing track `i` from its verified custom URL.
    pub fn download_custom_link(&mut self, i: usize) {
        let Some(t) = self.tracks.get(i) else { return };
        if t.state != TState::Missing || !matches!(t.link_state, CustomLinkState::Ready { .. }) {
            return;
        }
        if !self.custom_queue.contains(&i) && !self.custom_runs.contains_key(&i) {
            self.custom_queue.push_back(i);
        }
        self.pump_custom_downloads();
    }

    /// Downloads every missing track that currently has a verified Ready custom link.
    pub fn download_all_ready_links(&mut self) {
        let ready: Vec<usize> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.state == TState::Missing && matches!(t.link_state, CustomLinkState::Ready { .. }))
            .map(|(i, _)| i)
            .collect();
        for i in ready {
            if !self.custom_queue.contains(&i) && !self.custom_runs.contains_key(&i) {
                self.custom_queue.push_back(i);
            }
        }
        self.pump_custom_downloads();
    }

    fn pump_custom_downloads(&mut self) {
        while self.custom_runs.len() < 2 {
            let Some(i) = self.custom_queue.pop_front() else { break };
            let Some(t) = self.tracks.get_mut(i) else { continue };
            let CustomLinkState::Ready { url, .. } = t.link_state.clone() else { continue };
            if t.state != TState::Missing {
                continue;
            }
            let out_dir = if self.out_dir.is_empty() { self.settings.dir.clone() } else { self.out_dir.clone() };
            let req = backend::Request {
                url: url.clone(),
                dir: out_dir,
                bitrate: self.settings.bitrate.clone(),
                fallback: true,
                youtube_only: true,
                ask: false,
                track_artist: t.artist.clone(),
                track_title: t.title.clone(),
                track_album: t.album.clone(),
                track_id: t.id.clone(),
                ..Default::default()
            };
            t.link_state = CustomLinkState::Downloading;
            t.state = TState::YtDownload;
            t.youtube = true;
            t.peer = "YouTube".into();
            t.url = url.clone();
            t.started = history::now();
            let Some(handle) = self.handle.clone() else { continue };
            let run_id = self.run_id;
            let ev_handle = handle.clone();
            let ex_handle = handle.clone();
            match Run::start(
                &req,
                move |e| ev_handle.update(move |s, _| if s.run_id == run_id { s.apply_custom_event(i, e) }),
                move |msg| ex_handle.update(move |s, _| if s.run_id == run_id { s.custom_exited(i, msg) }),
            ) {
                Ok(run) => {
                    self.custom_runs.insert(i, run);
                }
                Err(e) => {
                    if let Some(t) = self.tracks.get_mut(i) {
                        t.state = TState::Missing;
                        t.link_state = CustomLinkState::Error(e);
                    }
                }
            }
        }
    }

    fn apply_custom_event(&mut self, i: usize, e: Event) {
        let Some(t) = self.tracks.get_mut(i) else { return };
        match e.ev.as_str() {
            "track" => {
                if !e.peer.is_empty() {
                    t.peer = e.peer;
                }
                if !e.url.is_empty() {
                    t.url = e.url;
                }
                if e.total > 0 {
                    t.total = e.total;
                }
            }
            "file" => {
                t.path = e.path;
                t.bitrate = e.bitrate;
                t.state = TState::Done;
                t.finished = history::now();
                t.link_state = CustomLinkState::Empty;
                t.link_edit = TextEdit::new("");
                t.link_checked_raw.clear();
                let (id, artist, title, path) = (t.id.clone(), t.artist.clone(), t.title.clone(), t.path.clone());
                if let Some(lib) = self.have.lock().unwrap().as_mut() {
                    lib.add(&id, &artist, &title, &path);
                }
                if let Some(lib) = self.library.lock().unwrap().as_mut() {
                    lib.add(&id, &artist, &title, &path);
                }
                self.files = self.count(TState::Done);
                self.save_session();
            }
            "error" => {
                t.state = TState::Missing;
                t.link_state = CustomLinkState::Error(e.message);
            }
            _ => {}
        }
    }

    fn custom_exited(&mut self, i: usize, msg: Option<String>) {
        self.custom_runs.remove(&i);
        if let Some(t) = self.tracks.get_mut(i)
            && t.state != TState::Done
        {
            t.state = TState::Missing;
            if !matches!(t.link_state, CustomLinkState::Error(_)) {
                t.link_state = CustomLinkState::Error(msg.unwrap_or_else(|| "download failed".into()));
            }
        }
        self.pump_custom_downloads();
    }

    // ---------------------------------------------------------------- account

    /// Opens the sign-in window at launch when there is no account.
    // ---------------------------------------------------------------- updates

    /// At launch: asks for a newer version (not in tests, headless scenes or the demo).
    pub fn check_update(&self) {
        if !self.persist || std::env::var_os("SPOTSEEK_NO_UPDATE_CHECK").is_some() {
            return;
        }
        let Some(h) = self.handle.clone() else { return };
        std::thread::spawn(move || {
            if let Some(l) = update::check() {
                h.update(move |s, _| s.update_found(l));
            }
        });
    }

    pub fn update_found(&mut self, l: update::Line) {
        if l.newer && l.version != self.settings.skip_update && self.update == Up::None {
            self.update = Up::Ready { version: l.version, page: l.page, kind: l.kind };
        }
    }

    /// LATER: this version is not offered again (a newer one is).
    pub fn update_later(&mut self) {
        self.settings.skip_update = self.update.version().to_string();
        if self.persist {
            self.settings.save();
        }
        self.update = Up::None;
    }

    /// UPDATE: downloads and installs it, then Spotseek starts again. Never during a download;
    /// a copy that cannot replace itself opens the download page.
    pub fn update_now(&mut self, tx: &mut rune::Tx) {
        let (version, page) = (self.update.version().to_string(), self.update.page());
        if self.update.busy() || version.is_empty() || self.phase == Phase::Running {
            return;
        }
        if matches!(&self.update, Up::Ready { kind, .. } if kind == "manual") {
            let _ = tx.open_url(&page);
            return;
        }
        let Some(h) = self.handle.clone() else { return };
        self.update = Up::Downloading { version, page, frac: 0.0 };
        std::thread::spawn(move || {
            update::install(|l| h.update(move |s, tx| s.update_line(l, tx)));
        });
    }

    pub fn update_line(&mut self, l: update::Line, tx: &mut rune::Tx) {
        let (version, page) = (self.update.version().to_string(), self.update.page());
        match l.state.as_str() {
            "downloading" => {
                let frac = if l.total > 0 { (l.bytes as f64 / l.total as f64).clamp(0.0, 1.0) as f32 } else { 0.0 };
                self.update = Up::Downloading { version, page, frac };
            }
            "installing" => self.update = Up::Installing { version },
            "ready" => {
                self.media.stop();
                match update::launch(&l.run, &l.args) {
                    Ok(()) => tx.quit(),
                    Err(e) => self.update = Up::Failed { version, page, message: e.to_string() },
                }
            }
            "failed" => self.update = Up::Failed { version, page, message: l.message },
            _ => {}
        }
    }

    pub fn ask_login_at_launch(&mut self) {
        if self.persist && self.account == Account::None && !self.settings.youtube_only {
            self.login_open = true;
            self.login_user.focused = true;
        }
    }

    /// Signs in (or creates the account) with the name and password in the form.
    pub fn sign_in(&mut self) {
        let user = self.login_user.text.trim().to_string();
        let pass = self.login_pass.text.clone();
        if user.is_empty() || pass.is_empty() {
            self.login_error = self.lang.t("Type a name and a password.", "Escribí un nombre y una contraseña.").into();
            return;
        }
        if self.login_busy {
            return;
        }
        self.login_busy = true;
        self.login_error.clear();
        let Some(h) = self.handle.clone() else {
            self.login_busy = false;
            return;
        };
        std::thread::spawn(move || {
            let r = account::check(&user, &pass);
            h.update(move |s, _| s.signed_in(r, user, pass));
        });
    }

    pub fn signed_in(&mut self, r: Check, user: String, pass: String) {
        self.login_busy = false;
        let l = self.lang;
        match r {
            Check::Ok => {
                if let Err(e) = account::save(&user, &pass) {
                    // It works for this session; it is asked again at the next launch.
                    self.login_error = format!("{}: {e}", l.t("Signed in, but the password could not be saved", "Entraste, pero no se pudo guardar la contraseña"));
                } else {
                    self.login_error.clear();
                }
                self.settings.user = user.clone();
                if self.persist {
                    self.settings.save();
                }
                self.account = Account::App(user, pass);
                self.login_pass.replace_text("");
                self.login_open = false;
                self.login_problem = false;
            }
            Check::WrongPassword => self.login_error = l.t("That name is taken, or the password is wrong.", "Ese nombre ya existe o la contraseña es incorrecta.").into(),
            Check::BadName => self.login_error = l.t("Soulseek does not accept that name: up to 30 letters, numbers or symbols, no accents.", "Soulseek no acepta ese nombre: hasta 30 letras, números o símbolos, sin tildes.").into(),
            Check::ServerFull => self.login_error = l.t("The Soulseek server is full. Try again later.", "El servidor de Soulseek está lleno. Probá más tarde.").into(),
            Check::Error(e) => self.login_error = format!("{} {e}", l.t("Cannot reach Soulseek:", "No se puede conectar con Soulseek:")),
        }
    }

    pub fn sign_out(&mut self) {
        if let Account::App(u, _) = &self.account {
            account::forget(u);
        }
        self.settings.user.clear();
        if self.persist {
            self.settings.save();
        }
        self.account = if self.persist { account::current("") } else { Account::None };
        self.login_user.replace_text("");
    }

    pub fn set_lang(&mut self, setting: &str) {
        self.settings.lang = setting.to_string();
        self.lang = Lang::from_setting(setting);
    }

    // ---------------------------------------------------------------- questions

    /// Tracks that wait for "download again" or "skip".
    pub fn asking(&self) -> usize {
        self.count(TState::Have)
    }

    /// The answer for track `i`: download it again, or skip it.
    pub fn decide(&mut self, i: usize, again: bool) {
        let Some(t) = self.tracks.get_mut(i) else { return };
        if t.state != TState::Have {
            return;
        }
        t.state = if again { TState::Queued } else { TState::Skipped };
        self.after_answer(again);
    }

    pub fn decide_all(&mut self, again: bool) {
        for t in &mut self.tracks {
            if t.state == TState::Have {
                t.state = if again { TState::Queued } else { TState::Skipped };
            }
        }
        self.after_answer(again);
    }

    fn after_answer(&mut self, again: bool) {
        if again || self.asking() == 0 {
            self.countdown = None;
        }
        self.next_step();
    }

    /// Seconds Soulseek has sent nothing while tracks still wait to be searched, or None. Soulseek
    /// allows only 34 searches every 220 s (more gets the account banned for 30 minutes), so long
    /// lists pause; the pause is seen from the silence.
    pub fn soulseek_wait(&self) -> Option<f64> {
        if self.phase != Phase::Running || self.stopping || self.stage != "soulseek" || self.downloading() {
            return None;
        }
        if !self.tracks.iter().any(|t| t.in_run && matches!(t.state, TState::Pending | TState::Searching) && !t.choosing(self.manual)) {
            return None;
        }
        let quiet = self.now - self.last_progress;
        (quiet >= 20.0).then_some(quiet)
    }

    /// Seconds left on the countdown.
    pub fn countdown_left(&self) -> Option<f64> {
        self.countdown.map(|(left, _)| left.max(0.0))
    }

    /// The window got or lost focus. Back in front, the user gets a few seconds at least.
    pub fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
        if !focused {
            // A hover play stops when the window goes to the back.
            self.stop_hover();
        }
        if let (true, Some((left, _))) = (focused, self.countdown.as_mut()) {
            *left = left.max(4.0);
        }
    }

    // ---------------------------------------------------------------- picks

    /// Downloads candidate `cand` for track `i`, or (None) takes it from YouTube Music.
    pub fn pick(&mut self, i: usize, cand: Option<u32>) {
        let Some(t) = self.tracks.get_mut(i) else { return };
        if !t.in_run || matches!(t.state, TState::Done | TState::Missing | TState::Failed | TState::YtSearch | TState::YtDownload) {
            return;
        }
        if cand.is_some() && cand == t.cand {
            return;
        }
        if let Some(r) = self.run.as_mut() {
            r.pick(i, cand);
            // Shown at once; the backend's events follow.
            t.cand = cand;
            if cand.is_none() {
                t.state = TState::Failed;
            }
        }
    }

    /// Manual mode: the best file for every track that waits for a pick. A track whose files
    /// all failed goes to YouTube Music (when the fallback is on), so nothing is left waiting.
    pub fn pick_best_for_all(&mut self) {
        let fallback = self.settings.fallback;
        let picks: Vec<(usize, Option<u32>)> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.choosing(self.manual))
            .filter_map(|(i, t)| match t.cands.iter().find(|c| !c.failed) {
                Some(c) => Some((i, Some(c.id))),
                None if fallback => Some((i, None)),
                None => None,
            })
            .collect();
        for (i, id) in picks {
            self.pick(i, id);
        }
    }

    pub fn save_settings(&mut self) {
        if self.persist {
            self.settings.save();
        }
    }

    /// The file of track `i` that can play now: the mp3, the one already in the folder, or the
    /// part of a Soulseek download that is on disk.
    pub fn playable(&self, i: usize) -> Option<String> {
        let t = self.tracks.get(i).filter(|t| !t.gone)?;
        if !t.path.is_empty() && !t.path.starts_with("demo://") {
            return Some(t.path.clone());
        }
        if !t.have.is_empty() && !t.have.starts_with("demo://") {
            return Some(t.have.clone());
        }
        if t.previewable() && matches!(t.state, TState::Downloading | TState::Done) && self.media.growing(&t.part).is_some_and(|g| g.complete() || g.playable() >= 2.0) {
            return Some(t.part.clone());
        }
        None
    }

    /// The mouse came over track `i` (`true`) or left it. With hover play on, it plays from
    /// where it was left, and pauses when the mouse leaves (not while its details are open).
    pub fn hover_track(&mut self, i: usize, on: bool) {
        if !self.settings.hover_play || self.demo {
            return;
        }
        if on {
            let Some(path) = self.playable(i) else { return };
            self.media.hover(&path, true);
            self.hover_started = Some(i);
        } else if self.hover_started == Some(i) {
            if self.open.as_deref() == Some(format!("c{i}").as_str()) {
                return;
            }
            self.stop_hover();
        }
    }

    /// Pauses what a hover started.
    pub fn stop_hover(&mut self) {
        if self.hover_started.take().is_some() {
            self.media.pause();
        }
    }

    /// PLAY: ON CLICK / ON HOVER. Turning it off pauses what a hover started; turning it on the
    /// first time says how it works.
    pub fn set_hover_play(&mut self, on: bool) {
        if self.settings.hover_play == on {
            return;
        }
        self.settings.hover_play = on;
        if on {
            let hint = self.lang.t("Move the mouse over a song to hear it. Space pauses.", "Pasá el mouse por una canción para oírla. Espacio pausa.").to_string();
            self.push_note(Level::Info, hint, String::new(), None);
        } else {
            self.stop_hover();
        }
        self.save_settings();
    }

    /// The track whose file plays (or is loaded in the player).
    pub fn playing_track(&self) -> Option<usize> {
        let st = self.media.status();
        if st.path.is_empty() {
            return None;
        }
        self.tracks.iter().position(|t| t.path == st.path || (!t.part.is_empty() && t.part == st.path) || (!t.have.is_empty() && t.have == st.path))
    }

    /// Tracks that wait for a pick.
    pub fn choosing(&self) -> usize {
        self.tracks.iter().filter(|t| t.choosing(self.manual)).count()
    }

    // ---------------------------------------------------------------- details

    /// Opens the details of `key`, or closes them when they are open.
    pub fn toggle_open(&mut self, key: String) {
        self.open = if self.open.as_deref() == Some(key.as_str()) { None } else { Some(key) };
    }

    pub fn detail_of(&self, key: &str) -> Option<Detail> {
        if let Some(i) = key.strip_prefix('c').and_then(|s| s.parse::<usize>().ok()) {
            return self.tracks.get(i).map(|t| self.detail(t));
        }
        let (sid, j) = key.strip_prefix('h')?.split_once(':')?;
        let s = self.history.sessions.iter().find(|s| s.id == sid)?;
        let t = s.tracks.get(j.parse::<usize>().ok()?)?;
        Some(Detail::from_saved(t, if s.kind == "playlist" { "" } else { &s.cover }, self.lang))
    }

    fn detail(&self, t: &Track) -> Detail {
        let pct = if t.total > 0 { t.bytes * 100 / t.total } else { 0 };
        let l = self.lang;
        let status = match t.state {
            _ if t.gone => l.t("FILE DELETED", "ARCHIVO BORRADO").into(),
            _ if t.choosing(self.manual) => l.t("PICK A FILE BELOW", "ELEGÍ UN ARCHIVO ABAJO").into(),
            TState::Pending => l.t("WAITING", "ESPERANDO").into(),
            TState::Searching => l.t("SEARCHING SOULSEEK", "BUSCANDO EN SOULSEEK").into(),
            TState::Downloading => format!("{} {pct}%", l.t("DOWNLOADING", "DESCARGANDO")),
            TState::Done => l.t("DOWNLOADED", "DESCARGADA").into(),
            TState::Failed => l.t("NOT ON SOULSEEK", "NO ESTÁ EN SOULSEEK").into(),
            TState::YtSearch => l.t("SEARCHING YOUTUBE MUSIC", "BUSCANDO EN YOUTUBE MUSIC").into(),
            TState::YtDownload => l.t("DOWNLOADING FROM YOUTUBE", "DESCARGANDO DE YOUTUBE").into(),
            TState::Missing => l.t("NOT FOUND", "NO ENCONTRADA").into(),
            TState::Have => l.t("ALREADY IN YOUR FOLDER", "YA ESTÁ EN TU CARPETA").into(),
            TState::Queued => l.t("WILL DOWNLOAD AGAIN", "SE VA A DESCARGAR DE NUEVO").into(),
            TState::Skipped => l.t("ALREADY IN YOUR FOLDER · SKIPPED", "YA ESTÁ EN TU CARPETA · SALTEADA").into(),
        };
        let path = if t.gone {
            String::new()
        } else if !t.path.is_empty() {
            t.path.clone()
        } else if !t.have.is_empty() {
            t.have.clone()
        } else if t.previewable() && matches!(t.state, TState::Downloading | TState::Done) {
            // The preview: the file as it downloads.
            t.part.clone()
        } else {
            String::new()
        };
        let size = if t.total > 0 { t.total } else { std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) };
        let preview = !path.is_empty() && path == t.part;
        let finished = if t.state == TState::Downloading { history::now() } else { t.finished };
        Detail {
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            duration: t.duration,
            status,
            source: if t.youtube { "youtube" } else if t.peer.is_empty() { "" } else { "soulseek" }.into(),
            peer: t.peer.clone(),
            url: t.url.clone(),
            bitrate: t.bitrate,
            size: if t.state == TState::Downloading { t.bytes } else { size },
            path,
            started: t.started,
            finished,
            cover: if self.kind == "playlist" { String::new() } else { self.cover.clone() },
            moved: false,
            bad: t.state == TState::Missing || t.gone,
            preview,
        }
    }

    // ---------------------------------------------------------------- clock

    /// Samples the download speed, runs the countdown (and moves a demo run). True when
    /// something changed.
    pub fn tick(&mut self, now: f64) -> bool {
        self.now = now;
        // Explore's player: at the end of a song, the next one of its list.
        if self.explore.song().is_some() {
            let st = self.media.status();
            if self.explore.ended(&st.path, st.playing, st.buffering, st.pos) {
                self.explore_step(1);
            }
        }
        // A long gap (the app was asleep) counts as a short one.
        let dt = (now - self.last_tick).clamp(0.0, 0.25);
        self.last_tick = now;
        let mut changed = self.sync_custom_links();
        if let Some((left, _)) = self.countdown.as_mut() {
            changed = true;
            if self.focused {
                *left -= dt;
            }
            if *left <= 0.0 {
                self.decide_all(false);
            }
        }
        if let Some(t0) = self.demo_t0 {
            if self.phase == Phase::Running {
                self.demo_step(now - t0);
                return true;
            }
            self.demo_t0 = None;
        }
        let dt = now - self.speed_t;
        if dt < 0.5 {
            return changed;
        }
        self.speed_t = now;
        let inst = self.speed_bytes as f32 / dt as f32;
        self.speed_bytes = 0;
        let old = self.speed;
        self.speed = if inst > 0.0 { self.speed * 0.4 + inst * 0.6 } else { self.speed * 0.7 };
        if self.speed < 1000.0 {
            self.speed = 0.0;
        }
        changed || (old - self.speed).abs() > 1.0
    }

    /// The scripted demo run at `e` seconds after its start.
    fn demo_step(&mut self, e: f64) {
        let hash = |i: usize| ((i as f64 * 12.9898).sin() * 43758.5453).fract().abs();
        if e < 0.9 {
            self.stage = "spotify".into();
            self.last_log = "Reading Spotify metadata...".into();
            return;
        }
        if self.tracks.is_empty() {
            self.name = "Fiesta 2005".into();
            self.kind = "playlist".into();
            self.tracks = crate::DEMO.iter().map(|(a, t)| Track { duration: 180 + (hash(t.len()) * 90.0) as u32, ..Track::new(a, t) }).collect();
            for (i, t) in self.tracks.iter_mut().enumerate() {
                if crate::DEMO_HAVE.contains(&i) {
                    t.state = TState::Have;
                    t.have = format!("demo://{i}");
                } else {
                    t.in_run = true;
                }
            }
            self.stage = "soulseek".into();
        }
        let n = self.tracks.len();
        let mut rate = 0.0;
        let mut last_end = 0.0f64;
        let now = history::now();
        for i in 0..n {
            if !self.tracks[i].in_run {
                continue;
            }
            let search = 1.2 + i as f64 * 0.06;
            let start = 3.4 + i as f64 * 0.3;
            let dur = 1.0 + hash(i) * 1.4;
            let total = 6_000_000 + (hash(i + 7) * 4_000_000.0) as u64;
            let failed = i == 23 || i == 31;
            let yt = i == 9 || i == 23;
            let t = &mut self.tracks[i];
            t.total = total;
            let end = start + dur;
            last_end = last_end.max(end + if failed { 2.5 } else { 0.0 });
            let st = if e < search {
                TState::Pending
            } else if e < start {
                TState::Searching
            } else if failed {
                if e < start + 0.8 { TState::Failed } else if i == 31 && e > start + 1.6 { TState::Missing } else if e < start + 1.6 { TState::YtSearch } else if e < start + 2.5 { TState::YtDownload } else { TState::Done }
            } else if e < end {
                TState::Downloading
            } else {
                TState::Done
            };
            if st != t.state && matches!(st, TState::Downloading | TState::YtDownload) {
                t.started = now;
            }
            if st != t.state && st == TState::Done {
                t.finished = now;
                t.path = format!("demo://{i}");
            }
            t.state = st;
            t.youtube = yt || failed;
            t.bitrate = 320;
            t.peer = if t.youtube { "YouTube Music".into() } else { ["zwem", "xXdj_nico", "rodiganhomelab", "hfegetude", "djcotter"][i % 5].into() };
            if t.state == TState::Downloading {
                let p = ((e - start) / dur).clamp(0.0, 1.0);
                t.bytes = (total as f64 * p) as u64;
                rate += total as f64 / dur;
            } else if t.state == TState::Done {
                t.bytes = total;
            }
            if t.state == TState::Downloading || t.state == TState::Searching {
                self.last_log = format!("[{:03}] SongJob: {}: {} - {}", i + 3, if t.state == TState::Searching { "searching" } else { "downloading" }, t.artist, t.title);
            }
        }
        // Shown at a believable Soulseek speed.
        self.speed = rate as f32 / 22.0;
        if e > last_end {
            self.stage = "convert".into();
            let k = ((e - last_end) / 1.6 * n as f64) as usize;
            self.convert = (k.min(n), n);
            self.last_log = format!("Normalizing to mp3 {}kbps...", self.settings.bitrate);
            if e > last_end + 1.8 {
                self.demo_t0 = None;
                self.files = self.count(TState::Done);
                self.out_dir = self.settings.dir.clone();
                self.stage = "done".into();
                self.run_ended();
            }
        }
    }

    pub fn count(&self, st: TState) -> usize {
        self.tracks.iter().filter(|t| t.state == st).count()
    }

    /// Tracks with nothing more to do in this session.
    pub fn finished(&self) -> usize {
        self.tracks.iter().filter(|t| matches!(t.state, TState::Done | TState::Missing | TState::Skipped | TState::Have)).count()
    }

    pub fn downloading(&self) -> bool {
        self.tracks.iter().any(|t| matches!(t.state, TState::Downloading | TState::YtDownload))
    }

    /// Overall progress, 0 to 1: the tracks of this run, then the conversion.
    pub fn progress(&self) -> f32 {
        if self.phase == Phase::Done {
            return 1.0;
        }
        let run: Vec<&Track> = self.tracks.iter().filter(|t| t.in_run).collect();
        if run.is_empty() {
            return if self.tracks.is_empty() { 0.0 } else { 1.0 };
        }
        let tracks = run.iter().map(|t| t.progress()).sum::<f32>() / run.len() as f32;
        let conv = if self.convert.1 > 0 { self.convert.0 as f32 / self.convert.1 as f32 } else { 0.0 };
        if self.stage == "convert" { 0.9 + 0.1 * conv } else { tracks * 0.9 }
    }

    /// The peers that send files now, newest first, without repeats.
    pub fn peers(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for t in self.tracks.iter().rev() {
            if matches!(t.state, TState::Downloading | TState::YtDownload) && !t.peer.is_empty() && !out.contains(&t.peer.as_str()) {
                out.push(&t.peer);
            }
        }
        out
    }

    /// Headline effect data: `[word, wobble, glitch, 0]`. Spanish words follow the English ones.
    pub fn headline(&self) -> [f32; 4] {
        let mut d = self.headline_en();
        if self.lang.es() {
            d[0] += gfx::WORDS_PER_LANG as f32;
        }
        d
    }

    fn headline_en(&self) -> [f32; 4] {
        match self.phase {
            _ if self.in_explore() => [gfx::W_EXPLORE, 0.0, 0.0, 0.0],
            Phase::Idle => {
                let has_text = !self.link.text.trim().is_empty();
                let ok = self.link_url().is_some();
                let glitch = if has_text && !ok { 0.35 } else { 0.0 };
                [gfx::W_PASTE, if ok { 1.0 } else { 0.0 }, glitch, 0.0]
            }
            Phase::Running => {
                let running = self.tracks.iter().any(|t| t.in_run || t.state == TState::Queued);
                match self.stage.as_str() {
                    "convert" if running => [gfx::W_CONVERTING, 0.4, 0.25, 0.0],
                    _ if !self.tracks.is_empty() && !running && self.asking() > 0 => [gfx::W_HAVE, 0.3, 0.1, 0.0],
                    _ if self.downloading() || self.count(TState::Done) > 0 => [gfx::W_DOWNLOADING, 0.45, 0.12, 0.0],
                    _ => [gfx::W_SEARCHING, 0.6, 0.45, 0.0],
                }
            }
            Phase::Done => [gfx::W_DONE, 0.0, 0.0, 0.0],
            Phase::Failed => [gfx::W_FAILED, 0.2, 0.6, 0.0],
        }
    }

    /// Progress bar effect data: `[fill, speed, peers sending (0 to 4), tracks done]`.
    pub fn bar(&self) -> [f32; 4] {
        let speed = (self.speed / 2_500_000.0).clamp(0.0, 1.0);
        let peers = if self.phase == Phase::Running { self.peers().len().min(4) as f32 } else { 0.0 };
        [self.progress(), speed, peers, self.count(TState::Done) as f32]
    }
}

/// A sortable id from the clock: "20261107-153012-123".
fn session_id() -> String {
    let t = history::now();
    let secs = t as i64;
    let ms = ((t - secs as f64) * 1000.0) as i64;
    // Days since 1970 to a date (UTC), without a date library.
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil(days);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}-{ms:03}", rem / 3600, rem / 60 % 60, rem % 60)
}

/// Days since 1970-01-01 to (year, month, day). From Howard Hinnant's `civil_from_days`.
pub fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Accepts `open.spotify.com/{playlist,album,track}/…` (with or without the scheme or an intl
/// prefix) and `spotify:{playlist,album,track}:…`. Returns the trimmed link.
pub fn spotify_link(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return None;
    }
    if let Some(rest) = t.strip_prefix("spotify:") {
        let mut it = rest.split(':');
        let (kind, id) = (it.next()?, it.next()?);
        // The backend reads web links, so give it one.
        return (matches!(kind, "playlist" | "album" | "track") && !id.is_empty()).then(|| format!("https://open.spotify.com/{kind}/{id}"));
    }
    let rest = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(t);
    let rest = rest.strip_prefix("open.spotify.com/")?;
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let mut kind = parts.next()?;
    if kind.starts_with("intl-") {
        kind = parts.next()?;
    }
    let id = parts.next()?.split('?').next()?;
    if matches!(kind, "playlist" | "album" | "track") && id.len() >= 10 && id.chars().all(|c| c.is_ascii_alphanumeric()) {
        Some(if t.starts_with("http") { t.to_string() } else { format!("https://{t}") })
    } else {
        None
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_links() {
        assert!(spotify_link("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M").is_some());
        assert!(spotify_link("  https://open.spotify.com/intl-es/album/4aawyAB9vmqN3uQ7FjRGTy?si=x ").is_some());
        assert_eq!(spotify_link("open.spotify.com/track/4aawyAB9vmqN3uQ7FjRGTy").unwrap(), "https://open.spotify.com/track/4aawyAB9vmqN3uQ7FjRGTy");
        assert_eq!(spotify_link("spotify:track:4aawyAB9vmqN3uQ7FjRGTy").unwrap(), "https://open.spotify.com/track/4aawyAB9vmqN3uQ7FjRGTy");
        assert!(spotify_link("https://open.spotify.com/artist/4aawyAB9vmqN3uQ7FjRGTy").is_none());
        assert!(spotify_link("https://example.com/playlist/4aawyAB9vmqN3uQ7FjRGTy").is_none());
        assert!(spotify_link("hello").is_none());
    }

    #[test]
    fn a_real_run_ends_done_with_every_track_placed() {
        let mut s = State::new(None);
        s.phase = Phase::Running;
        for line in include_str!("../tests/fixtures/real-run.jsonl").lines() {
            s.apply(backend::parse(line).unwrap());
        }
        assert_eq!(s.phase, Phase::Done);
        assert_eq!(s.tracks.len(), 3);
        assert_eq!(s.count(TState::Done), 3);
        assert!(s.tracks[2].youtube, "the third track came from YouTube");
        assert_eq!(s.files, 3);
        assert_eq!(s.progress(), 1.0);
    }

    #[test]
    fn progress_grows_with_bytes() {
        let mut s = State::new(None);
        s.phase = Phase::Running;
        let lines: Vec<&str> = include_str!("../tests/fixtures/real-run.jsonl").lines().collect();
        let mut last = 0.0;
        for line in &lines[..lines.len() - 10] {
            s.apply(backend::parse(line).unwrap());
            let p = s.progress();
            assert!(p + 1e-6 >= last || s.stage == "convert", "progress went back: {last} -> {p}");
            last = p;
        }
        assert!(last > 0.5);
    }

    #[test]
    fn tracks_you_have_wait_for_an_answer_then_download_again() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        // The user already has "Only Time".
        let dir = std::env::temp_dir().join(format!("spotseek-ask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Enya - Only Time.mp3"), b"x").unwrap();
        *s.library.lock().unwrap() = Some(Library::scan(&History::default(), dir.to_str().unwrap()));
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"album","tracks":[{"artist":"Enya","title":"Only Time"},{"artist":"Enya","title":"Wild Child"}]}"#));
        assert_eq!(s.tracks[0].state, TState::Have);
        assert!(!s.tracks[0].in_run && s.tracks[1].in_run);
        s.apply(ev(r#"{"ev":"track","i":1,"state":"done","source":"soulseek","peer":"zwem"}"#));
        s.apply(ev(r#"{"ev":"result","files":1,"dir":"/out"}"#));
        // The run is over, but the question is open: no poster yet, a countdown instead.
        assert_eq!(s.phase, Phase::Running);
        assert!(s.countdown.is_some());
        // No focus, no countdown: nothing is skipped behind the user's back.
        s.set_focus(false);
        for k in 1..200 {
            s.tick(k as f64);
        }
        assert_eq!(s.tracks[0].state, TState::Have);
        s.set_focus(true);
        s.decide(0, true);
        assert_eq!(s.tracks[0].state, TState::Pending, "queued for the follow-up run");
        assert!(s.countdown.is_none());
        // The follow-up run: same list, only track 0.
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"album","tracks":[{"artist":"Enya","title":"Only Time"},{"artist":"Enya","title":"Wild Child"}]}"#));
        assert!(s.tracks[0].in_run && !s.tracks[1].in_run);
        assert_eq!(s.tracks[1].state, TState::Done, "the first run's result stays");
        s.apply(ev(r#"{"ev":"track","i":0,"state":"done","source":"soulseek"}"#));
        s.apply(ev(r#"{"ev":"file","i":0,"path":"/out/Only Time (1).mp3"}"#));
        s.apply(ev(r#"{"ev":"result","files":1,"dir":"/out"}"#));
        assert_eq!(s.phase, Phase::Done);
        assert_eq!(s.files, 2);
        assert_eq!(s.tracks[0].path, "/out/Only Time (1).mp3");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unanswered_questions_are_skipped_after_the_countdown() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        let dir = std::env::temp_dir().join(format!("spotseek-skip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Enya - Only Time.mp3"), b"x").unwrap();
        *s.library.lock().unwrap() = Some(Library::scan(&History::default(), dir.to_str().unwrap()));
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"track","tracks":[{"artist":"Enya","title":"Only Time"}]}"#));
        s.apply(ev(r#"{"ev":"result","dir":"/out"}"#));
        assert_eq!(s.countdown.map(|c| c.1), Some(ASK_ALL_SECS), "everything is already there: the long countdown");
        let mut t = 0.0;
        while s.phase == Phase::Running && t < 60.0 {
            t += 0.1;
            s.tick(t);
        }
        assert_eq!(s.phase, Phase::Done);
        assert!(t >= ASK_ALL_SECS - 0.5, "skipped after {t} s");
        assert_eq!(s.tracks[0].state, TState::Skipped);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stop_keeps_finished_tracks_and_ends_on_the_poster() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"playlist","tracks":[{"artist":"A","title":"One"},{"artist":"B","title":"Two"}]}"#));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"done","source":"soulseek"}"#));
        // STOP pressed while the backend runs: it converts what is done, then sends a result.
        s.stopping = true;
        s.apply(ev(r#"{"ev":"file","i":0,"path":"/out/One.mp3"}"#));
        s.apply(ev(r#"{"ev":"result","files":1,"dir":"/out","stopped":true}"#));
        assert_eq!(s.phase, Phase::Done, "the poster shows");
        assert!(s.stopped_early && !s.stopping);
        assert_eq!(s.tracks[0].path, "/out/One.mp3");
        assert_eq!(s.tracks[1].state, TState::Missing);
    }

    #[test]
    fn a_quiet_soulseek_shows_the_wait() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"playlist","tracks":[{"artist":"A","title":"One"},{"artist":"B","title":"Two"}]}"#));
        s.apply(ev(r#"{"ev":"phase","phase":"soulseek"}"#));
        s.tick(5.0);
        assert!(s.soulseek_wait().is_none(), "not after 5 s");
        s.tick(30.0);
        assert!(s.soulseek_wait().is_some_and(|q| q >= 20.0));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"searching"}"#));
        assert!(s.soulseek_wait().is_none(), "progress clears it");
    }

    #[test]
    fn candidates_picks_and_the_preview_file() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"playlist","manual":true,"tracks":[{"artist":"A","title":"One","duration":200}]}"#));
        assert!(s.manual);
        s.apply(ev(r#"{"ev":"track","i":0,"state":"searching"}"#));
        assert_eq!(s.choosing(), 0, "nothing to pick yet");
        s.apply(ev(r#"{"ev":"candidates","i":0,"settled":true,"cands":[{"id":4,"user":"zwem","file":"One.mp3","ext":"mp3","size":8000000,"bitrate":320,"duration":201,"free":true,"speed":900000,"queue":0,"fit":100,"score":170.0}]}"#));
        assert_eq!(s.choosing(), 1);
        assert_eq!(s.tracks[0].cands[0].user, "zwem");
        // The engine starts the picked file: its growing file is the preview.
        s.apply(ev(r#"{"ev":"track","i":0,"state":"downloading","peer":"zwem","source":"soulseek","total":8000000,"path":"/work/0-4.mp3","format":"mp3","cand":4}"#));
        assert_eq!(s.choosing(), 0);
        assert!(s.tracks[0].previewable());
        let g = s.media.growing("/work/0-4.mp3").unwrap();
        assert_eq!((g.total, g.secs), (8_000_000, 201.0), "the length of the file, not Spotify's");
        s.apply(ev(r#"{"ev":"bytes","i":0,"bytes":4000000,"total":8000000}"#));
        let d = s.detail_of("c0").unwrap();
        assert_eq!(d.path, "/work/0-4.mp3");
        assert!(d.preview);
        assert!((s.media.growing("/work/0-4.mp3").unwrap().playable() - 97.0).abs() < 3.0);
        s.apply(ev(r#"{"ev":"track","i":0,"state":"done","source":"soulseek","peer":"zwem","cand":4}"#));
        assert!(s.media.growing("/work/0-4.mp3").unwrap().complete());
        s.apply(ev(r#"{"ev":"file","i":0,"path":"/out/A - One.mp3","bitrate":320}"#));
        let d = s.detail_of("c0").unwrap();
        assert_eq!(d.path, "/out/A - One.mp3");
        assert!(!d.preview);
    }

    #[test]
    fn a_failed_file_goes_back_to_searching_and_youtube_files_have_no_preview() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"playlist","tracks":[{"artist":"A","title":"One","duration":200}]}"#));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"downloading","total":8000000,"path":"/work/0-1.mp3","format":"mp3","cand":1}"#));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"searching"}"#));
        assert_eq!(s.tracks[0].cand, None);
        assert!(!s.tracks[0].previewable());
        s.apply(ev(r#"{"ev":"track","i":0,"state":"yt_download","source":"youtube"}"#));
        assert!(s.detail_of("c0").unwrap().path.is_empty());
    }

    #[test]
    fn a_youtube_upload_is_downloaded_only_as_that_video() {
        use crate::explore::Item;
        let s = State::new(None);
        let h = History { sessions: vec![crate::history::Session { tracks: vec![
            SavedTrack { artist: "Bicep".into(), title: "Glue".into(), id: "2aJDlirz6v2a4HREki98cP".into(), state: "done".into(), path: file!().into(), ..Default::default() },
            SavedTrack { artist: "Bicep".into(), title: "Glue (Night Edit)".into(), id: "upload00001".into(), state: "done".into(), path: file!().into(), ..Default::default() },
        ], ..Default::default() }] };
        *s.have.lock().unwrap() = Some(Library::scan(&h, "/nonexistent"));
        let yt = |id: &str, title: &str, note: &str| Item { kind: "track".into(), uri: format!("youtube:video:{id}"), title: title.into(), subtitle: "Bicep".into(), note: note.into(), source: "youtube".into(), ..Default::default() };
        assert!(s.have_item(&yt("lXc8EHmFXOM", "Glue", "")).is_some(), "the song of the release is the Spotify song");
        assert!(s.have_item(&yt("upload00002", "Glue", "video")).is_none(), "an upload with the same names can be another version");
        assert!(s.have_item(&yt("upload00001", "Something else", "video")).is_some(), "the video that was downloaded");
    }

    /// A real file goes to the trash (run by hand: it leaves a small file in the trash).
    #[test]
    #[ignore]
    fn a_deleted_file_goes_to_the_trash() {
        let p = std::env::temp_dir().join(format!("spotseek-delete-test-{}.mp3", std::process::id()));
        std::fs::write(&p, b"x").unwrap();
        to_trash(&p.to_string_lossy()).unwrap();
        assert!(!p.exists());
    }

    /// DELETE has two steps, and after YES the app forgets the file everywhere.
    #[test]
    fn delete_asks_first_then_the_file_is_forgotten() {
        let mut s = State::new(None);
        let path = "/music/A - One.mp3";
        *s.have.lock().unwrap() = Some(Library::with_ids(&[("id1", path), ("id2", "/music/B - Two.mp3")]));
        s.tracks = vec![Track { state: TState::Done, path: path.into(), id: "id1".into(), ..Track::new("A", "One") }];
        let song = |p: &str| crate::explore::Song { path: p.into(), ..Default::default() };
        s.explore.cue(Arc::new(vec![song(path), song("/music/B - Two.mp3")]), 1);
        s.ask_delete(path);
        assert_eq!(s.confirm_delete.as_deref(), Some(path));
        assert!(s.have_track("spotify:track:id1", "A", "One").is_some(), "nothing is deleted before YES");
        s.confirm_delete = None;
        assert!(s.have_track("spotify:track:id1", "A", "One").is_some(), "NO keeps the file");
        s.ask_delete(path);
        s.delete_file(path);
        assert!(s.confirm_delete.is_none());
        assert!(s.have_track("spotify:track:id1", "A", "One").is_none());
        assert!(s.have_track("spotify:track:id2", "B", "Two").is_some());
        assert!(s.tracks[0].gone && s.playable(0).is_none());
        s.dl_uri = "spotify:album:4m2880jivSbbyEGAKfITCa".into();
        s.phase = Phase::Running;
        assert_eq!(s.dl_state("spotify:track:id1", ""), Dl::None, "a deleted song can be downloaded again");
        s.dl_uri.clear();
        s.phase = Phase::Idle;
        let d = s.detail_of("c0").unwrap();
        assert!(d.path.is_empty() && d.bad && d.status == "FILE DELETED");
        // The other song of the player's list is still the one in the player.
        assert_eq!(s.explore.queue.len(), 1);
        assert_eq!(s.explore.song().map(|x| x.path.as_str()), Some("/music/B - Two.mp3"));
        s.delete_file("/music/B - Two.mp3");
        assert!(s.explore.song().is_none(), "the player closes when its song is deleted");
    }

    /// DOWNLOAD in Explore: Explore stays, the songs show their state, nothing is asked, and
    /// a second item waits for the first.
    #[test]
    fn a_download_from_explore_stays_there_and_the_next_one_waits() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.set_tab(true);
        *s.have.lock().unwrap() = Some(Library::default());
        *s.library.lock().unwrap() = Some(Library::with_ids(&[("id2", "/music/B - Two.mp3")]));
        s.explore_download("spotify:album:4m2880jivSbbyEGAKfITCa");
        assert!(s.phase == Phase::Running && s.in_explore() && s.dl_uri == "spotify:album:4m2880jivSbbyEGAKfITCa");
        s.explore_download("spotify:track:0dEIca2nhcxDUV8C5QkPYb");
        s.explore_download("spotify:track:0dEIca2nhcxDUV8C5QkPYb");
        s.explore_download("spotify:album:4m2880jivSbbyEGAKfITCa");
        assert_eq!(s.dl_queue.len(), 1, "an item waits once, and the one that runs does not wait");
        // Before the list comes, the songs of that album wait, and so does the queued song.
        assert_eq!(s.dl_state("spotify:track:id1", "spotify:album:4m2880jivSbbyEGAKfITCa"), Dl::Queued);
        assert_eq!(s.dl_state("spotify:track:0dEIca2nhcxDUV8C5QkPYb", ""), Dl::Queued);
        assert_eq!(s.dl_state("spotify:track:id1", "spotify:album:1DFixLWuPkv3KT3TnV35m3"), Dl::None);
        assert_eq!(s.dl_state("spotify:album:4m2880jivSbbyEGAKfITCa", ""), Dl::Job(0, 0));
        s.apply(ev(r#"{"ev":"collection","name":"Album","kind":"album","artist":"A","tracks":[{"artist":"A","title":"One","duration":200,"id":"id1"},{"artist":"B","title":"Two","duration":200,"id":"id2"},{"artist":"C","title":"Three","duration":200,"id":"id3"}]}"#));
        // The song that is there already is left out, with no question.
        assert_eq!(s.tracks[1].state, TState::Skipped);
        assert!(s.asking() == 0 && !s.needs_you());
        s.apply(ev(r#"{"ev":"track","i":0,"state":"searching"}"#));
        assert_eq!(s.dl_state("spotify:track:id1", ""), Dl::Searching);
        s.apply(ev(r#"{"ev":"track","i":0,"state":"downloading","peer":"p","source":"soulseek","total":1000,"path":"/w/0.mp3","format":"mp3","cand":0}"#));
        s.apply(ev(r#"{"ev":"bytes","i":0,"bytes":500,"total":1000}"#));
        assert!(matches!(s.dl_state("spotify:track:id1", ""), Dl::Loading(f) if f > 0.5 && f < 0.6));
        assert_eq!(s.dl_state("spotify:album:4m2880jivSbbyEGAKfITCa", ""), Dl::Job(1, 3));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"done","peer":"p","source":"soulseek","total":1000,"cand":0}"#));
        assert_eq!(s.dl_state("spotify:track:id1", ""), Dl::Loading(1.0), "the mp3 is made next");
        s.apply(ev(r#"{"ev":"file","i":0,"bitrate":320,"path":"/music/A - One.mp3"}"#));
        let item = crate::explore::Item { kind: "track".into(), uri: "spotify:track:id1".into(), title: "One".into(), subtitle: "A".into(), ..Default::default() };
        assert_eq!(s.have_item(&item).as_deref(), Some("/music/A - One.mp3"), "the row plays as soon as the file is there");
        s.apply(ev(r#"{"ev":"track","i":2,"state":"missing"}"#));
        assert_eq!(s.dl_state("spotify:track:id3", ""), Dl::Missing);
        // The end: the next item starts, Explore is still there, and the new file is marked.
        s.apply(ev(r#"{"ev":"result","name":"Album","count":3,"files":1,"dir":"/music"}"#));
        assert!(s.phase == Phase::Running && s.in_explore());
        assert!(s.dl_uri == "spotify:track:0dEIca2nhcxDUV8C5QkPYb" && s.dl_queue.is_empty() && s.tracks.is_empty());
        assert_eq!(s.have_item(&item).as_deref(), Some("/music/A - One.mp3"));
        // One song that was asked for downloads, also when a file with its names is there. (A
        // single with one song is an album: there the song that is there is left out.)
        *s.library.lock().unwrap() = Some(Library::with_ids(&[("0dEIca2nhcxDUV8C5QkPYb", "/music/X - Other.mp3")]));
        s.apply(ev(r#"{"ev":"collection","name":"Other","kind":"track","artist":"X","tracks":[{"artist":"X","title":"Other","duration":200,"id":"0dEIca2nhcxDUV8C5QkPYb"}]}"#));
        assert_eq!(s.tracks[0].state, TState::Pending);
        // STOP: nothing more starts, and the bar can be closed.
        s.explore_download("spotify:track:3ctALmweZBapfBdFiIVpji");
        s.explore_stop();
        assert!(s.dl_queue.is_empty() && s.phase == Phase::Done && s.in_explore());
        s.explore_dismiss();
        assert!(s.phase == Phase::Idle && s.dl_uri.is_empty());
    }

    /// With "pick the file myself" on, a session from Explore waits for the pick: the bar says
    /// so (it does not wait in silence), and the download screen is one press away.
    #[test]
    fn a_manual_pick_in_explore_asks_for_the_person() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.set_tab(true);
        s.explore_download("spotify:track:7Bxv0WL7UC6WwQpk9TzdMJ");
        s.apply(ev(r#"{"ev":"collection","name":"One","kind":"track","artist":"A","manual":true,"tracks":[{"artist":"A","title":"One","duration":200,"id":"id1"}]}"#));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"searching"}"#));
        assert!(!s.needs_you());
        s.apply(ev(r#"{"ev":"candidates","i":0,"cands":[{"id":0,"user":"u","file":"A - One.mp3","folder":"m","ext":"mp3","size":7377045,"bitrate":320,"duration":200,"free":true,"speed":2530058,"queue":0,"fit":100,"score":177.3,"eta":2}]}"#));
        assert!(s.needs_you());
        s.set_tab(false);
        assert!(!s.in_explore() && s.phase == Phase::Running, "the PASTE tab shows the download screen of the same session");
        s.set_tab(true);
        assert!(s.in_explore() && s.phase == Phase::Running && s.dl_uri == "spotify:track:7Bxv0WL7UC6WwQpk9TzdMJ");
    }

    /// A real run of the engine for a YouTube link (Explore's DOWNLOAD of a YouTube result).
    #[test]
    fn a_youtube_link_downloads_that_video() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.link = TextEdit::new("youtube:video:sle77spjLaU");
        assert_eq!(s.link_url().as_deref(), Some("https://music.youtube.com/watch?v=sle77spjLaU"));
        s.link = TextEdit::new("https://www.youtube.com/watch?v=sle77spjLaU&list=PL1");
        assert_eq!(s.link_url().as_deref(), Some("https://music.youtube.com/watch?v=sle77spjLaU"));
        s.link = TextEdit::new("https://www.youtube.com/playlist?list=PL1");
        assert_eq!(s.link_url(), None);
        s.phase = Phase::Running;
        for line in [
            r#"{"ev":"phase","phase":"youtube"}"#,
            r#"{"ev":"collection","name":"Na Na Naa","kind":"track","artist":"Tracksonix","tracks":[{"artist":"Tracksonix","title":"Na Na Naa","duration":24,"album":"Production Music Library, Vol. 2","id":"sle77spjLaU"}]}"#,
            r#"{"ev":"phase","phase":"youtube"}"#,
            r#"{"ev":"track","i":0,"state":"yt_download","peer":"YouTube Music","source":"youtube","url":"https://www.youtube.com/watch?v=sle77spjLaU"}"#,
            r#"{"ev":"track","i":0,"state":"done","peer":"YouTube Music","source":"youtube","total":383675,"url":"https://www.youtube.com/watch?v=sle77spjLaU"}"#,
            r#"{"ev":"file","i":0,"bitrate":128,"path":"/music/Tracksonix - Na Na Naa.mp3"}"#,
        ] {
            s.apply(ev(line));
        }
        let t = &s.tracks[0];
        assert!(t.youtube && t.state == TState::Done && t.path.ends_with("Na Na Naa.mp3"));
        // The history keeps the video id, so Explore marks the result as downloaded.
        assert_eq!(s.detail_of("c0").unwrap().url, "https://www.youtube.com/watch?v=sle77spjLaU");
    }

    /// A real run of the Rust engine (3 tracks): two files stayed queued and the next ones came,
    /// one track had no Soulseek files and came from YouTube.
    #[test]
    fn a_real_rust_engine_run_ends_done() {
        let mut s = State::new(None);
        s.phase = Phase::Running;
        let mut saw_preview = false;
        for line in include_str!("../tests/fixtures/real-run-rust.jsonl").lines() {
            s.apply(backend::parse(line).expect(line));
            saw_preview |= s.tracks.iter().any(|t| t.state == TState::Downloading && t.previewable());
        }
        assert!(saw_preview, "Soulseek downloads give a file to preview");
        assert_eq!(s.phase, Phase::Done);
        assert_eq!(s.count(TState::Done), 3);
        assert!(s.tracks[2].youtube);
        assert!(!s.tracks[0].youtube && s.tracks[0].cand == Some(4), "the third file of track 1 was the one");
        assert!(s.tracks.iter().all(|t| t.path.ends_with(".mp3")));
        assert!(!s.tracks[0].cands.is_empty());
    }

    #[test]
    fn best_for_all_sends_tracks_with_only_failed_files_to_youtube() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"playlist","manual":true,"tracks":[{"artist":"A","title":"One"},{"artist":"B","title":"Two"}]}"#));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"searching"}"#));
        s.apply(ev(r#"{"ev":"track","i":1,"state":"searching"}"#));
        s.apply(ev(r#"{"ev":"candidates","i":0,"cands":[{"id":1,"user":"a","ext":"mp3","size":9,"fit":100}]}"#));
        s.apply(ev(r#"{"ev":"candidates","i":1,"cands":[{"id":2,"user":"b","ext":"mp3","size":9,"fit":100,"failed":true}]}"#));
        assert_eq!(s.choosing(), 2);
        // No run (a test): pick() needs one to send, so check the choice itself.
        let fallback = s.settings.fallback;
        let chosen: Vec<Option<u32>> = s.tracks.iter().map(|t| t.cands.iter().find(|c| !c.failed).map(|c| c.id)).collect();
        assert_eq!(chosen, vec![Some(1), None]);
        assert!(fallback, "the default sends the second one to YouTube");
    }

    #[test]
    fn notes_are_worded_and_mark_a_dropped_session() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"playlist","tracks":[{"artist":"Dillom","title":"Coyote"}]}"#));
        s.apply(ev(r#"{"ev":"note","code":"offline","level":"bad","message":"relogged","line":"Soulseek: the account signed in somewhere else"}"#));
        assert!(s.soulseek_down);
        s.apply(ev(r#"{"ev":"note","code":"queued","level":"info","i":0,"peer":"zwem","count":3,"line":"zwem: queued (place 3)"}"#));
        assert_eq!(s.latest_note().unwrap().text, "Dillom – Coyote: zwem put you in a queue (place 3).");
        s.apply(ev(r#"{"ev":"note","code":"reconnected","level":"good","line":"Signed in again"}"#));
        assert!(!s.soulseek_down);
        s.apply(ev(r#"{"ev":"log","line":"technical only"}"#));
        assert_eq!(s.notes.last().unwrap().level, Level::Tech);
        assert_eq!(s.latest_note().unwrap().level, Level::Good, "the footer shows the last note for people");
        assert!(s.notes.iter().any(|n| n.level == Level::Bad && n.text.contains("somewhere else")));
    }

    #[test]
    fn hover_play_starts_pauses_and_remembers_without_sound() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"playlist","tracks":[{"artist":"A","title":"One","duration":200},{"artist":"B","title":"Two","duration":200}]}"#));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"done","source":"soulseek"}"#));
        s.apply(ev(r#"{"ev":"file","i":0,"path":"/out/A - One.mp3"}"#));
        // Off: hovering does nothing.
        s.hover_track(0, true);
        assert!(s.media.sent().is_empty());
        s.set_hover_play(true);
        assert!(s.notes.last().unwrap().text.contains("mouse"), "the first time says how it works");
        s.hover_track(1, true);
        assert!(s.media.sent().is_empty(), "a track with nothing to play stays silent");
        s.hover_track(0, true);
        assert_eq!(s.media.sent(), ["play /out/A - One.mp3 0.0"]);
        assert_eq!(s.hover_started, Some(0));
        // The silent media does not play, so fake the status, then leave.
        s.media.fake_status(crate::media::Status { path: "/out/A - One.mp3".into(), playing: true, pos: 42.0, dur: 200.0, ..Default::default() });
        s.hover_track(0, false);
        assert_eq!(s.media.sent().last().unwrap(), "pause");
        assert_eq!(s.hover_started, None);
        // Leaving into its own open details does not pause.
        s.open = Some("c0".into());
        s.hover_track(0, true);
        s.hover_track(0, false);
        assert_eq!(s.hover_started, Some(0));
        // Turning it off pauses what the hover started.
        s.set_hover_play(false);
        assert_eq!(s.hover_started, None);
        assert_eq!(s.media.sent().last().unwrap(), "pause");
    }

    #[test]
    fn the_place_a_preview_was_left_goes_to_the_mp3() {
        let ev = |line: &str| backend::parse(line).unwrap();
        let mut s = State::new(None);
        s.phase = Phase::Running;
        s.apply(ev(r#"{"ev":"collection","name":"A","kind":"playlist","tracks":[{"artist":"A","title":"One","duration":200}]}"#));
        s.apply(ev(r#"{"ev":"track","i":0,"state":"downloading","total":8000000,"path":"/work/0-1.mp3","format":"mp3","cand":1}"#));
        s.media.fake_status(crate::media::Status { path: "/work/0-1.mp3".into(), playing: false, pos: 61.0, dur: 200.0, ..Default::default() });
        s.apply(ev(r#"{"ev":"track","i":0,"state":"done","cand":1}"#));
        s.apply(ev(r#"{"ev":"file","i":0,"path":"/out/A - One.mp3"}"#));
        assert_eq!(s.media.position("/out/A - One.mp3"), Some(61.0));
    }

    #[test]
    fn youtube_only_mode_skips_login_prompt() {
        let mut s = State::new(None);
        s.persist = true;
        s.account = Account::None;
        s.settings.youtube_only = true;
        s.ask_login_at_launch();
        assert!(!s.login_open, "no Soulseek login popup when Download from YouTube is enabled");
        s.settings.youtube_only = false;
        s.ask_login_at_launch();
        assert!(s.login_open);
    }

    #[test]
    fn custom_link_validation_and_ready_count() {
        let mut s = State::new(None);
        let mut t0 = Track::new("Artist", "Missing Song");
        t0.state = TState::Missing;
        let mut t1 = Track::new("Artist 2", "Found Song");
        t1.state = TState::Done;
        s.tracks = vec![t0, t1];

        s.tracks[0].link_edit = TextEdit::new("not a url");
        assert!(s.sync_custom_links());
        assert_eq!(s.tracks[0].link_state, CustomLinkState::Invalid);
        assert_eq!(s.ready_custom_links(), 0);

        s.tracks[0].link_edit = TextEdit::new("https://youtu.be/c6r0kXgTzto");
        assert!(s.sync_custom_links());
        assert_eq!(s.tracks[0].link_state, CustomLinkState::Checking);
        assert!(s.custom_link_busy());

        s.tracks[0].link_state = CustomLinkState::Ready { url: "https://music.youtube.com/watch?v=c6r0kXgTzto".into(), title: "Basket – Fobofobia".into(), duration: 172 };
        assert_eq!(s.ready_custom_links(), 1);

        s.tracks[0].link_edit = TextEdit::new("");
        assert!(s.sync_custom_links());
        assert_eq!(s.tracks[0].link_state, CustomLinkState::Empty);
        assert_eq!(s.ready_custom_links(), 0);
    }
}
