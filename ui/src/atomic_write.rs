//! Files a program keeps its own settings and state in: written whole or not at all, and one
//! that cannot be read set aside rather than written over.

// Each program uses part of this.
#![allow(dead_code)]

use std::{ffi::OsString, path::Path};

/// `path` with `suffix` after its name.
fn beside(path: &Path, suffix: &str) -> OsString {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name
}

/// Writes a file whole or not at all, so a crash midway leaves the one there before: written
/// beside it with its permissions, then moved over it, its folder made first. A file a link
/// there points to, as one from a dotfiles folder, is written there, the link kept.
pub fn write_atomic(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = &std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let partial = beside(path, ".partial");
    let written = std::fs::write(&partial, bytes)
        .and_then(|()| match std::fs::metadata(path) {
            Ok(meta) => std::fs::set_permissions(&partial, meta.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| std::fs::rename(&partial, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// Moves a file that cannot be read to `<name>.bad`, so what is saved next does not write
/// over what was in it.
pub fn set_aside(path: &Path) {
    let bad = beside(path, ".bad");
    match std::fs::rename(path, &bad) {
        Ok(()) => eprintln!("{}: cannot be read, kept as {}", path.display(), Path::new(&bad).display()),
        Err(err) => eprintln!("{}: {err}", path.display()),
    }
}

/// What the JSON file at `path` holds; none when there is no file, or when it cannot be read,
/// one that does not parse then set aside.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            eprintln!("{}: {err}", path.display());
            return None;
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(err) => {
            eprintln!("{}: {err}", path.display());
            set_aside(path);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_file_is_set_aside_before_it_is_saved_over() {
        // Named for the module, as a program may hold this file twice.
        let dir = std::env::temp_dir().join(format!("nekoland-{}-{}", module_path!().replace("::", "-"), std::process::id()));
        let path = dir.join("state/prefs.json");
        write_atomic(&path, b"{\"a\": 1,").unwrap();
        assert_eq!(read_json::<serde_json::Value>(&path), None);
        write_atomic(&path, b"{}").unwrap();
        assert_eq!(std::fs::read(dir.join("state/prefs.json.bad")).unwrap(), b"{\"a\": 1,");
        assert_eq!(read_json::<serde_json::Value>(&path), Some(serde_json::json!({})));
        assert!(!dir.join("state/prefs.json.partial").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
