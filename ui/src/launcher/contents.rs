//! What the user's files say, as Spotlight searches it: the words in documents, PDFs and
//! text, from the index LocalSearch (Tracker) keeps of the home folder and keeps up to date.
//! It is asked over tinysparql's library, loaded when first needed, so a system without it
//! only goes without this.

use std::{
    ffi::{c_char, c_int, c_long, c_void, CStr, CString},
    path::PathBuf,
    sync::OnceLock,
};

use gtk::{gio, glib, prelude::*};

use crate::kinds::Field;

/// A file whose words hold what was typed, and those words around it.
pub struct Hit {
    pub path: PathBuf,
    pub snippet: String,
}

/// How many words of a file are shown around what was found.
const SNIPPET_WORDS: u32 = 12;

/// The libraries, newest name first: tinysparql since 3.8, tracker-sparql before it.
const LIBRARIES: [&str; 2] = ["libtinysparql-3.0.so.0", "libtracker-sparql-3.0.so.0"];
/// The index's service, by its name since LocalSearch 3.8 and before.
const SERVICES: [&str; 2] = ["org.freedesktop.LocalSearch3", "org.freedesktop.Tracker3.Miner.Files"];

type Error = *mut glib::ffi::GError;

/// The few calls of tinysparql's that are needed, and a connection to the index.
struct Index {
    connection: *mut c_void,
    query_statement: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, *mut Error) -> *mut c_void,
    bind_string: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char),
    execute: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut Error) -> *mut c_void,
    next: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut Error) -> glib::ffi::gboolean,
    get_string: unsafe extern "C" fn(*mut c_void, c_int, *mut c_long) -> *const c_char,
}

// The connection is tinysparql's, which may be used from any thread.
unsafe impl Send for Index {}
unsafe impl Sync for Index {}

/// The message of an error tinysparql gave, which is then freed.
unsafe fn take_error(error: Error) -> String {
    if error.is_null() {
        return "unknown error".into();
    }
    let message = CStr::from_ptr((*error).message).to_string_lossy().to_string();
    glib::ffi::g_error_free(error);
    message
}

unsafe fn symbol<T>(library: *mut c_void, name: &CStr) -> Option<T> {
    let found = libc::dlsym(library, name.as_ptr());
    (!found.is_null()).then(|| std::mem::transmute_copy(&found))
}

fn open() -> Option<Index> {
    // SAFETY: the symbols are tinysparql's public API, typed as its headers declare them,
    // and the library is never closed.
    unsafe {
        let library = LIBRARIES.iter().find_map(|name| {
            let name = CString::new(*name).ok()?;
            let library = libc::dlopen(name.as_ptr(), libc::RTLD_NOW);
            (!library.is_null()).then_some(library)
        })?;
        let bus_new: unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void, *mut Error) -> *mut c_void =
            symbol(library, c"tracker_sparql_connection_bus_new")?;
        let connection = SERVICES.iter().find_map(|service| {
            let service = CString::new(*service).ok()?;
            let mut error: Error = std::ptr::null_mut();
            let connection = bus_new(service.as_ptr(), std::ptr::null(), std::ptr::null_mut(), &mut error);
            if connection.is_null() {
                eprintln!("contents: {}", take_error(error));
            }
            (!connection.is_null()).then_some(connection)
        })?;
        Some(Index {
            connection,
            query_statement: symbol(library, c"tracker_sparql_connection_query_statement")?,
            bind_string: symbol(library, c"tracker_sparql_statement_bind_string")?,
            execute: symbol(library, c"tracker_sparql_statement_execute")?,
            next: symbol(library, c"tracker_sparql_cursor_next")?,
            get_string: symbol(library, c"tracker_sparql_cursor_get_string")?,
        })
    }
}

/// What was typed as a full-text query: its words, the last one also as the start of a
/// longer word, since it is still being typed. Only letters and digits are kept, in lower
/// case, so nothing typed is read as the query language's quotes or operators (AND, OR and
/// NOT are operators in capitals only); Tracker finds nothing for a quoted word.
fn fts_query(typed: &str) -> Option<String> {
    let words: Vec<String> = typed
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    (!words.is_empty()).then(|| words.join(" ") + "*")
}

/// The words in one line, as a list's subtitle shows them.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The files whose words hold what was typed, the best first; none without the index.
pub fn search(typed: &str, most: usize) -> Vec<Hit> {
    let Some(fts) = fts_query(typed) else {
        return Vec::new();
    };
    let sparql = format!(
        "SELECT DISTINCT ?url fts:snippet(?content, \"\", \"\", \"…\", {SNIPPET_WORDS}) \
         WHERE {{ ?content fts:match ~query ; nie:isStoredAs ?file . ?file nie:url ?url }} \
         ORDER BY DESC(fts:rank(?content)) LIMIT {most}"
    );
    run(&sparql, &[(c"query", fts.as_str())])
}

/// The files a field keyword asks for: `author:` and `title:` as the index read them from the
/// files, `tag:` as they were tagged, `contains:` as `search`, and with what else was typed
/// among their words.
pub fn fielded(field: Field, value: &str, rest: &str, most: usize) -> Vec<Hit> {
    let (shown, label) = match field {
        Field::Author => ("?doc nco:creator ?who . ?who nco:fullname ?shown", "作者"),
        Field::Title => ("?doc nie:title ?shown", "標題"),
        // Tags are on the file, not on what the file holds.
        Field::Tag => ("?file nao:hasTag ?tag . ?tag nao:prefLabel ?shown", "標籤"),
        Field::Contains => return search(&format!("{value} {rest}"), most),
        Field::Name => return Vec::new(),
    };
    let fts = fts_query(rest);
    let words = if fts.is_some() { "?doc fts:match ~query ." } else { "" };
    let sparql = format!(
        "SELECT DISTINCT ?url ?shown WHERE {{ ?doc nie:isStoredAs ?file . ?file nie:url ?url . {shown} . {words} \
         FILTER(CONTAINS(LCASE(?shown), ~value)) }} LIMIT {most}"
    );
    let value = value.to_lowercase();
    let mut binds = vec![(c"value", value.as_str())];
    if let Some(fts) = &fts {
        binds.push((c"query", fts.as_str()));
    }
    let mut hits = run(&sparql, &binds);
    for hit in &mut hits {
        hit.snippet = format!("{label} {}", hit.snippet);
    }
    hits
}

/// Runs a query whose first column is a file's URL and second what to show of it, with
/// `binds` bound as its `~` parameters; nothing without the index.
fn run(sparql: &str, binds: &[(&CStr, &str)]) -> Vec<Hit> {
    static INDEX: OnceLock<Option<Index>> = OnceLock::new();
    let Some(index) = INDEX.get_or_init(open).as_ref() else {
        return Vec::new();
    };
    let Ok(sparql) = CString::new(sparql) else {
        return Vec::new();
    };
    let Ok(binds) = binds
        .iter()
        .map(|(name, value)| CString::new(*value).map(|value| (*name, value)))
        .collect::<Result<Vec<_>, _>>()
    else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    // SAFETY: each object tinysparql returns is checked before use and released once.
    unsafe {
        let mut error: Error = std::ptr::null_mut();
        let statement = (index.query_statement)(index.connection, sparql.as_ptr(), std::ptr::null_mut(), &mut error);
        if statement.is_null() {
            eprintln!("contents: {}", take_error(error));
            return hits;
        }
        for (name, value) in &binds {
            (index.bind_string)(statement, name.as_ptr(), value.as_ptr());
        }
        let cursor = (index.execute)(statement, std::ptr::null_mut(), &mut error);
        glib::gobject_ffi::g_object_unref(statement.cast());
        if cursor.is_null() {
            eprintln!("contents: {}", take_error(error));
            return hits;
        }
        let text = |column| {
            let text = (index.get_string)(cursor, column, std::ptr::null_mut());
            (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy().to_string())
        };
        while (index.next)(cursor, std::ptr::null_mut(), &mut error) != 0 {
            let Some(path) = text(0).and_then(|url| gio::File::for_uri(&url).path()) else {
                continue;
            };
            hits.push(Hit { path, snippet: one_line(&text(1).unwrap_or_default()) });
        }
        if !error.is_null() {
            eprintln!("contents: {}", take_error(error));
        }
        glib::gobject_ffi::g_object_unref(cursor.cast());
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_typed_is_words_alone_the_last_still_growing() {
        assert_eq!(fts_query("Quarterly budg").as_deref(), Some("quarterly budg*"));
        assert_eq!(fts_query("季度預算").as_deref(), Some("季度預算*"));
        // Operators, quotes and brackets typed are not the query language's.
        assert_eq!(fts_query("a OR \"b\" (c) NOT-d*").as_deref(), Some("a or b c not d*"));
        assert_eq!(fts_query(" \"* "), None);
    }

    #[test]
    fn a_snippet_is_one_line() {
        assert_eq!(one_line("# Plan\nWe  migrate\tthe fleet"), "# Plan We migrate the fleet");
    }
}
