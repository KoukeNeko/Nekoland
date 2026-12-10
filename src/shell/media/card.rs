use std::{
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use cairo::{Context, ImageSurface};
use smithay::utils::{Logical, Point, Rectangle, Size};

use crate::{
    lyrics::{Alignment, Candidate, Kind},
    system::Player,
    text::{self, Picture},
};

use super::painter::{clock, Painter};
use super::*;

/// The card's measures.
pub(super) const CARD_WIDTH: i32 = 380;
pub(super) const PAD: f64 = 20.0;
pub(super) const HEADER: f64 = 48.0;
pub(super) const HINT: f64 = 20.0;
pub(super) const LYRICS_HEIGHT: f64 = 330.0;
/// Where the line sung is held in the lyrics, from their top.
pub(super) const HELD_AT: f64 = 0.3;
pub(super) const UNALIGNED_AT: f64 = 0.4;
pub(super) const LINE_GAP: f64 = 14.0;
pub(super) const FADE_EDGE: f64 = 36.0;
pub(super) const BAR: f64 = 4.0;
/// A wheel turn moves the lyrics this far, and they go back to the line sung after this.
pub(super) const WHEEL_STEP: f64 = 48.0;
pub(super) const FREE_FOR: Duration = Duration::from_millis(2500);
/// The lines after the one moving off follow it this much later each, as far as `LAG_LINES`.
pub(super) const LAG: f64 = 0.06;
pub(super) const LAG_LINES: usize = 6;
/// The next line lights up this long before it is sung.
pub(super) const HANDOFF: f64 = 0.4;
pub(super) const CLOSE_TIME: f64 = 0.24;
/// How often the cover's glows are drawn again as they drift: this many times for each
/// radian of their way round, which they go at about half of each second.
pub(super) const DRIFT_STEPS: f64 = 16.0;
/// The glows are drawn this many times smaller than the card and scaled up.
pub(super) const GLOW_SHRINK: f64 = 3.0;
pub(super) const REDUCED_TIME: f64 = 0.15;
pub const CARD_RADIUS: i32 = crate::radius::WINDOW;

/// Where what is on the card is, from its top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Places {
    pub(super) height: f64,
    pub(super) hint: Option<f64>,
    pub(super) lyrics: Option<f64>,
    pub(super) source: Option<f64>,
    pub(super) bar: f64,
}

pub(super) fn places(mode: Option<Mode>) -> Places {
    let mut y = PAD + HEADER + 12.0;
    let hint = matches!(mode, Some(Mode::Unaligned | Mode::Aligned)).then(|| {
        let at = y;
        y += HINT + 4.0;
        at
    });
    let lyrics = mode.map(|_| {
        let at = y;
        y += LYRICS_HEIGHT + 10.0;
        at
    });
    let source = mode.map(|mode| {
        let at = y;
        y += if matches!(mode, Mode::Unaligned | Mode::Aligned) {
            36.0
        } else {
            20.0
        };
        at
    });
    let bar = y + 6.0;
    Places {
        height: bar + 34.0 + PAD - 6.0,
        hint,
        lyrics,
        source,
        bar,
    }
}

/// What a press on the card is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CardPart {
    Row(usize),
    Bar(f64),
    Realign,
    Cancel,
    /// The line naming where the lyrics are from, which opens their menu.
    Source,
    Menu(MenuAction),
    /// The card away from the open menu, which only closes it.
    Away,
}

/// What an entry of the lyrics' menu does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuAction {
    Choose(usize),
    Plain,
    Align,
    ResetAlignment,
    Earlier,
    Later,
}

/// One entry of the lyrics' menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: String,
    pub detail: String,
    pub checked: bool,
    pub enabled: bool,
    pub action: MenuAction,
    /// Whether a rule goes over it, starting another group.
    pub apart: bool,
}

/// The lyrics' menu: what this recording is judged to be and on what, then every version
/// found, plain text, aligning by hand and, for lyrics of this recording, moving them in time.
pub fn menu(lyrics: &Lyrics, player: &Player) -> (Option<String>, Vec<Entry>) {
    let why = lyrics.kind(player).map(|(kind, by)| {
        let kind = match kind {
            Kind::Live => " LIVE 版",
            Kind::Album => "專輯版",
        };
        format!("這首是{kind}（依{by}）")
    });
    let mode = lyrics.mode();
    let entry = |label: String, detail: String, checked, enabled, action, apart| Entry {
        label,
        detail,
        checked,
        enabled,
        action,
        apart,
    };
    let mut entries = version_entries(lyrics, mode);
    entries.push(entry(
        "純文字".into(),
        String::new(),
        lyrics.plain,
        true,
        MenuAction::Plain,
        false,
    ));
    let timed = !lyrics.candidate().synced.is_empty();
    let anchored = lyrics
        .alignment
        .is_some_and(|alignment| !alignment.anchors.is_empty());
    entries.push(entry(
        "手動對齊".into(),
        String::new(),
        mode == Mode::Aligned,
        timed && !lyrics.matched,
        MenuAction::Align,
        true,
    ));
    entries.push(entry(
        "重設對齊".into(),
        String::new(),
        false,
        anchored,
        MenuAction::ResetAlignment,
        false,
    ));
    if mode == Mode::Synced {
        entries.push(entry(
            "歌詞提早 0.5 秒".into(),
            String::new(),
            false,
            true,
            MenuAction::Earlier,
            true,
        ));
        entries.push(entry(
            "歌詞延後 0.5 秒".into(),
            String::new(),
            false,
            true,
            MenuAction::Later,
            false,
        ));
    }
    (why, entries)
}

/// The menu's entry for each version of the lyrics found, the one shown checked.
pub(super) fn version_entries(lyrics: &Lyrics, mode: Mode) -> Vec<Entry> {
    // Each source's takes together, in the order the sources are in, its best first: as long
    // as the recording, timed by word where it can be, and nearest in length.
    let mut shown: Vec<usize> = (0..lyrics.found.len()).collect();
    let source_at = |index: usize| {
        let source = &lyrics.found[index].source;
        lyrics.found.iter().position(|c| &c.source == source)
    };
    shown.sort_by_key(|&index| {
        let c = &lyrics.found[index];
        (
            source_at(index),
            !c.matches(lyrics.length),
            c.synced.is_empty(),
            !c.has_words(),
            ((c.duration - lyrics.length).abs() * 10.0) as i64,
        )
    });
    shown
        .into_iter()
        .map(|index| (index, &lyrics.found[index]))
        .map(|(index, candidate)| {
            let off = candidate.duration - lyrics.length;
            let fit = if candidate.matches(lyrics.length) {
                "相符".to_string()
            } else {
                format!("差 {}", clock(off.abs()))
            };
            let text = if candidate.synced.is_empty() {
                " · 純文字"
            } else {
                ""
            };
            let words = if candidate.has_words() { " · 逐字" } else { "" };
            Entry {
                label: format!("{} · {}{words}{text}", version(candidate), candidate.source),
                detail: format!("{} · {fit}", clock(candidate.duration)),
                checked: index == lyrics.chosen && !lyrics.plain && mode != Mode::Aligned,
                enabled: true,
                action: MenuAction::Choose(index),
                apart: false,
            }
        })
        .collect()
}

/// The most versions of the lyrics the menu shows at once; there are scrolled to.
pub(super) const MENU_VIEW_ROWS: usize = 6;
pub(super) const MENU_ROW: f64 = 28.0;
pub(super) const MENU_WHY: f64 = 28.0;
pub(super) const MENU_PAD: f64 = 6.0;

/// The lyrics card, grown out of the tile's cover.
pub struct Card {
    song: String,
    opened: Instant,
    pub closing: Option<Instant>,
    open: (f64, f64),
    pub rect: Rectangle<i32, Logical>,
    /// Where the tile's cover is, which the card grows out of and goes back into.
    pub from: Point<i32, Logical>,
    pub aligning: bool,
    pub hover_bar: bool,
    pub scrub: Option<f64>,
    pub picture: Option<Picture>,
    /// The entry of the open menu the keyboard is on, and where its entries were drawn.
    pub menu: Option<usize>,
    /// The line the keyboard is on, and the line sung now or, unaligned, the one guessed.
    pub focus: Option<usize>,
    pub active: Option<usize>,
    /// Where the drawing, on its thread, put things, as of its last picture.
    menu_drawn: Option<((f64, f64, f64, f64), Vec<(f64, Entry)>)>,
    tops: Vec<f64>,
    heights: Vec<f64>,
    scrolled: f64,
    jobs: mpsc::Sender<Job>,
    results: Receiver<Output>,
    /// Whether a picture is being drawn, which is waited for before another is asked.
    asked: bool,
    /// What the drawing has been told of the cover and the lyrics, which are told only when
    /// they change.
    sent_cover: Option<String>,
    sent_lyrics: Option<(String, u64)>,
    /// What the user did since, for the drawing to apply.
    events: Vec<Event>,
}

impl Card {
    pub fn new(song: String, rect: Rectangle<i32, Logical>, from: Point<i32, Logical>) -> Self {
        let opened = Instant::now();
        let (jobs, asked) = mpsc::channel::<Job>();
        let (sent, results) = mpsc::channel();
        let named = song.clone();
        // It ends with the card, whose senders it is waiting on. What it draws with stays on it.
        let started = std::thread::Builder::new()
            .name("nekoland-card".into())
            .spawn(move || {
                let mut painter = Painter::new(named, opened);
                while let Ok(job) = asked.recv() {
                    if sent.send(painter.paint(job)).is_err() {
                        break;
                    }
                    text::redraw_soon();
                }
            });
        if let Err(err) = started {
            tracing::warn!("card: {err}");
        }
        Self {
            song,
            opened,
            closing: None,
            open: (0.0, 0.0),
            rect,
            from,
            aligning: false,
            hover_bar: false,
            scrub: None,
            picture: None,
            menu: None,
            focus: None,
            active: None,
            menu_drawn: None,
            tops: Vec::new(),
            heights: Vec::new(),
            scrolled: 0.0,
            jobs,
            results,
            asked: false,
            sent_cover: None,
            sent_lyrics: None,
            events: Vec::new(),
        }
    }

    pub fn size(mode: Option<Mode>) -> Size<i32, Logical> {
        Size::from((CARD_WIDTH, places(mode).height.round() as i32))
    }

    /// How far open the card is, 0 to 1, and whether it is gone.
    pub fn openness(&self, animations: bool) -> (f64, bool) {
        if let Some(closed) = self.closing {
            let time = if animations { CLOSE_TIME } else { REDUCED_TIME };
            let t = closed.elapsed().as_secs_f64() / time;
            return (1.0 - ease_in(t), t >= 1.0);
        }
        if !animations {
            return (
                (self.opened.elapsed().as_secs_f64() / REDUCED_TIME).min(1.0),
                false,
            );
        }
        (self.open.0, false)
    }

    /// Where it is drawn now, how large and how solid: while opening and closing it grows out
    /// of the cover and goes back into it.
    pub fn shown(&self, animations: bool) -> (Rectangle<i32, Logical>, f64, f32) {
        let (open, _) = self.openness(animations);
        if !animations {
            return (self.rect, 1.0, open as f32);
        }
        let center = self.rect.loc.to_f64() + self.rect.size.to_f64().downscale(2.0).to_point();
        let way = (self.from.to_f64() - center).upscale(1.0 - open);
        let rect = Rectangle::new(self.rect.loc + way.to_i32_round(), self.rect.size);
        (rect, 0.12 + 0.88 * open, (open * 3.0).min(1.0) as f32)
    }

    /// The entries of the open menu, as last drawn.
    pub fn menu_entries(&self) -> Vec<Entry> {
        self.menu_drawn
            .as_ref()
            .map(|(_, placed)| placed.iter().map(|(_, entry)| entry.clone()).collect())
            .unwrap_or_default()
    }

    /// Where the rows are, from the top of the lyrics, as last measured.
    pub fn row_count(&self) -> usize {
        self.tops.len()
    }

    /// Scrolls so that row `row` shows, as the keyboard moves onto it.
    pub fn show_row(&mut self, row: usize) {
        self.events.push(Event::ShowRow(row));
    }

    pub fn song(&self) -> &str {
        &self.song
    }

    /// How far along the bar a position is, 0 to 1.
    pub fn through_at(&self, pos: Point<f64, Logical>) -> f64 {
        let x = pos.x - f64::from(self.rect.loc.x) - PAD;
        (x / (f64::from(CARD_WIDTH) - 2.0 * PAD)).clamp(0.0, 1.0)
    }

    pub fn wheel(&mut self, amount: f64) {
        self.events.push(if self.menu.is_some() {
            Event::MenuWheel(amount)
        } else {
            Event::Wheel(amount)
        });
    }

    /// The row a point on the output is on, or the control.
    pub fn part_at(&self, pos: Point<f64, Logical>, playing: &NowPlaying) -> Option<CardPart> {
        let local = pos - self.rect.loc.to_f64();
        if let (Some(_), Some(((x, y, w, h), entries))) = (self.menu, &self.menu_drawn) {
            if !(*x..x + w).contains(&local.x) || !(*y..y + h).contains(&local.y) {
                return Some(CardPart::Away);
            }
            return entries
                .iter()
                .find(|(top, entry)| entry.enabled && (*top..top + MENU_ROW).contains(&local.y))
                .map(|(_, entry)| CardPart::Menu(entry.action));
        }
        let lyrics = playing.lyrics();
        let mode = lyrics.as_ref().map(Lyrics::mode);
        let places = places(mode);
        let width = f64::from(CARD_WIDTH);
        if (places.bar - 8.0..places.bar + BAR + 8.0).contains(&local.y)
            && (PAD..width - PAD).contains(&local.x)
        {
            return Some(CardPart::Bar(
                ((local.x - PAD) / (width - 2.0 * PAD)).clamp(0.0, 1.0),
            ));
        }
        if let Some(hint) = places.hint {
            if self.aligning && (hint..hint + HINT).contains(&local.y) && local.x > width - PAD - 60.0 {
                return Some(CardPart::Cancel);
            }
        }
        if let Some(source) = places
            .source
            .filter(|source| (*source..source + 20.0).contains(&local.y))
        {
            let _ = source;
            if mode == Some(Mode::Aligned) && !self.aligning && local.x > width - PAD - 80.0 {
                return Some(CardPart::Realign);
            }
            if local.x < width - PAD - 84.0 {
                return Some(CardPart::Source);
            }
        }
        let top = places.lyrics?;
        if !(top..top + LYRICS_HEIGHT).contains(&local.y) {
            return None;
        }
        let (tops, heights) = (&self.tops, &self.heights);
        let y = local.y - top + self.scrolled;
        (0..tops.len())
            .find(|&row| (tops[row] - LINE_GAP / 2.0..tops[row] + heights[row] + LINE_GAP / 2.0).contains(&y))
            .map(CardPart::Row)
    }

    /// Moves the card on by `dt` and has it drawn again where anything it shows changed.
    pub fn refresh(&mut self, playing: &mut NowPlaying, now: Instant, dt: f64, dark: bool, animations: bool) {
        let (rate, ratio) = spring(260.0, 24.0);
        if self.closing.is_none() {
            crate::motion::swing(&mut self.open.0, &mut self.open.1, 1.0, rate, ratio, dt);
            if (self.open.0 - 1.0).abs() < 0.001 && self.open.1.abs() < 0.01 {
                self.open = (1.0, 0.0);
            }
        }
        // What was drawn since, which is as of the frame it was asked for.
        while let Ok(output) = self.results.try_recv() {
            self.asked = false;
            if output.picture.is_some() {
                self.picture = output.picture;
            }
            self.tops = output.tops;
            self.heights = output.heights;
            self.scrolled = output.scrolled;
            self.menu_drawn = output.menu_drawn;
            self.active = output.active;
            self.focus = self.focus.filter(|&focus| focus < self.tops.len());
        }
        if self.asked {
            return;
        }
        let Some(player) = playing.player.clone() else {
            return;
        };
        let position = self
            .scrub
            .and_then(|scrub| Some(scrub * player.length?))
            .or_else(|| playing.position(now))
            .unwrap_or(0.0);
        let cover = playing.cover(64 * text::picture_scale()).cloned();
        let cover_id = cover.as_ref().and_then(|_| player.art.clone());
        let cover = if cover_id != self.sent_cover {
            let data = cover.and_then(|(surface, colors)| CoverData::of(&surface, colors));
            self.sent_cover = if data.is_none() { None } else { cover_id };
            Change::Set(data)
        } else {
            Change::Unchanged
        };
        let lyrics_key = (song_key(&player), playing.revision);
        let lyrics = if self.sent_lyrics.as_ref() != Some(&lyrics_key) {
            self.sent_lyrics = Some(lyrics_key);
            Change::Set(playing.lyrics().as_ref().map(LyricsData::of))
        } else {
            Change::Unchanged
        };
        let job = Job {
            now,
            dt,
            dark,
            animations,
            height: self.rect.size.h,
            jumps: playing.jumps,
            player,
            position,
            aligning: self.aligning,
            scrub: self.scrub,
            hover_bar: self.hover_bar,
            focus: self.focus,
            menu: self.menu,
            events: std::mem::take(&mut self.events),
            cover,
            lyrics,
        };
        if self.jobs.send(job).is_ok() {
            self.asked = true;
        }
    }
}

/// What the card shows is drawn on a thread of its own: its text is set out and painted over
/// a surface the size of the card, which takes longer than a frame of the compositor's thread
/// can spare. The thread keeps what the drawing moves with, and the card asks it for a picture
/// and what the card needs to know of it.
pub(super) struct Job {
    pub(super) now: Instant,
    pub(super) dt: f64,
    pub(super) dark: bool,
    pub(super) animations: bool,
    pub(super) height: i32,
    pub(super) player: Player,
    pub(super) position: f64,
    pub(super) jumps: u32,
    pub(super) aligning: bool,
    pub(super) scrub: Option<f64>,
    pub(super) hover_bar: bool,
    pub(super) focus: Option<usize>,
    pub(super) menu: Option<usize>,
    pub(super) events: Vec<Event>,
    /// `Set` when the cover changed, with `None` for no cover.
    pub(super) cover: Change<CoverData>,
    /// `Set` when the lyrics changed, with `None` for none.
    pub(super) lyrics: Change<LyricsData>,
}

pub(super) enum Change<T> {
    Unchanged,
    Set(Option<T>),
}

impl<T> Change<T> {
    pub(super) fn take(&mut self) -> Self {
        std::mem::replace(self, Self::Unchanged)
    }
}

/// What the user did to the lyrics, which the drawing's own measures decide the effect of.
pub(super) enum Event {
    Wheel(f64),
    MenuWheel(f64),
    ShowRow(usize),
}

/// A cover's pixels, which a surface cannot carry to another thread.
pub(super) struct CoverData {
    pub(super) pixels: Vec<u8>,
    pub(super) size: (i32, i32),
    pub(super) stride: i32,
    pub(super) scale: (f64, f64),
    pub(super) colors: [Rgb; 3],
}

impl CoverData {
    pub(super) fn of(surface: &ImageSurface, colors: [Rgb; 3]) -> Option<Self> {
        // Its pixels can be had of a surface only when nothing else holds it, which the
        // cover's is, so they are drawn onto one of their own.
        let size = (surface.width(), surface.height());
        let scale = surface.device_scale();
        let mut copy = ImageSurface::create(cairo::Format::ARgb32, size.0, size.1).ok()?;
        copy.set_device_scale(scale.0, scale.1);
        let cr = Context::new(&copy).ok()?;
        cr.set_source_surface(surface, 0.0, 0.0).ok()?;
        cr.paint().ok()?;
        drop(cr);
        copy.flush();
        let stride = copy.stride();
        let pixels = copy.data().ok()?.to_vec();
        Some(Self {
            pixels,
            size,
            stride,
            scale,
            colors,
        })
    }

    pub(super) fn surface(self) -> Option<(ImageSurface, [Rgb; 3])> {
        let surface = ImageSurface::create_for_data(
            self.pixels,
            cairo::Format::ARgb32,
            self.size.0,
            self.size.1,
            self.stride,
        )
        .ok()?;
        surface.set_device_scale(self.scale.0, self.scale.1);
        Some((surface, self.colors))
    }
}

/// `Lyrics`, owned.
pub(super) struct LyricsData {
    pub(super) found: Vec<Candidate>,
    pub(super) chosen: usize,
    pub(super) matched: bool,
    pub(super) alignment: Option<Alignment>,
    pub(super) length: f64,
    pub(super) plain: bool,
    pub(super) release_live: Option<bool>,
}

impl LyricsData {
    pub(super) fn of(lyrics: &Lyrics) -> Self {
        Self {
            found: lyrics.found.to_vec(),
            chosen: lyrics.chosen,
            matched: lyrics.matched,
            alignment: lyrics.alignment.cloned(),
            length: lyrics.length,
            plain: lyrics.plain,
            release_live: lyrics.release_live,
        }
    }

    pub(super) fn view(&self) -> Lyrics<'_> {
        Lyrics {
            found: &self.found,
            chosen: self.chosen,
            matched: self.matched,
            alignment: self.alignment.as_ref(),
            length: self.length,
            plain: self.plain,
            release_live: self.release_live,
        }
    }
}

/// What the drawing tells the card: the picture when it changed, and where things are.
pub(super) struct Output {
    pub(super) picture: Option<Picture>,
    pub(super) tops: Vec<f64>,
    pub(super) heights: Vec<f64>,
    /// How far the lyrics are scrolled, by the line sung and by the user together.
    pub(super) scrolled: f64,
    pub(super) menu_drawn: Option<((f64, f64, f64, f64), Vec<(f64, Entry)>)>,
    pub(super) active: Option<usize>,
}

