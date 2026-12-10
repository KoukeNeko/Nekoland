//! What the compositor and Nekoland's own programs share, each built once here where every
//! program included the file as its own.

/// Shared wire types between the compositor and `nekoland-agent`.
#[cfg(feature = "full")]
pub mod agent;
/// Files a program keeps its own settings and state in.
#[cfg(feature = "full")]
pub mod atomic_write;
/// The GPU's readings.
#[cfg(feature = "full")]
pub mod gpu;
/// Talking to the compositor over its socket.
#[cfg(feature = "full")]
pub mod ipc;
/// The lights: OpenRGB's SDK and what they are set to.
#[cfg(feature = "full")]
pub mod lighting {
    pub mod engine;
    pub mod sdk;
}
/// The measures of a menu.
pub mod menu_size;
/// What is read of processes and the machine.
#[cfg(feature = "full")]
pub mod proc;
/// The corners of what Nekoland draws.
pub mod radius;
/// What a program at rest hands back to the system.
#[cfg(feature = "full")]
pub mod rest;
