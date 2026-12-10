use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use cairo::{Context, ImageSurface};

use crate::{
    lyrics::{self, Row},
    text::{self, Picture},
};

use super::card::{
    places, Change, CoverData, Entry, Event, Job, LyricsData, MenuAction, Output, Places, BAR,
    CARD_WIDTH, DRIFT_STEPS, FADE_EDGE, FREE_FOR, GLOW_SHRINK, HANDOFF, HEADER, HELD_AT, LAG,
    LAG_LINES, LINE_GAP, LYRICS_HEIGHT, MENU_PAD, MENU_ROW, MENU_VIEW_ROWS, MENU_WHY, PAD,
    UNALIGNED_AT, WHEEL_STEP,
};
use super::tile::{face, layout_line, show_cut};
use super::*;

/// The drawing's side of the card, on its thread.
pub(super) struct Painter {
    song: String,
    opened: Instant,
    scroll: f64,
    speed: f64,
    trail: VecDeque<(Instant, f64)>,
    free: f64,
    free_at: Option<Instant>,
    emphasis: Vec<f64>,
    metrics: Option<(String, Vec<f64>, Vec<f64>)>,
    /// Each row's text laid out, kept with the measures: setting a line out costs more than
    /// painting it.
    layouts: Vec<Option<pango::Layout>>,
    jumps: u32,
    drawn: Vec<i64>,
    /// How far the menu's versions are scrolled, and the entry the keyboard was on when it was
    /// drawn last, which it is scrolled to when it changes.
    menu_scroll: f64,
    menu_was_on: Option<usize>,
    menu_drawn: Option<((f64, f64, f64, f64), Vec<(f64, Entry)>)>,
    active: Option<usize>,
    cover: Option<(ImageSurface, [Rgb; 3])>,
    lyrics: Option<LyricsData>,
}

impl Painter {
    pub(super) fn new(song: String, opened: Instant) -> Self {
        Self {
            song,
            opened,
            scroll: f64::NAN,
            speed: 0.0,
            trail: VecDeque::new(),
            free: 0.0,
            free_at: None,
            emphasis: Vec::new(),
            metrics: None,
            layouts: Vec::new(),
            jumps: 0,
            drawn: Vec::new(),
            menu_scroll: 0.0,
            menu_was_on: None,
            menu_drawn: None,
            active: None,
            cover: None,
            lyrics: None,
        }
    }

    fn output(&self, picture: Option<Picture>) -> Output {
        let (tops, heights) = self
            .metrics
            .as_ref()
            .map(|(_, tops, heights)| (tops.clone(), heights.clone()))
            .unwrap_or_default();
        Output {
            picture,
            tops,
            heights,
            scrolled: self.scroll + self.free,
            menu_drawn: self.menu_drawn.clone(),
            active: self.active,
        }
    }

    /// Draws what `job` asks, as the card is drawn again where anything it shows changed.
    pub(super) fn paint(&mut self, mut job: Job) -> Output {
        if let Change::Set(cover) = job.cover.take() {
            self.cover = cover.and_then(CoverData::surface);
        }
        if let Change::Set(lyrics) = job.lyrics.take() {
            self.lyrics = lyrics;
        }
        for event in &job.events {
            match *event {
                Event::Wheel(amount) => {
                    self.free += amount.signum() * WHEEL_STEP;
                    self.free_at = Some(job.now);
                }
                Event::MenuWheel(amount) => self.menu_scroll += amount.signum() * MENU_ROW,
                Event::ShowRow(row) => {
                    let Some((_, tops, heights)) = &self.metrics else {
                        continue;
                    };
                    let (Some(top), Some(height)) = (tops.get(row), heights.get(row)) else {
                        continue;
                    };
                    let shown = self.scroll + self.free;
                    if *top < shown + FADE_EDGE || top + height > shown + LYRICS_HEIGHT - FADE_EDGE {
                        self.free = top - LYRICS_HEIGHT * UNALIGNED_AT - self.scroll;
                    }
                    self.free_at = Some(job.now);
                }
            }
        }
        // They are lent to the drawing, which also changes the rest of what is kept.
        let lyrics = self.lyrics.take();
        let cover = self.cover.take();
        let output = self.draw(&job, lyrics.as_ref().map(LyricsData::view).as_ref(), cover.as_ref());
        self.lyrics = lyrics;
        self.cover = cover;
        output
    }

    fn draw(
        &mut self,
        job: &Job,
        lyrics: Option<&Lyrics<'_>>,
        cover: Option<&(ImageSurface, [Rgb; 3])>,
    ) -> Output {
        let (now, dark, animations) = (job.now, job.dark, job.animations);
        let player = &job.player;
        let waits = text::icon_waits();
        let Ok(surface) = text::canvas(CARD_WIDTH, job.height) else {
            return self.output(None);
        };
        let mode = lyrics.map(Lyrics::mode);
        let places = places(mode);
        let width = f64::from(CARD_WIDTH);
        let room = width - 2.0 * PAD;
        let Ok(cr) = Context::new(&surface) else {
            return self.output(None);
        };
        // The glass under it is rounded; the cover's colours over it are too.
        text::rounded_rectangle(&cr, 0.0, 0.0, width, places.height, f64::from(CARD_RADIUS));
        cr.clip();
        let ink = crate::dock::ink(dark);
        let ink_3 = crate::menubar::colors(dark).ink_3;
        let mut key: Vec<i64> = vec![
            dark as i64,
            player.playing as i64,
            mode.map_or(-1, |mode| mode as i64),
        ];

        // The cover's colours on the glass, two of them drifting about inside the card.
        let colors = cover.as_ref().map(|(_, colors)| *colors);
        let drift = now.duration_since(self.opened).as_secs_f64() / 11.0 * std::f64::consts::TAU;
        if let Some(colors) = colors {
            key.push((drift * DRIFT_STEPS) as i64);
            draw_glows(&cr, colors, (width, places.height), dark, drift);
        }
        // What it shows comes in after the card, a part at a time.
        let entered = now.duration_since(self.opened).as_secs_f64();
        if animations && entered < 0.5 {
            key.push((entered * 60.0) as i64);
        }
        let entering = |part: f64| {
            if !animations {
                return (0.0, 1.0);
            }
            let t = ((entered - 0.06 - part * 0.04) / 0.22).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            (8.0 * (1.0 - eased), eased)
        };
        let begin = |part: f64| {
            cr.push_group();
            cr.translate(0.0, entering(part).0);
        };
        let end = |part: f64| {
            if let Ok(drawn) = cr.pop_group() {
                let _ = cr.set_source(&drawn);
                let _ = cr.paint_with_alpha(entering(part).1);
            }
        };

        // What plays, and whether it is a live take.
        begin(0.0);
        draw_header(&cr, player, lyrics, cover, (ink, ink_3), width);
        end(0.0);
        begin(1.0);
        if let (Some(lyrics), Some(top)) = (lyrics, places.lyrics) {
            self.draw_lyrics(&cr, job, lyrics, (top, room, ink), &mut key);
            draw_lyrics_source(&cr, job, lyrics, places, (width, room), (ink, ink_3));
        }

        end(1.0);
        begin(2.0);
        draw_progress(&cr, job, places, (width, room), (ink, ink_3), &mut key);
        end(2.0);

        self.draw_menu(&cr, job, lyrics, (places, room), (ink, ink_3), &mut key);
        drop(cr);
        let waited = text::icon_waits() != waits;
        let mut picture = None;
        if key != self.drawn {
            picture = text::picture(surface);
            // What was drawn while an icon was still being read is drawn again.
            self.drawn = if waited { Vec::new() } else { key };
        }
        self.output(picture)
    }

    /// Draws the lyrics in their room at `top`, scrolled to the line sung, each line as near
    /// it as it is; what they show goes into `key`.
    fn draw_lyrics(
        &mut self,
        cr: &Context,
        job: &Job,
        lyrics: &Lyrics,
        (top, room, ink): (f64, f64, Rgb),
        key: &mut Vec<i64>,
    ) {
        let (now, dt, dark, animations) = (job.now, job.dt, job.dark, job.animations);
        let mode = lyrics.mode();
        let rows = lyrics.rows();
        let (font, color) = match mode {
            Mode::Synced | Mode::Aligned => (face(pango::Weight::Bold, 26.0), ink),
            Mode::Unaligned | Mode::Plain => {
                (face(pango::Weight::Medium, 22.0), crate::dock::ink_2(dark))
            }
        };
        self.measure_rows(cr, lyrics, &rows, &font, room);
        let (_, tops, heights) = self.metrics.clone().unwrap_or_default();
        let at = lyrics.lyric_time(job.position);
        let active = at.and_then(|at| lyrics::row_at(&rows, at));
        self.active = match mode {
            Mode::Synced | Mode::Aligned => active,
            Mode::Unaligned => rows.iter().rposition(|row| row.start <= lyrics.guess(job.position)),
            Mode::Plain => None,
        };
        let focus = job.focus.filter(|&focus| focus < rows.len());
        key.push(focus.map_or(-1, |focus| focus as i64));
        self.scroll_lyrics(job, lyrics, &rows, &tops, active);
        let still = matches!(mode, Mode::Unaligned | Mode::Plain);
        let free_shown = self.free != 0.0;
        key.extend([
            (self.scroll * 2.0) as i64,
            (self.free * 2.0) as i64,
            job.aligning as i64,
        ]);

        let _ = cr.save();
        cr.rectangle(0.0, top, f64::from(CARD_WIDTH), LYRICS_HEIGHT);
        cr.clip();
        cr.push_group();
        let dt_emphasis = 1.0 - (-dt / 0.12).exp();
        for (index, row) in rows.iter().enumerate() {
            let distance = active.map_or(index + 1, |active| index.abs_diff(active));
            let y = top + tops[index] - self.lagged_scroll(now, index, active, still);
            let shown = (job.player.playing, free_shown);
            let goal = emphasis_goal(mode, (index, row, distance), (active, at), shown);
            let emphasis = self.emphasis.get_mut(index).map_or(goal, |e| {
                *e += (goal - *e) * if animations { dt_emphasis } else { 1.0 };
                *e
            });
            if y + heights[index] < top - 40.0 || y > top + LYRICS_HEIGHT + 40.0 {
                continue;
            }
            key.push((emphasis * 100.0) as i64);
            let scale = if matches!(mode, Mode::Synced | Mode::Aligned) {
                0.93 + 0.07 * ((emphasis - 0.26) / (0.48 - 0.26)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if focus == Some(index) {
                cr.set_source_rgb(ink.0, ink.1, ink.2);
                cr.set_line_width(2.0);
                text::rounded_rectangle(cr, PAD - 8.0, y - 5.0, room + 16.0, heights[index] + 10.0, f64::from(crate::radius::INNER));
                let _ = cr.stroke();
            }
            let _ = cr.save();
            cr.translate(PAD, y);
            cr.scale(scale, scale);
            // In the dark, lines from the second away are blurred a step further each, as far
            // as three. Not while turned by the wheel.
            let steps = if dark && !still && !free_shown {
                distance.saturating_sub(1).min(3)
            } else {
                0
            };
            let breath = 1.0 + 0.06 * (now.duration_since(self.opened).as_secs_f64() * 2.4).sin();
            let look = (emphasis, steps, breath);
            self.draw_row(cr, lyrics, (index, row, at, active), (&font, color, room), look, key);
            let _ = cr.restore();
        }
        let _ = cr.pop_group_to_source();
        // The lyrics fade out at the top and the bottom.
        let fade = cairo::LinearGradient::new(0.0, top, 0.0, top + LYRICS_HEIGHT);
        let edge = FADE_EDGE / LYRICS_HEIGHT;
        fade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        fade.add_color_stop_rgba(edge, 0.0, 0.0, 0.0, 1.0);
        fade.add_color_stop_rgba(1.0 - edge, 0.0, 0.0, 0.0, 1.0);
        fade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
        let _ = cr.mask(&fade);
        let _ = cr.restore();
    }

    /// Lays out each row and measures its top and height, again only when the song or how it
    /// is shown changed.
    fn measure_rows(
        &mut self,
        cr: &Context,
        lyrics: &Lyrics,
        rows: &[Row],
        font: &pango::FontDescription,
        room: f64,
    ) {
        // Each row's top and height, kept for the song and how it is shown.
        let measured = format!("{}\n{:?}\n{}", self.song, lyrics.mode(), lyrics.chosen);
        if self.metrics.as_ref().map(|(was, ..)| was) != Some(&measured) {
            let mut tops = Vec::with_capacity(rows.len());
            let mut heights = Vec::with_capacity(rows.len());
            self.layouts.clear();
            let mut y = 0.0;
            for row in rows {
                let height = match lyrics.text(row) {
                    Some(line) => {
                        let layout = layout_line(cr, line, font);
                        layout.set_width((room * f64::from(pango::SCALE)) as i32);
                        layout.set_wrap(pango::WrapMode::WordChar);
                        let height = f64::from(layout.pixel_size().1);
                        self.layouts.push(Some(layout));
                        height
                    }
                    None => {
                        self.layouts.push(None);
                        26.0
                    }
                };
                tops.push(y);
                heights.push(height);
                y += height + LINE_GAP;
            }
            self.metrics = Some((measured, tops, heights));
            self.emphasis = vec![0.26; rows.len()];
            self.scroll = f64::NAN;
        }
    }

    /// Moves the lyrics on toward the line sung, or the one guessed, a spring's step at a
    /// time, and keeps where they were for the rows that follow later.
    fn scroll_lyrics(
        &mut self,
        job: &Job,
        lyrics: &Lyrics,
        rows: &[Row],
        tops: &[f64],
        active: Option<usize>,
    ) {
        let (now, dt, animations) = (job.now, job.dt, job.animations);
        let (position, jumps) = (job.position, job.jumps);
        let mode = lyrics.mode();
        let goal = match (mode, active) {
            (Mode::Synced | Mode::Aligned, _) => {
                tops.get(active.unwrap_or(0)).copied().unwrap_or(0.0) - LYRICS_HEIGHT * HELD_AT
            }
            (Mode::Unaligned, _) => {
                let guess = lyrics.guess(position);
                let row = rows.iter().rposition(|row| row.start <= guess).unwrap_or(0);
                tops.get(row).copied().unwrap_or(0.0) - LYRICS_HEIGHT * UNALIGNED_AT
            }
            (Mode::Plain, _) => -LINE_GAP,
        };
        let last = tops.last().copied().unwrap_or(0.0);
        let goal = goal.clamp(-LYRICS_HEIGHT * HELD_AT, last.max(0.0));
        // Unaligned lyrics stay where they are, and are scrolled to the guess only when
        // the card opens and playback jumps.
        let still = matches!(mode, Mode::Unaligned | Mode::Plain);
        if self.scroll.is_nan() || !animations {
            self.scroll = goal;
            self.speed = 0.0;
            self.jumps = jumps;
        } else if !still || self.jumps != jumps {
            if still && self.jumps != jumps {
                self.free = 0.0;
            }
            let (rate, ratio) = spring(170.0, 26.0);
            crate::motion::swing(&mut self.scroll, &mut self.speed, goal, rate, ratio, dt);
            if (self.scroll - goal).abs() < 0.3 && self.speed.abs() < 1.0 {
                self.scroll = goal;
                self.speed = 0.0;
                self.jumps = jumps;
            }
        }
        self.trail.push_back((now, self.scroll));
        while self.trail.len() > 2
            && now.duration_since(self.trail[1].0).as_secs_f64() > LAG * LAG_LINES as f64 + 0.05
        {
            self.trail.pop_front();
        }
        // Turned by the wheel, the lyrics go back to the line sung a little later.
        let free = self.free_at.is_some_and(|at| now.duration_since(at) < FREE_FOR);
        if !free && !still && self.free != 0.0 {
            self.scroll += self.free;
            self.free = 0.0;
        }
    }

    /// How far the row at `index` is scrolled: while the lyrics move on, the rows past the line
    /// sung, the way they move, follow it a little later each.
    fn lagged_scroll(&self, now: Instant, index: usize, active: Option<usize>, still: bool) -> f64 {
        let at_lag = |lag: f64| -> f64 {
            let when = now - Duration::from_secs_f64(lag);
            match self.trail.iter().position(|(t, _)| *t >= when) {
                Some(0) | None => self.trail.front().map_or(self.scroll, |(_, s)| *s),
                Some(i) => {
                    let ((t0, s0), (t1, s1)) = (self.trail[i - 1], self.trail[i]);
                    let span = t1.duration_since(t0).as_secs_f64().max(1e-6);
                    s0 + (s1 - s0) * (when.duration_since(t0).as_secs_f64() / span).clamp(0.0, 1.0)
                }
            }
        };
        let follows = !still && self.speed.abs() > 1.0;
        let ahead = self.speed > 0.0;
        let lagging = match active {
            Some(active) if follows && ahead && index > active => (index - active).min(LAG_LINES),
            Some(active) if follows && !ahead && index < active => (active - index).min(LAG_LINES),
            _ => 0,
        };
        (if lagging > 0 {
            at_lag(LAG * lagging as f64)
        } else {
            self.scroll
        }) + self.free
    }

    /// Draws the row at `index` where `cr` is: its line, lit by word where it is sung now or
    /// spread `steps` around itself, or the dots of an interlude, `breath` big.
    fn draw_row(
        &self,
        cr: &Context,
        lyrics: &Lyrics,
        (index, row, at, active): (usize, &Row, Option<f64>, Option<usize>),
        (font, color, room): (&pango::FontDescription, Rgb, f64),
        (emphasis, steps, breath): (f64, usize, f64),
        key: &mut Vec<i64>,
    ) {
        match lyrics.text(row) {
            Some(line) => {
                let layout = match self.layouts.get(index).cloned().flatten() {
                    Some(layout) => {
                        pangocairo::functions::update_layout(cr, &layout);
                        layout
                    }
                    None => {
                        let layout = layout_line(cr, line, font);
                        layout.set_width((room * f64::from(pango::SCALE)) as i32);
                        layout.set_wrap(pango::WrapMode::WordChar);
                        layout
                    }
                };
                let words = (Some(index) == active && lyrics.mode() == Mode::Synced)
                    .then(|| lyrics.candidate().synced[row.line?].words.clone())
                    .flatten();
                match (words, at) {
                    (Some(words), Some(at)) => {
                        key.push((at * 30.0) as i64);
                        draw_lit(cr, &layout, &words, at, color, emphasis);
                    }
                    _ => draw_spread(cr, &layout, color, emphasis, steps),
                }
            }
            None => {
                // An interlude: three dots lit as it goes, breathing, shrinking away
                // at its end for the line after it.
                let progress = at.map_or(0.0, |at| {
                    ((at - row.start) / (row.end - row.start)).clamp(0.0, 1.0)
                });
                key.push((progress * 60.0) as i64);
                let shrink = if progress > 0.94 {
                    1.0 - (progress - 0.94) / 0.06
                } else {
                    1.0
                };
                for dot in 0..3 {
                    let lit = (progress * 3.0 - f64::from(dot)).clamp(0.0, 1.0);
                    cr.set_source_rgba(
                        color.0,
                        color.1,
                        color.2,
                        (0.3 + 0.7 * lit) * emphasis.max(0.48),
                    );
                    cr.arc(
                        6.0 + f64::from(dot) * 18.0,
                        13.0,
                        5.0 * breath * shrink,
                        0.0,
                        std::f64::consts::TAU,
                    );
                    let _ = cr.fill();
                }
            }
        }
    }

    /// The menu of versions, on a solid ground over the lyrics, over where they are from, and
    /// where its entries were drawn, for pointing at them.
    fn draw_menu(
        &mut self,
        cr: &Context,
        job: &Job,
        lyrics: Option<&Lyrics<'_>>,
        (places, room): (Places, f64),
        (ink, ink_3): (Rgb, Rgb),
        key: &mut Vec<i64>,
    ) {
        self.menu_drawn = None;
        if job.menu.is_none() {
            self.menu_scroll = 0.0;
            self.menu_was_on = None;
        }
        if let (Some(focused), Some(lyrics), Some(source)) = (job.menu, lyrics, places.source) {
            let (why, entries) = menu(lyrics, &job.player);
            // The versions are scrolled in a view of a few rows, between the line that says what
            // the recording is and the actions, which stay.
            let versions = entries
                .iter()
                .take_while(|entry| matches!(entry.action, MenuAction::Choose(_)))
                .count();
            let view = versions.min(MENU_VIEW_ROWS) as f64 * MENU_ROW;
            let most = (versions as f64 * MENU_ROW - view).max(0.0);
            // The entry the keyboard moved to, or the one in use as the menu opens, is shown.
            if self.menu_was_on != Some(focused) {
                if focused < versions {
                    let at = focused as f64 * MENU_ROW;
                    if at < self.menu_scroll {
                        self.menu_scroll = at;
                    } else if at + MENU_ROW > self.menu_scroll + view {
                        self.menu_scroll = at + MENU_ROW - view;
                    }
                }
                self.menu_was_on = Some(focused);
            }
            self.menu_scroll = self.menu_scroll.clamp(0.0, most);
            let rules = entries.iter().filter(|entry| entry.apart).count() as f64;
            let height = MENU_PAD * 2.0
                + why.as_ref().map_or(0.0, |_| MENU_WHY)
                + view
                + (entries.len() - versions) as f64 * MENU_ROW
                + rules * 9.0;
            let (x, w) = (PAD - 6.0, room + 12.0);
            let y = (source - 6.0 - height).max(PAD);
            let colors = crate::menubar::colors(job.dark);
            cr.set_source_rgb(colors.sheet.0, colors.sheet.1, colors.sheet.2);
            // Its rows are set 4 in from its sides.
            text::rounded_rectangle(cr, x, y, w, height, f64::from(crate::radius::around(crate::radius::INNER, 4)));
            let _ = cr.fill_preserve();
            let edge = colors.edge;
            cr.set_source_rgba(edge.0, edge.1, edge.2, edge.3);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
            let mut top = y + MENU_PAD;
            if let Some(why) = &why {
                cr.set_source_rgb(ink_3.0, ink_3.1, ink_3.2);
                show_cut(
                    cr,
                    why,
                    &face(pango::Weight::Normal, 12.0),
                    x + 12.0,
                    top + 6.0,
                    w - 24.0,
                );
                top += MENU_WHY;
            }
            let view_top = top;
            let view_at = (x, w, view_top, view);
            let placed = self.draw_menu_entries(cr, entries, view_at, versions, focused, (ink, ink_3));
            if most > 0.0 {
                // A bar for how far the versions are scrolled.
                let all = versions as f64 * MENU_ROW;
                let thumb = (view * view / all).max(16.0);
                let at = view_top + (view - thumb) * self.menu_scroll / most;
                cr.set_source_rgba(ink.0, ink.1, ink.2, 0.3);
                text::rounded_rectangle(cr, x + w - 7.0, at, 3.0, thumb, 1.5);
                let _ = cr.fill();
            }
            key.extend([
                focused as i64,
                placed.len() as i64,
                y as i64,
                self.menu_scroll as i64,
            ]);
            self.menu_drawn = Some(((x, y, w, height), placed));
        }
    }

    /// Draws the menu's `entries` from `view_top`, the first `versions` of them scrolled in a
    /// view `view` high, and returns where each was drawn, or minus infinity where it is out
    /// of sight.
    fn draw_menu_entries(
        &self,
        cr: &Context,
        entries: Vec<Entry>,
        (x, w, view_top, view): (f64, f64, f64, f64),
        versions: usize,
        focused: usize,
        (ink, ink_3): (Rgb, Rgb),
    ) -> Vec<(f64, Entry)> {
        let label = face(pango::Weight::Normal, 13.0);
        let small = face(pango::Weight::Normal, 12.0);
        let mut placed = Vec::new();
        let mut top = view_top;
        let _ = cr.save();
        cr.rectangle(x, view_top, w, view);
        cr.clip();
        for (index, entry) in entries.into_iter().enumerate() {
            if index == versions {
                let _ = cr.restore();
                top = view_top + view;
            }
            if entry.apart {
                cr.set_source_rgba(ink.0, ink.1, ink.2, 0.12);
                cr.rectangle(x + 10.0, top + 4.0, w - 20.0, 1.0);
                let _ = cr.fill();
                top += 9.0;
            }
            let row = if index < versions {
                view_top + index as f64 * MENU_ROW - self.menu_scroll
            } else {
                top
            };
            if index == focused {
                cr.set_source_rgba(ink.0, ink.1, ink.2, 0.1);
                text::rounded_rectangle(cr, x + 4.0, row, w - 8.0, MENU_ROW, f64::from(crate::radius::INNER));
                let _ = cr.fill();
            }
            let alpha = if entry.enabled { 1.0 } else { 0.4 };
            cr.set_source_rgba(ink.0, ink.1, ink.2, alpha);
            if entry.checked {
                show_cut(cr, "✓", &label, x + 10.0, row + 6.0, 16.0);
            }
            show_cut(cr, &entry.label, &label, x + 30.0, row + 6.0, w - 150.0);
            if !entry.detail.is_empty() {
                let detail = layout_line(cr, &entry.detail, &small);
                cr.set_source_rgba(ink_3.0, ink_3.1, ink_3.2, alpha);
                cr.move_to(x + w - 12.0 - f64::from(detail.pixel_size().0), row + 7.0);
                pangocairo::functions::show_layout(cr, &detail);
            }
            // A version only part in view cannot be pointed at.
            let seen = index >= versions || (view_top..view_top + view).contains(&(row + MENU_ROW / 2.0));
            placed.push((if seen { row } else { f64::NEG_INFINITY }, entry));
            if index >= versions {
                top += MENU_ROW;
            }
        }
        if versions == placed.len() {
            let _ = cr.restore();
        }
        placed
    }
}

/// The cover's colours on the card's glass: `base` all over it, and two glows of the others
/// drifting about inside it, `drift` radians on their way round.
fn draw_glows(
    cr: &Context,
    [base, one, two]: [Rgb; 3],
    (width, height): (f64, f64),
    dark: bool,
    drift: f64,
) {
    let strength = if dark { 0.6 } else { 0.3 };
    cr.set_source_rgba(base.0, base.1, base.2, strength);
    let _ = cr.paint();
    // Soft as they are, the two glows are drawn small and scaled up: over the whole
    // card they cost most of what drawing it did.
    let small = (
        (width / GLOW_SHRINK).ceil() as i32,
        (height / GLOW_SHRINK).ceil() as i32,
    );
    if let Ok(glow) = cairo::ImageSurface::create(cairo::Format::ARgb32, small.0, small.1) {
        if let Ok(small_cr) = Context::new(&glow) {
            small_cr.scale(1.0 / GLOW_SHRINK, 1.0 / GLOW_SHRINK);
            for (color, phase) in [(one, 0.0), (two, 2.1)] {
                let x = width * (0.5 + 0.28 * (drift + phase).sin());
                let y = height * (0.45 + 0.3 * (drift * 0.8 + phase).cos());
                let blob = cairo::RadialGradient::new(x, y, 0.0, x, y, width * 1.1);
                blob.add_color_stop_rgba(0.0, color.0, color.1, color.2, strength);
                blob.add_color_stop_rgba(1.0, color.0, color.1, color.2, 0.0);
                let _ = small_cr.set_source(&blob);
                let _ = small_cr.paint();
            }
        }
        let _ = cr.save();
        cr.scale(GLOW_SHRINK, GLOW_SHRINK);
        let _ = cr.set_source_surface(&glow, 0.0, 0.0);
        cr.source().set_filter(cairo::Filter::Bilinear);
        let _ = cr.paint();
        let _ = cr.restore();
    }
    let veil = if dark {
        (0.0, 0.0, 0.0, 0.25)
    } else {
        (1.0, 1.0, 1.0, 0.35)
    };
    cr.set_source_rgba(veil.0, veil.1, veil.2, veil.3);
    let _ = cr.paint();
}

/// The card's head: the cover, the title, with a tag when it is a live take, and who it is
/// by and on what.
fn draw_header(
    cr: &Context,
    player: &Player,
    lyrics: Option<&Lyrics<'_>>,
    cover: Option<&(ImageSurface, [Rgb; 3])>,
    (ink, ink_3): (Rgb, Rgb),
    width: f64,
) {
    if let Some((surface, _)) = cover {
        let _ = cr.save();
        let scale = if player.playing { 1.0 } else { 0.8 };
        let size = HEADER * scale;
        let at = PAD + (HEADER - size) / 2.0;
        text::rounded_rectangle(cr, at, at, size, size, 8.0 * scale);
        cr.clip();
        let (w, h) = text::points(surface);
        cr.translate(at, at);
        cr.scale(size / w, size / h);
        let _ = cr.set_source_surface(surface, 0.0, 0.0);
        let _ = cr.paint();
        let _ = cr.restore();
    }
    let left = PAD + HEADER + 12.0;
    let live = match lyrics {
        Some(lyrics) => lyrics.kind(player),
        None => (lyrics::says_live(&player.title) || lyrics::says_live(&player.album))
            .then_some((Kind::Live, "曲目名稱")),
    };
    let is_live = matches!(live, Some((Kind::Live, _)));
    let tag = if is_live { 42.0 } else { 0.0 };
    cr.set_source_rgb(ink.0, ink.1, ink.2);
    let title_width = show_cut(
        cr,
        &player.title,
        &face(pango::Weight::Semibold, 15.0),
        left,
        PAD + 4.0,
        width - left - PAD - tag,
    );
    if is_live {
        let x = left + title_width + 8.0;
        cr.set_source_rgba(ink.0, ink.1, ink.2, 0.7);
        cr.set_line_width(1.0);
        text::rounded_rectangle(cr, x + 0.5, PAD + 6.5, 34.0, 16.0, f64::from(crate::radius::INNER));
        let _ = cr.stroke();
        show_cut(
            cr,
            "LIVE",
            &face(pango::Weight::Bold, 10.0),
            x + 6.0,
            PAD + 7.5,
            30.0,
        );
    }
    cr.set_source_rgb(ink_3.0, ink_3.1, ink_3.2);
    let by = [player.artist.as_str(), player.album.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    show_cut(
        cr,
        &by,
        &face(pango::Weight::Normal, 12.0),
        left,
        PAD + 26.0,
        width - left - PAD,
    );
}

/// How much a lyric row stands out, as the line sung, the next about to be, one near them,
/// or the rest.
fn emphasis_goal(
    mode: Mode,
    (index, row, distance): (usize, &Row, usize),
    (active, at): (Option<usize>, Option<f64>),
    (playing, free_shown): (bool, bool),
) -> f64 {
    match mode {
        Mode::Unaligned | Mode::Plain => 1.0,
        _ if Some(index) == active => {
            if playing {
                1.0
            } else {
                0.8
            }
        }
        _ if free_shown => 0.55,
        _ if at.is_some_and(|at| {
            Some(index) == active.map(|a| a + 1).or(Some(0)) && row.start - at < HANDOFF
        }) =>
        {
            0.7
        }
        _ if distance == 1 => 0.48,
        _ => 0.26,
    }
}

/// Draws `layout` at `emphasis`, and for a blur spread `steps` around itself, as far as three:
/// the same line drawn around itself, as cairo has no blur.
fn draw_spread(cr: &Context, layout: &pango::Layout, color: Rgb, emphasis: f64, steps: usize) {
    let radius = 0.55 * steps as f64;
    let around: &[(f64, f64)] = if steps == 0 {
        &[(0.0, 0.0)]
    } else {
        &[(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
    };
    let alpha = emphasis / if steps == 0 { 1.0 } else { 2.2 };
    for (dx, dy) in around {
        cr.set_source_rgba(color.0, color.1, color.2, alpha);
        cr.move_to(dx * radius, dy * radius);
        pangocairo::functions::show_layout(cr, layout);
    }
}

/// Under the lyrics: the hint to tap the line sung while aligning, with the button that
/// cancels it, and where the lyrics are from, which opens the menu of versions.
fn draw_lyrics_source(
    cr: &Context,
    job: &Job,
    lyrics: &Lyrics,
    places: Places,
    (width, room): (f64, f64),
    (ink, ink_3): (Rgb, Rgb),
) {
    let mode = lyrics.mode();
    let small = face(pango::Weight::Normal, 12.0);
    let button = face(pango::Weight::Semibold, 12.0);
    if let Some(hint) = places.hint {
        if mode == Mode::Unaligned || job.aligning {
            cr.set_source_rgb(ink.0, ink.1, ink.2);
            show_cut(
                cr,
                "點正在唱的那句",
                &face(pango::Weight::Bold, 13.0),
                PAD,
                hint + 1.0,
                room - 60.0,
            );
        }
        if job.aligning {
            draw_pill(cr, "取消", &button, width - PAD, hint, ink);
        }
    }
    if let Some(source) = places.source {
        let state = match mode {
            Mode::Synced | Mode::Plain => "",
            Mode::Aligned => " · 手動對齊",
            Mode::Unaligned => " · 未對齊",
        };
        let version = if mode == Mode::Plain {
            "純文字"
        } else {
            lyrics.version()
        };
        let offset = lyrics.alignment.map_or(0.0, |alignment| alignment.offset);
        let offset = if mode == Mode::Synced && offset != 0.0 {
            format!(" · 偏移 {offset:+.1} 秒")
        } else {
            String::new()
        };
        cr.set_source_rgb(ink_3.0, ink_3.1, ink_3.2);
        let words = if mode != Mode::Plain && lyrics.candidate().has_words() {
            " · 逐字"
        } else {
            ""
        };
        let shown = format!(
            "歌詞來源：{} · {version}{words}{state}{offset}",
            lyrics.candidate().source
        );
        let used = show_cut(cr, &shown, &small, PAD, source + 2.0, room - 100.0);
        // It opens the menu of versions.
        if let Some(icon) = text::named_icon("pan-down-symbolic", "", 12, ink_3) {
            let _ = cr.set_source_surface(&icon, PAD + used + 4.0, source + 4.0);
            let _ = cr.paint();
        }
        if matches!(mode, Mode::Unaligned | Mode::Aligned) {
            let longer = lyrics.length - lyrics.candidate().duration;
            let than = if longer >= 0.0 { "長" } else { "短" };
            cr.set_source_rgb(ink_3.0, ink_3.1, ink_3.2);
            show_cut(
                cr,
                &format!("比{}{than} {}", lyrics.version(), clock(longer.abs())),
                &small,
                PAD,
                source + 19.0,
                room,
            );
        }
        if mode == Mode::Aligned && !job.aligning {
            draw_pill(cr, "重新對齊", &button, width - PAD, source, ink);
        }
    }
}

/// How far the song has played, as a bar that can be pressed or dragged to play from
/// elsewhere, with the time played and the song's length under it.
fn draw_progress(
    cr: &Context,
    job: &Job,
    places: Places,
    (width, room): (f64, f64),
    (ink, ink_3): (Rgb, Rgb),
    key: &mut Vec<i64>,
) {
    let position = job.position;
    let length = job.player.length.unwrap_or(0.0);
    let through = if length > 0.0 {
        (position / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let thick = if job.hover_bar || job.scrub.is_some() {
        10.0
    } else {
        BAR
    };
    key.extend([
        (through * room * 2.0) as i64,
        thick as i64,
        (position as i64),
        job.scrub.is_some() as i64,
    ]);
    let bar_y = places.bar + BAR / 2.0 - thick / 2.0;
    cr.set_source_rgba(ink.0, ink.1, ink.2, 0.16);
    text::rounded_rectangle(cr, PAD, bar_y, room, thick, thick / 2.0);
    let _ = cr.fill();
    cr.set_source_rgba(ink.0, ink.1, ink.2, 0.85);
    text::rounded_rectangle(cr, PAD, bar_y, (room * through).max(thick), thick, thick / 2.0);
    let _ = cr.fill();
    if job.hover_bar || job.scrub.is_some() {
        let radius = if job.scrub.is_some() { 7.5 } else { 6.0 };
        cr.set_source_rgb(ink.0, ink.1, ink.2);
        cr.arc(
            PAD + room * through,
            places.bar + BAR / 2.0,
            radius,
            0.0,
            std::f64::consts::TAU,
        );
        let _ = cr.fill();
    }
    let times = face(pango::Weight::Normal, 11.0);
    cr.set_source_rgb(ink_3.0, ink_3.1, ink_3.2);
    show_cut(cr, &clock(position), &times, PAD, places.bar + 12.0, 80.0);
    let total = layout_line(cr, &clock(length), &times);
    cr.move_to(width - PAD - f64::from(total.pixel_size().0), places.bar + 12.0);
    pangocairo::functions::show_layout(cr, &total);
}

/// A word-timed line, lit up to where it is sung, a soft edge between lit and not.
fn draw_lit(cr: &Context, layout: &pango::Layout, words: &[(f64, String)], at: f64, color: Rgb, alpha: f64) {
    let sung = words.iter().take_while(|(time, _)| *time <= at).count();
    // How far into the character being sung, from its start to the next's.
    let into = match (sung.checked_sub(1).and_then(|i| words.get(i)), words.get(sung)) {
        (Some((from, _)), Some((to, _))) => ((at - from) / (to - from).max(0.01)).clamp(0.0, 1.0),
        (Some(_), None) => 1.0,
        _ => 0.0,
    };
    let text = layout.text();
    let byte = |chars: usize| text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i) as i32;
    let start = layout.index_to_pos(byte(sung.saturating_sub(1)));
    let end = layout.index_to_pos(byte(sung));
    let scale = f64::from(pango::SCALE);
    let x0 = f64::from(start.x()) / scale;
    let x1 = if end.y() == start.y() {
        f64::from(end.x()) / scale
    } else {
        f64::from(start.x() + start.width()) / scale
    };
    let edge_x = if sung == 0 { 0.0 } else { x0 + (x1 - x0) * into };
    let edge_y = f64::from(start.y()) / scale;
    let row_height = f64::from(start.height()) / scale;
    let (_, size) = layout.pixel_size();
    let dim = 0.48 * alpha;
    let (r, g, b) = color;
    // Rows above the one sung are lit, rows under it not; on it, the edge.
    for (y0, y1, lit) in [(0.0, edge_y, true), (edge_y + row_height, f64::from(size), false)] {
        if y1 > y0 {
            let _ = cr.save();
            cr.rectangle(-4.0, y0, 10_000.0, y1 - y0);
            cr.clip();
            cr.set_source_rgba(r, g, b, if lit { alpha } else { dim });
            cr.move_to(0.0, 0.0);
            pangocairo::functions::show_layout(cr, layout);
            let _ = cr.restore();
        }
    }
    let _ = cr.save();
    cr.rectangle(-4.0, edge_y, 10_000.0, row_height);
    cr.clip();
    let soft = 0.2 * f64::from(layout.pixel_size().0.max(1));
    let gradient = cairo::LinearGradient::new(edge_x - soft / 2.0, 0.0, edge_x + soft / 2.0, 0.0);
    gradient.add_color_stop_rgba(0.0, r, g, b, alpha);
    gradient.add_color_stop_rgba(1.0, r, g, b, dim);
    let _ = cr.set_source(&gradient);
    cr.move_to(0.0, 0.0);
    pangocairo::functions::show_layout(cr, layout);
    let _ = cr.restore();
}

/// A small button, its right edge at `right`.
fn draw_pill(cr: &Context, label: &str, font: &pango::FontDescription, right: f64, top: f64, ink: Rgb) {
    let layout = layout_line(cr, label, font);
    let (width, height) = layout.pixel_size();
    let (width, height) = (f64::from(width) + 16.0, f64::from(height) + 4.0);
    cr.set_source_rgba(ink.0, ink.1, ink.2, 0.1);
    text::rounded_rectangle(cr, right - width, top, width, height, height / 2.0);
    let _ = cr.fill();
    cr.set_source_rgb(ink.0, ink.1, ink.2);
    cr.move_to(right - width + 8.0, top + 2.0);
    pangocairo::functions::show_layout(cr, &layout);
}

/// Seconds as `m:ss`.
pub(super) fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0).floor() as i64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
