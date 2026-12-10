//! What the system's hardware is used by, for the menu bar's island, as the Mac's: a camera
//! (green), a microphone (orange), the screen shared (purple), and the keyboard and mouse
//! read or driven by a program of the user's (blue); and which programs those are.

use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use smithay::reexports::calloop::channel::Sender;

use crate::{dbus::Event, state::Nekoland};

const POLL: Duration = Duration::from_secs(2);
/// How long after its last frame the screen still counts as shared: a recorder asks for
/// frames one after another.
const SHARING_LINGER: Duration = Duration::from_secs(1);
/// Each use's colour, as the Mac's.
pub const SCREEN: (f64, f64, f64) = (0.69, 0.32, 0.87);
pub const CAMERA: (f64, f64, f64) = (0.20, 0.78, 0.35);
pub const MICROPHONE: (f64, f64, f64) = (1.0, 0.58, 0.0);
pub const INPUT: (f64, f64, f64) = (0.04, 0.52, 1.0);
pub const AGENT: (f64, f64, f64) = (0.18, 0.78, 0.85);
/// Those whose devices programs use through them: who for is asked of the servers.
const SERVERS: [&str; 4] = ["pipewire", "wireplumber", "pipewire-pulse", "pulseaudio"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InUse {
    pub microphone: bool,
    pub camera: bool,
    pub screen: bool,
    /// A keyboard or mouse read (/dev/input) or driven (/dev/uinput).
    pub input: bool,
    /// An authorized background agent driving windows without stealing focus.
    pub agent: bool,
}

impl InUse {
    pub fn any(self) -> bool {
        self.microphone || self.camera || self.screen || self.input || self.agent
    }

    pub fn or(self, other: InUse) -> InUse {
        InUse {
            microphone: self.microphone || other.microphone,
            camera: self.camera || other.camera,
            screen: self.screen || other.screen,
            input: self.input || other.input,
            agent: self.agent || other.agent,
        }
    }
}

/// A program that uses some of it.
#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub pid: Option<i32>,
    pub name: String,
    /// What may name its desktop entry, the likeliest first.
    pub ids: Vec<String>,
    pub uses: InUse,
}

/// Whether the screen is shared, for the watcher to ask PipeWire whom with.
static SHARING: AtomicBool = AtomicBool::new(false);

/// Watches on a thread which devices the user's processes hold open, and whose, and says
/// when that changes.
pub fn watch_devices(events: Sender<Event>) {
    let spawned = std::thread::Builder::new()
        .name("nekoland-privacy".into())
        .spawn(move || {
            let mut last = (InUse::default(), Vec::new());
            loop {
                let now = devices_in_use();
                if now != last {
                    if events.send(Event::InUse(now.0, now.1.clone())).is_err() {
                        return;
                    }
                    last = now;
                }
                std::thread::sleep(POLL);
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("no hardware indicators: {err}");
    }
}

/// What is in use, and by which programs; the microphone's through the sound server are
/// the mixer's to tell.
/// shortcut: a Bluetooth microphone has no device file and is not seen here; the mixer's
/// recording streams still show who records from it.
fn devices_in_use() -> (InUse, Vec<User>) {
    let mut in_use = InUse::default();
    let mut users = Vec::new();
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return (in_use, users);
    };
    let own = std::process::id().to_string();
    let mut served_camera = false;
    for process in processes.flatten() {
        let pid = process.file_name();
        let Some(pid) = pid.to_str().filter(|pid| pid.bytes().all(|b| b.is_ascii_digit()) && *pid != own) else {
            continue;
        };
        // Other users' processes cannot be looked into, and are left out.
        let Ok(files) = std::fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        let mut uses = InUse::default();
        for target in files.flatten().filter_map(|file| std::fs::read_link(file.path()).ok()) {
            mark(&mut uses, &target);
        }
        if !uses.any() {
            continue;
        }
        in_use.microphone |= uses.microphone;
        in_use.camera |= uses.camera;
        let comm = std::fs::read_to_string(process.path().join("comm")).unwrap_or_default().trim().to_string();
        if SERVERS.contains(&comm.as_str()) {
            served_camera |= uses.camera;
            continue;
        }
        // The desktop's own parts, as the Mac leaves its own out.
        if comm.starts_with("nekoland") {
            continue;
        }
        in_use.input |= uses.input;
        let exe = std::fs::read_link(process.path().join("exe")).ok();
        let binary = exe.as_ref().and_then(|exe| exe.file_name()?.to_str().map(str::to_string));
        let mut ids: Vec<String> = binary.into_iter().collect();
        if !ids.contains(&comm) {
            ids.push(comm.clone());
        }
        users.push(User { pid: pid.parse().ok(), name: comm, ids, uses });
    }
    if served_camera || SHARING.load(Ordering::Relaxed) {
        let dump = std::process::Command::new("pw-dump").stderr(std::process::Stdio::null()).output();
        if let Some(dump) = dump.ok().filter(|dump| dump.status.success()) {
            users.extend(video_users(&String::from_utf8_lossy(&dump.stdout), SHARING.load(Ordering::Relaxed)));
        }
    }
    (in_use, users)
}

/// The programs a camera's or a shared screen's pictures run to through PipeWire, from
/// what `pw-dump` says: each running stream in that is video, or is linked from a video
/// source, as one that did not say its kind is; a camera's when what it is linked from is
/// one, else the screen's; one not linked yet is the screen's while it is shared. What the
/// program is, its process above all, its client tells where the stream does not.
fn video_users(dump: &str, sharing: bool) -> Vec<User> {
    use serde_json::Value;
    let objects: Vec<Value> = serde_json::from_str(dump).unwrap_or_default();
    let nodes = || objects.iter().filter(|object| object["type"] == "PipeWire:Interface:Node");
    let mut users: Vec<User> = Vec::new();
    for stream in nodes() {
        let props = &stream["info"]["props"];
        let class = props["media.class"].as_str().unwrap_or_default();
        if !class.starts_with("Stream/Input/") || stream["info"]["state"] != "running" {
            continue;
        }
        let source = objects
            .iter()
            .filter(|link| link["type"] == "PipeWire:Interface:Link" && link["info"]["input-node-id"] == stream["id"])
            .find_map(|link| nodes().find(|node| node["id"] == link["info"]["output-node-id"]));
        let from_video = source.is_some_and(|source| source["info"]["props"]["media.class"] == "Video/Source");
        if class != "Stream/Input/Video" && !from_video {
            continue;
        }
        let client = objects
            .iter()
            .find(|client| client["type"] == "PipeWire:Interface:Client" && client["id"] == props["client.id"]);
        let said = |key: &str| {
            let from = |props: &Value| match &props[key] {
                Value::String(said) if !said.is_empty() => Some(said.clone()),
                Value::Number(said) => Some(said.to_string()),
                _ => None,
            };
            from(props).or_else(|| client.and_then(|client| from(&client["info"]["props"])))
        };
        let camera = source.map_or(!sharing, |source| {
            let props = &source["info"]["props"];
            let name = props["node.name"].as_str().unwrap_or_default();
            ["v4l2", "libcamera"].iter().any(|api| props["device.api"] == *api || name.starts_with(&format!("{api}_")))
        });
        let Some(name) = said("application.name").or_else(|| said("application.process.binary")).or_else(|| said("node.name"))
        else {
            continue;
        };
        let uses = InUse { camera, screen: !camera, ..InUse::default() };
        let ids = ["application.id", "application.icon_name", "application.process.binary", "application.name"];
        users.push(User {
            pid: said("application.process.id").and_then(|pid| pid.parse().ok()),
            ids: ids.into_iter().filter_map(said).collect(),
            name,
            uses,
        });
    }
    users
}

/// Counts an open file if it is a camera, an ALSA device that records (its name ends in
/// `c`, for capture, as `pcmC0D0c` does), or a keyboard's or mouse's events, read or made.
fn mark(in_use: &mut InUse, target: &Path) {
    let Some(name) = target.to_str() else {
        return;
    };
    if name.starts_with("/dev/video") {
        in_use.camera = true;
    } else if name.strip_prefix("/dev/snd/pcm").is_some_and(|pcm| pcm.ends_with('c')) {
        in_use.microphone = true;
    } else if name.starts_with("/dev/input/event") || name == "/dev/uinput" {
        in_use.input = true;
    }
}

impl Nekoland {
    /// Notes that a recorder took a frame of the screen, with the process of the client that
    /// asked; a screenshot asks for no damage.
    pub fn note_screen_frame(&mut self, client: Option<i32>) {
        self.screen_shared_at = Some(Instant::now());
        // Named once, not at each of its frames.
        if let Some(pid) = client.filter(|&pid| self.menu_bar.screen_client.as_ref().is_none_or(|(known, _)| *known != pid)) {
            let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim().to_string();
            self.menu_bar.screen_client = Some((pid, name));
        }
    }

    /// Lets the menu bar know when the screen starts or stops being shared, or a background agent works.
    pub fn refresh_sharing(&mut self) {
        let sharing = self.screen_shared_at.is_some_and(|at| at.elapsed() < SHARING_LINGER);
        if sharing != self.menu_bar.in_use.screen {
            SHARING.store(sharing, Ordering::Relaxed);
            self.menu_bar.in_use.screen = sharing;
            if !sharing {
                self.menu_bar.screen_client = None;
            }
            self.menu_bar.items_revision += 1;
        }
        let agent_busy = self.agent.is_busy() && !self.is_locked();
        if agent_busy != self.menu_bar.in_use.agent {
            self.menu_bar.in_use.agent = agent_busy;
            self.menu_bar.items_revision += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cameras_recording_sound_devices_and_input_count() {
        let marked = |path: &str| {
            let mut in_use = InUse::default();
            mark(&mut in_use, Path::new(path));
            (in_use.microphone, in_use.camera, in_use.input)
        };
        assert_eq!(marked("/dev/video0"), (false, true, false));
        assert_eq!(marked("/dev/snd/pcmC0D0c"), (true, false, false));
        assert_eq!(marked("/dev/snd/pcmC0D0p"), (false, false, false));
        assert_eq!(marked("/dev/snd/controlC0"), (false, false, false));
        assert_eq!(marked("/dev/input/event3"), (false, false, true));
        assert_eq!(marked("/dev/uinput"), (false, false, true));
        assert_eq!(marked("/dev/input/mice"), (false, false, false));
        assert_eq!(marked("socket:[1234]"), (false, false, false));
    }

    #[test]
    fn video_streams_are_told_camera_from_screen_by_their_source() {
        let dump = r#"[
            {"id": 40, "type": "PipeWire:Interface:Node", "info": {"state": "running",
                "props": {"media.class": "Video/Source", "node.name": "v4l2_input.pci-0000_00_14.0"}}},
            {"id": 41, "type": "PipeWire:Interface:Node", "info": {"state": "running",
                "props": {"media.class": "Video/Source", "node.name": "xdpw_stream"}}},
            {"id": 50, "type": "PipeWire:Interface:Node", "info": {"state": "running",
                "props": {"media.class": "Stream/Input/Video", "application.name": "Zoom",
                          "application.process.id": 1234}}},
            {"id": 51, "type": "PipeWire:Interface:Node", "info": {"state": "running",
                "props": {"media.class": "Stream/Input/Video", "application.name": "OBS",
                          "application.process.binary": "obs", "application.process.id": "77"}}},
            {"id": 52, "type": "PipeWire:Interface:Node", "info": {"state": "suspended",
                "props": {"media.class": "Stream/Input/Video", "application.name": "Idle"}}},
            {"id": 53, "type": "PipeWire:Interface:Node", "info": {"state": "running",
                "props": {"media.class": "Stream/Input/Unknown", "application.name": "FakeMeet", "client.id": 36}}},
            {"id": 54, "type": "PipeWire:Interface:Node", "info": {"state": "running",
                "props": {"media.class": "Stream/Input/Audio", "application.name": "Recorder"}}},
            {"id": 36, "type": "PipeWire:Interface:Client", "info": {
                "props": {"application.process.id": "999", "application.process.binary": "gst-launch-1.0"}}},
            {"id": 60, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 40, "input-node-id": 50}},
            {"id": 61, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 41, "input-node-id": 51}},
            {"id": 62, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 40, "input-node-id": 53}}
        ]"#;
        let users = video_users(dump, true);
        // A stream that did not say it is video is one when linked from a video source, and
        // its client tells its process; a stream of sound is not one.
        assert_eq!(users.len(), 3);
        assert_eq!((users[2].name.as_str(), users[2].pid, users[2].uses.camera), ("FakeMeet", Some(999), true));
        assert_eq!(users[2].ids, ["gst-launch-1.0", "FakeMeet"]);
        assert_eq!((users[0].name.as_str(), users[0].pid, users[0].uses.camera), ("Zoom", Some(1234), true));
        assert_eq!((users[1].name.as_str(), users[1].pid, users[1].uses.screen), ("OBS", Some(77), true));
        assert_eq!(users[1].ids, ["obs", "OBS"]);
        assert!(video_users("not json", true).is_empty());
    }

    #[test]
    fn agent_use_is_included_in_any_and_or() {
        let agent_only = InUse {
            agent: true,
            ..InUse::default()
        };
        assert!(agent_only.any());
        assert!(!InUse::default().any());
        let combined = InUse {
            screen: true,
            ..InUse::default()
        }
        .or(agent_only);
        assert!(combined.screen && combined.agent);
    }
}
