//! The screens: paste a link, watch it work, look at the poster and the history. Every track
//! opens a details panel with its cover, where it came from, and a player.

use rune::color::hex;
use rune::{
    Align, Color, Curve, Cursor, Cx, Drag, DragItem, El, Easing, Family, FileDialogOptions, LoopSpec, Phase as DragPhase, ScrollSpec, Shape, Spring, SurfaceFit, TextStyle, Transition, Tx,
    canvas,
    col, el, row, text, text_input,
};
use rune_motion::Cycle;

use crate::account::Account;
use crate::gfx;
use crate::i18n::{self, Lang};
use crate::media::{Cover, Wave, clock};
use crate::model::{CustomLinkState, Detail, Phase, State, TState, Track};
use crate::notes::Level;
use crate::update::Up;

#[path = "explore_view.rs"]
mod explore_view;

// ------------------------------------------------------------------ look

fn c(s: &str) -> Color {
    hex(s).unwrap_or(Color::BLACK)
}
pub fn paper() -> Color {
    c("#f3f2ee")
}
fn ink() -> Color {
    c("#0b0b0b")
}
fn muted() -> Color {
    c("#8d8d8a")
}
fn red() -> Color {
    c("#e8321e")
}
fn yellow() -> Color {
    c("#f7e81a")
}
/// The poster colours, in order.
fn stripe(i: usize) -> Color {
    const S: [&str; 7] = ["#e8321e", "#1d3fd6", "#f7e81a", "#ff3e9c", "#5fdcb4", "#ff6b12", "#2e9e4f"];
    c(S[i % S.len()])
}

fn mono(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).mono()
}
fn display(size: f32) -> TextStyle {
    TextStyle::new(size, 400.0).family(Family::Named("Anton")).lh(size * 1.0)
}

const BLINK: Cycle = Cycle { period: 0.9, phase: 0.0, stops: &[(0.0, 1.0), (0.55, 1.0), (0.56, 0.15), (1.0, 0.15)], still: 1.0, fps: 6.0 };
/// The ring of the "something to do" dot: it grows faint, again and again.
const PING: Cycle = Cycle { period: 1.4, phase: 0.0, stops: &[(0.0, 0.9), (0.7, 0.0), (1.0, 0.0)], still: 0.6, fps: 30.0 };

/// A red dot with a pulsing ring: there is something to do here (sign in to Soulseek).
fn ping(key: &str) -> El {
    el().key(key).size(10.0, 10.0).inert()
        .child(el().absolute(-5.0, -5.0).size(20.0, 20.0).radius(10.0).border(2.0, red()).cycle(PING))
        .child(el().size(10.0, 10.0).radius(5.0).fill(red()))
}

fn button(key: &str, label: &str, dark: bool) -> El {
    let (bg, fg) = if dark { (ink(), paper()) } else { (Color::TRANSPARENT, ink()) };
    row().key(key).h(46.0).px(20.0).center().fill(bg).border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(label)
        .hover(red())
        .child(text(label).font(mono(14.0, 600.0)).color(fg))
}

fn link_text(key: &str, label: &str) -> El {
    text(label).key(key).font(mono(14.0, 600.0)).color(ink()).cursor(Cursor::Pointer).role("button").label(label)
}

// ------------------------------------------------------------------ narrow windows

/// The smallest window, in points: a narrow tile next to other software.
pub const MIN_SIZE: (f32, f32) = (340.0, 520.0);

/// A window that is taller than wide, or not wide: everything is in one column. The songs are a
/// list, the banners wrap, and the header and the footer use more than one line.
fn vertical(size: [f32; 2]) -> bool {
    size[0] < size[1] || size[0] < 760.0
}

/// Very little width: the buttons go under their text.
fn tight(size: [f32; 2]) -> bool {
    size[0] < 560.0
}

/// A banner for a narrow window: the message wraps, and with very little width the buttons go
/// under it. The caller gives the fill and the border.
fn wrap_banner(lead: Option<El>, msg: El, buttons: Vec<El>, under: bool) -> El {
    let mut line = row().w_full().gap(12.0).center_y();
    if let Some(x) = lead {
        line = line.child(x);
    }
    line = line.child(msg.wrap().grow(1.0).min_w(0.0));
    let mut b = col().w_full().px(14.0).py(9.0).gap(8.0);
    if under && !buttons.is_empty() {
        let mut below = row().w_full().gap(8.0).justify_end().flex_wrap();
        for x in buttons {
            below = below.child(x);
        }
        b = b.child(line).child(below);
    } else {
        for x in buttons {
            line = line.child(x);
        }
        b = b.child(line);
    }
    b
}

// ------------------------------------------------------------------ root

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let size = cx.layout_size("root").unwrap_or([1100.0, 760.0]);
    let body = match s.phase {
        Phase::Idle if s.show_history => history_screen(s, size),
        // Explore stays on the screen while a session runs: its progress shows there.
        _ if s.in_explore() => explore_view::explore(s, size),
        Phase::Idle => idle(s, size),
        Phase::Running | Phase::Failed => working(s, size),
        Phase::Done => poster(s, size),
    };
    // Room for the window buttons, which sit over the content (they end about 26 pt down).
    let inset = cx.titlebar_inset().min(26.0);
    let mut root = col().key("root").w_full().h_full().pt(inset).fill(paper())
        .on_paste(|s: &mut State, pasted: &str, _: &mut Tx| s.paste(pasted))
        .child(grid(size))
        .child(body);
    if s.settings_open {
        root = root.child(settings_panel(s, size));
    } else if s.login_open {
        root = root.child(login_window(s, size));
    } else if s.in_explore() && s.explore.pick_artists.is_some() {
        root = root.child(explore_view::artist_picker(s, size));
    }
    root
}

/// Faint graph paper behind everything.
fn grid(size: [f32; 2]) -> El {
    let step = 44.0;
    let line = ink().alpha(0.055);
    let mut g = el().absolute(0.0, 0.0).size(size[0], size[1]).inert();
    let mut x = step;
    while x < size[0] {
        g = g.child(el().absolute(x, 0.0).size(1.0, size[1]).fill(line));
        x += step;
    }
    let mut y = step;
    while y < size[1] {
        g = g.child(el().absolute(0.0, y).size(size[0], 1.0).fill(line));
        y += step;
    }
    g
}

fn headline(s: &State, label: &str) -> El {
    el().key("headline").matched("headline").motion(Spring::new(0.75, 0.12)).effect(gfx::HEADLINE).effect_data(s.headline()).w_full().role("heading").label(label)
}

// ------------------------------------------------------------------ 1. paste

fn idle(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let ok = s.link_url().is_some();
    let has_text = !s.link.text.trim().is_empty();
    let v = vertical(size);
    let pad = if v { 18.0 } else { 44.0 };
    let field_w = if v { (size[0] - pad * 2.0 - 76.0).clamp(160.0, 680.0) } else { (size[0] - 220.0).clamp(280.0, 680.0) };
    let field = text_input(&s.link, mono(if tight(size) { 17.0 } else { 24.0 }, 500.0)).key("link").single_line().w_full().caret(ink(), red().alpha(0.25))
        .color(ink()).placeholder(if tight(size) { "open.spotify.com/…" } else { "https://open.spotify.com/…" }, muted())
        .on_edit(|s: &mut State| &mut s.link)
        .on_submit(|s: &mut State, _: &mut Tx| s.start());
    let underline = el().key("underline").w_full().h(4.0)
        .fill(if ok { red() } else if has_text { ink() } else { ink().alpha(0.25) })
        .motion(Spring::new(0.3, 0.0));
    let go = row().key("go").size(58.0, 58.0).center().cursor(Cursor::Pointer).role("button").label("Download")
        .fill(if ok { ink() } else { ink().alpha(0.12) })
        .hover(red())
        .on_press(|s: &mut State| s.start())
        .child(text("→").font(mono(30.0, 600.0)).color(paper()));
    let hint = if !s.notice.is_empty() {
        s.notice.clone()
    } else if has_text && !ok {
        l.t("THAT IS NOT A SPOTIFY LINK. PLAYLISTS, ALBUMS AND TRACKS WORK.", "ESO NO ES UN LINK DE SPOTIFY. FUNCIONAN PLAYLISTS, ÁLBUMES Y CANCIONES.").into()
    } else if ok {
        l.t("PRESS ENTER ↵ TO DOWNLOAD", "APRETÁ ENTER ↵ PARA DESCARGAR").into()
    } else {
        format!("{} {} {}", l.t("PASTE WITH", "PEGÁ CON"), l.paste_keys(), l.t("ANYWHERE · PLAYLIST, ALBUM OR TRACK", "EN CUALQUIER LADO · PLAYLIST, ÁLBUM O CANCIÓN"))
    };
    let no_account = s.account == Account::None && !s.settings.youtube_only;
    let hint_color = if has_text && !ok { red() } else { muted() };
    let place = text(format!("{} · MP3 {}", s.settings.short_dir(), s.settings.bitrate)).key("where").font(mono(14.0, 500.0)).color(ink())
        .cursor(Cursor::Pointer).on_press(|s: &mut State| s.settings_open = true);
    let history = link_text("open-history", l.t("HISTORY", "HISTORIAL")).on_press(|s: &mut State| {
        s.show_history = true;
        s.open = None;
    });
    let settings = row().key("open-settings-row").gap(if v && !no_account { 0.0 } else { 10.0 }).center_y()
        .child(if no_account { ping("settings-ping") } else { el().key("settings-ping") })
        .child(link_text("open-settings", l.t("SETTINGS", "AJUSTES")).on_press(|s: &mut State| s.settings_open = true));
    let yt_toggle = youtube_only_toggle(s, "yt-only-paste", tight(size));
    let footer = if v {
        // The same things, on as many lines as they need.
        let mut r = row().w_full().gaps(12.0, 18.0).center_y().flex_wrap().child(yt_toggle);
        if !s.settings.youtube_only {
            r = r.child(pick_toggle(s));
        }
        col().w_full().gap(12.0)
            .child(place.truncate().w_full())
            .child(r.child(history).child(settings))
    } else {
        let mut r = row().gap(24.0).center_y().child(yt_toggle);
        if !s.settings.youtube_only {
            r = r.child(pick_toggle(s));
        }
        row().w_full().h(40.0).center_y().justify_between()
            .child(place)
            .child(r.child(history).child(settings))
    };
    // Without an account everything comes from YouTube Music: say so, and offer to sign in.
    let account_note = if no_account {
        let note = text(l.t("NOT SIGNED IN TO SOULSEEK · DOWNLOADS COME FROM YOUTUBE MUSIC (SLOWER) · SIGN IN →", "NO INICIASTE SESIÓN EN SOULSEEK · LAS DESCARGAS VIENEN DE YOUTUBE MUSIC (MÁS LENTO) · ENTRÁ →"))
            .font(mono(12.0, 600.0)).color(red());
        let r = row().key("no-account").gap(10.0).center_y().cursor(Cursor::Pointer).role("button")
            .on_press(|s: &mut State| s.login_open = true)
            .child(ping("no-account-ping"));
        if v { r.w_full().child(note.wrap().grow(1.0).min_w(0.0)) } else { r.child(note) }
    } else {
        el().key("no-account")
    };
    let hint_el = text(hint).key("hint").font(mono(12.0, 500.0)).color(hint_color);
    let hint_el = if v { hint_el.w_full().wrap().align(Align::Center) } else { hint_el };
    let mut page = col().key("idle").w_full().h_full().px(pad).pt(if v { 12.0 } else { 22.0 }).pb(14.0).gap(18.0)
        .child(row().key("idle-top").w_full().child(explore_view::tabs(s)));
    if s.update != Up::None {
        page = page.child(update_banner(s, size));
    }
    page
        .child(headline(s, l.t("Paste a Spotify link", "Pegá un link de Spotify")).grow(1.0).min_h(if !v { 160.0 } else if size[1] < 600.0 { 56.0 } else { 90.0 }))
        .child(row().w_full().center().gap(18.0).pt(10.0)
            .child(col().w(field_w).gap(6.0).child(field).child(underline))
            .child(go))
        .child(row().w_full().center().child(hint_el))
        .child(row().w_full().center().child(account_note))
        .child(el().h(8.0))
        .child(footer)
}

/// A newer Spotseek: UPDATE downloads it and starts it again; LATER hides this version.
fn update_banner(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let small = |key: &str, label: &str, dark: bool, fg_light: Color| {
        let (bg, fg) = if dark { (ink(), yellow()) } else { (Color::TRANSPARENT, fg_light) };
        row().key(key).h(28.0).px(10.0).center().fill(bg).border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(label)
            .hover(red())
            .child(text(label).font(mono(12.0, 600.0)).color(fg))
    };
    let page = s.update.page();
    let whats_new = {
        let page = page.clone();
        small("update-notes", l.t("WHAT'S NEW", "QUÉ HAY DE NUEVO"), false, ink()).on_press_tx(move |_: &mut State, tx: &mut Tx| {
            let _ = tx.open_url(&page);
        })
    };
    let later = row().key("update-later").size(28.0, 28.0).center().cursor(Cursor::Pointer).role("button").label(l.t("Later", "Después"))
        .hover(red())
        .on_press(|s: &mut State| s.update_later())
        .child(text("×").font(mono(18.0, 600.0)).color(ink()));
    let mut frac = None;
    let (msg, buttons): (String, Vec<El>) = match &s.update {
        Up::Ready { version, kind, .. } => {
            // The banner is on the paste screen only, so no download runs while it updates.
            let msg = match l {
                Lang::En => format!("SPOTSEEK {version} IS OUT · YOU HAVE {}", env!("CARGO_PKG_VERSION")),
                Lang::Es => format!("SALIÓ SPOTSEEK {version} · TENÉS LA {}", env!("CARGO_PKG_VERSION")),
            };
            let go = if kind == "manual" { l.t("DOWNLOAD", "DESCARGAR") } else { l.t("UPDATE", "ACTUALIZAR") };
            let go = small("update-go", go, true, ink()).on_press_tx(|s: &mut State, tx: &mut Tx| s.update_now(tx));
            (msg, vec![whats_new, go, later])
        }
        Up::Downloading { version, frac: f, .. } => {
            frac = Some(*f);
            (format!("{} {version} · {}%", l.t("DOWNLOADING SPOTSEEK", "DESCARGANDO SPOTSEEK"), (f * 100.0).round() as u32), vec![])
        }
        Up::Installing { version } => (format!("{} {version} · {}", l.t("INSTALLING", "INSTALANDO"), l.t("SPOTSEEK OPENS AGAIN IN A MOMENT", "SPOTSEEK SE ABRE DE NUEVO EN UN MOMENTO")), vec![]),
        Up::Failed { message, .. } => (
            format!("{} {}", l.t("THE UPDATE FAILED:", "LA ACTUALIZACIÓN FALLÓ:"), message.to_uppercase()),
            vec![
                small("update-page", l.t("DOWNLOAD PAGE", "PÁGINA DE DESCARGA"), false, ink()).on_press_tx(move |_: &mut State, tx: &mut Tx| {
                    let _ = tx.open_url(&page);
                }),
                later,
            ],
        ),
        Up::None => (String::new(), vec![]),
    };
    let failed = matches!(s.update, Up::Failed { .. });
    let dot = el().size(9.0, 9.0).radius(5.0).fill(if failed { red() } else { ink() }).cycle(BLINK);
    let msg = text(msg).key("update-msg").font(mono(12.0, 600.0)).color(if failed { red() } else { ink() });
    let line = if vertical(size) {
        wrap_banner(Some(dot), msg, buttons, tight(size))
    } else {
        let mut line = row().w_full().h(40.0).px(14.0).gap(12.0).center_y().child(dot).child(msg.truncate().grow(1.0).min_w(0.0));
        for b in buttons {
            line = line.child(b);
        }
        line
    };
    let mut banner = col().key("update-banner").w_full().fill(if failed { paper() } else { yellow() }).border(2.0, if failed { red() } else { ink() })
        .transition(Transition::offset(0.0, -10.0).combined(Transition::opacity()))
        .child(line);
    if let Some(f) = frac {
        banner = banner.child(el().key("update-progress").h(4.0).w_frac(f.max(0.01)).fill(ink()).motion(Spring::new(0.2, 0.0)));
    }
    banner
}

/// AUTO / MANUAL: who picks the Soulseek file for each song.
/// One-click toggle: download only from YouTube (official YouTube Music tracks first, skips Soulseek).
pub(super) fn youtube_only_toggle(s: &State, key: &str, compact: bool) -> El {
    let l = s.lang;
    let on = s.settings.youtube_only;
    let label = if compact {
        l.t("FROM YOUTUBE", "DE YOUTUBE")
    } else {
        l.t("DOWNLOAD FROM YOUTUBE", "DESCARGAR DE YOUTUBE")
    };
    row().key(key).h(26.0).gap(8.0).center_y().cursor(Cursor::Pointer).role("checkbox").label(l.t("Download from YouTube", "Descargar de YouTube"))
        .on_press(move |s: &mut State| s.set_youtube_only(!on))
        .child(row().size(16.0, 16.0).center().border(2.0, if on { red() } else { ink() }).fill(if on { red() } else { Color::TRANSPARENT })
            .child(text(if on { "✓" } else { "" }).font(mono(11.0, 700.0)).color(paper())))
        .child(text(label).font(mono(12.0, 700.0)).color(if on { red() } else { ink() }))
}

fn pick_toggle(s: &State) -> El {
    let l = s.lang;
    let part = |key: &str, label: &str, on: bool, manual: bool| {
        row().key(key).h(24.0).px(8.0).center().cursor(Cursor::Pointer).role("button").label(label)
            .fill(if on { ink() } else { Color::TRANSPARENT })
            .on_press(move |s: &mut State| {
                s.settings.manual = manual;
                s.save_settings();
            })
            .child(text(label.to_string()).font(mono(12.0, 600.0)).color(if on { paper() } else { ink() }))
    };
    row().key("pick-mode").gap(8.0).center_y()
        .child(text(l.t("FILES:", "ARCHIVOS:")).font(mono(12.0, 600.0)).color(muted()))
        .child(row().border(2.0, ink())
            .child(part("pick-auto", l.t("AUTO", "AUTO"), !s.settings.manual, false))
            .child(part("pick-manual", l.t("I PICK", "ELIJO YO"), s.settings.manual, true)))
}

/// PLAY: ON CLICK / ON HOVER, in the footer of the download screen (away from the track grid,
/// so reaching it does not sweep over songs). The live mode fills red.
fn play_toggle(s: &State, with_label: bool) -> El {
    let l = s.lang;
    let part = |key: &str, label: &str, on: bool, live: bool, hover: bool| {
        row().key(key).h(24.0).px(8.0).center().cursor(Cursor::Pointer).role("button").label(label)
            .fill(if on { if live { red() } else { ink() } } else { Color::TRANSPARENT })
            .on_press(move |s: &mut State| s.set_hover_play(hover))
            .child(text(label.to_string()).font(mono(12.0, 600.0)).color(if on { paper() } else { ink() }))
    };
    let hover = s.settings.hover_play;
    row().key("play-mode").gap(8.0).center_y()
        .child(if with_label { text(l.t("PLAY:", "SONAR:")).font(mono(12.0, 600.0)).color(muted()) } else { el() })
        .child(row().border(2.0, ink())
            .child(part("play-click", l.t("ON CLICK", "AL CLIC"), !hover, false, false))
            .child(part("play-hover", l.t("ON HOVER", "AL PASAR"), hover, true, true)))
}

// ------------------------------------------------------------------ 2. working

fn fmt_speed(b: f32) -> String {
    if b <= 0.0 {
        "—".into()
    } else if b >= 1_000_000.0 {
        format!("{:.1} MB/s", b / 1_000_000.0)
    } else {
        format!("{:.0} KB/s", b / 1000.0)
    }
}

fn fmt_size(b: u64) -> String {
    if b >= 1_000_000 { format!("{:.1} MB", b as f64 / 1_000_000.0) } else { format!("{:.0} KB", b as f64 / 1000.0) }
}

pub(super) fn status(s: &State) -> &'static str {
    let l = s.lang;
    if s.phase == Phase::Failed {
        return l.t("FAILED", "FALLÓ");
    }
    if s.stopping {
        return l.t("STOPPING · SAVING THE FINISHED SONGS", "FRENANDO · GUARDANDO LAS CANCIONES TERMINADAS");
    }
    if s.soulseek_wait().is_some() {
        return l.t("WAITING FOR SOULSEEK", "ESPERANDO A SOULSEEK");
    }
    if s.choosing() > 0 && !s.downloading() {
        return l.t("PICK A FILE FOR EACH SONG", "ELEGÍ UN ARCHIVO PARA CADA CANCIÓN");
    }
    let running = s.tracks.iter().any(|t| t.in_run);
    if !s.tracks.is_empty() && !running && s.asking() > 0 {
        return l.t("ALREADY IN YOUR FOLDER", "YA ESTÁ EN TU CARPETA");
    }
    match s.stage.as_str() {
        "spotify" => l.t("READING SPOTIFY", "LEYENDO SPOTIFY"),
        "soulseek" if s.downloading() => l.t("DOWNLOADING FROM SOULSEEK", "DESCARGANDO DE SOULSEEK"),
        "soulseek" => l.t("SEARCHING SOULSEEK", "BUSCANDO EN SOULSEEK"),
        "youtube" if s.downloading() => l.t("DOWNLOADING FROM YOUTUBE MUSIC", "DESCARGANDO DE YOUTUBE MUSIC"),
        "youtube" => l.t("SEARCHING YOUTUBE MUSIC", "BUSCANDO EN YOUTUBE MUSIC"),
        "convert" => l.t("CONVERTING TO MP3", "CONVIRTIENDO A MP3"),
        "done" => l.t("FINISHING", "TERMINANDO"),
        _ => l.t("CONNECTING", "CONECTANDO"),
    }
}

fn stat(key: &str, label: &str, value: String) -> El {
    col().key(key).px(18.0).gap(3.0).items_end()
        .child(text(label).font(mono(11.0, 600.0)).color(muted()))
        .child(text(value).font(mono(15.0, 600.0)).color(ink()))
}

/// "FROM ZWEM ⟶", "FROM ZWEM +2 PEERS ⟶".
fn peer_label(s: &State) -> String {
    let l = s.lang;
    let peers = s.peers();
    match peers.len() {
        0 if s.stage == "convert" => format!("{} {}/{}", l.t("CONVERTING", "CONVIRTIENDO"), s.convert.0, s.convert.1),
        0 => l.t("WAITING FOR PEERS", "ESPERANDO USUARIOS").into(),
        1 => format!("{} {} ⟶", l.t("FROM", "DE"), peers[0].to_uppercase()),
        n => format!("{} {} +{} {} ⟶", l.t("FROM", "DE"), peers[0].to_uppercase(), n - 1, l.t("PEERS", "USUARIOS")),
    }
}

fn working(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let (v, tg) = (vertical(size), tight(size));
    // The side padding of the header and the footer, and of the content.
    let (edge, pad) = if v { (16.0, 16.0) } else { (24.0, 28.0) };
    let n = s.tracks.len();
    let coll = if n == 0 { "…".to_string() } else { format!("{}: {} · {}", l.kind(&s.kind), s.name.to_uppercase(), l.tracks(n)) };
    let dot = el().size(9.0, 9.0).radius(5.0).fill(if s.phase == Phase::Failed { red() } else { ink() }).cycle(BLINK);
    let progress = format!("{}/{}", s.finished(), n);
    let header = if v {
        // Two lines: what it does, then the name of the list and the numbers. Long text moves.
        let small = |key: &str, label: &str, value: String| {
            col().key(key).gap(2.0).items_end()
                .child(text(label.to_string()).font(mono(10.0, 600.0)).color(muted()))
                .child(text(value).font(mono(13.0, 600.0)).color(ink()))
        };
        let small_w = |label: &str, value: &str| mono_w(label, 10.0).max(mono_w(value, 13.0));
        let (p_label, s_label, speed) = (l.t("PROGRESS", "PROGRESO"), l.t("SPEED", "VELOCIDAD"), fmt_speed(s.speed));
        let inner = size[0] - edge * 2.0;
        let coll_w = (inner - small_w(p_label, &progress) - small_w(s_label, &speed) - 14.0 * 2.0 - 4.0).max(60.0);
        col().key("header").w_full().px(edge).py(10.0).gap(8.0)
            .child(row().w_full().gap(8.0).center_y()
                .child(dot)
                .child(ticker("status", status(s), inner - 17.0, if tg { 13.0 } else { 15.0 }, 600.0, ink(), false)))
            .child(row().w_full().gap(14.0).items_end()
                .child(col().gap(2.0).grow(1.0).min_w(0.0)
                    .child(text(l.t("COLLECTION", "COLECCIÓN")).font(mono(10.0, 600.0)).color(muted()))
                    .child(ticker("stat-coll", &coll, coll_w, 13.0, 600.0, ink(), false)))
                .child(small("stat-progress", p_label, progress))
                .child(small("stat-speed", s_label, speed)))
    } else {
        row().key("header").w_full().h(68.0).px(24.0).center_y().justify_between()
            .child(col().gap(4.0).shrink().min_w(0.0)
                .child(row().gap(8.0).center_y()
                    .child(dot)
                    .child(text(status(s)).key("status").font(mono(15.0, 600.0)).color(ink())))
                .child(text(s.running_link.clone()).font(mono(12.0, 400.0)).color(muted()).truncate()))
            .child(row().center_y()
                .child(stat("stat-coll", l.t("COLLECTION", "COLECCIÓN"), coll))
                .child(el().w(2.0).h(34.0).fill(ink()))
                .child(stat("stat-progress", l.t("PROGRESS", "PROGRESO"), progress))
                .child(el().w(2.0).h(34.0).fill(ink()))
                .child(stat("stat-speed", l.t("SPEED", "VELOCIDAD"), fmt_speed(s.speed))))
    };
    let rule = || el().w_full().h(2.0).fill(ink());

    let pct = (s.progress() * 100.0).round() as u32;
    let left = s.tracks.iter().filter(|t| t.in_run && !matches!(t.state, TState::Done | TState::Missing)).count();
    let bar = col().key("bar-block").w_full().gap(6.0)
        .child(row().w_full().justify_between()
            .child(text(format!("⟵ {}", s.settings.short_dir().to_uppercase())).font(mono(11.0, 600.0)).color(muted()))
            .child(text(peer_label(s)).key("peer").font(mono(11.0, 600.0)).color(ink())))
        .child(el().key("bar").w_full().h(if tg { 44.0 } else { 62.0 }).radius(if tg { 22.0 } else { 31.0 }).border(2.5, ink()).fill(Color::WHITE)
            .child(el().key("bar-fx").effect(gfx::BAR).effect_data(s.bar()).absolute(0.0, 0.0).w_full().h_full().label(format!("{pct} percent"))))
        .child(row().w_full().justify_between()
            .child(text(format!("{pct}%")).key("pct").font(display(if tg { 24.0 } else { 30.0 })).color(ink()))
            .child(text(format!("{} {} · {} {}", s.count(TState::Done), l.t("DONE", "LISTAS"), left, l.t("LEFT", "FALTAN"))).font(mono(12.0, 600.0)).color(ink())));

    let mut below = col().key("below").w_full().grow(1.0).min_h(0.0).gap(10.0);
    if s.phase == Phase::Failed {
        let mut failed = col().key("failed").w_full().gap(16.0).pt(10.0);
        if let Some(h) = i18n::hint(l, &s.error) {
            failed = failed.child(text(h).key("error-hint").font(mono(15.0, 600.0)).color(ink()).wrap());
        }
        below = below.child(failed
            .child(text(if s.error.is_empty() { l.t("Something went wrong.", "Algo salió mal.").into() } else { s.error.clone() }).font(mono(13.0, 500.0)).color(red()).wrap())
            .child(row().gap(14.0).flex_wrap()
                .child(button("retry", l.t("TRY AGAIN", "PROBÁ DE NUEVO"), true).on_press(|s: &mut State| s.start()))
                .child(button("new-link", l.t("NEW DOWNLOAD", "NUEVA DESCARGA"), false).on_press(|s: &mut State| s.new_link()))));
    } else {
        if s.login_problem || (s.account == Account::None && !s.settings.youtube_only) {
            below = below.child(account_banner(s, size));
        }
        if s.soulseek_down {
            below = below.child(down_banner(s, size));
        } else if let Some(quiet) = s.soulseek_wait() {
            below = below.child(wait_banner(s, quiet, size));
        }
        if s.asking() > 0 {
            below = below.child(ask_banner(s, size));
        }
        if s.choosing() > 0 {
            below = below.child(choose_banner(s, size));
        }
        below = below.child(track_grid(s, size[0] - pad * 2.0, v));
    }

    let stop = row().key("stop").gap(8.0).center_y().cursor(Cursor::Pointer).role("button").label("Stop")
        .on_press(|s: &mut State| if s.phase == Phase::Running { s.stop() } else { s.new_link() })
        .child(el().size(16.0, 16.0).radius(8.0).border(2.0, ink()))
        .child(text(match (s.phase, s.stopping) {
            (Phase::Running, true) => l.t("STOP NOW", "FRENAR YA"),
            (Phase::Running, false) => l.t("STOP", "FRENAR"),
            _ => l.t("BACK", "VOLVER"),
        }).font(mono(13.0, 600.0)).color(ink()));
    // A session that Explore started: the way back to Explore (the session goes on).
    let stop = if s.dl_uri.is_empty() {
        stop
    } else {
        row().gap(18.0).center_y().child(link_text("to-explore", l.t("← EXPLORE", "← EXPLORAR")).on_press(|s: &mut State| s.set_tab(true))).child(stop)
    };
    let footer = if v {
        // Lines: what plays (when something does), the newest note, then the buttons.
        let mut f = col().key("footer").w_full().px(edge).py(8.0).gap(8.0);
        let st = s.media.status();
        if !st.path.is_empty() && st.error.is_empty() {
            // The button, the speaker, the live line, the gaps and the border take about 160.
            f = f.child(now_playing(s, (size[0] - edge * 2.0 - 160.0).max(60.0)).w_full());
        }
        f.child(row().w_full().child(log_line(s)))
            .child(row().w_full().h(30.0).gap(14.0).center_y().justify_between().child(stop).child(play_toggle(s, size[0] >= 400.0)))
    } else {
        row().key("footer").w_full().h(46.0).px(24.0).gap(18.0).center_y()
            .child(stop)
            .child(now_playing(s, 190.0))
            .child(play_toggle(s, true))
            .child(log_line(s))
            .child(text("SPOTSEEK").font(mono(13.0, 600.0)).color(ink()))
    };

    // In a narrow window the word is as wide as the window, so its height comes from the width.
    // A low window has no room for it: the list is more useful.
    let hl = if v && size[1] < 640.0 { 0.0 } else if v { ((size[0] - pad * 2.0) / 4.6).clamp(50.0, 170.0).min(size[1] * 0.22) } else { (size[1] * 0.25).clamp(110.0, 240.0) };
    col().key("working").w_full().h_full()
        .child(header)
        .child(rule())
        .child({
            let mut body = col().w_full().grow(1.0).min_h(0.0).px(pad).pt(if v { 12.0 } else { 18.0 }).gap(if v { 12.0 } else { 16.0 });
            if hl > 0.0 {
                body = body.child(headline(s, status(s)).h(hl));
            }
            // In a very low window the banners can be taller than the room: they must not cover the footer.
            if v { body.clip_rounded(0.0) } else { body }.child(bar).child(below)
        })
        .child(log_drawer(s, (size[1] * 0.42).clamp(220.0, 440.0), size))
        .child(rule())
        .child(footer)
}

/// "You already have these": the answer for all of them, and the countdown to "skip".
fn ask_banner(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let n = s.asking();
    let dir = s.settings.short_dir().to_uppercase();
    let mut msg = match (l, n) {
        (Lang::En, 1) => format!("1 TRACK IS ALREADY IN {dir}"),
        (Lang::En, n) => format!("{n} TRACKS ARE ALREADY IN {dir}"),
        (Lang::Es, 1) => format!("1 CANCIÓN YA ESTÁ EN {dir}"),
        (Lang::Es, n) => format!("{n} CANCIONES YA ESTÁN EN {dir}"),
    };
    let left = s.countdown_left();
    if let Some(secs) = left {
        msg += &format!(" · {} {}", l.t("SKIPPING IN", "SE SALTEAN EN"), secs.ceil() as u32);
    } else {
        msg += l.t(" · THEY ARE SKIPPED WHEN THE REST IS DONE", " · SE SALTEAN CUANDO TERMINE EL RESTO");
    }
    let frac = s.countdown.map_or(1.0, |(l, len)| (l.max(0.0) / len) as f32);
    let small = |key: &str, label: &str, dark: bool| {
        let (bg, fg) = if dark { (ink(), yellow()) } else { (Color::TRANSPARENT, ink()) };
        row().key(key).h(30.0).px(12.0).center().fill(bg).border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(label)
            .hover(red())
            .child(text(label).font(mono(12.0, 600.0)).color(fg))
    };
    let msg = text(msg).key("ask-msg").font(mono(13.0, 600.0)).color(ink());
    let again = small("ask-again", l.t("DOWNLOAD AGAIN", "DESCARGAR DE NUEVO"), false).on_press(|s: &mut State| s.decide_all(true));
    let skip = small("ask-skip", l.t("SKIP", "SALTEAR"), true).on_press(|s: &mut State| s.decide_all(false));
    let line = if vertical(size) {
        wrap_banner(None, msg, vec![again, skip], tight(size))
    } else {
        row().w_full().h(46.0).px(14.0).gap(12.0).center_y().child(msg.truncate().grow(1.0).min_w(0.0)).child(again).child(skip)
    };
    col().key("ask").w_full().fill(yellow()).border(2.0, ink())
        .transition(Transition::offset(0.0, -10.0).combined(Transition::opacity()))
        .child(line)
        // The time left, as a bar that runs out.
        .child(el().key("ask-time").h(4.0).w_frac(frac).fill(ink()).motion(Spring::new(0.15, 0.0)))
}

/// Manual mode: songs wait for a pick. Open one to see its files, or take the best for all.
fn choose_banner(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let n = s.choosing();
    let msg = match (l, n) {
        (Lang::En, 1) => "1 SONG WAITS FOR YOUR PICK · CLICK IT TO SEE ITS FILES".to_string(),
        (Lang::En, n) => format!("{n} SONGS WAIT FOR YOUR PICK · CLICK ONE TO SEE ITS FILES"),
        (Lang::Es, 1) => "1 CANCIÓN ESPERA QUE ELIJAS · TOCALA PARA VER SUS ARCHIVOS".to_string(),
        (Lang::Es, n) => format!("{n} CANCIONES ESPERAN QUE ELIJAS · TOCÁ UNA PARA VER SUS ARCHIVOS"),
    };
    let dot = el().size(9.0, 9.0).radius(5.0).fill(ink()).cycle(BLINK);
    let msg = text(msg).key("choose-msg").font(mono(12.0, 600.0)).color(ink());
    let best = row().key("choose-best").h(28.0).px(10.0).center().fill(ink()).cursor(Cursor::Pointer).role("button").hover(red())
        .on_press(|s: &mut State| s.pick_best_for_all())
        .child(text(l.t("BEST FILE FOR ALL", "EL MEJOR PARA TODAS")).font(mono(12.0, 600.0)).color(yellow()));
    let b = if vertical(size) {
        wrap_banner(Some(dot), msg, vec![best], tight(size)).key("choose")
    } else {
        row().key("choose").w_full().h(40.0).px(14.0).gap(12.0).center_y().child(dot).child(msg.truncate().grow(1.0).min_w(0.0)).child(best)
    };
    b.fill(yellow()).border(2.0, ink()).transition(Transition::offset(0.0, -10.0).combined(Transition::opacity()))
}

/// No Soulseek account, or the engine could not sign in: everything comes from YouTube Music.
fn account_banner(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let msg = if s.login_problem {
        l.t("SOULSEEK COULD NOT SIGN IN · USING YOUTUBE MUSIC · CHECK YOUR ACCOUNT", "SOULSEEK NO PUDO INICIAR SESIÓN · SE USA YOUTUBE MUSIC · REVISÁ TU CUENTA")
    } else {
        l.t("NO SOULSEEK ACCOUNT · EVERYTHING COMES FROM YOUTUBE MUSIC (SLOWER)", "SIN CUENTA DE SOULSEEK · TODO VIENE DE YOUTUBE MUSIC (MÁS LENTO)")
    };
    let msg = text(msg).font(mono(12.0, 600.0)).color(red());
    let go = row().key("account-banner-go").h(28.0).px(10.0).center().fill(red()).cursor(Cursor::Pointer).role("button")
        .on_press(|s: &mut State| s.settings_open = true)
        .child(text(l.t("ACCOUNT", "CUENTA")).font(mono(12.0, 600.0)).color(paper()));
    let b = if vertical(size) {
        wrap_banner(Some(ping("account-banner-ping")), msg, vec![go], tight(size)).key("account-banner")
    } else {
        row().key("account-banner").w_full().h(40.0).px(14.0).gap(12.0).center_y().child(ping("account-banner-ping")).child(msg.truncate().grow(1.0).min_w(0.0)).child(go)
    };
    b.border(2.0, red())
}

/// The Soulseek session dropped: the engine signs in again; nothing is lost.
fn down_banner(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let dot = el().size(9.0, 9.0).radius(5.0).fill(red()).cycle(BLINK);
    let msg = text(l.t("SOULSEEK DISCONNECTED · SIGNING IN AGAIN · THE DOWNLOADS WAIT", "SOULSEEK SE DESCONECTÓ · VOLVIENDO A ENTRAR · LAS DESCARGAS ESPERAN"))
        .font(mono(12.0, 600.0)).color(red());
    let why = row().key("down-log").h(28.0).px(10.0).center().fill(red()).cursor(Cursor::Pointer).role("button")
        .on_press_tx(|s: &mut State, tx: &mut Tx| {
            tx.motion_curve(Curve::tween(0.22, EASE_OUT));
            s.log_open = true;
        })
        .child(text(l.t("WHY? ↑", "¿POR QUÉ? ↑")).font(mono(12.0, 600.0)).color(paper()));
    let b = if vertical(size) {
        wrap_banner(Some(dot), msg, vec![why], tight(size)).key("down-banner")
    } else {
        row().key("down-banner").w_full().h(40.0).px(14.0).gap(12.0).center_y().child(dot).child(msg.truncate().grow(1.0).min_w(0.0)).child(why)
    };
    b.border(2.0, red()).fill(paper()).transition(Transition::offset(0.0, -10.0).combined(Transition::opacity()))
}

fn level_color(lv: Level) -> Color {
    match lv {
        Level::Good => c("#5fdcb4"),
        Level::Info => paper().alpha(0.6),
        Level::Warn => yellow(),
        Level::Bad => red(),
        Level::Tech => paper().alpha(0.3),
    }
}

/// The footer's status: the newest note in plain words. A press opens the log.
fn log_line(s: &State) -> El {
    let l = s.lang;
    let (dot, txt, color) = match s.latest_note() {
        Some(n) => (Some(match n.level { Level::Info => ink().alpha(0.35), lv => level_color(lv) }), n.text.clone(), if n.level.important() { ink() } else { muted() }),
        None => (None, s.last_log.clone(), muted()),
    };
    let important = s.notes.iter().filter(|n| n.level.important()).count();
    let mut r = row().key("log-line").grow(1.0).min_w(0.0).h(30.0).gap(10.0).center_y().cursor(Cursor::Pointer).role("button")
        .label(if s.log_open { "Close the log" } else { "Open the log" })
        .on_press_tx(|s: &mut State, tx: &mut Tx| {
            tx.motion_curve(Curve::tween(0.22, EASE_OUT));
            s.log_open = !s.log_open;
        });
    if let Some(d) = dot {
        r = r.child(el().key("log-dot").size(8.0, 8.0).radius(4.0).fill(d));
    }
    r = r.child(text(txt).key("log").font(mono(11.0, 500.0)).color(color).truncate().grow(1.0).min_w(0.0));
    let tag = if important > 0 { format!("{} {important} ", l.t("LOG", "REGISTRO")) } else { l.t("LOG ", "REGISTRO ").to_string() };
    r.child(row().key("log-open").h(22.0).px(8.0).center().border(1.5, ink()).fill(if s.log_open { ink() } else { Color::TRANSPARENT })
        .child(text(format!("{tag}{}", if s.log_open { "▼" } else { "▲" })).font(mono(10.5, 600.0)).color(if s.log_open { paper() } else { ink() })))
}

/// The log, sliding up from the footer: what happened, in plain words, newest at the bottom.
/// The things that explain a slow or stopped run are marked. The technical lines on request.
fn log_drawer(s: &State, open_h: f32, size: [f32; 2]) -> El {
    let l = s.lang;
    let mut d = el().key("log-drawer").w_full().h(if s.log_open { open_h } else { 0.0 }).clip_rounded(0.0).motion(Spring::new(0.22, 0.0));
    if !s.log_open {
        return d;
    }
    let toggle = |key: &str, label: &str, on: bool| {
        row().key(key).h(24.0).px(8.0).center().border(1.5, paper()).fill(if on { paper() } else { Color::TRANSPARENT }).cursor(Cursor::Pointer).role("button")
            .child(text(label.to_string()).font(mono(10.5, 600.0)).color(if on { ink() } else { paper() }))
    };
    let (v, tg) = (vertical(size), tight(size));
    let edge = if v { 16.0 } else { 24.0 };
    let head = row().key("log-head").w_full().h(40.0).px(edge).gap(if tg { 8.0 } else { 14.0 }).center_y()
        .child(text(l.t("WHAT IS GOING ON", "QUÉ ESTÁ PASANDO")).font(mono(if tg { 11.5 } else { 13.0 }, 600.0)).color(paper()))
        .child(text(if tg { "" } else { l.t("MARKED: WHAT SLOWS OR STOPS IT", "MARCADO: LO QUE FRENA O DETIENE") }).font(mono(10.5, 500.0)).color(paper().alpha(0.5)).truncate().grow(1.0).min_w(0.0))
        .child(toggle("log-tech", if tg { l.t("TECHNICAL", "TÉCNICO") } else { l.t("TECHNICAL DETAILS", "DETALLES TÉCNICOS") }, s.log_tech).on_press(|s: &mut State| s.log_tech = !s.log_tech))
        .child(toggle("log-close", l.t("CLOSE ▼", "CERRAR ▼"), false).on_press_tx(|s: &mut State, tx: &mut Tx| {
            tx.motion_curve(Curve::tween(0.22, EASE_OUT));
            s.log_open = false;
        }));
    let mut list = col().key("log-list").w_full().px(edge).pb(12.0).gap(2.0);
    let shown: Vec<&crate::notes::Note> = s.notes.iter().filter(|n| s.log_tech || n.level != Level::Tech).collect();
    let skip = shown.len().saturating_sub(300);
    if shown.is_empty() {
        list = list.child(text(l.t("NOTHING YET.", "TODAVÍA NADA.")).font(mono(11.0, 500.0)).color(paper().alpha(0.5)));
    }
    for (k, n) in shown.iter().enumerate().skip(skip) {
        let at = if s.session_started > 0.0 { clock(n.at - s.session_started) } else { String::new() };
        let mark = row().size(10.0, 10.0).fill(level_color(n.level));
        let body = if n.level == Level::Tech {
            text(n.tech.clone()).font(mono(10.5, 400.0)).color(paper().alpha(0.45)).wrap().grow(1.0).min_w(0.0)
        } else {
            text(n.text.clone()).font(mono(11.5, if n.level.important() { 600.0 } else { 500.0 })).color(if n.level == Level::Info { paper().alpha(0.75) } else { paper() }).wrap().grow(1.0).min_w(0.0)
        };
        let mut r = row().key(format!("note-{k}")).w_full().py(4.0).px(6.0).gap(12.0)
            .child(text(at).font(mono(10.5, 500.0)).color(paper().alpha(0.45)).w(44.0))
            .child(col().pt(3.0).child(mark))
            .child(body);
        if n.level.important() {
            r = r.fill(level_color(n.level).alpha(0.16));
        }
        // The technical line next to the plain one needs width.
        if s.log_tech && !v && n.level != Level::Tech && !n.tech.is_empty() {
            r = r.child(text(n.tech.clone()).font(mono(10.0, 400.0)).color(paper().alpha(0.35)).truncate().w(260.0));
        }
        list = list.child(r);
    }
    d = d.child(col().key("log-panel").w_full().h(open_h).fill(ink())
        .child(head)
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: true }).child(list)));
    d
}

// ------------------------------------------------------------------ now playing

/// A small speaker with two sound waves.
fn speaker(size: f32, color: Color) -> El {
    let s = size;
    let body = vec![[0.0, s * 0.36], [s * 0.22, s * 0.36], [s * 0.48, s * 0.12], [s * 0.48, s * 0.88], [s * 0.22, s * 0.64], [0.0, s * 0.64]];
    let arc = |r: f32| -> Vec<[f32; 2]> {
        (0..=8).map(|k| {
            let a = -0.9 + 1.8 * k as f32 / 8.0;
            [s * 0.5 + r * a.cos(), s * 0.5 + r * a.sin()]
        }).collect()
    };
    canvas(Shape::new().fill(body, color).stroke(arc(s * 0.22), 1.4, color).stroke(arc(s * 0.4), 1.4, color)).size(s, s).inert()
}

/// The sound that plays, as a moving line: the loudness of the last moments, mirrored around
/// the middle (a small visualizer, not the waveform of the whole song).
fn live_line(levels: &[f32], w: f32, h: f32, color: Color) -> El {
    let n = levels.len();
    if n < 2 {
        return el().size(w, h).inert();
    }
    let mid = h / 2.0;
    let x = |k: usize| k as f32 * w / (n - 1) as f32;
    let top: Vec<[f32; 2]> = levels.iter().enumerate().map(|(k, v)| [x(k), mid - (0.08 + v * 0.92) * mid]).collect();
    let mut band = top.clone();
    band.extend(levels.iter().enumerate().rev().map(|(k, v)| [x(k), mid + (0.08 + v * 0.92) * mid]));
    canvas(Shape::new().fill(band, color.alpha(0.22)).stroke(top, 1.3, color)).size(w, h).inert()
}

/// Mono text width, in points, for IBM Plex Mono (0.6 em per character).
fn mono_w(s: &str, size: f32) -> f32 {
    s.chars().count() as f32 * size * 0.6
}

/// Points a second that a moving title goes.
const TICKER_SPEED: f32 = 34.0;
/// A moving title waits at its start for the first part of each loop, so it can be read.
const TICKER_HOLD: f32 = 0.2;
const TICKER_EASE: Easing = Easing::Piecewise(&[[0.0, 0.0], [TICKER_HOLD, 0.0], [1.0, 1.0]]);

/// The title, moving right to left in a loop when it does not fit (as players do). `struck`
/// draws a line through it. The renderer moves it, so the screen is not built again for each
/// step, and a title that fits does not move.
#[allow(clippy::too_many_arguments)]
fn ticker(key: &str, title: &str, w: f32, size: f32, weight: f32, color: Color, struck: bool) -> El {
    let strike = |e: El, len: usize| if struck { e.strike(0, len, Some(muted())) } else { e };
    let tw = mono_w(title, size);
    if tw <= w {
        return strike(text(title.to_string()), title.len()).key(key).font(mono(size, weight)).color(color).w(w).truncate();
    }
    let gap = "   ·   ";
    let cycle = mono_w(&format!("{title}{gap}"), size);
    let full = cycle * 2.0 + 4.0;
    let secs = f64::from(cycle / TICKER_SPEED / (1.0 - TICKER_HOLD));
    let twice = format!("{title}{gap}{title}{gap}");
    row().key(key).w(w).h(size * 1.5).clip_rounded(0.0).center_y()
        .child(strike(text(twice.clone()), twice.len()).font(mono(size, weight)).color(color).w(full)
            .looping(LoopSpec::slide(secs, [0.0, 0.0], [-cycle / full, 0.0]).easing(TICKER_EASE)))
}

/// The small player in the footer: what plays, from any screen of the run, with pause and a
/// live line. A press on the title opens its details.
fn now_playing(s: &State, title_w: f32) -> El {
    let st = s.media.status();
    if st.path.is_empty() || !st.error.is_empty() {
        return el().key("now-playing");
    }
    let l = s.lang;
    let i = s.playing_track();
    let title = i.map(|i| s.tracks[i].title.to_uppercase()).unwrap_or_else(|| std::path::Path::new(&st.path).file_stem().map(|x| x.to_string_lossy().to_uppercase()).unwrap_or_default());
    let on = st.playing || st.buffering;
    let p = st.path.clone();
    let mut r = row().key("now-playing").h(30.0).px(8.0).gap(10.0).center_y().border(2.0, ink()).fill(if on { yellow() } else { Color::TRANSPARENT })
        .child(row().key("np-play").size(22.0, 22.0).radius(11.0).center().fill(ink()).cursor(Cursor::Pointer).role("button").label(if on { "Pause" } else { "Play" })
            .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                s.media.toggle(&p);
                tx.wake_after(std::time::Duration::from_millis(100));
            })
            .child(text(if on { "❚❚" } else { "▶" }).font(mono(if on { 9.0 } else { 11.0 }, 600.0)).color(paper())))
        .child(if on { speaker(14.0, ink()) } else { el().size(14.0, 14.0) })
        .child(ticker("np-title", &title, title_w, 11.5, 600.0, ink(), false).cursor(Cursor::Pointer).role("button").label(l.t("Show what plays", "Mostrar lo que suena"))
            .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                if let Some(i) = i {
                    tx.motion_curve(Curve::tween(OPEN_SECS, EASE_OUT));
                    s.open = Some(format!("c{i}"));
                }
            }));
    if on {
        r = r.child(live_line(&s.media.levels(), 70.0, 20.0, ink()));
    }
    r
}

/// Soulseek is quiet because of its search limit: say so, so it does not look stuck.
fn wait_banner(s: &State, quiet: f64, size: [f32; 2]) -> El {
    let l = s.lang;
    let msg = format!(
        "{} · {}",
        l.t(
            "WAITING FOR SOULSEEK: IT ALLOWS 34 SEARCHES EVERY 3:40, SO LONG LISTS PAUSE. IT GOES ON BY ITSELF",
            "ESPERANDO A SOULSEEK: PERMITE 34 BÚSQUEDAS CADA 3:40, ASÍ QUE LAS LISTAS LARGAS HACEN PAUSAS. SIGUE SOLO",
        ),
        clock(quiet)
    );
    let dot = el().size(9.0, 9.0).radius(5.0).fill(ink()).cycle(BLINK);
    let msg = text(msg).key("wait-msg").font(mono(12.0, 600.0)).color(ink());
    let b = if vertical(size) {
        wrap_banner(Some(dot), msg, vec![], false).key("wait-banner")
    } else {
        row().key("wait-banner").w_full().h(40.0).px(14.0).gap(12.0).center_y().child(dot).child(msg.truncate().grow(1.0).min_w(0.0))
    };
    b.border(2.0, ink()).fill(paper()).transition(Transition::offset(0.0, -10.0).combined(Transition::opacity()))
}

/// Tracks in rows, left to right (a narrow window: a list, one track in each row). Under each
/// row is a band that opens to show the details of a track in that row.
fn track_grid(s: &State, width: f32, list: bool) -> El {
    let n = s.tracks.len();
    if n == 0 {
        return col().key("tracks").w_full().grow(1.0).center()
            .child(text(s.lang.t("READING THE TRACK LIST…", "LEYENDO LA LISTA…")).font(mono(13.0, 600.0)).color(muted()).cycle(BLINK));
    }
    let cols = if list { 1 } else { ((width / 250.0).floor() as usize).clamp(1, 6) };
    let cw = width / cols as f32;
    // The space between columns. A list has no columns.
    let pr = if list { 0.0 } else { 10.0 };
    let mut grid = col().key("track-rows").w_full().gap(2.0);
    for r in 0..n.div_ceil(cols) {
        let mut line = row().key(format!("row-{r}")).w_full();
        let mut open = None;
        for i in r * cols..((r + 1) * cols).min(n) {
            let key = format!("c{i}");
            if s.open.as_deref() == Some(key.as_str()) {
                open = Some(key);
            }
            line = line.child(el().key(format!("slot-{i}")).w(cw).pr(pr).child(cell(s, i, &s.tracks[i], s.open.as_deref() == Some(format!("c{i}").as_str()), cw - pr, list)));
        }
        grid = grid.child(line).child(band(s, format!("band-{r}"), open, width - pr));
    }
    col().key("tracks").w_full().grow(1.0).min_h(0.0).pb(10.0).scroll(ScrollSpec { stick_bottom: false }).child(grid)
}

/// Accordion motion: snappy. Almost all of the height arrives in the first frames, then a
/// short soft landing. The content is there from the first frame (no fade).
const EASE_OUT: Easing = Easing::cubic(0.16, 1.0, 0.3, 1.0);
const OPEN_SECS: f32 = 0.16;

fn open_on_press(key: String) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |s: &mut State, tx: &mut Tx| {
        tx.motion_curve(Curve::tween(OPEN_SECS, EASE_OUT));
        s.toggle_open(key.clone());
    }
}

fn cell(s: &State, i: usize, t: &Track, open: bool, width: f32, list: bool) -> El {
    let (l, manual) = (s.lang, s.manual);
    let title = t.title.to_uppercase();
    // This track plays now: a speaker, the title moving, and the live line behind it.
    let st = s.media.status();
    let sounding = s.playing_track() == Some(i) && (st.playing || st.buffering);
    let choosing = t.choosing(manual);
    let (bg, fg, chip): (Color, Color, String) = match t.state {
        _ if choosing => (yellow(), ink(), l.t("PICK ↓", "ELEGÍ ↓").into()),
        TState::Pending => (Color::TRANSPARENT, muted(), String::new()),
        TState::Searching => (Color::TRANSPARENT, ink(), "…".into()),
        TState::Downloading => {
            let p = if t.total > 0 { t.bytes as f32 / t.total as f32 } else { 0.0 };
            (ink(), paper(), format!("{:.0}%", p * 100.0))
        }
        TState::Done => (stripe(i), ink(), if t.youtube { "YT".into() } else { "OK".into() }),
        TState::Failed => (Color::TRANSPARENT, ink(), l.t("TRYING YT…", "PROBANDO YT…").into()),
        TState::YtSearch | TState::YtDownload => (yellow(), ink(), "→ YT".into()),
        TState::Missing => match t.link_state {
            CustomLinkState::Checking => (yellow(), ink(), l.t("CHECKING…", "REVISANDO…").into()),
            CustomLinkState::Ready { .. } => (yellow(), ink(), l.t("READY ↓", "LISTO ↓").into()),
            _ => (Color::TRANSPARENT, muted(), l.t("MISSING", "FALTA").into()),
        },
        TState::Have => (Color::TRANSPARENT, ink(), String::new()),
        TState::Queued => (Color::TRANSPARENT, ink(), l.t("AGAIN ↓", "DE NUEVO ↓").into()),
        TState::Skipped => (Color::TRANSPARENT, muted(), l.t("HAD IT", "YA ESTABA").into()),
    };
    let mut label = text(title.clone()).font(mono(12.5, 600.0)).color(fg).truncate().grow(1.0).min_w(0.0);
    if t.state == TState::Missing {
        label = label.strike(0, title.len(), Some(muted()));
    }
    // The AGAIN and SKIP buttons of a track that is already in the folder.
    let (again, skip) = (l.t("AGAIN", "DE NUEVO"), l.t("SKIP", "SALTEAR"));
    // A list: the title moves when it does not fit, and the artist is next to it when there is room.
    let mut artist = None;
    let mut chip_w = None;
    if list {
        let mini_w = |label: &str| mono_w(label, 10.0) + 12.0 + 4.0 + 3.0;
        let buttons = if t.state == TState::Have { mini_w(again) + mini_w(skip) } else { 0.0 };
        // With room for the artist, the chip has a column of its own, so the artists are in line.
        // The buttons go in that column; what they need more comes from the artist.
        const CHIP_COL: f32 = 86.0;
        let wide = width >= 560.0;
        // The padding, the number and the chip take the rest.
        let free = width - 12.0 - 36.0 - if wide { CHIP_COL } else { mono_w(&chip, 11.0) + 6.0 } - 8.0;
        let artist_col = if wide { (free * 0.32).min(260.0) } else { 0.0 };
        let title_w = (free - if wide { artist_col + 14.0 } else { buttons }).max(40.0);
        let artist_w = artist_col - (buttons - CHIP_COL).max(0.0);
        if wide {
            chip_w = Some((CHIP_COL - buttons).max(0.0));
        }
        label = ticker("title", &title, title_w, 12.5, 600.0, fg, t.state == TState::Missing);
        if artist_w > 0.0 {
            artist = Some(text(t.artist.to_uppercase()).key("artist").font(mono(11.0, 600.0)).color(fg.alpha(0.8)).w(artist_w).ml(14.0).truncate());
        }
    } else if sounding {
        // Room for the number, the speaker and the chip.
        let w = (width - 12.0 - 36.0 - 20.0 - mono_w(&chip, 11.0) - 8.0 - 10.0).max(40.0);
        label = row().w(w).mr(16.0).child(ticker("title", &title, w, 12.5, 600.0, fg, false));
    }
    let mut chip_el = text(chip).font(mono(11.0, 600.0)).color(fg).ml(8.0);
    if let Some(w) = chip_w {
        chip_el = chip_el.w(w).align(Align::End).truncate();
    }
    if choosing || matches!(t.state, TState::Searching | TState::Failed | TState::YtSearch | TState::YtDownload) {
        chip_el = chip_el.cycle(BLINK);
    }
    let mut r = row().key(format!("t{i}")).w_full().h(24.0).pl(6.0).pr(6.0).center_y().fill(bg)
        .cursor(Cursor::Pointer).role("button").label(format!("{} details", t.title))
        .on_press_tx(open_on_press(format!("c{i}")))
        // Hover play: a short wait, so sweeping the mouse across the grid plays nothing.
        .on_hover_change(move |s: &mut State, inside: bool, tx: &mut Tx| {
            s.hover_track(i, inside);
            tx.wake_after(std::time::Duration::from_millis(60));
        })
        .hover_delays(std::time::Duration::from_millis(80), std::time::Duration::ZERO)
        .motion(Spring::new(0.35, 0.1))
        .transition(Transition::offset(0.0, 12.0).combined(Transition::opacity()))
        .enter_delay((i as f32 * 0.018).min(1.2));
    if open {
        r = r.outline(2.0, 1.0, ink());
    }
    // A red fill that grows behind the title as bytes arrive. It is always there (empty when
    // not downloading), so the row keeps the same children in every state.
    let p = if t.state == TState::Downloading && t.total > 0 { t.bytes as f32 / t.total as f32 } else { 0.0 };
    r = r.child(el().key("fill").absolute(0.0, 0.0).h_full().w_frac(p).fill(if p > 0.0 { red() } else { Color::TRANSPARENT }).motion(Spring::new(0.5, 0.0)));
    r = r.child(if sounding {
        el().key("live").absolute(0.0, 0.0).child(live_line(&s.media.levels(), width, 24.0, fg.alpha(0.55)))
    } else {
        el().key("live")
    });
    // Where the song was left: a thin line on the bottom edge.
    let left_at = s.playable(i).and_then(|p| s.media.position(&p)).unwrap_or(0.0);
    let len = if t.duration > 0 { t.duration as f64 } else { 0.0 };
    let frac = if len > 0.0 { (left_at / len).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let line_color = if bg == ink() { paper() } else if bg == yellow() || bg == red() || bg == stripe(i) && matches!(i % 7, 0 | 2) { ink() } else { red() };
    r = r.child(el().key("left-at").absolute(0.0, 22.0).h(2.0).w_frac(frac).fill(if frac > 0.0 { line_color } else { Color::TRANSPARENT }));
    r = r.child(if sounding {
            el().key("num").w(36.0).child(speaker(14.0, fg))
        } else {
            text(format!("{:>2}.", i + 1)).key("num").font(mono(12.0, 500.0)).color(fg).w(36.0)
        })
        .child(label.key("title"));
    if let Some(a) = artist {
        r = r.child(a);
    }
    r = r.child(chip_el.key("chip"));
    if t.state == TState::Have {
        // The question, next to the song.
        let mini = |key: &str, label: &'static str, dark: bool| {
            let (bg, fg) = if dark { (ink(), paper()) } else { (yellow(), ink()) };
            row().key(key).h(18.0).px(6.0).ml(4.0).center().fill(bg).border(1.5, ink()).cursor(Cursor::Pointer).role("button").label(label)
                .hover(red())
                .child(text(label).font(mono(10.0, 600.0)).color(fg))
        };
        r = r.child(mini("again", again, false).on_press(move |s: &mut State| s.decide(i, true)))
            .child(mini("skip", skip, true).on_press(move |s: &mut State| s.decide(i, false)));
    }
    // The finished file (or the one that was in the folder already) drags out to another app.
    drags(r, if t.path.is_empty() { &t.have } else { &t.path })
}

// ------------------------------------------------------------------ drag out

/// What a drag of a downloaded song carries into another app (a DJ program, Finder, a chat):
/// the file. None when there is no file (a demo path, or it was moved): the press stays a press.
pub fn drag_item(path: &str) -> Option<DragItem> {
    (!path.is_empty() && !path.starts_with("demo://") && std::path::Path::new(path).is_file()).then(|| DragItem::new().file(path).opaque(paper()))
}

/// `e` can be dragged out of the window as the file `path`. A press without a move is still a
/// press, and the buttons inside `e` keep their own presses.
fn drags(e: El, path: &str) -> El {
    if path.is_empty() {
        return e;
    }
    let p = path.to_string();
    e.drag_out(move |_: &State| drag_item(&p))
}

// ------------------------------------------------------------------ details

const PANEL_H: f32 = 236.0;
/// The panel of a track with nothing to show yet (no file, no peer): just the names.
const PANEL_SMALL_H: f32 = 118.0;

/// A band narrower than this has the compact panel and the compact file rows.
const COMPACT_W: f32 = 750.0;
/// The compact panel: its padding, its cover, a line of facts, the player and the links.
const C_PAD: f32 = 14.0;
const C_COVER: f32 = 56.0;
const C_FACT_H: f32 = 32.0;
const C_PLAYER_H: f32 = 46.0;
const C_LINKS_H: f32 = 16.0;
const C_GAP: f32 = 10.0;

fn panel_small(d: &Detail) -> bool {
    d.path.is_empty() && d.peer.is_empty() && d.size == 0 && !d.moved && d.source.is_empty()
}

fn panel_h(l: Lang, d: &Detail, width: f32) -> f32 {
    if width >= COMPACT_W {
        return if panel_small(d) { PANEL_SMALL_H } else { PANEL_H };
    }
    let head = C_PAD * 2.0 + C_COVER;
    if panel_small(d) {
        return head;
    }
    let lines = fact_lines(&facts_of(l, d), width - C_PAD * 2.0).len() as f32;
    head + if lines > 0.0 { C_GAP + lines * C_FACT_H + (lines - 1.0) * 6.0 } else { 0.0 } + C_GAP + C_PLAYER_H + if has_links(d) { C_GAP + C_LINKS_H } else { 0.0 }
}

/// The panel has a link to the folder or to YouTube.
fn has_links(d: &Detail) -> bool {
    (!d.path.is_empty() && !d.path.starts_with("demo://") && !d.preview) || !d.url.is_empty()
}

/// What is known about a file: where it came from, its quality, how fast it came.
fn facts_of(l: Lang, d: &Detail) -> Vec<(&'static str, String)> {
    let source = match d.source.as_str() {
        "soulseek" => "SOULSEEK",
        "youtube" => "YOUTUBE MUSIC",
        _ => "",
    };
    let mut out = vec![(l.t("SOURCE", "FUENTE"), source.to_string())];
    if d.source == "soulseek" {
        out.push((l.t("FROM", "DE"), d.peer.to_uppercase()));
    }
    out.push((l.t("QUALITY", "CALIDAD"), if d.bitrate > 0 { format!("{} KBPS", d.bitrate) } else { String::new() }));
    out.push((l.t("SIZE", "TAMAÑO"), if d.size > 0 { fmt_size(d.size) } else { String::new() }));
    out.push((l.t("AVG SPEED", "VEL. MEDIA"), if d.speed() > 0.0 { fmt_speed(d.speed() as f32) } else { String::new() }));
    out.push((l.t("TOOK", "TARDÓ"), if d.took() > 0.0 { clock(d.took()) } else { String::new() }));
    out.retain(|(_, v)| !v.is_empty());
    out
}

const FACT_GAP: f32 = 22.0;

/// The facts in lines that fit `width`. The compact panel puts them in lines itself, so its
/// height is known before the layout.
fn fact_lines<'a>(facts: &'a [(&'static str, String)], width: f32) -> Vec<&'a [(&'static str, String)]> {
    let (mut lines, mut start, mut x) = (Vec::new(), 0, 0.0);
    for (k, (label, value)) in facts.iter().enumerate() {
        let w = mono_w(label, 10.0).max(mono_w(value, 13.0));
        if k > start && x + FACT_GAP + w > width {
            lines.push(&facts[start..k]);
            (start, x) = (k, w);
        } else {
            x += w + if k > start { FACT_GAP } else { 0.0 };
        }
    }
    if start < facts.len() {
        lines.push(&facts[start..]);
    }
    lines
}

fn fact(label: &str, value: &str) -> El {
    col().key(format!("fact-{label}")).gap(3.0)
        .child(text(label.to_string()).font(mono(10.0, 600.0)).color(paper().alpha(0.55)))
        .child(text(value.to_string()).font(mono(13.0, 600.0)).color(paper()))
}

/// Inline custom YouTube URL input for a missing track (ready to accept other link types later).
/// Shows live checking state, verified title/length when ready, and a download icon button.
fn missing_link_row(s: &State, i: usize, t: &Track, width: f32, dark: bool) -> (El, f32) {
    let l = s.lang;
    let narrow = width < 600.0;
    let px = if width < COMPACT_W { 14.0 } else if dark { 18.0 } else { 28.0 };
    let fg = if dark { paper() } else { ink() };
    let dim = if dark { paper().alpha(0.55) } else { muted() };
    let ok_color = if dark { hex("#5fdcb4").unwrap_or(Color::WHITE) } else { c("#1d7a44") };
    let bg = if dark { ink() } else { paper() };

    let input = text_input(&t.link_edit, mono(12.5, 500.0))
        .key(format!("ml-in-{i}"))
        .single_line()
        .w_full()
        .color(ink())
        .caret(ink(), red().alpha(0.25))
        .placeholder(l.t("PASTE YOUTUBE LINK…", "PEGÁ UN LINK DE YOUTUBE…"), muted())
        .on_edit(move |s: &mut State| &mut s.tracks[i].link_edit)
        .on_submit(move |s: &mut State, _: &mut Tx| {
            if matches!(s.tracks.get(i).map(|x| &x.link_state), Some(CustomLinkState::Ready { .. })) {
                s.download_custom_link(i);
            } else {
                s.sync_custom_links();
            }
        });
    let boxed = row()
        .key(format!("ml-box-{i}"))
        .h(30.0)
        .px(10.0)
        .center_y()
        .border(2.0, if matches!(t.link_state, CustomLinkState::Invalid | CustomLinkState::Error(_)) { red() } else if matches!(t.link_state, CustomLinkState::Ready { .. }) { ok_color } else { ink() })
        .fill(Color::WHITE)
        .child(input);

    let dl_btn = |ready: bool| -> Option<El> {
        if !ready {
            return None;
        }
        Some(
            row()
                .key(format!("ml-dl-{i}"))
                .size(30.0, 30.0)
                .center()
                .border(2.0, if dark { yellow() } else { ink() })
                .fill(if dark { yellow() } else { ink() })
                .hover(red())
                .cursor(Cursor::Pointer)
                .role("button")
                .label(l.t("Download from YouTube link", "Descargar desde link de YouTube"))
                .on_press(move |s: &mut State| s.download_custom_link(i))
                .child(text("↓").font(mono(16.0, 700.0)).color(if dark { ink() } else { paper() })),
        )
    };

    let status_el: Option<El> = match &t.link_state {
        CustomLinkState::Empty => None,
        CustomLinkState::Invalid => Some(text(l.t("NOT A YOUTUBE LINK", "NO ES UN LINK DE YOUTUBE")).font(mono(11.0, 600.0)).color(red()).truncate()),
        CustomLinkState::Checking => Some(
            row().gap(6.0).center_y()
                .child(el().size(7.0, 7.0).radius(4.0).fill(fg).cycle(BLINK))
                .child(text(l.t("CHECKING LINK…", "REVISANDO LINK…")).font(mono(11.0, 600.0)).color(dim).cycle(BLINK)),
        ),
        CustomLinkState::Ready { title, duration, .. } => {
            let len = if *duration > 0 { format!(" · {}", clock(*duration as f64)) } else { String::new() };
            let label = format!("✓ {}{len}", title.to_uppercase());
            Some(text(label).font(mono(11.0, 600.0)).color(ok_color).truncate())
        }
        CustomLinkState::Downloading => Some(
            row().px(8.0).py(3.0).fill(yellow())
                .child(text(l.t("DOWNLOADING…", "DESCARGANDO…")).font(mono(11.0, 700.0)).color(ink()).cycle(BLINK)),
        ),
        CustomLinkState::Error(_) => Some(text(l.t("LINK UNAVAILABLE", "LINK NO DISPONIBLE")).font(mono(11.0, 600.0)).color(red()).truncate()),
    };

    let ready = matches!(t.link_state, CustomLinkState::Ready { .. });
    if narrow {
        let mut line1 = row().w_full().gap(8.0).center_y().child(boxed.grow(1.0).min_w(0.0));
        if let Some(btn) = dl_btn(ready) {
            line1 = line1.child(btn);
        }
        let has_status = status_el.is_some();
        let mut c = col().key(format!("ml-row-{i}")).w_full().px(px).py(7.0).gap(6.0).fill(bg).child(line1);
        if let Some(st) = status_el {
            c = c.child(st.w_full());
        }
        if !dark {
            c = c.child(el().w_full().h(1.0).fill(ink().alpha(0.14)));
        }
        let h = if has_status { 68.0 } else { 46.0 };
        (c, h)
    } else {
        let mut r = row().key(format!("ml-row-{i}")).w_full().h(44.0).px(px).gap(12.0).center_y().fill(bg)
            .child(boxed.w((width * 0.42).clamp(240.0, 420.0)));
        if let Some(st) = status_el {
            r = r.child(st.grow(1.0).min_w(0.0));
        } else {
            r = r.child(text(l.t("YOUTUBE LINK", "LINK DE YOUTUBE")).font(mono(11.0, 500.0)).color(dim).grow(1.0).min_w(0.0));
        }
        if let Some(btn) = dl_btn(ready) {
            r = r.child(btn);
        }
        let wrapped = if dark {
            r
        } else {
            col().key(format!("ml-wrap-{i}")).w_full().child(r).child(el().w_full().h(1.0).fill(ink().alpha(0.14)))
        };
        (wrapped, 45.0)
    }
}

/// The band under a row: closed (no height), or open with the details of `open`.
fn band(s: &State, key: String, open: Option<String>, width: f32) -> El {
    let detail = open.as_deref().and_then(|k| s.detail_of(k).map(|d| (k.to_string(), d)));
    // A track of this run also shows its Soulseek files, under the details.
    let files = detail.as_ref().and_then(|(k, _)| {
        let i = k.strip_prefix('c')?.parse::<usize>().ok()?;
        let t = s.tracks.get(i)?;
        (t.in_run || !t.cands.is_empty()).then(|| cand_list(s, i, t, width))
    });
    let missing_link = detail.as_ref().and_then(|(k, _)| {
        let i = k.strip_prefix('c')?.parse::<usize>().ok()?;
        let t = s.tracks.get(i)?;
        (t.state == TState::Missing).then(|| missing_link_row(s, i, t, width, true))
    });
    let files_h = files.as_ref().map_or(0.0, |(_, h)| *h);
    let missing_h = missing_link.as_ref().map_or(0.0, |(_, h)| *h);
    let mut b = el().key(key).w_full().h(detail.as_ref().map_or(0.0, |(_, d)| panel_h(s.lang, d, width) + files_h + missing_h + 10.0)).clip_rounded(0.0).motion(Spring::new(OPEN_SECS, 0.0));
    if let Some((k, d)) = detail {
        let mut c = col().key(format!("open-{k}")).w_full().child(detail_panel(s, &k, &d, width));
        if let Some((ml, _)) = missing_link {
            c = c.child(ml);
        }
        if let Some((f, _)) = files {
            c = c.child(f);
        }
        b = b.child(c);
    }
    b
}

/// Rows of files shown at most.
const CAND_ROWS: usize = 8;
const CAND_ROW_H: f32 = 30.0;
/// A file in a narrow band: three short lines.
const CAND_ROW_COMPACT_H: f32 = 62.0;

/// "FLAC 16/44.1", "MP3 320", "M4A 256".
fn format_label(c: &crate::backend::Cand) -> String {
    let ext = c.ext.to_uppercase();
    if matches!(c.ext.as_str(), "flac" | "wav" | "aif" | "aiff" | "ape" | "wv" | "alac") {
        match (c.bit_depth, c.sample_rate) {
            (b, r) if b > 0 && r > 0 => format!("{ext} {b}/{}", fmt_khz(r)),
            (_, r) if r > 0 => format!("{ext} {}", fmt_khz(r)),
            _ => ext,
        }
    } else if c.bitrate > 0 {
        format!("{ext} {}", c.bitrate)
    } else {
        ext
    }
}

fn fmt_khz(hz: u32) -> String {
    let k = hz as f32 / 1000.0;
    if (k - k.round()).abs() < 0.05 { format!("{:.0}", k) } else { format!("{:.1}", k) }
}

/// The Soulseek files of track `i`: what tells if it is the right song (length, name) and if it
/// comes fast (free slot or queue, speed, time). Click one to download it. Returns the height.
fn cand_list(s: &State, i: usize, t: &Track, width: f32) -> (El, f32) {
    let l = s.lang;
    let compact = width < COMPACT_W;
    let px = if compact { 12.0 } else { 18.0 };
    let light = paper().alpha(0.55);
    let can_pick = t.in_run && !matches!(t.state, TState::Done | TState::Missing | TState::Failed | TState::YtSearch | TState::YtDownload);
    let head_text = if t.cands.is_empty() {
        if t.settled || !matches!(t.state, TState::Pending | TState::Searching) { l.t("NO FILES ON SOULSEEK", "NO HAY ARCHIVOS EN SOULSEEK").to_string() } else { l.t("SEARCHING SOULSEEK…", "BUSCANDO EN SOULSEEK…").to_string() }
    } else {
        let n = t.cands.len();
        let more = if t.settled { String::new() } else { l.t(" · MORE ARE COMING…", " · LLEGAN MÁS…").to_string() };
        match l {
            Lang::En => format!("{n} FILE{} ON SOULSEEK, BEST FIRST{more}", if n == 1 { "" } else { "S" }),
            Lang::Es => format!("{n} ARCHIVO{} EN SOULSEEK, EL MEJOR PRIMERO{more}", if n == 1 { "" } else { "S" }),
        }
    };
    let yt = can_pick && s.settings.fallback;
    let yt_label = l.t("USE YOUTUBE MUSIC →", "USAR YOUTUBE MUSIC →");
    let head_el = if compact {
        // The text moves when it does not fit next to the YouTube link.
        ticker("cands-title", &head_text, (width - px * 2.0 - if yt { mono_w(yt_label, 11.0) + 14.0 } else { 0.0 }).max(60.0), 11.0, 600.0, light, false)
    } else {
        text(head_text).font(mono(11.0, 600.0)).color(light).truncate()
    };
    let mut head = row().key("cands-head").w_full().h(28.0).gap(14.0).center_y().child(head_el.grow(1.0).min_w(0.0));
    if yt {
        head = head.child(text(yt_label).key("cand-yt").font(mono(11.0, 600.0)).color(paper()).cursor(Cursor::Pointer).role("button")
            .on_press(move |s: &mut State| s.pick(i, None)));
    }
    let mut list = col().key(format!("cands-{i}")).w_full().px(px).pb(12.0).fill(ink()).transition(Transition::none()).instant_changes().child(head);
    let rows = t.cands.len().min(CAND_ROWS);
    for (k, c) in t.cands.iter().take(CAND_ROWS).enumerate() {
        list = list.child(cand_row(s, i, t, k, c, can_pick, if compact { Some(width - px * 2.0) } else { None }));
    }
    let h = 28.0 + rows as f32 * if compact { CAND_ROW_COMPACT_H } else { CAND_ROW_H } + 12.0;
    (list, h)
}

/// `compact` is the width of the row in a narrow band, where it has three lines.
#[allow(clippy::too_many_arguments)]
fn cand_row(s: &State, i: usize, t: &Track, k: usize, c: &crate::backend::Cand, can_pick: bool, compact: Option<f32>) -> El {
    let l = s.lang;
    let current = t.cand == Some(c.id);
    let green = hex("#5fdcb4").unwrap_or(Color::WHITE);
    // Green: the right song from a free peer. Yellow: the song, but a wait or a doubt. Red: maybe not the song.
    let dot = if c.failed { muted() } else if c.fit >= 90 && c.free { green } else if c.fit >= 75 { yellow() } else { red() };
    let fg = if c.failed { paper().alpha(0.35) } else { paper() };
    let dim = paper().alpha(if c.failed { 0.25 } else { 0.55 });
    let cell_text = |key: &str, v: String, w: f32, color: Color| text(v).key(key).font(mono(11.5, 600.0)).color(color).w(w).truncate();
    // The length, and how far it is from Spotify's.
    let len = if c.duration > 0 {
        let d = c.duration as i64 - t.duration as i64;
        if t.duration == 0 || d.abs() <= 2 { clock(c.duration as f64) } else { format!("{} {}{}S", clock(c.duration as f64), if d > 0 { "+" } else { "−" }, d.abs()) }
    } else {
        "—".into()
    };
    let len_color = if c.duration > 0 && t.duration > 0 && (c.duration as i64 - t.duration as i64).abs() > 5 { red() } else { fg };
    let wait = if c.free { l.t("FREE NOW", "LIBRE YA").to_string() } else { format!("{} {}", l.t("QUEUE", "COLA"), c.queue) };
    let eta = if c.eta > 0 { format!("~{}", clock(c.eta as f64)) } else { String::new() };
    let speed = if c.speed > 0 { fmt_speed(c.speed as f32) } else { "—".into() };
    let file = if c.folder.is_empty() { c.file.clone() } else { format!("{}  ·  {}", c.file, c.folder) };
    // It sent good files before (peer memory).
    let known = (c.known && !c.failed).then(|| row().px(5.0).py(1.0).border(1.0, green).child(text(l.t("KNOWN", "CONOCIDO")).font(mono(10.0, 600.0)).color(green)));
    let best = (k == 0 && !c.failed).then(|| row().px(5.0).py(1.0).fill(green).child(text(l.t("BEST", "MEJOR")).font(mono(10.0, 600.0)).color(ink())));
    let mut r = row().key(format!("cand-{}", c.id)).w_full().px(6.0);
    // The lines of a compact row; the action goes at the end of the first one.
    let mut top = None;
    let mut rest = Vec::new();
    if let Some(w) = compact {
        // 1: is it the song (format, length). 2: does it come fast. 3: who has it, and the file name.
        let mut first = row().w_full().h(20.0).gap(10.0).center_y()
            .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
            .child(text(format_label(c)).key("fmt").font(mono(11.5, 600.0)).color(fg))
            .child(text(len).key("len").font(mono(11.5, 600.0)).color(len_color))
            .child(el().grow(1.0));
        if let Some(b) = best {
            first = first.child(b);
        }
        let mut second = row().w_full().h(16.0).pl(18.0).gap(12.0).center_y()
            .child(text(wait).key("wait").font(mono(11.0, 600.0)).color(if c.free { fg } else { yellow() }))
            .child(text(speed).key("speed").font(mono(11.0, 600.0)).color(fg))
            .child(text(fmt_size(c.size)).key("size").font(mono(11.0, 500.0)).color(dim))
            .child(text(eta).key("eta").font(mono(11.0, 500.0)).color(dim).truncate().grow(1.0).min_w(0.0));
        if let Some(b) = known {
            second = second.child(b);
        }
        let third = row().w_full().h(16.0).pl(18.0).center_y()
            .child(ticker("file", &format!("{} · {}", c.user.to_uppercase(), file), (w - 12.0 - 18.0).max(60.0), 11.0, 400.0, dim, false));
        r = r.h(CAND_ROW_COMPACT_H);
        top = Some(first);
        rest = vec![second, third];
    } else {
        r = r.h(CAND_ROW_H).gap(12.0).center_y()
            .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
            .child(cell_text("fmt", format_label(c), 92.0, fg))
            .child(cell_text("size", fmt_size(c.size), 66.0, fg))
            .child(cell_text("len", len, 92.0, len_color))
            .child(cell_text("wait", wait, 86.0, if c.free { fg } else { yellow() }))
            .child(cell_text("speed", speed, 78.0, fg))
            .child(cell_text("eta", eta, 52.0, dim))
            .child(text(c.user.to_uppercase()).key("user").font(mono(11.5, 600.0)).color(fg).w(130.0).truncate())
            .child(text(file).key("file").font(mono(11.0, 400.0)).color(dim).truncate().grow(1.0).min_w(0.0));
        if let Some(b) = known {
            r = r.child(b);
        }
        if let Some(b) = best {
            r = r.child(b);
        }
    }
    let action = if current {
        let label = match t.state {
            TState::Downloading => l.t("DOWNLOADING", "BAJANDO"),
            TState::Done => l.t("THIS ONE", "ESTE"),
            _ => l.t("ASKING…", "PIDIENDO…"),
        };
        row().key("act").h(20.0).px(8.0).center().fill(red()).child(text(label).font(mono(10.5, 600.0)).color(paper()))
    } else if c.failed {
        row().key("act").h(20.0).px(8.0).center().child(text(l.t("FAILED", "FALLÓ")).font(mono(10.5, 600.0)).color(paper().alpha(0.4)))
    } else if can_pick {
        row().key("act").h(20.0).px(8.0).center().border(1.5, paper()).child(text(l.t("PICK", "ELEGIR")).font(mono(10.5, 600.0)).color(paper()))
    } else {
        el().key("act")
    };
    r = match top {
        Some(first) => {
            let mut lines = col().w_full().h_full().gap(2.0).justify_center().child(first.child(action));
            for x in rest {
                lines = lines.child(x);
            }
            r.child(lines)
        }
        None => r.child(action),
    };
    if current {
        r = r.fill(paper().alpha(0.12));
    }
    if can_pick && !current && !c.failed {
        let id = c.id;
        r = r.cursor(Cursor::Pointer).role("button").label(format!("Download {} from {}", c.file, c.user)).hover(paper().alpha(0.08))
            .on_press(move |s: &mut State| s.pick(i, Some(id)));
    }
    r
}

fn detail_panel(s: &State, key: &str, d: &Detail, width: f32) -> El {
    let l = s.lang;
    let light = paper().alpha(0.55);
    let compact = width < COMPACT_W;

    // The cover, or a block in the stripe colour with the first letter.
    let ph = panel_h(l, d, width);
    let side = if compact { C_COVER } else { ph - 36.0 };
    let mut cover = el().key("cover").size(side, side).border(2.0, paper()).clip_rounded(0.0);
    let pic = if d.path.is_empty() && d.cover.is_empty() { Cover::None } else { s.media.cover(&d.path, &d.cover) };
    cover = match pic {
        Cover::Ready(px) => cover.pixels_fit(&px, SurfaceFit::Fill),
        Cover::Loading => cover.fill(paper().alpha(0.08)),
        Cover::None => {
            let i = d.title.bytes().map(|b| b as usize).sum::<usize>();
            let letter: String = d.title.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
            cover.fill(stripe(i)).center().child(text(letter).font(display(if compact { 34.0 } else if ph < PANEL_H { 60.0 } else { 120.0 })).color(ink()))
        }
    };

    if !d.preview {
        cover = drags(cover, &d.path);
    }

    let all_facts = facts_of(l, d);
    let mut facts = row().key("facts").gap(26.0).flex_wrap();
    for (label, value) in &all_facts {
        facts = facts.child(fact(label, value));
    }

    let sub = [d.artist.clone(), d.album.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    let title_row = row().key("title-row").w_full().gap(14.0).center_y()
        .child(text(d.title.to_uppercase()).font(display(40.0)).color(paper()).truncate().shrink().min_w(0.0))
        .child(row().px(8.0).py(3.0).fill(if d.bad { red() } else { yellow() })
            .child(text(d.status.clone()).font(mono(11.0, 600.0)).color(ink())));

    let mut links = row().key("links").gap(22.0).center_y();
    if !d.path.is_empty() && !d.path.starts_with("demo://") && !d.preview {
        let p = d.path.clone();
        links = links.child(text(l.t("SHOW IN FOLDER ↗", "MOSTRAR EN LA CARPETA ↗")).key("reveal").font(mono(12.0, 600.0)).color(paper()).cursor(Cursor::Pointer).role("link")
            .on_press(move |_: &mut State| reveal(&p)));
    }
    if !d.path.is_empty() && !d.preview {
        links = links.child(delete_control(s, "delete", &d.path, true, false));
    }
    if !d.url.is_empty() {
        let u = d.url.clone();
        links = links.child(text(l.t("OPEN ON YOUTUBE ↗", "ABRIR EN YOUTUBE ↗")).key("yt").font(mono(12.0, 600.0)).color(paper()).cursor(Cursor::Pointer).role("link")
            .on_press_tx(move |_: &mut State, tx: &mut Tx| {
                let _ = tx.open_url(&u);
            }));
    }

    let player_el = if d.path.is_empty() {
        text(if d.moved {
            l.t("THE FILE IS NOT IN THE FOLDER ANY MORE.", "EL ARCHIVO YA NO ESTÁ EN LA CARPETA.")
        } else if d.source == "youtube" {
            l.t("THE PLAYER SHOWS UP WHEN THE TRACK IS DOWNLOADED.", "EL REPRODUCTOR APARECE CUANDO LA CANCIÓN SE DESCARGA.")
        } else {
            l.t("YOU CAN LISTEN AS SOON AS IT STARTS TO DOWNLOAD.", "LA PODÉS ESCUCHAR APENAS EMPIECE A DESCARGARSE.")
        }).key("no-player").font(mono(12.0, 500.0)).color(light)
    } else {
        player(s, &d.path, d.duration as f64, width)
    };

    if compact {
        // A column: the cover and the names, the facts in lines, the player, the links.
        let status = row().px(6.0).py(2.0).fill(if d.bad { red() } else { yellow() })
            .child(text(d.status.clone()).font(mono(10.0, 600.0)).color(ink()));
        let names = col().key("names").grow(1.0).min_w(0.0).h(C_COVER).justify_between()
            .child(text(d.title.to_uppercase()).font(display(26.0)).color(paper()).truncate().w_full())
            .child(row().w_full().gap(8.0).center_y()
                .child(status)
                .child(text(sub.to_uppercase()).font(mono(11.0, 500.0)).color(light).truncate().grow(1.0).min_w(0.0)));
        let mut c = col().key(format!("panel-{key}")).w_full().h(ph).padding(C_PAD).gap(C_GAP).fill(ink())
            .transition(Transition::none())
            .instant_changes()
            .child(row().w_full().h(C_COVER).gap(12.0).child(cover).child(names));
        if panel_small(d) {
            return c;
        }
        let lines = fact_lines(&all_facts, width - C_PAD * 2.0);
        if !lines.is_empty() {
            let mut block = col().key("facts").w_full().gap(6.0);
            for line in lines {
                let mut r = row().h(C_FACT_H).gap(FACT_GAP);
                for (label, value) in line {
                    r = r.child(fact(label, value));
                }
                block = block.child(r);
            }
            c = c.child(block);
        }
        let slot = if d.path.is_empty() { player_el.w_full().wrap().max_lines(3) } else { player_el };
        c = c.child(row().w_full().h(C_PLAYER_H).center_y().child(slot));
        return if has_links(d) { c.child(links.h(C_LINKS_H)) } else { c };
    }
    let small = ph < PANEL_H;
    let player_el = if small { el().key("no-player") } else { player_el };
    row().key(format!("panel-{key}")).w_full().h(ph).padding(18.0).gap(22.0).fill(ink())
        // Everything inside is there from the first frame; only the band's height moves.
        .transition(Transition::none())
        .instant_changes()
        .child(cover)
        .child(col().key("info").grow(1.0).min_w(0.0).h_full().gap(10.0)
            .child(col().key("names").w_full().gap(2.0).child(title_row)
                .child(text(sub.to_uppercase()).font(mono(12.0, 500.0)).color(light).truncate()))
            .child(facts)
            .child(el().grow(1.0))
            .child(player_el)
            .child(links))
}

/// The length of `path` in seconds: from the player, the waveform, or Spotify.
pub fn track_len(s: &State, path: &str, spotify: f64) -> f64 {
    let st = s.media.status();
    if st.path == path && st.dur > 0.0 {
        return st.dur;
    }
    if let Wave::Ready(_, d) = s.media.wave(path) {
        return d;
    }
    spotify
}

/// Play / pause, the time, and a waveform to scrub through.
fn player(s: &State, path: &str, spotify: f64, width: f32) -> El {
    // In a narrow band the times go under the waveform, and the waveform has fewer bars.
    let compact = width < COMPACT_W;
    let st = s.media.status();
    let mine = st.path == path;
    // A preview: the file is still downloading. Only the part on disk plays.
    let grow = s.media.growing(path).filter(|g| !g.complete());
    let len = match grow {
        Some(g) if g.secs > 0.0 => g.secs,
        _ => track_len(s, path, spotify),
    };
    let ready = grow.map(|g| g.playable());
    let pos = match &s.scrub {
        Some((p, f)) if p == path => *f as f64 * len,
        _ if mine => st.pos,
        // Explore plays from the start.
        _ if s.explore.open => 0.0,
        // Where it was left (also by a hover play).
        _ => s.media.position(path).unwrap_or(0.0),
    };
    let frac = if len > 0.0 { (pos / len).clamp(0.0, 1.0) as f32 } else { 0.0 };
    // The part that can play, 0 to 1.
    let have = match ready {
        Some(r) if len > 0.0 => (r / len).clamp(0.0, 1.0) as f32,
        Some(_) => 0.0,
        None => 1.0,
    };
    let playing = mine && (st.playing || st.buffering);
    let p = path.to_string();
    let bs = if compact { 40.0 } else { 46.0 };
    let button = row().key("play").size(bs, bs).radius(bs / 2.0).center().fill(paper()).cursor(Cursor::Pointer).role("button")
        .label(if playing { "Pause" } else { "Play" })
        .hover(red())
        .press_scale(0.94)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            if s.demo || p.starts_with("demo://") {
                return;
            }
            if s.explore.open {
                s.explore_toggle(&p);
            } else {
                s.media.toggle(&p);
            }
            tx.wake_after(std::time::Duration::from_millis(100));
        })
        .child(text(if playing { "❚❚" } else { "▶" }).font(mono(if playing { 14.0 } else { 18.0 }, 600.0)).color(ink()));

    let wave_h = if compact { 30.0 } else { 52.0 };
    let mut bars = row().key("wave").h(wave_h).grow(1.0).min_w(0.0).gap(2.0).items_center().cursor(Cursor::Pointer);
    match s.media.wave(path) {
        Wave::Ready(peaks, _) => {
            // A bar and its gap need 4 points: in a narrow band, some bars become one.
            let room = if compact { ((width - C_PAD * 2.0 - bs - 12.0) / 4.0).max(8.0) as usize } else { peaks.len() };
            let step = peaks.len().div_ceil(room.max(1)).max(1);
            let n = peaks.len().div_ceil(step);
            for (k, group) in peaks.chunks(step).enumerate() {
                let v = group.iter().copied().fold(0.0f32, f32::max);
                let x = (k as f32 + 0.5) / n as f32;
                let on = x <= frac;
                // Not downloaded yet: a low, faint line.
                let (h, color) = if x > have { (3.0, paper().alpha(0.14)) } else { (4.0 + v * (wave_h - 6.0), if on { red() } else { paper().alpha(0.4) }) };
                bars = bars.child(el().key(format!("b{k}")).grow(1.0).h(h).radius(1.0).fill(color));
            }
        }
        Wave::Loading if grow.is_some() => {
            // The start of a preview: the downloaded part as a bar.
            bars = bars.child(el().key("got").h(6.0).w_frac(have.max(0.01)).radius(3.0).fill(paper().alpha(0.4)))
                .child(el().key("left").h(2.0).grow(1.0).fill(paper().alpha(0.14)));
        }
        Wave::Loading => bars = bars.child(text(s.lang.t("READING THE WAVEFORM…", "LEYENDO LA ONDA…")).font(mono(11.0, 500.0)).color(paper().alpha(0.5)).cycle(BLINK)),
        Wave::Failed => bars = bars.child(el().grow(1.0).h(2.0).fill(paper().alpha(0.4))),
    }
    let p = path.to_string();
    bars = bars.on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
        if s.demo || p.starts_with("demo://") {
            return;
        }
        let f = (d.x / d.w.max(1.0)).clamp(0.0, 1.0);
        match d.phase {
            DragPhase::Down | DragPhase::Move => {
                // Only to where it has downloaded.
                let f = match s.media.growing(&p).filter(|g| !g.complete()) {
                    Some(g) if g.secs > 0.0 => f.min((g.playable() / g.secs) as f32),
                    _ => f,
                };
                s.scrub = Some((p.clone(), f));
            }
            DragPhase::Up => {
                let f = s.scrub.take().map_or(f, |(_, f)| f);
                let len = match s.media.growing(&p).filter(|g| !g.complete()) {
                    Some(g) if g.secs > 0.0 => g.secs,
                    _ => track_len(s, &p, spotify),
                };
                if len > 0.0 {
                    s.media.seek(&p, f as f64 * len);
                    tx.wake_after(std::time::Duration::from_millis(100));
                }
            }
        }
    });
    if compact {
        // The note (an error, or how much of a preview is ready) goes between the two times.
        let l = s.lang;
        let note = if mine && !st.error.is_empty() {
            text(st.error.to_uppercase()).font(mono(10.0, 600.0)).color(red())
        } else if let Some(rd) = ready {
            let note = if mine && st.buffering { l.t("WAITING FOR MORE…", "ESPERANDO MÁS…").to_string() } else { format!("{} {}", clock(rd), l.t("READY", "LISTO")) };
            text(note).key("ready").font(mono(10.0, 600.0)).color(yellow())
        } else {
            text("")
        };
        return row().key("player").w_full().gap(12.0).center_y()
            .child(button)
            .child(col().grow(1.0).min_w(0.0).gap(2.0)
                .child(row().w_full().child(bars))
                .child(row().w_full().gap(8.0).center_y()
                    .child(text(clock(pos)).key("pos").font(mono(10.0, 600.0)).color(paper()))
                    .child(note.align(Align::Center).truncate().grow(1.0).min_w(0.0))
                    .child(text(clock(len)).key("len").font(mono(10.0, 600.0)).color(paper()))));
    }
    let mut r = row().key("player").w_full().gap(14.0).center_y()
        .child(button)
        .child(text(clock(pos)).key("pos").font(mono(12.0, 600.0)).color(paper()).w(48.0))
        .child(bars)
        .child(text(clock(len)).key("len").font(mono(12.0, 600.0)).color(paper()).w(48.0));
    if mine && !st.error.is_empty() {
        r = r.child(text(st.error.to_uppercase()).font(mono(11.0, 600.0)).color(red()).truncate().max_w(220.0));
    } else if let Some(rd) = ready {
        let l = s.lang;
        let note = if mine && st.buffering { l.t("WAITING FOR MORE…", "ESPERANDO MÁS…").to_string() } else { format!("{} {}", clock(rd), l.t("READY", "LISTO")) };
        r = r.child(text(note).key("ready").font(mono(11.0, 600.0)).color(yellow()).w(130.0).truncate());
    }
    r
}

/// A small trash can icon for deleting a downloaded file.
fn trash_icon(size: f32, color: Color) -> El {
    let s = size;
    let pt = |x: f32, y: f32| [s * x, s * y];
    let shape = Shape::new()
        // Handle on top of the lid.
        .stroke(vec![pt(0.37, 0.24), pt(0.37, 0.13), pt(0.63, 0.13), pt(0.63, 0.24)], 1.5, color)
        // Lid bar.
        .stroke(vec![pt(0.15, 0.25), pt(0.85, 0.25)], 1.6, color)
        // Tapered bin body.
        .stroke(vec![pt(0.24, 0.26), pt(0.29, 0.87), pt(0.71, 0.87), pt(0.76, 0.26)], 1.5, color)
        // Two inner slats.
        .stroke(vec![pt(0.42, 0.42), pt(0.435, 0.72)], 1.4, color)
        .stroke(vec![pt(0.58, 0.42), pt(0.565, 0.72)], 1.4, color);
    canvas(shape).size(s, s).inert()
}

/// DELETE for a downloaded file, in two steps: a trash icon, then the question with YES and NO.
/// `dark`: it is on an ink band. `short`: there is little room (a row of a list).
pub(super) fn delete_control(s: &State, key: &str, path: &str, dark: bool, short: bool) -> El {
    let l = s.lang;
    let fg = if dark { paper() } else { ink() };
    let p = path.to_string();
    if let Some((bad, why)) = &s.delete_error
        && bad == path
    {
        // A press asks again.
        return text(format!("{} {}", l.t("COULD NOT DELETE · TRY AGAIN:", "NO SE PUDO BORRAR · PROBAR DE NUEVO:"), why.to_uppercase())).key(key.to_string()).font(mono(11.0, 700.0)).color(red()).truncate().max_w(260.0)
            .cursor(Cursor::Pointer).role("button").on_press(move |s: &mut State| s.ask_delete(&p));
    }
    if s.confirm_delete.as_deref() == Some(path) {
        let small = |k: String, label: &'static str, hint: &'static str, fill: Color, color: Color| {
            row().key(k).h(24.0).px(8.0).center().fill(fill).border(2.0, if fill == Color::TRANSPARENT { fg } else { fill }).cursor(Cursor::Pointer).role("button").label(hint)
                .hover(yellow())
                .child(text(label).font(mono(11.0, 700.0)).color(color))
        };
        let (yes, no) = delete_words(l);
        return row().key(key.to_string()).gap(8.0).center_y()
            .child(text(delete_question(l, short)).font(mono(12.0, 700.0)).color(if dark { yellow() } else { red() }))
            .child(small(format!("{key}-yes"), yes, l.t("Yes, delete the file", "Sí, borrar el archivo"), red(), paper()).on_press(move |s: &mut State| s.delete_file(&p)))
            .child(small(format!("{key}-no"), no, l.t("No, keep the file", "No, dejar el archivo"), Color::TRANSPARENT, fg).on_press(|s: &mut State| s.confirm_delete = None));
    }
    let mut b = row().key(key.to_string()).size(30.0, 30.0).center().cursor(Cursor::Pointer).role("button")
        .label(l.t("Delete the file", "Borrar el archivo"))
        .hover(red())
        .on_press(move |s: &mut State| s.ask_delete(&p))
        .child(trash_icon(15.0, fg));
    if !dark {
        b = b.border(2.0, ink().alpha(0.3));
    }
    b
}

fn delete_question(l: Lang, short: bool) -> &'static str {
    if short { l.t("DELETE?", "¿BORRAR?") } else { l.t("MOVE THE FILE TO THE TRASH?", "¿MANDAR EL ARCHIVO A LA PAPELERA?") }
}

fn delete_words(l: Lang) -> (&'static str, &'static str) {
    (l.t("YES", "SÍ"), "NO")
}

/// The width of `delete_control` now.
pub(super) fn delete_w(s: &State, path: &str, short: bool) -> f32 {
    let l = s.lang;
    if s.delete_error.as_ref().is_some_and(|(p, _)| p == path) {
        return 260.0;
    }
    if s.confirm_delete.as_deref() == Some(path) {
        let (yes, no) = delete_words(l);
        return mono_w(delete_question(l, short), 12.0) + 8.0 * 2.0 + mono_w(yes, 11.0) + mono_w(no, 11.0) + 16.0 * 2.0;
    }
    30.0
}

pub fn reveal(path: &str) {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg("-R").arg(path);
        c
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("explorer");
        c.arg(format!("/select,{path}"));
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(std::path::Path::new(path).parent().unwrap_or(std::path::Path::new(".")));
        c
    };
    let _ = cmd.spawn();
}

// ------------------------------------------------------------------ 3. poster and history

fn poster(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let v = vertical(size);
    let edge = if v { 16.0 } else { 24.0 };
    let n = s.tracks.len().max(1);
    let has_history = s.history.sessions.iter().any(|h| h.id != s.session_id);
    // With a history, leave room to see where it starts.
    let avail = (size[1] - 54.0 - 70.0) * if has_history { 0.7 } else { 1.0 };
    // The first stripes are the biggest; each one is a little smaller than the one before,
    // and together they fill the window (or scroll, for very long lists).
    let r = (1.0f32 / 3.0).powf(1.0 / (n as f32 - 1.0).max(1.0));
    let sum: f32 = (0..n).map(|i| r.powi(i as i32)).sum();
    let mut stripes = col().key("stripes").w_full();
    for (i, t) in s.tracks.iter().enumerate() {
        // Few tracks get bigger stripes.
        let h = (avail * r.powi(i as i32) / sum).clamp(13.0, if n <= 3 { 220.0 } else { 140.0 }).floor();
        let fs = (h * 0.9).floor();
        let title = t.title.to_uppercase();
        let had = t.state == TState::Skipped || t.state == TState::Have;
        let downloading_yt = t.state == TState::YtDownload;
        let missing = !had && !downloading_yt && t.state != TState::Done;
        let mut label = text(title.clone()).font(display(fs)).color(ink()).truncate().shrink().min_w(0.0);
        if missing {
            label = label.strike(0, title.len(), Some(ink()));
        }
        let key = format!("c{i}");
        let fill = if downloading_yt { yellow() } else if missing { c("#bdbdbb") } else if had { paper() } else { stripe(i) };
        let mut row_el = row().key(format!("p{i}")).w_full().h(h).px(if v { 16.0 } else { 28.0 }).gap(14.0).center_y().clip_rounded(0.0)
            .fill(fill)
            .cursor(Cursor::Pointer).role("button").label(format!("{} details", t.title))
            .on_press_tx(open_on_press(key.clone()))
            .transition(Transition::offset(-60.0, 0.0).combined(Transition::opacity()))
            .enter_delay((i as f32 * 0.035).min(1.6))
            .child(label)
            .child(el().grow(1.0));
        if had {
            row_el = row_el.border(1.0, ink().alpha(0.15));
        }
        let tag = |t: &str| row().px(6.0).py(2.0).fill(ink()).child(text(t.to_string()).font(mono((fs * 0.4).clamp(10.0, 18.0), 600.0)).color(paper()));
        if t.youtube && t.state == TState::Done {
            row_el = row_el.child(tag("YT"));
        }
        if downloading_yt {
            row_el = row_el.child(text(l.t("DOWNLOADING FROM YOUTUBE…", "DESCARGANDO DE YOUTUBE…")).font(mono((fs * 0.35).clamp(10.0, 16.0), 700.0)).color(ink()).cycle(BLINK));
        }
        if had {
            row_el = row_el.child(tag(l.t("ALREADY HAD", "YA ESTABA")));
        }
        if missing {
            row_el = row_el.child(text(if s.stopped_early { l.t("NOT DOWNLOADED", "NO DESCARGADA") } else { l.t("NOT FOUND", "NO ENCONTRADA") }).font(mono((fs * 0.35).clamp(10.0, 16.0), 600.0)).color(ink()));
        }
        let open = (s.open.as_deref() == Some(key.as_str())).then_some(key);
        stripes = stripes.child(row_el).child(band(s, format!("pband-{i}"), open, size[0]));
        if missing {
            stripes = stripes.child(missing_link_row(s, i, t, size[0], false).0);
        }
    }
    let mb = s.tracks.iter().filter(|t| t.state == TState::Done && !t.youtube).map(|t| t.total).sum::<u64>() as f32 / 1_000_000.0;
    let yt = s.tracks.iter().filter(|t| t.youtube && t.state == TState::Done).count();
    let missing = s.count(TState::Missing);
    let had = s.count(TState::Skipped);
    let mut stats = l.tracks(s.count(TState::Done));
    if mb > 0.0 {
        stats += &format!(" · {mb:.0} MB {}", l.t("FROM SOULSEEK", "DE SOULSEEK"));
    }
    if yt > 0 {
        stats += &format!(" · {yt} {}", l.t("FROM YOUTUBE", "DE YOUTUBE"));
    }
    if had > 0 {
        stats += &format!(" · {had} {}", l.t("ALREADY HAD", "YA ESTABAN"));
    }
    if missing > 0 {
        stats += &format!(" · {missing} {}", if s.stopped_early { l.t("NOT DOWNLOADED (STOPPED)", "SIN DESCARGAR (FRENADO)") } else { l.t("MISSING", "FALTAN") });
    }
    let top = row().key("poster-top").w_full().h(54.0).px(edge).gap(12.0).center_y().justify_between()
        .child(text(format!("{} {}", l.t("DONE.", "LISTO."), s.name.to_uppercase())).font(mono(15.0, 600.0)).color(ink()).truncate().shrink().min_w(0.0))
        .child(row().gap(22.0).center_y()
            .child(if s.dl_uri.is_empty() { el().key("to-explore") } else { link_text("to-explore", l.t("← EXPLORE", "← EXPLORAR")).on_press(|s: &mut State| s.set_tab(true)) })
            .child(link_text("new-link", l.t("NEW DOWNLOAD →", "NUEVA DESCARGA →")).on_press(|s: &mut State| s.new_link())));
    let folder = button("open-folder", l.t("OPEN FOLDER →", "ABRIR CARPETA →"), true).on_press(|s: &mut State| open_folder(if s.out_dir.is_empty() { &s.settings.dir } else { &s.out_dir }));
    let ready_n = s.ready_custom_links();
    let dl_ready = (ready_n > 0).then(|| {
        let label = match (l, ready_n) {
            (Lang::En, 1) => "DOWNLOAD READY ↓".into(),
            (Lang::En, n) => format!("DOWNLOAD READY ({n}) ↓"),
            (Lang::Es, 1) => "DESCARGAR LISTO ↓".into(),
            (Lang::Es, n) => format!("DESCARGAR LISTOS ({n}) ↓"),
        };
        row().key("dl-ready").h(42.0).px(18.0).center().fill(red()).border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(&label)
            .hover(ink())
            .on_press(|s: &mut State| s.download_all_ready_links())
            .child(text(label).font(mono(13.0, 700.0)).color(paper()))
    });
    let stats = text(stats).key("stats").font(mono(13.0, 600.0)).color(ink());
    let bottom = if v {
        // The numbers wrap under the button.
        let mut actions = row().w_full().gaps(10.0, 10.0).flex_wrap().center().child(folder);
        if let Some(b) = dl_ready {
            actions = actions.child(b);
        }
        col().key("poster-bottom").w_full().px(edge).py(12.0).gap(10.0).child(actions).child(stats.w_full().wrap().align(Align::Center))
    } else {
        let mut r = row().key("poster-bottom").w_full().h(70.0).px(24.0).gap(16.0).center().child(folder);
        if let Some(b) = dl_ready {
            r = r.child(b);
        }
        r.child(stats)
    };
    let mut list = col().key("poster-list").w_full().child(stripes);
    if has_history {
        list = list.child(history_list(s, &s.session_id, size));
    }
    col().key("poster").w_full().h_full()
        .child(top)
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(list))
        .child(bottom)
}

/// The history screen, from the paste screen.
fn history_screen(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let n: usize = s.history.sessions.iter().map(|h| h.tracks.iter().filter(|t| t.state == "done").count()).sum();
    let top = row().key("history-top").w_full().h(54.0).px(if vertical(size) { 16.0 } else { 24.0 }).center_y().justify_between()
        .child(text(format!("{} · {}", l.t("HISTORY", "HISTORIAL"), l.tracks(n))).font(mono(15.0, 600.0)).color(ink()))
        .child(link_text("history-back", l.t("← BACK", "← VOLVER")).on_press(|s: &mut State| {
            s.show_history = false;
            s.open = None;
        }));
    let body = if s.history.sessions.is_empty() {
        col().w_full().grow(1.0).center().child(text(l.t("NOTHING DOWNLOADED YET", "TODAVÍA NO DESCARGASTE NADA")).font(mono(13.0, 600.0)).color(muted()))
    } else {
        col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(history_list(s, "", size))
    };
    col().key("history").w_full().h_full().child(top).child(el().w_full().h(2.0).fill(ink())).child(body)
}

/// "7 NOV 2026".
fn date(l: Lang, unix: f64) -> String {
    let (y, m, d) = crate::model::civil((unix as i64).div_euclid(86_400));
    format!("{d} {} {y}", l.month(m))
}

/// Every earlier session but `except`: a divider, then each session's tracks.
fn history_list(s: &State, except: &str, size: [f32; 2]) -> El {
    let l = s.lang;
    let (v, width) = (vertical(size), size[0]);
    let edge = if v { 16.0 } else { 24.0 };
    let mut list = col().key("history-list").w_full().pt(26.0).pb(20.0);
    if !except.is_empty() {
        list = list.child(row().key("divider").w_full().px(edge).pb(18.0).gap(14.0).center_y()
            .child(el().h(2.0).grow(1.0).fill(ink()))
            .child(text(l.t("HISTORY", "HISTORIAL")).font(display(30.0)).color(ink()))
            .child(el().h(2.0).grow(1.0).fill(ink())));
    }
    for sess in s.history.sessions.iter().filter(|h| h.id != except) {
        let done = sess.tracks.iter().filter(|t| t.state == "done").count();
        let name = text(sess.name.to_uppercase()).font(mono(14.0, 600.0)).color(ink()).truncate();
        let meta = text(format!("{} · {} · {done}/{}", l.kind(&sess.kind), date(l, sess.started), l.tracks(sess.tracks.len()))).font(mono(11.0, 600.0)).color(muted());
        let folder = link_text(&format!("folder-{}", sess.id), l.t("FOLDER ↗", "CARPETA ↗")).on_press({
            let dir = sess.dir.clone();
            move |_: &mut State| open_folder(&dir)
        });
        list = list.child(if v {
            // Two lines: the name and the folder link, then the kind, the date and the count.
            col().key(format!("sess-{}", sess.id)).w_full().px(edge).py(6.0).gap(3.0)
                .child(row().w_full().gap(12.0).center_y().child(name.grow(1.0).min_w(0.0)).child(folder))
                .child(meta.truncate().w_full())
        } else {
            row().key(format!("sess-{}", sess.id)).w_full().h(40.0).px(24.0).gap(12.0).center_y()
                .child(name.shrink().min_w(0.0))
                .child(meta)
                .child(el().grow(1.0))
                .child(folder)
        });
        for (j, t) in sess.tracks.iter().enumerate() {
            let key = format!("h{}:{j}", sess.id);
            let gone = t.state != "done" || !std::path::Path::new(&t.path).is_file();
            let title = t.title.to_uppercase();
            let mut label = text(title.clone()).font(mono(13.0, 600.0)).color(if gone { muted() } else { ink() }).truncate().shrink().min_w(0.0);
            if t.state != "done" {
                label = label.strike(0, title.len(), Some(muted()));
            }
            let note = if t.state != "done" {
                l.t("NOT FOUND", "NO ENCONTRADA")
            } else if gone {
                l.t("FILE MOVED", "SE MOVIÓ")
            } else if t.source == "youtube" {
                "YT"
            } else {
                ""
            };
            let mut artist = text(t.artist.to_uppercase()).font(mono(11.0, 500.0)).color(muted()).truncate().shrink().min_w(0.0);
            if v {
                // The title moves when it does not fit; the artist has a part of the row when there is room.
                let free = width - edge * 2.0 - 10.0 - 12.0 * 3.0 - mono_w(note, 11.0);
                let artist_w = if tight(size) { 0.0 } else { (free * 0.3).min(220.0) };
                label = ticker("title", &title, (free - artist_w).max(40.0), 13.0, 600.0, if gone { muted() } else { ink() }, t.state != "done");
                artist = if artist_w > 0.0 { artist.w(artist_w) } else { el() };
            }
            let open = s.open.as_deref() == Some(key.as_str());
            let mut r = row().key(format!("hrow-{key}")).w_full().h(30.0).px(edge).gap(12.0).center_y()
                .cursor(Cursor::Pointer).role("button").label(format!("{} details", t.title))
                .on_press_tx(open_on_press(key.clone()))
                .hover(ink().alpha(0.06))
                // A stripe of the poster colour, gray when the file is gone.
                .child(el().size(10.0, 18.0).fill(if gone { c("#bdbdbb") } else { stripe(j) }))
                .child(label)
                .child(artist)
                .child(el().grow(1.0))
                .child(text(note).font(mono(11.0, 600.0)).color(muted()));
            if open {
                r = r.fill(ink().alpha(0.08));
            }
            if !gone {
                r = drags(r, &t.path);
            }
            list = list.child(r).child(band(s, format!("hband-{key}"), open.then_some(key.clone()), width));
        }
        list = list.child(el().h(14.0));
    }
    list
}

pub fn open_folder(path: &str) {
    let cmd = if cfg!(target_os = "macos") { "open" } else if cfg!(windows) { "explorer" } else { "xdg-open" };
    let _ = std::process::Command::new(cmd).arg(path).spawn();
}

// ------------------------------------------------------------------ settings

/// A window in the middle of the screen (settings, sign-in). In a narrow or low window it is as
/// wide as the window lets it be, and its content scrolls.
fn sheet(key: &str, body: El, size: [f32; 2]) -> El {
    let frame = |e: El| e.key(key).fill(paper()).border(3.0, ink()).shadow(18.0, 0.0, ink()).on_press(|_: &mut State| {});
    if !vertical(size) && size[1] >= 800.0 {
        return frame(body.w(600.0).padding(28.0));
    }
    let pad = if tight(size) { 18.0 } else { 28.0 };
    frame(col().w((size[0] - 24.0).min(600.0)))
        .child(col().w_full().max_h(size[1] - 30.0).scroll(ScrollSpec { stick_bottom: false }).child(body.w_full().padding(pad)))
}

fn settings_panel(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    // The pairs that are side by side go one under the other.
    let stack = tight(size);
    let label = |t: &str| text(t.to_string()).font(mono(11.0, 600.0)).color(muted());
    let field = |key: &str, edit: &rune::TextEdit| text_input(edit, mono(15.0, 500.0)).key(key).single_line().w_full().color(ink()).caret(ink(), red().alpha(0.25));
    let boxed = |e: El| row().w_full().h(42.0).px(12.0).center_y().border(2.0, ink()).fill(Color::WHITE).child(e);
    let choice = |key: String, label: &str, on: bool| {
        row().key(key).h(40.0).px(14.0).center().border(2.0, ink()).cursor(Cursor::Pointer)
            .fill(if on { ink() } else { Color::TRANSPARENT })
            .child(text(label.to_string()).font(mono(14.0, 600.0)).color(if on { paper() } else { ink() }))
    };
    let mut quality = row().gap(0.0);
    for b in ["320", "256", "192", "128"] {
        quality = quality.child(choice(format!("q{b}"), b, s.settings.bitrate == b).w(70.0).on_press(move |s: &mut State| s.settings.bitrate = b.into()));
    }
    let mut lang = row().gap(0.0);
    for (k, name) in [("auto", l.t("SYSTEM", "SISTEMA")), ("en", "ENGLISH"), ("es", "ESPAÑOL")] {
        lang = lang.child(choice(format!("lang-{k}"), name, s.settings.lang == k).on_press(move |s: &mut State| s.set_lang(k)));
    }
    let yt_only = s.settings.youtube_only;
    let fb = s.settings.fallback;
    let pair = |a: El, b: El| if stack { col().w_full().gap(12.0).child(a).child(b) } else { row().w_full().gap(28.0).child(a).child(b) };
    let hover_label = text(l.t("PLAY A SONG WHEN THE MOUSE PASSES OVER IT", "SONAR UNA CANCIÓN CUANDO PASÁS EL MOUSE")).font(mono(14.0, 600.0)).color(ink());
    let files_auto = choice("files-auto".into(), l.t("THE BEST ONE, BY ITSELF", "EL MEJOR, SOLO"), !s.settings.manual).on_press(|s: &mut State| s.settings.manual = false);
    let files_manual = choice("files-manual".into(), l.t("I PICK FOR EACH SONG", "ELIJO YO EN CADA CANCIÓN"), s.settings.manual).on_press(|s: &mut State| s.settings.manual = true);
    let mut panel = col().gap(12.0)
        .child(text(l.t("SETTINGS", "AJUSTES")).font(display(if stack { 40.0 } else { 54.0 })).color(ink()))
        .child(row().key("account-title").gap(10.0).center_y()
            .child(label(l.t("SOULSEEK ACCOUNT", "CUENTA DE SOULSEEK")))
            .child(if s.account == Account::None && !yt_only { ping("account-ping") } else { el().key("account-ping") }))
        .child(login_form(s, stack))
        .child(label(l.t("DOWNLOAD FOLDER", "CARPETA DE DESCARGAS")))
        .child(row().w_full().gap(10.0)
            .child(boxed(field("dir", &s.dir_edit).on_edit(|s: &mut State| &mut s.dir_edit).on_submit(|s: &mut State, _: &mut Tx| s.close_settings())).shrink().grow(1.0).min_w(0.0))
            .child(button("choose-dir", l.t("CHOOSE…", "ELEGIR…"), false).on_press_tx(|s: &mut State, tx: &mut Tx| {
                let options = FileDialogOptions { title: s.lang.t("Download folder", "Carpeta de descargas").into(), directory: Some(s.settings.dir.clone().into()), ..Default::default() };
                tx.open_folder(options, |s: &mut State, result, _| {
                    if let Ok(Some(p)) = result {
                        s.dir_edit.replace_text(p.to_string_lossy().into_owned());
                    }
                });
            })))
        .child(pair(
            col().gap(8.0).child(label(l.t("MP3 QUALITY (KBPS)", "CALIDAD DEL MP3 (KBPS)"))).child(quality),
            col().gap(8.0).child(label(l.t("LANGUAGE", "IDIOMA"))).child(lang),
        ))
        .child(label(l.t("DOWNLOAD SOURCE", "ORIGEN DE DESCARGA")))
        .child(col().gap(6.0)
            .child(row().key("youtube-only").gap(10.0).center_y().cursor(Cursor::Pointer).on_press(|s: &mut State| s.settings.youtube_only = !s.settings.youtube_only)
                .child(row().size(22.0, 22.0).center().border(2.0, if yt_only { red() } else { ink() }).fill(if yt_only { red() } else { Color::TRANSPARENT })
                    .child(text(if yt_only { "✓" } else { "" }).font(mono(13.0, 600.0)).color(paper())))
                .child(text(l.t("DOWNLOAD FROM YOUTUBE", "DESCARGAR DE YOUTUBE")).font(mono(14.0, 700.0)).color(if yt_only { red() } else { ink() })))
            .child(text(l.t(
                "ONLY YOUTUBE (YOUTUBE MUSIC OFFICIAL TRACKS FIRST, SKIPS SOULSEEK)",
                "SOLO YOUTUBE (PRIMERO CANCIONES OFICIALES DE YOUTUBE MUSIC, SIN SOULSEEK)",
            )).font(mono(11.0, 500.0)).color(muted()).wrap()));
    if !yt_only {
        panel = panel
            .child(label(l.t("WHICH FILE TO DOWNLOAD", "QUÉ ARCHIVO DESCARGAR")))
            .child(if stack { col().w_full().gap(0.0).child(files_auto).child(files_manual) } else { row().gap(0.0).child(files_auto).child(files_manual) })
            .child(label(l.t("WHEN SOULSEEK CANNOT FIND A TRACK", "SI SOULSEEK NO ENCUENTRA UNA CANCIÓN")))
            .child(row().key("fallback").gap(10.0).center_y().cursor(Cursor::Pointer).on_press(|s: &mut State| s.settings.fallback = !s.settings.fallback)
                .child(row().size(22.0, 22.0).center().border(2.0, ink()).fill(if fb { ink() } else { Color::TRANSPARENT })
                    .child(text(if fb { "✓" } else { "" }).font(mono(13.0, 600.0)).color(paper())))
                .child(text(l.t("TRY YOUTUBE MUSIC", "PROBAR CON YOUTUBE MUSIC")).font(mono(14.0, 600.0)).color(ink())));
    }
    let panel = panel
        .child(label(l.t("LISTENING", "ESCUCHAR")))
        .child(row().key("hover-play").gap(10.0).center_y().cursor(Cursor::Pointer).on_press(|s: &mut State| {
                let on = !s.settings.hover_play;
                s.set_hover_play(on);
            })
            .child(row().size(22.0, 22.0).center().border(2.0, ink()).fill(if s.settings.hover_play { ink() } else { Color::TRANSPARENT })
                .child(text(if s.settings.hover_play { "✓" } else { "" }).font(mono(13.0, 600.0)).color(paper())))
            .child(if stack { hover_label.wrap().grow(1.0).min_w(0.0) } else { hover_label }))
        .child(el().h(6.0))
        .child(row().w_full().gap(12.0).justify_between().center_y()
            .child(text(l.t("ENTER SAVES · ESC CLOSES", "ENTER GUARDA · ESC CIERRA")).font(mono(11.0, 500.0)).color(muted()).truncate().shrink().min_w(0.0))
            .child(button("save-settings", l.t("DONE", "LISTO"), true).on_press(|s: &mut State| s.close_settings())));
    col().key("settings-layer").absolute(0.0, 0.0).w_full().h_full().center()
        .child(el().key("scrim").absolute(0.0, 0.0).w_full().h_full().fill(ink().alpha(0.35)).on_press(|s: &mut State| s.close_settings()))
        .child(sheet("settings", panel, size))
        .transition(Transition::opacity())
}

/// The Soulseek account: who is signed in, or the form to sign in (which also creates the
/// account, as Soulseek has no sign-up page).
/// `stack`: very little width, so the parts that are side by side go one under the other.
fn login_form(s: &State, stack: bool) -> El {
    let l = s.lang;
    match &s.account {
        Account::App(name, _) => {
            let dot = el().size(10.0, 10.0).radius(5.0).fill(c("#2e9e4f"));
            let who = text(format!("{} {}", l.t("SIGNED IN AS", "SESIÓN INICIADA COMO"), name.to_uppercase())).font(mono(14.0, 600.0)).color(ink());
            let out = link_text("sign-out", l.t("SIGN OUT", "CERRAR SESIÓN")).on_press(|s: &mut State| s.sign_out());
            if stack {
                return col().key("signed-in").w_full().gap(8.0)
                    .child(row().w_full().gap(12.0).center_y().child(dot).child(who.wrap().grow(1.0).min_w(0.0)))
                    .child(out);
            }
            return row().key("signed-in").w_full().h(42.0).gap(12.0).center_y().child(dot).child(who.grow(1.0)).child(out);
        }
        Account::Conf(name) => {
            let who = text(format!("{} {}", l.t("USING THE ACCOUNT IN sockseek.conf:", "USANDO LA CUENTA DE sockseek.conf:"), name.to_uppercase())).font(mono(14.0, 600.0)).color(ink());
            return col().key("signed-in").w_full().gap(4.0)
                .child(row().w_full().gap(12.0).center_y()
                    .child(el().size(10.0, 10.0).radius(5.0).fill(c("#2e9e4f")))
                    .child(if stack { who.wrap().grow(1.0).min_w(0.0) } else { who }));
        }
        Account::None => {}
    }
    let field = |key: &str, edit: &rune::TextEdit| {
        text_input(edit, mono(15.0, 500.0)).key(key).single_line().w_full().color(ink()).caret(ink(), red().alpha(0.25))
            .on_submit(|s: &mut State, _: &mut Tx| s.sign_in())
    };
    let boxed = |e: El| row().w_full().h(42.0).px(12.0).center_y().border(2.0, ink()).fill(Color::WHITE).child(e);
    let mut f = col().key("login-form").w_full().gap(10.0)
        .child(text(l.t(
            "Soulseek is a free network where people share music. Spotseek downloads from it with your account. No account yet? Pick a name and a password here: if the name is free, the account is created.",
            "Soulseek es una red gratis donde la gente comparte música. Spotseek descarga de ahí con tu cuenta. ¿Todavía no tenés? Elegí un nombre y una contraseña acá: si el nombre está libre, la cuenta se crea.",
        )).key("login-about").font(mono(12.0, 500.0)).color(ink()).wrap())
        .child(text(l.t(
            "Save the password somewhere: Soulseek cannot reset it.",
            "Guardá la contraseña en algún lado: Soulseek no la puede recuperar.",
        )).key("login-save").font(mono(12.0, 600.0)).color(ink()).wrap())
        .child({
            let user = boxed(field("login-user", &s.login_user).placeholder(l.t("name", "nombre"), muted()).on_edit(|s: &mut State| &mut s.login_user));
            let pass = boxed(field("login-pass", &s.login_pass).secure().placeholder(l.t("password", "contraseña"), muted()).on_edit(|s: &mut State| &mut s.login_pass));
            if stack { col().w_full().gap(10.0).child(user).child(pass) } else { row().w_full().gap(10.0).child(user.grow(1.0).min_w(0.0)).child(pass.grow(1.0).min_w(0.0)) }
        });
    if !s.login_error.is_empty() {
        f = f.child(text(s.login_error.clone()).key("login-error").font(mono(12.0, 600.0)).color(red()).wrap());
    }
    let go = button("sign-in", if s.login_busy { l.t("SIGNING IN…", "ENTRANDO…") } else { l.t("SIGN IN / CREATE", "ENTRAR / CREAR") }, true)
        .on_press(|s: &mut State| s.sign_in());
    let one = text(l.t("One account works on one computer at a time.", "Una cuenta funciona en una sola computadora a la vez.")).font(mono(11.0, 500.0)).color(muted()).wrap();
    f.child(if stack { col().w_full().gap(10.0).child(go).child(one.w_full()) } else { row().w_full().gap(14.0).center_y().child(go).child(one.shrink().min_w(0.0)) })
}

/// The window that asks for the Soulseek account at launch. It can be skipped.
fn login_window(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let stack = tight(size);
    let panel = col().gap(14.0)
        .child(row().gap(16.0).center_y()
            .child(text("SOULSEEK").font(display(if stack { 40.0 } else { 54.0 })).color(ink()))
            .child(if s.account == Account::None { ping("login-ping") } else { el().key("login-ping") }))
        .child(login_form(s, stack))
        .child(el().w_full().h(2.0).fill(ink().alpha(0.15)))
        .child(row().w_full().gap(14.0).center_y()
            .child(text(l.t(
                "Without an account everything comes from YouTube Music: slower, and the quality is lower.",
                "Sin cuenta, todo se baja de YouTube Music: es más lento y la calidad es menor.",
            )).font(mono(11.0, 500.0)).color(muted()).wrap().shrink().grow(1.0).min_w(0.0))
            .child(link_text("skip-login", l.t("SKIP →", "SALTEAR →")).on_press(|s: &mut State| s.login_open = false)));
    col().key("login-layer").absolute(0.0, 0.0).w_full().h_full().center()
        .child(el().key("login-scrim").absolute(0.0, 0.0).w_full().h_full().fill(ink().alpha(0.35)))
        .child(sheet("login", panel, size))
        .transition(Transition::opacity())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_file_drags_out() {
        assert!(drag_item("").is_none());
        assert!(drag_item("demo://ram-1").is_none());
        assert!(drag_item("/no/such/folder/song.mp3").is_none(), "a file that was moved");
        let f = std::env::temp_dir().join(format!("spotseek-drag-{}.mp3", std::process::id()));
        std::fs::write(&f, b"x").unwrap();
        let item = drag_item(&f.to_string_lossy()).expect("a file on the disk");
        assert_eq!(item.paths(), [f.clone()]);
        assert!(!item.allows_move(), "another app copies the file; it never moves it out of the folder");
        let _ = std::fs::remove_file(f);
    }
}
