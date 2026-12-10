//! `nekoland-launcher [--search=TEXT] [--open=VIEW]`: finds and does things, after
//! Raycast. It starts applications, by their names in any of the languages their desktop
//! entries give; works out arithmetic and units; runs the system's and the active window's
//! commands; opens files, quicklinks and web searches; and keeps the clipboard's history,
//! snippets and notes, with views of their own that `--open` can start in: apps, commands,
//! clipboard, emoji, files, snippets, quicklinks, notes or windows. At the root it looks and
//! moves as Spotlight: the best match first, the rest in groups, the chosen one previewed.
//!
//! `nekoland-launcher --remember-clipboard`, run by `wl-paste --watch`, adds what was copied
//! to the clipboard's history.

// The crate's other programs have modules of these names beside this file.
#[path = "launcher/apps.rs"]
mod apps;
#[path = "launcher/calc.rs"]
mod calc;
#[path = "launcher/clock.rs"]
mod clock;
#[path = "launcher/commands.rs"]
mod commands;
#[path = "launcher/contents.rs"]
mod contents;
#[path = "launcher/emoji.rs"]
mod emoji;
#[path = "launcher/files.rs"]
mod files;
#[path = "launcher/kinds.rs"]
mod kinds;
#[path = "launcher/rates.rs"]
mod rates;
#[path = "launcher/store.rs"]
mod store;
use common::atomic_write;
use common::ipc;

use std::{
    cell::RefCell,
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use gtk::{gio, glib, prelude::*};
use slint::{Image, Model, ModelRc, VecModel};

use commands::{Command, Does, View, COMMANDS};
use ipc::msg;

slint::include_modules!();

/// How many matches the root lists before files and other searches.
const SHOWN: usize = 8;
const FILES_AT_ROOT: usize = 4;
/// How many a view lists; typing narrows them.
const VIEW_MOST: usize = 300;
const EMOJI_MOST: usize = 640;

// Where items go, in logical pixels: the list's inset, and each kind's height.
const WIDTH: f32 = 640.0;
const LIST_WITH_DETAIL: f32 = 340.0;
const INSET: f32 = 8.0;
const ROW: f32 = 36.0;
const ANSWER: f32 = 60.0;
const HEADER: f32 = 32.0;
const COLUMNS: usize = 8;
const CELL: f32 = 72.0;

/// How long typing pauses before what was typed is sent for suggestions, and how many show.
const SUGGEST_AFTER: Duration = Duration::from_millis(250);
const SUGGESTED: usize = 4;
/// The content index is on this computer: it is asked sooner. And how many of the files it
/// finds are listed when a kind is narrowed to, the root showing fewer.
const CONTENTS_AFTER: Duration = Duration::from_millis(120);
const CONTENTS_MOST: usize = 50;

/// What Google suggests for a query, as Spotlight's suggestions: filled on a thread of its
/// own, so typing never waits for the network.
#[derive(Default)]
struct Suggested {
    query: String,
    found: Vec<String>,
}

/// The files whose words hold a query, from the content index, filled on a thread of its own
/// as Google's suggestions are.
#[derive(Default)]
struct Contained {
    query: String,
    hits: Vec<contents::Hit>,
}

/// What an item stands for, and so what its actions do.
#[derive(Clone)]
enum Target {
    Header,
    App(usize),
    Command(&'static Command),
    Answer(String),
    File(PathBuf),
    Copied(usize),
    Emoji(String),
    Snippet(usize),
    /// A quicklink, and what was typed for its `{query}`.
    Quicklink(usize, Option<String>),
    Note(usize),
    /// A window `windows` listed, by its place there and its application.
    Window(usize, String),
    Url(String),
    /// A word's definition.
    Definition(String),
    SearchMenus(String),
    SearchFiles(String),
    /// A kind to narrow to, as `/` lists them.
    Narrow(&'static kinds::Filter),
    Create(Does),
}

#[derive(Clone)]
enum Action {
    Open,
    Copy(String),
    Paste(String),
    /// What the clipboard's history holds at this place, as it was copied.
    CopyCopied(usize),
    PasteCopied(usize),
    ShowInFiles(PathBuf),
    Trash(PathBuf),
    Edit,
    /// Asks first, then deletes.
    Delete,
    Forget(usize),
    /// Asks first, then forgets everything copied.
    ClearClipboard,
    Alias(String),
    Create(Does),
}

struct Found {
    kind: &'static str,
    title: String,
    subtitle: String,
    accessory: String,
    icon: Option<String>,
    glyph: String,
    part: Option<[f32; 4]>,
    target: Target,
}

impl Found {
    fn header(title: &str) -> Self {
        Self::new(title, Target::Header).kind("header")
    }

    fn new(title: impl Into<String>, target: Target) -> Self {
        Self {
            kind: "row",
            title: title.into(),
            subtitle: String::new(),
            accessory: String::new(),
            icon: None,
            glyph: String::new(),
            part: None,
            target,
        }
    }

    fn kind(mut self, kind: &'static str) -> Self {
        self.kind = kind;
        self
    }

    fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    fn accessory(mut self, accessory: impl Into<String>) -> Self {
        self.accessory = accessory.into();
        self
    }

    fn icon(mut self, icon: Option<String>) -> Self {
        self.icon = icon;
        self
    }

    fn glyph(mut self, glyph: impl Into<String>) -> Self {
        self.glyph = glyph.into();
        self
    }
}

/// A form the launcher shows instead of its list.
#[derive(Clone)]
enum Form {
    Snippet(Option<usize>),
    Quicklink(Option<usize>),
    Note(Option<usize>),
    /// The alias of what has this key.
    Alias(String),
}

struct State {
    ui: slint::Weak<Launcher>,
    apps: Vec<apps::App>,
    themes: Vec<String>,
    icons: HashMap<String, Image>,
    no_icon: Image,
    languages: Vec<String>,
    store: store::Store,
    clipboard: Vec<store::Copied>,
    emoji: Option<Vec<emoji::Emoji>>,
    files: files::Index,
    files_ready: bool,
    windows: Vec<(String, String)>,
    view: View,
    /// What the root was searching when a view opened, for when it closes.
    root_query: String,
    found: Vec<Found>,
    form: Option<Form>,
    /// The deletion the action panel asks about.
    confirming: bool,
    suggested: Arc<Mutex<Suggested>>,
    contained: Arc<Mutex<Contained>>,
    /// Counts what was typed, so that a thread asking for an older query gives up.
    asked: Arc<AtomicU64>,
    /// The exchange rates kept, and whether newer ones are being asked for.
    rates: Arc<Mutex<Option<rates::Rates>>>,
    fetching: Arc<AtomicBool>,
    /// How far back ↑ has gone in what was searched for, 1 for the last; 0 when it hasn't.
    recalled: usize,
}

fn spawn(program: &str, arguments: &[&str]) {
    if let Err(err) = std::process::Command::new(program).args(arguments).spawn() {
        eprintln!("{program}: {err}");
    }
}

/// Puts text on the clipboard, waiting until it is there.
fn copy(text: &str) {
    copy_as(text.as_bytes(), None);
}

/// Puts what was copied back on the clipboard as it was copied: files, a picture or text.
fn copy_again(copied: &store::Copied) {
    if !copied.files.is_empty() {
        let uris: Vec<String> = copied.files.iter().map(|path| gio::File::for_path(path).uri().into()).collect();
        copy_as(uris.join("\r\n").as_bytes(), Some("text/uri-list"));
    } else if let (Some(picture), Some(kind)) = (&copied.picture, copied.picture_type()) {
        match std::fs::read(picture) {
            Ok(bytes) => copy_as(&bytes, Some(&kind)),
            Err(err) => eprintln!("{}: {err}", picture.display()),
        }
    } else {
        copy(&copied.text);
    }
}

/// Puts `bytes` on the clipboard as `kind`, or as text, waiting until they are there.
fn copy_as(bytes: &[u8], kind: Option<&str>) {
    let mut command = std::process::Command::new("wl-copy");
    if let Some(kind) = kind {
        command.args(["--type", kind]);
    }
    let child = command.stdin(std::process::Stdio::piped()).spawn();
    match child {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                if let Err(err) = stdin.write_all(bytes) {
                    eprintln!("wl-copy: {err}");
                }
            }
            let _ = child.wait();
        }
        Err(err) => eprintln!("wl-copy: {err}"),
    }
}

/// Puts text on the clipboard and has the compositor paste it into the window under the
/// launcher once the launcher has closed.
fn paste(text: &str) {
    copy(text);
    msg("after-launcher paste");
}

/// How well what was typed finds something: 0 is best; None, not at all.
fn score(query: &str, name: &str, words: &str, alias: Option<&str>) -> Option<u8> {
    let name = name.to_lowercase();
    if let Some(alias) = alias.map(str::to_lowercase) {
        if alias == query {
            return Some(0);
        }
        if alias.starts_with(query) {
            return Some(1);
        }
    }
    if name.starts_with(query) {
        Some(2)
    } else if name.split_whitespace().any(|word| word.starts_with(query)) {
        Some(3)
    } else if name.contains(query) || words.to_lowercase().contains(query) {
        Some(4)
    } else {
        None
    }
}

/// How long ago, in words.
fn ago(at: i64) -> String {
    let seconds = (store::now() - at).max(0);
    match seconds {
        0..=59 => "剛剛".into(),
        60..=3599 => format!("{} 分鐘前", seconds / 60),
        3600..=86_399 => format!("{} 小時前", seconds / 3600),
        _ => format!("{} 天前", seconds / 86_400),
    }
}

/// What was copied is a link, a file's path or text, by its name and theme icons.
fn copied_kind(copied: &store::Copied) -> (&'static str, String) {
    if copied.picture.is_some() {
        return ("圖片", "image-x-generic".into());
    }
    if let Some(path) = copied.files.first() {
        return ("檔案", file_icon(path, path.is_dir()).join("\n"));
    }
    let text = copied.text.trim();
    if text.lines().count() == 1 {
        if text.starts_with("https://") || text.starts_with("http://") {
            return ("連結", "web-browser".into());
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let path = text.strip_prefix("~/").map_or_else(|| PathBuf::from(text), |rest| home.join(rest));
        if path.is_absolute() && path.exists() {
            return ("檔案", file_icon(&path, path.is_dir()).join("\n"));
        }
    }
    ("文字", "text-x-generic".into())
}

/// Seconds since the epoch as a date and time.
fn date_time(at: i64) -> String {
    glib::DateTime::from_unix_local(at)
        .and_then(|time| time.format("%Y/%m/%d %H:%M"))
        .map(|text| text.to_string())
        .unwrap_or_default()
}

/// What the field says after what was typed, as Spotlight's: the rest of the item in hand's
/// name and what it is, when its name starts with what was typed, and else its name. The
/// rest is what → fills in.
fn complete(typed: &str, title: &str, kind: &str) -> (String, String) {
    let typed = typed.trim_start();
    if typed.is_empty() {
        return Default::default();
    }
    let count = typed.chars().count();
    let starts = title.chars().count() >= count
        && title.chars().zip(typed.chars()).all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()));
    if !starts {
        return (String::new(), format!(" — {title}"));
    }
    let hint = if kind.is_empty() { String::new() } else { format!(" — {kind}") };
    (title.chars().skip(count).collect(), hint)
}

fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or_default().trim().to_string()
}

/// A path with the home folder as ~.
fn tilde(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    match path.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// The theme icons for a file, by its kind as its name tells it, or when the name could be
/// more than one kind, as `.png` can, by how it starts.
fn file_icon(path: &Path, folder: bool) -> Vec<String> {
    if folder {
        return vec!["folder".into()];
    }
    let (mut kind, _) = gio::content_type_guess(Some(path), &[]);
    if kind == "application/x-zerosize" {
        kind = sniff(path).0;
    }
    gio::content_type_get_icon(&kind)
        .downcast::<gio::ThemedIcon>()
        .map(|icon| icon.names().iter().map(ToString::to_string).collect())
        .unwrap_or_default()
}

fn expand_placeholders(text: &str, clipboard: Option<&str>) -> String {
    let now = glib::DateTime::now_local().ok();
    let format = |pattern: &str| {
        now.as_ref().and_then(|now| now.format(pattern).ok()).map(|text| text.to_string()).unwrap_or_default()
    };
    text.replace("{date}", &format("%Y/%m/%d"))
        .replace("{time}", &format("%H:%M"))
        .replace("{clipboard}", clipboard.unwrap_or_default())
}

fn show_in_files(path: &Path) {
    let uri = gio::File::for_path(path).uri().to_string();
    let shown = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).and_then(|bus| {
        bus.call_sync(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1",
            "ShowItems",
            Some(&(vec![uri], "").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        )
    });
    if let Err(err) = shown {
        eprintln!("show {}: {err}", path.display());
    }
}

fn open(target: &str) {
    spawn("gio", &["open", target]);
}

fn web_search(query: &str) -> String {
    format!("https://www.google.com/search?q={}", glib::Uri::escape_string(query.trim(), None, false))
}

/// The suggestions in Google's answer: `["query", ["suggestion", …], …]`.
/// How much of a file is read to tell what it is, and to show a text file's start.
const SNIFFED: u64 = 4096;

/// A file's type, by its name and how it starts, and that start. GIO takes no bytes at all
/// for an empty file when the name could be more than one kind, so they are read.
fn sniff(path: &Path) -> (glib::GString, Vec<u8>) {
    let mut start = Vec::new();
    if let Err(err) = std::fs::File::open(path).and_then(|file| file.take(SNIFFED).read_to_end(&mut start)) {
        eprintln!("{}: {err}", path.display());
    }
    (gio::content_type_guess(Some(path), &start).0, start)
}

/// The start of a text file, for Quick Look; nothing for what is not text.
fn text_start(path: &Path) -> String {
    if path.is_dir() {
        return String::new();
    }
    let (content, start) = sniff(path);
    if !gio::content_type_is_a(&content, "text/plain") {
        return String::new();
    }
    let text = String::from_utf8_lossy(&start);
    // Cut where a line ends, unless the file was read whole.
    match text.rfind('\n') {
        Some(end) if start.len() as u64 == SNIFFED => text[..end].to_string(),
        _ => text.into_owned(),
    }
}

fn parse_suggestions(answer: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(answer)
        .ok()
        .and_then(|answer| answer.get(1)?.as_array().cloned())
        .map(|found| found.iter().filter_map(|text| text.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// What an English word means, for the root's 字典 group, from WordNet on this computer
/// (Ubuntu's `wordnet`): `wn` takes a few milliseconds, so it is asked as each key is typed.
fn define(word: &str) -> Option<String> {
    // A word, never an option to `wn`; one letter alone is a letter of the alphabet.
    let wordlike = word.starts_with(|c: char| c.is_ascii_alphabetic())
        && word.chars().all(|c| c.is_ascii_alphabetic() || c == '-' || c == '\'');
    if word.len() < 2 || !wordlike {
        return None;
    }
    let output = std::process::Command::new("wn").args([word, "-over"]).output().ok()?;
    read_overview(&String::from_utf8_lossy(&output.stdout))
}

/// `wn WORD -over`'s senses, under each part of speech, numbered as it numbers them.
fn read_overview(text: &str) -> Option<String> {
    let mut meaning = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Overview of ") {
            let part = match rest.split_whitespace().next() {
                Some("noun") => "名詞",
                Some("verb") => "動詞",
                Some("adj") => "形容詞",
                Some("adv") => "副詞",
                other => other.unwrap_or_default(),
            };
            if !meaning.is_empty() {
                meaning.push('\n');
            }
            meaning.push_str(part);
            meaning.push('\n');
        } else if let Some((number, sense)) = line.split_once(". ") {
            // "2. guy, cat, hombre -- (an informal term for a youth or man; "a nice guy")"
            let gloss = sense.split_once(" -- (").map(|(_, gloss)| gloss.strip_suffix(')').unwrap_or(gloss));
            if let Some(gloss) = gloss.filter(|_| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())) {
                meaning.push_str(&format!("{number}. {gloss}\n"));
            }
        }
    }
    (!meaning.is_empty()).then(|| meaning.trim_end().to_string())
}

impl State {
    fn ui(&self) -> Launcher {
        self.ui.upgrade().expect("the launcher's window outlives its state")
    }

    fn image(&mut self, names: &[String]) -> Image {
        for name in names {
            if let Some(image) = self.icons.get(name) {
                return image.clone();
            }
            let themes: Vec<&str> = self.themes.iter().map(String::as_str).collect();
            let found = apps::find_icon(&apps::data_dirs(), &themes, name)
                .and_then(|path| Image::load_from_path(&path).ok());
            if let Some(image) = found {
                self.icons.insert(name.clone(), image.clone());
                return image;
            }
        }
        self.no_icon.clone()
    }

    /// An app's icon, looked for only once it is shown, so the window opens before every
    /// app's is found.
    fn app_image(&mut self, index: usize) -> Image {
        let Some(name) = self.apps[index].icon.clone() else {
            return self.no_icon.clone();
        };
        // Kept apart from `image`'s, as an app's icon not found is kept too.
        let key = format!("app:{name}");
        if let Some(image) = self.icons.get(&key) {
            return image.clone();
        }
        let themes: Vec<&str> = self.themes.iter().map(String::as_str).collect();
        let image = apps::find_icon(&apps::data_dirs(), &themes, &name)
            .and_then(|path| Image::load_from_path(&path).ok())
            .unwrap_or_else(|| self.no_icon.clone());
        self.icons.insert(key, image.clone());
        image
    }

    fn uses(&self, key: &str) -> u32 {
        self.store.uses.get(key).copied().unwrap_or_default()
    }

    fn alias(&self, key: &str) -> Option<&str> {
        self.store.aliases.get(key).map(String::as_str)
    }

    fn command_found(command: &'static Command) -> Found {
        let mut found = Found::new(command.title, Target::Command(command)).accessory("指令");
        if command.icon.is_empty() {
            found.part = command.part;
        } else {
            found.icon = Some(command.icon.into());
        }
        found
    }

    /// Asks Google what it suggests for what was typed, and the content index which files
    /// say it, once typing pauses; `refresh` shows them. Only the latest query's are kept.
    fn ask_suggestions(&self, query: &str) {
        let query = query.trim().to_string();
        let asking = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
        if query.is_empty() {
            return;
        }
        self.ask_contents(&query, asking);
        if self.store.no_suggestions {
            return;
        }
        let (suggested, asked, ui) = (self.suggested.clone(), self.asked.clone(), self.ui.clone());
        std::thread::spawn(move || {
            std::thread::sleep(SUGGEST_AFTER);
            if asked.load(Ordering::SeqCst) != asking {
                return;
            }
            let url = format!(
                "https://suggestqueries.google.com/complete/search?client=firefox&ie=utf-8&oe=utf-8&q={}",
                glib::Uri::escape_string(&query, None, false)
            );
            let answer = std::process::Command::new("curl").args(["-fsS", "--max-time", "3", &url]).output();
            let found = match answer {
                Ok(answer) if answer.status.success() => parse_suggestions(&String::from_utf8_lossy(&answer.stdout)),
                Ok(answer) => return eprintln!("suggestions: {}", String::from_utf8_lossy(&answer.stderr).trim()),
                Err(err) => return eprintln!("suggestions: curl: {err}"),
            };
            if asked.load(Ordering::SeqCst) != asking {
                return;
            }
            *suggested.lock().unwrap() = Suggested { query, found };
            let _ = ui.upgrade_in_event_loop(|launcher| launcher.invoke_refresh());
        });
    }

    /// Asks the content index for the files whose words hold `query`, or what a kind narrowed
    /// to is searched for, unless `asking` is no longer the latest query by then.
    fn ask_contents(&self, query: &str, asking: u64) {
        let fielded = kinds::fielded(query);
        let words = match &fielded {
            Some((kinds::Field::Name, ..)) => return,
            // Kept under the whole query, which is what the list then looks for.
            Some(_) => query.to_string(),
            None => kinds::narrowed(query).map_or_else(|| query.to_string(), |(_, rest)| rest),
        };
        let words = words.trim().to_string();
        if words.chars().count() < 2 {
            return;
        }
        let (contained, asked, ui) = (self.contained.clone(), self.asked.clone(), self.ui.clone());
        std::thread::spawn(move || {
            std::thread::sleep(CONTENTS_AFTER);
            if asked.load(Ordering::SeqCst) != asking {
                return;
            }
            let hits = match &fielded {
                Some((field, value, rest)) => contents::fielded(*field, value, rest, CONTENTS_MOST),
                None => contents::search(&words, CONTENTS_MOST),
            };
            if asked.load(Ordering::SeqCst) != asking {
                return;
            }
            *contained.lock().unwrap() = Contained { query: words, hits };
            let _ = ui.upgrade_in_event_loop(|launcher| launcher.invoke_refresh());
        });
    }

    /// The files whose words hold `words`, once the index has answered for them: those `keep`
    /// keeps and not listed already, as rows whose subtitle is the words found.
    fn contained(&self, words: &str, listed: &[Found], keep: impl Fn(&Path) -> bool) -> Vec<Found> {
        let contained = self.contained.lock().unwrap();
        if contained.query != words.trim() {
            return Vec::new();
        }
        let shown = |path: &Path| listed.iter().any(|found| matches!(&found.target, Target::File(at) if at == path));
        contained
            .hits
            .iter()
            .filter(|hit| keep(&hit.path) && !shown(&hit.path) && !self.store.left_out(&hit.path))
            .map(|hit| Self::file_found(&hit.path, false).subtitle(&hit.snippet).accessory("檔案內容"))
            .collect()
    }

    /// What is worked out or looked up for what was typed, to come before what is found.
    fn answers(&self, query: &str, links: &[store::Quicklink]) -> Vec<Found> {
        let mut top = Vec::new();
        if let Some((result, read)) = calc::answer(query) {
            top.push(
                Found::new(result.clone(), Target::Answer(result))
                    .subtitle(read)
                    .glyph("=")
                    .accessory("計算機"),
            );
        } else if let Some((time, read)) = clock::answer(query) {
            top.push(Found::new(time.clone(), Target::Answer(time)).subtitle(read).glyph("🕒").accessory("世界時鐘"));
        } else if let Some(found) = self.money(query) {
            top.push(found);
        }
        // `g cats`: a quicklink's keyword, and what to look up.
        if let Some((keyword, rest)) = query.trim_start().split_once(' ') {
            if let Some((index, link)) = links
                .iter()
                .enumerate()
                .find(|(_, link)| !link.keyword.is_empty() && link.keyword.eq_ignore_ascii_case(keyword))
            {
                if !rest.trim().is_empty() {
                    top.push(
                        Found::new(
                            format!("{}：{}", link.name, rest.trim()),
                            Target::Quicklink(index, Some(rest.trim().into())),
                        )
                        .icon(Some("web-browser".into()))
                        .accessory("快速連結"),
                    );
                }
            }
        }
        top
    }

    /// Google's suggestions for what was typed, once they have come, and searching elsewhere for it.
    fn searches(&self, query: &str, found: &mut Vec<Found>) {
        let query = query.trim();
        let suggested = self.suggested.lock().unwrap();
        if suggested.query == query {
            let rows: Vec<&String> = suggested
                .found
                .iter()
                .filter(|text| !text.eq_ignore_ascii_case(query))
                .take(SUGGESTED)
                .collect();
            if !rows.is_empty() {
                found.push(Found::header("Google 建議"));
            }
            for text in rows {
                found.push(
                    Found::new(text, Target::Url(web_search(text)))
                        .icon(Some("web-browser".into()))
                        .accessory("Google 建議"),
                );
            }
        }
        drop(suggested);
        found.push(Found::header("其他搜尋"));
        found.push(
            Found::new(format!("用 Google 搜尋「{query}」"), Target::Url(web_search(query)))
                .icon(Some("web-browser".into())),
        );
        found.push(
            Found::new(format!("搜尋檔案「{query}」"), Target::SearchFiles(query.into()))
                .icon(Some("folder".into())),
        );
        found.push(
            Found::new(format!("搜尋選單項目「{query}」"), Target::SearchMenus(query.into()))
                .icon(Some("help-browser".into())),
        );
    }

    /// What the root finds for what was typed.
    fn root(&self, query: &str) -> Vec<Found> {
        let typed = query.trim().to_lowercase();
        if typed.is_empty() {
            return Vec::new();
        }
        if let Some(found) = self.narrowing(query) {
            return found;
        }
        if let Some((field, value, rest)) = kinds::fielded(query) {
            return self.fielded(query, field, &value, &rest);
        }
        let links = self.store.quicklinks();
        let mut top = self.answers(query, &links);

        let mut ranked: Vec<(u8, u32, Found)> = Vec::new();
        for (index, app) in self.apps.iter().enumerate() {
            let key = format!("app:{}", app.id);
            if let Some(score) = score(&typed, &app.name, &app.words, self.alias(&key)) {
                let found =
                    Found::new(&app.name, Target::App(index)).subtitle(&app.detail).accessory("應用程式");
                ranked.push((score, self.uses(&key), found));
            }
        }
        for command in COMMANDS {
            let key = format!("cmd:{}", command.id);
            if let Some(score) = score(&typed, command.title, command.words, self.alias(&key)) {
                ranked.push((score, self.uses(&key), Self::command_found(command)));
            }
        }
        for (index, link) in links.iter().enumerate() {
            let key = format!("link:{}", link.name);
            let alias =
                self.alias(&key).or_else(|| Some(link.keyword.as_str()).filter(|keyword| !keyword.is_empty()));
            if let Some(score) = score(&typed, &link.name, &link.url, alias) {
                let found = Found::new(&link.name, Target::Quicklink(index, None))
                    .icon(Some("web-browser".into()))
                    .accessory("快速連結");
                ranked.push((score, self.uses(&key), found));
            }
        }
        ranked.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then_with(|| a.2.title.cmp(&b.2.title)));
        let mut ranked: Vec<Found> = ranked.into_iter().take(SHOWN).map(|(_, _, found)| found).collect();
        // As Spotlight's: the best match on its own, larger, then the rest in groups by what
        // they are, the group with the best of them first.
        if top.is_empty() && !ranked.is_empty() {
            top.push(ranked.remove(0));
        }
        let mut found = Vec::new();
        if !top.is_empty() {
            top[0].kind = "answer";
            found.push(Found::header("最佳結果"));
            found.extend(top);
        }
        while let Some(group) = ranked.first().map(|first| first.accessory.clone()) {
            let (inside, rest): (Vec<Found>, Vec<Found>) =
                ranked.into_iter().partition(|found| found.accessory == group);
            ranked = rest;
            found.push(Found::header(&group));
            found.extend(inside);
        }

        // One word typed, as Spotlight: what it means.
        let word = query.trim();
        if !word.is_empty() && !word.contains(char::is_whitespace) {
            if let Some(meaning) = define(word) {
                found.push(Found::header("字典"));
                found.push(
                    Found::new(word, Target::Definition(meaning.clone()))
                        .subtitle(meaning.lines().find_map(|line| line.strip_prefix("1. ")).unwrap_or_default())
                        .icon(Some("accessories-dictionary".into()))
                        .accessory("字典"),
                );
            }
        }

        if typed.chars().count() >= 2 {
            let files = files::matching(&self.files, &typed, FILES_AT_ROOT);
            if !files.is_empty() {
                found.push(Found::header("檔案"));
                for (path, folder) in files {
                    found.push(Self::file_found(&path, folder));
                }
            }
            let contained: Vec<Found> =
                self.contained(query, &found, |_| true).into_iter().take(FILES_AT_ROOT).collect();
            if !contained.is_empty() {
                found.push(Found::header("檔案內容"));
                found.extend(contained);
            }
        }
        self.searches(query, &mut found);
        found
    }

    /// `kind:pdf report` or `/pdf report`: only that kind; `/` with no kind yet: the kinds it
    /// could become, to choose from.
    fn narrowing(&self, query: &str) -> Option<Vec<Found>> {
        if let Some((filter, rest)) = kinds::narrowed(query) {
            return Some(self.narrowed(filter, &rest));
        }
        let kinds = kinds::choosing(query);
        if kinds.is_empty() {
            return None;
        }
        let mut found = vec![Found::header("篩選")];
        found.extend(kinds.into_iter().map(|filter| {
            Found::new(filter.title, Target::Narrow(filter))
                .subtitle(format!("/{}", filter.name))
                .icon(Some(filter.icon.into()))
        }));
        Some(found)
    }

    /// `name:notes`, `contains:budget`, `author:wang` or `title:plan`: the files whose field
    /// holds it, and what else was typed.
    fn fielded(&self, query: &str, field: kinds::Field, value: &str, rest: &str) -> Vec<Found> {
        let mut found = vec![Found::header(field.title())];
        if field == kinds::Field::Name {
            let words: Vec<String> = rest.split_whitespace().map(str::to_lowercase).collect();
            let named = files::kept(&self.files, value, VIEW_MOST, |path, _| {
                let name = path.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
                words.iter().all(|word| name.contains(word.as_str()))
            });
            found.extend(named.into_iter().map(|(path, folder)| Self::file_found(&path, folder)));
        } else {
            let hits = self.contained(query, &[], |_| true);
            found.extend(hits.into_iter().map(|hit| hit.accessory(field.title())));
        }
        if found.len() == 1 {
            found.push(Found::new(format!("沒有{}符合「{value}」的檔案", field.title()), Target::Header));
        }
        found
    }

    /// What the root finds of one kind.
    fn narrowed(&self, filter: &kinds::Filter, rest: &str) -> Vec<Found> {
        let typed = rest.trim().to_lowercase();
        let mut found = vec![Found::header(filter.title)];
        match filter.kind {
            kinds::Kind::Apps => {
                let mut apps: Vec<(Option<u8>, &str, usize)> = self
                    .apps
                    .iter()
                    .enumerate()
                    .map(|(index, app)| {
                        let key = format!("app:{}", app.id);
                        (score(&typed, &app.name, &app.words, self.alias(&key)), app.name.as_str(), index)
                    })
                    .filter(|(score, ..)| typed.is_empty() || score.is_some())
                    .collect();
                apps.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
                found.extend(apps.into_iter().take(VIEW_MOST).map(|(_, _, index)| {
                    let app = &self.apps[index];
                    Found::new(&app.name, Target::App(index)).subtitle(&app.detail).accessory("應用程式")
                }));
            }
            kinds::Kind::Commands => found.extend(
                COMMANDS
                    .iter()
                    .filter(|command| typed.is_empty() || score(&typed, command.title, command.words, None).is_some())
                    .map(Self::command_found),
            ),
            _ => {
                found.extend(
                    files::kept(&self.files, &typed, VIEW_MOST, |path, folder| filter.keeps(path, folder))
                        .into_iter()
                        .map(|(path, folder)| Self::file_found(&path, folder)),
                );
                // And those of the kind whose words hold it, as Spotlight's `kind:pdf invoice`.
                let contained = self.contained(rest, &found, |path| filter.keeps(path, false));
                found.extend(contained);
            }
        }
        if found.len() == 1 {
            found.push(Found::new(format!("沒有{}符合「{}」", filter.title, rest.trim()), Target::Header));
        }
        found
    }

    /// `200 eur in usd`: the amount in the other currency, from the rates kept, which are asked
    /// for again on a thread of their own when there are none or they are old.
    fn money(&self, query: &str) -> Option<Found> {
        let (amount, from, to) = calc::currency(query)?;
        let rates = self.rates.lock().unwrap();
        if rates.as_ref().is_none_or(rates::Rates::stale) && !self.fetching.swap(true, Ordering::SeqCst) {
            let (kept, fetching, ui) = (self.rates.clone(), self.fetching.clone(), self.ui.clone());
            std::thread::spawn(move || {
                if let Some(rates) = rates::fetch() {
                    *kept.lock().unwrap() = Some(rates);
                    let _ = ui.upgrade_in_event_loop(|launcher| launcher.invoke_refresh());
                }
                fetching.store(false, Ordering::SeqCst);
            });
        }
        let rates = rates.as_ref()?;
        let value = rates.convert(amount, &from, &to)?;
        let one = rates.convert(1.0, &from, &to)?;
        let result = format!("{} {to}", calc::format((value * 100.0).round() / 100.0));
        Some(
            Found::new(result.clone(), Target::Answer(result))
                .subtitle(format!("1 {from} = {} {to}（{}）", calc::format((one * 1e4).round() / 1e4), rates.day()))
                .glyph("$")
                .accessory("貨幣換算"),
        )
    }

    fn file_found(path: &Path, folder: bool) -> Found {
        let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        let place = path.parent().map(tilde).unwrap_or_default();
        let mut found = Found::new(name, Target::File(path.to_path_buf())).subtitle(place);
        found.icon = Some(file_icon(path, folder).join("\n"));
        found
    }

    /// What a view lists for what was typed.
    fn view_items(&mut self, query: &str) -> Vec<Found> {
        let typed = query.trim().to_lowercase();
        let matches = |text: &str| typed.is_empty() || text.to_lowercase().contains(&typed);
        match self.view {
            View::Root => self.root(query),
            // Every application, as icons, by name; typing finds them as the root does.
            View::Apps => {
                let mut apps: Vec<(u8, usize)> = (0..self.apps.len())
                    .filter_map(|index| {
                        let app = &self.apps[index];
                        let key = format!("app:{}", app.id);
                        let score = if typed.is_empty() {
                            Some(0)
                        } else {
                            score(&typed, &app.name, &app.words, self.alias(&key))
                        };
                        score.map(|score| (score, index))
                    })
                    .collect();
                apps.sort_by_cached_key(|&(score, index)| (score, self.apps[index].name.to_lowercase()));
                apps.into_iter()
                    .map(|(_, index)| Found::new(&self.apps[index].name, Target::App(index)).kind("cell"))
                    .collect()
            }
            View::Commands => COMMANDS
                .iter()
                .filter(|command| typed.is_empty() || score(&typed, command.title, command.words, None).is_some())
                .map(Self::command_found)
                .collect(),
            View::Clipboard => self
                .clipboard
                .iter()
                .enumerate()
                .filter(|(_, copied)| matches(&copied.text))
                .take(VIEW_MOST)
                .map(|(index, copied)| {
                    Found::new(first_line(&copied.text), Target::Copied(index))
                        .icon(Some(copied_kind(copied).1))
                })
                .collect(),
            View::Emoji => {
                let languages = self.languages.clone();
                let emoji = self.emoji.get_or_insert_with(|| emoji::load(&languages));
                emoji
                    .iter()
                    .filter(|emoji| {
                        typed.is_empty()
                            || emoji.words.iter().any(|word| word.to_lowercase().contains(&typed))
                    })
                    .take(EMOJI_MOST)
                    .map(|emoji| {
                        let name = emoji.words.first().cloned().unwrap_or_default();
                        Found::new(name, Target::Emoji(emoji.glyph.clone())).glyph(&emoji.glyph).kind("cell")
                    })
                    .collect()
            }
            View::Files => {
                if typed.is_empty() {
                    return Vec::new();
                }
                files::matching(&self.files, &typed, VIEW_MOST)
                    .into_iter()
                    .map(|(path, folder)| Self::file_found(&path, folder))
                    .collect()
            }
            View::Snippets => self.snippet_items(&typed, &matches),
            View::Quicklinks => self
                .store
                .quicklinks()
                .iter()
                .enumerate()
                .filter(|(_, link)| matches(&link.name) || matches(&link.url) || matches(&link.keyword))
                .map(|(index, link)| {
                    Found::new(&link.name, Target::Quicklink(index, None))
                        .subtitle(&link.url)
                        .accessory(&link.keyword)
                        .icon(Some("web-browser".into()))
                })
                .collect(),
            View::Notes => self.note_items(&typed, &matches),
            View::Windows => self
                .windows
                .iter()
                .enumerate()
                .filter(|(_, (app_id, title))| matches(title) || matches(app_id))
                .map(|(index, (app_id, title))| {
                    let app = self.app_for(app_id);
                    let name =
                        app.map(|index| self.apps[index].name.clone()).unwrap_or_else(|| app_id.clone());
                    let mut found = Found::new(
                        if title.is_empty() { name.clone() } else { title.clone() },
                        Target::Window(index, app_id.clone()),
                    )
                    .subtitle(name);
                    // An application's own icon, drawn in `items`.
                    found.icon = app.map(|index| format!("app:{index}"));
                    found
                })
                .collect(),
        }
    }

    /// The snippets view's items: the snippets that match, or a row to make the first.
    fn snippet_items(&self, typed: &str, matches: &dyn Fn(&str) -> bool) -> Vec<Found> {
        let mut found: Vec<Found> = self
            .store
            .snippets
            .iter()
            .enumerate()
            .filter(|(_, snippet)| {
                matches(&snippet.name) || matches(&snippet.text) || matches(&snippet.keyword)
            })
            .map(|(index, snippet)| {
                Found::new(&snippet.name, Target::Snippet(index))
                    .subtitle(first_line(&snippet.text))
                    .accessory(&snippet.keyword)
                    .icon(Some("text-editor".into()))
            })
            .collect();
        if found.is_empty() && typed.is_empty() {
            found.push(
                Found::new("建立文字片段", Target::Create(Does::NewSnippet))
                    .icon(Some("text-editor".into())),
            );
        }
        found
    }

    /// The notes view's items: the notes that match, or a row to write the first.
    fn note_items(&self, typed: &str, matches: &dyn Fn(&str) -> bool) -> Vec<Found> {
        let mut found: Vec<Found> = self
            .store
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| matches(&note.text))
            .map(|(index, note)| {
                Found::new(first_line(&note.text), Target::Note(index))
                    .accessory(ago(note.changed))
                    .icon(Some("x-office-document".into()))
            })
            .collect();
        if found.is_empty() && typed.is_empty() {
            found.push(
                Found::new("新增筆記", Target::Create(Does::NewNote))
                    .icon(Some("x-office-document".into())),
            );
        }
        found
    }

    /// The application a window belongs to, by its application ID.
    fn app_for(&self, app_id: &str) -> Option<usize> {
        let wanted = app_id.to_lowercase();
        self.apps.iter().position(|app| {
            let id = app.id.trim_end_matches(".desktop").to_lowercase();
            id == wanted
                || id.ends_with(&format!(".{wanted}"))
                || app.exec.split_whitespace().next().is_some_and(|exec| exec.ends_with(&wanted))
        })
    }

    /// Lays the found items out, and gives them to the window.
    fn show(&mut self) {
        let ui = self.ui();
        if let Some(form) = self.form.clone() {
            return self.show_form(&ui, &form);
        }
        if ui.get_form() {
            ui.set_form(false);
            ui.invoke_focus_field();
        }
        let query = ui.get_query().to_string();
        self.found = self.view_items(&query);
        let detail = self.lists_beside_detail();
        let width = if detail { LIST_WITH_DETAIL } else { WIDTH } - 2.0 * INSET;
        let cell = width / COLUMNS as f32;

        let mut items = Vec::with_capacity(self.found.len());
        let (mut y, mut column) = (INSET, 0);
        for index in 0..self.found.len() {
            let (kind, height) = match self.found[index].kind {
                "header" => ("header", HEADER),
                "answer" => ("answer", ANSWER),
                "cell" => ("cell", CELL),
                _ => ("row", ROW),
            };
            let x = if kind == "cell" { INSET + column as f32 * cell } else { INSET };
            let icon = match self.found[index].icon.clone() {
                Some(app) if app.starts_with("app:") => match app[4..].parse() {
                    Ok(app) => self.app_image(app),
                    Err(_) => self.no_icon.clone(),
                },
                Some(names) => self.image(&names.lines().map(String::from).collect::<Vec<_>>()),
                None => match self.found[index].target {
                    Target::App(app) => self.app_image(app),
                    _ => Image::default(),
                },
            };
            let found = &self.found[index];
            let part = found.part.unwrap_or_default();
            // At the root the group's header says what each is.
            let accessory = if self.view == View::Root { "" } else { found.accessory.as_str() };
            items.push(Item {
                kind: kind.into(),
                title: found.title.clone().into(),
                subtitle: found.subtitle.clone().into(),
                accessory: accessory.into(),
                icon,
                glyph: found.glyph.clone().into(),
                framed: found.part.is_some(),
                part_x: part[0],
                part_y: part[1],
                part_w: part[2] - part[0],
                part_h: part[3] - part[1],
                x,
                y,
                width: if kind == "cell" { cell } else { width },
                height,
            });
            if kind == "cell" {
                column += 1;
                if column == COLUMNS || index + 1 == self.found.len() {
                    column = 0;
                    y += CELL;
                }
            } else {
                y += height + if kind == "answer" { 4.0 } else { 0.0 };
            }
        }
        ui.set_items(ModelRc::from(Rc::new(VecModel::from(items))));
        ui.set_content_height(y + INSET);
        ui.set_fixed(self.view != View::Root);
        let current =
            self.found.iter().position(|found| !matches!(found.target, Target::Header)).unwrap_or(0);
        ui.set_current(current as i32);
        self.chose(current);
    }

    fn show_form(&self, ui: &Launcher, form: &Form) {
        ui.set_form(true);
        ui.set_form_error("".into());
        ui.set_actions(ModelRc::default());
        let (title, name, text, key, multiline) = match form {
            Form::Snippet(index) => {
                let snippet =
                    index.and_then(|index| self.store.snippets.get(index)).cloned().unwrap_or_default();
                ui.set_name_field(snippet.name.into());
                ui.set_text_field(snippet.text.into());
                ui.set_key_field(snippet.keyword.into());
                (
                    if index.is_some() { "編輯文字片段" } else { "建立文字片段" },
                    "名稱",
                    "內容",
                    "關鍵字",
                    true,
                )
            }
            Form::Quicklink(index) => {
                let link =
                    index.and_then(|index| self.store.quicklinks().get(index).cloned()).unwrap_or_default();
                ui.set_name_field(link.name.into());
                ui.set_text_field(link.url.into());
                ui.set_key_field(link.keyword.into());
                (
                    if index.is_some() { "編輯快速連結" } else { "建立快速連結" },
                    "名稱",
                    "網址",
                    "關鍵字",
                    false,
                )
            }
            Form::Note(index) => {
                let note = index.and_then(|index| self.store.notes.get(index)).cloned().unwrap_or_default();
                ui.set_name_field("".into());
                ui.set_text_field(note.text.into());
                ui.set_key_field("".into());
                (if index.is_some() { "編輯筆記" } else { "新增筆記" }, "", "內容", "", true)
            }
            Form::Alias(key) => {
                ui.set_name_field(self.alias(key).unwrap_or_default().into());
                ui.set_text_field("".into());
                ui.set_key_field("".into());
                ("設定別名", "別名", "", "", false)
            }
        };
        ui.set_form_title(title.into());
        ui.set_name_label(name.into());
        ui.set_text_label(text.into());
        ui.set_key_label(key.into());
        ui.set_text_multiline(multiline);
    }

    /// The item in hand changed: shows what it holds and what can be done to it.
    /// Whether the list leaves room for what its items hold: not when it holds only a row
    /// to make the first of them.
    /// At the root, the preview of what is found leaves that room too.
    fn lists_beside_detail(&self) -> bool {
        (self.view == View::Root && !self.found.is_empty())
            || self
                .found
                .iter()
                .any(|found| matches!(found.target, Target::Copied(_) | Target::Snippet(_) | Target::Note(_)))
    }

    /// What Spotlight's preview says of an item found at the root under its name, the facts
    /// under that, and a picture file to show instead of its icon.
    fn preview(&self, index: usize) -> (String, Vec<Fact>, Option<PathBuf>) {
        let fact = |label: &str, value: String| Fact { label: label.into(), value: value.into() };
        let Some(found) = self.found.get(index) else {
            return Default::default();
        };
        match &found.target {
            Target::App(app) => {
                let app = &self.apps[*app];
                let mut facts = vec![fact("類型", "應用程式".into())];
                if let Some(program) = app.exec.split_whitespace().next() {
                    let program = program.rsplit('/').next().unwrap_or(program);
                    facts.push(fact("執行檔", program.into()));
                }
                let said = if app.detail.is_empty() { found.accessory.clone() } else { app.detail.clone() };
                (said, facts, None)
            }
            Target::File(path) => {
                let metadata = std::fs::metadata(path).ok();
                let folder = metadata.as_ref().is_some_and(std::fs::Metadata::is_dir);
                let content = if folder { "inode/directory".into() } else { sniff(path).0 };
                let kind =
                    if folder { "檔案夾".to_string() } else { gio::content_type_get_description(&content).to_string() };
                let mut facts = vec![fact("種類", kind.clone())];
                if let Some(metadata) = &metadata {
                    if !folder {
                        facts.push(fact("大小", glib::format_size(metadata.len()).to_string()));
                    }
                    let changed = metadata.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
                    if let Some(changed) = changed {
                        facts.push(fact("修改日期", date_time(changed.as_secs() as i64)));
                    }
                }
                facts.push(fact("位置", path.parent().map(tilde).unwrap_or_default()));
                // A picture is shown as itself, unless it is too large to load as one types.
                let picture = (!folder
                    && content.starts_with("image/")
                    && metadata.is_some_and(|metadata| metadata.len() < 32 << 20))
                .then(|| path.clone());
                (kind, facts, picture)
            }
            Target::Command(command) => {
                let mut facts = vec![fact("類型", "指令".into())];
                if command.does == Does::Suggestions {
                    let now = if self.store.no_suggestions { "關閉" } else { "開啟" };
                    facts.push(fact("目前", now.into()));
                }
                (found.accessory.clone(), facts, None)
            }
            Target::Quicklink(link, None) => {
                let url = self.store.quicklinks().get(*link).map(|link| link.url.clone()).unwrap_or_default();
                (url, vec![fact("類型", "快速連結".into())], None)
            }
            Target::Answer(_) if found.accessory == "貨幣換算" => {
                (found.subtitle.clone(), vec![fact("匯率來源", "ExchangeRate-API".into())], None)
            }
            _ => (found.subtitle.clone(), Vec::new(), None),
        }
    }

    /// Moves the item in hand to the first of the next group, or going up, of the one
    /// before, as Spotlight's ⌘↓ and ⌘↑.
    fn jump(&mut self, direction: i32) {
        let header = |index: usize| matches!(self.found[index].target, Target::Header);
        let firsts: Vec<usize> =
            (0..self.found.len()).filter(|&index| !header(index) && (index == 0 || header(index - 1))).collect();
        let current = self.ui().get_current() as usize;
        let next = if direction > 0 {
            firsts.iter().find(|&&first| first > current)
        } else {
            firsts.iter().rev().find(|&&first| first < current)
        };
        if let Some(&next) = next {
            self.ui().set_current(next as i32);
            self.chose(next);
        }
    }

    fn chose(&mut self, index: usize) {
        let ui = self.ui();
        self.confirming = false;
        ui.set_actions_open(false);
        // A definition is read as text beside the list, as what was copied is.
        let previewing = self.view == View::Root
            && self
                .found
                .get(index)
                .is_some_and(|found| !matches!(found.target, Target::Header | Target::Definition(_)));
        let (said, preview_facts, preview_picture) =
            if previewing { self.preview(index) } else { Default::default() };
        ui.set_previewing(previewing);
        let (completion, hint) = match self.found.get(index).filter(|_| previewing) {
            Some(found) => complete(&ui.get_query(), &found.title, &found.accessory),
            None => Default::default(),
        };
        ui.set_completion(completion.into());
        ui.set_hint(hint.into());
        if previewing {
            let item = ui.get_items().row_data(index).unwrap_or_default();
            ui.set_field_icon(item.icon.clone());
            ui.set_preview(item);
            ui.set_preview_said(said.into());
        }
        let text = match self.found.get(index).map(|found| &found.target) {
            Some(Target::File(path)) if previewing => text_start(path),
            _ => String::new(),
        };
        ui.set_look_text(text.into());
        let facts = match self.found.get(index).map(|found| &found.target) {
            Some(Target::Copied(copied)) => self.clipboard.get(*copied).map_or_else(Vec::new, |copied| {
                let fact = |label: &str, value: String| Fact { label: label.into(), value: value.into() };
                let mut facts = vec![fact("類型", copied_kind(copied).0.into())];
                if copied.files.len() > 1 {
                    facts.push(fact("項目", calc::format(copied.files.len() as f64)));
                } else if copied.files.is_empty() && copied.picture.is_none() {
                    facts.push(fact("字元", calc::format(copied.text.chars().count() as f64)));
                }
                facts.push(fact("複製時間", date_time(copied.at)));
                facts
            }),
            _ => preview_facts,
        };
        ui.set_facts(ModelRc::from(Rc::new(VecModel::from(facts))));
        let picture = match self.found.get(index).map(|found| &found.target) {
            Some(Target::Copied(copied)) => {
                self.clipboard.get(*copied).and_then(|copied| copied.picture.clone())
            }
            _ => preview_picture,
        };
        ui.set_detail_picture(picture.and_then(|path| slint::Image::load_from_path(&path).ok()).unwrap_or_default());
        let detail = match self.found.get(index).map(|found| &found.target) {
            Some(Target::Copied(copied)) => self.clipboard.get(*copied).map(|copied| copied.text.clone()),
            Some(Target::Snippet(snippet)) => {
                self.store.snippets.get(*snippet).map(|snippet| snippet.text.clone())
            }
            Some(Target::Note(note)) => self.store.notes.get(*note).map(|note| note.text.clone()),
            Some(Target::Definition(meaning)) => Some(meaning.clone()),
            Some(Target::Emoji(_)) => self.found.get(index).map(|found| found.title.clone()),
            _ => None,
        };
        // An emoji's name is said in the footer, where the grid has no room for it.
        if self.view == View::Emoji {
            ui.set_detail("".into());
            ui.set_status(detail.unwrap_or_default().into());
        } else {
            ui.set_status("".into());
            ui.set_detail(detail.unwrap_or_default().into());
            if self.lists_beside_detail() && !previewing && ui.get_detail().is_empty() {
                // Keeps the list as narrow as it was laid out.
                ui.set_detail(" ".into());
            }
        }
        let actions = self.actions(index);
        ui.set_primary(actions.first().map(|(title, _, _)| title.as_str()).unwrap_or_default().into());
        let acts: Vec<Act> = actions
            .iter()
            .map(|(title, keys, _)| Act { title: title.into(), keys: (*keys).into(), danger: false })
            .collect();
        ui.set_actions(ModelRc::from(Rc::new(VecModel::from(acts))));
    }

    /// What can be done to an item, the first by Return and the second by Ctrl+Return.
    fn actions(&self, index: usize) -> Vec<(String, &'static str, Action)> {
        let Some(found) = self.found.get(index) else {
            return Vec::new();
        };
        let named = |title: &str| title.to_string();
        let alias = |key: String| (named("設定別名"), "", Action::Alias(key));
        match &found.target {
            Target::Header => Vec::new(),
            Target::App(app) => {
                vec![(named("開啟"), "↵", Action::Open), alias(format!("app:{}", self.apps[*app].id))]
            }
            Target::Command(command) => {
                let title = match command.does {
                    Does::Open(_) | Does::SearchMenus => "開啟",
                    _ => "執行",
                };
                vec![(named(title), "↵", Action::Open), alias(format!("cmd:{}", command.id))]
            }
            Target::Answer(result) => vec![
                (named("複製答案"), "↵", Action::Copy(result.clone())),
                (named("貼上答案"), "Ctrl ↵", Action::Paste(result.clone())),
            ],
            Target::File(path) => vec![
                (named("開啟"), "↵", Action::Open),
                (named("在「檔案」中顯示"), "Ctrl ↵", Action::ShowInFiles(path.clone())),
                (named("複製路徑"), "", Action::Copy(path.display().to_string())),
                (named("移到垃圾桶"), "", Action::Trash(path.clone())),
            ],
            Target::Copied(copied) => {
                vec![
                    (named("貼上"), "↵", Action::PasteCopied(*copied)),
                    (named("複製"), "Ctrl ↵", Action::CopyCopied(*copied)),
                    (named("從紀錄中移除"), "", Action::Forget(*copied)),
                    (named("清除剪貼簿紀錄"), "", Action::ClearClipboard),
                ]
            }
            Target::Emoji(glyph) => vec![
                (named("貼上"), "↵", Action::Paste(glyph.clone())),
                (named("複製"), "Ctrl ↵", Action::Copy(glyph.clone())),
            ],
            Target::Snippet(snippet) => {
                let text =
                    self.store.snippets.get(*snippet).map(|snippet| snippet.text.clone()).unwrap_or_default();
                let text =
                    expand_placeholders(&text, self.clipboard.iter().find(|copied| copied.files.is_empty() && copied.picture.is_none()).map(|copied| copied.text.as_str()));
                vec![
                    (named("貼上"), "↵", Action::Paste(text.clone())),
                    (named("複製"), "Ctrl ↵", Action::Copy(text)),
                    (named("編輯"), "", Action::Edit),
                    (named("建立文字片段"), "", Action::Create(Does::NewSnippet)),
                    (named("刪除"), "", Action::Delete),
                ]
            }
            Target::Quicklink(link, query) => {
                let mut actions = vec![(named("開啟"), "↵", Action::Open)];
                if query.is_none() {
                    let name =
                        self.store.quicklinks().get(*link).map(|link| link.name.clone()).unwrap_or_default();
                    actions.push(alias(format!("link:{name}")));
                    actions.push((named("編輯"), "", Action::Edit));
                    actions.push((named("建立快速連結"), "", Action::Create(Does::NewQuicklink)));
                    actions.push((named("刪除"), "", Action::Delete));
                }
                actions
            }
            Target::Note(note) => {
                let text = self.store.notes.get(*note).map(|note| note.text.clone()).unwrap_or_default();
                vec![
                    (named("編輯"), "↵", Action::Edit),
                    (named("複製"), "Ctrl ↵", Action::Copy(text)),
                    (named("新增筆記"), "", Action::Create(Does::NewNote)),
                    (named("刪除"), "", Action::Delete),
                ]
            }
            Target::Window(..) => vec![(named("切換"), "↵", Action::Open)],
            Target::Definition(meaning) => vec![(named("複製定義"), "↵", Action::Copy(meaning.clone()))],
            Target::Url(_) | Target::SearchFiles(_) | Target::SearchMenus(_) => {
                vec![(named("開啟"), "↵", Action::Open)]
            }
            Target::Narrow(_) => vec![(named("篩選"), "↵", Action::Open)],
            Target::Create(does) => vec![(named("建立"), "↵", Action::Create(*does))],
        }
    }

    fn quit() {
        let _ = slint::quit_event_loop();
    }

    /// Opens one of the launcher's own views.
    fn open_view(&mut self, view: View) {
        let ui = self.ui();
        if self.view == View::Root {
            self.root_query = ui.get_query().to_string();
        }
        self.view = view;
        self.form = None;
        if view == View::Windows {
            self.windows = msg("windows")
                .unwrap_or_default()
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .map(|(app_id, title)| (app_id.to_string(), title.to_string()))
                .collect();
        }
        if view == View::Clipboard {
            self.clipboard = store::clipboard();
        }
        let title = commands::opening(view).map(|command| command.title).unwrap_or_default();
        ui.set_view_title(title.into());
        ui.set_placeholder(
            match view {
                View::Apps => "搜尋應用程式",
                View::Commands => "搜尋指令",
                View::Emoji => "搜尋表情符號",
                View::Files => "檔案名稱",
                _ => "搜尋",
            }
            .into(),
        );
        ui.set_query("".into());
        self.show();
    }

    fn back(&mut self) {
        let ui = self.ui();
        if self.form.take().is_some() {
            return self.show();
        }
        self.view = View::Root;
        ui.set_view_title("".into());
        ui.set_placeholder("搜尋".into());
        ui.set_query(self.root_query.clone().into());
        self.show();
    }

    fn open_form(&mut self, form: Form) {
        self.form = Some(form);
        self.show();
    }

    fn run_command(&mut self, command: &'static Command) {
        self.store.used(&format!("cmd:{}", command.id));
        match command.does {
            Does::Run(arguments) => {
                spawn(arguments[0], &arguments[1..]);
                Self::quit();
            }
            Does::Message(message) => {
                msg(message);
                Self::quit();
            }
            Does::Window(action) => {
                msg(&format!("after-launcher window {action}"));
                Self::quit();
            }
            Does::Open(view) => self.open_view(view),
            Does::DarkMode => {
                let dark = std::process::Command::new("gsettings")
                    .args(["get", "org.gnome.desktop.interface", "color-scheme"])
                    .output()
                    .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains("dark"));
                let scheme = if dark { "default" } else { "prefer-dark" };
                spawn("gsettings", &["set", "org.gnome.desktop.interface", "color-scheme", scheme]);
                Self::quit();
            }
            Does::Suggestions => {
                self.store.no_suggestions = !self.store.no_suggestions;
                self.store.save();
                Self::quit();
            }
            Does::ClearSearches => {
                self.store.recent.clear();
                self.store.save();
                self.recalled = 0;
                Self::quit();
            }
            Does::ClearClipboard => {
                self.clipboard = store::clipboard();
                self.ask("清除剪貼簿紀錄");
            }
            Does::SearchMenus => {
                msg("after-launcher menu-search ");
                Self::quit();
            }
            Does::NewSnippet => self.open_form(Form::Snippet(None)),
            Does::NewQuicklink => self.open_form(Form::Quicklink(None)),
            Does::NewNote => self.open_form(Form::Note(None)),
        }
    }

    /// Asks in the action panel before doing what cannot be undone: deleting the item in
    /// hand, or for anything else, forgetting what was copied.
    fn ask(&mut self, title: &str) {
        let ui = self.ui();
        self.confirming = true;
        let danger = Act { title: title.into(), keys: "↵".into(), danger: true };
        let cancel = Act { title: "取消".into(), keys: "Esc".into(), danger: false };
        ui.set_actions(ModelRc::from(Rc::new(VecModel::from(vec![danger, cancel]))));
        ui.set_action_current(0);
        ui.set_actions_open(true);
    }

    /// Does one of the item in hand's actions.
    fn act(&mut self, index: usize) {
        let ui = self.ui();
        let current = ui.get_current() as usize;
        if self.confirming {
            self.confirming = false;
            ui.set_actions_open(false);
            if index != 0 {
                return self.chose(current);
            }
            let deleting = self.found.get(current).map(|found| found.target.clone()).filter(|target| {
                matches!(target, Target::Snippet(_) | Target::Quicklink(..) | Target::Note(_))
            });
            match deleting {
                Some(target) => self.delete(&target),
                None => {
                    store::set_clipboard(&[]);
                    self.clipboard.clear();
                }
            }
            return self.show();
        }
        let Some((_, _, action)) = self.actions(current).into_iter().nth(index) else {
            return;
        };
        ui.set_actions_open(false);
        let query = ui.get_query();
        let target = self.found[current].target.clone();
        // A kind chosen from `/`'s list is only half a search; what it finds is kept.
        if self.view == View::Root && !query.trim().is_empty() && !matches!(target, Target::Narrow(_)) {
            self.store.searched(query.trim());
        }
        match action {
            Action::Open => self.open_target(&target),
            Action::Copy(text) => {
                copy(&text);
                Self::quit();
            }
            Action::Paste(text) => {
                self.count(&target);
                paste(&text);
                Self::quit();
            }
            Action::CopyCopied(index) => {
                if let Some(copied) = self.clipboard.get(index) {
                    copy_again(copied);
                }
                Self::quit();
            }
            Action::PasteCopied(index) => {
                if let Some(copied) = self.clipboard.get(index) {
                    copy_again(copied);
                    msg("after-launcher paste");
                }
                Self::quit();
            }
            Action::ShowInFiles(path) => {
                show_in_files(&path);
                Self::quit();
            }
            Action::Trash(path) => {
                if let Err(err) = gio::File::for_path(&path).trash(gio::Cancellable::NONE) {
                    eprintln!("{}: {err}", path.display());
                }
                self.show();
            }
            Action::Edit => match target {
                Target::Snippet(index) => self.open_form(Form::Snippet(Some(index))),
                Target::Quicklink(index, _) => self.open_form(Form::Quicklink(Some(index))),
                Target::Note(index) => self.open_form(Form::Note(Some(index))),
                _ => {}
            },
            Action::Delete => {
                let title = format!("刪除「{}」", self.found[current].title);
                self.ask(&title);
            }
            Action::Forget(index) => {
                self.clipboard = store::clipboard();
                if index < self.clipboard.len() {
                    self.clipboard.remove(index);
                    store::set_clipboard(&self.clipboard);
                }
                self.show();
            }
            Action::ClearClipboard => self.ask("清除剪貼簿紀錄"),
            Action::Alias(key) => self.open_form(Form::Alias(key)),
            Action::Create(does) => match does {
                Does::NewSnippet => self.open_form(Form::Snippet(None)),
                Does::NewQuicklink => self.open_form(Form::Quicklink(None)),
                Does::NewNote => self.open_form(Form::Note(None)),
                _ => {}
            },
        }
    }

    fn delete(&mut self, target: &Target) {
        match *target {
            Target::Snippet(index) if index < self.store.snippets.len() => {
                self.store.snippets.remove(index);
            }
            Target::Quicklink(index, _) => {
                let mut links = self.store.quicklinks();
                if index < links.len() {
                    links.remove(index);
                }
                self.store.quicklinks = Some(links);
            }
            Target::Note(index) if index < self.store.notes.len() => {
                self.store.notes.remove(index);
            }
            _ => return,
        }
        self.store.save();
    }

    /// Counts a use of what can be found again, so it comes first next time.
    fn count(&mut self, target: &Target) {
        let key = match target {
            Target::App(index) => format!("app:{}", self.apps[*index].id),
            Target::Quicklink(index, _) => {
                format!(
                    "link:{}",
                    self.store.quicklinks().get(*index).map(|link| link.name.clone()).unwrap_or_default()
                )
            }
            _ => return,
        };
        self.store.used(&key);
    }

    /// The first action of most things: opening it.
    fn open_target(&mut self, target: &Target) {
        match target {
            Target::App(index) => {
                self.count(target);
                // As the app grid starts it: field codes, quoting and Terminal=true are GIO's.
                let id = &self.apps[*index].id;
                match gio::DesktopAppInfo::new(id) {
                    Some(app) => {
                        if let Err(err) = app.launch(&[], gio::AppLaunchContext::NONE) {
                            eprintln!("{id}: {err}");
                        }
                    }
                    None => eprintln!("{id}: no desktop entry"),
                }
                Self::quit();
            }
            Target::Command(command) => self.run_command(command),
            Target::File(path) => {
                open(&path.display().to_string());
                Self::quit();
            }
            Target::Quicklink(index, query) => {
                let Some(link) = self.store.quicklinks().get(*index).cloned() else {
                    return;
                };
                match query {
                    Some(query) => {
                        self.count(target);
                        let escaped = glib::Uri::escape_string(query, None, false);
                        open(&link.url.replace("{query}", &escaped));
                        Self::quit();
                    }
                    // One that takes a query waits for it: its keyword is typed for it.
                    None if link.url.contains("{query}") => {
                        let ui = self.ui();
                        if self.view != View::Root {
                            self.back();
                        }
                        let keyword =
                            if link.keyword.is_empty() { link.name } else { link.keyword };
                        ui.set_query(format!("{keyword} ").into());
                        self.show();
                    }
                    None => {
                        self.count(target);
                        open(&link.url);
                        Self::quit();
                    }
                }
            }
            Target::Window(index, app_id) => {
                msg(&format!("after-launcher focus {index} {app_id}"));
                Self::quit();
            }
            Target::Url(url) => {
                open(url);
                Self::quit();
            }
            Target::SearchMenus(query) => {
                msg(&format!("after-launcher menu-search {query}"));
                Self::quit();
            }
            Target::SearchFiles(query) => {
                let query = query.clone();
                self.open_view(View::Files);
                self.ui().set_query(query.into());
                self.show();
            }
            Target::Narrow(filter) => {
                self.ui().set_query(format!("/{} ", filter.name).into());
                self.show();
            }
            _ => {}
        }
    }

    /// Return or a click on an item: its first action.
    fn activate(&mut self, index: usize) {
        self.ui().set_current(index as i32);
        if self.found.get(index).is_some_and(|found| !matches!(found.target, Target::Header)) {
            self.act(0);
        }
    }

    /// Tab on a row that can be searched within, as Spotlight's Tab after an app's name: a
    /// list of the launcher's own, or a kind, opened to type into; false when Tab is to move.
    fn scope(&mut self, index: usize) -> bool {
        match self.found.get(index).map(|found| &found.target) {
            Some(Target::Command(command)) => match command.does {
                Does::Open(view) => {
                    self.open_view(view);
                    true
                }
                _ => false,
            },
            Some(Target::Narrow(_)) => {
                self.act(0);
                true
            }
            _ => false,
        }
    }

    /// ↑ in the empty field brings back the last search, as Spotlight's, and ↑ again on the
    /// first of what it found the one before; false when ↑ is to move instead.
    fn recall(&mut self) -> bool {
        let ui = self.ui();
        let query = ui.get_query();
        let recalling = self.recalled > 0 && self.store.recent.get(self.recalled - 1).is_some_and(|kept| kept == query.as_str());
        let first = self.found.iter().position(|found| !matches!(found.target, Target::Header));
        let on_first = first.is_none_or(|first| ui.get_current() as usize <= first);
        if self.view != View::Root || !(query.is_empty() || (recalling && on_first)) {
            return false;
        }
        let next = if recalling { self.recalled } else { 0 };
        let Some(text) = self.store.recent.get(next).cloned() else {
            return recalling;
        };
        self.recalled = next + 1;
        ui.set_query(text.as_str().into());
        self.ask_suggestions(&text);
        self.show();
        true
    }

    /// Moves the item in hand: by rows in a list, and in a grid by columns too.
    fn step(&mut self, columns: i32, rows: i32) {
        let ui = self.ui();
        let count = self.found.len() as i32;
        if count == 0 {
            return;
        }
        let current = ui.get_current();
        let grid = self.found.iter().any(|found| found.kind == "cell");
        let mut next = if grid { current + columns + rows * COLUMNS as i32 } else { current + rows };
        next = next.clamp(0, count - 1);
        // Headers are passed over.
        let direction = if rows < 0 || columns < 0 { -1 } else { 1 };
        while next >= 0 && next < count && matches!(self.found[next as usize].target, Target::Header) {
            next += direction;
        }
        if next < 0 || next >= count {
            return;
        }
        ui.set_current(next);
        self.chose(next as usize);
    }

    fn save_form(&mut self) {
        let ui = self.ui();
        let Some(form) = self.form.clone() else {
            return;
        };
        let name = ui.get_name_field().trim().to_string();
        let text = ui.get_text_field().to_string();
        let key = ui.get_key_field().trim().to_string();
        let missing = |what: &str| ui.set_form_error(format!("請輸入{what}").into());
        match form {
            Form::Snippet(index) => {
                if name.is_empty() {
                    return missing("名稱");
                }
                if text.trim().is_empty() {
                    return missing("內容");
                }
                let snippet = store::Snippet { name, text, keyword: key };
                match index {
                    Some(index) if index < self.store.snippets.len() => self.store.snippets[index] = snippet,
                    _ => self.store.snippets.push(snippet),
                }
                self.view = View::Snippets;
            }
            Form::Quicklink(index) => {
                if name.is_empty() {
                    return missing("名稱");
                }
                let url = text.trim().to_string();
                if !url.contains("://") {
                    return ui.set_form_error("網址要以 https:// 這類開頭".into());
                }
                let mut links = self.store.quicklinks();
                let link = store::Quicklink { name, url, keyword: key };
                match index {
                    Some(index) if index < links.len() => links[index] = link,
                    _ => links.push(link),
                }
                self.store.quicklinks = Some(links);
                self.view = View::Quicklinks;
            }
            Form::Note(index) => {
                if text.trim().is_empty() {
                    return missing("內容");
                }
                let note = store::Note { text, changed: store::now() };
                match index {
                    Some(index) if index < self.store.notes.len() => {
                        self.store.notes.remove(index);
                    }
                    _ => {}
                }
                // The latest first.
                self.store.notes.insert(0, note);
                self.view = View::Notes;
            }
            Form::Alias(key) => {
                if name.is_empty() {
                    self.store.aliases.remove(&key);
                } else {
                    self.store.aliases.insert(key, name);
                }
            }
        }
        self.store.save();
        self.form = None;
        let view = self.view;
        if view == View::Root {
            self.back();
        } else {
            let title = commands::opening(view).map(|command| command.title).unwrap_or_default();
            ui.set_view_title(title.into());
            ui.set_query("".into());
            self.show();
        }
    }
}

/// The view `--open=` names.
fn view_named(view: &str) -> Option<View> {
    match view {
        "apps" => Some(View::Apps),
        "commands" => Some(View::Commands),
        "clipboard" => Some(View::Clipboard),
        "emoji" => Some(View::Emoji),
        "files" => Some(View::Files),
        "snippets" => Some(View::Snippets),
        "quicklinks" => Some(View::Quicklinks),
        "notes" => Some(View::Notes),
        "windows" => Some(View::Windows),
        other => {
            eprintln!("--open: no view {other:?}");
            None
        }
    }
}

impl State {
    /// The apps and their icons looked up, and the files' index started.
    fn new(launcher: &Launcher, look: &apps::Look) -> Self {
        let themes: Vec<String> = look.icon_themes().into_iter().map(String::from).collect();
        let theme_names: Vec<&str> = themes.iter().map(String::as_str).collect();
        let no_icon = apps::find_icon(&apps::data_dirs(), &theme_names, apps::NO_ICON)
            .and_then(|path| Image::load_from_path(&path).ok())
            .unwrap_or_default();
        let weak = launcher.as_weak();
        let store = store::Store::load();
        let files = files::index(store.excluded.clone(), move || {
            let _ = weak.upgrade_in_event_loop(|launcher| launcher.invoke_refresh());
        });
        State {
            ui: launcher.as_weak(),
            apps: apps::applications(),
            themes,
            icons: HashMap::new(),
            no_icon,
            languages: apps::languages(),
            store,
            clipboard: Vec::new(),
            emoji: None,
            files,
            files_ready: false,
            windows: Vec::new(),
            view: View::Root,
            root_query: String::new(),
            found: Vec::new(),
            form: None,
            confirming: false,
            suggested: Arc::default(),
            contained: Arc::default(),
            asked: Arc::default(),
            rates: Arc::new(Mutex::new(rates::kept())),
            fetching: Arc::default(),
            recalled: 0,
        }
    }
}

/// The launcher dragged by its field or footer, or by its bottom edge to a height it keeps,
/// and a file found dragged out of it.
fn drags(launcher: &Launcher, state: &Rc<RefCell<State>>) {
    launcher.set_chosen_height(state.borrow().store.results_height.unwrap_or_default());
    let resizing = state.clone();
    launcher.on_resized(move |height| {
        let store = &mut resizing.borrow_mut().store;
        store.results_height = (height > 0.0).then_some(height);
        store.save();
    });
    let dragging = state.clone();
    launcher.on_drag_out(move |index| {
        let state = dragging.borrow();
        let found = usize::try_from(index).ok().and_then(|index| state.found.get(index));
        if let Some(Target::File(path)) = found.map(|found| &found.target) {
            // The compositor drags it from here, and closes the launcher as it goes.
            let _ = msg(&format!("drag-files\n{}", path.display()));
        }
    });
    let dragged = launcher.as_weak();
    launcher.on_start_drag(move || {
        use slint::winit_030::WinitWindowAccessor;
        if let Some(launcher) = dragged.upgrade() {
            // The compositor moves it from here, with the button that was pressed.
            let _ = launcher.window().with_winit_window(|window| {
                window.drag_window().inspect_err(|err| eprintln!("drag: {err}"))
            });
        }
    });
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.iter().any(|argument| argument == "--remember-clipboard") {
        store::remember_clipboard();
        return Ok(());
    }
    let search = arguments
        .iter()
        .find_map(|argument| argument.strip_prefix("--search="))
        .unwrap_or_default()
        .to_string();
    let open_view = arguments.iter().find_map(|argument| argument.strip_prefix("--open=")).and_then(view_named);

    let look = apps::Look::load();
    let launcher = Launcher::new()?;
    slint::set_xdg_app_id("nekoland-launcher")?;
    launcher.set_glass_opacity(look.glass_opacity);
    let state = Rc::new(RefCell::new(State::new(&launcher, &look)));

    macro_rules! on {
        ($connect:ident, |$state:ident $(, $argument:ident)*| $body:expr) => {{
            let state = state.clone();
            launcher.$connect(move |$($argument),*| {
                let mut $state = state.borrow_mut();
                $body
            });
        }};
    }
    on!(on_edited, |state, query| {
        if state.view == View::Root {
            state.ask_suggestions(&query);
        }
        state.show();
    });
    on!(on_move, |state, columns, rows| state.step(columns, rows));
    on!(on_activate, |state, index| state.activate(index as usize));
    on!(on_act, |state, index| state.act(index as usize));
    on!(on_chose, |state, index| state.chose(index as usize));
    on!(on_jump, |state, direction| state.jump(direction));
    // Ctrl+1 to 4, and the buttons beside the field, as Spotlight's ⌘1 to ⌘4: again goes back.
    on!(on_mode, |state, mode| {
        let view = [View::Apps, View::Files, View::Commands, View::Clipboard][mode.clamp(0, 3) as usize];
        if state.view == view {
            state.back();
        } else {
            state.open_view(view);
        }
    });
    let weak = launcher.as_weak();
    launcher.on_search_web(move || {
        if let Some(launcher) = weak.upgrade() {
            open(&web_search(&launcher.get_query()));
        }
        State::quit();
    });
    let recalling = state.clone();
    launcher.on_recall(move || recalling.borrow_mut().recall());
    let scoping = state.clone();
    launcher.on_scope(move |index| usize::try_from(index).is_ok_and(|index| scoping.borrow_mut().scope(index)));
    drags(&launcher, &state);
    on!(on_back, |state| state.back());
    on!(on_save_form, |state| state.save_form());
    on!(on_refresh, |state| {
        state.files_ready = true;
        // Files found while something was typed show up under it.
        if state.form.is_none() && matches!(state.view, View::Root | View::Files) {
            let current = state.ui().get_current();
            // Only a row in hand is kept in hand; a list of headers alone had none.
            let held = usize::try_from(current)
                .ok()
                .and_then(|index| state.found.get(index))
                .is_some_and(|found| !matches!(found.target, Target::Header));
            state.show();
            if held && current < state.found.len() as i32 && current != state.ui().get_current() {
                state.ui().set_current(current);
                state.chose(current as usize);
            }
        }
    });
    launcher.on_cancelled(|| {
        let _ = slint::quit_event_loop();
    });

    launcher.set_query(search.into());
    match open_view {
        Some(view) => state.borrow_mut().open_view(view),
        None => state.borrow_mut().show(),
    }
    launcher.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_start_with_the_query_come_first() {
        assert_eq!(score("ter", "Terminal", "foot", None), Some(2));
        assert_eq!(score("ter", "GNOME Terminal", "", None), Some(3));
        assert_eq!(score("ter", "Files", "terminal", None), Some(4));
        assert_eq!(score("ter", "Files", "", None), None);
        assert_eq!(score("ff", "Firefox", "", Some("ff")), Some(0));
    }

    #[test]
    fn the_field_completes_the_name_in_hand() {
        assert_eq!(complete("saf", "Safari", "應用程式"), ("ari".into(), " — 應用程式".into()));
        assert_eq!(complete("SAF", "Safari", ""), ("ari".into(), String::new()));
        assert_eq!(complete("終端", "終端機", "應用程式"), ("機".into(), " — 應用程式".into()));
        assert_eq!(complete("fire", "Files", "應用程式"), (String::new(), " — Files".into()));
        assert_eq!(complete("", "Files", "應用程式"), Default::default());
    }

    #[test]
    fn suggestions_are_read_from_googles_answer() {
        let answer = r#"["cat",["cat","cats","cat food"],[],{"google:suggesttype":[]}]"#;
        assert_eq!(parse_suggestions(answer), ["cat", "cats", "cat food"]);
        assert!(parse_suggestions("<html>").is_empty());
        assert!(parse_suggestions("[]").is_empty());
    }

    #[test]
    fn wordnet_senses_are_read_under_their_parts_of_speech() {
        let overview = "\nOverview of noun cat\n\nThe noun cat has 2 senses (first 1 from tagged texts)\n  \n\
            1. (18) cat, true cat -- (feline mammal usually having thick soft fur)\n\
            2. guy, cat, hombre -- (an informal term for a youth or man; \"a nice guy\")\n\n\
            Overview of verb cat\n\nThe verb cat has 1 sense (no senses from tagged texts)\n\
            1. cat -- (beat with a cat-o'-nine-tails)\n";
        assert_eq!(
            read_overview(overview).as_deref(),
            Some(
                "名詞\n1. feline mammal usually having thick soft fur\n\
                 2. an informal term for a youth or man; \"a nice guy\"\n\n動詞\n1. beat with a cat-o'-nine-tails"
            )
        );
        assert_eq!(read_overview(""), None);
        assert_eq!(define("-help"), None);
        assert_eq!(define("貓"), None);
    }

    #[test]
    fn snippets_fill_in_what_they_hold() {
        let text = expand_placeholders("{clipboard}!", Some("hi"));
        assert_eq!(text, "hi!");
        assert!(!expand_placeholders("{date}", None).contains('{'));
    }
}
