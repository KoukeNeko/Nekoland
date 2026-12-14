//! Electron apps' window buttons and menus, and Chromium browsers' menus, as Nekoland's, in each
//! app as it starts: what to change in the app's executable is found once for each build of
//! Electron (`patterns`), kept in the cache by its build ID, and made in the code the program has
//! loaded, before Electron's own code runs; the file is left as it is.

mod patterns;
mod webview;

use std::ffi::OsStr;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use patterns::{Change, Image, Segment};

/// `PT_LOAD` and `PT_NOTE`; `NT_GNU_BUILD_ID`.
const LOAD: u32 = 1;
const NOTE: u32 = 4;
const BUILD_ID: u32 = 3;
const PAGE: usize = 4096;

#[repr(C)]
struct Phdr {
    kind: u32,
    flags: u32,
    _offset: u64,
    vaddr: u64,
    _paddr: u64,
    filesz: u64,
    memsz: u64,
    _align: u64,
}

#[repr(C)]
struct DlPhdrInfo {
    addr: usize,
    _name: *const c_char,
    phdr: *const Phdr,
    phnum: u16,
}

#[repr(C)]
struct DlInfo {
    fname: *const c_char,
    _fbase: *mut c_void,
    _sname: *const c_char,
    _saddr: *mut c_void,
}

extern "C" {
    fn dl_iterate_phdr(
        callback: unsafe extern "C" fn(*mut DlPhdrInfo, usize, *mut c_void) -> c_int,
        data: *mut c_void,
    ) -> c_int;
    fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
    fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
}

/// The program's own executable as loaded: where it is, and its segments.
struct Program {
    base: usize,
    segments: &'static [Phdr],
}

unsafe extern "C" fn first(info: *mut DlPhdrInfo, _: usize, data: *mut c_void) -> c_int {
    let info = &*info;
    *(data as *mut Option<Program>) = Some(Program {
        base: info.addr,
        segments: std::slice::from_raw_parts(info.phdr, info.phnum.into()),
    });
    1
}

/// Only the main process of Electron, or of a Chromium browser started by its wrapper script,
/// which sets CHROME_WRAPPER beside the browser: not their renderers and helpers (`--type=`),
/// nor Electron run as Node, nor the programs the wrapper runs before the browser.
unsafe extern "C" fn init() {
    let electron = (super::find(c"napi_module_register").is_some() || chrome())
        && std::env::var_os("ELECTRON_RUN_AS_NODE").is_none()
        && fs::read("/proc/self/cmdline").is_ok_and(|line| {
            !line
                .split(|&byte| byte == 0)
                .any(|arg| arg.starts_with(b"--type="))
        });
    if !electron {
        return;
    }
    if let Ok(exe) = fs::read_link("/proc/self/exe") {
        webview::init(&exe);
    }
    let mut program = None;
    dl_iterate_phdr(first, &mut program as *mut Option<Program> as *mut c_void);
    let (Some(program), Some(this)) = (program, this_library()) else {
        return;
    };
    let Some(id) = build_id(&program) else {
        return;
    };
    let Some(cache) = std::env::var_os("XDG_CACHE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache")))
    else {
        return;
    };
    let cache = cache.join("nekoland/electron").join(id);
    // Found again when this library is newer, which may find more, or measures that have changed.
    let fresh = |kept: &Path| {
        let modified = |path: &Path| fs::metadata(path).and_then(|meta| meta.modified()).ok();
        modified(kept).is_some_and(|kept| modified(&this).is_some_and(|this| kept >= this))
    };
    let plan = match fs::read_to_string(&cache) {
        Ok(plan) if fresh(&cache) => plan,
        _ => match find_plan(&program, &cache) {
            Ok(plan) => plan,
            Err(error) => {
                eprintln!("nekoland: {}: {error}", cache.display());
                return;
            }
        },
    };
    if let Err(error) = apply(&program, &plan) {
        eprintln!("nekoland: Electron left as it is: {error}");
    }
}

/// Whether this is the browser that CHROME_WRAPPER, its wrapper script, starts beside it.
fn chrome() -> bool {
    let Some(wrapper) = std::env::var_os("CHROME_WRAPPER") else {
        return false;
    };
    fs::read_link("/proc/self/exe").is_ok_and(|exe| exe.parent() == Path::new(&wrapper).parent())
}

/// Finds the changes in the program's executable and keeps them, as lines of `address before
/// after` in hex; what could not be found is kept too, as a comment, so it is not looked for
/// again on each start.
unsafe fn find_plan(program: &Program, cache: &Path) -> std::io::Result<String> {
    let segments = program
        .segments
        .iter()
        .filter(|phdr| phdr.kind == LOAD)
        .map(|phdr| Segment {
            flags: phdr.flags,
            vaddr: phdr.vaddr as usize,
            bytes: std::slice::from_raw_parts(
                (program.base + phdr.vaddr as usize) as *const u8,
                phdr.filesz as usize,
            ),
        })
        .collect();
    let image = Image {
        segments,
        headers_end: program.segments.as_ptr() as usize - program.base
            + std::mem::size_of_val(program.segments),
    };
    // The executable is another's to read: what it holds is not trusted to be as expected.
    let found = std::panic::catch_unwind(|| patterns::changes(&image))
        .unwrap_or_else(|_| Err("Electron's code could not be read as expected".into()));
    let hex = |bytes: &[u8]| {
        bytes.iter().fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
    };
    let plan = match found {
        Ok(changes) => changes
            .iter()
            .fold(String::new(), |mut plan, (at, before, after)| {
                let _ = writeln!(plan, "{at:x} {} {}", hex(before), hex(after));
                plan
            }),
        Err(error) => format!("# {error}\n"),
    };
    if let Some(dir) = cache.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = cache.with_extension(format!("{}", std::process::id()));
    fs::File::create(&partial)?.write_all(plan.as_bytes())?;
    fs::rename(&partial, cache)?;
    Ok(plan)
}

/// The file of this library.
fn this_library() -> Option<PathBuf> {
    let mut info = DlInfo {
        fname: std::ptr::null(),
        _fbase: std::ptr::null_mut(),
        _sname: std::ptr::null(),
        _saddr: std::ptr::null_mut(),
    };
    if unsafe { dladdr(this_library as *const c_void, &mut info) } == 0 || info.fname.is_null() {
        return None;
    }
    let this = OsStr::from_bytes(unsafe { CStr::from_ptr(info.fname) }.to_bytes());
    Some(PathBuf::from(this))
}

/// The build ID of the program's executable, in hex.
unsafe fn build_id(program: &Program) -> Option<String> {
    for note in program.segments.iter().filter(|phdr| phdr.kind == NOTE) {
        let notes = std::slice::from_raw_parts(
            (program.base + note.vaddr as usize) as *const u8,
            note.memsz as usize,
        );
        let mut at = 0;
        while at + 12 <= notes.len() {
            let word = |at: usize| u32::from_ne_bytes(notes[at..at + 4].try_into().unwrap()) as usize;
            let (name, desc, kind) = (word(at), word(at + 4), word(at + 8) as u32);
            let desc_at = at + 12 + name.next_multiple_of(4);
            let next = desc_at + desc.next_multiple_of(4);
            if next > notes.len() {
                break;
            }
            if kind == BUILD_ID && notes[at + 12..at + 12 + name] == *b"GNU\0" {
                return Some(
                    notes[desc_at..desc_at + desc]
                        .iter()
                        .fold(String::new(), |mut id, byte| {
                            let _ = write!(id, "{byte:02x}");
                            id
                        }),
                );
            }
            at = next;
        }
    }
    None
}

fn parse(plan: &str) -> Result<Vec<Change>, String> {
    let hex = |text: &str| -> Option<Vec<u8>> {
        (text.is_ascii() && text.len().is_multiple_of(2))
            .then(|| {
                (0..text.len())
                    .step_by(2)
                    .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
                    .collect()
            })
            .flatten()
    };
    plan.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut words = line.split(' ');
            let change = (|| {
                let at = usize::from_str_radix(words.next()?, 16).ok()?;
                let (before, after) = (hex(words.next()?)?, hex(words.next()?)?);
                (words.next().is_none() && before.len() == after.len() && !before.is_empty())
                    .then_some((at, before, after))
            })();
            change.ok_or_else(|| format!("unreadable change {line:?}"))
        })
        .collect()
}

/// Makes every change or none: each in a loaded segment and on Electron's own bytes, or each
/// made already, as in an executable the old nekoland-conform-electron changed on disk.
unsafe fn apply(program: &Program, plan: &str) -> Result<(), String> {
    let changes = parse(plan)?;
    let mut places = Vec::new();
    for (at, before, after) in &changes {
        let segment = program
            .segments
            .iter()
            .find(|phdr| {
                phdr.kind == LOAD
                    && phdr.vaddr as usize <= *at
                    && at + before.len() <= (phdr.vaddr + phdr.filesz) as usize
            })
            .ok_or_else(|| format!("{at:#x} is not in the executable"))?;
        let place = std::slice::from_raw_parts_mut((program.base + at) as *mut u8, before.len());
        places.push((place, segment.flags, before, after));
    }
    if places.iter().all(|(place, _, _, after)| place[..] == after[..]) {
        return Ok(());
    }
    if let Some((place, ..)) = places
        .iter()
        .find(|(place, _, before, _)| place[..] != before[..])
    {
        return Err(format!(
            "{:#x} is not Electron's as expected",
            place.as_ptr() as usize - program.base
        ));
    }
    // Every page writable before any change, so none is made unless all are.
    let pages = |place: &[u8]| {
        let start = place.as_ptr() as usize & !(PAGE - 1);
        (
            start as *mut c_void,
            (place.as_ptr() as usize + place.len()).next_multiple_of(PAGE) - start,
        )
    };
    // PF_X, PF_W and PF_R are PROT_EXEC, PROT_WRITE and PROT_READ the other way round.
    let protection = |flags: u32| ((flags & 1) << 2 | (flags & 2) | (flags & 4) >> 2) as c_int;
    for (count, (place, flags, ..)) in places.iter().enumerate() {
        let (start, len) = pages(place);
        if mprotect(start, len, protection(*flags) | 2) != 0 {
            let error = std::io::Error::last_os_error();
            for (place, flags, ..) in &places[..count] {
                let (start, len) = pages(place);
                mprotect(start, len, protection(*flags));
            }
            return Err(format!("its code cannot be changed: {error}"));
        }
    }
    for (place, _, _, after) in &mut places {
        place.copy_from_slice(after);
    }
    for (place, flags, ..) in &places {
        let (start, len) = pages(place);
        mprotect(start, len, protection(*flags));
    }
    Ok(())
}

/// Runs when the library is loaded, before the program's own code.
#[used]
#[link_section = ".init_array"]
static INIT: unsafe extern "C" fn() = init;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_plan() {
        let plan = "# a comment\n\n51a7110 cccc 4883\na897055 9f64 1d02\n";
        assert_eq!(
            parse(plan).unwrap(),
            vec![
                (0x51a7110, vec![0xcc, 0xcc], vec![0x48, 0x83]),
                (0xa897055, vec![0x9f, 0x64], vec![0x1d, 0x02])
            ]
        );
        assert!(parse("10 cc 4883").is_err());
        assert!(parse("10 c 4").is_err());
        assert!(parse("zz cc 48").is_err());
    }
}
