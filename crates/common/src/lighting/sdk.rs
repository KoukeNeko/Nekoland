//! OpenRGB's SDK, as its server speaks it on this computer: the controllers it found with their
//! modes, zones and lights, its profiles, and what changes them. Version 3 of the protocol is
//! asked for, which servers since 0.6 speak and later ones step down to.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// Where the server listens; Nekoland's install keeps it to this computer.
const ADDRESS: ([u8; 4], u16) = ([127, 0, 0, 1], 6742);
const PROTOCOL: u32 = 3;
const TIMEOUT: Duration = Duration::from_secs(3);
const MAGIC: &[u8; 4] = b"ORGB";
/// The longest answer taken, well past what a computer full of devices describes itself in.
const LONGEST: usize = 16 << 20;
/// The most of anything an answer counts that is believed: controllers, modes, zones, lights.
pub const MOST: usize = 4096;

const CONTROLLER_COUNT: u32 = 0;
const CONTROLLER_DATA: u32 = 1;
const PROTOCOL_VERSION: u32 = 40;
const CLIENT_NAME: u32 = 50;
const PROFILE_LIST: u32 = 150;
const SAVE_PROFILE: u32 = 151;
const LOAD_PROFILE: u32 = 152;
const DELETE_PROFILE: u32 = 153;
const RESIZE_ZONE: u32 = 1000;
const UPDATE_LEDS: u32 = 1050;
const UPDATE_MODE: u32 = 1101;
const SAVE_MODE: u32 = 1102;

pub const HAS_SPEED: u32 = 1 << 0;
pub const HAS_DIRECTION_LR: u32 = 1 << 1;
pub const HAS_DIRECTION_UD: u32 = 1 << 2;
pub const HAS_BRIGHTNESS: u32 = 1 << 4;
pub const HAS_MODE_SPECIFIC_COLOR: u32 = 1 << 6;
pub const MANUAL_SAVE: u32 = 1 << 8;
pub const COLOR_PER_LED: u32 = 1;
pub const COLOR_MODE_SPECIFIC: u32 = 2;
pub const DIRECTION_LEFT: u32 = 0;
pub const DIRECTION_RIGHT: u32 = 1;
pub const DIRECTION_UP: u32 = 2;
pub const DIRECTION_DOWN: u32 = 3;

/// The kinds of device OpenRGB tells of, by its numbers.
pub const MOTHERBOARD: i32 = 0;
pub const DRAM: i32 = 1;
pub const GPU: i32 = 2;
pub const COOLER: i32 = 3;
pub const LED_STRIP: i32 = 4;
pub const KEYBOARD: i32 = 5;
pub const MOUSE: i32 = 6;

pub type Rgb = [u8; 3];

#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub name: String,
    pub value: i32,
    pub flags: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub colors_min: u32,
    pub colors_max: u32,
    pub speed: u32,
    pub brightness: u32,
    pub direction: u32,
    pub color_mode: u32,
    pub colors: Vec<Rgb>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub name: String,
    pub leds_min: u32,
    pub leds_max: u32,
    pub leds: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Controller {
    /// Its place in the server's list, which is how it is addressed.
    pub index: u32,
    pub kind: i32,
    pub name: String,
    pub vendor: String,
    pub location: String,
    pub serial: String,
    pub active: usize,
    pub modes: Vec<Mode>,
    pub zones: Vec<Zone>,
    /// Each light's color now, in order.
    pub colors: Vec<Rgb>,
}

impl Controller {
    /// What it is kept as across restarts, where its place in the list may change.
    pub fn key(&self) -> String {
        format!("{}@{}", self.name, self.location)
    }
}

pub struct Sdk {
    stream: TcpStream,
}

impl Sdk {
    pub fn connect() -> io::Result<Self> {
        let stream = TcpStream::connect_timeout(&SocketAddr::from(ADDRESS), TIMEOUT)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut sdk = Sdk { stream };
        sdk.send(0, PROTOCOL_VERSION, &PROTOCOL.to_le_bytes())?;
        let server = Reader::new(&sdk.receive(PROTOCOL_VERSION)?).u32()?;
        if server < PROTOCOL {
            return Err(io::Error::new(io::ErrorKind::Unsupported, format!("OpenRGB server speaks protocol {server}")));
        }
        sdk.send(0, CLIENT_NAME, b"Nekoland\0")?;
        Ok(sdk)
    }

    fn send(&mut self, device: u32, id: u32, data: &[u8]) -> io::Result<()> {
        let mut packet = Vec::with_capacity(16 + data.len());
        packet.extend_from_slice(MAGIC);
        for word in [device, id, data.len() as u32] {
            packet.extend_from_slice(&word.to_le_bytes());
        }
        packet.extend_from_slice(data);
        self.stream.write_all(&packet)
    }

    /// The next answer to `id`; what the server says unasked, as that its list changed, is passed over.
    fn receive(&mut self, id: u32) -> io::Result<Vec<u8>> {
        loop {
            let mut header = [0; 16];
            self.stream.read_exact(&mut header)?;
            if &header[..4] != MAGIC {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "not an OpenRGB packet"));
            }
            let word = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
            if word(12) as usize > LONGEST {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "OpenRGB's answer is too long"));
            }
            let mut data = vec![0; word(12) as usize];
            self.stream.read_exact(&mut data)?;
            if word(8) == id {
                return Ok(data);
            }
        }
    }

    pub fn controllers(&mut self) -> io::Result<Vec<Controller>> {
        self.send(0, CONTROLLER_COUNT, &[])?;
        let count = Reader::new(&self.receive(CONTROLLER_COUNT)?).u32()?;
        if count as usize > MOST {
            return Err(too_many());
        }
        (0..count)
            .map(|index| {
                self.send(index, CONTROLLER_DATA, &PROTOCOL.to_le_bytes())?;
                parse_controller(index, &self.receive(CONTROLLER_DATA)?)
            })
            .collect()
    }

    pub fn profiles(&mut self) -> io::Result<Vec<String>> {
        self.send(0, PROFILE_LIST, &[])?;
        let data = self.receive(PROFILE_LIST)?;
        let mut reader = Reader::new(&data);
        reader.u32()?;
        (0..reader.count()?).map(|_| reader.string()).collect()
    }

    pub fn save_profile(&mut self, name: &str) -> io::Result<()> {
        self.send(0, SAVE_PROFILE, &terminated(name))
    }

    pub fn load_profile(&mut self, name: &str) -> io::Result<()> {
        self.send(0, LOAD_PROFILE, &terminated(name))
    }

    pub fn delete_profile(&mut self, name: &str) -> io::Result<()> {
        self.send(0, DELETE_PROFILE, &terminated(name))
    }

    /// Puts the controller in its mode at `index`, set as `mode` says.
    pub fn update_mode(&mut self, device: u32, index: usize, mode: &Mode) -> io::Result<()> {
        self.send(device, UPDATE_MODE, &mode_packet(index, mode))
    }

    /// Keeps the mode at `index` in the controller itself, for when nothing sets it.
    pub fn save_mode(&mut self, device: u32, index: usize, mode: &Mode) -> io::Result<()> {
        self.send(device, SAVE_MODE, &mode_packet(index, mode))
    }

    pub fn update_leds(&mut self, device: u32, colors: &[Rgb]) -> io::Result<()> {
        let mut data = Vec::with_capacity(6 + colors.len() * 4);
        data.extend_from_slice(&(6 + colors.len() as u32 * 4).to_le_bytes());
        data.extend_from_slice(&(colors.len() as u16).to_le_bytes());
        for color in colors {
            data.extend_from_slice(&[color[0], color[1], color[2], 0]);
        }
        self.send(device, UPDATE_LEDS, &data)
    }

    pub fn resize_zone(&mut self, device: u32, zone: u32, leds: u32) -> io::Result<()> {
        let mut data = zone.to_le_bytes().to_vec();
        data.extend_from_slice(&leds.to_le_bytes());
        self.send(device, RESIZE_ZONE, &data)
    }
}

fn too_many() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "OpenRGB's answer counts too many")
}

fn terminated(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn mode_packet(index: usize, mode: &Mode) -> Vec<u8> {
    let body = mode_bytes(mode);
    let mut data = ((8 + body.len()) as u32).to_le_bytes().to_vec();
    data.extend_from_slice(&(index as i32).to_le_bytes());
    data.extend_from_slice(&body);
    data
}

/// A mode as the protocol lays it out, in the controller's description and in what sets it.
pub(crate) fn mode_bytes(mode: &Mode) -> Vec<u8> {
    let mut data = string_bytes(&mode.name);
    data.extend_from_slice(&mode.value.to_le_bytes());
    for word in [
        mode.flags,
        mode.speed_min,
        mode.speed_max,
        mode.brightness_min,
        mode.brightness_max,
        mode.colors_min,
        mode.colors_max,
        mode.speed,
        mode.brightness,
        mode.direction,
        mode.color_mode,
    ] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    data.extend_from_slice(&(mode.colors.len() as u16).to_le_bytes());
    for color in &mode.colors {
        data.extend_from_slice(&[color[0], color[1], color[2], 0]);
    }
    data
}

fn string_bytes(text: &str) -> Vec<u8> {
    let bytes = terminated(text);
    let mut data = (bytes.len() as u16).to_le_bytes().to_vec();
    data.extend_from_slice(&bytes);
    data
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, at: 0 }
    }

    fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let bytes = self
            .data
            .get(self.at..self.at + count)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "OpenRGB's answer ended early"))?;
        self.at += count;
        Ok(bytes)
    }

    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn i32(&mut self) -> io::Result<i32> {
        Ok(self.u32()? as i32)
    }

    /// How many of something follow, up to `MOST`.
    fn count(&mut self) -> io::Result<u16> {
        let count = self.u16()?;
        if usize::from(count) > MOST {
            return Err(too_many());
        }
        Ok(count)
    }

    fn string(&mut self) -> io::Result<String> {
        let length = self.u16()? as usize;
        let bytes = self.take(length)?;
        Ok(String::from_utf8_lossy(bytes.strip_suffix(&[0]).unwrap_or(bytes)).into_owned())
    }

    fn colors(&mut self) -> io::Result<Vec<Rgb>> {
        let count = self.count()?;
        (0..count)
            .map(|_| self.take(4).map(|color| [color[0], color[1], color[2]]))
            .collect()
    }

    fn mode(&mut self) -> io::Result<Mode> {
        Ok(Mode {
            name: self.string()?,
            value: self.i32()?,
            flags: self.u32()?,
            speed_min: self.u32()?,
            speed_max: self.u32()?,
            brightness_min: self.u32()?,
            brightness_max: self.u32()?,
            colors_min: self.u32()?,
            colors_max: self.u32()?,
            speed: self.u32()?,
            brightness: self.u32()?,
            direction: self.u32()?,
            color_mode: self.u32()?,
            colors: self.colors()?,
        })
    }
}

fn parse_controller(index: u32, data: &[u8]) -> io::Result<Controller> {
    let mut reader = Reader::new(data);
    reader.u32()?;
    let kind = reader.i32()?;
    let name = reader.string()?;
    let vendor = reader.string()?;
    let _description = reader.string()?;
    let _version = reader.string()?;
    let serial = reader.string()?;
    let location = reader.string()?;
    let modes_count = reader.count()?;
    let active = reader.i32()?.max(0) as usize;
    let modes = (0..modes_count).map(|_| reader.mode()).collect::<io::Result<Vec<_>>>()?;
    let zones = (0..reader.count()?)
        .map(|_| {
            let name = reader.string()?;
            let _kind = reader.i32()?;
            let (leds_min, leds_max, leds) = (reader.u32()?, reader.u32()?, reader.u32()?);
            // A matrix's map, which nothing here lays lights out by.
            let map = reader.u16()? as usize;
            reader.take(map)?;
            Ok(Zone { name, leds_min, leds_max, leds })
        })
        .collect::<io::Result<Vec<_>>>()?;
    for _ in 0..reader.count()? {
        reader.string()?;
        reader.u32()?;
    }
    let colors = reader.colors()?;
    Ok(Controller { index, kind, name, vendor, location, serial, active, modes, zones, colors })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn breathing() -> Mode {
        Mode {
            name: "Breathing".into(),
            value: 2,
            flags: HAS_SPEED | HAS_BRIGHTNESS | HAS_MODE_SPECIFIC_COLOR,
            speed_min: 4,
            speed_max: 0,
            brightness_min: 0,
            brightness_max: 255,
            colors_min: 1,
            colors_max: 2,
            speed: 2,
            brightness: 200,
            direction: 0,
            color_mode: COLOR_MODE_SPECIFIC,
            colors: vec![[255, 46, 91]],
        }
    }

    /// A controller described as a server running protocol 3 describes it.
    #[test]
    fn reads_a_controller_back() {
        let mode = breathing();
        let mut data = vec![0; 4];
        data.extend_from_slice(&MOTHERBOARD.to_le_bytes());
        for text in ["ASUS PRIME B760M-A", "ASUS", "Aura", "1.0", "", "I2C: /dev/i2c-3"] {
            data.extend_from_slice(&string_bytes(text));
        }
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&0i32.to_le_bytes());
        data.extend_from_slice(&mode_bytes(&mode));
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&string_bytes("ARGB 1"));
        for word in [1u32, 0, 120, 60] {
            data.extend_from_slice(&word.to_le_bytes());
        }
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&string_bytes("LED 1"));
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&[1, 2, 3, 0]);

        let controller = parse_controller(4, &data).unwrap();
        assert_eq!(controller.name, "ASUS PRIME B760M-A");
        assert_eq!(controller.location, "I2C: /dev/i2c-3");
        assert_eq!(controller.modes, vec![mode]);
        assert_eq!(controller.zones, vec![Zone { name: "ARGB 1".into(), leds_min: 0, leds_max: 120, leds: 60 }]);
        assert_eq!(controller.colors, vec![[1, 2, 3]]);
        assert!(parse_controller(4, &data[..data.len() - 1]).is_err());
    }

    #[test]
    fn a_mode_packet_counts_itself() {
        let packet = mode_packet(3, &breathing());
        assert_eq!(u32::from_le_bytes(packet[..4].try_into().unwrap()) as usize, packet.len());
        assert_eq!(i32::from_le_bytes(packet[4..8].try_into().unwrap()), 3);
        assert_eq!(Reader::new(&packet[8..]).mode().unwrap(), breathing());
    }
}
