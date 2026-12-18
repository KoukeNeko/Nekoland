//! What more than one of Nekoland's programs has, built once here where each program built
//! the file as its own. What only one program has stays beside that program.

/// An alert over a window.
pub mod alert;
pub mod apt;
/// Who asks for a password.
pub mod asker;
/// The file chooser's and Files' browser.
pub mod browse;
pub mod edid;
pub mod focus;
pub mod program;
pub mod removal;
pub mod secrets;
pub mod selfupdate;
pub mod split;
/// The design language's buttons, in Nekoland's own programs.
pub mod style;
pub mod themes;
pub mod web;

pub mod files {
    pub mod mount;
    pub mod search;
    pub mod tags;
    pub mod thumbs;
}
pub mod preview {
    pub mod imaging;
    pub mod model;
}
pub mod launcher {
    pub mod apps;
}
pub mod shot {
    pub mod prefs;
}
pub mod store {
    pub mod sources;
}
