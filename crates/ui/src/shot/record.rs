//! Recording the screen, or an area of it, through wf-recorder, which keeps on after 截圖
//! has gone: the recording is written down, for the same key to stop it.
//!
//! wf-recorder cannot pause, so a paused recording is in parts, one wf-recorder each, put
//! together when it stops.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use gtk::glib;

use super::{output, prefs::Prefs};

/// The recording going on, read by the menu bar for its buttons: its first line is the
/// process recording, or `paused`, and the rest as [`Recording::save`] writes them.
fn state_file() -> PathBuf {
    glib::user_runtime_dir().join("nekoland-record")
}

/// What wf-recorder says, for when it stops before it records.
fn log_file() -> PathBuf {
    glib::user_runtime_dir().join("nekoland-record.log")
}

/// The sink the system's sound and the microphone are mixed into, for both at once.
const MIX_SINK: &str = "nekoland-record";
const PAUSED: &str = "paused";

#[derive(Default)]
struct Recording {
    /// The wf-recorder recording now; none while paused.
    pid: Option<i32>,
    /// Where the whole recording goes once it stops.
    path: PathBuf,
    /// wf-recorder's arguments but its file, the same for every part.
    args: Vec<String>,
    /// The sound modules loaded for it, to unload as it stops.
    modules: Vec<String>,
    parts: Vec<PathBuf>,
    /// Whether the compositor shows clicks in it.
    clicks: bool,
}

impl Recording {
    fn load() -> Option<Recording> {
        let text = std::fs::read_to_string(state_file()).ok()?;
        let mut lines = text.lines();
        let first = lines.next()?.trim();
        let pid = if first == PAUSED {
            None
        } else {
            Some(first.parse().ok()?)
        };
        let mut recording = Recording {
            pid,
            path: lines.next()?.into(),
            ..Recording::default()
        };
        for line in lines {
            match line.split_once('\t') {
                Some(("arg", arg)) => recording.args.push(arg.into()),
                Some(("module", module)) => recording.modules.push(module.into()),
                Some(("part", part)) => recording.parts.push(part.into()),
                _ => recording.clicks |= line == "clicks",
            }
        }
        Some(recording)
    }

    fn save(&self) {
        let mut text = match self.pid {
            Some(pid) => pid.to_string(),
            None => PAUSED.into(),
        };
        text += &format!("\n{}\n", self.path.display());
        for (key, values) in [("arg", &self.args), ("module", &self.modules)] {
            for value in values {
                text += &format!("{key}\t{value}\n");
            }
        }
        for part in &self.parts {
            text += &format!("part\t{}\n", part.display());
        }
        if self.clicks {
            text += "clicks\n";
        }
        if let Err(err) = std::fs::write(state_file(), text) {
            eprintln!("nekoland-shot: {err}");
        }
    }

    /// Whether it records, or is paused, rather than having ended by itself.
    fn is_on(&self) -> bool {
        self.pid.is_none_or(alive)
    }

    /// Starts wf-recorder on the next part; on failure, what it said.
    fn record_part(&mut self) -> Result<(), String> {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let extension = self.path.extension().unwrap_or_default().to_string_lossy();
        let part = self
            .path
            .with_file_name(format!(".{stem}.{}.{extension}", self.parts.len() + 1));
        let log = std::fs::File::create(log_file()).map_err(|err| err.to_string())?;
        let mut child = Command::new("wf-recorder")
            .args(&self.args)
            .arg("-f")
            .arg(&part)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => "需要 wf-recorder".to_string(),
                _ => err.to_string(),
            })?;
        // An encoder, a display or a sound source it cannot open stops it within moments.
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            if let Ok(Some(_)) = child.try_wait() {
                let _ = std::fs::remove_file(&part);
                let said = std::fs::read_to_string(log_file()).unwrap_or_default();
                return Err(said
                    .lines()
                    .rev()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or_default()
                    .into());
            }
        }
        self.pid = Some(child.id() as i32);
        self.parts.push(part);
        self.save();
        Ok(())
    }

    /// Lets wf-recorder finish its part.
    fn end_part(&mut self) {
        let Some(pid) = self.pid.take() else {
            return;
        };
        // SAFETY: a signal to a process; nothing of this one's memory is involved.
        unsafe {
            libc::kill(pid, libc::SIGINT);
        }
        for _ in 0..50 {
            if !alive(pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Puts the parts together where the recording goes; HEVC is marked `hvc1` on the way, for
    /// QuickTime and Apple's devices to play it.
    fn join(&self) -> Result<(), String> {
        let parts: Vec<&PathBuf> = self
            .parts
            .iter()
            .filter(|part| std::fs::metadata(part).is_ok_and(|meta| meta.len() > 0))
            .collect();
        let hevc = self
            .args
            .iter()
            .any(|arg| arg.starts_with("hevc") || arg == "libx265");
        if let ([part], false) = (parts.as_slice(), hevc) {
            return std::fs::rename(part, &self.path).map_err(|err| err.to_string());
        }
        if parts.is_empty() {
            return Err("沒有錄到畫面".into());
        }
        let list = glib::user_runtime_dir().join("nekoland-record.txt");
        // The concat demuxer's quoting: a quote ends, is escaped, and starts again.
        let mut lines = String::new();
        for part in &parts {
            let name = part.display().to_string().replace('\'', r"'\''");
            let _ = writeln!(lines, "file '{name}'");
        }
        std::fs::write(&list, lines).map_err(|err| err.to_string())?;
        let mut command = Command::new("ffmpeg");
        command
            .args(["-v", "error", "-y", "-f", "concat", "-safe", "0", "-i"])
            .arg(&list);
        command.args(["-c", "copy"]);
        if hevc {
            command.args(["-tag:v", "hvc1"]);
        }
        let out = command
            .arg(&self.path)
            .stdin(Stdio::null())
            .output()
            .map_err(|err| err.to_string())?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            return Err(said.lines().last().unwrap_or("無法合併錄影").to_string());
        }
        for part in &self.parts {
            let _ = std::fs::remove_file(part);
        }
        Ok(())
    }
}

fn alive(pid: i32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Whether a recording goes on, paused or not.
pub fn is_recording() -> bool {
    Recording::load().is_some_and(|recording| recording.is_on())
}

fn pactl(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn unload(modules: &[String]) {
    // The loopbacks first, then the sink they play into.
    for module in modules.iter().rev() {
        if pactl(&["unload-module", module]).is_none() {
            eprintln!("nekoland-shot: could not unload sound module {module}");
        }
    }
}

/// The source to record sound from, as `audio` in the preferences says, and the modules
/// loaded to make it; `None` for no sound.
fn sound_source(audio: &str) -> Option<(String, Vec<String>)> {
    let system = || Some(format!("{}.monitor", pactl(&["get-default-sink"])?));
    let microphone = || pactl(&["get-default-source"]);
    match audio {
        "microphone" => Some((microphone()?, Vec::new())),
        "system" => Some((system()?, Vec::new())),
        "both" => {
            // wf-recorder records from one source: both are played into a sink of their own.
            let (system, microphone) = (system()?, microphone()?);
            let mut modules = vec![pactl(&[
                "load-module",
                "module-null-sink",
                &format!("sink_name={MIX_SINK}"),
                "sink_properties=device.description=螢幕錄影",
            ])?];
            for source in [system, microphone] {
                match pactl(&[
                    "load-module",
                    "module-loopback",
                    &format!("source={source}"),
                    &format!("sink={MIX_SINK}"),
                    "latency_msec=20",
                ]) {
                    Some(module) => modules.push(module),
                    None => {
                        unload(&modules);
                        return None;
                    }
                }
            }
            Some((format!("{MIX_SINK}.monitor"), modules))
        }
        _ => None,
    }
}

/// The encoders to try for `format`, in turn: the GPU's, at a constant quality, as its
/// default rate blurs text at 4K, and then the processor's.
fn encoders(format: &str) -> [&'static [&'static str]; 2] {
    match format {
        "hevc" => [
            &["-c", "hevc_nvenc", "-p", "rc=vbr", "-p", "cq=24", "-p", "b=0"],
            // libx265 keeps RGB, which few players play.
            &["-c", "libx265", "-x", "yuv420p"],
        ],
        _ => [
            &["-c", "h264_nvenc", "-p", "rc=vbr", "-p", "cq=21", "-p", "b=0"],
            &["-c", "libx264"],
        ],
    }
}

/// Starts recording `area`, in points, or every display.
pub fn start(area: Option<(f64, f64, f64, f64)>) {
    let prefs = Prefs::load();
    // As the Mac's, where 儲存位置 says, which is Videos until one is chosen.
    let folder = if prefs.folder.is_empty() {
        glib::user_special_dir(glib::UserDirectory::Videos).unwrap_or_else(glib::home_dir)
    } else {
        prefs.folder()
    };
    let stamp = glib::DateTime::now_local()
        .ok()
        .and_then(|now| now.format("%Y-%m-%d %H.%M.%S").ok())
        .map(|stamp| stamp.to_string())
        .unwrap_or_default();
    if let Err(err) = std::fs::create_dir_all(&folder) {
        return output::notify("無法錄影", &err.to_string(), None, 5000, None);
    }
    let mut capture = Vec::new();
    match area {
        Some((x, y, w, h)) => {
            capture.push("-g".to_string());
            capture.push(format!("{},{} {}x{}", x.round(), y.round(), w.round(), h.round()));
        }
        // wf-recorder records one display, and with more than one asks which on its input;
        // the first the compositor lists is the main one.
        None => {
            let displays = super::ipc::msg("displays").unwrap_or_default();
            if let Some(name) = displays
                .lines()
                .find(|line| line.ends_with("\ton"))
                .and_then(|line| line.split('\t').next())
            {
                capture.push("-o".to_string());
                capture.push(name.to_string());
            }
        }
    }
    let wanted_sound = prefs.record_audio != "none";
    let (source, modules) = sound_source(&prefs.record_audio).unzip();
    if let Some(source) = &source {
        capture.push(format!("--audio={source}"));
    }
    let mut recording = Recording {
        path: folder.join(format!("螢幕錄影 {stamp}.mp4")),
        modules: modules.unwrap_or_default(),
        clicks: prefs.record_clicks,
        ..Recording::default()
    };
    let mut failure = String::new();
    for encoder in encoders(&prefs.record_format) {
        recording.args = capture
            .iter()
            .cloned()
            .chain(encoder.iter().map(ToString::to_string))
            .collect();
        match recording.record_part() {
            Ok(()) => break,
            Err(err) => failure = err,
        }
    }
    if recording.pid.is_none() {
        unload(&recording.modules);
        return output::notify("無法錄影", &failure, None, 5000, None);
    }
    if wanted_sound && source.is_none() {
        output::notify("錄影沒有聲音", "找不到聲音裝置", None, 5000, None);
    }
}

/// Pauses the recording, or goes on with it.
pub fn pause() {
    let Some(mut recording) = Recording::load().filter(Recording::is_on) else {
        return;
    };
    if recording.pid.is_some() {
        recording.end_part();
        recording.save();
    } else if let Err(err) = recording.record_part() {
        output::notify("無法繼續錄影", &err, None, 5000, None);
    }
}

/// Stops the recording, waits for wf-recorder to finish the file, and says where it is.
pub fn stop() {
    let Some(mut recording) = Recording::load() else {
        return;
    };
    let _ = std::fs::remove_file(state_file());
    // One that ended by itself is kept as far as it went.
    recording.end_part();
    unload(&recording.modules);
    if let Err(err) = recording.join() {
        return output::notify("無法儲存錄影", &err, None, 5000, None);
    }
    let path = recording.path;
    // Its first frame, for the notice to show as the Mac's thumbnail does.
    let poster = glib::user_runtime_dir().join("nekoland-record.png");
    let drawn = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(&path)
        .args(["-frames:v", "1"])
        .arg(&poster)
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    let poster = drawn.then(|| super::img::Img::load(&poster).ok()).flatten();
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let uri = glib::filename_to_uri(&path, None).ok().map(|uri| uri.to_string());
    output::notify(
        "螢幕錄影已儲存",
        &name,
        poster.as_ref(),
        8000,
        uri.map(|uri| {
            Box::new(move || {
                if let Err(err) =
                    gtk::gio::AppInfo::launch_default_for_uri(&uri, None::<&gtk::gio::AppLaunchContext>)
                {
                    eprintln!("nekoland-shot: {err}");
                }
            }) as Box<dyn Fn()>
        }),
    );
}
