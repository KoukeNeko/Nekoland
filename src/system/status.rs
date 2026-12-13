//! The system's own items in the menu bar, as on the Mac: the network and the battery; and
//! what the control center reads besides: the display's brightness, the Wi-Fi networks,
//! whether there is Bluetooth, and what plays. The sound is `sound`'s.

use std::{collections::HashMap, net::Ipv4Addr, path::Path, process::Command, time::Duration};

use smithay::reexports::calloop::channel::Sender;

use crate::dbus::Event;

/// How often the network and the battery are looked at in sysfs.
const POWER_AND_NETWORK_POLL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    pub percent: u32,
    pub muted: bool,
}

/// The readings of the battery the time left is worked out from, before which the Mac says
/// it is still calculating.
const SETTLE_READINGS: u32 = 5;

/// The computer's own battery, as the kernel tells it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    /// Plugged in and full, or held below full to spare it.
    pub plugged_full: bool,
    /// On the power adapter rather than running on the battery.
    pub adapter: bool,
    /// Minutes until it is empty, or full while it charges; none while that settles.
    pub minutes: Option<u32>,
}

/// Where the kernel lists the power supplies; `NEKOLAND_POWER_SUPPLY` names a folder laid out
/// the same to stand in for them, to try the battery's parts where there is none, as in WSL.
pub(crate) fn power_supplies() -> std::path::PathBuf {
    std::env::var_os("NEKOLAND_POWER_SUPPLY").map_or_else(|| "/sys/class/power_supply".into(), Into::into)
}

/// A battery from its files, as `read` reads them by name; a mouse's or a keyboard's, whose
/// scope is "Device", is not the computer's. Whether it is on the adapter is left to its status.
fn battery_from(read: impl Fn(&str) -> String) -> Option<Battery> {
    if read("type").trim() != "Battery" || read("scope").trim() == "Device" {
        return None;
    }
    let status = read("status");
    let status = status.trim();
    Some(Battery {
        percent: read("capacity").trim().parse::<u8>().ok()?.min(100),
        charging: status == "Charging",
        plugged_full: status == "Full" || status == "Not charging",
        adapter: status != "Discharging",
        minutes: None,
    })
}

/// How much a battery holds now and full, and how fast it fills or empties, all in the
/// same unit: energy and power, or charge and current, as the kernel counts.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Charge {
    now: f64,
    full: f64,
    rate: f64,
}

fn charge_from(read: impl Fn(&str) -> String) -> Option<Charge> {
    let number = |name: &str| read(name).trim().parse::<f64>().ok();
    let (now, full, rate) = match number("energy_now") {
        Some(now) => (now, number("energy_full")?, number("power_now")?),
        None => (number("charge_now")?, number("charge_full")?, number("current_now")?),
    };
    // Some drivers give the current as negative while it empties.
    Some(Charge { now, full, rate: rate.abs() })
}

/// The first of the computer's batteries and what it holds, and whether an adapter is
/// plugged in: a mains or USB supply online, or, with none listed, the battery not emptying.
// shortcut: a second battery, as some ThinkPads have, is left out; weigh them by their energy
// once one is seen.
fn read_battery() -> Option<(Battery, Option<Charge>)> {
    let mut supplies: Vec<std::path::PathBuf> =
        std::fs::read_dir(power_supplies()).ok()?.flatten().map(|entry| entry.path()).collect();
    supplies.sort();
    let reader = |path: &std::path::Path| {
        let path = path.to_path_buf();
        move |name: &str| std::fs::read_to_string(path.join(name)).unwrap_or_default()
    };
    let (mut battery, charge) =
        supplies.iter().find_map(|path| Some((battery_from(reader(path))?, charge_from(reader(path)))))?;
    let adapters: Vec<bool> = supplies
        .iter()
        .map(|path| reader(path))
        .filter(|read| matches!(read("type").trim(), "Mains" | "USB") && read("scope").trim() != "Device")
        .map(|read| read("online").trim() == "1")
        .collect();
    if !adapters.is_empty() {
        battery.adapter = adapters.contains(&true);
    }
    Some((battery, charge))
}

/// The rate the battery fills or empties at, averaged since it last began or stopped
/// charging, for the time left.
#[derive(Default)]
struct Estimate {
    charging: bool,
    rate: f64,
    readings: u32,
}

impl Estimate {
    /// Minutes until empty, or full while charging; none for the first `SETTLE_READINGS`
    /// after it begins or stops charging, and none on the adapter while it does not charge.
    fn minutes(&mut self, battery: &Battery, charge: Option<Charge>) -> Option<u32> {
        if battery.charging != self.charging {
            *self = Self { charging: battery.charging, ..Self::default() };
        }
        let charge = charge.filter(|charge| charge.rate > 0.0 && (battery.charging || !battery.adapter))?;
        self.rate = if self.readings == 0 { charge.rate } else { self.rate * 0.8 + charge.rate * 0.2 };
        self.readings += 1;
        if self.readings < SETTLE_READINGS {
            return None;
        }
        let left = if battery.charging { (charge.full - charge.now).max(0.0) } else { charge.now };
        let minutes = left / self.rate * 60.0;
        // Past an hour, to five minutes, so that the bar is not redrawn for every reading.
        let step = if minutes > 60.0 { 5.0 } else { 1.0 };
        Some(((minutes / step).round() * step) as u32)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    pub wireless: bool,
    pub interface: String,
    pub connected: bool,
    pub address: Option<Ipv4Addr>,
}

/// Watches the network and the battery on a thread, and says when either changes, so that
/// sysfs is never read on the compositor's.
pub fn watch_network_and_battery(events: Sender<Event>) {
    let spawned = std::thread::Builder::new()
        .name("nekoland-network".into())
        .spawn(move || {
            // The menu bar starts with neither, as it is told nothing until one is found.
            let (mut network, mut battery) = (None, None);
            let mut estimate = Estimate::default();
            let mut busy = crate::power::BusyApps::default();
            loop {
                let now = read_network();
                if now != network {
                    if events.send(Event::Network(now.clone())).is_err() {
                        return;
                    }
                    network = now;
                }
                let now = read_battery().map(|(mut now, charge)| {
                    now.minutes = estimate.minutes(&now, charge);
                    now
                });
                // Only a computer with a battery says which applications use much of it.
                if now.is_some() {
                    busy.read();
                }
                if now != battery {
                    if events.send(Event::Battery(now)).is_err() {
                        return;
                    }
                    battery = now;
                }
                std::thread::sleep(POWER_AND_NETWORK_POLL);
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("no network or battery item: {err}");
    }
}

/// Reads which way up the computer is from iio-sensor-proxy, where there is an
/// accelerometer, and says so whenever it turns.
pub fn watch_orientation(events: Sender<Event>) {
    let spawned = std::thread::Builder::new().name("nekoland-orientation".into()).spawn(move || {
        let read = || -> zbus::Result<()> {
            let bus = zbus::blocking::Connection::system()?;
            let proxy = zbus::blocking::Proxy::new(&bus, SENSOR_PROXY, "/net/hadess/SensorProxy", SENSOR_PROXY)?;
            if !proxy.get_property::<bool>("HasAccelerometer")? {
                return Ok(());
            }
            proxy.call_method("ClaimAccelerometer", &())?;
            let mut last = String::new();
            loop {
                let now: String = proxy.get_property("AccelerometerOrientation")?;
                if now != last && now != "undefined" {
                    if events.send(Event::Orientation(now.clone())).is_err() {
                        return Ok(());
                    }
                    last = now;
                }
                std::thread::sleep(ORIENTATION_POLL);
            }
        };
        // Without iio-sensor-proxy, or an accelerometer, there is nothing to turn.
        if let Err(err) = read() {
            tracing::debug!("no orientation: {err}");
        }
    });
    if let Err(err) = spawned {
        tracing::warn!("no orientation: {err}");
    }
}

const SENSOR_PROXY: &str = "net.hadess.SensorProxy";
const ORIENTATION_POLL: std::time::Duration = std::time::Duration::from_millis(500);

/// The display's brightness in percent, from its backlight; none without one.
pub fn read_brightness() -> Option<u32> {
    let output = Command::new("brightnessctl")
        .args(["--class=backlight", "--machine-readable", "info"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_brightness(&String::from_utf8_lossy(&output.stdout))
}

/// brightnessctl says "device,class,current,percent%,max".
fn parse_brightness(text: &str) -> Option<u32> {
    text.lines()
        .next()?
        .split(',')
        .nth(3)?
        .strip_suffix('%')?
        .parse()
        .ok()
}

/// Runs a program on a thread of its own, which waits for it so that it leaves nothing
/// behind; what it is given goes to it as it is, not through a shell.
pub fn run(program: &str, args: &[&str]) {
    let mut command = Command::new(program);
    command.args(args);
    let program = program.to_string();
    std::thread::spawn(move || match command.status() {
        Ok(status) if !status.success() => tracing::warn!("{program}: {status}"),
        Ok(_) => {}
        Err(err) => tracing::warn!("{program}: {err}"),
    });
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wifi {
    pub on: bool,
    pub networks: Vec<WifiNetwork>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: u32,
    pub active: bool,
    /// Whether joining it takes a password.
    pub secure: bool,
}

/// How many networks the control center lists, the strongest.
const WIFI_SHOWN: usize = 6;

/// Wi-Fi as NetworkManager sees it; none without NetworkManager or a wireless device.
pub fn read_wifi() -> Option<Wifi> {
    let nmcli = |args: &[&str]| {
        let output = Command::new("nmcli").args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let on = nmcli(&["-t", "-f", "WIFI", "radio"])?.trim() == "enabled";
    let list = nmcli(&[
        "-t",
        "-f",
        "IN-USE,SIGNAL,SECURITY,SSID",
        "device",
        "wifi",
        "list",
        "--rescan",
        "no",
    ])?;
    Some(Wifi {
        on,
        networks: parse_wifi(&list),
    })
}

/// nmcli's terse lines, "*:72:WPA2:Home", with colons in the name escaped; a network heard
/// through several access points is listed once, by its strongest.
fn parse_wifi(text: &str) -> Vec<WifiNetwork> {
    let mut networks: Vec<WifiNetwork> = Vec::new();
    for line in text.lines() {
        let mut fields = line.splitn(4, ':');
        let (Some(in_use), Some(signal), Some(security), Some(ssid)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let ssid = ssid.replace("\\:", ":").replace("\\\\", "\\");
        let Ok(signal) = signal.parse() else {
            continue;
        };
        if ssid.is_empty() {
            continue;
        }
        let network = WifiNetwork {
            ssid,
            signal,
            active: in_use == "*",
            // OWE encrypts without a password.
            secure: !matches!(security, "" | "--" | "OWE"),
        };
        match networks.iter_mut().find(|known| known.ssid == network.ssid) {
            Some(known) => {
                known.active |= network.active;
                known.signal = known.signal.max(network.signal);
            }
            None => networks.push(network),
        }
    }
    networks.sort_by_key(|network| (!network.active, std::cmp::Reverse(network.signal)));
    networks.truncate(WIFI_SHOWN);
    networks
}

/// The Wi-Fi networks NetworkManager keeps a connection for, by the connection's name.
// shortcut: a connection's name is taken for its network's, which NetworkManager names it
// unless renamed; read each one's 802-11-wireless.ssid once a renamed one is met.
pub fn read_known_wifi() -> Vec<String> {
    let Ok(output) = Command::new("nmcli").args(["-t", "-f", "TYPE,NAME", "connection", "show"]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("802-11-wireless:"))
        .map(|name| name.replace("\\:", ":").replace("\\\\", "\\"))
        .collect()
}

/// A wired device as NetworkManager has it: its interface, whether it is connected, and
/// its first IPv4 address.
#[derive(Clone, Debug, PartialEq)]
pub struct Wired {
    pub interface: String,
    pub connected: bool,
    pub address: Option<String>,
}

pub fn read_wired() -> Vec<Wired> {
    let shown = Command::new("nmcli")
        .args(["-t", "-f", "GENERAL.DEVICE,GENERAL.TYPE,GENERAL.STATE,IP4.ADDRESS", "device", "show"])
        .output();
    match shown {
        Ok(output) if output.status.success() => parse_wired(&String::from_utf8_lossy(&output.stdout)),
        _ => Vec::new(),
    }
}

/// nmcli's `KEY:value` lines, a block for each device with a blank line between; the
/// ethernet ones. Its state is NetworkManager's number, 100 once connected.
fn parse_wired(text: &str) -> Vec<Wired> {
    text.split("\n\n")
        .filter_map(|block| {
            let field = |key: &str| block.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(':'));
            if field("GENERAL.TYPE")? != "ethernet" {
                return None;
            }
            Some(Wired {
                interface: field("GENERAL.DEVICE")?.to_string(),
                connected: field("GENERAL.STATE")?.starts_with("100 "),
                address: field("IP4.ADDRESS[1]").and_then(|address| address.split('/').next()).map(str::to_string),
            })
        })
        .collect()
}

/// Joins a network with what NetworkManager has kept for it; when that is not enough, as
/// for a network with a password not joined before, Settings asks for what it needs.
pub fn join_wifi(ssid: &str) {
    let ssid = ssid.to_string();
    std::thread::spawn(move || {
        let joined = Command::new("nmcli")
            .args(["device", "wifi", "connect", &ssid])
            .output();
        match joined {
            Ok(output) if output.status.success() => return,
            Ok(output) => tracing::warn!("nmcli: {}", String::from_utf8_lossy(&output.stderr).trim()),
            Err(err) => {
                tracing::warn!("nmcli: {err}");
                return;
            }
        }
        if let Err(err) = Command::new("nekoland-settings")
            .env("NEKOLAND_SETTINGS_PAGE", "Wi-Fi")
            .env("NEKOLAND_WIFI_JOIN", &ssid)
            .status()
        {
            tracing::warn!("nekoland-settings: {err}");
        }
    });
}

/// Whether the computer has a Bluetooth adapter.
pub fn has_bluetooth() -> bool {
    std::fs::read_dir("/sys/class/bluetooth").is_ok_and(|mut adapters| adapters.next().is_some())
}

/// A program playing, or able to play, through MPRIS.
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub bus: String,
    pub app: String,
    pub title: String,
    pub artist: String,
    /// A local picture of what plays, as its cover.
    pub art: Option<String>,
    pub playing: bool,
    pub album: String,
    /// How long what plays is, in seconds, when the player says.
    pub length: Option<f64>,
    /// The player's name for what plays, which seeking to a time needs.
    pub trackid: Option<String>,
}

const MPRIS: &str = "org.mpris.MediaPlayer2";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";

/// The player to show: one that plays, or else the first with something to play.
pub fn read_player() -> Option<Player> {
    use zbus::{blocking::Connection, zvariant::OwnedValue};
    let connection = Connection::session().ok()?;
    let reply = connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .ok()?;
    let (names,) = reply.body().deserialize::<(Vec<String>,)>().ok()?;
    let all = |bus: &str, interface: &str| -> Option<HashMap<String, OwnedValue>> {
        let reply = connection
            .call_method(
                Some(bus),
                MPRIS_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &(interface,),
            )
            .ok()?;
        Some(
            reply
                .body()
                .deserialize::<(HashMap<String, OwnedValue>,)>()
                .ok()?
                .0,
        )
    };
    let mut players: Vec<Player> = names
        .iter()
        .filter(|name| name.starts_with(&format!("{MPRIS}.")))
        .filter_map(|bus| {
            let player = all(bus, &format!("{MPRIS}.Player"))?;
            let text = |value: &OwnedValue| String::try_from(value.clone()).ok();
            let metadata: HashMap<String, OwnedValue> = player
                .get("Metadata")
                .and_then(|value| HashMap::try_from(value.clone()).ok())
                .unwrap_or_default();
            let title = metadata.get("xesam:title").and_then(text).unwrap_or_default();
            if title.is_empty() {
                return None;
            }
            let artist = metadata
                .get("xesam:artist")
                .and_then(|value| Vec::<String>::try_from(value.clone()).ok())
                .map(|artists| artists.join("、"))
                .unwrap_or_default();
            let art = metadata
                .get("mpris:artUrl")
                .and_then(text)
                .and_then(|url| url.strip_prefix("file://").map(String::from));
            let album = metadata.get("xesam:album").and_then(text).unwrap_or_default();
            // Players send it as a signed or an unsigned number of microseconds.
            let length = metadata.get("mpris:length").and_then(|value| {
                i64::try_from(value.clone())
                    .ok()
                    .or_else(|| u64::try_from(value.clone()).ok().map(|n| n as i64))
            });
            let trackid = metadata
                .get("mpris:trackid")
                .and_then(|value| zbus::zvariant::OwnedObjectPath::try_from(value.clone()).ok())
                .map(|path| path.to_string());
            let app = all(bus, MPRIS)
                .and_then(|root| root.get("Identity").and_then(text))
                .unwrap_or_default();
            Some(Player {
                bus: bus.clone(),
                app,
                title,
                artist,
                art,
                playing: player.get("PlaybackStatus").and_then(text).as_deref() == Some("Playing"),
                album,
                length: length.filter(|&n| n > 0).map(|n| n as f64 / 1e6),
                trackid,
            })
        })
        .collect();
    players.sort_by_key(|player| !player.playing);
    players.into_iter().next()
}

/// Asks a player to `method`, as PlayPause or Next.
pub fn player_command(bus: &str, method: &str) {
    let connection = match zbus::blocking::Connection::session() {
        Ok(connection) => connection,
        Err(err) => return tracing::warn!("{bus}: {err}"),
    };
    if let Err(err) = connection.call_method(
        Some(bus),
        MPRIS_PATH,
        Some(&*format!("{MPRIS}.Player")),
        method,
        &(),
    ) {
        tracing::warn!("{bus}: {method}: {err}");
    }
}

/// Where a player is in what it plays, in seconds. Not part of `Player`, which is compared
/// to see whether to draw again, and this changes all the time.
pub fn read_position(bus: &str) -> Option<f64> {
    let connection = zbus::blocking::Connection::session().ok()?;
    let reply = connection
        .call_method(
            Some(bus),
            MPRIS_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(format!("{MPRIS}.Player"), "Position"),
        )
        .ok()?;
    let (value,) = reply.body().deserialize::<(zbus::zvariant::OwnedValue,)>().ok()?;
    Some(i64::try_from(value).ok()? as f64 / 1e6)
}

/// Asks a player to play what it plays from `seconds` in.
pub fn player_seek(bus: &str, trackid: &str, seconds: f64) {
    let (Ok(connection), Ok(track)) = (
        zbus::blocking::Connection::session(),
        zbus::zvariant::ObjectPath::try_from(trackid),
    ) else {
        return tracing::warn!("{bus}: cannot seek {trackid}");
    };
    if let Err(err) = connection.call_method(
        Some(bus),
        MPRIS_PATH,
        Some(&*format!("{MPRIS}.Player")),
        "SetPosition",
        &(track, (seconds.max(0.0) * 1e6) as i64),
    ) {
        tracing::warn!("{bus}: SetPosition: {err}");
    }
}

/// The interface the computer is most likely online through: the first one that is up,
/// or else the first one there is.
fn read_network() -> Option<Network> {
    let addresses = ipv4_addresses();
    let mut interfaces: Vec<Network> = std::fs::read_dir("/sys/class/net")
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let interface = entry.file_name().to_string_lossy().to_string();
            let dir = entry.path();
            // Loopback, bridges and the like have no device of their own.
            if !dir.join("device").exists() {
                return None;
            }
            let state = std::fs::read_to_string(dir.join("operstate")).unwrap_or_default();
            Some(Network {
                wireless: Path::new(&dir).join("wireless").exists(),
                connected: state.trim() == "up",
                address: addresses.get(&interface).copied(),
                interface,
            })
        })
        .collect();
    interfaces.sort_by_key(|network| (!network.connected, network.interface.clone()));
    interfaces.into_iter().next()
}

/// The first IPv4 address of each interface, by its name.
fn ipv4_addresses() -> HashMap<String, Ipv4Addr> {
    let mut found = HashMap::new();
    // SAFETY: getifaddrs hands over a list that stays valid until freeifaddrs, and the
    // address of an AF_INET entry is a sockaddr_in.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut entry = list;
        while !entry.is_null() {
            let address = (*entry).ifa_addr;
            if !address.is_null() && i32::from((*address).sa_family) == libc::AF_INET {
                let name = std::ffi::CStr::from_ptr((*entry).ifa_name).to_string_lossy().into_owned();
                let address = &*(address as *const libc::sockaddr_in);
                found.entry(name).or_insert_with(|| Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)));
            }
            entry = (*entry).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wired_devices_are_read_from_nmcli() {
        let text = "GENERAL.DEVICE:eno1\nGENERAL.TYPE:ethernet\nGENERAL.STATE:100 (connected)\n\
            IP4.ADDRESS[1]:192.168.1.5/24\nIP4.ADDRESS[2]:10.0.0.2/8\n\n\
            GENERAL.DEVICE:wlp9s0\nGENERAL.TYPE:wifi\nGENERAL.STATE:100 (connected)\n\n\
            GENERAL.DEVICE:enp5s0\nGENERAL.TYPE:ethernet\nGENERAL.STATE:20 (unavailable)\n";
        assert_eq!(
            parse_wired(text),
            [
                Wired { interface: "eno1".into(), connected: true, address: Some("192.168.1.5".into()) },
                Wired { interface: "enp5s0".into(), connected: false, address: None },
            ]
        );
    }

    /// A supply's files, as `name=value` lines.
    fn files(lines: &'static str) -> impl Fn(&str) -> String {
        move |name: &str| {
            lines.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('=')).unwrap_or_default().to_string()
        }
    }

    #[test]
    fn the_computers_battery_is_read() {
        let battery = |percent, charging, plugged_full, adapter| Battery { percent, charging, plugged_full, adapter, minutes: None };
        assert_eq!(
            battery_from(files("type=Battery\ncapacity=57\nstatus=Charging")),
            Some(battery(57, true, false, true))
        );
        assert_eq!(
            battery_from(files("type=Battery\nscope=System\ncapacity=100\nstatus=Full")),
            Some(battery(100, false, true, true))
        );
        assert_eq!(battery_from(files("type=Battery\ncapacity=40\nstatus=Discharging")), Some(battery(40, false, false, false)));
        assert_eq!(battery_from(files("type=Battery\nscope=Device\ncapacity=80\nstatus=Discharging")), None);
        assert_eq!(battery_from(files("type=Mains")), None);
    }

    #[test]
    fn the_time_left_settles_before_it_is_told() {
        let charge = charge_from(files("energy_now=30000000\nenergy_full=60000000\npower_now=15000000"));
        assert_eq!(charge, Some(Charge { now: 30e6, full: 60e6, rate: 15e6 }));
        let by_charge = charge_from(files("charge_now=2000\ncharge_full=4000\ncurrent_now=-1000"));
        assert_eq!(by_charge, Some(Charge { now: 2000.0, full: 4000.0, rate: 1000.0 }));

        let on_battery = Battery { percent: 50, charging: false, plugged_full: false, adapter: false, minutes: None };
        let mut estimate = Estimate::default();
        let told: Vec<Option<u32>> = (0..SETTLE_READINGS).map(|_| estimate.minutes(&on_battery, charge)).collect();
        // Two hours at 15 W from 30 Wh, once settled.
        assert_eq!(told.last(), Some(&Some(120)));
        assert!(told[..told.len() - 1].iter().all(Option::is_none));
        // Plugged in it starts again, to an hour to fill 30 Wh more at 30 W.
        let charging = Battery { charging: true, adapter: true, ..on_battery };
        let faster = charge.map(|charge| Charge { rate: 30e6, ..charge });
        assert_eq!(estimate.minutes(&charging, faster), None);
        let told: Vec<Option<u32>> = (1..SETTLE_READINGS).map(|_| estimate.minutes(&charging, faster)).collect();
        assert_eq!(told.last(), Some(&Some(60)));
        // Full on the adapter there is nothing to wait for.
        let full = Battery { charging: false, plugged_full: true, adapter: true, ..on_battery };
        assert_eq!(estimate.minutes(&full, charge), None);
    }

    #[test]
    fn wifi_networks_are_read_from_nmcli() {
        let list = "*:72:WPA2:Home\n:40:WPA2:Home\n:80:--:Caf\\:e\n:20::\n:55:WPA2 802.1X:Office\n";
        assert_eq!(
            parse_wifi(list),
            vec![
                WifiNetwork {
                    ssid: "Home".into(),
                    signal: 72,
                    active: true,
                    secure: true
                },
                WifiNetwork {
                    ssid: "Caf:e".into(),
                    signal: 80,
                    active: false,
                    secure: false
                },
                WifiNetwork {
                    ssid: "Office".into(),
                    signal: 55,
                    active: false,
                    secure: true
                },
            ]
        );
    }

    #[test]
    fn brightness_is_read_from_brightnessctl() {
        assert_eq!(
            parse_brightness("intel_backlight,backlight,4800,50%,9600\n"),
            Some(50)
        );
        assert_eq!(parse_brightness(""), None);
    }
}
