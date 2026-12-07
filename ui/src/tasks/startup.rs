//! 啟動: what Nekoland starts at login, each with a switch. That is the commands of
//! `autostart` in its configuration and nothing besides: it runs no XDG autostart files.
//! The configuration takes no setting it does not know, so a command switched off is kept
//! in a file beside it, `autostart-off.toml`, written the way `autostart` is, and goes back
//! into `autostart` when switched on.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use adw::prelude::*;
use gtk::{gio, glib};

use super::{alert, ipc};

/// The commands of `autostart` in a configuration's text.
fn parse_autostart(config: &str) -> Vec<String> {
    let commands = config
        .parse::<toml::Table>()
        .ok()
        .and_then(|table| table.get("autostart")?.as_array().cloned());
    commands
        .unwrap_or_default()
        .iter()
        .filter_map(|command| command.as_str().map(String::from))
        .collect()
}

fn autostart_line(commands: &[String]) -> String {
    let quoted: Vec<String> = commands
        .iter()
        .map(|command| toml::Value::from(command.as_str()).to_string())
        .collect();
    format!("autostart = [{}]", quoted.join(", "))
}

/// What starts and what is kept switched off, once `command` is switched `on` or off.
fn switched(started: &[String], kept: &[String], command: &str, on: bool) -> (Vec<String>, Vec<String>) {
    let without = |commands: &[String]| -> Vec<String> {
        commands.iter().filter(|other| *other != command).cloned().collect()
    };
    let (mut started, mut kept) = (without(started), without(kept));
    (if on { &mut started } else { &mut kept }).push(command.to_string());
    (started, kept)
}

/// The program a command starts, without its folders or the variables set before it.
fn program(command: &str) -> &str {
    let word = command.split_whitespace().find(|word| !word.contains('=')).unwrap_or(command);
    word.rsplit('/').next().unwrap_or(word)
}

fn kept_path() -> PathBuf {
    glib::user_config_dir().join("nekoland/autostart-off.toml")
}

/// What Nekoland starts at login; None when there is no Nekoland to ask.
fn read_started() -> Option<Vec<String>> {
    ipc::msg("config").map(|config| parse_autostart(&config))
}

/// What is kept switched off. A command put back in `started` from elsewhere, by Settings
/// or the Dock, is no longer off.
fn read_kept(started: &[String]) -> Vec<String> {
    let mut kept = parse_autostart(&std::fs::read_to_string(kept_path()).unwrap_or_default());
    kept.retain(|command| !started.contains(command));
    kept
}

pub struct Startup {
    pub root: adw::PreferencesPage,
    group: adw::PreferencesGroup,
    rows: RefCell<Vec<adw::SwitchRow>>,
}

impl Startup {
    pub fn new() -> Rc<Self> {
        let group = adw::PreferencesGroup::builder().title("登入時打開").build();
        let root = adw::PreferencesPage::new();
        root.add(&group);
        Rc::new(Self {
            root,
            group,
            rows: RefCell::default(),
        })
    }

    /// Lists the commands as they now are, each time the page is shown.
    pub fn show(self: &Rc<Self>) {
        for row in self.rows.borrow_mut().drain(..) {
            self.group.remove(&row);
        }
        let Some(started) = read_started() else {
            self.group
                .set_description(Some("問不到 Nekoland 登入時打開什麼：它沒有在執行。"));
            return;
        };
        let kept = read_kept(&started);
        self.describe(&started, &kept);
        let commands = started.into_iter().map(|command| (command, true));
        for (command, on) in commands.chain(kept.into_iter().map(|command| (command, false))) {
            let app = gio::DesktopAppInfo::new(&format!("{}.desktop", program(&command)));
            let row = adw::SwitchRow::builder()
                .title(app.as_ref().map_or_else(|| program(&command).to_string(), |app| app.name().to_string()))
                .subtitle(command.as_str())
                .use_markup(false)
                .active(on)
                .build();
            let icon = gtk::Image::builder().pixel_size(32).build();
            match app.and_then(|app| app.icon()) {
                Some(shown) => icon.set_from_gicon(&shown),
                None => icon.set_icon_name(Some("application-x-executable-symbolic")),
            }
            row.add_prefix(&icon);
            row.connect_active_notify(glib::clone!(
                #[weak(rename_to = startup)]
                self,
                #[strong]
                command,
                move |row| startup.switch(&command, row.is_active())
            ));
            self.group.add(&row);
            self.rows.borrow_mut().push(row);
        }
    }

    fn describe(&self, started: &[String], kept: &[String]) {
        self.group.set_description(Some(match (started.is_empty(), kept.is_empty()) {
            (true, true) => "沒有登入時打開的程式，所以 Nekoland 登入後會打開終端機。要加入，用「設定」的「啟動項目」，或 Dock 上程式選單的「登入時打開」。",
            (true, false) => "關掉的程式不會在登入後自己啟動，之後仍可手動開啟。全部關掉時，Nekoland 登入後會打開終端機。",
            _ => "關掉的程式不會在登入後自己啟動，之後仍可手動開啟。",
        }));
    }

    fn switch(self: &Rc<Self>, command: &str, on: bool) {
        // Read again, as Settings and the Dock change the list too.
        let changed = read_started().ok_or_else(|| "Nekoland 沒有回應。".to_string()).and_then(|started| {
            let (started, kept) = switched(&started, &read_kept(&started), command, on);
            let keep = || {
                let path = kept_path();
                std::fs::create_dir_all(path.parent().unwrap_or(&path))
                    .and_then(|()| std::fs::write(&path, autostart_line(&kept) + "\n"))
                    .map_err(|err| format!("{}: {err}", path.display()))
            };
            // It answers only when the change is refused.
            let start = || match ipc::msg(&format!("set {}", autostart_line(&started))) {
                None => Err("Nekoland 沒有回應。".to_string()),
                Some(refused) if !refused.trim().is_empty() => Err(refused.trim().to_string()),
                Some(_) => Ok(()),
            };
            // Into the list it goes to before out of the one it leaves: in both, it counts
            // as started; in neither, it would be lost.
            let done = if on {
                start().and_then(|()| keep())
            } else {
                keep().and_then(|()| start())
            };
            done.map(|()| self.describe(&started, &kept))
        });
        if let Err(err) = changed {
            alert::notice(&self.root, "無法變更登入時打開的程式", Some(&err));
            // The switches say what is, not what was asked for; once this one has finished
            // being switched.
            glib::idle_add_local_once(glib::clone!(
                #[weak(rename_to = startup)]
                self,
                move || startup.show()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_is_read_and_written_the_same_way() {
        let commands = vec!["fcitx5 -d".to_string(), "sh -c \"echo 'hi'\"".to_string()];
        assert_eq!(parse_autostart(&autostart_line(&commands)), commands);
        assert_eq!(parse_autostart("scale = 2\nautostart = [\n  \"a\", # one\n  \"b\",\n]\n"), ["a", "b"]);
        assert!(parse_autostart("scale = 2\n").is_empty());
        assert!(parse_autostart("not toml [").is_empty());
    }

    #[test]
    fn a_command_switched_off_is_kept_to_switch_on_again() {
        let list = |commands: &[&str]| commands.iter().map(|command| command.to_string()).collect::<Vec<_>>();
        let (started, kept) = switched(&list(&["a", "b"]), &[], "a", false);
        assert_eq!((started.clone(), kept.clone()), (list(&["b"]), list(&["a"])));
        assert_eq!(switched(&started, &kept, "a", true), (list(&["b", "a"]), list(&[])));
        // One already where it is switched to is there once.
        assert_eq!(switched(&list(&["a"]), &list(&["a"]), "a", true), (list(&["a"]), list(&[])));
    }

    #[test]
    fn a_command_is_named_by_its_program() {
        assert_eq!(program("fcitx5 -d"), "fcitx5");
        assert_eq!(program("LANG=C /usr/bin/swaybg -i x.png"), "swaybg");
        assert_eq!(program(""), "");
    }
}
