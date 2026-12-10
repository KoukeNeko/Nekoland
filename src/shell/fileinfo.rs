//! What the hover panel tells of a file, read on a thread, as FinderHover tells it on the
//! Mac: its kind and size, what its kind holds (a photo's camera and exposure, a video's
//! length and codec, an archive's files, a repository's branch, ...), its dates and
//! details, where it is, and the note kept with it.
//!
//! Formats with a common reader on Ubuntu are read with it when it is installed: exiftool
//! for photos, office documents and fonts, ffprobe for video and sound, pdfinfo, bsdtar for
//! archives and e-books, sqlite3, git and file. The rest are read here.

use std::{
    cell::Cell,
    ffi::{CString, OsStr, OsString},
    io::Read,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::UNIX_EPOCH,
};

use gio::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod samples;
pub use samples::{catalogue, plain_label, samples};

mod media;
mod documents;
mod formats;
mod code;

use media::*;
use documents::*;
use formats::*;
use code::*;

/// Where a file's note is kept, with the file, so that it goes where the file is copied or
/// moved: the freedesktop.org comment.
const NOTE_ATTRIBUTE: &str = "user.xdg.comment";
/// Where browsers note the page a file was downloaded from, and the page that led there.
const ORIGIN_ATTRIBUTE: &str = "user.xdg.origin.url";
const REFERRER_ATTRIBUTE: &str = "user.xdg.referrer.url";
const TAGS_ATTRIBUTE: &str = "user.xdg.tags";
/// Text larger than this is not read through for its lines and words, as FinderHover's
/// large-file protection has it; without it, up to `UNPROTECTED_LIMIT`, since the file is
/// read into memory, the helper's.
const READ_LIMIT: u64 = 8 << 20;
const UNPROTECTED_LIMIT: u64 = 256 << 20;
/// The text a font's sample shows, and how large, in points.
const FONT_SAMPLE: &str = "Aa Bb Cc 123";
const FONT_SAMPLE_POINTS: i32 = 28;

thread_local! {
    // Each file is read in a helper of its own, which sets this before anything is read.
    static LIMIT: Cell<u64> = const { Cell::new(READ_LIMIT) };
}

fn read_limit() -> u64 {
    LIMIT.get()
}
/// How long a reader may take before it is given up on.
const TOOL_SECONDS: &str = "5";

pub type Rgb = (f64, f64, f64);

/// The colours of the kinds' key figures, the Mac's system colours.
pub const YELLOW: Rgb = (1.0, 0.80, 0.0);
pub const INDIGO: Rgb = (0.37, 0.36, 0.90);
pub const PINK: Rgb = (1.0, 0.18, 0.33);
pub const RED: Rgb = (1.0, 0.23, 0.19);
pub const BLUE: Rgb = (0.04, 0.52, 1.0);
pub const MINT: Rgb = (0.0, 0.78, 0.75);
pub const CYAN: Rgb = (0.20, 0.68, 0.90);
pub const ORANGE: Rgb = (1.0, 0.58, 0.0);
pub const BROWN: Rgb = (0.64, 0.52, 0.37);
pub const GREEN: Rgb = (0.20, 0.78, 0.35);
pub const PURPLE: Rgb = (0.69, 0.32, 0.87);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub label: String,
    pub value: String,
    /// Takes a whole row.
    pub wide: bool,
}

/// A figure as large as a kind's key figure, over its label.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spec {
    pub value: String,
    pub label: String,
    pub colored: bool,
}

/// How a part of a bar is filled.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shade {
    Accent,
    Fill,
    Track,
}

/// One piece of a kind's block, in the order it is drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Part {
    /// A camera and its lens, a song and its artist, a document and its author.
    Title {
        title: Option<String>,
        points: f64,
        accent: Option<String>,
        subtitle: Option<String>,
    },
    /// One headline figure, with its unit and a note at the other end; `small` for a
    /// repository's branch.
    Hero {
        value: Option<String>,
        unit: Option<String>,
        trailing: Option<String>,
        small: bool,
    },
    Specs(Vec<Spec>),
    Caption(String),
    /// Lines of code, comments and blank lines, side by side.
    Segments(Vec<(f64, Shade)>),
    /// Sizes as bars as long as each is of the largest: an archive's files and itself.
    Sizes(Vec<(String, u64, Shade)>),
    Fields(Vec<Field>, usize),
    /// A font's letters set in it: a PNG of them in black on clear, at `text::picture_scale`
    /// pixels to the point.
    Sample(Vec<u8>),
    /// Where a file was downloaded from: the site large, the rest of the address under it.
    Source {
        host: String,
        rest: String,
        address: String,
    },
}

/// What a file's kind holds, in the kind's colour.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Block {
    /// The kind, as `hover_hide` names it to leave the block out, and `name/label` a field.
    pub name: String,
    pub color: Rgb,
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    /// Not told by the helper, as a path need not be text: `ask` knows what it asked of.
    #[serde(skip)]
    pub path: PathBuf,
    pub name: String,
    /// Its kind, and its size or how many items it holds: `QuickTime 影片 · 1.2 GB`.
    pub details: String,
    pub kind: String,
    pub size: Option<String>,
    pub tags: Vec<String>,
    pub block: Option<Block>,
    pub source: Option<Block>,
    /// A picture's width and height, drawn as a frame of its proportions.
    pub frame: Option<(u64, u64)>,
    pub dates: Vec<Field>,
    pub modified: Option<String>,
    pub file: Vec<Field>,
    /// The folder it is in, as `~ › 文件`.
    pub folder: String,
    pub volume: String,
    pub available: Option<String>,
    /// How much of its volume is used, from 0 to 1.
    pub used: Option<f64>,
    /// Its note, or why it could not be read.
    pub note: Result<String, String>,
}

/// All the panel says of `path`, whose content type is `kind`, read in a helper process, as
/// a file may hold anything; None when the helper did not get through it. It waits for the
/// helper, so it is called on a thread of its own.
pub fn ask(path: &Path, kind: &str, protect: bool) -> Option<Facts> {
    let mut facts = None;
    let asked = [path.as_os_str(), OsStr::new(kind), OsStr::new(if protect { PROTECT } else { "" })];
    if let Err(err) = crate::helper::ask("fileinfo", &asked, |read: Facts| facts = Some(read)) {
        tracing::warn!("{} is not read: {err}", path.display());
    }
    facts.map(|facts| Facts {
        path: path.to_path_buf(),
        ..facts
    })
}

/// What `ask` tells the helper for large-file protection.
const PROTECT: &str = "protect";

/// The helper's side of `ask`: `nekoland fileinfo PATH KIND [protect]`.
pub fn answer(asked: &[OsString]) {
    if let [path, kind, protect] = asked {
        crate::helper::say(&read(Path::new(path), &kind.to_string_lossy(), protect == PROTECT));
    }
}

/// Reads all the panel says of `path`, whose content type is `kind`; with `protect`, large
/// text is not read through. It runs the readers above and reads the file, so it is done in
/// the helper.
fn read(path: &Path, kind: &str, protect: bool) -> Facts {
    LIMIT.set(if protect { READ_LIMIT } else { UNPROTECTED_LIMIT });
    // A kind told by the name alone is unknown for a database or a program; their content
    // tells it.
    let sniffed = (kind == "application/octet-stream")
        .then(|| {
            gio::File::for_path(path)
                .query_info(
                    "standard::content-type",
                    gio::FileQueryInfoFlags::NONE,
                    gio::Cancellable::NONE,
                )
                .ok()?
                .content_type()
        })
        .flatten();
    let kind = sniffed.as_deref().unwrap_or(kind);
    let link = std::fs::symlink_metadata(path).ok();
    let meta = std::fs::metadata(path).ok().or_else(|| link.clone());
    let is_dir = meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
    let name = path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let description = gio::content_type_get_description(kind).to_string();
    let size = meta
        .as_ref()
        .filter(|_| !is_dir)
        .map(|meta| size_text(meta.len()));
    let count = is_dir.then(|| visible_entries(path)).flatten();
    let details = [
        Some(description),
        count.map(|count| format!("{count} 個項目")),
        size.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");

    let (block, frame) = match &meta {
        Some(meta) => type_block(path, kind, meta),
        None => (None, None),
    };
    let modified = meta.as_ref().and_then(|meta| time_text(meta.mtime()));
    let mut dates = Vec::new();
    if let Some(meta) = &meta {
        let created = meta
            .created()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|since| time_text(since.as_secs() as i64));
        push(&mut dates, "建立", created);
        push(&mut dates, "修改", modified.clone());
    }
    let opened = last_opened(path);
    push(&mut dates, "上次開啟", opened);
    if let Some(Field { wide, .. }) = dates.last_mut().filter(|field| field.label == "上次開啟") {
        *wide = true;
    }

    Facts {
        path: path.to_path_buf(),
        name,
        details,
        kind: gio::content_type_get_description(kind).to_string(),
        size,
        tags: attribute(path, TAGS_ATTRIBUTE)
            .ok()
            .flatten()
            .map(|tags| {
                tags.split(',')
                    .map(str::trim)
                    .filter(|tag| !tag.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default(),
        block,
        source: source_block(path),
        frame,
        dates,
        modified,
        file: file_fields(path, kind, link.as_ref(), meta.as_ref()),
        folder: path.parent().map(breadcrumb).unwrap_or_default(),
        volume: volume_name(path),
        available: None,
        used: None,
        note: attribute(path, NOTE_ATTRIBUTE)
            .map(Option::unwrap_or_default)
            .map_err(|_| "無法載入備註。".to_string()),
    }
    .with_space(path)
}

impl Facts {
    fn with_space(mut self, path: &Path) -> Self {
        let info = gio::File::for_path(path)
            .query_filesystem_info("filesystem::size,filesystem::free", gio::Cancellable::NONE);
        if let Ok(info) = info {
            let (size, free) = (
                info.attribute_uint64("filesystem::size"),
                info.attribute_uint64("filesystem::free"),
            );
            if size > 0 {
                self.available = Some(format!("可用 {}，共 {}", size_text(free), size_text(size)));
                self.used = Some(1.0 - free as f64 / size as f64);
            }
        }
        self
    }
}

/// Keeps `note` with the file, or takes the note away when it is empty.
pub fn save_note(path: &Path, note: &str) -> std::io::Result<()> {
    let file = CString::new(path.as_os_str().as_bytes())?;
    let name = CString::new(NOTE_ATTRIBUTE).expect("no NUL in the name");
    // SAFETY: both strings are NUL-terminated and outlive the calls; the value is a slice.
    let done = unsafe {
        if note.is_empty() {
            let removed = libc::removexattr(file.as_ptr(), name.as_ptr());
            if removed != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENODATA) {
                return Ok(());
            }
            removed
        } else {
            libc::setxattr(file.as_ptr(), name.as_ptr(), note.as_ptr().cast(), note.len(), 0)
        }
    };
    if done == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// An extended attribute as text: none when the file has none of that name, or its file
/// system keeps none at all.
fn attribute(path: &Path, name: &str) -> std::io::Result<Option<String>> {
    let file = CString::new(path.as_os_str().as_bytes())?;
    let name = CString::new(name)?;
    let mut value = vec![0u8; 64 << 10];
    // SAFETY: the buffer is as long as said, and both strings are NUL-terminated.
    let read = unsafe {
        libc::getxattr(
            file.as_ptr(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    if read < 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ENODATA | libc::ENOTSUP) => Ok(None),
            _ => Err(err),
        };
    }
    value.truncate(read as usize);
    Ok(Some(String::from_utf8_lossy(&value).into_owned()))
}

/// How many extended attributes the file has.
fn attribute_count(path: &Path) -> usize {
    let Ok(file) = CString::new(path.as_os_str().as_bytes()) else {
        return 0;
    };
    let mut names = vec![0u8; 64 << 10];
    // SAFETY: the buffer is as long as said.
    let read = unsafe { libc::listxattr(file.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
    if read <= 0 {
        return 0;
    }
    names[..read as usize]
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .count()
}

fn push(fields: &mut Vec<Field>, label: &str, value: Option<String>) {
    if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
        fields.push(Field {
            label: label.into(),
            value: value.trim().into(),
            wide: false,
        });
    }
}

fn push_wide(fields: &mut Vec<Field>, label: &str, value: Option<String>) {
    push(fields, label, value);
    if let Some(field) = fields.last_mut().filter(|field| field.label == label) {
        field.wide = true;
    }
}

fn spec(value: Option<String>, label: &str, colored: bool) -> Option<Spec> {
    Some(Spec {
        value: value.filter(|value| !value.trim().is_empty())?.trim().to_string(),
        label: label.into(),
        colored,
    })
}

/// The first spec in the kind's colour, the rest in ink, as FinderHover's documents.
fn specs_first_colored(specs: Vec<Option<Spec>>) -> Vec<Spec> {
    let mut specs: Vec<Spec> = specs.into_iter().flatten().collect();
    if let Some(first) = specs.first_mut() {
        first.colored = true;
    }
    specs
}

/// A block of its parts, or none when it has nothing to show.
fn block(name: &'static str, color: Rgb, parts: Vec<Option<Part>>) -> Option<Block> {
    let parts: Vec<Part> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| Block {
        name: name.to_string(),
        color,
        parts,
    })
}

fn title(
    title: Option<String>,
    points: f64,
    accent: Option<String>,
    subtitle: Option<String>,
) -> Option<Part> {
    let some = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
    let (title, accent, subtitle) = (some(title), some(accent), some(subtitle));
    (title.is_some() || accent.is_some() || subtitle.is_some()).then_some(Part::Title {
        title,
        points,
        accent,
        subtitle,
    })
}

fn specs(specs: Vec<Spec>) -> Option<Part> {
    (!specs.is_empty()).then_some(Part::Specs(specs))
}

fn fields(fields: Vec<Field>, columns: usize) -> Option<Part> {
    (!fields.is_empty()).then_some(Part::Fields(fields, columns))
}

fn hero(value: Option<String>, unit: Option<String>, trailing: Option<String>) -> Option<Part> {
    (value.is_some() || trailing.is_some()).then_some(Part::Hero {
        value,
        unit,
        trailing,
        small: false,
    })
}

fn yes_no(yes: bool) -> String {
    if yes { "是" } else { "否" }.into()
}

pub fn size_text(bytes: u64) -> String {
    gio::glib::format_size(bytes).to_string()
}

fn number(count: impl Into<u64>) -> String {
    let digits = count.into().to_string();
    let mut grouped = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// A moment as the panel words it: `2026/9/3 14:02`.
fn time_text(unix: i64) -> Option<String> {
    let time = gio::glib::DateTime::from_unix_local(unix).ok()?;
    time.format("%Y/%-m/%-d %H:%M").ok().map(String::from)
}

/// `2026:09:03 14:02:00`, `2026-09-03T14:02:00+08`, or `2026-09-03 14:02:00 +0800`, as
/// the panel words a moment, leaving the rest as it is.
fn date_text(text: &str) -> String {
    let digits: Vec<u32> = text
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .take(5)
        .filter_map(|part| part.parse().ok())
        .collect();
    match digits[..] {
        [year, month, day, hour, minute] if year > 1900 && (1..=12).contains(&month) => {
            format!("{year}/{month}/{day} {hour:02}:{minute:02}")
        }
        [year, month, day] if year > 1900 && (1..=12).contains(&month) => format!("{year}/{month}/{day}"),
        _ => text.trim().to_string(),
    }
}

/// `12:48`, or `1:02:03` past an hour.
fn duration_text(seconds: f64) -> String {
    let total = seconds.round() as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn bitrate_text(bits: f64) -> String {
    if bits >= 1e6 {
        format!("{:.1} Mbps", bits / 1e6)
    } else {
        format!("{:.0} kbps", bits / 1e3)
    }
}

/// The folder as `~ › 文件 › 工作`.
fn breadcrumb(folder: &Path) -> String {
    let home = gio::glib::home_dir();
    let (start, rest) = match folder.strip_prefix(&home) {
        Ok(rest) => ("~".to_string(), rest),
        Err(_) => ("/".to_string(), folder.strip_prefix("/").unwrap_or(folder)),
    };
    std::iter::once(start)
        .chain(rest.iter().map(|part| part.to_string_lossy().into_owned()))
        .collect::<Vec<_>>()
        .join(" › ")
}

/// The volume the file is on and its file system: the computer's name for the root, as
/// Files names it, else the folder it is mounted on.
fn volume_name(path: &Path) -> String {
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mounted = mounts.lines().filter_map(|line| {
        let (before, after) = line.split_once(" - ")?;
        // The mount point, with spaces and the like written as octal escapes.
        let point = before
            .split(' ')
            .nth(4)?
            .replace("\\040", " ")
            .replace("\\011", "\t");
        let fs_type = after.split(' ').next()?.to_string();
        Some((PathBuf::from(point), fs_type))
    });
    let Some((point, fs_type)) = mounted
        .filter(|(point, _)| path.starts_with(point))
        .max_by_key(|(point, _)| point.as_os_str().len())
    else {
        return String::new();
    };
    let name = match point.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => gio::glib::host_name().to_string(),
    };
    format!("{name} · {fs_type}")
}

fn visible_entries(folder: &Path) -> Option<usize> {
    Some(
        std::fs::read_dir(folder)
            .ok()?
            .flatten()
            .filter(|entry| !entry.file_name().as_bytes().starts_with(b"."))
            .count(),
    )
}

/// When the file was last opened through a program that notes recent files, as GTK's do,
/// and how many times.
fn last_opened(path: &Path) -> Option<String> {
    let recent = gio::glib::user_data_dir().join("recently-used.xbel");
    let text = std::fs::read_to_string(recent).ok()?;
    let uri = gio::File::for_path(path).uri();
    let start = text.find(&format!("href=\"{uri}\""))?;
    let bookmark = &text[start..start + text[start..].find("</bookmark>")?];
    let mut latest: Option<String> = None;
    let mut count = 0u64;
    for application in bookmark.split("<bookmark:application ").skip(1) {
        let attributes = attributes(application);
        if let Some(modified) = value_of(&attributes, "modified") {
            if latest.as_deref() < Some(modified) {
                latest = Some(modified.to_string());
            }
        }
        count += value_of(&attributes, "count")
            .and_then(|count| count.parse().ok())
            .unwrap_or(0);
    }
    let when = gio::glib::DateTime::from_iso8601(latest.as_deref()?, None)
        .ok()?
        .to_local()
        .ok()?;
    let when = when.format("%Y/%-m/%-d %H:%M").ok()?;
    Some(if count > 0 {
        format!("{when} · {count} 次")
    } else {
        when.to_string()
    })
}

fn file_fields(
    path: &Path,
    kind: &str,
    link: Option<&std::fs::Metadata>,
    meta: Option<&std::fs::Metadata>,
) -> Vec<Field> {
    let mut fields = Vec::new();
    if let Some(meta) = meta {
        push(&mut fields, "實際佔用", Some(size_text(meta.blocks() * 512)));
        push(&mut fields, "屬性修改日期", time_text(meta.ctime()));
    }
    push_wide(&mut fields, "類型識別碼", Some(kind.to_string()));
    if link.is_some_and(|link| link.file_type().is_symlink()) {
        push_wide(
            &mut fields,
            "連結目標",
            std::fs::read_link(path)
                .ok()
                .map(|target| target.to_string_lossy().into_owned()),
        );
    }
    if let Some(meta) = meta {
        if meta.nlink() > 1 && !meta.is_dir() {
            push(&mut fields, "硬連結數", Some(meta.nlink().to_string()));
        }
    }
    let attributes = attribute_count(path);
    if attributes > 0 {
        push(&mut fields, "擴展屬性", Some(attributes.to_string()));
    }
    if let Some(meta) = meta {
        let mode = meta.permissions().mode();
        let letters: String = (0..9)
            .map(|bit| {
                if mode & (0o400 >> bit) != 0 {
                    ['r', 'w', 'x'][bit % 3]
                } else {
                    '-'
                }
            })
            .collect();
        push(
            &mut fields,
            "模式",
            Some(format!("{letters} ({:o})", mode & 0o7777)),
        );
        push(&mut fields, "擁有者", Some(owner(meta.uid(), meta.gid())));
    }
    if path
        .file_name()
        .is_some_and(|name| name.as_bytes().starts_with(b"."))
    {
        push(&mut fields, "隱藏檔案", Some(yes_no(true)));
    }
    fields
}

const OWNER_BUF_START: usize = 4096;
const OWNER_BUF_MAX: usize = 1 << 20;

fn lookup_posix_name(
    mut call: impl FnMut(&mut [libc::c_char]) -> (libc::c_int, *const libc::c_char),
) -> Option<String> {
    let mut buffer: Vec<libc::c_char> = vec![0; OWNER_BUF_START];
    loop {
        let (failed, pointer) = call(&mut buffer);
        if failed == 0 {
            if pointer.is_null() {
                return None;
            }
            // SAFETY: `pointer` points into `buffer`, populated by `call` when `failed == 0`,
            // and outlives the copy made before `buffer` is dropped.
            return Some(
                unsafe { std::ffi::CStr::from_ptr(pointer) }
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        if failed == libc::ERANGE && buffer.len() < OWNER_BUF_MAX {
            buffer.resize((buffer.len() * 2).min(OWNER_BUF_MAX), 0);
            continue;
        }
        return None;
    }
}

fn owner(uid: u32, gid: u32) -> String {
    // The calls that fill a buffer of the caller's: several files are read at once, each on
    // its thread, and getpwuid and getgrgid keep one record for the whole process.
    let user = lookup_posix_name(|buffer| {
        // SAFETY: `record` is zero-initialized and `buffer` has length `buffer.len()`.
        unsafe {
            let mut record: libc::passwd = std::mem::zeroed();
            let mut found = std::ptr::null_mut();
            let failed = libc::getpwuid_r(uid, &raw mut record, buffer.as_mut_ptr(), buffer.len(), &raw mut found);
            let name = if found.is_null() { std::ptr::null() } else { record.pw_name };
            (failed, name)
        }
    });
    let group = lookup_posix_name(|buffer| {
        // SAFETY: `record` is zero-initialized and `buffer` has length `buffer.len()`.
        unsafe {
            let mut record: libc::group = std::mem::zeroed();
            let mut found = std::ptr::null_mut();
            let failed = libc::getgrgid_r(gid, &raw mut record, buffer.as_mut_ptr(), buffer.len(), &raw mut found);
            let name = if found.is_null() { std::ptr::null() } else { record.gr_name };
            (failed, name)
        }
    });
    format!("{}:{}", user.unwrap_or_else(|| uid.to_string()), group.unwrap_or_else(|| gid.to_string()))
}

/// Where the file was downloaded from, as browsers note it.
fn source_block(path: &Path) -> Option<Block> {
    let address = attribute(path, ORIGIN_ATTRIBUTE).ok().flatten()?;
    let (host, rest) = match address.split_once("://") {
        Some((_, after)) => match after.find('/') {
            Some(slash) => (after[..slash].to_string(), after[slash..].to_string()),
            None => (after.to_string(), String::new()),
        },
        None => (address.clone(), String::new()),
    };
    let mut referrer = Vec::new();
    push_wide(
        &mut referrer,
        "參照頁面",
        attribute(path, REFERRER_ATTRIBUTE).ok().flatten(),
    );
    block(
        "source",
        PURPLE,
        vec![Some(Part::Source { host, rest, address }), fields(referrer, 2)],
    )
}

/// The output of a reader, when it is installed and does not fail or take too long.
fn run(program: &str, args: &[&OsStr]) -> Option<String> {
    let output = Command::new("timeout")
        .arg(TOOL_SECONDS)
        .arg(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn first_bytes(path: &Path, count: usize) -> Vec<u8> {
    let mut start = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.take(count as u64).read_to_end(&mut start);
    }
    start
}

/// The file as text, when it is small enough to read through.
fn text_of(path: &Path, meta: &std::fs::Metadata) -> Option<(String, &'static str)> {
    if meta.len() > read_limit() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return Some((String::new(), "UTF-16"));
    }
    match String::from_utf8(bytes) {
        Ok(text) if text.is_ascii() => Some((text, "ASCII")),
        Ok(text) => Some((text, "UTF-8")),
        Err(err) => Some((String::from_utf8_lossy(err.as_bytes()).into_owned(), "非 UTF-8")),
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// The block for what the file's kind holds, and a picture's width and height.
fn type_block(path: &Path, kind: &str, meta: &std::fs::Metadata) -> (Option<Block>, Option<(u64, u64)>) {
    if meta.is_dir() {
        return (xcode_block(path).or_else(|| git_block(path)), None);
    }
    let ext = extension(path);
    let ext = ext.as_str();
    let block = match kind {
        "image/svg+xml" | "image/svg+xml-compressed" | "image/x-eps" | "application/postscript" => {
            vector_block(path, meta, ext)
        }
        "image/vnd.adobe.photoshop" => psd_block(path),
        _ if kind.starts_with("image/") => return photo_block(path),
        _ if kind.starts_with("video/") => media_block(path, true),
        _ if kind.starts_with("audio/") => media_block(path, false),
        "application/pdf" => pdf_block(path),
        "application/epub+zip" => ebook_block(path),
        "application/x-cd-image" | "application/x-qemu-disk" | "application/x-raw-disk-image" => {
            disk_block(path, meta, ext)
        }
        "application/x-desktop" => desktop_entry_block(path),
        "application/vnd.debian.binary-package" => deb_block(path),
        "application/vnd.sqlite3" | "application/x-sqlite3" => sqlite_block(path),
        "application/x-executable"
        | "application/x-sharedlib"
        | "application/x-pie-executable"
        | "application/x-object"
        | "application/vnd.appimage"
        | "application/x-iso9660-appimage" => executable_block(path),
        "text/markdown" | "text/x-markdown" => text_block(path, meta, markdown_block),
        "text/html" | "application/xhtml+xml" => text_block(path, meta, html_block),
        "application/x-subrip" | "text/vtt" | "text/x-ssa" => {
            text_block(path, meta, |text, encoding| subtitle_block(text, encoding, ext))
        }
        _ if kind.starts_with("font/") || kind.starts_with("application/x-font") => font_block(path),
        _ if kind.starts_with("model/") => model_block(path, meta, ext),
        _ if is_office(kind) => office_block(path),
        _ if is_archive(kind) => archive_block(path, meta, ext),
        _ => match ext {
            "md" | "markdown" => text_block(path, meta, markdown_block),
            "json" | "yaml" | "yml" | "toml" | "ini" | "conf" | "cfg" => {
                text_block(path, meta, |text, encoding| config_block(text, encoding, ext))
            }
            "srt" | "vtt" | "ass" | "ssa" => {
                text_block(path, meta, |text, encoding| subtitle_block(text, encoding, ext))
            }
            "obj" | "stl" | "gltf" | "glb" => model_block(path, meta, ext),
            "img" | "qcow2" | "iso" => disk_block(path, meta, ext),
            _ => match language(path) {
                Some(language) => {
                    text_block(path, meta, |text, encoding| code_block(text, encoding, &language))
                }
                None => None,
            },
        },
    };
    (block, None)
}

fn text_block(
    path: &Path,
    meta: &std::fs::Metadata,
    read: impl FnOnce(&str, &str) -> Option<Block>,
) -> Option<Block> {
    let (text, encoding) = text_of(path, meta)?;
    read(&text, encoding)
}

fn is_office(kind: &str) -> bool {
    kind.starts_with("application/vnd.openxmlformats-officedocument")
        || kind.starts_with("application/vnd.oasis.opendocument")
        || kind.starts_with("application/vnd.ms-")
        || kind == "application/msword"
        || kind == "application/rtf"
}

fn is_archive(kind: &str) -> bool {
    matches!(
        kind,
        "application/zip"
            | "application/x-7z-compressed"
            | "application/vnd.rar"
            | "application/x-rar"
            | "application/x-rar-compressed"
            | "application/x-tar"
            | "application/x-compressed-tar"
            | "application/x-bzip-compressed-tar"
            | "application/x-bzip2-compressed-tar"
            | "application/x-xz-compressed-tar"
            | "application/x-zstd-compressed-tar"
            | "application/x-lzma-compressed-tar"
            | "application/x-cpio"
            | "application/x-xar"
            | "application/vnd.ms-cab-compressed"
            | "application/java-archive"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_facts_reaches_the_compositor_as_the_helper_told_it() {
        for (facts, _) in samples() {
            let told = serde_json::to_string(&facts).unwrap();
            let heard: Facts = serde_json::from_str(&told).unwrap();
            // The path is not told; `ask` puts it back.
            let heard = Facts {
                path: facts.path.clone(),
                ..heard
            };
            assert_eq!(heard, facts);
        }
    }

    #[test]
    fn code_lines_are_told_apart_from_comments_and_blank_ones() {
        let rust = language(Path::new("main.rs")).unwrap();
        let block = code_block("// a\nfn main() {}\n\n/* b\n c */\nlet x = 1;\n", "UTF-8", &rust).unwrap();
        let fields = block.parts.iter().find_map(|part| match part {
            Part::Fields(fields, 3) => Some(fields.clone()),
            _ => None,
        });
        let values: Vec<String> = fields.unwrap().into_iter().map(|field| field.value).collect();
        assert_eq!(values, ["2", "3", "1"]);
    }

    #[test]
    fn markdown_takes_its_title_from_frontmatter_before_its_heading() {
        let block = markdown_block(
            "---\ntitle: \"行程\"\n---\n# 別的\n\n見 [這裡](x) 與 ![圖](y)\n",
            "UTF-8",
        )
        .unwrap();
        let Part::Title { title, subtitle, .. } = &block.parts[0] else {
            panic!("a title first");
        };
        assert_eq!(title.as_deref(), Some("行程"));
        assert_eq!(subtitle.as_deref(), Some("YAML frontmatter"));
        let Part::Specs(specs) = &block.parts[1] else {
            panic!("figures second");
        };
        let links = specs.iter().find(|spec| spec.label == "連結數").unwrap();
        assert_eq!(links.value, "1");
    }

    #[test]
    fn words_count_each_cjk_character_and_each_run_of_letters() {
        assert_eq!(word_count("新潟 fireworks, 2026"), 4);
    }

    #[test]
    fn dates_read_in_exif_and_iso_forms() {
        assert_eq!(date_text("2026:09:03 14:02:00"), "2026/9/3 14:02");
        assert_eq!(date_text("2026-09-03T14:02:00+08"), "2026/9/3 14:02");
        assert_eq!(duration_text(768.0), "12:48");
        assert_eq!(number(1_234_567u64), "1,234,567");
    }

    #[test]
    fn attributes_take_quoted_and_bare_values() {
        let found = attributes(r#" name="description" content='a "b"' data=x>"#);
        assert_eq!(value_of(&found, "content"), Some("a \"b\""));
        assert_eq!(value_of(&found, "data"), Some("x"));
    }

    #[test]
    fn html_whose_lowercase_is_longer_keeps_its_title() {
        let block = html_block("<p>İ</p><TITLE>中</TITLE>", "UTF-8").unwrap();
        let Part::Fields(fields, _) = &block.parts[0] else {
            panic!("fields");
        };
        assert!(fields.iter().any(|field| field.value == "中"));
    }

    #[test]
    fn json_config_counts_nested_keys_and_depth() {
        let block = config_block(r#"{"a": {"b": 1, "c": [ {"d": 2} ]}}"#, "ASCII", "json").unwrap();
        let Part::Fields(fields, _) = &block.parts[0] else {
            panic!("fields");
        };
        let value = |label: &str| {
            fields
                .iter()
                .find(|field| field.label == label)
                .unwrap()
                .value
                .clone()
        };
        assert_eq!(value("鍵值數"), "4");
        assert_eq!(value("深度"), "4");
        assert_eq!(value("有效"), "是");
    }

    #[test]
    fn xcode_project_lists_targets_and_settings() {
        let project = std::env::temp_dir().join(format!("nekoland-{}.xcodeproj", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("project.pbxproj"),
            "isa = PBXNativeTarget; productType = \"com.apple.product-type.bundle.unit-test\";\n\
             isa = PBXNativeTarget;\n isa = XCBuildConfiguration;\n\
             SWIFT_VERSION = 5.0;\n MACOSX_DEPLOYMENT_TARGET = \"14.0\";\n",
        )
        .unwrap();
        let block = xcode_block(&project);
        std::fs::remove_dir_all(&project).unwrap();
        let block = block.unwrap();
        let Part::Fields(fields, _) = &block.parts[0] else {
            panic!("fields");
        };
        let shown: Vec<(&str, &str)> = fields
            .iter()
            .map(|field| (field.label.as_str(), field.value.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("Target 數", "2"),
                ("Swift 版本", "5.0"),
                ("部署目標", "macOS 14.0"),
                ("配置數", "1"),
                ("單元測試", "是"),
            ]
        );
    }

    #[test]
    fn tags_in_a_language_are_found_by_their_plain_name() {
        let tags: serde_json::Map<String, Value> =
            serde_json::from_str(r#"{"FontFamily-en-US": "Ubuntu", "FontNameID": "x", "Title": " Plain "}"#)
                .unwrap();
        assert_eq!(tag(&tags, &["FontFamily"]).as_deref(), Some("Ubuntu"));
        assert_eq!(tag(&tags, &["FontName"]), None);
        assert_eq!(tag(&tags, &["Title"]).as_deref(), Some("Plain"));
    }

    #[test]
    fn posix_name_lookup_grows_on_erange_and_handles_null() {
        let seen = std::cell::RefCell::new(Vec::new());
        let found = lookup_posix_name(|buffer| {
            seen.borrow_mut().push(buffer.len());
            if buffer.len() < OWNER_BUF_START * 4 {
                return (libc::ERANGE, std::ptr::null());
            }
            for (slot, byte) in buffer.iter_mut().zip(b"huge\0") {
                *slot = *byte as libc::c_char;
            }
            (0, buffer.as_ptr())
        });
        assert_eq!(found.as_deref(), Some("huge"));
        assert_eq!(*seen.borrow(), vec![OWNER_BUF_START, OWNER_BUF_START * 2, OWNER_BUF_START * 4]);

        let exhausted = lookup_posix_name(|_| (libc::ERANGE, std::ptr::null()));
        assert_eq!(exhausted, None);

        let missing = lookup_posix_name(|_| (0, std::ptr::null()));
        assert_eq!(missing, None);
    }

    #[test]
    fn root_owner_resolves_name_and_group() {
        assert_eq!(owner(0, 0), "root:root");
    }
}
