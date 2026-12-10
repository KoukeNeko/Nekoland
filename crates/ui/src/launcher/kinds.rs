//! Spotlight's narrowing: `kind:pdf report`, or `/pdf report`, keeps only what is of that kind,
//! and `/` alone lists the kinds to choose from.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Apps,
    Commands,
    Files,
    Folders,
    /// Files whose names end in one of these.
    Extensions(&'static [&'static str]),
}

#[derive(Debug, PartialEq)]
pub struct Filter {
    /// What it is typed as after `/`, and its title and icon in the list of kinds.
    pub name: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    /// What else it is typed as.
    words: &'static [&'static str],
    pub kind: Kind,
}

const fn filter(
    name: &'static str,
    title: &'static str,
    icon: &'static str,
    words: &'static [&'static str],
    kind: Kind,
) -> Filter {
    Filter { name, title, icon, words, kind }
}

pub const FILTERS: &[Filter] = &[
    filter("apps", "應用程式", "view-app-grid", &["app", "application", "applications", "應用程式"], Kind::Apps),
    filter("commands", "指令", "system-run", &["command", "action", "actions", "指令"], Kind::Commands),
    filter("files", "檔案", "folder", &["file", "檔案"], Kind::Files),
    filter("folders", "資料夾", "folder", &["folder", "資料夾"], Kind::Folders),
    filter("pdf", "PDF", "application-pdf", &[], Kind::Extensions(&["pdf"])),
    filter(
        "images",
        "圖片",
        "image-x-generic",
        &["image", "picture", "pictures", "photo", "photos", "圖片", "照片"],
        Kind::Extensions(&["png", "jpg", "jpeg", "gif", "webp", "svg", "heic", "avif", "bmp", "tif", "tiff"]),
    ),
    filter(
        "documents",
        "文件",
        "x-office-document",
        &["document", "doc", "docs", "文件"],
        Kind::Extensions(&[
            "pdf", "txt", "md", "rtf", "odt", "doc", "docx", "ods", "xls", "xlsx", "odp", "ppt", "pptx",
        ]),
    ),
    filter(
        "music",
        "音樂",
        "audio-x-generic",
        &["audio", "song", "songs", "音樂"],
        Kind::Extensions(&["mp3", "flac", "wav", "ogg", "opus", "m4a", "aac"]),
    ),
    filter(
        "movies",
        "影片",
        "video-x-generic",
        &["movie", "video", "videos", "影片"],
        Kind::Extensions(&["mp4", "mkv", "mov", "webm", "avi", "m4v"]),
    ),
];

fn named(name: &str) -> Option<&'static Filter> {
    FILTERS.iter().find(|filter| filter.name == name || filter.words.contains(&name))
}

/// The kind asked for and what else was typed; None when nothing narrows it.
pub fn narrowed(query: &str) -> Option<(&'static Filter, String)> {
    let mut asked = None;
    let rest: Vec<&str> = query
        .split_whitespace()
        .filter(|word| {
            let lower = word.to_lowercase();
            let name = lower.strip_prefix("kind:").or_else(|| lower.strip_prefix('/'));
            match name.and_then(named) {
                Some(filter) if asked.is_none() => {
                    asked = Some(filter);
                    false
                }
                _ => true,
            }
        })
        .collect();
    Some((asked?, rest.join(" ")))
}

/// While `/` or `kind:` is typed with no kind yet: the kinds it could still become.
pub fn choosing(query: &str) -> Vec<&'static Filter> {
    let lower = query.trim().to_lowercase();
    let Some(begun) = lower.strip_prefix("kind:").or_else(|| lower.strip_prefix('/')) else {
        return Vec::new();
    };
    if begun.contains(char::is_whitespace) {
        return Vec::new();
    }
    FILTERS
        .iter()
        .filter(|filter| {
            filter.name.starts_with(begun) || filter.words.iter().any(|word| word.starts_with(begun))
        })
        .collect()
}

/// Spotlight's field keywords: `name:`, `contains:`, `author:`, `title:` and `tag:`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Field {
    Name,
    Contains,
    Author,
    Title,
    /// As `localsearch tag` and the file managers using it tag files.
    Tag,
}

const FIELDS: &[(&str, Field)] = &[
    ("name", Field::Name),
    ("檔名", Field::Name),
    ("contains", Field::Contains),
    ("內容", Field::Contains),
    ("author", Field::Author),
    ("作者", Field::Author),
    ("title", Field::Title),
    ("標題", Field::Title),
    ("tag", Field::Tag),
    ("標籤", Field::Tag),
];

impl Field {
    pub fn title(self) -> &'static str {
        match self {
            Field::Name => "檔名",
            Field::Contains => "內容",
            Field::Author => "作者",
            Field::Title => "標題",
            Field::Tag => "標籤",
        }
    }
}

/// `author:wang report`: the field asked for, what it is to hold, and what else was typed.
// shortcut: the value is one word, up to a space; read quotes once a name of more than one
// word is wanted, as `author:"Wang Hui"`.
pub fn fielded(query: &str) -> Option<(Field, String, String)> {
    let mut asked = None;
    let rest: Vec<&str> = query
        .split_whitespace()
        .filter(|word| {
            if asked.is_some() {
                return true;
            }
            let Some((key, value)) = word.split_once([':', '：']) else { return true };
            match FIELDS.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)) {
                Some((_, field)) if !value.is_empty() => {
                    asked = Some((*field, value.to_string()));
                    false
                }
                _ => true,
            }
        })
        .collect();
    let (field, value) = asked?;
    Some((field, value, rest.join(" ")))
}

impl Filter {
    /// Whether a file found is of this kind.
    pub fn keeps(&self, path: &Path, folder: bool) -> bool {
        match self.kind {
            Kind::Files => !folder,
            Kind::Folders => folder,
            Kind::Extensions(endings) => {
                !folder
                    && path
                        .extension()
                        .and_then(|ending| ending.to_str())
                        .is_some_and(|ending| endings.contains(&ending.to_lowercase().as_str()))
            }
            Kind::Apps | Kind::Commands => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_is_typed_anywhere_and_the_rest_is_searched_for() {
        let (filter, rest) = narrowed("kind:pdf tax report").unwrap();
        assert_eq!((filter.name, rest.as_str()), ("pdf", "tax report"));
        let (filter, rest) = narrowed("holiday /照片").unwrap();
        assert_eq!((filter.name, rest.as_str()), ("images", "holiday"));
        assert_eq!(narrowed("/usr/bin"), None);
        assert_eq!(narrowed("report"), None);
        assert!(filter.keeps(Path::new("/a/b.JPG"), false));
        assert!(!filter.keeps(Path::new("/a/b.txt"), false));
        assert!(!filter.keeps(Path::new("/a/b.png"), true));
    }

    #[test]
    fn a_field_keyword_is_typed_anywhere() {
        assert_eq!(fielded("author:Wang report"), Some((Field::Author, "Wang".into(), "report".into())));
        assert_eq!(fielded("budget 標題：預算"), Some((Field::Title, "預算".into(), "budget".into())));
        assert_eq!(fielded("NAME:notes"), Some((Field::Name, "notes".into(), String::new())));
        assert_eq!(fielded("標籤:預算"), Some((Field::Tag, "預算".into(), String::new())));
        assert_eq!(fielded("https://example.com"), None);
        assert_eq!(fielded("author: wang"), None);
        assert_eq!(fielded("10:30"), None);
    }

    #[test]
    fn a_slash_lists_the_kinds_it_could_become() {
        assert_eq!(choosing("/").len(), FILTERS.len());
        let names: Vec<_> = choosing("/p").iter().map(|filter| filter.name).collect();
        assert_eq!(names, ["pdf", "images"]);
        assert!(choosing("/pdf report").is_empty());
        assert!(choosing("report").is_empty());
    }
}
