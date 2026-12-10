//! What plays, in the Dock: the player read on a thread, where it is in what it plays run on
//! from a clock between readings, its lyrics, and the card they are read in.

use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::{Duration, Instant},
};

use cairo::{Context, ImageSurface};
use smithay::utils::Size;

use serde::{Deserialize, Serialize};

use crate::{
    lyrics::{self, Alignment, Candidate, Kind, Missing, Row},
    stacks,
    system::{self, Player},
    text,
};

type Rgb = (f64, f64, f64);

mod card;
mod painter;
mod tile;

pub use card::{menu, Card, CardPart, MenuAction, CARD_RADIUS};
pub use tile::draw_tile;

use tile::{cover_colors, face, piece_at, split_to_fit, words_sung};

/// The Dock's media tile, as wide at the Dock's standard art: the cover, two lines of text,
/// and the three buttons, the last one's padding sticking into the Dock's.
pub const TILE: i32 = 296;
const TEXT_X: f64 = 52.0;
const TEXT_WIDTH: f64 = 156.0;
const BUTTONS: [(Part, f64, f64); 3] = [
    (Part::Previous, 214.0, 28.0),
    (Part::PlayPause, 242.0, 32.0),
    (Part::Next, 274.0, 28.0),
];
const READ_EVERY: Duration = Duration::from_secs(1);
/// A position read this far from the clock's is a jump, a seek; nearer, the clock is kept,
/// as the readings come late by however long the bus took.
const JUMP: f64 = 1.5;
/// After seeking from here, readings from before the player got there are ignored this long.
const SEEK_SETTLE: Duration = Duration::from_millis(1500);
/// Lyrics that could not be asked for are asked for again after this.
const RETRY: Duration = Duration::from_secs(60);
/// How long to wait before restarting the media polling worker after an unexpected exit.
const WORKER_RETRY: Duration = Duration::from_secs(5);
/// The Dock's line of lyrics: how far one moves out and in, and when the next comes.
const LINE_RISE: f64 = 21.0;
const LINE_OUT: f64 = 0.2;
const LINE_IN_AFTER: f64 = 0.12;
const LINE_FONT: f64 = 16.0;
const LINE_FONT_MIN: f64 = 13.0;
const PAUSED_COVER: f64 = 0.88;
/// How long the tile stays when no player is found, as between two songs.
const KEEP_WHILE_GONE: Duration = Duration::from_secs(10);
const PRESSED: f64 = 0.84;

/// Springs as stiffness and damping, for `motion::swing`'s rate and damping ratio.
fn spring(stiffness: f64, damping: f64) -> (f64, f64) {
    (stiffness.sqrt(), damping / (2.0 * stiffness.sqrt()))
}

/// How far a spring from 0 has come to 1 `t` seconds after it was let go.
fn spring_at(t: f64, (rate, ratio): (f64, f64)) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if ratio >= 1.0 {
        return 1.0 - (1.0 + rate * t) * (-rate * t).exp();
    }
    let damped = rate * (1.0 - ratio * ratio).sqrt();
    1.0 - (-ratio * rate * t).exp() * ((damped * t).cos() + ratio * rate / damped * (damped * t).sin())
}

fn ease_in(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    /// The cover or the text, which open the lyrics.
    Cover,
    Previous,
    PlayPause,
    Next,
}

/// What is at `x` across the tile, drawn with art `art` big.
pub fn part_at(x: f64, art: f64) -> Option<Part> {
    let x = x * 40.0 / art;
    if (0.0..TEXT_X + TEXT_WIDTH).contains(&x) {
        return Some(Part::Cover);
    }
    BUTTONS
        .iter()
        .find(|(_, at, width)| x >= *at && x < at + width)
        .map(|(part, ..)| *part)
}

/// What the Dock's tile shows, all of it compared to see whether to draw it again.
#[derive(Clone, PartialEq, Debug)]
pub struct Face {
    upper: String,
    /// The line under it, in its size in quarter points, or the dots of an interlude, lit up
    /// to how many.
    lower: (String, u16, Option<u8>),
    /// The line before it on its way out.
    old: Option<(String, u16, Option<u8>)>,
    /// Where each is, in quarter points under its place, and how solid in hundredths.
    moving: (i16, u8, i16, u8),
    playing: bool,
    /// The cover's size, in thousandths, and whether its picture is read yet.
    cover: (u16, bool),
    /// The three bars on the cover's corner, how high in twentieths: they move while it
    /// plays and fold away as it pauses.
    bars: [u8; 3],
    /// On a Dock at a side only the cover shows, the rest being in the card.
    pub(crate) side: bool,
    /// A new song's cover coming in: how far aside in quarter points, how solid in
    /// hundredths and how big in thousandths.
    arrival: (i16, u8, u16),
    /// A line too long for the Dock even at its smallest, slid along: by how many quarter
    /// points, and whether it fades at its left and right.
    slide: Option<(u16, bool, bool)>,
    /// The line shown timed by word: how many of its characters are sung, and how far into
    /// the next, in quarters.
    lit: Option<(u16, u8)>,
    pressed: Option<Part>,
}

/// The Dock's line of lyrics changing: what it shows, what it showed, and since when.
struct Swap {
    id: String,
    shown: (String, f64, Option<u8>),
    old: Option<(String, f64, Option<u8>)>,
    since: Instant,
    /// 1 when the line comes from below, -1 when back from above, as after seeking back.
    way: f64,
    /// The first line of a song just come, which fades in rather than taking over.
    fresh: bool,
    /// How much wider than the Dock's room the line is at its size.
    over: f64,
}

/// One set of lyrics, chosen for what plays, and how it is mapped onto it.
pub struct Lyrics<'a> {
    pub found: &'a [Candidate],
    pub chosen: usize,
    /// Whether they are the recording's own, matching its length.
    pub matched: bool,
    pub alignment: Option<&'a Alignment>,
    pub length: f64,
    /// Shown as plain text, as the user chose.
    pub plain: bool,
    /// Whether MusicBrainz files the album as live, when it was asked.
    pub release_live: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Timed to this recording.
    Synced,
    /// Another take's, mapped onto this one by the user's taps.
    Aligned,
    /// Another take's, not mapped: shown still, to be tapped.
    Unaligned,
    /// Without times.
    Plain,
}

impl Lyrics<'_> {
    pub fn candidate(&self) -> &Candidate {
        &self.found[self.chosen]
    }

    pub fn mode(&self) -> Mode {
        let candidate = self.candidate();
        if candidate.synced.is_empty() || self.plain {
            Mode::Plain
        } else if self.matched {
            Mode::Synced
        } else if self
            .alignment
            .is_some_and(|alignment| !alignment.anchors.is_empty())
        {
            Mode::Aligned
        } else {
            Mode::Unaligned
        }
    }

    /// The lyrics' time at playback time `at`, when they follow playback.
    pub fn lyric_time(&self, at: f64) -> Option<f64> {
        let alignment = self.alignment.cloned().unwrap_or_default();
        match self.mode() {
            Mode::Synced => Some(at - alignment.offset),
            Mode::Aligned => Some(alignment.lyric_at(at, self.candidate().duration, self.length)),
            Mode::Unaligned | Mode::Plain => None,
        }
    }

    pub fn playback_time(&self, lyric: f64) -> f64 {
        let alignment = self.alignment.cloned().unwrap_or_default();
        match self.mode() {
            Mode::Aligned => alignment.playback_at(lyric, self.candidate().duration, self.length),
            _ => lyric + alignment.offset,
        }
    }

    /// Where in the lyrics an unaligned take may be at `at`: the extra length may be an
    /// intro or a slower pace, so halfway between what each would make it.
    pub fn guess(&self, at: f64) -> f64 {
        let lyrics = self.candidate().duration;
        let intro = at - (self.length - lyrics).max(0.0);
        let paced = if self.length > 0.0 {
            at * lyrics / self.length
        } else {
            at
        };
        (intro + paced) / 2.0
    }

    pub fn rows(&self) -> Vec<Row> {
        let candidate = self.candidate();
        if candidate.synced.is_empty() {
            return (0..candidate.plain.len())
                .map(|index| Row {
                    start: 0.0,
                    line: Some(index),
                    end: 0.0,
                })
                .collect();
        }
        if matches!(self.mode(), Mode::Unaligned | Mode::Plain) {
            // Shown still, without the interludes their timing would make.
            return (candidate.synced.iter().enumerate())
                .filter(|(_, line)| !line.text.is_empty())
                .map(|(index, line)| Row {
                    start: line.time,
                    line: Some(index),
                    end: line.time,
                })
                .collect();
        }
        lyrics::rows(&candidate.synced, candidate.duration)
    }

    pub fn text(&self, row: &Row) -> Option<&str> {
        let candidate = self.candidate();
        let index = row.line?;
        Some(if candidate.synced.is_empty() {
            &candidate.plain[index]
        } else {
            &candidate.synced[index].text
        })
    }

    /// How the version is named: by what its album says it is.
    pub fn version(&self) -> &'static str {
        version(self.candidate())
    }

    /// What this recording is judged to be, and on what.
    pub fn kind(&self, player: &Player) -> Option<(Kind, &'static str)> {
        lyrics::recording_kind(
            &player.title,
            &player.album,
            self.length,
            self.found,
            self.release_live,
        )
    }
}

fn version(candidate: &Candidate) -> &'static str {
    match candidate.kind() {
        Kind::Live => "LIVE 版",
        Kind::Album => "專輯版",
    }
}

/// Which lyrics the user chose for a song, over those chosen by length.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Choice {
    Candidate(usize),
    Plain,
}

/// What the thread asking for a song's lyrics tells: some found, and then all.
enum Update {
    Partial(Vec<Candidate>),
    Done(Result<(Vec<Candidate>, Option<bool>), Missing>),
}

/// What the user set on a song, as it is on `found` which may be other takes than it was set
/// on: kept where the takes it was set on are among them, found again by what they are.
fn carried(kept: &Song, found: Option<&[Candidate]>) -> (Alignment, Option<Choice>) {
    let (Some(was), Some(found)) = (&kept.found, found) else {
        return (Alignment::default(), None);
    };
    match &kept.choice {
        Some(Choice::Candidate(index)) => {
            let at = was
                .get(*index)
                .and_then(|take| found.iter().position(|now| now == take));
            match at {
                Some(at) => (kept.alignment.clone(), Some(Choice::Candidate(at))),
                None => (Alignment::default(), None),
            }
        }
        Some(Choice::Plain) => (kept.alignment.clone(), Some(Choice::Plain)),
        None => (Alignment::default(), None),
    }
}

/// What is kept of a song between sessions: its lyrics, and how the user set them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Song {
    /// None where no source has any.
    found: Option<Vec<Candidate>>,
    /// How many sources were asked, as `lyrics::SOURCES` counted them then.
    #[serde(default)]
    sources: u8,
    #[serde(default)]
    release_live: Option<bool>,
    /// When they were asked for, in seconds since 1970.
    asked: u64,
    #[serde(default)]
    alignment: Alignment,
    #[serde(default)]
    choice: Option<Choice>,
}

/// Songs whose lyrics are kept; the ones asked for longest ago go first.
const KEPT_SONGS: usize = 300;
/// Lyrics not found are asked for again after this many seconds, as they may be added.
const NOT_FOUND_FOR: u64 = 24 * 3600;

fn seconds_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn cache_path() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".cache")))?;
    Some(dir.join("nekoland").join("lyrics.json"))
}

fn read_cache() -> HashMap<String, Song> {
    let Some(path) = cache_path() else {
        return HashMap::new();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
            tracing::warn!("{}: {err}", path.display());
            HashMap::new()
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
        Err(err) => {
            tracing::warn!("{}: {err}", path.display());
            HashMap::new()
        }
    }
}

/// What a song is known by: its length too, as a live take shares its album take's name.
pub fn song_key(player: &Player) -> String {
    format!(
        "{}\n{}\n{}",
        player.title,
        player.artist,
        player.length.map_or(0, |length| length.round() as i64)
    )
}

pub struct NowPlaying {
    found: Option<Receiver<(Option<Player>, Option<f64>)>>,
    media_retry_after: Option<Instant>,
    cache_loading: Option<Receiver<HashMap<String, Song>>>,
    pending_save: bool,
    save_tx: Option<Sender<(std::path::PathBuf, HashMap<String, Song>)>>,
    pub player: Option<Player>,
    /// Where playback was, and when: it runs on from there while playing.
    clock: Option<(f64, Instant)>,
    seeked: Option<Instant>,
    /// Counts jumps in playback, as a seek, after which unaligned lyrics are scrolled to
    /// where they may be.
    pub jumps: u32,
    /// The lyrics found for each song, and how the user set them, kept on disk.
    songs: HashMap<String, Song>,
    asking: Option<(String, Receiver<Update>)>,
    unreachable: Option<(String, Instant)>,
    cover: Option<(String, Option<(ImageSurface, [Rgb; 3])>)>,
    cover_read: Option<(String, stacks::Reading)>,
    swap: Option<Swap>,
    last_row: Option<usize>,
    cover_scale: (f64, f64),
    /// Since when no player has been found, while the one before it is still shown.
    lost: Option<Instant>,
    /// Counts the changes to the lyrics kept, which the card is told of when they come.
    pub revision: u64,
    /// When another song came, and from which way: -1 after going back to the previous.
    arrived: Option<(Instant, f64)>,
    went_back: bool,
    pub press: Option<(Part, Instant)>,
    since: Instant,
    /// The pieces a line too long for the Dock is shown in, each in its font size.
    pieces: Option<(String, Vec<(String, f64, f64)>)>,
    /// The size a line is set in to be whole in the Dock.
    whole: Option<(String, f64)>,
}

fn spawn_media_reader() -> Option<Receiver<(Option<Player>, Option<f64>)>> {
    let (send, found) = mpsc::channel();
    std::thread::Builder::new()
        .name("nekoland-media".into())
        .spawn(move || loop {
            let player = system::read_player();
            let position = player
                .as_ref()
                .and_then(|player| system::read_position(&player.bus));
            if send.send((player, position)).is_err() {
                break;
            }
            text::redraw_soon();
            std::thread::sleep(READ_EVERY);
        })
        .inspect_err(|err| tracing::warn!("media: {err}"))
        .ok()?;
    Some(found)
}

fn spawn_cache_reader() -> Option<Receiver<HashMap<String, Song>>> {
    let (send, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("nekoland-media-cache".into())
        .spawn(move || {
            let cached = read_cache();
            let _ = send.send(cached);
            text::redraw_soon();
        })
        .inspect_err(|err| tracing::warn!("media cache: {err}"))
        .ok()?;
    Some(rx)
}

fn run_lyrics_saver<T>(rx: &Receiver<T>, mut write_one: impl FnMut(T)) {
    while let Ok(mut pending) = rx.recv() {
        while let Ok(newer) = rx.try_recv() {
            pending = newer;
        }
        write_one(pending);
    }
}


impl NowPlaying {
    pub fn start() -> Option<Self> {
        let found = spawn_media_reader()?;
        Some(Self {
            found: Some(found),
            media_retry_after: None,
            cache_loading: spawn_cache_reader(),
            pending_save: false,
            save_tx: None,
            player: None,
            clock: None,
            seeked: None,
            jumps: 0,
            songs: HashMap::new(),
            asking: None,
            unreachable: None,
            cover: None,
            cover_read: None,
            swap: None,
            last_row: None,
            cover_scale: (1.0, 0.0),
            arrived: None,
            went_back: false,
            lost: None,
            revision: 0,
            press: None,
            since: Instant::now(),
            pieces: None,
            whole: None,
        })
    }

    /// Where playback is now, in seconds.
    pub fn position(&self, now: Instant) -> Option<f64> {
        let (at, when) = self.clock?;
        let playing = self.player.as_ref().is_some_and(|player| player.playing);
        let at = if playing {
            at + now.duration_since(when).as_secs_f64()
        } else {
            at
        };
        let length = self.player.as_ref().and_then(|player| player.length);
        Some(length.map_or(at, |length| at.min(length)).max(0.0))
    }

    pub fn refresh(&mut self, now: Instant) {
        let mut cache_done = false;
        if let Some(rx) = &self.cache_loading {
            match rx.try_recv() {
                Ok(cached) => {
                    for (key, song) in cached {
                        self.songs.entry(key).or_insert(song);
                    }
                    self.revision += 1;
                    cache_done = true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => cache_done = true,
            }
        }
        if cache_done {
            self.cache_loading = None;
            if self.pending_save {
                self.pending_save = false;
                self.save();
            }
        }
        if self.found.is_none() && self.media_retry_after.is_some_and(|at| now >= at) {
            match spawn_media_reader() {
                Some(rx) => {
                    self.found = Some(rx);
                    self.media_retry_after = None;
                }
                None => self.media_retry_after = Some(now + WORKER_RETRY),
            }
        }
        let mut latest = None;
        let mut disconnected = false;
        if let Some(found) = &self.found {
            loop {
                match found.try_recv() {
                    Ok(item) => latest = Some(item),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            tracing::warn!("nekoland-media worker exited unexpectedly; restarting in 5s");
            self.found = None;
            self.media_retry_after = Some(now + WORKER_RETRY);
        }
        if let Some((player, reported)) = latest {
            // Between songs a player may show nothing for a moment: what was playing stays, as
            // paused, rather than the tile closing and opening again.
            if player.is_none() && self.player.is_some() {
                let lost = *self.lost.get_or_insert(now);
                if now.duration_since(lost) < KEEP_WHILE_GONE {
                    if self.player.as_ref().is_some_and(|held| held.playing) {
                        self.clock = self.position(now).map(|at| (at, now));
                        if let Some(held) = self.player.as_mut() {
                            held.playing = false;
                        }
                    }
                    self.ask_for_lyrics(now);
                    return;
                }
            } else {
                self.lost = None;
            }
            let estimate = self.position(now);
            match (&self.player, &player) {
                (Some(was), Some(is)) if song_key(was) == song_key(is) => {
                    let settling = self.seeked.is_some_and(|at| now.duration_since(at) < SEEK_SETTLE);
                    if let (Some(reported), false) = (reported, settling) {
                        let off = estimate.map_or(f64::INFINITY, |estimate| (reported - estimate).abs());
                        if off > JUMP {
                            self.jumps += 1;
                        }
                        if off > JUMP || was.playing != is.playing {
                            self.clock = Some((reported, now));
                        }
                    }
                }
                _ => {
                    self.clock = reported.map(|reported| (reported, now));
                    self.jumps += 1;
                    self.swap = None;
                    self.last_row = None;
                    if self.player.is_some() && player.is_some() {
                        self.arrived = Some((now, if self.went_back { -1.0 } else { 1.0 }));
                    }
                    self.went_back = false;
                }
            }
            self.player = player;
        }
        self.ask_for_lyrics(now);
    }

    fn ask_for_lyrics(&mut self, now: Instant) {
        while let Some((asked, answer)) = &self.asking {
            let asked = asked.clone();
            // What was kept of the song, which what the user set on it stays with where the takes
            // it was set on are still there.
            let kept = self.songs.get(&asked).cloned().unwrap_or_default();
            let song = |found: Option<Vec<Candidate>>, release_live, sources| {
                let (alignment, choice) = carried(&kept, found.as_deref());
                Song {
                    found,
                    release_live,
                    sources,
                    asked: seconds_now(),
                    alignment,
                    choice,
                }
            };
            match answer.try_recv() {
                // Some of the sources have answered: what they found is shown, and asked for again
                // if the rest do not come.
                Ok(Update::Partial(found)) => {
                    self.songs
                        .insert(asked.clone(), song(Some(found), kept.release_live, 0));
                    self.revision += 1;
                }
                Ok(Update::Done(Ok((found, live)))) => {
                    self.songs
                        .insert(asked.clone(), song(Some(found), live, lyrics::SOURCES));
                    self.revision += 1;
                    self.save();
                    self.asking = None;
                }
                Ok(Update::Done(Err(Missing::NotFound))) => {
                    self.songs
                        .insert(asked.clone(), song(None, None, lyrics::SOURCES));
                    self.revision += 1;
                    self.save();
                    self.asking = None;
                }
                Ok(Update::Done(Err(Missing::Unreachable))) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.unreachable = Some((asked, now));
                    self.asking = None;
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        let Some(player) = &self.player else {
            return;
        };
        let key = song_key(player);
        let failed = self
            .unreachable
            .as_ref()
            .is_some_and(|(failed, at)| *failed == key && now.duration_since(*at) < RETRY);
        let known = self.songs.get(&key).is_some_and(|song| {
            song.sources >= lyrics::SOURCES
                && (song.found.is_some() || seconds_now().saturating_sub(song.asked) < NOT_FOUND_FOR)
        });
        if known || failed {
            return;
        }
        let (send, answer) = mpsc::channel();
        let (title, artist, album) = (player.title.clone(), player.artist.clone(), player.album.clone());
        let length = player.length.unwrap_or(0.0);
        let started = std::thread::Builder::new()
            .name("nekoland-lyrics".into())
            .spawn(move || {
                let found = lyrics::fetch(&title, &artist, &album, length, |found| {
                    drop(send.send(Update::Partial(found)));
                    text::redraw_soon();
                })
                .map(|found| {
                    // Without this recording's own lyrics, its album's type tells whether it is live.
                    let matched = found.iter().any(|candidate| candidate.matches(length));
                    let live = (!matched && !album.is_empty())
                        .then(|| lyrics::release_is_live(&artist, &album).ok().flatten())
                        .flatten();
                    (found, live)
                });
                drop(send.send(Update::Done(found)));
                text::redraw_soon();
            });
        match started {
            Ok(_) => self.asking = Some((key, answer)),
            Err(err) => tracing::warn!("lyrics: {err}"),
        }
    }

    /// The lyrics of what plays, once they are found.
    pub fn lyrics(&self) -> Option<Lyrics<'_>> {
        let player = self.player.as_ref()?;
        let song = self.songs.get(&song_key(player))?;
        let found = song.found.as_deref()?;
        let length = player.length.unwrap_or(0.0);
        let (mut chosen, _) = lyrics::choose(length, found)?;
        if let Some(Choice::Candidate(index)) = song.choice.filter(|choice| match choice {
            Choice::Candidate(index) => *index < found.len(),
            Choice::Plain => true,
        }) {
            chosen = index;
        }
        let candidate = &found[chosen];
        Some(Lyrics {
            found,
            chosen,
            matched: candidate.matches(length) && !candidate.synced.is_empty(),
            alignment: Some(&song.alignment),
            length,
            plain: song.choice == Some(Choice::Plain),
            release_live: song.release_live,
        })
    }

    /// Changes how the playing song's lyrics are set, and keeps it.
    pub fn set(&mut self, change: impl FnOnce(&mut Alignment, &mut Option<Choice>)) {
        let Some(key) = self.player.as_ref().map(song_key) else {
            return;
        };
        if let Some(song) = self.songs.get_mut(&key) {
            change(&mut song.alignment, &mut song.choice);
            self.revision += 1;
            self.save();
        }
    }

    /// Writes the songs kept to disk on a single coalescing worker thread.
    fn save(&mut self) {
        if self.songs.len() > KEPT_SONGS {
            let mut asked: Vec<u64> = self.songs.values().map(|song| song.asked).collect();
            asked.sort_unstable_by(|a, b| b.cmp(a));
            let oldest = asked[KEPT_SONGS - 1];
            self.songs.retain(|_, song| song.asked >= oldest);
        }
        if self.cache_loading.is_some() {
            self.pending_save = true;
            return;
        }
        let Some(path) = cache_path() else {
            return;
        };
        let songs = self.songs.clone();
        let pending = match self.save_tx.as_ref() {
            Some(tx) => match tx.send((path, songs)) {
                Ok(()) => return,
                Err(err) => {
                    self.save_tx = None;
                    err.0
                }
            },
            None => (path, songs),
        };
        let (tx, rx) = mpsc::channel();
        if tx.send(pending).is_err() {
            return;
        }
        match std::thread::Builder::new().name("nekoland-media-save".into()).spawn(move || {
            run_lyrics_saver(&rx, |(path, songs)| {
                let written = serde_json::to_string(&songs)
                    .map_err(std::io::Error::other)
                    .and_then(|text| {
                        path.parent()
                            .map_or(Ok(()), std::fs::create_dir_all)
                            .and_then(|()| {
                                let partial = path.with_extension("json.partial");
                                std::fs::write(&partial, text)?;
                                std::fs::rename(&partial, &path)
                            })
                    });
                if let Err(err) = written {
                    tracing::warn!("{}: {err}", path.display());
                }
            });
        }) {
            Ok(_) => self.save_tx = Some(tx),
            Err(err) => tracing::warn!("media save: {err}"),
        }
    }

    /// The user played from `seconds` in.
    pub fn seek(&mut self, seconds: f64) {
        let Some(player) = &self.player else {
            return;
        };
        let Some(track) = player.trackid.clone() else {
            return tracing::warn!("{}: no track to seek in", player.bus);
        };
        let seconds = player
            .length
            .map_or(seconds, |length| seconds.min(length))
            .max(0.0);
        let now = Instant::now();
        self.clock = Some((seconds, now));
        self.seeked = Some(now);
        self.jumps += 1;
        let bus = player.bus.clone();
        std::thread::spawn(move || system::player_seek(&bus, &track, seconds));
    }

    /// Asks the player to `part`'s action, showing it done at once.
    pub fn command(&mut self, part: Part) {
        match part {
            Part::Previous => self.went_back = true,
            Part::Next => self.went_back = false,
            _ => {}
        }
        let Some(player) = self.player.as_mut() else {
            return;
        };
        let method = match part {
            Part::Previous => "Previous",
            Part::Next => "Next",
            Part::PlayPause => {
                if let (Some(at), true) = (self.clock, player.playing) {
                    // Paused here, the clock stops where playback is.
                    let elapsed = at.1.elapsed().as_secs_f64();
                    self.clock = Some((at.0 + elapsed, Instant::now()));
                } else if let Some(at) = self.clock {
                    self.clock = Some((at.0, Instant::now()));
                }
                player.playing = !player.playing;
                "PlayPause"
            }
            Part::Cover => return,
        };
        let bus = player.bus.clone();
        std::thread::spawn(move || system::player_command(&bus, method));
    }

    /// The cover, read at `pixels` across, with the three colours the card is tinted with.
    pub fn cover(&mut self, pixels: i32) -> Option<&(ImageSurface, [Rgb; 3])> {
        let path = self.player.as_ref()?.art.clone()?;
        if self.cover.as_ref().map(|(read, _)| read) != Some(&path) {
            let reading = match self.cover_read.take() {
                Some((asked, reading)) if asked == path => reading,
                _ => stacks::read_on_a_thread(path.clone().into(), Size::from((pixels, pixels))),
            };
            let Some(read) = reading.lock().ok().and_then(|mut read| read.take()) else {
                text::picture_waited();
                self.cover_read = Some((path, reading));
                return None;
            };
            let scale = f64::from(text::picture_scale());
            let found = read.and_then(|pixels| {
                let colors = cover_colors(&pixels);
                let surface = stacks::pixels_surface(pixels)?;
                surface.set_device_scale(scale, scale);
                Some((surface, colors))
            });
            self.cover = Some((path, found));
        }
        self.cover.as_ref()?.1.as_ref()
    }

    /// What the tile shows now, its line moving on as the song does.
    pub fn face(&mut self, now: Instant, animations: bool, dt: f64) -> Option<Face> {
        let player = self.player.clone()?;
        let (upper, lit) = self.follow_song(&player, now, animations);
        let swap = self.swap.as_mut()?;
        let t = now.duration_since(swap.since).as_secs_f64();
        if t > 1.0 {
            swap.old = None;
        }
        let rise = LINE_RISE * swap.way;
        let (new_y, new_alpha) = if swap.old.is_none() && t > 1.0 || !animations {
            (0.0, 1.0)
        } else if swap.fresh {
            // A new song's first line: in from 30 % and 10 points lower.
            (
                10.0 * (1.0 - spring_at(t, spring(260.0, 24.0))),
                (0.3 + 0.7 * t / 0.2).min(1.0),
            )
        } else {
            let t = t - LINE_IN_AFTER;
            (
                rise * (1.0 - spring_at(t, spring(380.0, 20.0))),
                (t / 0.12).clamp(0.0, 1.0),
            )
        };
        let out = t / LINE_OUT;
        let (old_y, old_alpha) = (-rise * ease_in(out), (1.0 - out).clamp(0.0, 1.0));
        self.swing_cover(player.playing, animations, dt);
        let quarter = |size: f64| (size * 4.0).round() as u16;
        let pressed = self.press.map(|(part, _)| part);
        let read = self
            .cover
            .as_ref()
            .is_some_and(|(path, read)| Some(path) == player.art.as_ref() && read.is_some());
        let arrival = self.arrival(now, animations);
        let swap = self.swap.as_ref()?;
        // Held at its start, then slid once to its end at 45 points a second, where it stays.
        let slide = (animations && swap.over > 0.0).then(|| {
            let t = (now.duration_since(swap.since).as_secs_f64() - LINE_IN_AFTER - 0.3).max(0.0);
            let off = ((t - 1.1) * 45.0).clamp(0.0, swap.over);
            ((off * 4.0).round() as u16, off > 0.0, off < swap.over)
        });
        Some(Face {
            upper,
            lower: (swap.shown.0.clone(), quarter(swap.shown.1), swap.shown.2),
            old: swap
                .old
                .as_ref()
                .filter(|_| old_alpha > 0.0)
                .map(|(text, size, dots)| (text.clone(), quarter(*size), *dots)),
            moving: (
                (new_y * 4.0).round() as i16,
                (new_alpha * 100.0).round() as u8,
                (old_y * 4.0).round() as i16,
                (old_alpha * 100.0).round() as u8,
            ),
            playing: player.playing,
            cover: ((self.cover_scale.0 * 1000.0).round() as u16, read),
            side: false,
            arrival,
            slide,
            lit,
            bars: {
                // Folded with the cover as it shrinks for a pause.
                let open = ((self.cover_scale.0 - PAUSED_COVER) / (1.0 - PAUSED_COVER)).clamp(0.0, 1.0);
                let t = if animations {
                    now.duration_since(self.since).as_secs_f64()
                } else {
                    0.0
                };
                [(0, 1.7), (1, 2.3), (2, 1.3)].map(|(i, rate): (i32, f64)| {
                    let wave = 0.55 + 0.45 * (t * rate * std::f64::consts::TAU + f64::from(i) * 1.9).sin();
                    (open * wave * 20.0).round() as u8
                })
            },
            pressed,
        })
    }

    /// The cover grown or shrunk a step, `dt` seconds on, toward its size for playing or
    /// paused.
    fn swing_cover(&mut self, playing: bool, animations: bool, dt: f64) {
        let cover_to = if playing { 1.0 } else { PAUSED_COVER };
        let (rate, ratio) = spring(260.0, 24.0);
        crate::motion::swing(
            &mut self.cover_scale.0,
            &mut self.cover_scale.1,
            cover_to,
            rate,
            ratio,
            dt,
        );
        if !animations || (self.cover_scale.0 - cover_to).abs() < 0.001 && self.cover_scale.1.abs() < 0.01 {
            self.cover_scale = (cover_to, 0.0);
        }
    }

    /// Where a new song's cover is as it comes in: its offset in quarter points, its opacity
    /// in hundredths and its scale in thousandths.
    fn arrival(&mut self, now: Instant, animations: bool) -> (i16, u8, u16) {
        // A new song's cover comes in from the way it was gone to, growing from 0.82.
        match self.arrived {
            Some((at, way)) if animations && now.duration_since(at).as_secs_f64() < 1.2 => {
                let t = now.duration_since(at).as_secs_f64();
                let p = spring_at(t, spring(260.0, 24.0));
                (
                    (way * 12.0 * (1.0 - p) * 4.0).round() as i16,
                    ((0.35 + 0.65 * t / 0.18).min(1.0) * 100.0).round() as u8,
                    ((0.82 + 0.18 * p) * 1000.0).round() as u16,
                )
            }
            _ => {
                self.arrived = None;
                (0, 100, 1000)
            }
        }
    }

    /// Moves the tile's line on to where the song is, swapping it in when it changed. Returns
    /// the upper line, and how much of a line timed by word is lit.
    fn follow_song(
        &mut self,
        player: &Player,
        now: Instant,
        animations: bool,
    ) -> (String, Option<(u16, u8)>) {
        let position = self.position(now).unwrap_or(0.0);
        let following = self.lyrics().and_then(|lyrics| {
            let at = lyrics.lyric_time(position)?;
            let rows = lyrics.rows();
            let index = lyrics::row_at(&rows, at);
            let shown = index.map(|index| {
                let row = &rows[index];
                // Timed by word, as the card lights them, only where the lyrics are as they were
                // timed.
                let words = (lyrics.mode() == Mode::Synced)
                    .then(|| lyrics.candidate().synced[row.line?].words.clone())
                    .flatten();
                (index, row.clone(), lyrics.text(row).map(String::from), at, words)
            });
            Some(shown)
        });
        let by = |a: &str, b: &str| match (a.is_empty(), b.is_empty()) {
            (false, false) => format!("{a} · {b}"),
            (false, true) => a.to_string(),
            _ => b.to_string(),
        };
        let (upper, row, id, lower, over, lit) = match following {
            Some(shown) => {
                let upper = by(&player.title, &player.artist);
                match shown {
                    // A line timed by word is shown whole, lit as it is sung, and followed along
                    // where it is too long for the Dock.
                    Some((index, _, Some(line), at, Some(words))) => {
                        let size = self.whole_of(&line);
                        let (sung, into) = words_sung(&words, at);
                        (
                            upper,
                            Some(index),
                            format!("{index}"),
                            (line, size, None),
                            // It is followed, not slid, so the swap has nothing to slide.
                            0.0,
                            Some((sung as u16, (into * 4.0).round() as u8)),
                        )
                    }
                    Some((index, row, Some(line), at, None)) => {
                        let pieces = self.pieces_of(&line);
                        let piece = piece_at(&pieces, row.end - row.start, at - row.start);
                        let (text, size, over) = pieces[piece].clone();
                        (
                            upper,
                            Some(index),
                            format!("{index}:{piece}"),
                            (text, size, None),
                            over,
                            None,
                        )
                    }
                    Some((index, row, None, at, _)) => {
                        let lit = (((at - row.start) / (row.end - row.start)) * 3.0)
                            .floor()
                            .clamp(0.0, 3.0) as u8;
                        (
                            upper,
                            Some(index),
                            format!("{index}"),
                            (String::new(), LINE_FONT, Some(lit)),
                            0.0,
                            None,
                        )
                    }
                    None => (
                        upper,
                        None,
                        "title".into(),
                        (player.title.clone(), LINE_FONT, None),
                        0.0,
                        None,
                    ),
                }
            }
            None => (
                by(&player.artist, &player.album),
                None,
                "title".into(),
                (player.title.clone(), LINE_FONT, None),
                0.0,
                None,
            ),
        };
        self.swap_to(id, lower, row, over, now, animations);
        (upper, lit)
    }

    /// Shows the line named `id`, at `row` of the lyrics, swapping it in for the one shown
    /// when it is another.
    fn swap_to(
        &mut self,
        id: String,
        lower: (String, f64, Option<u8>),
        row: Option<usize>,
        over: f64,
        now: Instant,
        animations: bool,
    ) {
        match &mut self.swap {
            Some(swap) if swap.id == id => swap.shown = lower,
            swap => {
                let fresh = self
                    .arrived
                    .is_some_and(|(at, _)| now.duration_since(at).as_secs_f64() < 0.5);
                let old = swap
                    .take()
                    .filter(|_| animations && !fresh)
                    .map(|swap| swap.shown);
                // Back to an earlier line, as after seeking back, it comes down from above.
                let way = match (row, self.last_row) {
                    (Some(row), Some(last)) if row < last => -1.0,
                    _ => 1.0,
                };
                *swap = Some(Swap {
                    id,
                    shown: lower,
                    old,
                    since: now,
                    way,
                    fresh,
                    over,
                });
            }
        }
        if row.is_some() {
            self.last_row = row;
        }
    }

    /// The size a line is set in to be whole in the Dock, no smaller than the least.
    fn whole_of(&mut self, line: &str) -> f64 {
        if let Some((was, size)) = &self.whole {
            if was == line {
                return *size;
            }
        }
        let size = text::canvas(1, 1)
            .ok()
            .and_then(|surface| Context::new(&surface).ok())
            .map(|cr| {
                let width = |size: f64| {
                    let layout = text::new_layout(&cr);
                    layout.set_font_description(Some(&face(pango::Weight::Semibold, size)));
                    layout.set_text(line);
                    f64::from(layout.pixel_size().0)
                };
                let mut size = LINE_FONT;
                while size > LINE_FONT_MIN && width(size) > TEXT_WIDTH {
                    size -= 0.5;
                }
                size
            })
            .unwrap_or(LINE_FONT);
        self.whole = Some((line.to_string(), size));
        size
    }

    /// A line in the pieces that fit the Dock: broken after punctuation or at spaces, the
    /// neighbours joined while they still fit, a piece that still does not fit made smaller.
    fn pieces_of(&mut self, line: &str) -> Vec<(String, f64, f64)> {
        if let Some((was, pieces)) = &self.pieces {
            if was == line {
                return pieces.clone();
            }
        }
        let pieces = text::canvas(1, 1)
            .ok()
            .and_then(|surface| Context::new(&surface).ok())
            .map(|cr| {
                let width = |text: &str, size: f64| {
                    let layout = text::new_layout(&cr);
                    layout.set_font_description(Some(&face(pango::Weight::Semibold, size)));
                    layout.set_text(text);
                    f64::from(layout.pixel_size().0)
                };
                split_to_fit(line, TEXT_WIDTH, |text| width(text, LINE_FONT))
                    .into_iter()
                    .map(|piece| {
                        let mut size = LINE_FONT;
                        while size > LINE_FONT_MIN && width(&piece, size) > TEXT_WIDTH {
                            size -= 0.5;
                        }
                        let over = (width(&piece, size) - TEXT_WIDTH).max(0.0);
                        (piece, size, over)
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|pieces| !pieces.is_empty())
            .unwrap_or_else(|| vec![(line.to_string(), LINE_FONT, 0.0)]);
        self.pieces = Some((line.to_string(), pieces.clone()));
        pieces
    }
}

#[cfg(test)]
mod tests {
    use super::painter::clock;
    use super::tile::split_to_fit;
    use super::*;

    #[test]
    fn springs_settle_on_their_goal() {
        let open = spring(260.0, 24.0);
        assert!((spring_at(1.0, open) - 1.0).abs() < 0.005);
        // 260/24 goes a little past, not so far that a card this large is seen to sway.
        let most = (1..100)
            .map(|i| spring_at(f64::from(i) / 100.0, open))
            .fold(0.0, f64::max);
        assert!(most > 1.0 && most < 1.04, "{most}");
    }

    #[test]
    fn long_lines_break_after_punctuation_and_join_what_fits() {
        let width = |text: &str| text.chars().count() as f64;
        assert_eq!(split_to_fit("短句", 5.0, width), vec!["短句"]);
        assert_eq!(
            split_to_fit("一二三，四五，六七八九十", 7.0, width),
            vec!["一二三，四五", "六七八九十"]
        );
        assert_eq!(
            split_to_fit("one two three", 8.0, width),
            vec!["one two", "three"]
        );
    }

    #[test]
    fn the_tile_opens_the_card_on_the_cover_or_text_and_plays_on_its_buttons() {
        assert_eq!(part_at(10.0, 40.0), Some(Part::Cover));
        assert_eq!(part_at(150.0, 40.0), Some(Part::Cover));
        assert_eq!(part_at(250.0, 40.0), Some(Part::PlayPause));
        assert_eq!(part_at(500.0, 80.0), Some(Part::PlayPause));
        assert_eq!(part_at(295.0, 40.0), Some(Part::Next));
    }

    #[test]
    fn times_read_as_minutes() {
        assert_eq!(clock(51.9), "0:51");
        assert_eq!(clock(303.0), "5:03");
    }

    #[test]
    fn lyrics_saver_coalesces_queued_snapshots_to_latest() {
        let (tx, rx) = mpsc::channel();
        tx.send(1).unwrap();
        tx.send(2).unwrap();
        tx.send(3).unwrap();
        drop(tx);

        let mut written = Vec::new();
        run_lyrics_saver(&rx, |value| written.push(value));
        assert_eq!(written, vec![3]);
    }
}
