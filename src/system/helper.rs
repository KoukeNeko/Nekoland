//! What comes from outside, a service's answer or a file of any kind, is read in a process
//! of its own: `nekoland JOB ARGS`, this same program, which says what it finds as lines of
//! JSON. A crash, a hang or the memory of reading it ends there, and the session stays.

use std::{
    ffi::{OsStr, OsString},
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

use serde::{de::DeserializeOwned, Serialize};

/// Seconds a helper may take before the kernel ends it; the readers and requests in it give
/// up long before.
const SECONDS: u32 = 60;
/// This program, also once the file it was started from has been replaced.
const THIS_PROGRAM: &str = "/proc/self/exe";
/// The menus' library, which what the compositor starts is given, has nothing to do here.
const PRELOAD: &str = "LD_PRELOAD";

/// The jobs, and what does each in the helper.
const JOBS: [(&str, fn(&[OsString])); 2] =
    [("lyrics", crate::lyrics::answer), ("fileinfo", crate::fileinfo::answer)];

/// Does the job this process was started for and tells that it was, or tells that it was
/// started as anything else.
pub fn run() -> bool {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let Some((job, arguments)) = arguments.split_first() else {
        return false;
    };
    let Some((_, answer)) = JOBS.iter().find(|(name, _)| job == name) else {
        return false;
    };
    // SAFETY: only sets this process's alarm, which ends it.
    unsafe { libc::alarm(SECONDS) };
    answer(arguments);
    true
}

/// In the helper: tells the compositor `thing`.
pub fn say<T: Serialize>(thing: &T) {
    let mut out = std::io::stdout().lock();
    // The compositor having gone, there is nobody to tell.
    if serde_json::to_writer(&mut out, thing).is_ok() {
        let _ = out.write_all(b"\n").and_then(|()| out.flush());
    }
}

/// Has a helper do `job` and hands `each` what it says, as it says it, until it ends: called
/// on a thread. A helper that crashed has said less, which is all that comes of it.
pub fn ask<T: DeserializeOwned>(job: &str, arguments: &[&OsStr], each: impl FnMut(T)) -> std::io::Result<()> {
    ask_program(THIS_PROGRAM, job, arguments, each)
}

fn ask_program<T: DeserializeOwned>(
    program: &str,
    job: &str,
    arguments: &[&OsStr],
    mut each: impl FnMut(T),
) -> std::io::Result<()> {
    let mut helper = Command::new(program)
        .arg(job)
        .args(arguments)
        .env_remove(PRELOAD)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let said = helper.stdout.take().map(BufReader::new);
    for line in said.into_iter().flat_map(BufRead::lines).map_while(Result::ok) {
        match serde_json::from_str(&line) {
            Ok(thing) => each(thing),
            Err(err) => tracing::warn!("the {job} helper said what cannot be read: {err}"),
        }
    }
    let ended = helper.wait()?;
    if !ended.success() {
        tracing::warn!("the {job} helper ended badly: {ended}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_that_crashes_leaves_what_it_had_said() {
        // It says one thing, something unreadable, another thing, and is killed.
        let script = "echo '[1,2]'; echo nonsense; echo '[3]'; kill -9 $$; echo '[4]'";
        let mut heard: Vec<Vec<u8>> = Vec::new();
        ask_program("sh", "-c", &[OsStr::new(script)], |said| heard.push(said)).unwrap();
        assert_eq!(heard, [vec![1, 2], vec![3]]);
    }

    #[test]
    fn every_job_has_its_own_name() {
        let mut names: Vec<&str> = JOBS.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), JOBS.len());
        // `msg` and the flags are the compositor's own.
        assert!(names.iter().all(|name| *name != "msg" && !name.starts_with('-')));
    }
}
