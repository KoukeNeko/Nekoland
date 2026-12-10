//! Where fingers are on a touchpad, which libinput does not say: read from the devices it
//! opened, for two fingers swiping in from the right edge, which open the Notification
//! Center as the Mac's do, to be told from any other two-finger scroll. libinput begins a
//! two-finger scroll only once it has told it from a pinch, some 150 ms on, by when the
//! fingers are well in from the edge: where each touch landed is kept from the first
//! input libinput gets of it. Reading where fingers are takes nothing from what libinput reads.

use std::{
    os::fd::{AsFd, AsRawFd, OwnedFd},
    path::Path,
    sync::Mutex,
};

use smithay::reexports::{
    calloop::{generic::Generic, Interest, LoopHandle, Mode, PostAction},
    input::{Libinput, LibinputInterface},
};

use crate::Nekoland;

/// A touchpad libinput has open: a copy of its descriptor, its device number, and where
/// each touch on it now landed, by tracking ID, 0 at its left edge and 1 at its right.
struct Pad {
    device: libc::dev_t,
    fd: OwnedFd,
    landed: Vec<(i32, f64)>,
}

static PADS: Mutex<Vec<Pad>> = Mutex::new(Vec::new());

const ABS_MT_SLOT: u32 = 0x2f;
const ABS_MT_POSITION_X: u32 = 0x35;
const ABS_MT_TRACKING_ID: u32 = 0x39;
/// At most how many touches are read.
const MOST_SLOTS: usize = 16;

/// Opens devices as `T` does, keeping a copy of each touchpad to read where fingers are.
pub struct KeepOpened<T>(pub T);

impl<T: LibinputInterface> LibinputInterface for KeepOpened<T> {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> Result<OwnedFd, i32> {
        let fd = self.0.open_restricted(path, flags)?;
        // Only what has touches: not a keyboard, nor a mouse.
        if let (Some(device), Some(_), Ok(copy)) = (device_number(&fd), fingers_on(&fd), fd.try_clone()) {
            lock().push(Pad { device, fd: copy, landed: Vec::new() });
        }
        Ok(fd)
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        if let Some(device) = device_number(&fd) {
            lock().retain(|pad| pad.device != device);
        }
        self.0.close_restricted(fd);
    }
}

/// Notes where touches land on the touchpads each time libinput has input to read.
pub fn watch(handle: &LoopHandle<'_, Nekoland>, libinput: &Libinput) {
    let Ok(fd) = libinput.as_fd().try_clone_to_owned() else {
        return;
    };
    let watched = handle.insert_source(Generic::new(fd, Interest::READ, Mode::Level), |_, _, _| {
        note_landings();
        Ok(PostAction::Continue)
    });
    if let Err(err) = watched {
        tracing::warn!("touchpad edges: {err}");
    }
}

fn note_landings() {
    for pad in lock().iter_mut() {
        let Some(touches) = touches(&pad.fd) else {
            continue;
        };
        pad.landed.retain(|(id, _)| touches.iter().any(|(touch, _)| touch == id));
        for (id, x) in touches {
            if !pad.landed.iter().any(|(landed, _)| *landed == id) {
                pad.landed.push((id, x));
            }
        }
    }
}

fn lock() -> std::sync::MutexGuard<'static, Vec<Pad>> {
    PADS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn device_number(fd: &OwnedFd) -> Option<libc::dev_t> {
    // SAFETY: fstat fills the zeroed stat it is given, from an open descriptor.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    (unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) } == 0).then_some(stat.st_rdev)
}

/// Linux's ioctl number reading `size` bytes of evdev's `nr`.
const fn read_ioctl(nr: u32, size: usize) -> libc::c_ulong {
    ((2 << 30) | ((size as u32) << 16) | ((b'E' as u32) << 8) | nr) as libc::c_ulong
}

/// The least and most of an axis.
fn range(fd: &OwnedFd, axis: u32) -> Option<(i32, i32)> {
    let mut info = [0i32; 6];
    // SAFETY: EVIOCGABS writes one input_absinfo, six i32s, into `info`.
    let read = unsafe { libc::ioctl(fd.as_raw_fd(), read_ioctl(0x40 + axis, 24) as _, info.as_mut_ptr()) };
    (read >= 0).then_some((info[1], info[2]))
}

/// What each touch slot has for `axis`.
fn slots(fd: &OwnedFd, axis: u32, count: usize) -> Option<Vec<i32>> {
    let mut values = [0i32; MOST_SLOTS + 1];
    values[0] = axis as i32;
    let size = 4 * (count + 1);
    // SAFETY: EVIOCGMTSLOTS fills the axis's value for `count` slots after the code given.
    let read = unsafe { libc::ioctl(fd.as_raw_fd(), read_ioctl(0x0a, size) as _, values.as_mut_ptr()) };
    (read >= 0).then(|| values[1..=count].to_vec())
}

/// The touches on a touchpad, by tracking ID, each with how far across it is, 0 at its
/// left edge and 1 at its right; none for what has no touches.
fn touches(fd: &OwnedFd) -> Option<Vec<(i32, f64)>> {
    let (_, last_slot) = range(fd, ABS_MT_SLOT)?;
    let (left, right) = range(fd, ABS_MT_POSITION_X).filter(|(left, right)| right > left)?;
    let count = usize::try_from(last_slot + 1).ok()?.min(MOST_SLOTS);
    let ids = slots(fd, ABS_MT_TRACKING_ID, count)?;
    let xs = slots(fd, ABS_MT_POSITION_X, count)?;
    Some(
        ids.into_iter()
            .zip(xs)
            .filter(|(id, _)| *id >= 0)
            .map(|(id, x)| (id, f64::from(x - left) / f64::from(right - left)))
            .collect(),
    )
}

fn fingers_on(fd: &OwnedFd) -> Option<Vec<f64>> {
    Some(touches(fd)?.into_iter().map(|(_, x)| x).collect())
}

/// Where two fingers on a touchpad landed across it, if two are on one: the touchpad, and
/// how far across it each landed.
pub fn two_fingers() -> Option<(libc::dev_t, [f64; 2])> {
    lock().iter().find_map(|pad| {
        let touches = touches(&pad.fd)?;
        let [(a, now_a), (b, now_b)] = touches.as_slice() else {
            return None;
        };
        let landed = |id, now| pad.landed.iter().find(|(landed, _)| landed == id).map_or(now, |(_, x)| *x);
        Some((pad.device, [landed(a, *now_a), landed(b, *now_b)]))
    })
}

/// How far across `device` its fingers are now, on average, while two or more are on it.
pub fn fingers_across(device: libc::dev_t) -> Option<f64> {
    let pads = lock();
    let pad = pads.iter().find(|pad| pad.device == device)?;
    let fingers = fingers_on(&pad.fd)?;
    (fingers.len() >= 2).then(|| fingers.iter().sum::<f64>() / fingers.len() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_numbers_are_linuxs() {
        // EVIOCGABS(ABS_MT_POSITION_X) and EVIOCGMTSLOTS(68), as linux/input.h makes them.
        assert_eq!(read_ioctl(0x40 + ABS_MT_POSITION_X, 24), 0x8018_4575);
        assert_eq!(read_ioctl(0x0a, 68), 0x8044_450a);
    }
}
