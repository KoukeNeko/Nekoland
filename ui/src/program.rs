//! Nekoland's own programs, which an install puts side by side.

use std::path::PathBuf;

/// The absolute path of one of Nekoland's programs: beside this one, else on PATH, else where
/// install.sh puts them. sudo takes only an absolute path.
pub fn path(name: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        .filter(|path| path.exists())
        .or_else(|| gtk::glib::find_program_in_path(name))
        .unwrap_or_else(|| PathBuf::from("/usr/local/bin").join(name))
}

/// `sudo -A --`, to be given what it runs as root: Nekoland's askpass asks for the password,
/// saying `reason`. What it says is in the C locale's words, which are what is looked for in it.
#[allow(dead_code)] // Files has this module and runs nothing as root.
pub fn sudo(reason: &str) -> std::process::Command {
    let mut command = std::process::Command::new("sudo");
    command
        .args(["-A", "--"])
        .env("SUDO_ASKPASS", path("nekoland-askpass"))
        .env("NEKOLAND_ASKPASS_REASON", reason)
        .env("LC_ALL", "C");
    command
}

