//! 服務: systemd's services, the user's and the system's, as `systemctl` lists them. It is
//! asked off the main thread, and only while the page shows.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::Path,
    process::Command,
    rc::Rc,
    time::{Duration, Instant},
};

use adw::prelude::*;
use gtk::{gio, glib};

use super::{
    alert, footer,
    table::{Column, Table},
};

/// How long a listing is shown before systemd is asked again.
const EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    name: String,
    /// The user's own, as against the system's.
    user: bool,
    /// systemd's two words for what it is doing, as `active` and `running`.
    active: String,
    sub: String,
    /// Whether it starts with the machine or the session, as `enabled`; empty when systemd
    /// does not say.
    enabled: String,
    description: String,
}

impl Service {
    fn is_stopped(&self) -> bool {
        matches!(self.active.as_str(), "inactive" | "failed")
    }

    fn state(&self) -> &str {
        match (self.active.as_str(), self.sub.as_str()) {
            ("active", "running") => "執行中",
            ("active", "exited") => "已結束",
            ("inactive", _) => "已停止",
            ("failed", _) => "失敗",
            ("activating", _) => "啟動中",
            ("deactivating", _) => "停止中",
            ("reloading", _) => "重新載入中",
            (_, sub) => sub,
        }
    }

    fn scope(&self) -> &'static str {
        if self.user {
            "使用者"
        } else {
            "系統"
        }
    }

    fn at_start(&self) -> &str {
        match self.enabled.as_str() {
            "enabled" | "enabled-runtime" => "啟用",
            "disabled" => "停用",
            "static" => "靜態",
            "masked" | "masked-runtime" => "已遮蔽",
            other => other,
        }
    }
}

/// The services of `systemctl list-units --plain --no-legend`: name, whether it was loaded,
/// the two words for what it is doing, and its description to the end of the line. One
/// only named by another, with no file of its own, is left out.
fn parse_units(units: &str, user: bool) -> Vec<Service> {
    units
        .lines()
        .filter_map(|line| {
            let mut fields = line.trim_start_matches(['●', ' ']).split_whitespace();
            let (name, loaded, active, sub) = (fields.next()?, fields.next()?, fields.next()?, fields.next()?);
            (loaded != "not-found").then(|| Service {
                name: name.to_string(),
                user,
                active: active.to_string(),
                sub: sub.to_string(),
                enabled: String::new(),
                description: fields.collect::<Vec<_>>().join(" "),
            })
        })
        .collect()
}

/// Each unit file's state, by its name, from `systemctl list-unit-files --plain --no-legend`.
fn parse_unit_files(files: &str) -> HashMap<&str, &str> {
    files
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((fields.next()?, fields.next()?))
        })
        .collect()
}

/// The file a unit comes from: its own, or for `getty@tty1.service` the template's,
/// `getty@.service`.
fn unit_file(name: &str) -> String {
    match (name.split_once('@'), name.rfind('.')) {
        (Some((template, _)), Some(dot)) => format!("{template}@{}", &name[dot..]),
        _ => name.to_string(),
    }
}

fn systemctl(user: bool, arguments: &[&str]) -> Result<String, String> {
    let mut command = Command::new("systemctl");
    if user {
        command.arg("--user");
    }
    let output = command.args(arguments).output().map_err(|err| err.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// What starts, stops or restarts a unit, for `reason`. One of the system's is root's to
/// change, and systemctl with no terminal may not ask who is there: sudo asks, in Nekoland's
/// own window, as the other programs have it ask.
fn acting(user: bool, verb: &str, unit: &str, reason: &str) -> Command {
    if user {
        let mut command = Command::new("systemctl");
        command.args(["--user", verb, unit]);
        return command;
    }
    let mut command = Command::new("sudo");
    command.args(["-A", "--", "systemctl", verb, unit]);
    command.env("SUDO_ASKPASS", crate::program::path("nekoland-askpass"));
    command.env("NEKOLAND_ASKPASS_REASON", reason);
    command
}

fn act(user: bool, verb: &str, unit: &str, reason: &str) -> Result<(), String> {
    let output = acting(user, verb, unit, reason).output().map_err(|err| err.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Every service, the user's first. A session with no systemd of the user's lists the
/// system's alone.
fn read() -> Result<Vec<Service>, String> {
    let mut services = Vec::new();
    for user in [true, false] {
        let units = match systemctl(user, &["list-units", "--type=service", "--all", "--no-legend", "--plain"]) {
            Ok(units) => units,
            Err(_) if user => continue,
            Err(err) => return Err(err),
        };
        let files = systemctl(user, &["list-unit-files", "--type=service", "--no-legend", "--plain"]).unwrap_or_default();
        let files = parse_unit_files(&files);
        services.extend(parse_units(&units, user).into_iter().map(|mut service| {
            service.enabled = files.get(unit_file(&service.name).as_str()).copied().unwrap_or_default().to_string();
            service
        }));
    }
    Ok(services)
}

pub struct Services {
    pub root: gtk::Stack,
    table: Rc<Table<Service, (bool, String)>>,
    /// Told when another service is selected, and when the selected one may do otherwise.
    selected: Rc<dyn Fn()>,
    count: gtk::Label,
    problem: adw::StatusPage,
    /// Set while systemd is being asked, and when it last answered.
    asking: Cell<bool>,
    asked: RefCell<Option<Instant>>,
}

impl Services {
    /// `query` is what is searched for, in lower case; `selected` is told when another
    /// service, or none, is selected.
    pub fn new(query: impl Fn() -> String + 'static, selected: impl Fn() + 'static) -> Rc<Self> {
        let columns = [
            Column {
                title: "名稱",
                width: Some(280),
                number: false,
                text: |service: &Service| service.name.clone(),
                order: |a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            },
            Column {
                title: "狀態",
                width: Some(100),
                number: false,
                text: |service: &Service| service.state().to_string(),
                order: |a, b| a.state().cmp(b.state()),
            },
            Column {
                title: "範圍",
                width: Some(90),
                number: false,
                text: |service: &Service| service.scope().to_string(),
                order: |a, b| b.user.cmp(&a.user),
            },
            Column {
                title: "開機時",
                width: Some(90),
                number: false,
                text: |service: &Service| service.at_start().to_string(),
                order: |a, b| a.at_start().cmp(b.at_start()),
            },
            Column {
                title: "說明",
                width: None,
                number: false,
                text: |service: &Service| service.description.clone(),
                order: |a, b| a.description.to_lowercase().cmp(&b.description.to_lowercase()),
            },
        ];
        let table = Table::new(
            &columns,
            |service| (service.user, service.name.clone()),
            move |service| {
                let query = query();
                service.name.to_lowercase().contains(&query) || service.description.to_lowercase().contains(&query)
            },
        );
        table.sort_by(0, false);
        let selected: Rc<dyn Fn()> = Rc::new(selected);
        table.connect_selected({
            let selected = selected.clone();
            move || selected()
        });
        let count = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let listed = gtk::Box::new(gtk::Orientation::Vertical, 0);
        listed.append(&table.root);
        listed.append(&footer(&[&count]));
        let problem = adw::StatusPage::builder().icon_name("emblem-system-symbolic").build();
        let root = gtk::Stack::new();
        root.add_named(&listed, Some("listed"));
        root.add_named(&problem, Some("problem"));
        Rc::new(Self {
            root,
            table,
            selected,
            count,
            problem,
            asking: Cell::new(false),
            asked: RefCell::new(None),
        })
    }

    pub fn refilter(&self) {
        self.table.list();
    }

    /// Lets go of what is listed, as the page is left; systemd is asked again on coming back.
    pub fn clear(&self) {
        self.table.clear();
        self.asked.replace(None);
    }

    pub fn has_selection(&self) -> bool {
        self.table.selected(|_| ()).is_some()
    }

    /// What the header's button has systemd do with the selected service, and its name for
    /// the person: one that does nothing is started, any other stopped.
    pub fn verb(&self) -> (&'static str, &'static str) {
        if self.table.selected(Service::is_stopped).unwrap_or(false) {
            ("start", "啟動")
        } else {
            ("stop", "停止")
        }
    }

    /// Asks systemd again when what is shown is old enough, one question at a time.
    pub fn refresh(self: &Rc<Self>) {
        // The folder systemd makes when it is what started the machine.
        if !Path::new("/run/systemd/system").exists() {
            self.problem.set_title("systemd 沒有在執行");
            self.problem
                .set_description(Some("這台電腦的服務不是由 systemd 管理，這裡列不出來。"));
            self.root.set_visible_child_name("problem");
            return;
        }
        if self.asking.get() || self.asked.borrow().is_some_and(|asked| asked.elapsed() < EVERY) {
            return;
        }
        self.asking.set(true);
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = services)]
            self,
            async move {
                let read = gio::spawn_blocking(read).await;
                services.asking.set(false);
                // An answer that comes after the page was left is not kept.
                if !services.root.is_mapped() {
                    return;
                }
                services.asked.replace(Some(Instant::now()));
                match read.unwrap_or_else(|_| Err("systemctl 沒有回應".to_string())) {
                    Ok(list) => {
                        let running = list.iter().filter(|service| service.sub == "running").count();
                        services
                            .count
                            .set_label(&format!("{} 個服務，{running} 個執行中", list.len()));
                        services.table.update(list);
                        services.root.set_visible_child_name("listed");
                        // The selected one may have stopped or started since.
                        (services.selected)();
                    }
                    Err(err) => {
                        services.problem.set_title("無法列出服務");
                        services.problem.set_description(Some(&err));
                        services.root.set_visible_child_name("problem");
                    }
                }
            }
        ));
    }

    /// Has systemd `verb` the selected service (`stop`, `start` or `restart`, which `named`
    /// names for the person), and lists the services again once it has.
    pub fn run(self: &Rc<Self>, verb: &'static str, named: &'static str) {
        let Some((user, name)) = self.table.selected(|service| (service.user, service.name.clone())) else {
            return;
        };
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = services)]
            self,
            async move {
                let (unit, reason) = (name.clone(), format!("{named}「{name}」"));
                let done = gio::spawn_blocking(move || act(user, verb, &unit, &reason)).await;
                if let Err(err) = done.unwrap_or_else(|_| Err("systemctl 沒有回應".to_string())) {
                    alert::notice(&services.root, &format!("無法{named}「{name}」"), Some(&err));
                }
                services.asked.replace(None);
                services.refresh();
            }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_are_read_from_systemctl() {
        let units = "pipewire.service loaded active   running PipeWire Multimedia Service\n\
                     auditd.service   not-found inactive dead  auditd.service\n\
                     ● fwupd.service  loaded failed   failed  Firmware update daemon\n\
                     getty@tty1.service loaded inactive dead  Getty on tty1\n";
        let services = parse_units(units, true);
        let names: Vec<&str> = services.iter().map(|service| service.name.as_str()).collect();
        assert_eq!(names, ["pipewire.service", "fwupd.service", "getty@tty1.service"]);
        assert_eq!(services[0].description, "PipeWire Multimedia Service");
        let states: Vec<&str> = services.iter().map(Service::state).collect();
        assert_eq!(states, ["執行中", "失敗", "已停止"]);
        assert_eq!(services[0].scope(), "使用者");
    }

    #[test]
    fn a_service_of_the_system_is_changed_as_root() {
        let words = |command: &Command| -> Vec<String> {
            let words = std::iter::once(command.get_program()).chain(command.get_args());
            words.map(|word| word.to_string_lossy().into_owned()).collect()
        };
        assert_eq!(words(&acting(true, "stop", "a.service", "")), ["systemctl", "--user", "stop", "a.service"]);
        let system = acting(false, "stop", "a.service", "停止");
        assert_eq!(words(&system), ["sudo", "-A", "--", "systemctl", "stop", "a.service"]);
        let reason = std::ffi::OsStr::new("停止");
        assert!(system.get_envs().any(|(name, value)| name == "NEKOLAND_ASKPASS_REASON" && value == Some(reason)));
    }

    #[test]
    fn a_service_is_matched_with_its_file() {
        let files = parse_unit_files("pipewire.service enabled enabled\ngetty@.service   static  -\n");
        assert_eq!(files.get("pipewire.service"), Some(&"enabled"));
        assert_eq!(files.get(unit_file("getty@tty1.service").as_str()), Some(&"static"));
        assert_eq!(unit_file("ssh.service"), "ssh.service");
        let service = |enabled: &str| Service {
            name: String::new(),
            user: false,
            active: String::new(),
            sub: String::new(),
            enabled: enabled.to_string(),
            description: String::new(),
        };
        assert_eq!(
            (service("enabled").at_start(), service("static").at_start(), service("").at_start()),
            ("啟用", "靜態", "")
        );
    }
}
