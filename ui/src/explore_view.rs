//! The Explore tab: Spotify's home page, genres, search, artists, albums and playlists, in
//! Spotseek's look. Each list of things is a shelf: one row that scrolls sideways, or all of
//! it (ALL). Each album, playlist and track has a DOWNLOAD. The download runs while Explore
//! stays on the screen: a bar at the bottom shows it, and each song shows its own state.

use super::*;
use std::sync::Arc;

use crate::model::Dl;
use crate::explore::{ArtistLink, BROWSE, FILTERS, HOME, Item, Load, Page, Section, Song, YOUTUBE, more_on_youtube, yt_key};

/// PASTE | EXPLORE, at the top of the paste screen and of Explore.
pub(super) fn tabs(s: &State) -> El {
    let l = s.lang;
    let on = s.explore.open;
    let part = |key: &str, label: &str, sel: bool, explore: bool| {
        row().key(key).h(28.0).px(12.0).center().cursor(Cursor::Pointer).role("tab").label(label)
            .fill(if sel { ink() } else { Color::TRANSPARENT })
            .hover(if sel { ink() } else { yellow() })
            .on_press(move |s: &mut State| s.set_tab(explore))
            .child(text(label.to_string()).font(mono(13.0, 700.0)).color(if sel { paper() } else { ink() }))
    };
    row().key("tabs").border(2.0, ink())
        .child(part("tab-paste", l.t("PASTE", "PEGAR"), !on, false))
        .child(part("tab-explore", l.t("EXPLORE", "EXPLORAR"), on, true))
}

fn ex_pad(size: [f32; 2]) -> f32 {
    if vertical(size) { 16.0 } else { 36.0 }
}

pub(super) fn explore(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let v = vertical(size);
    let pad = ex_pad(size);
    let e = &s.explore;
    let cur = e.current().to_string();
    // BACK is at the left, next to the tabs (the tabs stay where they are when it shows).
    let mut top = row().key("ex-top").w_full().gaps(8.0, if v { 14.0 } else { 22.0 }).center_y().flex_wrap().child(tabs(s));
    if e.stack.len() > 1 {
        top = top.child(link_text("ex-back", l.t("← BACK", "← VOLVER")).on_press(|s: &mut State| {
            s.explore.back();
        }));
        if !v || e.stack.len() > 2 {
            top = top.child(link_text("ex-home", l.t("START", "INICIO")).on_press(|s: &mut State| s.explore.home()));
        }
    }
    if !v {
        top = top.child(el().grow(1.0));
    }
    top = top.child(youtube_only_toggle(s, "yt-only-explore", v));
    // The big word shrinks to a band: the paste screen's headline melts into it.
    let head_h = if size[1] < 640.0 { 0.0 } else if v { ((size[0] - pad * 2.0) / 5.2).clamp(46.0, 96.0) } else { 104.0 };
    let field = text_input(&e.query, mono(if tight(size) { 16.0 } else { 20.0 }, 500.0)).key("ex-query").single_line().w_full().caret(ink(), red().alpha(0.25))
        .color(ink()).placeholder(if vertical(size) { l.t("SEARCH SPOTIFY…", "BUSCÁ EN SPOTIFY…") } else { l.t("SEARCH SONGS, ARTISTS, ALBUMS, PLAYLISTS…", "BUSCÁ CANCIONES, ARTISTAS, ÁLBUMES, PLAYLISTS…") }, muted())
        .on_edit(|s: &mut State| &mut s.explore.query)
        .on_submit(|s: &mut State, _: &mut Tx| s.explore_search());
    let typed = !e.query.text.trim().is_empty();
    let go = row().key("ex-go").size(44.0, 44.0).center().cursor(Cursor::Pointer).role("button").label(l.t("Search", "Buscar"))
        .fill(if typed { ink() } else { ink().alpha(0.12) })
        .hover(red())
        .on_press(|s: &mut State| s.explore_search())
        .child(text("→").font(mono(24.0, 600.0)).color(paper()));
    let search = row().key("ex-search").w_full().gap(12.0).center_y()
        .child(col().grow(1.0).min_w(0.0).gap(4.0).child(field)
            .child(el().key("ex-underline").w_full().h(3.0).fill(if typed { ink() } else { ink().alpha(0.25) }).motion(Spring::new(0.3, 0.0))))
        .child(go);
    let mut page = col().key("explore").w_full().h_full().pt(if v { 12.0 } else { 22.0 }).gap(12.0)
        .child(top.px(pad));
    if head_h > 0.0 {
        page = page.child(row().w_full().px(pad).child(headline(s, l.t("Explore", "Explorá")).h(head_h)));
    }
    page = page.child(search.px(pad));
    if cur.starts_with("search:") {
        page = page.child(filters(s, size).px(pad));
    }
    let body = col().key(format!("ex-body-{cur}")).w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false })
        .child(screen(s, &cur, size));
    page.child(el().w_full().h(2.0).fill(ink())).child(body).child(download_bar(s, size)).child(player_bar(s, size))
}

/// The download that runs (or has just ended), at the bottom of Explore: what it does, how
/// far it is, what waits, STOP, and DETAILS for the download screen.
fn download_bar(s: &State, size: [f32; 2]) -> El {
    if s.phase == Phase::Idle {
        return el().key("ex-dl");
    }
    let l = s.lang;
    let pad = ex_pad(size);
    let tg = tight(size);
    let n = s.tracks.len();
    let (got, missing) = (s.count(TState::Done), s.count(TState::Missing));
    let running = s.phase == Phase::Running;
    let needs = s.needs_you();
    let what = match s.phase {
        Phase::Failed => {
            let e = if s.error.is_empty() { l.t("Something went wrong.", "Algo salió mal.").to_string() } else { i18n::hint(l, &s.error).map(str::to_string).unwrap_or_else(|| s.error.clone()) };
            format!("{} {}", l.t("FAILED:", "FALLÓ:"), e.to_uppercase())
        }
        Phase::Done if got == 0 && missing == 0 && n > 0 => l.t("✓ ALREADY DOWNLOADED", "✓ YA ESTABA DESCARGADO").to_string(),
        Phase::Done => {
            let mut t = match l {
                Lang::En => format!("✓ DOWNLOADED {got} OF {}", got + missing),
                Lang::Es => format!("✓ {got} DE {} DESCARGADAS", got + missing),
            };
            if missing > 0 {
                t += &format!(" · {missing} {}", if s.stopped_early { l.t("NOT DOWNLOADED (STOPPED)", "SIN DESCARGAR (FRENADO)") } else { l.t("NOT FOUND", "NO ENCONTRADAS") });
            }
            t
        }
        _ if s.login_problem => l.t("SOULSEEK SIGN-IN FAILED · SEE DETAILS", "FALLÓ EL INICIO DE SESIÓN EN SOULSEEK · MIRÁ LOS DETALLES").to_string(),
        _ => status(s).to_string(),
    };
    let name = if s.name.is_empty() { String::new() } else { s.name.to_uppercase() };
    let count = if running && n > 1 { format!("{}/{n}", s.finished()) } else { String::new() };
    let waits = s.dl_queue.len();
    let queued = if waits > 0 { format!("+{waits} {}", l.t("QUEUED", "EN COLA")) } else { String::new() };
    let bad = s.phase == Phase::Failed;
    let dot = el().size(9.0, 9.0).radius(5.0).fill(if bad || needs { red() } else { ink() });
    let dot = if running { dot.cycle(BLINK) } else { dot };
    let details = link_text("ex-dl-details", l.t("DETAILS →", "DETALLES →")).on_press(|s: &mut State| s.set_tab(false));
    let end = if running {
        row().key("ex-dl-stop").h(28.0).px(10.0).center().border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(l.t("Stop", "Frenar"))
            .hover(red())
            .on_press(|s: &mut State| s.explore_stop())
            .child(text(if s.stopping { l.t("STOP NOW", "FRENAR YA") } else { l.t("STOP", "FRENAR") }).font(mono(12.0, 700.0)).color(ink()))
    } else {
        row().key("ex-dl-close").size(28.0, 28.0).center().cursor(Cursor::Pointer).role("button").label(l.t("Close", "Cerrar"))
            .hover(red())
            .on_press(|s: &mut State| s.explore_dismiss())
            .child(text("×").font(mono(18.0, 600.0)).color(ink()))
    };
    let meter = |w: f32| {
        let f = if running { s.progress().clamp(0.0, 1.0) } else { 1.0 };
        el().key("ex-dl-meter").size(w, 10.0).border(2.0, ink()).fill(Color::WHITE).label(format!("{:.0} percent", f * 100.0))
            .child(el().key("ex-dl-fill").absolute(2.0, 2.0).size(((w - 4.0) * f).max(0.0), 6.0).fill(if bad { red() } else { ink() }).motion(Spring::new(0.35, 0.0)))
    };
    let head = |w: f32| {
        let label = if name.is_empty() { what.clone() } else { format!("{what} · {name}") };
        row().gap(8.0).center_y().child(dot).child(ticker("ex-dl-what", &label, w, 13.0, 700.0, if bad { red() } else { ink() }, false))
    };
    let small = |t: String| text(t).font(mono(12.0, 700.0)).color(ink());
    let bar = if tg {
        // Two lines: what it does and STOP, then the meter, the numbers and DETAILS.
        let w = size[0] - 24.0;
        let details_w = mono_w(l.t("DETAILS →", "DETALLES →"), 14.0);
        let mut used = details_w + 10.0;
        let mut second = row().w_full().gap(10.0).center_y();
        let mut nums = Vec::new();
        for t in [count, queued] {
            if !t.is_empty() {
                used += mono_w(&t, 12.0) + 10.0;
                nums.push(small(t));
            }
        }
        // The meter is for a session that runs; when it has ended the words say it all.
        second = second.child(if running { meter((w - used).max(40.0)) } else { el().grow(1.0) });
        for n in nums {
            second = second.child(n);
        }
        col().w_full().px(12.0).py(8.0).gap(8.0)
            .child(row().w_full().gap(10.0).center_y().child(head(w - 17.0 - 10.0 - if running { mono_w(l.t("STOP NOW", "FRENAR YA"), 12.0) + 24.0 } else { 28.0 })).child(el().grow(1.0)).child(end))
            .child(second.child(details))
    } else {
        let meter_w = 150.0;
        let fixed = meter_w + mono_w(&count, 12.0) + mono_w(&queued, 12.0) + mono_w(l.t("DETAILS →", "DETALLES →"), 14.0) + 80.0 + 16.0 * 6.0 + 17.0;
        let mut r = row().w_full().h(48.0).px(pad).gap(16.0).center_y()
            .child(head((size[0] - pad * 2.0 - fixed).max(120.0)))
            .child(el().grow(1.0));
        if running {
            r = r.child(meter(meter_w));
        }
        if !count.is_empty() {
            r = r.child(small(count));
        }
        if !queued.is_empty() {
            r = r.child(small(queued));
        }
        r.child(details).child(end)
    };
    col().key("ex-dl").w_full().fill(if needs { yellow() } else { paper() })
        .transition(Transition::offset(0.0, 24.0).combined(Transition::opacity()))
        .child(el().w_full().h(2.0).fill(ink()))
        .child(bar)
}

/// The place of the DOWNLOAD button of a song row while a download touches the song.
fn row_state(key: String, l: Lang, st: Dl, uri: &str) -> Option<El> {
    let b = row().key(key).size(30.0, 30.0).center();
    Some(match st {
        Dl::None | Dl::Job(..) => return None,
        Dl::Queued => b.border(2.0, ink().alpha(0.3)).role("img").label(l.t("In the queue", "En la cola"))
            .child(text("…").font(mono(13.0, 700.0)).color(muted())),
        Dl::Searching => b.border(2.0, ink()).role("img").label(l.t("Searching", "Buscando"))
            .child(el().size(8.0, 8.0).radius(4.0).fill(ink()).cycle(BLINK)),
        Dl::Loading(f) => {
            let f = f.clamp(0.0, 1.0);
            let h = (26.0 * f).max(1.0);
            b.border(2.0, ink()).fill(Color::WHITE).role("img").label(format!("{} {:.0}%", l.t("Downloading", "Descargando"), f * 100.0))
                .child(el().absolute(2.0, 28.0 - h).size(26.0, h).fill(yellow()).motion(Spring::new(0.35, 0.0)))
                .child(text(format!("{:.0}", f * 100.0)).font(mono(10.0, 700.0)).color(ink()))
        }
        Dl::Missing => {
            let uri = uri.to_string();
            b.border(2.0, red()).cursor(Cursor::Pointer).role("button").label(l.t("Not found. Try again", "No se encontró. Probar de nuevo"))
                .hover(yellow())
                .on_press(move |s: &mut State| s.explore_download(&uri))
                .child(text("×").font(mono(16.0, 700.0)).color(red()))
        }
    })
}

/// The words of a card's button while a download touches its song, album or playlist.
fn card_state(l: Lang, st: Dl) -> Option<String> {
    Some(match st {
        Dl::None => return None,
        Dl::Queued => l.t("IN THE QUEUE", "EN LA COLA").into(),
        Dl::Searching => l.t("SEARCHING…", "BUSCANDO…").into(),
        Dl::Loading(f) => format!("↓ {:.0}%", f.clamp(0.0, 1.0) * 100.0),
        Dl::Missing => l.t("NOT FOUND · AGAIN ↓", "NO ESTÁ · DE NUEVO ↓").into(),
        Dl::Job(_, 0) => l.t("STARTING…", "EMPEZANDO…").into(),
        Dl::Job(d, n) => format!("↓ {d}/{n}"),
    })
}

fn filters(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let names = [l.t("ALL", "TODO"), l.t("SONGS", "CANCIONES"), l.t("ARTISTS", "ARTISTAS"), l.t("ALBUMS", "ÁLBUMES"), l.t("PLAYLISTS", "PLAYLISTS"), l.t("PROFILES", "PERFILES"), l.t("ONLY YOUTUBE", "SOLO YOUTUBE")];
    // Only the kinds this search found, and YouTube Music when its check is on.
    let mut have: Vec<String> = match s.explore.page(s.explore.current()) {
        Some(Load::Ready(p)) => p.sections.iter().map(|x| x.key.clone()).collect(),
        _ => vec![],
    };
    if s.explore.yt_on && s.explore.yt_usable() {
        have.push(FILTERS[YOUTUBE].into());
    }
    let mut r = row().key("ex-filters").w_full().gaps(8.0, 8.0).flex_wrap();
    for (i, name) in names.iter().enumerate() {
        if i > 0 && !have.iter().any(|k| k == FILTERS[i]) {
            continue;
        }
        let sel = s.explore.filter == i;
        r = r.child(row().key(format!("ex-filter-{i}")).h(if tight(size) { 24.0 } else { 26.0 }).px(10.0).center().border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(*name)
            .fill(if sel { ink() } else { Color::TRANSPARENT })
            .hover(if sel { ink() } else { yellow() })
            .on_press(move |s: &mut State| s.explore.filter = i)
            .child(text(name.to_string()).font(mono(12.0, 700.0)).color(if sel { paper() } else { ink() })));
    }
    r.child(youtube_check(s, size))
}

/// The check that adds YouTube Music to a search. Without yt-dlp (YouTube downloads need it)
/// it is off and says why; the rest of Explore works the same.
fn youtube_check(s: &State, size: [f32; 2]) -> El {
    let l = s.lang;
    let h = if tight(size) { 24.0 } else { 26.0 };
    if !s.explore.yt_usable() {
        let label = l.t("YOUTUBE MUSIC: INSTALL YT-DLP", "YOUTUBE MUSIC: INSTALÁ YT-DLP");
        return row().key("ex-yt-check").h(h).gap(8.0).center_y().role("checkbox").label(label)
            .child(el().size(14.0, 14.0).border(2.0, muted()))
            .child(text(label).font(mono(12.0, 700.0)).color(muted()));
    }
    let on = s.explore.yt_on;
    let label = l.t("+ YOUTUBE MUSIC", "+ YOUTUBE MUSIC");
    row().key("ex-yt-check").h(h).gap(8.0).center_y().cursor(Cursor::Pointer).role("checkbox").label(l.t("Also search YouTube Music", "Buscar también en YouTube Music"))
        .on_press(move |s: &mut State| s.set_explore_youtube(!on))
        .child(row().size(14.0, 14.0).center().border(2.0, ink()).fill(if on { ink() } else { Color::TRANSPARENT })
            .child(text(if on { "✓" } else { "" }).font(mono(10.0, 700.0)).color(paper())))
        .child(text(label).font(mono(12.0, 700.0)).color(ink()))
}

/// The YouTube Music results of a search, as a list of songs. `only`: all of them (the ONLY
/// YOUTUBE filter). Else the ones that the Spotify results do not have, the first five unless
/// `all`. None when the check is off, or there is nothing more than Spotify has.
fn youtube_section(s: &State, key: &str, spotify: Option<&Page>, size: [f32; 2], only: bool, all: bool, i: usize) -> Option<El> {
    let l = s.lang;
    let pad = ex_pad(size);
    let load = s.explore.youtube(key)?;
    let id = format!("{key}#youtube");
    // No claim about Spotify: the list only leaves out what the Spotify results above show.
    let name = if only { "YouTube Music" } else { l.t("More on YouTube Music", "Más en YouTube Music") };
    let sec = |title: El, body: El| {
        col().key(format!("sec-{id}")).w_full().gap(10.0)
            .transition(Transition::offset(0.0, 18.0).combined(Transition::opacity()))
            .enter_delay((i as f32 * 0.05).min(0.4))
            .child(title).child(body)
    };
    let line = |msg: String, color: Color| text(msg).font(mono(13.0, 600.0)).color(color).wrap().w_full();
    let items = match load {
        Load::Ready(p) => p.sections.first().map(|x| x.items.as_slice()).unwrap_or(&[]),
        Load::Loading => {
            return Some(sec(shelf_title(s, &id, name, i, false, pad), line(l.t("SEARCHING YOUTUBE MUSIC…", "BUSCANDO EN YOUTUBE MUSIC…").into(), muted()).px(pad)));
        }
        Load::Failed(e) => {
            let q = key.strip_prefix("search:").unwrap_or("").to_string();
            let k = key.to_string();
            let body = col().w_full().px(pad).gap(14.0)
                .child(line(format!("{} {}", l.t("YOUTUBE MUSIC DID NOT ANSWER:", "YOUTUBE MUSIC NO RESPONDIÓ:"), e.to_uppercase()), red()))
                .child(row().child(button("ex-yt-retry", l.t("TRY AGAIN", "PROBAR DE NUEVO"), false).on_press(move |s: &mut State| {
                    s.explore.pages.remove(&yt_key(&q));
                    s.explore.load(&k);
                })));
            return Some(sec(shelf_title(s, &id, name, i, false, pad), body));
        }
    };
    let found: Vec<Item> = if only {
        items.to_vec()
    } else {
        let have: Vec<&Item> = spotify.map(|p| p.sections.iter().flat_map(|x| x.items.iter()).collect()).unwrap_or_default();
        let mut more = more_on_youtube(&have, items);
        // Uploads first (bootlegs, edits, sets: what Spotify does not have), then the artist's
        // music videos, then songs.
        more.sort_by_key(|t| match t.note.as_str() {
            "video" => 0,
            "clip" => 1,
            _ => 2,
        });
        more
    };
    if found.is_empty() {
        return only.then(|| sec(shelf_title(s, &id, name, i, false, pad), line(l.t("NOTHING FOUND ON YOUTUBE MUSIC", "NO SE ENCONTRÓ NADA EN YOUTUBE MUSIC").into(), muted()).px(pad)));
    }
    let open = only || all || s.explore.expanded.contains(&id);
    let more = !only && !all && found.len() > 5;
    let n = if open { found.len() } else { 5 };
    let p = Page { tracks: found.into_iter().take(n).collect(), kind: "search".into(), ..Default::default() };
    Some(sec(shelf_title(s, &id, name, i, more, pad), track_list(s, &id, &p, size)))
}

/// The content of one screen, in the scroll area.
fn screen(s: &State, key: &str, size: [f32; 2]) -> El {
    let l = s.lang;
    let pad = ex_pad(size);
    let mut out = col().key(format!("ex-screen-{key}")).w_full().pt(18.0).pb(40.0).gap(30.0);
    if key == HOME {
        // Spotify's start page (what is popular where you are), then the genres.
        let mut i = 0;
        match s.explore.page(HOME) {
            Some(Load::Ready(p)) => {
                for sec in &p.sections {
                    out = out.child(shelf(s, key, sec, i, size));
                    i += 1;
                }
            }
            other => out = out.child(state_line(s, HOME, other, pad)),
        }
        if let Some(Load::Ready(b)) = s.explore.page(BROWSE) {
            for sec in &b.sections {
                let sec = Section { title: l.t("Genres and moods", "Géneros y climas").into(), ..sec.clone() };
                out = out.child(genre_grid(s, key, &sec, i, size));
                i += 1;
            }
        }
        return out;
    }
    // ONLY YOUTUBE does not wait for Spotify, and shows also when Spotify failed.
    if s.explore.filter == YOUTUBE
        && let Some(yt) = youtube_section(s, key, None, size, true, true, 0)
    {
        return out.child(yt);
    }
    let page = match s.explore.page(key) {
        Some(Load::Ready(p)) => p,
        other => {
            out = out.child(state_line(s, key, other, pad));
            if matches!(other, Some(Load::Failed(_)))
                && let Some(yt) = youtube_section(s, key, None, size, true, true, 0)
            {
                out = out.child(yt);
            }
            return out;
        }
    };
    if key.starts_with("search:") {
        return search_results(s, key, page, size, out);
    }
    out = out.gap(26.0).child(header(s, page, size));
    if !page.tracks.is_empty() {
        let list = track_list(s, key, page, size);
        out = out.child(if page.kind == "artist" || page.kind == "channel" {
            let name = if page.kind == "channel" { s.lang.t("Uploads", "Subidas") } else { s.lang.t("Popular", "Populares") };
            col().w_full().gap(10.0).child(shelf_title(s, &format!("{key}#top"), name, 0, false, pad)).child(list)
        } else {
            list
        });
    }
    for (i, sec) in page.sections.iter().enumerate() {
        let sec = &Section { title: shelf_name(l, sec, page), ..sec.clone() };
        out = out.child(if page.kind == "page" && sec.items.iter().all(|x| x.kind == "page") { genre_grid(s, key, sec, i + 1, size) } else { shelf(s, key, sec, i + 1, size) });
    }
    out
}

/// The title of a shelf of an artist or album page, in the window's language (the backend
/// names them in English). Home and genre shelves keep Spotify's own titles.
fn shelf_name(l: Lang, sec: &Section, page: &Page) -> String {
    let first = |p: &Page| p.subtitle.split(", ").next().unwrap_or("").to_string();
    let t = match sec.key.as_str() {
        "popular" => l.t("Popular releases", "Lanzamientos populares"),
        "albums" => l.t("Albums", "Álbumes"),
        "singles" => l.t("Singles and EPs", "Sencillos y EP"),
        "compilations" => l.t("Compilations", "Compilados"),
        "related" => l.t("Fans also like", "A sus fans también les gusta"),
        "discovered" => l.t("Discovered on", "Descubierto en"),
        "appears" => l.t("Appears on", "Aparece en"),
        "artists" => l.t("Artists", "Artistas"),
        "videos" => "Videos",
        "featuring" => return format!("{} {}", l.t("Featuring", "Con"), page.title),
        "more" => return format!("{} {}", l.t("More by", "Más de"), first(page)),
        _ => return sec.title.clone(),
    };
    t.to_string()
}

/// True when the backend error is an HTTP 429 rate-limit from Spotify.
fn is_rate_limited(err: &str) -> bool {
    err == "rate_limited" || err.starts_with("rate_limited:") || err.contains("HTTP 429") || err.contains("slow down")
}

/// Optional wait time (seconds) carried by `rate_limited:<secs>`.
fn rate_limit_secs(err: &str) -> Option<u64> {
    err.strip_prefix("rate_limited:").and_then(|s| s.parse::<u64>().ok()).filter(|&s| s >= 15)
}

/// LOADING, or what went wrong with TRY AGAIN.
fn state_line(s: &State, key: &str, load: Option<&Load>, pad: f32) -> El {
    let l = s.lang;
    // What cannot show is said in words: a profile, a link of another kind, a thing that is
    // private or gone. Only a failed request has TRY AGAIN.
    let kind = key.split(':').nth(1).unwrap_or("");
    let mut rate_limited = false;
    let (msg, failed, gone) = match load {
        Some(Load::Failed(e)) if e == "profile" => (l.t("PROFILES ARE NOT IN SPOTSEEK YET. PASTE THE LINK OF ONE OF THEIR PLAYLISTS.", "LOS PERFILES TODAVÍA NO ESTÁN EN SPOTSEEK. PEGÁ EL LINK DE UNA DE SUS PLAYLISTS.").to_string(), false, true),
        Some(Load::Failed(e)) if e == "link" => (
            l.t("SPOTSEEK CANNOT OPEN THIS KIND OF LINK. IT OPENS PLAYLISTS, ALBUMS, ARTISTS AND SONGS.", "SPOTSEEK NO PUEDE ABRIR ESTE TIPO DE LINK. ABRE PLAYLISTS, ÁLBUMES, ARTISTAS Y CANCIONES.").to_string(),
            false,
            true,
        ),
        Some(Load::Failed(e)) if e == "not_found" && key.starts_with("youtube:") => (l.t("YOUTUBE MUSIC DOES NOT HAVE THIS PAGE: IT WAS REMOVED, OR THE LINK IS WRONG.", "YOUTUBE MUSIC NO TIENE ESTA PÁGINA: LA SACARON O EL LINK ESTÁ MAL.").to_string(), false, true),
        Some(Load::Failed(e)) if e == "not_found" => (
            match kind {
                "playlist" => l.t("THIS PLAYLIST IS PRIVATE, OR IT DOES NOT EXIST. SPOTSEEK SEES ONLY PUBLIC PLAYLISTS.", "ESTA PLAYLIST ES PRIVADA O NO EXISTE. SPOTSEEK SOLO VE PLAYLISTS PÚBLICAS."),
                "album" => l.t("SPOTIFY DOES NOT HAVE THIS ALBUM: IT WAS REMOVED, OR THE LINK IS WRONG.", "SPOTIFY NO TIENE ESTE ÁLBUM: LO SACARON O EL LINK ESTÁ MAL."),
                "artist" => l.t("SPOTIFY DOES NOT HAVE THIS ARTIST: THE LINK IS WRONG, OR THE ARTIST IS GONE.", "SPOTIFY NO TIENE ESTE ARTISTA: EL LINK ESTÁ MAL O YA NO ESTÁ."),
                "track" => l.t("SPOTIFY DOES NOT HAVE THIS SONG: IT WAS REMOVED, OR THE LINK IS WRONG.", "SPOTIFY NO TIENE ESTA CANCIÓN: LA SACARON O EL LINK ESTÁ MAL."),
                _ => l.t("SPOTIFY DOES NOT HAVE THIS PAGE.", "SPOTIFY NO TIENE ESTA PÁGINA."),
            }
            .to_string(),
            false,
            true,
        ),
        Some(Load::Failed(e)) if !key.starts_with("youtube:") && is_rate_limited(e) => {
            rate_limited = true;
            let text = match rate_limit_secs(e) {
                Some(secs) => match l {
                    Lang::En => format!("SPOTIFY ASKED TO SLOW DOWN (TOO MANY REQUESTS). WAIT ABOUT {secs}S AND TRY AGAIN."),
                    Lang::Es => format!("SPOTIFY PIDIÓ IR MÁS DESPACIO (DEMASIADAS CONSULTAS). ESPERÁ UNOS {secs}S Y PROBÁ DE NUEVO."),
                },
                None => l.t(
                    "SPOTIFY ASKED TO SLOW DOWN (TOO MANY REQUESTS). WAIT A MINUTE AND TRY AGAIN.",
                    "SPOTIFY PIDIÓ IR MÁS DESPACIO (DEMASIADAS CONSULTAS). ESPERÁ UN MINUTO Y PROBÁ DE NUEVO.",
                ).to_string(),
            };
            (text, true, false)
        }
        Some(Load::Failed(e)) if key.starts_with("youtube:") => (format!("{} {}", l.t("YOUTUBE MUSIC DID NOT ANSWER:", "YOUTUBE MUSIC NO RESPONDIÓ:"), e.to_uppercase()), true, false),
        Some(Load::Failed(e)) => (format!("{} {}", l.t("SPOTIFY DID NOT ANSWER:", "SPOTIFY NO RESPONDIÓ:"), e.to_uppercase()), true, false),
        _ => (l.t("LOADING…", "CARGANDO…").to_string(), false, false),
    };
    let mut r = col().key(format!("ex-state-{key}")).w_full().px(pad).gap(14.0)
        .child(text(msg).font(mono(if gone { 15.0 } else { 13.0 }, if gone { 700.0 } else { 600.0 })).color(if failed { red() } else if gone { ink() } else { muted() }).wrap().w_full());
    if rate_limited && s.explore.yt_usable() && !key.starts_with("search:") {
        r = r.child(text(l.t(
            "YOU CAN STILL SEARCH YOUTUBE MUSIC ABOVE.",
            "MIENTRAS TANTO PODÉS BUSCAR EN YOUTUBE MUSIC ARRIBA.",
        )).font(mono(12.0, 600.0)).color(muted()).wrap().w_full());
    }
    if gone {
        let mut buttons = row().gaps(10.0, 10.0).flex_wrap();
        if s.explore.stack.len() > 1 {
            buttons = buttons.child(button("ex-gone-back", l.t("← BACK", "← VOLVER"), true).on_press(|s: &mut State| {
                s.explore.back();
            }));
        }
        // The same link in Spotify: there a signed-in person can see their own private playlist.
        let link = key.strip_prefix("link:").map(str::to_string).or_else(|| crate::explore::web_link(key));
        if let Some(link) = link.filter(|x| x.starts_with("http")) {
            let name = if key.starts_with("youtube:") { l.t("OPEN IN YOUTUBE MUSIC ↗", "ABRIR EN YOUTUBE MUSIC ↗") } else { l.t("OPEN IN SPOTIFY ↗", "ABRIR EN SPOTIFY ↗") };
            buttons = buttons.child(button("ex-gone-spotify", name, false).on_press_tx(move |_: &mut State, tx: &mut Tx| {
                let _ = tx.open_url(&link);
            }));
        }
        r = r.child(buttons);
    }
    if failed {
        let k = key.to_string();
        r = r.child(row().child(button("ex-retry", l.t("TRY AGAIN", "PROBAR DE NUEVO"), false).on_press(move |s: &mut State| {
            s.explore.pages.remove(&k);
            s.explore.load(&k);
            if k == HOME {
                s.explore.pages.remove(BROWSE);
                s.explore.load(BROWSE);
            }
        })));
    }
    r
}

/// A picture: the image when it is here, a faint block while it loads, else a block in a
/// poster colour with the first letter.
fn pic(s: &State, key: String, url: &str, title: &str, side: f32, round: bool, seed: usize) -> El {
    let b = el().key(key).size(side, side).clip_rounded(if round { side / 2.0 } else { 0.0 });
    let cover = if url.is_empty() { Some(Cover::None) } else { s.explore.image(url).map(|p| s.media.cover("", &p)) };
    match cover {
        Some(Cover::Ready(px)) => b.pixels_fit(&px, SurfaceFit::Fill),
        None | Some(Cover::Loading) => b.fill(ink().alpha(0.08)),
        Some(Cover::None) => {
            let letter = title.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            b.fill(stripe(seed)).center().child(text(letter).font(display(side * 0.42)).color(ink()))
        }
    }
}

fn kind_label(l: Lang, kind: &str) -> &'static str {
    match kind {
        "track" => l.t("SONG", "CANCIÓN"),
        "album" => l.t("ALBUM", "ÁLBUM"),
        "artist" => l.t("ARTIST", "ARTISTA"),
        "channel" => l.t("CHANNEL", "CANAL"),
        "playlist" => "PLAYLIST",
        "user" => l.t("PROFILE", "PERFIL"),
        _ => l.t("GENRE", "GÉNERO"),
    }
}

/// The title of a shelf: a block in a poster colour and the words, with ALL or LESS.
fn shelf_title(s: &State, id: &str, title: &str, i: usize, more: bool, pad: f32) -> El {
    let l = s.lang;
    let open = s.explore.expanded.contains(id);
    let mut r = row().key(format!("st-{id}")).w_full().px(pad).gap(12.0).center_y()
        .child(el().size(14.0, 14.0).fill(stripe(i)))
        .child(text(title.to_uppercase()).font(display(26.0)).color(ink()).truncate().shrink().min_w(0.0))
        .child(el().grow(1.0).h(2.0).fill(ink().alpha(0.15)));
    if more {
        let id = id.to_string();
        r = r.child(link_text(&format!("all-{id}"), if open { l.t("LESS", "MENOS") } else { l.t("ALL →", "TODO →") }).on_press(move |s: &mut State| {
            if !s.explore.expanded.remove(&id) {
                s.explore.expanded.insert(id.clone());
            }
        }));
    }
    r
}

/// The card width of a shelf: in a narrow window part of a third card shows, so the shelf
/// looks like what it is (a row that scrolls sideways).
fn card_w(size: [f32; 2]) -> f32 {
    let w = size[0] - ex_pad(size) * 2.0;
    if tight(size) { (w / 2.35).floor() } else if vertical(size) { 150.0 } else { 168.0 }
}

/// The card width of a grid: the cards fill the width.
fn grid_w(size: [f32; 2]) -> f32 {
    let w = size[0] - ex_pad(size) * 2.0;
    let cols = ((w + 14.0) / (card_w(size) + 14.0)).floor().max(2.0);
    ((w - 14.0 * (cols - 1.0)) / cols).floor()
}

/// A row of cards that scrolls sideways, or all of them in a grid.
fn shelf(s: &State, screen: &str, sec: &Section, i: usize, size: [f32; 2]) -> El {
    let pad = ex_pad(size);
    let id = format!("{screen}#{}", sec.key.clone() + &sec.title);
    let w = card_w(size);
    let open = s.explore.expanded.contains(&id);
    let gap = 14.0;
    let fits = (((size[0] - pad * 2.0) + gap) / (w + gap)).floor().max(1.0) as usize;
    let title = shelf_title(s, &id, &sec.title, i, sec.items.len() > fits, pad);
    let (songs, at) = songs_of(s, &sec.items, "");
    let body = if open {
        let mut g = row().w_full().px(pad).gaps(18.0, gap).flex_wrap();
        for (j, it) in sec.items.iter().enumerate() {
            g = g.child(card(s, &id, j, it, grid_w(size), at[j].map(|k| (songs.clone(), k))));
        }
        g
    } else {
        let mut r = row().gap(gap).px(pad);
        for (j, it) in sec.items.iter().enumerate() {
            r = r.child(card(s, &id, j, it, w, at[j].map(|k| (songs.clone(), k))));
        }
        row().key(format!("shelf-{id}")).w_full().scroll_x().child(r)
    };
    col().key(format!("sec-{id}")).w_full().gap(14.0)
        .transition(Transition::offset(0.0, 18.0).combined(Transition::opacity()))
        .enter_delay((i as f32 * 0.05).min(0.4))
        .child(title).child(body)
}

/// The downloaded songs of a list, for the player, and for each item its place among them.
/// `cover` is the image for songs with none of their own (the tracks of an album).
fn songs_of(s: &State, items: &[Item], cover: &str) -> (Arc<Vec<Song>>, Vec<Option<usize>>) {
    let mut songs = Vec::new();
    let mut at = Vec::with_capacity(items.len());
    for t in items {
        let path = if t.kind == "track" { s.have_item(t) } else { None };
        at.push(path.map(|path| {
            songs.push(Song { path, title: t.title.clone(), artist: t.subtitle.clone(), image: if t.image.is_empty() { cover.to_string() } else { t.image.clone() }, secs: t.secs, album: t.album.clone(), artist_uri: t.artist.clone(), artists: t.owner_links("") });
            songs.len() - 1
        }));
    }
    (Arc::new(songs), at)
}

/// This song is in the player and it plays.
fn playing_now(s: &State, song: &Song) -> bool {
    let st = s.media.status();
    s.explore.song().is_some_and(|x| x.path == song.path) && st.path == song.path && (st.playing || st.buffering)
}

type Play = Option<(Arc<Vec<Song>>, usize)>;

fn card(s: &State, shelf: &str, j: usize, it: &Item, w: f32, play: Play) -> El {
    let l = s.lang;
    let round = it.kind == "artist" || it.kind == "user";
    let sub = if it.subtitle.is_empty() { kind_label(l, &it.kind).to_string() } else { it.subtitle.to_uppercase() };
    let sub = if it.year > 0 && it.kind == "album" { format!("{} · {sub}", it.year) } else { sub };
    let (uri, album) = (it.uri.clone(), it.album.clone());
    let mut c = col().key(format!("card-{shelf}-{j}")).w(w).gap(6.0).cursor(Cursor::Pointer).role("link").label(&it.title);
    c = match &play {
        // A downloaded song: a double click plays it (so one click does not leave the screen).
        Some((queue, at)) => {
            let (queue, at) = (queue.clone(), *at);
            c.on_double_press_tx(move |s: &mut State, tx: &mut Tx| {
                s.explore_start(queue.clone(), at);
                tx.wake_after(std::time::Duration::from_millis(100));
            })
        }
        // A YouTube video has no page of its own: the card opens its artist/channel (or picker).
        None if it.youtube() && it.kind == "track" => {
            let owners = it.owner_links(s.explore.current());
            let title = it.title.clone();
            let fallback = it.album.clone();
            c.on_press(move |s: &mut State| {
                if !owners.is_empty() {
                    s.explore.open_owners(&title, owners.clone());
                } else if !fallback.is_empty() && s.explore.current() != fallback {
                    s.explore.open_item(&fallback, "");
                }
            })
        }
        None => c.on_press(move |s: &mut State| s.explore.open_item(&uri, &album)),
    };
    let card_owners = if it.kind == "track" { it.owner_links(s.explore.current()) } else { Vec::new() };
    let sub_el = if !card_owners.is_empty() {
        let hint = if it.youtube() { l.t("Open channel", "Abrir canal") } else { l.t("Open artist", "Abrir artista") };
        row().w_full().child(owner_link(format!("cardch-{shelf}-{j}"), sub, it.title.clone(), card_owners, hint, false))
    } else {
        text(sub).font(mono(11.0, 500.0)).color(muted()).truncate().w_full()
    };
    c = c
        .child(pic(s, format!("pic-{shelf}-{j}"), &it.image, &it.title, w, round, j))
        .child(text(it.title.to_uppercase()).font(mono(13.0, 700.0)).color(ink()).wrap().max_lines(2).w_full())
        .child(sub_el);
    if it.kind == "track" {
        if let Some((queue, at)) = play {
            // Already downloaded: it plays, and it drags out to another app.
            c = drags(c, &queue[at].path);
            let on = playing_now(s, &queue[at]);
            let label = if on { l.t("❚❚ PAUSE", "❚❚ PAUSA") } else { l.t("▶ PLAY", "▶ ESCUCHAR") };
            c = c.child(row().key(format!("dl-{shelf}-{j}")).h(24.0).px(8.0).center().fill(if on { red() } else { ink() }).border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(label)
                .hover(red())
                .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                    s.explore_play(queue.clone(), at);
                    tx.wake_after(std::time::Duration::from_millis(100));
                })
                .child(text(label.to_string()).font(mono(11.0, 700.0)).color(paper())));
        } else {
            c = c.child(card_download(s, &format!("dl-{shelf}-{j}"), &it.uri));
        }
    } else if it.kind == "album" || it.kind == "playlist" {
        // The whole album or playlist, with no need to open it.
        c = c.child(card_download(s, &format!("dl-{shelf}-{j}"), &it.uri));
    }
    c
}

/// DOWNLOAD on a card, or what the download does with it now.
fn card_download(s: &State, key: &str, uri: &str) -> El {
    let l = s.lang;
    let st = s.dl_state(uri, "");
    let uri = uri.to_string();
    match card_state(l, st) {
        None => small_button(key, l.t("DOWNLOAD ↓", "DESCARGAR ↓")).on_press(move |s: &mut State| s.explore_download(&uri)),
        Some(label) if st == Dl::Missing => small_button(key, &label).on_press(move |s: &mut State| s.explore_download(&uri)),
        Some(label) => row().key(key).h(24.0).px(8.0).center().border(2.0, ink().alpha(0.35)).fill(if matches!(st, Dl::Queued) { Color::TRANSPARENT } else { yellow() }).role("img").label(&label)
            .child(text(label.clone()).font(mono(11.0, 700.0)).color(ink())),
    }
}

fn small_button(key: &str, label: &str) -> El {
    row().key(key).h(24.0).px(8.0).center().border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(label)
        .hover(yellow())
        .child(text(label.to_string()).font(mono(11.0, 700.0)).color(ink()))
}

/// Genre and mood cards: a block in the genre's colour with its name.
fn genre_grid(s: &State, screen: &str, sec: &Section, i: usize, size: [f32; 2]) -> El {
    let pad = ex_pad(size);
    let id = format!("{screen}#{}", sec.key.clone() + &sec.title);
    let open = s.explore.expanded.contains(&id);
    let gap = 12.0;
    let avail = size[0] - pad * 2.0;
    let cols = if tight(size) { 2.0 } else { ((avail + gap) / (190.0 + gap)).floor().max(2.0) };
    let w = ((avail - gap * (cols - 1.0)) / cols).floor();
    let shown = if open { sec.items.len() } else { (cols as usize) * 3 };
    let mut g = row().w_full().px(pad).gaps(gap, gap).flex_wrap();
    for (j, it) in sec.items.iter().take(shown).enumerate() {
        let fill = hex(&it.color).unwrap_or_else(|| stripe(j));
        let uri = it.uri.clone();
        g = g.child(col().key(format!("genre-{id}-{j}")).size(w, (w * 0.56).round()).px(12.0).py(12.0).fill(fill).cursor(Cursor::Pointer).role("link").label(&it.title)
            .hover(ink())
            .on_press(move |s: &mut State| s.explore.open_item(&uri, ""))
            .child(text(it.title.to_uppercase()).font(display(if w < 170.0 { 20.0 } else { 24.0 })).color(paper()).wrap().max_lines(2).w_full()));
    }
    col().key(format!("sec-{id}")).w_full().gap(14.0)
        .transition(Transition::offset(0.0, 18.0).combined(Transition::opacity()))
        .enter_delay((i as f32 * 0.05).min(0.4))
        .child(shelf_title(s, &id, &sec.title, i, sec.items.len() > shown || open, pad))
        .child(g)
}

fn search_results(s: &State, key: &str, page: &Page, size: [f32; 2], mut out: El) -> El {
    let l = s.lang;
    let pad = ex_pad(size);
    // The YouTube filter with the check off (or no yt-dlp) shows everything.
    let filter = match FILTERS[s.explore.filter.min(FILTERS.len() - 1)] {
        "youtube" => "all",
        f => f,
    };
    // What only YouTube Music has goes after Spotify's songs (at the end when it found none).
    let mut youtube = if matches!(filter, "all" | "tracks") { youtube_section(s, key, Some(page), size, false, filter == "tracks", page.sections.len()) } else { None };
    if page.sections.is_empty() && youtube.is_none() {
        return out.child(text(l.t("NOTHING FOUND", "NO SE ENCONTRÓ NADA")).font(mono(13.0, 600.0)).color(muted()).w_full().px(pad));
    }
    for (i, sec) in page.sections.iter().enumerate() {
        if filter != "all" && sec.key != filter {
            continue;
        }
        let title = match sec.key.as_str() {
            "top" => l.t("Top results", "Lo más buscado"),
            "tracks" => l.t("Songs", "Canciones"),
            "artists" => l.t("Artists", "Artistas"),
            "albums" => l.t("Albums", "Álbumes"),
            "playlists" => "Playlists",
            "featured" => l.t("Featuring", "Con esto"),
            "users" => l.t("Profiles", "Perfiles"),
            "genres" => l.t("Genres and moods", "Géneros y climas"),
            _ => "",
        };
        let sec = Section { title: if title.is_empty() { sec.title.clone() } else { title.into() }, ..sec.clone() };
        if sec.key == "tracks" {
            // Songs are a list; ALL shows the five best, the filter shows every one.
            let n = if filter == "tracks" { sec.items.len() } else { 5 };
            let p = Page { tracks: sec.items.iter().take(n).cloned().collect(), kind: "search".into(), ..Default::default() };
            out = out.child(col().key(format!("sec-{key}-tracks")).w_full().gap(10.0)
                .transition(Transition::offset(0.0, 18.0).combined(Transition::opacity()))
                .enter_delay((i as f32 * 0.05).min(0.4))
                .child(shelf_title(s, &format!("{key}#tracks"), &sec.title, i, false, pad))
                .child(track_list(s, key, &p, size)));
            if let Some(yt) = youtube.take() {
                out = out.child(yt);
            }
        } else if sec.key == "genres" {
            out = out.child(genre_grid(s, key, &sec, i, size));
        } else if filter != "all" {
            // One kind: all of it, in a grid.
            let id = format!("{key}#{}", sec.key.clone() + &sec.title);
            let w = grid_w(size);
            let mut g = row().w_full().px(pad).gaps(18.0, 14.0).flex_wrap();
            let (songs, at) = songs_of(s, &sec.items, "");
            for (j, it) in sec.items.iter().enumerate() {
                g = g.child(card(s, &id, j, it, w, at[j].map(|k| (songs.clone(), k))));
            }
            out = out.child(g);
        } else {
            out = out.child(shelf(s, key, &sec, i, size));
        }
    }
    if let Some(yt) = youtube {
        out = out.child(yt);
    }
    out
}

/// The top of an artist, album, playlist or genre page.
fn header(s: &State, page: &Page, size: [f32; 2]) -> El {
    let l = s.lang;
    let v = vertical(size);
    let pad = ex_pad(size);
    let round = page.kind == "artist" || page.kind == "channel";
    let side = if tight(size) { 104.0 } else if v { 150.0 } else { 210.0 };
    let title_size = if tight(size) { 30.0 } else if v { 40.0 } else { 58.0 };
    let yt = page.uri.starts_with("youtube:");
    let label = text(if yt { format!("{} · YOUTUBE MUSIC", kind_label(l, &page.kind)) } else { kind_label(l, &page.kind).to_string() }).font(mono(12.0, 700.0)).color(muted());
    let title = text(page.title.to_uppercase()).key("ex-title").font(display(title_size)).color(ink()).wrap().max_lines(3).w_full();
    let mut facts = col().w_full().gap(6.0);
    if !page.subtitle.is_empty() {
        let sub = if page.subtitle == "Verified artist" { l.t("VERIFIED ARTIST", "ARTISTA VERIFICADO").to_string() } else { page.subtitle.to_uppercase() };
        let head_owners: Vec<ArtistLink> = if page.kind == "album" {
            page.sections
                .iter()
                .find(|x| x.key == "artists")
                .map(|sec| sec.items.iter().filter(|a| !a.uri.is_empty()).map(|a| ArtistLink { name: a.title.clone(), uri: a.uri.clone() }).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        facts = facts.child(if !head_owners.is_empty() {
            let hint = if yt { l.t("Open channel", "Abrir canal") } else { l.t("Open artist", "Abrir artista") };
            let title = page.title.clone();
            row().w_full().child(
                row().key("ex-head-artist").pr(3.0).center_y().shrink().min_w(0.0).cursor(Cursor::Pointer).role("link").label(hint)
                    .hover(yellow())
                    .on_press(move |s: &mut State| s.explore.open_owners(&title, head_owners.clone()))
                    .child(text(format!("{sub} →")).font(mono(14.0, 700.0)).color(ink()).truncate().shrink().min_w(0.0)),
            )
        } else {
            text(sub).font(mono(14.0, 700.0)).color(ink()).wrap().max_lines(2).w_full()
        });
    }
    for st in &page.stats {
        facts = facts.child(text(stat_text(l, st).to_uppercase()).font(mono(12.0, 600.0)).color(muted()).wrap().w_full());
    }
    let had = page.tracks.iter().filter(|t| s.have_item(t).is_some()).count();
    if had > 0 && page.kind != "artist" {
        let msg = if had == page.tracks.len() {
            l.t("✓ ALL ALREADY DOWNLOADED", "✓ YA DESCARGASTE TODAS").to_string()
        } else {
            match l {
                Lang::En => format!("✓ {had} OF {} ALREADY DOWNLOADED · ▶ PLAYS THEM", page.tracks.len()),
                Lang::Es => format!("✓ YA TENÉS {had} DE {} · ▶ LAS ESCUCHÁS", page.tracks.len()),
            }
        };
        facts = facts.child(text(msg).font(mono(12.0, 700.0)).color(ink()).wrap().w_full());
    }
    if !page.about.is_empty() {
        facts = facts.child(text(page.about.clone()).font(mono(12.0, 500.0)).color(ink()).wrap().max_lines(if v { 4 } else { 3 }).w_full());
    }
    let mut buttons = row().gaps(10.0, 10.0).flex_wrap().pt(4.0);
    if (page.kind == "album" || page.kind == "playlist") && had < page.tracks.len() {
        let uri = page.uri.clone();
        let left = page.tracks.len() - had;
        buttons = buttons.child(match s.dl_state(&page.uri, "") {
            Dl::None | Dl::Missing | Dl::Searching | Dl::Loading(_) => {
                // With some songs there already, only the others download.
                let label = if had == 0 {
                    l.t("DOWNLOAD ALL ↓", "DESCARGAR TODO ↓").to_string()
                } else {
                    match l {
                        Lang::En => format!("DOWNLOAD THE OTHER {left} ↓"),
                        Lang::Es => format!("DESCARGAR LAS OTRAS {left} ↓"),
                    }
                };
                button("ex-download", &label, true).on_press(move |s: &mut State| s.explore_download(&uri))
            }
            st => {
                let label = match st {
                    Dl::Job(_, 0) => l.t("STARTING…", "EMPEZANDO…").to_string(),
                    Dl::Job(d, n) => format!("{} {d} / {n}", l.t("DOWNLOADING", "DESCARGANDO")),
                    _ => l.t("IN THE QUEUE", "EN LA COLA").to_string(),
                };
                row().key("ex-download").h(46.0).px(20.0).center().fill(yellow()).border(2.0, ink()).role("img").label(&label)
                    .child(text(label.clone()).font(mono(14.0, 600.0)).color(ink()))
            }
        });
    }
    if had > 0 {
        let (songs, _) = songs_of(s, &page.tracks, &page.image);
        buttons = buttons.child(button("ex-play", l.t("▶ PLAY DOWNLOADED", "▶ ESCUCHAR LAS DESCARGADAS"), false).on_press_tx(move |s: &mut State, tx: &mut Tx| {
            s.explore_play(songs.clone(), 0);
            tx.wake_after(std::time::Duration::from_millis(100));
        }));
    }
    if let Some(link) = crate::explore::web_link(&page.uri) {
        let name = if yt { l.t("OPEN IN YOUTUBE MUSIC ↗", "ABRIR EN YOUTUBE MUSIC ↗") } else { l.t("OPEN IN SPOTIFY ↗", "ABRIR EN SPOTIFY ↗") };
        buttons = buttons.child(button("ex-spotify", name, false).on_press_tx(move |_: &mut State, tx: &mut Tx| {
            let _ = tx.open_url(&link);
        }));
    }
    let picture = if page.image.is_empty() && page.kind == "page" { el() } else { pic(s, format!("ex-cover-{}", page.uri), &page.image, &page.title, side, round, 0) };
    let block = if tight(size) {
        col().w_full().gap(12.0)
            .child(row().w_full().gap(14.0).center_y().child(picture).child(col().grow(1.0).min_w(0.0).gap(4.0).child(label).child(title)))
            .child(facts).child(buttons)
    } else {
        row().w_full().gap(if v { 18.0 } else { 28.0 })
            .child(picture)
            .child(col().grow(1.0).min_w(0.0).gap(8.0).child(label).child(title).child(facts).child(buttons))
    };
    block.key("ex-header").px(pad).transition(Transition::offset(0.0, 12.0).combined(Transition::opacity()))
}

/// The engine's stats are English ("28,350,251 monthly listeners"); the Spanish window says them in Spanish.
fn stat_text(l: Lang, st: &str) -> String {
    if !l.es() {
        return st.to_string();
    }
    st.replace("monthly listeners", "oyentes por mes").replace("subscribers", "suscriptores").replace("songs", "canciones").replace("minutes", "minutos").replace("followers", "seguidores").replace("saves", "guardados").replace("tracks", "canciones").replace("single", "sencillo").replace("compilation", "compilado").replace("album", "álbum")
}

/// Tracks as rows: cover, title and artists, BPM and key (when the playlist has them),
/// length, DOWNLOAD. A press on a row opens its album.
fn track_list(s: &State, screen: &str, page: &Page, size: [f32; 2]) -> El {
    let l = s.lang;
    let pad = ex_pad(size);
    let wide = !tight(size);
    let is_album = page.kind == "album";
    let mut list = col().key(format!("tracks-{screen}")).w_full().px((pad - 8.0).max(0.0));
    let (songs, at) = songs_of(s, &page.tracks, &page.image);
    for (i, t) in page.tracks.iter().enumerate() {
        let mark = !s.explore.highlight.is_empty() && s.explore.highlight == t.uri;
        let lead = if is_album {
            row().size(36.0, 36.0).center().child(text(format!("{}", i + 1)).font(mono(13.0, 600.0)).color(muted()))
        } else {
            pic(s, format!("tp-{screen}-{i}"), &t.image, &t.title, 36.0, false, i)
        };
        // The room for the names: the row less what is beside them. A longer title moves.
        let mut beside = 16.0 + 36.0 + 12.0 + 30.0 + 12.0;
        // A set of more than an hour ("1:24:57") needs more room than a song.
        let len = clock(t.secs as f64);
        let len_w = mono_w(&len, 12.0).max(44.0);
        if t.secs > 0 {
            beside += len_w + 12.0;
        }
        if t.bpm > 0.0 && wide {
            beside += 62.0 + 12.0;
        }
        if !t.key.is_empty() && wide {
            beside += 12.0 + 16.0 + mono_w(&t.key, 11.0);
        }
        if t.youtube() {
            beside += 12.0 + 10.0 + mono_w("YT", 11.0);
        }
        // A downloaded song has DELETE (in a narrow window it is in the player only).
        let del = at[i].filter(|_| wide).map(|k| songs[k].path.clone());
        if let Some(p) = &del {
            beside += 12.0 + delete_w(s, p, true);
        }
        let names_w = (size[0] - (pad - 8.0).max(0.0) * 2.0 - beside).max(60.0);
        let mut names = col().grow(1.0).min_w(0.0).gap(2.0)
            .child(ticker(&format!("tt-{screen}-{i}"), &t.title.to_uppercase(), names_w, 13.0, 700.0, ink(), false));
        let owners = t.owner_links(&page.uri);
        let owner_hint = if owners.len() > 1 {
            if t.youtube() { l.t("Choose channel", "Elegir canal") } else { l.t("Choose artist", "Elegir artista") }
        } else if t.youtube() {
            l.t("Open channel", "Abrir canal")
        } else {
            l.t("Open artist", "Abrir artista")
        };
        let plays_tail = if t.plays > 0 && wide {
            let what = if t.note.is_empty() { l.t("PLAYS", "REPRODUCCIONES") } else { l.t("VIEWS", "VISTAS") };
            format!(" · {} {what}", short_count(t.plays))
        } else {
            String::new()
        };
        if !owners.is_empty() && !t.note.is_empty() && t.note != "clip" && !t.by.is_empty() {
            // A YouTube upload by another channel: the uploader name opens their channel.
            let prefix = format!("{} · {} {} ", t.subtitle.to_uppercase(), l.t("UPLOAD", "SUBIDA"), l.t("BY", "DE"));
            let mut sub_row = row().w_full().center_y()
                .child(text(prefix).font(mono(11.0, 500.0)).color(muted()).truncate().shrink().min_w(0.0))
                .child(owner_link(format!("trch-{screen}-{i}"), t.by.to_uppercase(), t.title.clone(), owners.clone(), owner_hint, false));
            if !plays_tail.is_empty() {
                sub_row = sub_row.child(text(plays_tail).font(mono(11.0, 500.0)).color(muted()).truncate().shrink().min_w(0.0));
            }
            names = names.child(sub_row);
        } else if !owners.is_empty() && !t.subtitle.is_empty() {
            // Artist or channel name opens their page (or picker when there are several; works on downloaded songs too).
            let mut tail = String::new();
            if t.note == "clip" {
                tail = format!(" · {}", l.t("MUSIC VIDEO", "VIDEO OFICIAL"));
            } else if !t.note.is_empty() {
                tail = format!(" · {}", l.t("UPLOAD", "SUBIDA"));
            }
            tail.push_str(&plays_tail);
            let mut sub_row = row().w_full().center_y()
                .child(owner_link(format!("trch-{screen}-{i}"), t.subtitle.to_uppercase(), t.title.clone(), owners.clone(), owner_hint, false));
            if !tail.is_empty() {
                sub_row = sub_row.child(text(tail).font(mono(11.0, 500.0)).color(muted()).truncate().shrink().min_w(0.0));
            }
            names = names.child(sub_row);
        } else {
            let mut sub = t.subtitle.to_uppercase();
            if !t.note.is_empty() {
                if t.note == "clip" {
                    sub = format!("{sub} · {}", l.t("MUSIC VIDEO", "VIDEO OFICIAL"));
                } else {
                    sub = format!("{sub} · {}", l.t("UPLOAD", "SUBIDA"));
                    if !t.by.is_empty() {
                        sub = format!("{sub} {} {}", l.t("BY", "DE"), t.by.to_uppercase());
                    }
                }
            }
            sub.push_str(&plays_tail);
            if !sub.is_empty() {
                names = names.child(text(sub).font(mono(11.0, 500.0)).color(muted()).truncate().w_full());
            }
        }
        let mut r = row().key(format!("tr-{screen}-{i}")).w_full().h(52.0).px(8.0).gap(12.0).center_y()
            .fill(if mark { yellow() } else { Color::TRANSPARENT })
            .hover(if mark { yellow() } else { ink().alpha(0.06) })
            .child(lead).child(names);
        if t.bpm > 0.0 && wide {
            r = r.child(text(format!("{:.0} BPM", t.bpm)).font(mono(11.0, 700.0)).color(ink()).w(62.0).align(Align::End));
        }
        if !t.key.is_empty() && wide {
            r = r.child(row().h(20.0).px(6.0).center().border(2.0, ink()).child(text(t.key.clone()).font(mono(11.0, 700.0)).color(ink())));
        }
        if t.youtube() {
            r = r.child(row().h(20.0).px(5.0).center().fill(red()).role("img").label(l.t("From YouTube Music", "De YouTube Music")).child(text("YT").font(mono(11.0, 700.0)).color(paper())));
        }
        if t.secs > 0 {
            r = r.child(text(len).font(mono(12.0, 600.0)).color(muted()).w(len_w).align(Align::End));
        }
        if let Some(p) = &del {
            r = r.child(delete_control(s, &format!("trdel-{screen}-{i}"), p, false, true));
        }
        let uri = t.uri.clone();
        r = r.child(match at[i] {
            // Already downloaded: it plays (the ink button), and pauses when it is the one that plays.
            Some(k) => {
                let on = playing_now(s, &songs[k]);
                let queue = songs.clone();
                row().key(format!("trdl-{screen}-{i}")).size(30.0, 30.0).center().fill(if on { red() } else { ink() }).border(2.0, ink()).cursor(Cursor::Pointer).role("button")
                    .label(if on { l.t("Pause", "Pausa") } else { l.t("Play (already downloaded)", "Escuchar (ya descargada)") })
                    .hover(red())
                    .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                        s.explore_play(queue.clone(), k);
                        tx.wake_after(std::time::Duration::from_millis(100));
                    })
                    .child(text(if on { "❚❚" } else { "▶" }).font(mono(if on { 10.0 } else { 13.0 }, 700.0)).color(paper()))
            }
            None => match row_state(format!("trdl-{screen}-{i}"), l, s.dl_state(&t.uri, &page.uri), &t.uri) {
                Some(state) => state,
                None => row().key(format!("trdl-{screen}-{i}")).size(30.0, 30.0).center().border(2.0, ink()).cursor(Cursor::Pointer).role("button").label(l.t("Download", "Descargar"))
                    .hover(red())
                    .on_press(move |s: &mut State| s.explore_download(&uri))
                    .child(text("↓").font(mono(15.0, 700.0)).color(ink())),
            },
        });
        if let Some(k) = at[i] {
            // A downloaded song: a double click on the row plays it. One click does nothing,
            // so the first click of the two does not leave the screen.
            let queue = songs.clone();
            r = drags(r, &songs[k].path).cursor(Cursor::Pointer).on_double_press_tx(move |s: &mut State, tx: &mut Tx| {
                s.explore_start(queue.clone(), k);
                tx.wake_after(std::time::Duration::from_millis(100));
            });
        } else if t.youtube() {
            // A YouTube result opens its artist/channel (or picker when there are several),
            // falling back to its album when no channel is known.
            if !owners.is_empty() {
                let title = t.title.clone();
                r = r.cursor(Cursor::Pointer).on_press(move |s: &mut State| s.explore.open_owners(&title, owners.clone()));
            } else if !t.album.is_empty() && t.album != page.uri {
                let target = t.album.clone();
                r = r.cursor(Cursor::Pointer).on_press(move |s: &mut State| s.explore.open_item(&target, ""));
            }
        } else if !is_album {
            let (uri, album) = (t.uri.clone(), t.album.clone());
            r = r.cursor(Cursor::Pointer).on_press(move |s: &mut State| s.explore.open_item(&uri, &album));
        }
        list = list.child(r);
    }
    list
}

/// An inline link to one or more artists/channels (navigates directly when one, opens picker when several).
fn owner_link(key: String, label: String, title: String, owners: Vec<ArtistLink>, hint: &'static str, dark: bool) -> El {
    let fg = if dark { paper().alpha(0.82) } else { ink().alpha(0.75) };
    let hv = if dark { red() } else { yellow() };
    row().key(key).pr(3.0).center_y().shrink().min_w(0.0).cursor(Cursor::Pointer).role("link").label(hint)
        .hover(hv)
        .on_press(move |s: &mut State| s.explore.open_owners(&title, owners.clone()))
        .child(text(format!("{label} →")).font(mono(11.0, 600.0)).color(fg).truncate().shrink().min_w(0.0))
}

/// Modal list for picking which artist or YouTube channel to open when a song has several.
pub(super) fn artist_picker(s: &State, size: [f32; 2]) -> El {
    let Some((title, owners)) = &s.explore.pick_artists else { return el().key("artist-picker-layer") };
    let l = s.lang;
    let stack = tight(size);
    let yt = owners.iter().all(|a| a.uri.starts_with("youtube:"));
    let eyebrow = if yt { l.t("CHOOSE CHANNEL", "ELEGÍ UN CANAL") } else { l.t("CHOOSE ARTIST", "ELEGÍ UN ARTISTA") };
    let close = row().key("ap-close").size(30.0, 30.0).center().cursor(Cursor::Pointer).role("button").label(l.t("Close", "Cerrar"))
        .hover(red())
        .on_press(|s: &mut State| s.explore.pick_artists = None)
        .child(text("×").font(mono(18.0, 600.0)).color(ink()));
    let mut rows = col().w_full().gap(8.0);
    for (i, a) in owners.iter().enumerate() {
        let uri = a.uri.clone();
        let name = a.name.to_uppercase();
        rows = rows.child(
            row().key(format!("ap-pick-{i}")).w_full().h(44.0).px(14.0).gap(12.0).center_y()
                .border(2.0, ink()).fill(Color::WHITE).cursor(Cursor::Pointer).role("link").label(&a.name)
                .hover(yellow())
                .on_press(move |s: &mut State| s.explore.open_item(&uri, ""))
                .child(el().size(10.0, 10.0).fill(stripe(i)))
                .child(text(name).font(mono(13.0, 700.0)).color(ink()).truncate().grow(1.0).min_w(0.0))
                .child(text("→").font(mono(15.0, 700.0)).color(ink())),
        );
    }
    let pad = if stack { 18.0 } else { 24.0 };
    let body = col().w_full().padding(pad).gap(14.0)
        .child(row().w_full().gap(10.0).center_y()
            .child(col().grow(1.0).min_w(0.0).gap(4.0)
                .child(text(eyebrow).font(mono(11.0, 700.0)).color(muted()))
                .child(text(title.to_uppercase()).font(display(if stack { 24.0 } else { 28.0 })).color(ink()).wrap().max_lines(2).w_full()))
            .child(close))
        .child(rows)
        .child(text(l.t("ESC CLOSES", "ESC CIERRA")).font(mono(11.0, 500.0)).color(muted()));
    let frame = col().key("artist-picker").w((size[0] - 24.0).min(420.0)).fill(paper()).border(3.0, ink()).shadow(18.0, 0.0, ink())
        .on_press(|_: &mut State| {})
        .child(col().w_full().max_h(size[1] - 48.0).scroll(ScrollSpec { stick_bottom: false }).child(body));
    col().key("artist-picker-layer").absolute(0.0, 0.0).w_full().h_full().center()
        .child(el().key("ap-scrim").absolute(0.0, 0.0).w_full().h_full().fill(ink().alpha(0.35)).on_press(|s: &mut State| s.explore.pick_artists = None))
        .child(frame)
        .transition(Transition::opacity())
}

/// 1019558711 → "1.0B"; 395931 → "396K".
fn short_count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.0}K", n as f64 / 1e3),
        1_000_000..=9_999_999 => format!("{:.1}M", n as f64 / 1e6),
        10_000_000..=999_999_999 => format!("{:.0}M", n as f64 / 1e6),
        _ => format!("{:.1}B", n as f64 / 1e9),
    }
}

/// The player, at the bottom of Explore: the cover and the names of the downloaded song, the
/// previous and the next of its list, play and the waveform (a press or a drag jumps there),
/// the file in its folder, and close.
fn player_bar(s: &State, size: [f32; 2]) -> El {
    let Some(song) = s.explore.song() else { return el().key("ex-player") };
    let l = s.lang;
    let on = playing_now(s, song);
    let (n, at) = (s.explore.queue.len(), s.explore.at);
    let step = |key: &str, glyph: &str, label: &'static str, by: isize, ok: bool| {
        row().key(key).size(30.0, 30.0).center().role("button").label(label)
            .cursor(if ok { Cursor::Pointer } else { Cursor::Default })
            .hover(if ok { red() } else { Color::TRANSPARENT })
            .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                s.explore_step(by);
                tx.wake_after(std::time::Duration::from_millis(100));
            })
            .child(text(glyph.to_string()).font(mono(12.0, 700.0)).color(if ok { paper() } else { paper().alpha(0.25) }))
    };
    let prev = step("exp-prev", "◀◀", l.t("Previous", "Anterior"), -1, at > 0);
    let next = step("exp-next", "▶▶", l.t("Next", "Siguiente"), 1, at + 1 < n);
    let close = row().key("exp-close").size(30.0, 30.0).center().cursor(Cursor::Pointer).role("button").label(l.t("Close the player", "Cerrar el reproductor"))
        .hover(red())
        .on_press(|s: &mut State| s.explore_close_player())
        .child(text("×").font(mono(18.0, 600.0)).color(paper()));
    let path = song.path.clone();
    let file = text(l.t("FILE ↗", "ARCHIVO ↗")).key("exp-file").font(mono(12.0, 700.0)).color(paper()).cursor(Cursor::Pointer).role("button")
        .label(l.t("Show the file in its folder", "Mostrar el archivo en su carpeta"))
        .on_press(move |_: &mut State| reveal(&path));
    let names = |w: f32| {
        let song_owners: Vec<ArtistLink> = if !song.artists.is_empty() {
            song.artists.clone()
        } else if !song.artist_uri.is_empty() {
            vec![ArtistLink { name: song.artist.clone(), uri: song.artist_uri.clone() }]
        } else {
            Vec::new()
        };
        let title = drags(ticker("exp-title", &song.title.to_uppercase(), w, 13.0, 700.0, paper(), false), &song.path);
        let title = if !song.album.is_empty() {
            let album = song.album.clone();
            title.cursor(Cursor::Pointer).role("button").label(l.t("Open the album", "Abrir el álbum")).on_press(move |s: &mut State| s.explore.go(&album))
        } else if !song_owners.is_empty() {
            let t = song.title.clone();
            let owners = song_owners.clone();
            title.cursor(Cursor::Pointer).role("button").label(l.t("Open channel", "Abrir canal")).on_press(move |s: &mut State| s.explore.open_owners(&t, owners.clone()))
        } else {
            title
        };
        let sub_el = if !song_owners.is_empty() && !song.artist.is_empty() {
            let yt = song_owners.iter().all(|a| a.uri.starts_with("youtube:"));
            let hint = if song_owners.len() > 1 {
                if yt { l.t("Choose channel", "Elegir canal") } else { l.t("Choose artist", "Elegir artista") }
            } else if yt {
                l.t("Open channel", "Abrir canal")
            } else {
                l.t("Open artist", "Abrir artista")
            };
            let mut r = row().w(w).center_y()
                .child(owner_link("exp-artist".into(), song.artist.to_uppercase(), song.title.clone(), song_owners, hint, true));
            if n > 1 {
                r = r.child(text(format!(" · {}/{n}", at + 1)).font(mono(11.0, 500.0)).color(paper().alpha(0.6)).truncate().shrink().min_w(0.0));
            }
            r
        } else {
            let mut sub = song.artist.to_uppercase();
            if n > 1 {
                sub = format!("{sub} · {}/{n}", at + 1);
            }
            text(sub).font(mono(11.0, 500.0)).color(paper().alpha(0.6)).truncate().w(w)
        };
        col().w(w).gap(2.0).child(title).child(sub_el)
    };
    let secs = song.secs as f64;
    let del_w = delete_w(s, &song.path, true);
    let delete = delete_control(s, "exp-delete", &song.path, true, true);
    let bar = if tight(size) {
        // Two lines: what plays and the buttons, then play and the waveform.
        let w = size[0] - 24.0;
        let names_w = (w - 40.0 - 30.0 * 3.0 - 8.0 * 5.0 - del_w).max(40.0);
        col().w_full().px(12.0).py(10.0).gap(8.0)
            .child(row().w_full().gap(8.0).center_y()
                .child(drags(pic(s, "exp-cover".into(), &song.image, &song.title, 40.0, false, at), &song.path))
                .child(names(names_w)).child(delete).child(prev).child(next).child(close))
            .child(player(s, &song.path, secs, w + C_PAD * 2.0))
    } else {
        let pad = ex_pad(size);
        let names_w = (size[0] * 0.2).clamp(150.0, 260.0);
        let live = if on { 64.0 + 14.0 } else { 0.0 };
        let player_w = (size[0] - pad * 2.0 - 52.0 - names_w - 60.0 - live - 70.0 - del_w - 30.0 - 14.0 * 7.0).max(120.0);
        let mut r = row().w_full().px(pad).py(10.0).gap(14.0).center_y()
            .child(drags(pic(s, "exp-cover".into(), &song.image, &song.title, 52.0, false, at), &song.path))
            .child(names(names_w))
            .child(row().child(prev).child(next))
            .child(row().grow(1.0).min_w(0.0).child(player(s, &song.path, secs, player_w + C_PAD * 2.0)));
        if on {
            r = r.child(live_line(&s.media.levels(), 64.0, 26.0, yellow()));
        }
        r.child(file).child(delete).child(close)
    };
    bar.key("ex-player").fill(ink()).transition(Transition::offset(0.0, 24.0).combined(Transition::opacity()))
}
