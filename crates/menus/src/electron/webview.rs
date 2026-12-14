//! ChatGPT's (Codex's) menu bar is the page's own, Radix's, drawn in HTML: Chromium's menus are
//! not used, so what `patterns` sets is never seen there. Its menus are set as Nekoland's in
//! the page's stylesheet instead: as the main process reads `webview/index.html` out of
//! `resources/webview.asar` to serve it, the comments and runs of white space of its inline
//! `<style>` give way to Nekoland's rules, so that the file keeps its length, which the app
//! sends as the page's Content-Length. The file on disk is left as it is.

use std::ffi::{c_int, c_void};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::mem::ManuallyDrop;
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::FromRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use common::{menu_size, radius};

/// The page as served: the archive it is read from, where it starts there, and its bytes.
struct Page {
    dev: u64,
    ino: u64,
    start: u64,
    bytes: Vec<u8>,
}

static PAGE: OnceLock<Page> = OnceLock::new();

/// Sets the page up to be served restyled, when the program beside `exe` has one.
pub fn init(exe: &Path) {
    let Some(archive) = exe.parent().map(|dir| dir.join("resources/webview.asar")) else {
        return;
    };
    if !archive.is_file() {
        return;
    }
    match page(&archive) {
        Ok(Some(page)) => {
            let _ = PAGE.set(page);
        }
        Ok(None) => {}
        Err(error) => eprintln!("nekoland: {}: {error}", archive.display()),
    }
}

/// The page in `archive`, restyled; none when it has no `<style>` with room for the rules.
fn page(archive: &Path) -> Result<Option<Page>, String> {
    let mut file = File::open(archive).map_err(|error| error.to_string())?;
    let meta = file.metadata().map_err(|error| error.to_string())?;
    // An asar archive: its header's length at 4, the header, a JSON object, at 16, the files
    // after the header.
    let mut head = [0u8; 16];
    file.read_exact(&mut head).map_err(|error| error.to_string())?;
    let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
    let (header_size, json_size) = (u64::from(word(4)), word(12) as usize);
    let mut json = vec![0; json_size];
    file.read_exact(&mut json).map_err(|error| error.to_string())?;
    let header: serde_json::Value = serde_json::from_slice(&json).map_err(|error| error.to_string())?;
    let entry = &header["files"]["webview"]["files"]["index.html"];
    let (Some(size), Some(offset)) = (
        entry["size"].as_u64(),
        entry["offset"]
            .as_str()
            .and_then(|offset| offset.parse::<u64>().ok()),
    ) else {
        return Err("no webview/index.html".into());
    };
    let start = 8 + header_size + offset;
    let mut html = vec![0; size as usize];
    file.seek(SeekFrom::Start(start))
        .map_err(|error| error.to_string())?;
    file.read_exact(&mut html).map_err(|error| error.to_string())?;
    Ok(restyle(&html, &rules()).map(|bytes| Page {
        dev: meta.dev(),
        ino: meta.ino(),
        start,
        bytes,
    }))
}

/// `html` with `rules` at the end of its first `<style>`, as long as it was; none where it
/// has no room for them.
fn restyle(html: &[u8], rules: &str) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(html).ok()?;
    let open = text.find("<style>")? + "<style>".len();
    let close = open + text[open..].find("</style>")?;
    let style = &text[open..close];
    let mut kept = String::with_capacity(style.len());
    let mut rest = style;
    while let Some(at) = rest.find("/*") {
        kept.push_str(&rest[..at]);
        rest = rest[at..].find("*/").map_or("", |end| &rest[at + end + 2..]);
    }
    kept.push_str(rest);
    let mut tight = kept.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
    tight.push_str(rules);
    if tight.len() > style.len() {
        return None;
    }
    tight.push_str(&" ".repeat(style.len() - tight.len()));
    Some([&html[..open], tight.as_bytes(), &html[close..]].concat())
}

/// Nekoland's menus, as the compositor draws them (src/shell/menubar/draw.rs, its colours
/// there too) and GTK's look sets them: the rows on the menu's glass, the gap around them,
/// a row lit in ink, a shortcut and an arrow in the ink's third tone, ending 10 and 6 from
/// the row's end, a label 6 clear of them, and the glass's tint as the configuration starts
/// with it, 80%, 60% of it in the dark.
fn rules() -> String {
    let (gap, corner, row_corner) = (radius::MENU_GAP, radius::MENU, radius::INNER);
    let (row, width, column, points) = (
        menu_size::ROW_HEIGHT,
        menu_size::MIN_WIDTH,
        menu_size::CHECK_COLUMN,
        menu_size::POINTS,
    );
    let line = menu_size::SEPARATOR_HEIGHT / 2;
    let below = menu_size::SEPARATOR_HEIGHT - line - 1;
    let menu = "[data-radix-menubar-content]";
    let item = format!("{menu} [role=menuitem]");
    let lit = format!("{item}:is([data-highlighted],[data-state=open]):not([data-disabled])");
    // A submenu has its first row level with the one it opens from; the app lifts it 4.
    let lift = gap - 4;
    format!(
        "{menu}{{--nk-ink:#17171a;--nk-ink-3:#6f6d72;--nk-on-ink:#fbfaf8;\
padding:{gap}px!important;min-width:{width}px!important;border-radius:{corner}px!important;\
background:rgb(251 250 248/.8)!important;backdrop-filter:blur(32px) saturate(1.8);\
box-shadow:inset 0 0 0 1px rgb(255 255 255/.12),0 0 14px 5px rgb(0 0 0/.15),\
0 0 5px 2px rgb(0 0 0/.1),0 0 0 1px rgb(0 0 0/.05)!important;color:var(--nk-ink)!important;\
font:500 {points}pt \"Ubuntu Sans\",\"Noto Sans CJK TC\",sans-serif!important}}\
[data-theme=dark] {menu}{{--nk-ink:#f1efea;--nk-ink-3:#939197;--nk-on-ink:#17171a;\
background:rgb(34 34 38/.48)!important}}\
{menu}:is([data-side=right],[data-side=left]){{margin-top:-{lift}px!important}}\
{item}{{box-sizing:border-box;display:flex;align-items:center;height:{row}px;margin:0!important;\
padding:0 10px 0 {column}px!important;border-radius:{row_corner}px!important;font:inherit!important;\
line-height:normal!important;color:var(--nk-ink)!important;opacity:1!important;background:none!important}}\
{item} .flex-1{{margin-right:6px}}\
{item} .ms-2{{margin-left:18px!important;font:inherit!important;color:var(--nk-ink-3)!important}}\
{item} svg{{margin:0 -4px 0 2px;color:var(--nk-ink-3)!important;opacity:1!important}}\
{lit}{{background:var(--nk-ink)!important;color:var(--nk-on-ink)!important}}\
{lit} :is(.ms-2,svg){{color:var(--nk-on-ink)!important}}\
{item}[data-disabled],{item}[data-disabled] .ms-2{{color:var(--nk-ink-3)!important}}\
{menu} [role=separator]{{height:1px!important;margin:{line}px 4px {below}px!important;\
background:color-mix(in srgb,var(--nk-ink) 12%,transparent)!important}}"
    )
}

type Pread = unsafe extern "C" fn(c_int, *mut c_void, usize, i64) -> isize;

/// The C library's `pread64`, which `pread` is too on 64-bit systems.
unsafe fn real_pread() -> Pread {
    static REAL: AtomicUsize = AtomicUsize::new(0);
    let mut real = REAL.load(Ordering::Acquire);
    if real == 0 {
        real = super::super::dlsym(super::super::NEXT, c"pread64".as_ptr()) as usize;
        REAL.store(real, Ordering::Release);
    }
    std::mem::transmute::<usize, Pread>(real)
}

/// What is read of the page out of its archive is the restyled page's.
unsafe fn served(fd: c_int, buf: *mut c_void, count: usize, offset: i64) -> isize {
    let read = real_pread()(fd, buf, count, offset);
    let Some(page) = PAGE.get() else {
        return read;
    };
    let (Ok(len), Ok(at)) = (u64::try_from(read), u64::try_from(offset)) else {
        return read;
    };
    let end = page.start + page.bytes.len() as u64;
    if at >= end || at + len <= page.start {
        return read;
    }
    let file = ManuallyDrop::new(File::from_raw_fd(fd));
    if !file
        .metadata()
        .is_ok_and(|meta| meta.dev() == page.dev && meta.ino() == page.ino)
    {
        return read;
    }
    let from = at.max(page.start);
    let to = (at + len).min(end);
    let out = std::slice::from_raw_parts_mut(buf as *mut u8, len as usize);
    out[(from - at) as usize..(to - at) as usize]
        .copy_from_slice(&page.bytes[(from - page.start) as usize..(to - page.start) as usize]);
    read
}

/// # Safety
/// As the C library's.
#[no_mangle]
pub unsafe extern "C" fn pread64(fd: c_int, buf: *mut c_void, count: usize, offset: i64) -> isize {
    served(fd, buf, count, offset)
}

/// # Safety
/// As the C library's.
#[no_mangle]
pub unsafe extern "C" fn pread(fd: c_int, buf: *mut c_void, count: usize, offset: i64) -> isize {
    served(fd, buf, count, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restyles_in_the_same_length() {
        let html = b"<head><style>\n  /* a note */\n  :root {\n    --a: 1;\n  }\n</style><script>x</script>";
        let after = restyle(html, "b{c:d}").unwrap();
        assert_eq!(after.len(), html.len());
        let text = String::from_utf8(after).unwrap();
        assert!(text.starts_with("<head><style>:root { --a: 1; }b{c:d}"), "{text}");
        assert!(text.ends_with("</style><script>x</script>"));
        assert!(restyle(html, &"x".repeat(40)).is_none());
    }
}
