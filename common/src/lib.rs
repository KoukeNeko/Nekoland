//! What the compositor and Nekoland's own programs share, each built once here where every
//! program included the file as its own.

/// Files a program keeps its own settings and state in.
pub mod atomic_write;
/// The GPU's readings.
pub mod gpu;
/// Talking to the compositor over its socket.
pub mod ipc;
/// The lights: OpenRGB's SDK and what they are set to.
pub mod lighting {
    pub mod engine;
    pub mod sdk;
}
/// The measures of a menu.
// shortcut: still in the compositor's folder, changed there as this was written; move it
// beside the others once that is in.
#[path = "../../src/menu_size.rs"]
pub mod menu_size;
/// What is read of processes and the machine.
pub mod proc;
/// The corners of what Nekoland draws.
pub mod radius;
/// What a program at rest hands back to the system.
pub mod rest;
